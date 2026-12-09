use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

static DB_PATH: OnceLock<PathBuf> = OnceLock::new();

/// How long a write waits for another connection to finish before it fails with "database is
/// locked". Sync and the commands can run at the same time.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

pub fn set_db_path(path: PathBuf) {
    DB_PATH
        .set(path)
        .expect("set_db_path called more than once");
}

pub fn connect_to_db() -> Result<Connection> {
    let path = DB_PATH.get().expect("db path not set");
    let conn = Connection::open(path)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    // WAL lets readers run while a write is in progress.
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    Ok(conn)
}

pub fn initialize_db(conn: &Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS bookmarks (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            link TEXT NOT NULL,
            description TEXT NOT NULL,
            relevant BOOLEAN DEFAULT TRUE
        )",
        [],
    )?;
    Ok(())
}

type Migration = fn(&rusqlite::Transaction) -> Result<()>;

fn migrations() -> Vec<Migration> {
    vec![
        migration_001_sync_schema,
        migration_002_folders,
        migration_003_write_back,
        migration_004_folder_imports,
        migration_005_library_targets,
        migration_006_drop_relevant,
        migration_007_unique_url_key,
        migration_008_drop_folder_import_and_library_targets,
    ]
}

/// The `PRAGMA user_version` that a fully migrated database reports.
pub fn latest_version() -> i64 {
    migrations().len() as i64
}

/// Copies the library before migrations that change it, so an upgrade can be undone by hand. A
/// new install has no bookmarks yet and nothing to keep. Returns the copy's path when one is made.
pub fn back_up_before_migrating(
    conn: &Connection,
    backup_dir: &Path,
) -> std::result::Result<Option<PathBuf>, String> {
    let to_string = |e: rusqlite::Error| e.to_string();
    let current: i64 = conn
        .query_row("PRAGMA user_version;", [], |row| row.get(0))
        .map_err(to_string)?;
    let has_bookmarks: bool = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM bookmarks);", [], |row| {
            row.get(0)
        })
        .map_err(to_string)?;
    if current >= latest_version() || !has_bookmarks {
        return Ok(None);
    }

    std::fs::create_dir_all(backup_dir).map_err(|e| e.to_string())?;
    let path = backup_dir.join(format!("library-before-v{}.db", latest_version()));
    let _ = std::fs::remove_file(&path);
    let target = path.to_str().ok_or("backup path is not valid UTF-8")?;
    conn.execute("VACUUM INTO ?1;", params![target])
        .map_err(to_string)?;
    Ok(Some(path))
}

pub fn migrate(conn: &mut Connection) -> Result<()> {
    let current_version: i64 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;

    for (i, migration) in migrations().iter().enumerate() {
        let version = (i + 1) as i64;
        if version <= current_version {
            continue;
        }

        let tx = conn.transaction()?;
        migration(&tx)?;
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }

    Ok(())
}

fn migration_001_sync_schema(tx: &rusqlite::Transaction) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE bookmarks ADD COLUMN url_key    TEXT;
         ALTER TABLE bookmarks ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE bookmarks ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE bookmarks ADD COLUMN deleted_at INTEGER;
         CREATE INDEX idx_bookmarks_url_key ON bookmarks(url_key);

         CREATE TABLE sources (
           id             INTEGER PRIMARY KEY,
           path           TEXT NOT NULL UNIQUE,
           family         TEXT NOT NULL,
           browser        TEXT NOT NULL,
           profile        TEXT NOT NULL,
           last_synced_at INTEGER,
           last_error     TEXT
         );

         CREATE TABLE bookmark_sources (
           id           INTEGER PRIMARY KEY,
           bookmark_id  INTEGER NOT NULL REFERENCES bookmarks(id) ON DELETE CASCADE,
           source_id    INTEGER NOT NULL REFERENCES sources(id)   ON DELETE CASCADE,
           external_id  TEXT    NOT NULL,
           title        TEXT    NOT NULL,
           folder_path  TEXT    NOT NULL,
           added_at     INTEGER,
           present      INTEGER NOT NULL DEFAULT 1,
           last_seen_at INTEGER NOT NULL,
           removed_at   INTEGER,
           UNIQUE (source_id, external_id)
         );
         CREATE INDEX idx_bookmark_sources_bookmark ON bookmark_sources(bookmark_id);",
    )?;

    let now = crate::url_key::now_ms();
    let mut select_stmt = tx.prepare("SELECT id, link FROM bookmarks")?;
    let rows: Vec<(i64, String)> = select_stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>>>()?;
    drop(select_stmt);

    let mut update_stmt = tx.prepare(
        "UPDATE bookmarks SET url_key = ?1, created_at = ?2, updated_at = ?2 WHERE id = ?3",
    )?;
    for (id, link) in rows {
        update_stmt.execute(rusqlite::params![crate::url_key::url_key(&link), now, id])?;
    }

    Ok(())
}

