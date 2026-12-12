//! The app and row files: the daemon's writes to `apps/` and `rows.json` (also used by
//! `launcherctl apps`). Every change reads `rows.json` and checks the changed rows first, so a file
//! that does not read, or would not save, stops it before anything is written, instead of leaving
//! an app with no tile or a tile with no app.

use launcher_core::apps::{AppEntry, RowsFile, is_valid_id};
use launcher_core::config::{ConfigPaths, read_json, write_json};

/// Puts `id` at the end of `row_id` (the first row when absent or unknown); with no rows at all it
/// becomes the only row, and the file's other choices (the Recently used row) stay. An app already
/// in a row keeps its place.
pub fn place_in_row(rows: &mut RowsFile, id: &str, row_id: Option<&str>) {
    if rows.rows.iter().any(|r| r.apps.iter().any(|a| a == id)) {
        return;
    }
    let at = row_id.and_then(|r| rows.rows.iter().position(|row| row.id == r)).unwrap_or(0);
    match rows.rows.get_mut(at) {
        Some(row) => row.apps.push(id.to_string()),
        None => rows.rows = RowsFile::single_row(vec![id.to_string()]).rows,
    }
}

/// `rows.json`, or `None` when there is none (every app shows then).
fn read_rows(paths: &ConfigPaths) -> Result<Option<RowsFile>, String> {
    read_json::<RowsFile>(&paths.rows_file()).map_err(|e| format!("rows.json could not be read: {e}"))
}

/// Writes an app's file. A new app also gets a place at the end of the first
/// row of `rows.json`, so its tile shows (an app in no row has no tile). An
/// app that already had a file keeps its place, or its absence from the rows.
/// Without a `rows.json` every app is shown already, so none is written.
pub fn save_app_files(paths: &ConfigPaths, app: &AppEntry) -> Result<(), String> {
    let is_new = !paths.app_file(&app.id).exists();
    let rows =
        if is_new { read_rows(paths).map_err(|e| format!("its tile could not be put in a row ({e})"))? } else { None };
    let Some(mut rows) = rows else { return paths.save_app(app) };
    if rows.rows.iter().any(|r| r.apps.contains(&app.id)) {
        return paths.save_app(app);
    }
    place_in_row(&mut rows, &app.id, None);
    // Checked before the app file is written: both are written, or neither.
    check_rows(&rows).map_err(|e| format!("its tile could not be put in a row ({e})"))?;
    paths.save_app(app)?;
    save_rows(paths, &rows)
}

/// Removes an app's file and its place in `rows.json`. A `rows.json` that does not read stops it
/// before the file is removed, so no tile is left pointing at nothing. The rows are written first:
/// when that write fails the app is still there, as the refusal says; when the file then fails to
/// go, the app only loses its tile.
pub fn remove_app_files(paths: &ConfigPaths, id: &str) -> Result<(), String> {
    // An ID from outside (the UI pipe, `launcherctl`) is a file name: never a path.
    if !is_valid_id(id) {
        return Err(format!("there is no app called {id}"));
    }
    let file = paths.app_file(id);
    if !file.exists() {
        return Err(format!("there is no app called {id}"));
    }
    let mut rows = read_rows(paths)?;
    if let Some(rows) = &mut rows {
        for row in &mut rows.rows {
            row.apps.retain(|a| a != id);
        }
        // Checked before the file goes: both change, or neither.
        check_rows(rows)?;
    }
    if let Some(rows) = rows {
        save_rows(paths, &rows)?;
    }
    std::fs::remove_file(&file).map_err(|e| e.to_string())
}

/// The tile menu's Rename: the app file with a new name (trimmed).
pub fn rename_app(paths: &ConfigPaths, id: &str, name: &str) -> Result<(), String> {
    if !is_valid_id(id) {
        return Err(format!("there is no app called {id}"));
    }
    let (apps, _) = paths.load_apps().map_err(|e| e.to_string())?;
    let mut app = apps.into_iter().find(|a| a.id == id).ok_or_else(|| format!("there is no app called {id}"))?;
    app.name = name.trim().to_string();
    paths.save_app(&app)
}

/// The tile menu's Rename this row: rows.json with a new title (trimmed).
pub fn rename_row(paths: &ConfigPaths, id: &str, title: &str) -> Result<(), String> {
    edit_rows(paths, |rows| {
        let row = rows.rows.iter_mut().find(|r| r.id == id).ok_or_else(|| format!("there is no row called {id}"))?;
        row.title = title.trim().to_string();
        Ok(())
    })
}

