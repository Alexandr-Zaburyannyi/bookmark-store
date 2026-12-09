use rusqlite::params;
use serde::Serialize;
use std::collections::HashMap;
use tauri::Manager;
use tauri_plugin_opener::OpenerExt;
mod db;
mod library;
mod sync;
mod url_key;

use sync::writeback::{is_library_out_of_date, is_out_of_date, library_hash, subtree_updated_at};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BookmarkSourceDto {
    source_id: i64,
    browser: String,
    profile: String,
    folder_path: String,
    present: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BookmarkDto {
    id: i64,
    name: String,
    link: String,
    description: String,
    created_at: i64,
    folder_id: Option<i64>,
    deleted_at: Option<i64>,
    sources: Vec<BookmarkSourceDto>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AddBookmarkResult {
    id: i64,
    name: String,
    outcome: String,
}

#[tauri::command]
fn add_bookmark(
    name: String,
    link: String,
    description: String,
    folder_id: Option<i64>,
) -> Result<AddBookmarkResult, String> {
    if link.trim().is_empty() {
        return Err("Link is required".to_string());
    }
    let link = url_key::web_link(&link)?;
    let name = match name.trim() {
        "" => link.as_str(),
        trimmed => trimmed,
    };

    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    let (id, name, outcome) = db::add_or_restore_bookmark(
        &mut conn,
        name,
        &link,
        description.trim(),
        folder_id,
        url_key::now_ms(),
    )
    .map_err(|e| e.to_string())?;

    Ok(AddBookmarkResult {
        id,
        name,
        outcome: outcome.as_str().to_string(),
    })
}

#[tauri::command]
fn get_bookmarks() -> Result<Vec<BookmarkDto>, String> {
    let conn = db::connect_to_db().map_err(|e| e.to_string())?;

    let mut sources_by_bookmark: HashMap<i64, Vec<BookmarkSourceDto>> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT bs.bookmark_id, bs.source_id, s.browser, s.profile, bs.folder_path, bs.present
                 FROM bookmark_sources bs
                 JOIN sources s ON s.id = bs.source_id;",
            )
            .map_err(|e| e.to_string())?;

        let rows = stmt
            .query_map([], |row| {
                let bookmark_id: i64 = row.get(0)?;
                Ok((
                    bookmark_id,
                    BookmarkSourceDto {
                        source_id: row.get(1)?,
                        browser: row.get(2)?,
                        profile: row.get(3)?,
                        folder_path: row.get(4)?,
                        present: row.get::<_, i64>(5)? != 0,
                    },
                ))
            })
            .map_err(|e| e.to_string())?;

        for row in rows {
            let (bookmark_id, source) = row.map_err(|e| e.to_string())?;
            sources_by_bookmark
                .entry(bookmark_id)
                .or_default()
                .push(source);
        }
    }

    let mut stmt = conn
        .prepare(
            "SELECT id, name, link, description, created_at, folder_id, deleted_at
             FROM bookmarks
             ORDER BY created_at DESC, id DESC;",
        )
        .map_err(|e| e.to_string())?;

    let bookmarks = stmt
        .query_map([], |row| {
            let id: i64 = row.get(0)?;
            Ok(BookmarkDto {
                id,
                name: row.get(1)?,
                link: row.get(2)?,
                description: row.get(3)?,
                created_at: row.get(4)?,
                folder_id: row.get(5)?,
                deleted_at: row.get(6)?,
                sources: sources_by_bookmark.remove(&id).unwrap_or_default(),
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<BookmarkDto>, _>>()
        .map_err(|e| e.to_string())?;

    Ok(bookmarks)
}

#[tauri::command]
fn update_bookmark(
    name: Option<String>,
    link: Option<String>,
    description: Option<String>,
    bookmark_id: i64,
) -> Result<(), String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    library::update_bookmark(
        &mut conn,
        bookmark_id,
        name.as_deref(),
        link.as_deref(),
        description.as_deref(),
        url_key::now_ms(),
    )
}

#[tauri::command]
fn delete_bookmark(bookmark_id: i64) -> Result<i64, String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    let now = url_key::now_ms();
    let tx = conn.transaction().map_err(|e| e.to_string())?;

    let rows_affected = tx
        .execute(
            "UPDATE bookmarks SET deleted_at = ?1 WHERE id = ?2 AND deleted_at IS NULL;",
            params![now, bookmark_id],
        )
        .map_err(|e| e.to_string())? as i64;

    if rows_affected > 0 {
        // Browsers still holding this bookmark get it removed on the next write-back.
        tx.execute(
            "UPDATE bookmark_sources SET pending_delete = 1
             WHERE bookmark_id = ?1 AND present = 1;",
            params![bookmark_id],
        )
        .map_err(|e| e.to_string())?;

        tx.execute(
            "UPDATE folders SET updated_at = ?1
             WHERE id = (SELECT folder_id FROM bookmarks WHERE id = ?2);",
            params![now, bookmark_id],
        )
        .map_err(|e| e.to_string())?;
    }

    tx.commit().map_err(|e| e.to_string())?;
    Ok(rows_affected)
}

#[tauri::command]
fn restore_bookmark(bookmark_id: i64) -> Result<String, String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    match db::restore_bookmark(&mut conn, bookmark_id, url_key::now_ms())
        .map_err(|e| e.to_string())?
    {
        db::RestoreOutcome::Restored(name) => Ok(name),
        db::RestoreOutcome::NotDeleted => Err("This bookmark is not in Removed".to_string()),
        db::RestoreOutcome::Duplicate => {
            Err("A saved bookmark already has this link, so this one cannot come back".to_string())
        }
    }
}

#[tauri::command]
fn purge_bookmark(bookmark_id: i64) -> Result<String, String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    match db::purge_bookmark(&mut conn, bookmark_id).map_err(|e| e.to_string())? {
        db::PurgeOutcome::Purged(name) => Ok(name),
        db::PurgeOutcome::NotDeleted => {
            Err("Only bookmarks in Removed can be deleted permanently".to_string())
        }
        db::PurgeOutcome::StillInBrowsers => Err(
            "This bookmark is still in a browser. Close it and sync, then try again".to_string(),
        ),
    }
}