fn migration_002_folders(tx: &rusqlite::Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE folders (
           id         INTEGER PRIMARY KEY,
           name       TEXT    NOT NULL,
           parent_id  INTEGER REFERENCES folders(id) ON DELETE CASCADE,
           position   INTEGER NOT NULL DEFAULT 0,
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         ALTER TABLE bookmarks ADD COLUMN folder_id INTEGER REFERENCES folders(id) ON DELETE SET NULL;
         CREATE INDEX idx_bookmarks_folder ON bookmarks(folder_id);",
    )
}

fn migration_003_write_back(tx: &rusqlite::Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE folder_targets (
           id             INTEGER PRIMARY KEY,
           folder_id      INTEGER REFERENCES folders(id) ON DELETE SET NULL,
           source_id      INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
           state          TEXT    NOT NULL DEFAULT 'active',
           external_id    TEXT,
           last_pushed_at INTEGER,
           last_error     TEXT,
           UNIQUE (folder_id, source_id)
         );
         ALTER TABLE bookmark_sources ADD COLUMN pending_delete INTEGER NOT NULL DEFAULT 0;",
    )
}

/// `folder_imports` maps a merged browser folder path to the app folder made for it; a NULL
/// folder_id means the user deleted that folder. `folder_assigned` is set once a bookmark's
/// folder has been chosen, by sync or by the user, so sync never moves it again.
fn migration_004_folder_imports(tx: &rusqlite::Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE folder_imports (
           path_key  TEXT PRIMARY KEY,
           folder_id INTEGER REFERENCES folders(id) ON DELETE SET NULL
         );
         ALTER TABLE bookmarks ADD COLUMN folder_assigned INTEGER NOT NULL DEFAULT 0;
         UPDATE bookmarks SET folder_assigned = 1
         WHERE folder_id IS NOT NULL
            OR NOT EXISTS (SELECT 1 FROM bookmark_sources bs WHERE bs.bookmark_id = bookmarks.id);",
    )
}

/// A `library` target publishes the whole app library to one browser profile, so it has no
/// folder_id. It is republished when `pushed_hash`, the hash of the tree last written, no longer
/// matches the library.
fn migration_005_library_targets(tx: &rusqlite::Transaction) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE folder_targets ADD COLUMN kind TEXT NOT NULL DEFAULT 'folder';
         ALTER TABLE folder_targets ADD COLUMN pushed_hash TEXT;
         CREATE UNIQUE INDEX idx_folder_targets_library ON folder_targets(source_id)
           WHERE kind = 'library';",
    )
}

/// Nothing reads `relevant`, and the column never had a meaning in the app.
fn migration_006_drop_relevant(tx: &rusqlite::Transaction) -> Result<()> {
    tx.execute_batch("ALTER TABLE bookmarks DROP COLUMN relevant;")
}

