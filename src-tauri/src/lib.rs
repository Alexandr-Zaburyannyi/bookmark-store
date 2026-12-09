use rusqlite::params;
use serde::Serialize;
use tauri::Manager;
use tauri_plugin_opener::OpenerExt;
mod db;
mod library;
mod queries;
mod sync;
mod url_key;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AddBookmarkResult {
    id: i64,
    name: String,
    outcome: db::AddOutcome,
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

    Ok(AddBookmarkResult { id, name, outcome })
}

#[tauri::command]
fn get_bookmarks() -> Result<Vec<queries::BookmarkDto>, String> {
    let conn = db::connect_to_db().map_err(|e| e.to_string())?;
    queries::bookmarks(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
fn update_bookmark(
    name: Option<String>,
    description: Option<String>,
    bookmark_id: i64,
) -> Result<(), String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    library::update_bookmark(
        &mut conn,
        bookmark_id,
        name.as_deref(),
        description.as_deref(),
        url_key::now_ms(),
    )
}

#[tauri::command]
fn delete_bookmark(bookmark_id: i64) -> Result<i64, String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    library::delete_bookmark(&mut conn, bookmark_id, url_key::now_ms())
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

#[tauri::command]
fn list_folders() -> Result<Vec<queries::FolderDto>, String> {
    let conn = db::connect_to_db().map_err(|e| e.to_string())?;
    queries::folders(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
fn create_folder(name: String, parent_id: Option<i64>) -> Result<queries::FolderDto, String> {
    let conn = db::connect_to_db().map_err(|e| e.to_string())?;
    let id = library::create_folder(&conn, &name, parent_id, url_key::now_ms())?;

    queries::folders(&conn)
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

fn ensure_all_writable(conn: &rusqlite::Connection, source_ids: &[i64]) -> Result<(), String> {
    source_ids
        .iter()
        .try_for_each(|source_id| ensure_not_encrypted(conn, *source_id))
}

#[tauri::command]
fn set_folder_targets(folder_id: i64, source_ids: Vec<i64>) -> Result<(), String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    ensure_all_writable(&conn, &source_ids)?;
    library::set_folder_targets(&mut conn, folder_id, &source_ids)
}

/// Chooses the browser profiles that get the whole library as one "Bookmark Store" folder.
#[tauri::command]
fn set_library_targets(source_ids: Vec<i64>) -> Result<(), String> {
    let mut conn = db::connect_to_db().map_err(|e| e.to_string())?;
    ensure_all_writable(&conn, &source_ids)?;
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

#[tauri::command]
fn list_sources() -> Result<Vec<queries::SourceDto>, String> {
    let conn = db::connect_to_db().map_err(|e| e.to_string())?;

    let detected = sync::discover::detect();
    sync::upsert_sources(&conn, &detected).map_err(|e| e.to_string())?;

    queries::sources(&conn).map_err(|e| e.to_string())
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
