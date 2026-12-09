//! Copies browser folders into the app. Browsers are only a source here: once a folder exists in
//! the app, or a bookmark has been given its folder, sync never changes them again, so renames,
//! moves and deletes made in the app stick.

use super::{escape_segment, Entry};
use rusqlite::{params, Connection, OptionalExtension, Result};
use std::collections::{HashMap, HashSet};

/// Same-named folders from different browsers become one app folder, so the browser roots are
/// merged too: Chromium's bookmarks bar and Firefox's toolbar are the same place.
fn canonical_root(name: &str) -> Option<&'static str> {
    match name.to_lowercase().as_str() {
        "bookmarks bar" | "bookmarks toolbar" => Some("Bookmarks bar"),
        "bookmarks menu" => Some("Bookmarks menu"),
        "other bookmarks" => Some("Other bookmarks"),
        "mobile bookmarks" => Some("Mobile bookmarks"),
        _ => None,
    }
}

/// Splits a folder path at its unescaped `/`, undoing `escape_segment` on each name.
fn split_path(folder_path: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = folder_path.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                }
            }
            '/' => parts.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    parts.push(current);
    parts
}

/// The path as the person reads it: names joined with `/`, without the escapes.
pub fn display_path(folder_path: &str) -> String {
    if folder_path.is_empty() {
        return String::new();
    }
    split_path(folder_path).join("/")
}

/// Splits a browser folder path into the app folder names along it, root first.
pub fn segments(folder_path: &str) -> Vec<String> {
    if folder_path.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<String> = split_path(folder_path)
        .into_iter()
        .map(|part| {
            if part.trim().is_empty() {
                "Untitled".to_string()
            } else {
                part
            }
        })
        .collect();
    if let Some(root) = canonical_root(&parts[0]) {
        parts[0] = root.to_string();
    }
    parts
}

fn path_key(segments: &[String]) -> String {
    segments
        .iter()
        .map(|segment| escape_segment(segment))
        .collect::<Vec<_>>()
        .join("/")
        .to_lowercase()
}

/// `Some(Some(id))`: imported as folder `id`. `Some(None)`: imported, then deleted in the app.
fn mapped_folder(conn: &Connection, key: &str) -> Result<Option<Option<i64>>> {
    conn.query_row(
        "SELECT folder_id FROM folder_imports WHERE path_key = ?1;",
        params![key],
        |row| row.get(0),
    )
    .optional()
}

/// Returns the app folder for a browser path, creating any missing folders along it.
/// Returns None if the user deleted that folder, or one above it, in the app.
fn ensure_folder(conn: &Connection, segments: &[String], now: i64) -> Result<Option<i64>> {
    let mut parent: Option<i64> = None;
    for depth in 0..segments.len() {
        let key = path_key(&segments[..=depth]);
        let id = match mapped_folder(conn, &key)? {
            Some(Some(id)) => id,
            Some(None) => return Ok(None),
            None => {
                let position: i64 = conn.query_row(
                    "SELECT COALESCE(MAX(position), -1) + 1 FROM folders WHERE parent_id IS ?1;",
                    params![parent],
                    |row| row.get(0),
                )?;
                conn.execute(
                    "INSERT INTO folders (name, parent_id, position, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?4);",
                    params![segments[depth], parent, position, now],
                )?;
                let id = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO folder_imports (path_key, folder_id) VALUES (?1, ?2);",
                    params![key, id],
                )?;
                id
            }
        };
        parent = Some(id);
    }
    Ok(parent)
}

