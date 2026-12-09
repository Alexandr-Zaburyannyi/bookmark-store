//! The read side: what the window shows. Each function turns rows into the structs the frontend
//! receives, so lib.rs only opens the database and calls them.

use crate::db::{TargetKind, TargetState};
use crate::sync;
use crate::sync::writeback::{
    is_library_out_of_date, is_out_of_date, library_hash, subtree_updated_at,
};
use rusqlite::{params, Connection, Result};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkSourceDto {
    source_id: i64,
    browser: String,
    profile: String,
    folder_path: String,
    present: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkDto {
    id: i64,
    name: String,
    link: String,
    description: String,
    created_at: i64,
    folder_id: Option<i64>,
    deleted_at: Option<i64>,
    sources: Vec<BookmarkSourceDto>,
}

pub fn bookmarks(conn: &Connection) -> Result<Vec<BookmarkDto>> {
    let mut sources_by_bookmark: HashMap<i64, Vec<BookmarkSourceDto>> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT bs.bookmark_id, bs.source_id, s.browser, s.profile, bs.folder_path, bs.present
         FROM bookmark_sources bs
         JOIN sources s ON s.id = bs.source_id;",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            BookmarkSourceDto {
                source_id: row.get(1)?,
                browser: row.get(2)?,
                profile: row.get(3)?,
                folder_path: sync::folders::display_path(&row.get::<_, String>(4)?),
                present: row.get::<_, i64>(5)? != 0,
            },
        ))
    })?;
    for row in rows {
        let (bookmark_id, source) = row?;
        sources_by_bookmark
            .entry(bookmark_id)
            .or_default()
            .push(source);
    }

    let mut stmt = conn.prepare(
        "SELECT id, name, link, description, created_at, folder_id, deleted_at
         FROM bookmarks
         ORDER BY created_at DESC, id DESC;",
    )?;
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
        })?
        .collect::<Result<Vec<_>>>()?;
    Ok(bookmarks)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderTargetDto {
    source_id: i64,
    state: TargetState,
    last_pushed_at: Option<i64>,
    last_error: Option<String>,
    out_of_date: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderDto {
    pub id: i64,
    name: String,
    parent_id: Option<i64>,
    position: i64,
    bookmark_count: i64,
    targets: Vec<FolderTargetDto>,
}

pub fn folders(conn: &Connection) -> Result<Vec<FolderDto>> {
    let subtree = subtree_updated_at(conn)?;

    let mut targets_by_folder: HashMap<i64, Vec<FolderTargetDto>> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT folder_id, source_id, state, last_pushed_at, last_error
         FROM folder_targets WHERE folder_id IS NOT NULL ORDER BY source_id;",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, TargetState>(2)?,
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

    let mut stmt = conn.prepare(
        "SELECT f.id, f.name, f.parent_id, f.position,
                (SELECT COUNT(*) FROM bookmarks b
                 WHERE b.folder_id = f.id AND b.deleted_at IS NULL)
         FROM folders f
         ORDER BY f.position, f.id;",
    )?;
    let folders = stmt
        .query_map([], |row| {
            let id: i64 = row.get(0)?;
            Ok(FolderDto {
                id,
                name: row.get(1)?,
                parent_id: row.get(2)?,
                position: row.get(3)?,
                bookmark_count: row.get(4)?,
                targets: targets_by_folder.remove(&id).unwrap_or_default(),
            })
        })?
        .collect::<Result<Vec<_>>>()?;
    Ok(folders)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceDto {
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
    conn: &Connection,
    source_id: i64,
    subtree: &HashMap<i64, i64>,
    library_hash: &str,
) -> Result<i64> {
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
            row.get::<_, TargetState>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, TargetKind>(3)?,
            row.get::<_, Option<String>>(4)?,
        ))
    })?;
    for row in rows {
        let (folder_id, state, last_pushed_at, kind, pushed_hash) = row?;
        let pending = match folder_id {
            _ if state == TargetState::Remove => true,
            None if kind == TargetKind::Library => {
                is_library_out_of_date(last_pushed_at, pushed_hash.as_deref(), library_hash)
            }
            None => true,
            Some(id) => is_out_of_date(last_pushed_at, subtree.get(&id).copied().unwrap_or(0)),
        };
        if pending {
            count += 1;
        }
    }
    Ok(count)
}

/// Every known source with its counts and what is waiting to be written to it. The caller refreshes
/// the detected sources first.
pub fn sources(conn: &Connection) -> Result<Vec<SourceDto>> {
    let subtree = subtree_updated_at(conn)?;
    let library_hash = library_hash(conn)?;

    let mut stmt = conn.prepare(
        "SELECT source_id FROM folder_targets WHERE kind = 'library' AND state = 'active';",
    )?;
    let sends_library = stmt
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<Result<Vec<_>>>()?;

    let mut stmt = conn.prepare(
        "SELECT
           s.id, s.browser, s.profile, s.family, s.path, s.last_synced_at, s.last_error,
           COALESCE(SUM(CASE WHEN bs.present = 1 THEN 1 ELSE 0 END), 0) AS present_count,
           COALESCE(SUM(CASE WHEN bs.present = 0 THEN 1 ELSE 0 END), 0) AS removed_count
         FROM sources s
         LEFT JOIN bookmark_sources bs ON bs.source_id = s.id
         GROUP BY s.id
         ORDER BY s.browser, s.profile;",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })?
        .collect::<Result<Vec<_>>>()?;

    rows.into_iter()
        .map(
            |(
                id,
                browser,
                profile,
                family,
                path,
                last_synced_at,
                last_error,
                present_count,
                removed_count,
            )| {
                Ok(SourceDto {
                    writability: sync::writable::check(&family, Path::new(&path))
                        .as_str()
                        .to_string(),
                    pending_count: pending_count(conn, id, &subtree, &library_hash)?,
                    sends_library: sends_library.contains(&id),
                    id,
                    browser,
                    profile,
                    family,
                    path,
                    last_synced_at,
                    last_error,
                    present_count,
                    removed_count,
                })
            },
        )
        .collect()
}