/// Sync and adding both look a bookmark up by `url_key`, so one row per key is the rule. Rows
/// that predate it (migration 001 keyed every old link at once) could share a key, and then
/// sync attached browser copies to one of them while the rest stayed as stray duplicates.
/// This merges each group into one row, preferring a live row, then the lowest id: browser
/// copies move to it, and it takes a description or folder the others had when it has none.
/// The unique index keeps the rule from here on.
fn migration_007_unique_url_key(tx: &rusqlite::Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TEMP TABLE duplicate_rows AS
           SELECT b.id AS duplicate_id,
                  (SELECT k.id FROM bookmarks k
                    WHERE k.url_key = b.url_key
                    ORDER BY k.deleted_at IS NOT NULL, k.id LIMIT 1) AS keep_id
             FROM bookmarks b
            WHERE b.url_key IS NOT NULL;
         DELETE FROM duplicate_rows WHERE duplicate_id = keep_id;

         UPDATE bookmarks SET
           description = COALESCE(
             NULLIF(description, ''),
             (SELECT d.description FROM bookmarks d
                JOIN duplicate_rows m ON m.duplicate_id = d.id
               WHERE m.keep_id = bookmarks.id AND d.description <> ''
               ORDER BY d.id LIMIT 1),
             description),
           folder_id = COALESCE(
             folder_id,
             (SELECT d.folder_id FROM bookmarks d
                JOIN duplicate_rows m ON m.duplicate_id = d.id
               WHERE m.keep_id = bookmarks.id AND d.folder_id IS NOT NULL
               ORDER BY d.id LIMIT 1))
         WHERE id IN (SELECT keep_id FROM duplicate_rows);

         UPDATE bookmark_sources
            SET bookmark_id = (SELECT keep_id FROM duplicate_rows WHERE duplicate_id = bookmark_id)
          WHERE bookmark_id IN (SELECT duplicate_id FROM duplicate_rows);
         UPDATE bookmark_sources SET pending_delete = 0
          WHERE bookmark_id IN (SELECT id FROM bookmarks WHERE deleted_at IS NULL);

         DELETE FROM bookmarks WHERE id IN (SELECT duplicate_id FROM duplicate_rows);
         DROP TABLE duplicate_rows;

         DROP INDEX idx_bookmarks_url_key;
         CREATE UNIQUE INDEX idx_bookmarks_url_key ON bookmarks(url_key);",
    )
}

/// Migrations 004 and 005 added browser-folder import and whole-library publishing. Both were
/// dropped before release, but they may already have run on a development library, so their
/// numbers stay and this migration removes what they left. Folders already made by the import
/// stay as ordinary folders. A library folder already written to a browser is left in that
/// browser; only the app stops managing it.
fn migration_008_drop_folder_import_and_library_targets(tx: &rusqlite::Transaction) -> Result<()> {
    tx.execute_batch(
        "DROP TABLE folder_imports;
         DELETE FROM folder_targets WHERE kind = 'library';
         DROP INDEX idx_folder_targets_library;
         ALTER TABLE folder_targets DROP COLUMN kind;
         ALTER TABLE folder_targets DROP COLUMN pushed_hash;
         ALTER TABLE bookmarks DROP COLUMN folder_assigned;",
    )
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AddOutcome {
    Added,
    Restored,
    Exists,
}

/// `folder_targets.state`: whether a browser should hold the folder, or lose it on the next write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetState {
    Active,
    Remove,
}

impl FromSql for TargetState {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "active" => Ok(TargetState::Active),
            "remove" => Ok(TargetState::Remove),
            other => Err(FromSqlError::Other(
                format!("unknown target state {other:?}").into(),
            )),
        }
    }
}

fn touch_folder_updated_at(
    tx: &rusqlite::Transaction,
    folder_id: Option<i64>,
    now: i64,
) -> Result<()> {
    if let Some(id) = folder_id {
        tx.execute(
            "UPDATE folders SET updated_at = ?1 WHERE id = ?2;",
            params![now, id],
        )?;
    }
    Ok(())
}

