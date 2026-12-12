//! `config.json` and the layout of the config folder (plan §3.8, extended).
//!
//! Frozen contract: `docs/contracts.md` §3. Everything is plain JSON so it can
//! be read and edited remotely. Writes are atomic (temporary file + rename).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::admin::CodeAsks;
use crate::apps::{AppEntry, RowsFile};
use crate::browsers::{BrowserKind, H264Method};

pub const CONFIG_SCHEMA_VERSION: u32 = 1;

/// `config.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub schema: u32,
    pub language: String,
    /// Browser for website tiles set to `Auto`. `None`: the first one installed
    /// of Edge, Brave, Chrome (the trials settle the real default).
    pub default_browser: Option<BrowserKind>,
    /// How YouTube is kept on H.264 (spike 0.4 decides).
    pub youtube_h264: H264Method,
    /// Plan §4.8: a property of the device, not of the skin.
    pub lite: bool,
    /// Plan §6.4 rule 8: no movement at all.
    pub reduce_motion: bool,
    pub active_shell: String,
    /// File name in `skins/` without `.json`; `default` is the shell's own skin.
    pub active_skin: String,
    pub weather: Option<WeatherPlace>,
    pub temperature_unit: TemperatureUnit,
    /// Feature B: the owner wants the launcher to start at sign-in.
    pub autolaunch: bool,
    /// Feature D: the owner wants shell mode (only after the self-check passes).
    pub shell_mode: bool,
    /// Salted hash of the 4-digit admin code; `None` until first start sets it.
    pub admin_code_hash: Option<String>,
    /// Plan §4.6 lock: swallow keys that leave TV mode.
    pub kiosk_lock: bool,
    /// The owner's text size from setup or settings, one of [`TEXT_SCALES`]. The
    /// skin's own `textScale` multiplies it (`--user-text-scale`).
    pub text_scale: f64,
    /// Unix seconds of the first run of the setup wizard (set once by the daemon).
    pub first_run_at: Option<u64>,
    // ----- Wave 2b (frozen; nothing reads these yet) -----
    /// Most apps kept open in the background at once (the Wyse has 6 GB).
    pub max_background_apps: u32,
    /// Go home and close apps after a long idle time at night.
    pub night_idle: NightIdle,
    /// HDMI-CEC through a USB adapter.
    pub cec: CecConfig,
    /// Slideshow and music visualiser.
    pub ambient: Ambient,
    /// "Call for help". The token is never stored here (see `help_token_file`).
    pub help: HelpConfig,
    // ----- Added on slint-rebuild (owner's request, 7 December 2026) -----
    /// Which on-screen keyboard opens for text: Tenfoot's, the system's, or none.
    pub on_screen_keyboard: OnScreenKeyboard,
    /// The widgets on each shell's home screen, by shell id. A shell that is
    /// not here shows its own defaults.
    pub home_widgets: HomeWidgets,
    /// Per-shell looks (owner's request, 7 December 2026): the saved skin each
    /// shell last used (a `skins/` file name), so switching shells and back
    /// brings it back. A shell that is not here uses its own skin.
    pub shell_skins: BTreeMap<String, String>,
    /// Each shell's own settings (its `shell.json` `options`), by shell id.
    /// A shell or option that is not here uses the default.
    pub shell_options: ShellOptions,
    /// What the settings code protects (`admin::CodeAsks`; the five switches).
    pub code_asks: CodeAsks,
    /// Voice to text (owner, 7 December 2026): on or off, and the microphone
    /// chosen in Settings (`launcher_core::voice`).
    pub voice: crate::voice::VoiceSettings,
    /// The updater (owner, 7 December 2026): the automatic daily check.
    pub updates: UpdateSettings,
    /// "Show what's playing" (basic now playing, 9 December 2026): the home
    /// screens' now-playing card. Off by default; while off the daemon does
    /// not watch the media sessions at all.
    pub show_now_playing: bool,
    /// Shared PC or TV box (Saturday list item 1, owner 9 December 2026).
    /// `None`: not chosen yet (a config from before 0.1.5); Tenfoot then
    /// behaves as Shared PC ([`Config::screen_mode`]).
    pub screen_mode: Option<ScreenMode>,
}