/// Opens a saved link in the default browser. Only http and https links are passed on.
#[tauri::command]
fn open_link(app: tauri::AppHandle, link: String) -> Result<(), String> {
    let link = url_key::web_link(&link)?;
    app.opener()
        .open_url(link, None::<String>)
        .map_err(|e| e.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderTargetDto {
    source_id: i64,
    state: String,
    last_pushed_at: Option<i64>,
    last_error: Option<String>,
    out_of_date: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderDto {
    id: i64,
    name: String,
    parent_id: Option<i64>,
    position: i64,
    bookmark_count: i64,
    targets: Vec<FolderTargetDto>,
}

fn load_folders(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<FolderDto>> {
    let subtree = subtree_updated_at(conn)?;

    let mut targets_by_folder: HashMap<i64, Vec<FolderTargetDto>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT folder_id, source_id, state, last_pushed_at, last_error
             FROM folder_targets WHERE folder_id IS NOT NULL ORDER BY source_id;",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (folder_id, source_id, state, last_pushed_at, last_error) = row?;
            let out_of_date = is_out_of_date(
                last_pushed_at,
                subtree.get(&folder_id).copied().unwrap_or(0),
            );
            targets_by_folder
                .entry(folder_id)
                .or_default()
                .push(FolderTargetDto {
                    source_id,
                    state,
                    last_pushed_at,
                    last_error,
                    out_of_date,
                });
        }
    }

    let mut stmt = conn.prepare(
        "SELECT f.id, f.name, f.parent_id, f.position,
                (SELECT COUNT(*) FROM bookmarks b
                 WHERE b.folder_id = f.id AND b.deleted_at IS NULL)
         FROM folders f
         ORDER BY f.position, f.id;",
    )?;

    let folders = stmt
        .query_map([], |row| {
            Ok(FolderDto {
                id: row.get(0)?,
                name: row.get(1)?,
                parent_id: row.get(2)?,
                position: row.get(3)?,
                bookmark_count: row.get(4)?,
                targets: Vec::new(),
            })
        })?
        .collect::<rusqlite::Result<Vec<FolderDto>>>()?;

    Ok(folders
        .into_iter()
        .map(|mut folder| {
            folder.targets = targets_by_folder.remove(&folder.id).unwrap_or_default();
            folder
        })
        .collect())
}

#[tauri::command]
fn list_folders() -> Result<Vec<FolderDto>, String> {
    let conn = db::connect_to_db().map_err(|e| e.to_string())?;
    load_folders(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
fn create_folder(name: String, parent_id: Option<i64>) -> Result<FolderDto, String> {
    let conn = db::connect_to_db().map_err(|e| e.to_string())?;
    let id = library::create_folder(&conn, &name, parent_id, url_key::now_ms())?;

    load_folders(&conn)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|folder| folder.id == id)
        .ok_or_else(|| "folder disappeared after insert".to_string())
}

fn ensure_not_encrypted(conn: &rusqlite::Connection, source_id: i64) -> Result<(), String> {
    let (family, path): (String, String) = conn
        .query_row(
            "SELECT family, path FROM sources WHERE id = ?1;",
            params![source_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| e.to_string())?;
    if sync::writable::check(&family, std::path::Path::new(&path))
        == sync::writable::Writability::Encrypted
    {
        return Err("That browser profile uses encrypted bookmark storage".to_string());
    }
    Ok(())
}

#[tauri::command]
fn set_folder_targets(folder_id: i64, source_ids: Vec<i64>) -> Result<(), String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    for source_id in &source_ids {
        ensure_not_encrypted(&conn, *source_id)?;
    }
    library::set_folder_targets(&mut conn, folder_id, &source_ids)
}

/// Chooses the browser profiles that get the whole library as one "Bookmark Store" folder.
#[tauri::command]
fn set_library_targets(source_ids: Vec<i64>) -> Result<(), String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    for source_id in &source_ids {
        ensure_not_encrypted(&conn, *source_id)?;
    }
    library::set_library_targets(&mut conn, &source_ids)
}

#[tauri::command]
fn rename_folder(folder_id: i64, name: String) -> Result<(), String> {
    let conn = db::connect_to_db().map_err(|e| e.to_string())?;
    library::rename_folder(&conn, folder_id, &name, url_key::now_ms())
}

#[tauri::command]
fn delete_folder(folder_id: i64) -> Result<(), String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    library::delete_folder(&mut conn, folder_id, url_key::now_ms())
}

#[tauri::command]
fn move_bookmark(bookmark_id: i64, folder_id: Option<i64>) -> Result<(), String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    library::move_bookmark(&mut conn, bookmark_id, folder_id, url_key::now_ms())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceDto {
    id: i64,
    browser: String,
    profile: String,
    family: String,
    path: String,
    last_synced_at: Option<i64>,
    last_error: Option<String>,
    present_count: i64,
    removed_count: i64,
    writability: String,
    pending_count: i64,
    sends_library: bool,
}

/// Changes waiting to be written to this source's browser: bookmark deletes plus
/// folder targets that are being removed, orphaned, or out of date.
fn pending_count(
    conn: &rusqlite::Connection,
    source_id: i64,
    subtree: &HashMap<i64, i64>,
    library_hash: &str,
) -> rusqlite::Result<i64> {
    let mut count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM bookmark_sources
         WHERE source_id = ?1 AND pending_delete = 1 AND present = 1;",
        params![source_id],
        |row| row.get(0),
    )?;

    let mut stmt = conn.prepare(
        "SELECT folder_id, state, last_pushed_at, kind, pushed_hash
         FROM folder_targets WHERE source_id = ?1;",
    )?;
    let rows = stmt.query_map(params![source_id], |row| {
        Ok((
            row.get::<_, Option<i64>>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
        ))
    })?;
    for row in rows {
        let (folder_id, state, last_pushed_at, kind, pushed_hash) = row?;
        let pending = match folder_id {
            _ if state == "remove" => true,
            None if kind == "library" => {
                is_library_out_of_date(last_pushed_at, pushed_hash.as_deref(), library_hash)
            }
            None => true,
            Some(_) if state == "remove" => true,
            Some(id) => is_out_of_date(last_pushed_at, subtree.get(&id).copied().unwrap_or(0)),
        };
        if pending {
            count += 1;
        }
    }
    Ok(count)
}