/// Adds a bookmark unless its URL is already saved. A link that was deleted in the app is
/// restored in place, so sync keeps attaching browser copies to the same row.
/// Returns (id, name, outcome).
pub fn add_or_restore_bookmark(
    conn: &mut Connection,
    name: &str,
    link: &str,
    description: &str,
    folder_id: Option<i64>,
    now: i64,
) -> Result<(i64, String, AddOutcome)> {
    let key = crate::url_key::url_key(link);
    let tx = conn.transaction()?;

    let live: Option<(i64, String)> = tx
        .query_row(
            "SELECT id, name FROM bookmarks WHERE url_key = ?1 AND deleted_at IS NULL ORDER BY id LIMIT 1;",
            params![key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((id, existing_name)) = live {
        return Ok((id, existing_name, AddOutcome::Exists));
    }

    // Same lookup as sync (sync/mod.rs), so soft-deleted rows are found here too.
    let deleted: Option<i64> = tx
        .query_row(
            "SELECT id FROM bookmarks WHERE url_key = ?1 ORDER BY id LIMIT 1;",
            params![key],
            |row| row.get(0),
        )
        .optional()?;

    let (id, outcome) = match deleted {
        Some(id) => {
            tx.execute(
                "UPDATE bookmarks
                 SET deleted_at = NULL, name = ?1, link = ?2, description = ?3,
                     folder_id = ?4, created_at = ?5, updated_at = ?5
                 WHERE id = ?6;",
                params![name, link, description, folder_id, now, id],
            )?;
            tx.execute(
                "UPDATE bookmark_sources SET pending_delete = 0 WHERE bookmark_id = ?1;",
                params![id],
            )?;
            (id, AddOutcome::Restored)
        }
        None => {
            tx.execute(
                "INSERT INTO bookmarks (name, link, description, folder_id, url_key, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6);",
                params![name, link, description, folder_id, key, now],
            )?;
            (tx.last_insert_rowid(), AddOutcome::Added)
        }
    };

    touch_folder_updated_at(&tx, folder_id, now)?;
    tx.commit()?;
    Ok((id, name.to_string(), outcome))
}

#[derive(Debug, PartialEq, Eq)]
pub enum RestoreOutcome {
    Restored(String),
    NotDeleted,
}

/// Undoes a delete made in the app. Cancelling the pending delete keeps browsers that still
/// hold the bookmark from losing it on the next write-back.
pub fn restore_bookmark(conn: &mut Connection, id: i64, now: i64) -> Result<RestoreOutcome> {
    let tx = conn.transaction()?;

    let deleted: Option<(String, Option<i64>)> = tx
        .query_row(
            "SELECT name, folder_id FROM bookmarks WHERE id = ?1 AND deleted_at IS NOT NULL;",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((name, folder_id)) = deleted else {
        return Ok(RestoreOutcome::NotDeleted);
    };

    tx.execute(
        "UPDATE bookmarks SET deleted_at = NULL, updated_at = ?1 WHERE id = ?2;",
        params![now, id],
    )?;
    tx.execute(
        "UPDATE bookmark_sources SET pending_delete = 0 WHERE bookmark_id = ?1;",
        params![id],
    )?;
    touch_folder_updated_at(&tx, folder_id, now)?;
    tx.commit()?;
    Ok(RestoreOutcome::Restored(name))
}

#[derive(Debug, PartialEq, Eq)]
pub enum PurgeOutcome {
    Purged(String),
    NotDeleted,
    StillInBrowsers,
}

/// Deletes a bookmark that was already deleted in the app. Refuses while a browser still
/// holds it, because the cascade would drop the pending delete and sync would re-import it.
pub fn purge_bookmark(conn: &mut Connection, id: i64) -> Result<PurgeOutcome> {
    let tx = conn.transaction()?;

    let name: Option<String> = tx
        .query_row(
            "SELECT name FROM bookmarks WHERE id = ?1 AND deleted_at IS NOT NULL;",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(name) = name else {
        return Ok(PurgeOutcome::NotDeleted);
    };

    let still_present: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM bookmark_sources WHERE bookmark_id = ?1 AND present = 1);",
        params![id],
        |row| row.get(0),
    )?;
    if still_present {
        return Ok(PurgeOutcome::StillInBrowsers);
    }

    tx.execute("DELETE FROM bookmarks WHERE id = ?1;", params![id])?;
    tx.commit()?;
    Ok(PurgeOutcome::Purged(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn migrated_database() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        initialize_db(&conn).unwrap();
        migrate(&mut conn).unwrap();
        conn
    }

    #[test]
    fn adding_a_new_link_stores_its_key_and_folder() {
        let mut conn = migrated_database();
        conn.execute(
            "INSERT INTO folders (id, name, created_at, updated_at) VALUES (1, 'Work', 0, 0)",
            [],
        )
        .unwrap();

        let (id, name, outcome) =
            add_or_restore_bookmark(&mut conn, "Example", "https://a.com", "", Some(1), 100)
                .unwrap();
        assert_eq!(outcome, AddOutcome::Added);
        assert_eq!(name, "Example");

        let (url_key, folder_id): (String, Option<i64>) = conn
            .query_row(
                "SELECT url_key, folder_id FROM bookmarks WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(url_key, "https://a.com/");
        assert_eq!(folder_id, Some(1));
    }

    #[test]
    fn adding_a_link_that_differs_only_by_case_reports_the_existing_bookmark() {
        let mut conn = migrated_database();

        let (first_id, _, _) =
            add_or_restore_bookmark(&mut conn, "First", "https://a.com", "", None, 100).unwrap();
        let (second_id, name, outcome) =
            add_or_restore_bookmark(&mut conn, "Second", "https://A.com", "", None, 200).unwrap();

        assert_eq!(outcome, AddOutcome::Exists);
        assert_eq!(second_id, first_id);
        assert_eq!(name, "First");

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM bookmarks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn adding_a_link_deleted_in_the_app_restores_it_and_cancels_pending_deletes() {
        let mut conn = migrated_database();

        let (id, _, _) =
            add_or_restore_bookmark(&mut conn, "Old", "https://a.com", "", None, 100).unwrap();
        conn.execute(
            "UPDATE bookmarks SET deleted_at = 150 WHERE id = ?1",
            params![id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sources (id, path, family, browser, profile) VALUES (1, '/p', 'chromium', 'Brave', 'Default')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bookmark_sources (bookmark_id, source_id, external_id, title, folder_path, present, last_seen_at, pending_delete)
             VALUES (?1, 1, 'g-1', 'Old', '', 1, 0, 1)",
            params![id],
        )
        .unwrap();

        let (restored_id, _, outcome) =
            add_or_restore_bookmark(&mut conn, "New name", "https://a.com", "d", None, 300)
                .unwrap();
        assert_eq!(outcome, AddOutcome::Restored);
        assert_eq!(restored_id, id);

        let (deleted_at, name, pending): (Option<i64>, String, i64) = conn
            .query_row(
                "SELECT b.deleted_at, b.name, bs.pending_delete
                 FROM bookmarks b JOIN bookmark_sources bs ON bs.bookmark_id = b.id
                 WHERE b.id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(deleted_at, None);
        assert_eq!(name, "New name");
        assert_eq!(pending, 0);

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM bookmarks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn deleting_parent_folder_cascades_and_unfiles_bookmarks() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        initialize_db(&conn).unwrap();
        migrate(&mut conn).unwrap();

        let version: i64 = conn
            .query_row("PRAGMA user_version;", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, latest_version());

        conn.execute(
            "INSERT INTO folders (id, name, parent_id, created_at, updated_at) VALUES (1, 'parent', NULL, 0, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO folders (id, name, parent_id, created_at, updated_at) VALUES (2, 'child', 1, 0, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bookmarks (id, name, link, description, folder_id) VALUES (1, 'b', 'https://a.com', '', 2)",
            [],
        )
        .unwrap();

        conn.execute("DELETE FROM folders WHERE id = 1", [])
            .unwrap();

        let folders: i64 = conn
            .query_row("SELECT COUNT(*) FROM folders", [], |row| row.get(0))
            .unwrap();
        assert_eq!(folders, 0);

        let folder_id: Option<i64> = conn
            .query_row("SELECT folder_id FROM bookmarks WHERE id = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(folder_id, None);
    }

    #[test]
    fn deleting_a_folder_orphans_its_targets_instead_of_deleting_them() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        initialize_db(&conn).unwrap();
        migrate(&mut conn).unwrap();

        conn.execute(
            "INSERT INTO folders (id, name, created_at, updated_at) VALUES (1, 'Work', 0, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sources (id, path, family, browser, profile) VALUES (1, '/p', 'chromium', 'Brave', 'Default')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO folder_targets (folder_id, source_id, external_id) VALUES (1, 1, 'guid')",
            [],
        )
        .unwrap();

        conn.execute("DELETE FROM folders WHERE id = 1", [])
            .unwrap();

        let (folder_id, external_id): (Option<i64>, Option<String>) = conn
            .query_row(
                "SELECT folder_id, external_id FROM folder_targets",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(folder_id, None);
        assert_eq!(external_id.as_deref(), Some("guid"));
    }

    #[test]
    fn restoring_a_deleted_bookmark_cancels_its_pending_browser_deletes() {
        let mut conn = migrated_database();

        let (id, _, _) =
            add_or_restore_bookmark(&mut conn, "Old", "https://a.com", "", None, 100).unwrap();
        conn.execute(
            "UPDATE bookmarks SET deleted_at = 150 WHERE id = ?1",
            params![id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sources (id, path, family, browser, profile) VALUES (1, '/p', 'chromium', 'Brave', 'Default')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bookmark_sources (bookmark_id, source_id, external_id, title, folder_path, present, last_seen_at, pending_delete)
             VALUES (?1, 1, 'g-1', 'Old', '', 1, 0, 1)",
            params![id],
        )
        .unwrap();

        let outcome = restore_bookmark(&mut conn, id, 300).unwrap();
        assert_eq!(outcome, RestoreOutcome::Restored("Old".to_string()));

        let (deleted_at, pending): (Option<i64>, i64) = conn
            .query_row(
                "SELECT b.deleted_at, bs.pending_delete
                 FROM bookmarks b JOIN bookmark_sources bs ON bs.bookmark_id = b.id
                 WHERE b.id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(deleted_at, None);
        assert_eq!(pending, 0);
    }

    #[test]
    fn restoring_a_live_bookmark_does_nothing() {
        let mut conn = migrated_database();

        let (id, _, _) =
            add_or_restore_bookmark(&mut conn, "Live", "https://a.com", "", None, 100).unwrap();

        assert_eq!(
            restore_bookmark(&mut conn, id, 300).unwrap(),
            RestoreOutcome::NotDeleted
        );

        let updated_at: i64 = conn
            .query_row(
                "SELECT updated_at FROM bookmarks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(updated_at, 100);
    }

    #[test]
    fn purging_a_deleted_bookmark_removes_it_and_its_sources() {
        let mut conn = migrated_database();

        let (id, _, _) =
            add_or_restore_bookmark(&mut conn, "Old", "https://a.com", "", None, 100).unwrap();
        conn.execute(
            "UPDATE bookmarks SET deleted_at = 150 WHERE id = ?1",
            params![id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sources (id, path, family, browser, profile) VALUES (1, '/p', 'chromium', 'Brave', 'Default')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bookmark_sources (bookmark_id, source_id, external_id, title, folder_path, present, last_seen_at)
             VALUES (?1, 1, 'g-1', 'Old', '', 0, 0)",
            params![id],
        )
        .unwrap();

        assert_eq!(
            purge_bookmark(&mut conn, id).unwrap(),
            PurgeOutcome::Purged("Old".to_string())
        );

        let bookmarks: i64 = conn
            .query_row("SELECT COUNT(*) FROM bookmarks", [], |row| row.get(0))
            .unwrap();
        let sources: i64 = conn
            .query_row("SELECT COUNT(*) FROM bookmark_sources", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(bookmarks, 0);
        assert_eq!(sources, 0);
    }

    #[test]
    fn purging_a_live_bookmark_does_nothing() {
        let mut conn = migrated_database();

        let (id, _, _) =
            add_or_restore_bookmark(&mut conn, "Live", "https://a.com", "", None, 100).unwrap();

        assert_eq!(
            purge_bookmark(&mut conn, id).unwrap(),
            PurgeOutcome::NotDeleted
        );

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM bookmarks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn purging_is_refused_while_a_browser_still_holds_the_bookmark() {
        let mut conn = migrated_database();

        let (id, _, _) =
            add_or_restore_bookmark(&mut conn, "Old", "https://a.com", "", None, 100).unwrap();
        conn.execute(
            "UPDATE bookmarks SET deleted_at = 150 WHERE id = ?1",
            params![id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sources (id, path, family, browser, profile) VALUES (1, '/p', 'chromium', 'Brave', 'Default')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bookmark_sources (bookmark_id, source_id, external_id, title, folder_path, present, last_seen_at, pending_delete)
             VALUES (?1, 1, 'g-1', 'Old', '', 1, 0, 1)",
            params![id],
        )
        .unwrap();

        assert_eq!(
            purge_bookmark(&mut conn, id).unwrap(),
            PurgeOutcome::StillInBrowsers
        );

        let bookmarks: i64 = conn
            .query_row("SELECT COUNT(*) FROM bookmarks", [], |row| row.get(0))
            .unwrap();
        let sources: i64 = conn
            .query_row("SELECT COUNT(*) FROM bookmark_sources", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(bookmarks, 1);
        assert_eq!(sources, 1);
    }

    #[test]
    fn migrations_drop_the_unused_relevant_column() {
        let conn = migrated_database();
        let has_column: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('bookmarks') WHERE name = 'relevant');",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!has_column);
    }

    #[test]
    fn a_library_with_pending_migrations_is_copied_before_they_run() {
        let mut conn = migrated_database();
        add_or_restore_bookmark(&mut conn, "Kept", "https://a.com", "", None, 100).unwrap();
        conn.pragma_update(None, "user_version", latest_version() - 1)
            .unwrap();

        let dir =
            std::env::temp_dir().join(format!("bookmark-store-backup-test-{}", std::process::id()));
        let backup = back_up_before_migrating(&conn, &dir)
            .unwrap()
            .expect("a backup is made");
        let copy = Connection::open(&backup).unwrap();
        let kept: i64 = copy
            .query_row("SELECT COUNT(*) FROM bookmarks", [], |row| row.get(0))
            .unwrap();
        drop(copy);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(kept, 1);

        conn.pragma_update(None, "user_version", latest_version())
            .unwrap();
        assert_eq!(back_up_before_migrating(&conn, &dir).unwrap(), None);
    }

    #[test]
    fn duplicate_rows_are_merged_and_the_key_becomes_unique() {
        let mut conn = migrated_database();
        // Back to the shape before 007: a plain index that lets duplicates in.
        conn.execute_batch(
            "DROP INDEX idx_bookmarks_url_key;
             CREATE INDEX idx_bookmarks_url_key ON bookmarks(url_key);",
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO folders (id, name, created_at, updated_at) VALUES (1, 'Work', 0, 0);
             INSERT INTO sources (id, path, family, browser, profile) VALUES (1, 'p', 'chromium', 'Chrome', 'Default');
             -- 1 is deleted, 2 and 3 are live: 2 stays; it takes 3's description and folder.
             INSERT INTO bookmarks (id, name, link, description, url_key, deleted_at, folder_id, created_at, updated_at)
               VALUES (1, 'old', 'https://a.com', '', 'https://a.com/', 5, NULL, 0, 0),
                      (2, 'live', 'https://a.com', '', 'https://a.com/', NULL, NULL, 0, 0),
                      (3, 'twin', 'https://A.com', 'notes', 'https://a.com/', NULL, 1, 0, 0),
                      (4, 'other', 'https://b.com', '', 'https://b.com/', NULL, NULL, 0, 0);
             INSERT INTO bookmark_sources (bookmark_id, source_id, external_id, title, folder_path, last_seen_at, pending_delete)
               VALUES (1, 1, 'x1', 'old', '', 0, 1), (3, 1, 'x3', 'twin', '', 0, 0);",
        )
        .unwrap();
        let tx = conn.transaction().unwrap();
        migration_007_unique_url_key(&tx).unwrap();
        tx.commit().unwrap();

        let rows: Vec<(i64, String, Option<i64>)> = conn
            .prepare("SELECT id, description, folder_id FROM bookmarks ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![(2, "notes".to_string(), Some(1)), (4, String::new(), None)]
        );
        let sources: Vec<(i64, i64)> = conn
            .prepare(
                "SELECT bookmark_id, pending_delete FROM bookmark_sources ORDER BY external_id",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(sources, vec![(2, 0), (2, 0)]);
        let again = conn.execute(
            "INSERT INTO bookmarks (name, link, description, url_key, created_at, updated_at)
             VALUES ('x', 'https://b.com', '', 'https://b.com/', 0, 0)",
            [],
        );
        assert!(again.is_err());
    }

    #[test]
    fn migration_008_removes_import_and_library_schema_but_keeps_folder_targets() {
        let mut conn = migrated_database();
        let has_column = |conn: &Connection, table: &str, column: &str| -> bool {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2);",
                params![table, column],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert!(!has_column(&conn, "bookmarks", "folder_assigned"));
        assert!(!has_column(&conn, "folder_targets", "kind"));
        assert!(!has_column(&conn, "folder_targets", "pushed_hash"));
        let table_left: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'folder_imports');",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!table_left);

        // A library as left by 004 and 005: one library target and one folder target.
        conn.execute_batch(
            "ALTER TABLE folder_targets ADD COLUMN kind TEXT NOT NULL DEFAULT 'folder';
             ALTER TABLE folder_targets ADD COLUMN pushed_hash TEXT;
             CREATE UNIQUE INDEX idx_folder_targets_library ON folder_targets(source_id)
               WHERE kind = 'library';
             CREATE TABLE folder_imports (path_key TEXT PRIMARY KEY, folder_id INTEGER);
             ALTER TABLE bookmarks ADD COLUMN folder_assigned INTEGER NOT NULL DEFAULT 0;
             INSERT INTO folders (id, name, created_at, updated_at) VALUES (1, 'Work', 0, 0);
             INSERT INTO sources (id, path, family, browser, profile) VALUES (1, 'p', 'chromium', 'Chrome', 'Default');
             INSERT INTO folder_targets (folder_id, source_id, kind) VALUES (NULL, 1, 'library');
             INSERT INTO folder_targets (folder_id, source_id, kind) VALUES (1, 1, 'folder');",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", latest_version() - 1)
            .unwrap();
        migrate(&mut conn).unwrap();

        let targets: Vec<Option<i64>> = conn
            .prepare("SELECT folder_id FROM folder_targets")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(targets, vec![Some(1)]);
        assert!(!has_column(&conn, "folder_targets", "kind"));
    }
}