/// Creates app folders for every folder path this browser has bookmarks in, in browser order.
/// Folders the app published into this browser are skipped: they are copies of app folders.
pub fn import_paths(conn: &Connection, source_id: i64, entries: &[Entry], now: i64) -> Result<()> {
    let mut stmt = conn.prepare(
        "SELECT external_id FROM folder_targets WHERE source_id = ?1 AND external_id IS NOT NULL;",
    )?;
    let published: HashSet<String> = stmt
        .query_map(params![source_id], |row| row.get(0))?
        .collect::<Result<_>>()?;

    let mut seen: HashSet<&str> = HashSet::new();
    for entry in entries {
        if entry.folder_ids.iter().any(|id| published.contains(id)) {
            continue;
        }
        if seen.insert(entry.folder_path.as_str()) {
            ensure_folder(conn, &segments(&entry.folder_path), now)?;
        }
    }
    Ok(())
}

/// Files every bookmark that has not been given a folder yet into the folder it has in the
/// browsers. When browsers disagree, the most specific folder wins: a folder over a browser
/// root, then the folder holding the fewest bookmarks across all browsers (so `coding` beats an
/// "Imported From Firefox" archive of everything), then the deeper one, then the first source.
/// Returns how many bookmarks were filed.
pub fn file_new_bookmarks(conn: &mut Connection, now: i64) -> Result<i64> {
    let tx = conn.transaction()?;

    let mut folder_sizes: HashMap<String, HashSet<i64>> = HashMap::new();
    {
        let mut stmt =
            tx.prepare("SELECT bookmark_id, folder_path FROM bookmark_sources WHERE present = 1;")?;
        let mut all_rows = stmt.query([])?;
        while let Some(row) = all_rows.next()? {
            let path: String = row.get(1)?;
            folder_sizes
                .entry(path_key(&segments(&path)))
                .or_default()
                .insert(row.get(0)?);
        }
    }

    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare(
            "SELECT b.id, bs.folder_path
             FROM bookmarks b JOIN bookmark_sources bs ON bs.bookmark_id = b.id
             WHERE b.folder_assigned = 0 AND b.deleted_at IS NULL AND bs.present = 1
             ORDER BY b.id, bs.source_id, bs.id;",
        )?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_>>()?;
        rows
    };

    let mut filed = 0;
    let mut start = 0;
    while start < rows.len() {
        let bookmark_id = rows[start].0;
        let end = rows[start..]
            .iter()
            .position(|(id, _)| *id != bookmark_id)
            .map_or(rows.len(), |offset| start + offset);

        let mut candidates: Vec<Vec<String>> = rows[start..end]
            .iter()
            .map(|(_, path)| segments(path))
            .filter(|segments| !segments.is_empty())
            .collect();
        // Stable sort, so otherwise equal candidates keep source order.
        candidates.sort_by_key(|segments| {
            let size = folder_sizes
                .get(&path_key(segments))
                .map_or(0, HashSet::len);
            (segments.len() == 1, size, std::cmp::Reverse(segments.len()))
        });

        let mut folder_id = None;
        let mut deleted_in_app = false;
        for candidate in &candidates {
            match mapped_folder(&tx, &path_key(candidate))? {
                Some(Some(id)) => {
                    folder_id = Some(id);
                    break;
                }
                Some(None) => deleted_in_app = true,
                None => {}
            }
        }

        if let Some(id) = folder_id {
            tx.execute(
                "UPDATE bookmarks SET folder_id = ?1, folder_assigned = 1 WHERE id = ?2;",
                params![id, bookmark_id],
            )?;
            tx.execute(
                "UPDATE folders SET updated_at = ?1 WHERE id = ?2;",
                params![now, id],
            )?;
            filed += 1;
        } else if deleted_in_app {
            // Its folder was deleted in the app, so it stays Unfiled.
            tx.execute(
                "UPDATE bookmarks SET folder_assigned = 1 WHERE id = ?1;",
                params![bookmark_id],
            )?;
        }

        start = end;
    }

    tx.commit()?;
    Ok(filed)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_slash_inside_a_folder_name_does_not_add_a_level() {
        let path = format!("Bookmarks bar/{}", escape_segment(r"a/b\c"));

        assert_eq!(segments(&path), vec!["Bookmarks bar", r"a/b\c"]);
        assert_eq!(display_path(&path), r"Bookmarks bar/a/b\c");
        assert_ne!(
            path_key(&segments(&path)),
            path_key(&segments("Bookmarks bar/a/b"))
        );
    }

    use super::*;
    use crate::db::{initialize_db, migrate};

    fn migrated_database() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        initialize_db(&conn).unwrap();
        migrate(&mut conn).unwrap();
        conn.execute_batch(
            "INSERT INTO sources (id, path, family, browser, profile) VALUES
               (1, '/brave', 'chromium', 'Brave', 'Default'),
               (2, '/firefox', 'firefox', 'Firefox', 'default-release');",
        )
        .unwrap();
        conn
    }

    fn entry(path: &str, folder_ids: &[&str]) -> Entry {
        Entry {
            external_id: format!("e-{path}"),
            title: "t".into(),
            url: "https://a.com".into(),
            folder_path: path.into(),
            folder_ids: folder_ids.iter().map(|id| id.to_string()).collect(),
            added_at: None,
        }
    }

    fn folder_names(conn: &Connection) -> Vec<(String, Option<String>)> {
        let mut stmt = conn
            .prepare(
                "SELECT f.name, p.name FROM folders f LEFT JOIN folders p ON p.id = f.parent_id
                 ORDER BY f.id;",
            )
            .unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap()
    }

    fn add_bookmark_in(conn: &Connection, id: i64, rows: &[(i64, &str)]) {
        conn.execute(
            "INSERT INTO bookmarks (id, name, link, description) VALUES (?1, 'b', 'https://a.com', '');",
            params![id],
        )
        .unwrap();
        for (source_id, path) in rows {
            conn.execute(
                "INSERT INTO bookmark_sources (bookmark_id, source_id, external_id, title, folder_path, last_seen_at)
                 VALUES (?1, ?2, ?3, 't', ?4, 0);",
                params![id, source_id, format!("{id}-{source_id}"), path],
            )
            .unwrap();
        }
    }

    fn folder_of(conn: &Connection, bookmark_id: i64) -> (Option<String>, i64) {
        conn.query_row(
            "SELECT f.name, b.folder_assigned FROM bookmarks b LEFT JOIN folders f ON f.id = b.folder_id
             WHERE b.id = ?1;",
            params![bookmark_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    }

    #[test]
    fn merges_the_chromium_bar_and_the_firefox_toolbar_into_one_tree() {
        let conn = migrated_database();
        import_paths(&conn, 1, &[entry("Bookmarks bar/coding", &["c1"])], 0).unwrap();
        import_paths(
            &conn,
            2,
            &[
                entry("Bookmarks Toolbar/Coding", &["f1"]),
                entry("Bookmarks Toolbar/university", &["f2"]),
                entry("Bookmarks Menu", &[]),
            ],
            0,
        )
        .unwrap();

        assert_eq!(
            folder_names(&conn),
            vec![
                ("Bookmarks bar".into(), None),
                ("coding".into(), Some("Bookmarks bar".into())),
                ("university".into(), Some("Bookmarks bar".into())),
                ("Bookmarks menu".into(), None),
            ]
        );
    }

    #[test]
    fn skips_folders_the_app_published_into_the_browser() {
        let conn = migrated_database();
        conn.execute_batch(
            "INSERT INTO folders (id, name, created_at, updated_at) VALUES (1, 'Work', 0, 0);
             INSERT INTO folder_targets (folder_id, source_id, external_id) VALUES (1, 1, 'published');",
        )
        .unwrap();

        import_paths(
            &conn,
            1,
            &[entry("Bookmarks bar/Work/Docs", &["published", "docs"])],
            0,
        )
        .unwrap();

        assert_eq!(folder_names(&conn), vec![("Work".into(), None)]);
    }

    #[test]
    fn a_folder_deleted_in_the_app_is_not_recreated() {
        let mut conn = migrated_database();
        import_paths(&conn, 1, &[entry("Bookmarks bar/coding", &["c1"])], 0).unwrap();
        conn.execute("DELETE FROM folders WHERE name = 'Bookmarks bar';", [])
            .unwrap();

        import_paths(
            &conn,
            1,
            &[entry("Bookmarks bar/coding/rust", &["c1", "r1"])],
            0,
        )
        .unwrap();
        assert!(folder_names(&conn).is_empty());

        add_bookmark_in(&conn, 1, &[(1, "Bookmarks bar/coding")]);
        file_new_bookmarks(&mut conn, 0).unwrap();
        assert_eq!(folder_of(&conn, 1), (None, 1));
    }

    #[test]
    fn a_renamed_folder_keeps_receiving_its_browser_bookmarks() {
        let mut conn = migrated_database();
        import_paths(&conn, 1, &[entry("Bookmarks bar/coding", &["c1"])], 0).unwrap();
        conn.execute("UPDATE folders SET name = 'Dev' WHERE name = 'coding';", [])
            .unwrap();

        import_paths(&conn, 1, &[entry("Bookmarks bar/coding", &["c1"])], 0).unwrap();
        add_bookmark_in(&conn, 1, &[(1, "Bookmarks bar/coding")]);
        file_new_bookmarks(&mut conn, 0).unwrap();

        assert_eq!(folder_names(&conn).len(), 2);
        assert_eq!(folder_of(&conn, 1), (Some("Dev".into()), 1));
    }

    #[test]
    fn prefers_a_folder_over_a_browser_root() {
        let mut conn = migrated_database();
        import_paths(&conn, 1, &[entry("Bookmarks bar", &[])], 0).unwrap();
        import_paths(&conn, 2, &[entry("Bookmarks Toolbar/articles", &["a1"])], 0).unwrap();
        add_bookmark_in(
            &conn,
            1,
            &[(1, "Bookmarks bar"), (2, "Bookmarks Toolbar/articles")],
        );

        assert_eq!(file_new_bookmarks(&mut conn, 0).unwrap(), 1);
        assert_eq!(folder_of(&conn, 1), (Some("articles".into()), 1));
    }

    #[test]
    fn prefers_a_small_curated_folder_over_a_large_imported_archive() {
        let mut conn = migrated_database();
        import_paths(
            &conn,
            1,
            &[
                entry("Bookmarks bar/coding", &["c1"]),
                entry("Bookmarks bar/Imported/Toolbar", &["i1", "t1"]),
            ],
            0,
        )
        .unwrap();
        add_bookmark_in(
            &conn,
            1,
            &[
                (1, "Bookmarks bar/Imported/Toolbar"),
                (2, "Bookmarks Toolbar/coding"),
            ],
        );
        add_bookmark_in(&conn, 2, &[(1, "Bookmarks bar/Imported/Toolbar")]);
        add_bookmark_in(&conn, 3, &[(1, "Bookmarks bar/Imported/Toolbar")]);

        file_new_bookmarks(&mut conn, 0).unwrap();
        assert_eq!(folder_of(&conn, 1), (Some("coding".into()), 1));
        assert_eq!(folder_of(&conn, 2), (Some("Toolbar".into()), 1));
    }

    #[test]
    fn never_moves_a_bookmark_that_already_has_its_place() {
        let mut conn = migrated_database();
        import_paths(&conn, 1, &[entry("Bookmarks bar/coding", &["c1"])], 0).unwrap();
        add_bookmark_in(&conn, 1, &[(1, "Bookmarks bar/coding")]);
        conn.execute("UPDATE bookmarks SET folder_assigned = 1 WHERE id = 1;", [])
            .unwrap();

        assert_eq!(file_new_bookmarks(&mut conn, 0).unwrap(), 0);
        assert_eq!(folder_of(&conn, 1), (None, 1));
    }
}