/// How Tenfoot shares the screen with the Windows desktop (config.json
/// `screenMode`). TV-only mode (`shellMode`) always keeps the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScreenMode {
    /// Other programs may come in front (Alt+Tab); Tenfoot never closes or
    /// minimises a window it did not start. Home brings Tenfoot back.
    #[default]
    SharedPc,
    /// Tenfoot and the open app stay in front; other windows are pushed back.
    /// Going to the desktop on purpose (Alt+Tab, the desktop key, Settings)
    /// pauses that until Tenfoot is back in front.
    TvBox,
}

impl Config {
    /// The screen mode in force: Shared PC until someone chooses.
    pub fn screen_mode(&self) -> ScreenMode {
        self.screen_mode.unwrap_or_default()
    }
}

/// Shell id -> option id -> value (config.json `shellOptions`).
pub type ShellOptions = BTreeMap<String, BTreeMap<String, String>>;

/// An id or value in `shellOptions` or `shellSkins`: `a-z`, `0-9`, `-`, 1–40 characters.
pub fn shell_option_id_ok(id: &str) -> bool {
    widget_id_ok(id)
}

/// `shellOptions` as the daemon stores it: ids and values checked, at most
/// [`MAX_WIDGET_SHELLS`] shells of at most 16 options; empty shells dropped.
/// Whether an option exists is the shell's business (`ShellInfo::resolve_options`).
pub fn clean_shell_options(options: ShellOptions) -> ShellOptions {
    options
        .into_iter()
        .filter(|(shell, _)| widget_id_ok(shell))
        .map(|(shell, list)| {
            let list: BTreeMap<String, String> =
                list.into_iter().filter(|(k, v)| widget_id_ok(k) && widget_id_ok(v)).take(MAX_WIDGETS).collect();
            (shell, list)
        })
        .filter(|(_, list)| !list.is_empty())
        .take(MAX_WIDGET_SHELLS)
        .collect()
}

/// Which on-screen keyboard opens when a screen asks for text (added on
/// slint-rebuild). `off`: a real keyboard types into the field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OnScreenKeyboard {
    #[default]
    Tenfoot,
    System,
    Off,
}

/// One widget on a home screen: which one, in which of the shell's slots, and
/// whether it shows (added on slint-rebuild).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetPlacement {
    pub widget: String,
    pub slot: String,
    #[serde(default = "shown")]
    pub on: bool,
}

fn shown() -> bool {
    true
}

/// Shell id -> its widgets.
pub type HomeWidgets = BTreeMap<String, Vec<WidgetPlacement>>;

/// Most shells, and widgets per shell, kept in `homeWidgets`.
pub const MAX_WIDGET_SHELLS: usize = 16;
pub const MAX_WIDGETS: usize = 16;

/// An id in `homeWidgets` (a shell, widget or slot): `a-z`, `0-9`, `-`, 1–40 characters.
fn widget_id_ok(id: &str) -> bool {
    (1..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `homeWidgets` as the daemon stores it: ids checked, at most
/// [`MAX_WIDGET_SHELLS`] shells of at most [`MAX_WIDGETS`] widgets, each widget once.
pub fn clean_home_widgets(widgets: HomeWidgets) -> HomeWidgets {
    widgets
        .into_iter()
        .filter(|(shell, _)| widget_id_ok(shell))
        .take(MAX_WIDGET_SHELLS)
        .map(|(shell, list)| {
            let mut seen = std::collections::HashSet::new();
            let list = list
                .into_iter()
                .filter(|w| widget_id_ok(&w.widget) && widget_id_ok(&w.slot) && seen.insert(w.widget.clone()))
                .take(MAX_WIDGETS)
                .collect();
            (shell, list)
        })
        .collect()
}

/// Text sizes the owner can choose, smallest first (owner, 7 December 2026:
/// smaller for a monitor at a desk, larger for a far couch). Below 1 the type
/// tokens keep every label at the readable floor (`Tokens.font-size-floor`).
pub const TEXT_SCALES: [f64; 8] = [0.75, 0.85, 1.0, 1.15, 1.25, 1.5, 1.75, 2.0];

/// The nearest allowed text size (1 for a value that is not a number).
pub fn snap_text_scale(value: f64) -> f64 {
    if !value.is_finite() {
        return 1.0;
    }
    TEXT_SCALES.into_iter().min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs())).unwrap_or(1.0)
}

