//! `launcherctl apps …` (launch-and-fullscreen agent): the tile files in the
//! config folder. The daemon re-reads them on `launcherctl`'s reload request
//! (control pipe, app-shell agent) or at its next start.

use launcher_core::apps::{
    APP_SCHEMA_VERSION, AppEntry, BrowserChoice, FullscreenMode, Launch, ProfileMode, UserAgent, WindowMode,
    is_valid_id,
};
use launcher_core::config::{ConfigPaths, read_json};

use crate::supervisor::{remove_app_files, save_app_files};

pub const HELP: &str = "  launcherctl apps list | add --url <address> --name <name> | remove <id>\n  launcherctl apps fullscreen <id> auto|f11|maximise|off";

pub fn run(args: &[String]) -> Result<(), String> {
    let paths = ConfigPaths::from_env().ok_or("the config folder is unknown: set TV_LAUNCHER_CONFIG or APPDATA")?;
    let text = run_with(&paths, args)?;
    print!("{text}");
    if args.first().is_some_and(|w| w != "list") {
        // `remove` also edits rows.json; the UI reloads rows with apps.
        super::daemon::tell_daemon(launcher_core::protocol::ConfigFile::Apps);
    }
    Ok(())
}

/// Runs one `apps` command against `paths` and returns what to print.
pub fn run_with(paths: &ConfigPaths, args: &[String]) -> Result<String, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["list"] => list(paths),
        ["add", rest @ ..] => add(paths, rest),
        ["remove", id] => {
            remove_app_files(paths, id)?;
            Ok(format!("removed {id}\n"))
        }
        ["fullscreen", id, mode] => set_fullscreen(paths, id, mode),
        _ => Err(format!("usage:\n{HELP}")),
    }
}

fn mode_name(mode: FullscreenMode) -> &'static str {
    match mode {
        FullscreenMode::Auto => "auto",
        FullscreenMode::SendF11 => "f11",
        FullscreenMode::MaximiseOnly => "maximise",
        FullscreenMode::Off => "off",
    }
}

fn parse_mode(word: &str) -> Result<FullscreenMode, String> {
    Ok(match word {
        "auto" => FullscreenMode::Auto,
        "f11" => FullscreenMode::SendF11,
        "maximise" | "maximize" => FullscreenMode::MaximiseOnly,
        "off" => FullscreenMode::Off,
        other => return Err(format!("\"{other}\" is not a fullscreen mode: use auto, f11, maximise or off")),
    })
}

fn list(paths: &ConfigPaths) -> Result<String, String> {
    let (apps, broken) = paths.load_apps().map_err(|e| e.to_string())?;
    let mut out = String::new();
    if apps.is_empty() {
        out.push_str("no apps yet: add one with launcherctl apps add --url <address> --name <name>\n");
    }
    for app in &apps {
        let what = match &app.launch {
            Launch::Website { url, .. } => format!("website {url}"),
            Launch::Program { command, .. } => format!("program {command}"),
            Launch::Shortcut { path } => format!("shortcut {path}"),
            Launch::StoreApp { app_user_model_id } => format!("store app {app_user_model_id}"),
        };
        out.push_str(&format!("{:<20} {:<24} fullscreen={:<8} {what}\n", app.id, app.name, mode_name(app.fullscreen)));
    }
    for b in broken {
        out.push_str(&format!("broken: {b}\n"));
    }
    Ok(out)
}

/// An ID from a name: lower-case letters and digits, words joined by `-`.
fn id_from_name(name: &str) -> String {
    let mut id = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            id.push(c);
        } else if !id.ends_with('-') && !id.is_empty() {
            id.push('-');
        }
    }
    let id: String = id.trim_end_matches('-').chars().take(36).collect();
    let id = id.trim_end_matches('-').to_string();
    if id.is_empty() { "app".into() } else { id }
}

