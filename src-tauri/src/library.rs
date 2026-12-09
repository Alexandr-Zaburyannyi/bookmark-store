//! Changes to bookmarks and folders. The Tauri commands in lib.rs open the database and call these
//! functions, so the rules that keep the library consistent can be tested on an in-memory
//! database.

use crate::url_key;
use rusqlite::{params, Connection, OptionalExtension, Transaction};

const MISSING_BOOKMARK: &str = "That bookmark no longer exists";
const MISSING_FOLDER: &str = "That folder no longer exists";

/// (target id, source id, browser's folder id if it has written one)
type Target = (i64, i64, Option<String>);

fn db_error(error: rusqlite::Error) -> String {
    error.to_string()
}

fn required<'a>(value: &'a str, message: &str) -> Result<&'a str, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(message.to_string())
    } else {
        Ok(trimmed)
    }
}

fn touch_folder(conn: &Connection, folder_id: Option<i64>, now: i64) -> Result<(), String> {
    if let Some(id) = folder_id {
        conn.execute(
            "UPDATE folders SET updated_at = ?1 WHERE id = ?2;",
            params![now, id],
        )
        .map_err(db_error)?;
    }
    Ok(())
}

/// The parent of a folder, where `None` means a top-level folder.
fn folder_parent(conn: &Connection, folder_id: i64) -> Result<Option<i64>, String> {
    let row: Option<Option<i64>> = conn
        .query_row(
            "SELECT parent_id FROM folders WHERE id = ?1;",
            params![folder_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    row.ok_or_else(|| MISSING_FOLDER.to_string())
}

pub fn create_folder(
    conn: &Connection,
    name: &str,
    parent_id: Option<i64>,
    now: i64,
) -> Result<i64, String> {
    let name = required(name, "Folder name cannot be empty")?;

    let position: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM folders WHERE parent_id IS ?1;",
            params![parent_id],
            |row| row.get(0),
        )
        .map_err(db_error)?;

    conn.execute(
        "INSERT INTO folders (name, parent_id, position, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4);",
        params![name, parent_id, position, now],
    )
    .map_err(db_error)?;
    let id = conn.last_insert_rowid();

    touch_folder(conn, parent_id, now)?;
    Ok(id)
}

pub fn rename_folder(
    conn: &Connection,
    folder_id: i64,
    name: &str,
    now: i64,
) -> Result<(), String> {
    let name = required(name, "Folder name cannot be empty")?;

    let changed = conn
        .execute(
            "UPDATE folders SET name = ?1, updated_at = ?2 WHERE id = ?3;",
            params![name, now, folder_id],
        )
        .map_err(db_error)?;
    if changed == 0 {
        return Err(MISSING_FOLDER.to_string());
    }
    Ok(())
}

/// Bookmarks in the folder move to Unfiled. Subfolders are deleted with it. Browser copies of the
/// folder are not touched here: a target that has written to a browser is kept as 'remove', so the
/// next write-back takes it out.
pub fn delete_folder(conn: &mut Connection, folder_id: i64, now: i64) -> Result<(), String> {
    let tx = conn.transaction().map_err(db_error)?;
    let parent_id = folder_parent(&tx, folder_id)?;

    tx.execute(
        "DELETE FROM folder_targets WHERE folder_id = ?1 AND external_id IS NULL;",
        params![folder_id],
    )
    .map_err(db_error)?;
    tx.execute("DELETE FROM folders WHERE id = ?1;", params![folder_id])
        .map_err(db_error)?;

    touch_folder(&tx, parent_id, now)?;
    tx.commit().map_err(db_error)
}

pub fn move_bookmark(
    conn: &mut Connection,
    bookmark_id: i64,
    folder_id: Option<i64>,
    now: i64,
) -> Result<(), String> {
    let tx = conn.transaction().map_err(db_error)?;

    let row: Option<Option<i64>> = tx
        .query_row(
            "SELECT folder_id FROM bookmarks WHERE id = ?1;",
            params![bookmark_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let old_folder_id = row.ok_or_else(|| MISSING_BOOKMARK.to_string())?;

    tx.execute(
        "UPDATE bookmarks SET folder_id = ?1, folder_assigned = 1, updated_at = ?2 WHERE id = ?3;",
        params![folder_id, now, bookmark_id],
    )
    .map_err(db_error)?;

    touch_folder(&tx, old_folder_id, now)?;
    touch_folder(&tx, folder_id, now)?;
    tx.commit().map_err(db_error)
}

/// Changes the fields that are given and leaves the rest alone. A link must stay unique in the
/// library, the same rule `add_or_restore_bookmark` applies, because sync attaches browser copies
/// to one row per link.
pub fn update_bookmark(
    conn: &mut Connection,
    bookmark_id: i64,
    name: Option<&str>,
    link: Option<&str>,
    description: Option<&str>,
    now: i64,
) -> Result<(), String> {
    let name = name
        .map(|name| required(name, "Name cannot be empty"))
        .transpose()?;
    let link = link.map(url_key::web_link).transpose()?;
    let description = description.map(str::trim);
    let key = link.as_deref().map(url_key::url_key);

    let tx = conn.transaction().map_err(db_error)?;

    let row: Option<Option<i64>> = tx
        .query_row(
            "SELECT folder_id FROM bookmarks WHERE id = ?1;",
            params![bookmark_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let folder_id = row.ok_or_else(|| MISSING_BOOKMARK.to_string())?;

    if let Some(key) = &key {
        // A live row first, so the message names the bookmark the user can see.
        let twin: Option<(String, Option<i64>)> = tx
            .query_row(
                "SELECT name, deleted_at FROM bookmarks
                 WHERE url_key = ?1 AND id != ?2
                 ORDER BY deleted_at IS NOT NULL, id LIMIT 1;",
                params![key, bookmark_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(db_error)?;
        match twin {
            Some((_, Some(_))) => {
                return Err(
                    "That link is in Removed. Restore it or delete it permanently first"
                        .to_string(),
                )
            }
            Some((name, None)) => return Err(format!("Already saved as “{name}”")),
            None => {}
        }
    }

    tx.execute(
        "UPDATE bookmarks
         SET name = COALESCE(?1, name),
             link = COALESCE(?2, link),
             description = COALESCE(?3, description),
             url_key = COALESCE(?4, url_key),
             updated_at = ?5
         WHERE id = ?6;",
        params![name, link.as_deref(), description, key, now, bookmark_id],
    )
    .map_err(db_error)?;

    touch_folder(&tx, folder_id, now)?;
    tx.commit().map_err(db_error)
}

fn folder_targets(tx: &Transaction, folder_id: i64) -> Result<Vec<Target>, String> {
    let mut stmt = tx
        .prepare("SELECT id, source_id, external_id FROM folder_targets WHERE folder_id = ?1;")
        .map_err(db_error)?;
    let rows = stmt
        .query_map(params![folder_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(db_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_error)?;
    Ok(rows)
}

fn library_targets(tx: &Transaction) -> Result<Vec<Target>, String> {
    let mut stmt = tx
        .prepare("SELECT id, source_id, external_id FROM folder_targets WHERE kind = 'library';")
        .map_err(db_error)?;
    let rows = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(db_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_error)?;
    Ok(rows)
}

/// Drops the targets whose browser is no longer chosen. A target that has written to a browser
/// stays as 'remove', so the next write-back takes its folder out of that browser. One that never
/// wrote anything is deleted.
fn retire_unchosen(tx: &Transaction, targets: Vec<Target>, chosen: &[i64]) -> Result<(), String> {
    for (target_id, source_id, external_id) in targets {
        if chosen.contains(&source_id) {
            continue;
        }
        if external_id.is_none() {
            tx.execute(
                "DELETE FROM folder_targets WHERE id = ?1;",
                params![target_id],
            )
        } else {
            tx.execute(
                "UPDATE folder_targets SET state = 'remove' WHERE id = ?1;",
                params![target_id],
            )
        }
        .map_err(db_error)?;
    }
    Ok(())
}

/// Chooses the browser profiles that get one top-level folder. Only top-level folders can go into
/// a browser, because their subfolders go with them.
pub fn set_folder_targets(
    conn: &mut Connection,
    folder_id: i64,
    source_ids: &[i64],
) -> Result<(), String> {
    let tx = conn.transaction().map_err(db_error)?;

    if folder_parent(&tx, folder_id)?.is_some() {
        return Err("Only top-level folders can be shown in browsers".to_string());
    }

    for source_id in source_ids {
        tx.execute(
            "INSERT INTO folder_targets (folder_id, source_id, state)
             VALUES (?1, ?2, 'active')
             ON CONFLICT(folder_id, source_id) DO UPDATE SET state = 'active';",
            params![folder_id, source_id],
        )
        .map_err(db_error)?;
    }

    let existing = folder_targets(&tx, folder_id)?;
    retire_unchosen(&tx, existing, source_ids)?;
    tx.commit().map_err(db_error)
}

/// Chooses the browser profiles that get the whole library as one folder.
pub fn set_library_targets(conn: &mut Connection, source_ids: &[i64]) -> Result<(), String> {
    let tx = conn.transaction().map_err(db_error)?;

    for source_id in source_ids {
        tx.execute(
            "INSERT INTO folder_targets (folder_id, source_id, kind, state)
             VALUES (NULL, ?1, 'library', 'active')
             ON CONFLICT(source_id) WHERE kind = 'library' DO UPDATE SET state = 'active';",
            params![source_id],
        )
        .map_err(db_error)?;
    }

    let existing = library_targets(&tx)?;
    retire_unchosen(&tx, existing, source_ids)?;
    tx.commit().map_err(db_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn database() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        db::initialize_db(&conn).unwrap();
        db::migrate(&mut conn).unwrap();
        conn
    }

    fn add_source(conn: &Connection, id: i64) {
        conn.execute(
            "INSERT INTO sources (id, path, family, browser, profile)
             VALUES (?1, ?2, 'chromium', 'Brave', 'Default')",
            params![id, format!("/profile-{id}")],
        )
        .unwrap();
    }

    fn bookmark_row(conn: &Connection, id: i64) -> (String, String, String, String) {
        conn.query_row(
            "SELECT name, link, description, url_key FROM bookmarks WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
    }

    fn folder_updated_at(conn: &Connection, id: i64) -> i64 {
        conn.query_row(
            "SELECT updated_at FROM folders WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn update_changes_only_the_fields_it_is_given() {
        let mut conn = database();
        let (id, _, _) =
            db::add_or_restore_bookmark(&mut conn, "Old", "https://a.com", "keep", None, 100)
                .unwrap();

        update_bookmark(&mut conn, id, Some("New"), None, None, 200).unwrap();

        assert_eq!(
            bookmark_row(&conn, id),
            (
                "New".to_string(),
                "https://a.com".to_string(),
                "keep".to_string(),
                "https://a.com/".to_string()
            )
        );
    }

    #[test]
    fn update_moves_the_url_key_with_the_link() {
        let mut conn = database();
        let (id, _, _) =
            db::add_or_restore_bookmark(&mut conn, "Old", "https://a.com", "", None, 100).unwrap();

        update_bookmark(&mut conn, id, None, Some(" https://b.com "), None, 200).unwrap();

        let (_, link, _, key) = bookmark_row(&conn, id);
        assert_eq!(link, "https://b.com");
        assert_eq!(key, "https://b.com/");
    }

    #[test]
    fn update_refuses_a_link_another_bookmark_already_has() {
        let mut conn = database();
        db::add_or_restore_bookmark(&mut conn, "First", "https://a.com", "", None, 100).unwrap();
        let (second, _, _) =
            db::add_or_restore_bookmark(&mut conn, "Second", "https://b.com", "", None, 100)
                .unwrap();

        let error =
            update_bookmark(&mut conn, second, None, Some("https://A.com"), None, 200).unwrap_err();

        assert_eq!(error, "Already saved as “First”");
        assert_eq!(bookmark_row(&conn, second).1, "https://b.com");
    }

    #[test]
    fn update_refuses_a_link_that_is_in_removed() {
        let mut conn = database();
        let (deleted, _, _) =
            db::add_or_restore_bookmark(&mut conn, "Gone", "https://a.com", "", None, 100).unwrap();
        conn.execute(
            "UPDATE bookmarks SET deleted_at = 150 WHERE id = ?1",
            params![deleted],
        )
        .unwrap();
        let (live, _, _) =
            db::add_or_restore_bookmark(&mut conn, "Live", "https://b.com", "", None, 100).unwrap();

        let error =
            update_bookmark(&mut conn, live, None, Some("https://a.com"), None, 200).unwrap_err();

        assert_eq!(
            error,
            "That link is in Removed. Restore it or delete it permanently first"
        );
    }

    #[test]
    fn update_rejects_an_empty_name_and_links_that_are_not_web_addresses() {
        let mut conn = database();
        let (id, _, _) =
            db::add_or_restore_bookmark(&mut conn, "Name", "https://a.com", "", None, 100).unwrap();

        assert_eq!(
            update_bookmark(&mut conn, id, Some("   "), None, None, 200).unwrap_err(),
            "Name cannot be empty"
        );
        assert_eq!(
            update_bookmark(&mut conn, id, None, Some("javascript:alert(1)"), None, 200)
                .unwrap_err(),
            "Only http and https links can be saved"
        );
        assert_eq!(bookmark_row(&conn, id).0, "Name");
    }

    #[test]
    fn update_reports_a_bookmark_that_does_not_exist() {
        let mut conn = database();
        assert_eq!(
            update_bookmark(&mut conn, 999, Some("x"), None, None, 1).unwrap_err(),
            MISSING_BOOKMARK
        );
    }

    #[test]
    fn folder_names_are_trimmed_and_required() {
        let conn = database();

        assert_eq!(
            create_folder(&conn, "   ", None, 1).unwrap_err(),
            "Folder name cannot be empty"
        );
        let work = create_folder(&conn, "  Work ", None, 1).unwrap();
        let home = create_folder(&conn, "Home", None, 2).unwrap();

        let names: Vec<(String, i64)> = conn
            .prepare("SELECT name, position FROM folders ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            names,
            vec![("Work".to_string(), 0), ("Home".to_string(), 1)]
        );

        assert_eq!(
            rename_folder(&conn, work, "", 3).unwrap_err(),
            "Folder name cannot be empty"
        );
        assert_eq!(
            rename_folder(&conn, 999, "Renamed", 3).unwrap_err(),
            MISSING_FOLDER
        );
        rename_folder(&conn, home, "Family", 3).unwrap();
        assert_eq!(folder_updated_at(&conn, home), 3);
    }

    #[test]
    fn moving_a_bookmark_touches_both_folders() {
        let mut conn = database();
        let work = create_folder(&conn, "Work", None, 0).unwrap();
        let home = create_folder(&conn, "Home", None, 0).unwrap();
        let (id, _, _) =
            db::add_or_restore_bookmark(&mut conn, "Link", "https://a.com", "", Some(work), 100)
                .unwrap();

        move_bookmark(&mut conn, id, Some(home), 500).unwrap();

        let folder_id: Option<i64> = conn
            .query_row(
                "SELECT folder_id FROM bookmarks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(folder_id, Some(home));
        assert_eq!(folder_updated_at(&conn, work), 500);
        assert_eq!(folder_updated_at(&conn, home), 500);

        move_bookmark(&mut conn, id, None, 600).unwrap();
        assert_eq!(folder_updated_at(&conn, home), 600);
    }

    #[test]
    fn deleting_a_folder_removes_its_subfolders_and_unfiles_its_bookmarks() {
        let mut conn = database();
        let parent = create_folder(&conn, "Parent", None, 0).unwrap();
        let child = create_folder(&conn, "Child", Some(parent), 0).unwrap();
        let (id, _, _) =
            db::add_or_restore_bookmark(&mut conn, "Link", "https://a.com", "", Some(child), 100)
                .unwrap();

        delete_folder(&mut conn, parent, 300).unwrap();

        let folders: i64 = conn
            .query_row("SELECT COUNT(*) FROM folders", [], |row| row.get(0))
            .unwrap();
        let folder_id: Option<i64> = conn
            .query_row(
                "SELECT folder_id FROM bookmarks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(folders, 0);
        assert_eq!(folder_id, None);
    }

    #[test]
    fn deleting_a_missing_folder_reports_it() {
        let mut conn = database();
        assert_eq!(
            delete_folder(&mut conn, 999, 1).unwrap_err(),
            MISSING_FOLDER
        );
    }

    #[test]
    fn subfolders_cannot_be_shown_in_browsers() {
        let mut conn = database();
        add_source(&conn, 1);
        let parent = create_folder(&conn, "Parent", None, 0).unwrap();
        let child = create_folder(&conn, "Child", Some(parent), 0).unwrap();

        assert_eq!(
            set_folder_targets(&mut conn, child, &[1]).unwrap_err(),
            "Only top-level folders can be shown in browsers"
        );
    }

    #[test]
    fn dropping_a_browser_keeps_a_written_target_for_removal_and_deletes_an_unwritten_one() {
        let mut conn = database();
        add_source(&conn, 1);
        add_source(&conn, 2);
        let folder = create_folder(&conn, "Work", None, 0).unwrap();

        set_folder_targets(&mut conn, folder, &[1, 2]).unwrap();
        conn.execute(
            "UPDATE folder_targets SET external_id = 'guid-2' WHERE source_id = 2",
            [],
        )
        .unwrap();

        set_folder_targets(&mut conn, folder, &[1]).unwrap();
        let states: Vec<(i64, String)> = conn
            .prepare("SELECT source_id, state FROM folder_targets WHERE folder_id = ?1 ORDER BY source_id")
            .unwrap()
            .query_map(params![folder], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            states,
            vec![(1, "active".to_string()), (2, "remove".to_string())]
        );

        set_folder_targets(&mut conn, folder, &[]).unwrap();
        let remaining: Vec<(i64, String)> = conn
            .prepare("SELECT source_id, state FROM folder_targets WHERE folder_id = ?1")
            .unwrap()
            .query_map(params![folder], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(remaining, vec![(2, "remove".to_string())]);
    }

    #[test]
    fn library_targets_are_chosen_per_browser() {
        let mut conn = database();
        add_source(&conn, 1);

        set_library_targets(&mut conn, &[1]).unwrap();
        let kind: String = conn
            .query_row(
                "SELECT kind FROM folder_targets WHERE source_id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kind, "library");

        set_library_targets(&mut conn, &[]).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM folder_targets", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}