/// The next allowed size up (`bigger`) or down from `value`, staying at the
/// ends (the Bigger and Smaller buttons).
pub fn step_text_scale(value: f64, bigger: bool) -> f64 {
    let now = snap_text_scale(value);
    let at = TEXT_SCALES.iter().position(|s| *s == now).unwrap_or(2);
    let next = if bigger { (at + 1).min(TEXT_SCALES.len() - 1) } else { at.saturating_sub(1) };
    TEXT_SCALES[next]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NightIdle {
    pub enabled: bool,
    pub after_minutes: u32,
    /// Local time `HH:MM` when the night starts …
    pub from: String,
    /// … and ends.
    pub to: String,
}

impl Default for NightIdle {
    fn default() -> NightIdle {
        NightIdle { enabled: false, after_minutes: 60, from: "23:00".into(), to: "06:00".into() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CecAdapter {
    /// The first USB-CEC adapter found.
    Auto,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CecConfig {
    pub enabled: bool,
    pub adapter: CecAdapter,
    /// Turn the TV on when the launcher starts or an app opens.
    pub turn_tv_on: bool,
    /// Switch the TV to this input.
    pub switch_input: bool,
    /// Put the TV in standby when TV mode ends.
    pub standby_on_exit: bool,
}

impl Default for CecConfig {
    fn default() -> CecConfig {
        CecConfig {
            enabled: false,
            adapter: CecAdapter::Auto,
            turn_tv_on: true,
            switch_input: true,
            standby_on_exit: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ambient {
    pub slideshow: Slideshow,
    pub visualizer: Visualizer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Slideshow {
    pub enabled: bool,
    /// Minutes of no input at home before it starts.
    pub after_minutes: u32,
    /// A folder of pictures; `null` means the first USB stick.
    pub folder: Option<String>,
}

impl Default for Slideshow {
    fn default() -> Slideshow {
        Slideshow { enabled: false, after_minutes: 10, folder: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Visualizer {
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HelpConfig {
    /// `owner/name` of the repository that receives help issues; `null`: off.
    pub repo: Option<String>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            schema: CONFIG_SCHEMA_VERSION,
            language: "en".into(),
            default_browser: None,
            youtube_h264: H264Method::None,
            lite: false,
            reduce_motion: false,
            active_shell: "living-room".into(),
            active_skin: "default".into(),
            weather: None,
            temperature_unit: TemperatureUnit::Fahrenheit,
            autolaunch: false,
            shell_mode: false,
            admin_code_hash: None,
            kiosk_lock: false,
            text_scale: 1.0,
            first_run_at: None,
            max_background_apps: 2,
            night_idle: NightIdle::default(),
            cec: CecConfig::default(),
            ambient: Ambient::default(),
            help: HelpConfig::default(),
            on_screen_keyboard: OnScreenKeyboard::Tenfoot,
            home_widgets: HomeWidgets::new(),
            shell_skins: BTreeMap::new(),
            shell_options: ShellOptions::new(),
            code_asks: CodeAsks::default(),
            voice: crate::voice::VoiceSettings::default(),
            updates: UpdateSettings::default(),
            show_now_playing: false,
            screen_mode: None,
        }
    }
}

/// config.json `updates` (Windows updater, owner, 7 December 2026): the
/// optional automatic check, at most once a day, off by default. "Check for
/// updates" in Settings works either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateSettings {
    pub automatic: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherPlace {
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TemperatureUnit {
    Celsius,
    Fahrenheit,
}

/// Where everything lives. Windows: `%APPDATA%\tv-launcher`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigPaths {
    pub root: PathBuf,
}

impl ConfigPaths {
    pub fn new(root: impl Into<PathBuf>) -> ConfigPaths {
        ConfigPaths { root: root.into() }
    }

    /// `%APPDATA%\tv-launcher` on Windows, `~/.config/tv-launcher` elsewhere.
    /// `TV_LAUNCHER_CONFIG` overrides it (tests, a second test profile).
    pub fn from_env() -> Option<ConfigPaths> {
        if let Some(dir) = std::env::var_os("TV_LAUNCHER_CONFIG") {
            return Some(ConfigPaths::new(dir));
        }
        if cfg!(windows) {
            std::env::var_os("APPDATA").map(|d| ConfigPaths::new(Path::new(&d).join("tv-launcher")))
        } else {
            std::env::var_os("HOME").map(|d| ConfigPaths::new(Path::new(&d).join(".config").join("tv-launcher")))
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.json")
    }
    pub fn apps_dir(&self) -> PathBuf {
        self.root.join("apps")
    }
    pub fn app_file(&self, id: &str) -> PathBuf {
        self.apps_dir().join(format!("{id}.json"))
    }
    pub fn rows_file(&self) -> PathBuf {
        self.root.join("rows.json")
    }
    /// How often each app was started (`LaunchCounts`), for rows in "most
    /// used" order. Written by the daemon only; never sent anywhere.
    pub fn launches_file(&self) -> PathBuf {
        self.root.join("launches.json")
    }
    /// The launch counts; no file yet is no counts. A file that cannot be
    /// read is an error, so the daemon never writes one count over it.
    pub fn load_launches(&self) -> io::Result<crate::apps::LaunchCounts> {
        Ok(read_json(&self.launches_file())?.unwrap_or_default())
    }
    /// Saved skins (`<name>.json`, each a `SkinV1`).
    pub fn skins_dir(&self) -> PathBuf {
        self.root.join("skins")
    }
    /// Installed theme packs, one folder each (plan §3.8).
    pub fn themes_dir(&self) -> PathBuf {
        self.root.join("themes")
    }
    /// Feature A: icon cache. `auto/` for discovered icons, `custom/` for the owner's.
    pub fn icons_dir(&self) -> PathBuf {
        self.root.join("icons")
    }
    /// Wallpapers the owner chose, prepared at screen size.
    pub fn wallpapers_dir(&self) -> PathBuf {
        self.root.join("wallpapers")
    }
    pub fn state_file(&self) -> PathBuf {
        self.root.join("state.json")
    }
    pub fn weather_file(&self) -> PathBuf {
        self.root.join("weather.json")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }
    /// Basic now playing: the daemon's small album-art pictures (one at a
    /// time; the UI reads only pictures from here).
    pub fn now_playing_dir(&self) -> PathBuf {
        self.root.join("cache").join("now-playing")
    }
    /// The daemon's session record (`{schema, firstUse, shellTrial}`).
    pub fn session_file(&self) -> PathBuf {
        self.root.join("session.json")
    }
    /// The setup wizard's progress (any JSON the wizard saves).
    pub fn setup_file(&self) -> PathBuf {
        self.root.join("setup.json")
    }
    /// Key, remote and gamepad remapping (`launcherd/src/input/map.rs`).
    pub fn input_file(&self) -> PathBuf {
        self.root.join("input.json")
    }
    /// "Call for help" token, encrypted with Windows DPAPI for this account
    /// (Wave 2b, `launcherctl help set-token`). Never in config.json.
    pub fn help_token_file(&self) -> PathBuf {
        self.root.join("help-token.bin")
    }
}

/// Reads a JSON file. A missing file is `Ok(None)`.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes JSON atomically: a crash mid-write never leaves half a file.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut text = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    text.push(b'\n');
    let tmp = path.with_extension("json.tmp");
    {
        // On disk before the rename: a power cut right after a save must not
        // leave an empty or zero-filled file under the real name.
        use std::io::Write;
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&text)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)
}

impl ConfigPaths {
    /// The config, with a shell Tenfoot no longer has
    /// (`theme::shells::REMOVED_SHELLS`) replaced by the default shell and its
    /// own skin. The file itself changes at the next save.
    pub fn load_config(&self) -> io::Result<Config> {
        let mut config: Config = read_json(&self.config_file())?.unwrap_or_default();
        if crate::theme::shells::is_removed_shell(&config.active_shell) {
            config.active_shell = crate::theme::DEFAULT_SHELL.into();
            config.active_skin = crate::theme::DEFAULT_SKIN.into();
        }
        Ok(config)
    }

    pub fn save_config(&self, config: &Config) -> io::Result<()> {
        write_json(&self.config_file(), config)
    }

    /// Every readable app file, sorted by ID. Broken files are returned
    /// separately so one bad file never hides the others.
    pub fn load_apps(&self) -> io::Result<(Vec<AppEntry>, Vec<String>)> {
        let mut apps = Vec::new();
        let mut broken = Vec::new();
        let entries = match fs::read_dir(self.apps_dir()) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((apps, broken)),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match read_json::<AppEntry>(&path) {
                Ok(Some(app)) => match app.validate() {
                    Ok(()) => apps.push(app),
                    Err(p) => broken.push(format!("{}: {}", path.display(), p.join("; "))),
                },
                Ok(None) => {}
                Err(e) => broken.push(e.to_string()),
            }
        }
        apps.sort_by(|a, b| a.id.cmp(&b.id));
        Ok((apps, broken))
    }

    pub fn save_app(&self, app: &AppEntry) -> Result<(), String> {
        app.validate().map_err(|p| p.join("; "))?;
        write_json(&self.app_file(&app.id), app).map_err(|e| e.to_string())
    }

    /// The rows file, or one row with every app when there is none yet.
    pub fn load_rows(&self, apps: &[AppEntry]) -> io::Result<RowsFile> {
        Ok(read_json(&self.rows_file())?
            .unwrap_or_else(|| RowsFile::single_row(apps.iter().map(|a| a.id.clone()).collect())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::{FullscreenMode, Launch};

    fn temp_root(name: &str) -> ConfigPaths {
        let dir = std::env::temp_dir().join(format!("tvl-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        ConfigPaths::new(dir)
    }

    #[test]
    fn ui_settings_read_and_clean() {
        let c: Config = serde_json::from_str(
            r#"{"onScreenKeyboard":"off","homeWidgets":{"living-room":[{"widget":"clock","slot":"card"},{"widget":"date","slot":"main","on":false}]}}"#,
        )
        .unwrap();
        assert_eq!(c.on_screen_keyboard, OnScreenKeyboard::Off);
        let lr = &c.home_widgets["living-room"];
        assert!(lr[0].on, "on defaults to true");
        assert!(!lr[1].on);
        assert_eq!(Config::default().on_screen_keyboard, OnScreenKeyboard::Tenfoot);
        let place = |w: &str, s: &str| WidgetPlacement { widget: w.into(), slot: s.into(), on: true };
        let dirty = HomeWidgets::from([
            ("Bad Shell".into(), vec![place("clock", "main")]),
            ("lavender".into(), vec![place("clock", "main"), place("clock", "side"), place("x/y", "main")]),
        ]);
        let clean = clean_home_widgets(dirty);
        assert_eq!(clean.len(), 1);
        assert_eq!(clean["lavender"], vec![place("clock", "main")]);
    }

    /// Mutation testing (docs/testing/mutants.md): every file has its own
    /// name, and a file that cannot be read is an error, not "no file".
    #[test]
    fn every_file_has_its_own_name_and_errors_are_not_missing_files() {
        let paths = temp_root("names");
        let all = [
            paths.config_file(),
            paths.apps_dir(),
            paths.app_file("x"),
            paths.rows_file(),
            paths.skins_dir(),
            paths.themes_dir(),
            paths.icons_dir(),
            paths.wallpapers_dir(),
            paths.state_file(),
            paths.weather_file(),
            paths.logs_dir(),
            paths.session_file(),
            paths.setup_file(),
            paths.input_file(),
            paths.help_token_file(),
        ];
        let names: std::collections::BTreeSet<_> = all.iter().map(|p| p.strip_prefix(&paths.root).unwrap()).collect();
        assert_eq!(names.len(), all.len(), "{names:?}");
        assert!(ConfigPaths::from_env().is_some(), "APPDATA (or HOME) is set wherever tests run");

        // A folder where a file should be, and a file where a folder should be.
        fs::create_dir_all(paths.config_file()).unwrap();
        assert!(read_json::<Config>(&paths.config_file()).is_err());
        assert!(paths.load_config().is_err());
        fs::write(paths.apps_dir(), b"not a folder").unwrap();
        assert!(paths.load_apps().is_err());
        let _ = fs::remove_dir_all(&paths.root);
    }

    #[test]
    fn shell_options_keep_only_good_ids() {
        assert!(shell_option_id_ok("living-room"));
        assert!(!shell_option_id_ok("Living Room") && !shell_option_id_ok(""));
        let opt = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
        };
        let dirty = ShellOptions::from([
            ("lavender".into(), opt(&[("name", "on"), ("Bad Key", "x"), ("speed", "Fast!")])),
            ("Bad Shell".into(), opt(&[("name", "on")])),
            ("one-row".into(), opt(&[("x y", "z")])),
        ]);
        let clean = clean_shell_options(dirty);
        assert_eq!(clean, ShellOptions::from([("lavender".into(), opt(&[("name", "on")]))]));
    }

    #[test]
    fn empty_folder_gives_defaults() {
        let paths = temp_root("empty");
        assert_eq!(paths.load_config().unwrap(), Config::default());
        let (apps, broken) = paths.load_apps().unwrap();
        assert!(apps.is_empty() && broken.is_empty());
        assert_eq!(paths.load_rows(&apps).unwrap().rows[0].apps.len(), 0);
    }

    /// A config.json from before the switches and the wider text range.
    #[test]
    fn older_config_reads_with_the_new_defaults() {
        let old = r#"{"schema":1,"adminCodeHash":"sha256:00:11","textScale":1.5,"onScreenKeyboard":"off"}"#;
        let c: Config = serde_json::from_str(old).unwrap();
        assert_eq!(c.code_asks, CodeAsks::default());
        assert!(!c.show_now_playing, "now playing is off until someone turns it on");
        assert_eq!(c.text_scale, 1.5, "an old size keeps its value");
        assert_eq!(snap_text_scale(c.text_scale), 1.5);
        assert_eq!(snap_text_scale(1.25), 1.25);
        let some: Config = serde_json::from_str(r#"{"codeAsks":{"onStartup":true,"look":false}}"#).unwrap();
        assert_eq!(some.code_asks, CodeAsks { on_startup: true, look: false, ..CodeAsks::default() });
        let on: Config = serde_json::from_str(r#"{"showNowPlaying":true}"#).unwrap();
        assert!(on.show_now_playing);
    }

    /// Shared PC or TV box (Saturday list item 1): not chosen on an older
    /// config, and then Tenfoot behaves as Shared PC.
    #[test]
    fn the_screen_mode_is_unchosen_on_an_older_config_and_means_shared_pc() {
        let old: Config = serde_json::from_str(r#"{"schema":1}"#).unwrap();
        assert_eq!(old.screen_mode, None);
        assert_eq!(old.screen_mode(), ScreenMode::SharedPc);
        let tv: Config = serde_json::from_str(r#"{"screenMode":"tvBox"}"#).unwrap();
        assert_eq!(tv.screen_mode(), ScreenMode::TvBox);
        let text = serde_json::to_string(&Config { screen_mode: Some(ScreenMode::SharedPc), ..Config::default() });
        assert!(text.unwrap().contains(r#""screenMode":"sharedPc""#));
    }

    #[test]
    fn text_steps_walk_the_whole_range() {
        let mut s = 0.75;
        let mut seen = vec![s];
        while s < 2.0 {
            s = step_text_scale(s, true);
            seen.push(s);
        }
        assert_eq!(seen, TEXT_SCALES.to_vec());
        assert_eq!(step_text_scale(2.0, true), 2.0);
        assert_eq!(step_text_scale(0.75, false), 0.75);
        assert_eq!(snap_text_scale(f64::NAN), 1.0);
    }

    proptest::proptest! {
        /// Snapping gives an allowed size, keeps an allowed size, and is the nearest.
        #[test]
        fn snap_is_nearest_and_stable(v in -10.0f64..10.0) {
            let s = snap_text_scale(v);
            proptest::prop_assert!(TEXT_SCALES.contains(&s));
            proptest::prop_assert_eq!(snap_text_scale(s), s);
            for t in TEXT_SCALES {
                proptest::prop_assert!((s - v).abs() <= (t - v).abs() + 1e-12);
            }
        }

        /// Bigger then Smaller (away from the ends) comes back; a step moves one place.
        #[test]
        fn steps_are_one_place(i in 0usize..8, bigger: bool) {
            let s = TEXT_SCALES[i];
            let next = step_text_scale(s, bigger);
            let j = TEXT_SCALES.iter().position(|t| *t == next).unwrap();
            let want = if bigger { (i + 1).min(7) } else { i.saturating_sub(1) };
            proptest::prop_assert_eq!(j, want);
            if j != i {
                proptest::prop_assert_eq!(step_text_scale(next, !bigger), s);
            }
        }

        /// The UI settings survive a config.json round trip.
        #[test]
        fn config_round_trip(settings: bool, apps: bool, wifi: bool, look: bool, startup: bool, i in 0usize..8, playing: bool) {
            let c = Config {
                code_asks: CodeAsks { settings, adding_apps: apps, wifi_changes: wifi, look, on_startup: startup },
                text_scale: TEXT_SCALES[i],
                show_now_playing: playing,
                ..Config::default()
            };
            let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
            proptest::prop_assert_eq!(back, c);
        }
    }

    #[test]
    fn a_save_replaces_the_whole_file_and_leaves_no_temp_file() {
        let paths = temp_root("write-json");
        let file = paths.root.join("state.json");
        write_json(&file, &serde_json::json!({ "a": "a long first value" })).unwrap();
        write_json(&file, &serde_json::json!({ "a": 1 })).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "{\n  \"a\": 1\n}\n");
        assert!(!file.with_extension("json.tmp").exists());
        let _ = fs::remove_dir_all(&paths.root);
    }

    #[test]
    fn partial_config_keeps_defaults() {
        let c: Config = serde_json::from_str(r#"{"lite":true}"#).unwrap();
        assert!(c.lite);
        assert_eq!(c.active_shell, "living-room");
    }

    #[test]
    fn apps_save_load_and_bad_files_are_reported() {
        let paths = temp_root("apps");
        let app = AppEntry {
            schema: 1,
            id: "notepad".into(),
            name: "Notepad".into(),
            launch: Launch::Program { command: "notepad.exe".into(), args: vec![], working_dir: None },
            icon: Default::default(),
            tile: Default::default(),
            fullscreen: FullscreenMode::MaximiseOnly,
            keep_open: false,
            start_hidden: false,
        };
        paths.save_app(&app).unwrap();
        fs::write(paths.app_file("broken"), "{ not json").unwrap();
        let (apps, broken) = paths.load_apps().unwrap();
        assert_eq!(apps, vec![app]);
        assert_eq!(broken.len(), 1);
        let rows = paths.load_rows(&apps).unwrap();
        assert_eq!(rows.rows[0].apps, vec!["notepad".to_string()]);
        let _ = fs::remove_dir_all(&paths.root);
    }
}