/// Reads rows.json (or the default one row), applies `change` and saves it.
pub fn edit_rows(paths: &ConfigPaths, change: impl FnOnce(&mut RowsFile) -> Result<(), String>) -> Result<(), String> {
    edit_rows_shown(paths, |rows, _| change(rows))
}

/// `edit_rows`, and the change is told which app IDs home shows (those
/// whose app file loads): moves step over the rest.
pub fn edit_rows_shown(
    paths: &ConfigPaths,
    change: impl FnOnce(&mut RowsFile, &dyn Fn(&str) -> bool) -> Result<(), String>,
) -> Result<(), String> {
    let (apps, _) = paths.load_apps().map_err(|e| e.to_string())?;
    let mut rows = paths.load_rows(&apps).map_err(|e| e.to_string())?;
    change(&mut rows, &|id: &str| apps.iter().any(|a| a.id == id))?;
    save_rows(paths, &rows)
}

/// Whether `rows` would save (`save_rows` checks the same), as a sentence.
pub fn check_rows(rows: &RowsFile) -> Result<(), String> {
    rows.validate().map_err(|p| format!("rows.json would not be valid: {}", p.join("; ")))
}

pub fn save_rows(paths: &ConfigPaths, rows: &RowsFile) -> Result<(), String> {
    check_rows(rows)?;
    write_json(&paths.rows_file(), rows).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use launcher_core::apps::Launch;

    fn paths(name: &str) -> (std::path::PathBuf, ConfigPaths) {
        let dir = std::env::temp_dir().join(format!("tvl-registry-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = ConfigPaths::new(&dir);
        (dir, paths)
    }

    fn app(id: &str) -> AppEntry {
        AppEntry {
            schema: 1,
            id: id.into(),
            name: id.into(),
            launch: Launch::Program { command: format!("{id}.exe"), args: vec![], working_dir: None },
            icon: Default::default(),
            tile: Default::default(),
            fullscreen: Default::default(),
            keep_open: false,
            start_hidden: false,
        }
    }

    #[test]
    fn an_id_that_is_a_path_removes_and_renames_nothing() {
        let (dir, paths) = paths("path-id");
        std::fs::write(paths.config_file(), "{}").unwrap();
        std::fs::create_dir_all(paths.apps_dir()).unwrap();
        for id in ["../config", "..\\config", "", "Kodi"] {
            assert!(remove_app_files(&paths, id).is_err(), "{id:?}");
            assert!(rename_app(&paths, id, "x").is_err(), "{id:?}");
        }
        assert!(paths.config_file().exists(), "config.json is still there");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_app_is_not_written_when_rows_json_does_not_read() {
        let (dir, paths) = paths("save");
        std::fs::write(paths.rows_file(), "{ broken").unwrap();
        let error = save_app_files(&paths, &app("kodi")).unwrap_err();
        assert!(error.contains("rows.json could not be read"), "{error}");
        assert!(!paths.app_file("kodi").exists(), "no app file without a tile");
        assert_eq!(std::fs::read_to_string(paths.rows_file()).unwrap(), "{ broken", "rows.json left alone");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn removing_an_app_is_refused_when_rows_json_does_not_read() {
        let (dir, paths) = paths("remove");
        paths.save_app(&app("kodi")).unwrap();
        std::fs::write(paths.rows_file(), "{ broken").unwrap();
        let error = remove_app_files(&paths, "kodi").unwrap_err();
        assert!(error.contains("rows.json could not be read"), "{error}");
        assert!(paths.app_file("kodi").exists(), "the app stays until its tile can go too");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn removing_an_app_takes_its_tile_out_of_every_row() {
        let (dir, paths) = paths("remove-ok");
        paths.save_app(&app("kodi")).unwrap();
        save_rows(&paths, &RowsFile::single_row(vec!["kodi".into()])).unwrap();
        remove_app_files(&paths, "kodi").unwrap();
        assert!(!paths.app_file("kodi").exists());
        let rows: RowsFile = read_json(&paths.rows_file()).unwrap().unwrap();
        assert!(rows.rows.iter().all(|r| r.apps.is_empty()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Second review 12 December, #6: when `rows.json` cannot be written, the
    /// app is not removed either, as the refusal says.
    #[test]
    fn an_app_stays_when_its_rows_cannot_be_written() {
        let (dir, paths) = paths("remove-locked");
        paths.save_app(&app("kodi")).unwrap();
        save_rows(&paths, &RowsFile::single_row(vec!["kodi".into()])).unwrap();
        let mut locked = std::fs::metadata(paths.rows_file()).unwrap().permissions();
        locked.set_readonly(true);
        std::fs::set_permissions(paths.rows_file(), locked.clone()).unwrap();
        let result = remove_app_files(&paths, "kodi");
        #[allow(clippy::permissions_set_readonly_false)]
        locked.set_readonly(false);
        std::fs::set_permissions(paths.rows_file(), locked).unwrap();
        assert!(result.is_err(), "the write was refused");
        assert!(paths.app_file("kodi").exists(), "so the app is still there");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Review 12 December, #5: a rows.json that reads but would not save (a row
    /// with no title, edited by hand) stops the change before the app file
    /// is written or removed.
    #[test]
    fn a_rows_json_that_would_not_save_stops_the_change_first() {
        let (dir, paths) = paths("invalid");
        let invalid = r#"{"schema":1,"rows":[{"id":"watch","title":"","apps":["kodi"]}]}"#;
        std::fs::write(paths.rows_file(), invalid).unwrap();
        assert!(save_app_files(&paths, &app("vlc")).is_err());
        assert!(!paths.app_file("vlc").exists(), "no app file without a tile");
        paths.save_app(&app("kodi")).unwrap();
        assert!(remove_app_files(&paths, "kodi").is_err());
        assert!(paths.app_file("kodi").exists(), "no tile left pointing at nothing");
        assert_eq!(std::fs::read_to_string(paths.rows_file()).unwrap(), invalid, "rows.json left alone");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Review 12 December, #5: the first app in a file with no rows keeps the
    /// file's other choices (the Recently used row).
    #[test]
    fn a_first_row_keeps_the_files_other_choices() {
        let mut rows = RowsFile { rows: vec![], recently_used: true, ..RowsFile::single_row(vec![]) };
        place_in_row(&mut rows, "d", None);
        assert_eq!(rows.rows.len(), 1);
        assert_eq!(rows.rows[0].apps, ["d"]);
        assert!(rows.recently_used, "Recently used stays on");
    }

    /// Mutation-testing gaps: Rename changes only the named app or row, and
    /// a rows change is told which tiles home shows (those whose file loads).
    #[test]
    fn renames_touch_only_their_own_app_or_row() {
        let (dir, paths) = paths("rename");
        paths.save_app(&app("kodi")).unwrap();
        paths.save_app(&app("vlc")).unwrap();
        let mut rows = RowsFile::single_row(vec!["kodi".into(), "ghost".into()]);
        rows.add_row("Games").unwrap();
        rows.rows[1].apps.push("vlc".into());
        save_rows(&paths, &rows).unwrap();

        rename_app(&paths, "vlc", "  VLC player ").unwrap();
        let (apps, _) = paths.load_apps().unwrap();
        let name = |id: &str| apps.iter().find(|a| a.id == id).unwrap().name.clone();
        assert_eq!((name("vlc"), name("kodi")), ("VLC player".into(), "kodi".into()));
        assert!(rename_app(&paths, "nope", "x").is_err());

        rename_row(&paths, "games", " Play ").unwrap();
        let saved: RowsFile = read_json(&paths.rows_file()).unwrap().unwrap();
        assert_eq!((saved.rows[0].title.as_str(), saved.rows[1].title.as_str()), ("Watch", "Play"));
        assert!(rename_row(&paths, "nope", "x").is_err());

        let mut seen = Vec::new();
        edit_rows_shown(&paths, |_, shown| {
            seen = ["kodi", "vlc", "ghost"].map(shown).to_vec();
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, [true, true, false], "a tile with no app file is not shown");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_place_in_a_row_is_given_once() {
        let mut rows = RowsFile::single_row(vec!["a".into()]);
        place_in_row(&mut rows, "b", None);
        place_in_row(&mut rows, "b", None);
        assert_eq!(rows.rows[0].apps, ["a", "b"]);
        place_in_row(&mut rows, "c", Some("no-such-row"));
        assert_eq!(rows.rows[0].apps, ["a", "b", "c"], "an unknown row means the first");
        let mut empty = RowsFile { rows: vec![], ..rows.clone() };
        place_in_row(&mut empty, "d", None);
        assert_eq!(empty.rows.len(), 1);
        assert_eq!(empty.rows[0].apps, ["d"]);
    }
}