#[tauri::command]
fn list_sources() -> Result<Vec<SourceDto>, String> {
    let conn = db::connect_to_db().map_err(|e| e.to_string())?;

    let detected = sync::discover::detect();
    sync::upsert_sources(&conn, &detected).map_err(|e| e.to_string())?;

    let mut stmt = conn
        .prepare(
            "SELECT
               s.id, s.browser, s.profile, s.family, s.path, s.last_synced_at, s.last_error,
               COALESCE(SUM(CASE WHEN bs.present = 1 THEN 1 ELSE 0 END), 0) AS present_count,
               COALESCE(SUM(CASE WHEN bs.present = 0 THEN 1 ELSE 0 END), 0) AS removed_count
             FROM sources s
             LEFT JOIN bookmark_sources bs ON bs.source_id = s.id
             GROUP BY s.id
             ORDER BY s.browser, s.profile;",
        )
        .map_err(|e| e.to_string())?;

    let sources = stmt
        .query_map([], |row| {
            Ok(SourceDto {
                id: row.get(0)?,
                browser: row.get(1)?,
                profile: row.get(2)?,
                family: row.get(3)?,
                path: row.get(4)?,
                last_synced_at: row.get(5)?,
                last_error: row.get(6)?,
                present_count: row.get(7)?,
                removed_count: row.get(8)?,
                writability: String::new(),
                pending_count: 0,
                sends_library: false,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<SourceDto>, _>>()
        .map_err(|e| e.to_string())?;

    let subtree = subtree_updated_at(&conn).map_err(|e| e.to_string())?;
    let library_hash = library_hash(&conn).map_err(|e| e.to_string())?;

    let mut library_sources: Vec<i64> = {
        let mut stmt = conn
            .prepare(
                "SELECT source_id FROM folder_targets WHERE kind = 'library' AND state = 'active';",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        rows
    };
    library_sources.sort_unstable();

    let mut sources = sources;
    for source in &mut sources {
        source.writability =
            sync::writable::check(&source.family, std::path::Path::new(&source.path))
                .as_str()
                .to_string();
        source.pending_count =
            pending_count(&conn, source.id, &subtree, &library_hash).map_err(|e| e.to_string())?;
        source.sends_library = library_sources.binary_search(&source.id).is_ok();
    }

    Ok(sources)
}

#[tauri::command]
async fn sync_bookmarks() -> Result<sync::SyncSummary, String> {
    // Sync reads and writes browser files, so it runs on a blocking thread and keeps the window
    // responsive.
    tauri::async_runtime::spawn_blocking(move || -> Result<sync::SyncSummary, String> {
        let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
        Ok(sync::sync_all(&mut conn))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            add_bookmark,
            get_bookmarks,
            update_bookmark,
            delete_bookmark,
            restore_bookmark,
            purge_bookmark,
            open_link,
            list_folders,
            create_folder,
            rename_folder,
            delete_folder,
            move_bookmark,
            set_folder_targets,
            set_library_targets,
            list_sources,
            sync_bookmarks
        ])
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .expect("could not resolve app data dir");
            std::fs::create_dir_all(&app_data_dir).expect("failed to create app data dir");
            db::set_db_path(app_data_dir.join("database.db"));
            sync::writeback::set_backup_dir(app_data_dir.join("browser-backups"));
            sync::firefox::set_scratch_dir(app_data_dir.join("scratch"));

            let mut conn = db::connect_to_db().expect("Database connection failed");
            db::initialize_db(&conn).expect("Database initialization failed");
            db::back_up_before_migrating(&conn, &app_data_dir.join("backups"))
                .expect("Could not back up the library before upgrading it");
            db::migrate(&mut conn).expect("Database migration failed");
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