fn add(paths: &ConfigPaths, rest: &[&str]) -> Result<String, String> {
    let (mut url, mut name) = (None, None);
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        let value = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match *flag {
            "--url" => url = Some(value.to_string()),
            "--name" => name = Some(value.to_string()),
            other => return Err(format!("unknown option {other}")),
        }
    }
    let (Some(url), Some(name)) = (url, name) else {
        return Err("add needs --url <address> and --name <name>".into());
    };
    let base = id_from_name(&name);
    let mut id = base.clone();
    let mut n = 2;
    while paths.app_file(&id).exists() {
        id = format!("{base}-{n}");
        n += 1;
    }
    debug_assert!(is_valid_id(&id));
    let app = AppEntry {
        schema: APP_SCHEMA_VERSION,
        keep_open: false,
        start_hidden: false,
        id: id.clone(),
        name,
        launch: Launch::Website {
            url,
            browser: BrowserChoice::Auto,
            window_mode: WindowMode::Fullscreen,
            user_agent: UserAgent::Default,
            profile: ProfileMode::Separate,
            installed_app_id: None,
        },
        icon: Default::default(),
        tile: Default::default(),
        fullscreen: FullscreenMode::Auto,
    };
    // With a rows file, the new tile goes at the end of the first row.
    save_app_files(paths, &app)?;
    Ok(format!("added {id}\n"))
}

fn set_fullscreen(paths: &ConfigPaths, id: &str, mode: &str) -> Result<String, String> {
    let mode = parse_mode(mode)?;
    if !launcher_core::apps::is_valid_id(id) {
        return Err(format!("\"{id}\" is not an app ID (see `launcherctl apps list`)"));
    }
    let mut app: AppEntry = read_json(&paths.app_file(id))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("there is no app called {id}"))?;
    app.fullscreen = mode;
    paths.save_app(&app)?;
    Ok(format!("{id}: fullscreen {}\n", mode_name(mode)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use launcher_core::apps::RowsFile;
    use launcher_core::config::write_json;

    fn temp(name: &str) -> ConfigPaths {
        let dir = std::env::temp_dir().join(format!("tvl-cli-apps-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ConfigPaths::new(dir)
    }

    fn run(paths: &ConfigPaths, words: &[&str]) -> Result<String, String> {
        run_with(paths, &words.iter().map(|w| w.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn add_list_fullscreen_remove() {
        let p = temp("cycle");
        assert!(run(&p, &["list"]).unwrap().contains("no apps yet"));
        write_json(&p.rows_file(), &RowsFile::single_row(vec![])).unwrap();
        assert_eq!(
            run(&p, &["add", "--url", "https://www.youtube.com/tv", "--name", "YouTube TV"]).unwrap(),
            "added youtube-tv\n"
        );
        assert_eq!(
            run(&p, &["add", "--name", "YouTube TV", "--url", "https://x.example"]).unwrap(),
            "added youtube-tv-2\n"
        );
        let rows: RowsFile = read_json(&p.rows_file()).unwrap().unwrap();
        assert_eq!(rows.rows[0].apps, ["youtube-tv", "youtube-tv-2"]);
        let listed = run(&p, &["list"]).unwrap();
        assert!(listed.contains("youtube-tv") && listed.contains("fullscreen=auto"), "{listed}");
        run(&p, &["fullscreen", "youtube-tv", "f11"]).unwrap();
        assert!(run(&p, &["list"]).unwrap().contains("fullscreen=f11"));
        assert!(run(&p, &["fullscreen", "youtube-tv", "sideways"]).is_err());
        assert!(run(&p, &["fullscreen", "nope", "off"]).is_err());
        run(&p, &["remove", "youtube-tv"]).unwrap();
        let rows: RowsFile = read_json(&p.rows_file()).unwrap().unwrap();
        assert_eq!(rows.rows[0].apps, ["youtube-tv-2"]);
        assert!(run(&p, &["remove", "youtube-tv"]).is_err());
        let _ = std::fs::remove_dir_all(&p.root);
    }

    #[test]
    fn bad_input_is_explained() {
        let p = temp("bad");
        assert!(run(&p, &["add", "--url", "ftp://x", "--name", "X"]).unwrap_err().contains("https://"));
        assert!(run(&p, &["add", "--url"]).is_err());
        assert!(run(&p, &["explode"]).unwrap_err().contains("usage"));
    }

    #[test]
    fn an_id_that_is_a_path_is_refused() {
        let p = temp("path-id");
        write_json(&p.config_file(), &serde_json::json!({})).unwrap();
        assert!(run(&p, &["remove", "../config"]).is_err());
        assert!(run(&p, &["fullscreen", "../config", "off"]).unwrap_err().contains("not an app ID"));
        assert!(p.config_file().exists());
    }

    #[test]
    fn ids_from_names() {
        assert_eq!(id_from_name("The Roku Channel!"), "the-roku-channel");
        assert_eq!(id_from_name("  ***  "), "app");
        assert!(is_valid_id(&id_from_name(&"Long name ".repeat(10))));
    }
}
