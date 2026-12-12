//! The daemon's run loop (plan §3.3–3.6): starting, closing and ending app
//! process trees, starting and restarting the UI, and tying the state machine
//! (`state.rs`), the watchdog (`watchdog.rs`), feature C (`fullscreen.rs`), the
//! platform layer and IPC together.
//!
//! [`Daemon`] is written against the platform traits and takes the time as an
//! argument, so the tests run it on `FakeDesktop` with a fake clock. Every 500 ms
//! [`Daemon::tick`] takes a snapshot, feeds the state machine and the watchdog,
//! runs the fullscreen rules and carries out what they decide.
//!
//! ## Seams
//! - **Pipe servers** (`ipc/pipe.rs`): [`Hooks::start_pipes`] receives the
//!   sender for [`Incoming`] and the receiver of the UI outbox.
//! - **Input** (`input/`): [`Hooks::start_input`] receives a sender and the
//!   [`InputShared`] the loop keeps up to date (who is in front, the input
//!   test); each action arrives as `Incoming::Input` ([`send_action`]) and
//!   goes to [`Daemon::input`].
//! - **Session modes** (`session.rs`): implement [`SessionHandler`] and pass
//!   it in [`Hooks::session`]; autolaunch and shell-mode requests from the UI
//!   and `launcherctl` go to it, and its `tick` runs every 500 ms (the
//!   30-second revert).
//! - **Setup scripts** (`setup.rs`): [`Hooks::scripts`] runs PowerShell hidden.
//! - The other UI requests (icons, theme, display, weather, setup, and the
//!   Wave 2b stubs) are routed in `supervisor/requests.rs`. Slow work runs on
//!   a background thread and comes back as `Incoming::JobDone`.

mod boot;
mod desktop;
mod requests;
mod update;
mod voice;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use launcher_core::apps::{AppEntry, BrowserChoice, Launch, ProfileMode, RowsFile};
use launcher_core::browsers::{BrowserKind, WebLaunch, backend, kind_name};
use launcher_core::config::{Config, ConfigPaths, ScreenMode};

#[cfg(windows)]
pub use crate::platform::windows::desktop::WinDesktop;
pub use crate::registry::{
    edit_rows, edit_rows_shown, remove_app_files, rename_app, rename_row, save_app_files, save_rows,
};
pub use boot::{USAGE, options_from_env, run_daemon, run_daemon_with, run_with_desktop};
use launcher_core::protocol::{
    Action, AutolaunchMethod, AutolaunchRequest, AutolaunchStatus, CecRequest, ConfigFile, CtlRequest, CtlResponse,
    DaemonMessage, DaemonStatus, NowPlaying, PROTOCOL_VERSION, SessionState, ShellModeRequest, ShellModeStatus,
    UiMessage,
};

use crate::fullscreen::{self, AppKind, Scene, Takeover};
use crate::input::{Context as InputContext, InputShared};
use crate::ipc::{Incoming, JobDone, UiOutbox};
use crate::media::{MediaCommand, MediaLink};
use crate::platform::{
    AppProcesses, AppScan, FullscreenControl, MediaSessions, NetworkControl, NoAppScan, NoNetworkControl,
    NoSystemKeyboard, SystemFacts, SystemKeyboard, WindowSystem,
};
use crate::setup::{NoScripts, Scripts};
use crate::state::{CLOSE_GRACE, Effect, Event, Millis, Session, State};
use crate::watchdog::{self, Action as WdAction, DEFAULT_EXCEPTIONS, Phase, Snapshot, UiProcess, Watchdog, WindowId};

/// The process-tree key of the launcher UI in `AppProcesses` (not a valid app ID).
pub const UI_KEY: &str = "@ui";
/// Passed to the UI when it must start with the safe theme (T8).
pub const SAFE_THEME_FLAG: &str = "--safe-theme";
/// The UI's executable (Tenfoot), next to `launcherd.exe` unless
/// `TV_LAUNCHER_UI` says otherwise.
pub const UI_EXE: &str = "tenfoot.exe";
/// Passed to the UI by `launcherd --setup` (the installer's last page): open
/// the setup wizard.
pub const SETUP_FLAG: &str = "--setup";
/// Store apps are spawned as this prefix plus their app user model ID; the
/// Windows `AppProcesses` activates them instead of running a program.
pub const STORE_APP_PREFIX: &str = "shell:AppsFolder\\";
/// If apps still have not gone this long after the graceful close started,
/// the daemon goes home anyway (rule 4: Home always ends in `Home`).
pub const FORCE_HOME_AFTER: Millis = CLOSE_GRACE + 5_000;
/// Time a restarted UI gets before rules 1 and 6 look at it again.
pub const UI_START_ALLOWANCE: Millis = 3_000;
const LOG_LINES: usize = 500;

/// Everything all three platform traits offer: what the run loop needs.
pub trait Desktop: WindowSystem + FullscreenControl + AppProcesses {}
impl<T: WindowSystem + FullscreenControl + AppProcesses> Desktop for T {}

/// How to start the launcher UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// What the daemon needs to know about this computer.
#[derive(Clone, Debug)]
pub struct Options {
    pub paths: ConfigPaths,
    /// `%LOCALAPPDATA%\tv-launcher\profiles` (plan §3.8).
    pub profiles_root: PathBuf,
    pub ui: UiCommand,
    /// Installed browsers and their executables.
    pub browsers: HashMap<BrowserKind, PathBuf>,
    /// Print log lines to stderr as well.
    pub echo_log: bool,
}

/// A session handler's answer: messages for the UI and, when something went
/// wrong, the reason in plain words. Both are delivered (a refused shell mode
/// still sends its self-check items and status).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionReply {
    pub messages: Vec<DaemonMessage>,
    pub error: Option<String>,
}

impl SessionReply {
    pub fn failed(error: impl Into<String>) -> SessionReply {
        SessionReply { messages: Vec::new(), error: Some(error.into()) }
    }
}

/// Feature B and D requests (`session.rs`).
pub trait SessionHandler {
    fn autolaunch(&mut self, request: AutolaunchRequest, now: Millis) -> SessionReply;
    fn shell_mode(&mut self, request: ShellModeRequest, now: Millis) -> SessionReply;
    /// Every 500 ms (for example the 30-second "keep these changes?" countdown).
    fn tick(&mut self, now: Millis) -> SessionReply;
    fn autolaunch_status(&self) -> AutolaunchStatus;
    fn shell_mode_status(&self) -> ShellModeStatus;
    /// Writes the real autolaunch and shell-mode state into `config`; true
    /// when it changed (the run loop then saves config.json).
    fn sync_config(&self, _config: &mut Config) -> bool {
        false
    }
    /// For the setup wizard's TV-account step.
    fn facts(&self) -> SystemFacts {
        SystemFacts::default()
    }
}

/// Stands in where there is no session code (other platforms, tests).
pub struct NoSession;

impl SessionHandler for NoSession {
    fn autolaunch(&mut self, _: AutolaunchRequest, _: Millis) -> SessionReply {
        SessionReply::failed("Starting with Windows is not built into this launcher.")
    }
    fn shell_mode(&mut self, _: ShellModeRequest, _: Millis) -> SessionReply {
        SessionReply::failed("Shell mode is not built into this launcher.")
    }
    fn tick(&mut self, _: Millis) -> SessionReply {
        SessionReply::default()
    }
    fn autolaunch_status(&self) -> AutolaunchStatus {
        AutolaunchStatus { enabled: false, method: AutolaunchMethod::None, auto_sign_in: None }
    }
    fn shell_mode_status(&self) -> ShellModeStatus {
        ShellModeStatus::Off
    }
}

/// Sends a remote, keyboard or gamepad action into the run loop (the input
/// layer's seam). False when the run loop is gone.
pub fn send_action(incoming: &Sender<Incoming>, action: Action) -> bool {
    incoming.send(Incoming::Input(action)).is_ok()
}

/// What the run loop uses besides the desktop: the setup scripts, the input
/// thread's shared state, and the channel background jobs answer on. The
/// default has no scripts and runs jobs on the loop itself (tests).
#[derive(Clone)]
pub struct Services {
    pub scripts: Arc<dyn Scripts>,
    /// `scripts/setup` (development) or `setup\` next to the daemon.
    pub scripts_dir: Option<PathBuf>,
    pub input: InputShared,
    /// `None`: jobs run at once, on the loop.
    pub jobs: Option<Sender<Incoming>>,
    /// Jellyfin discovery and address checks.
    pub network: Arc<dyn crate::jellyfin::Network>,
    /// Weather lookups (`weather::http_get` in the daemon).
    pub http_get: fn(&str) -> Result<String, String>,
    /// Network status and Wi-Fi (`network.rs`; added on slint-rebuild).
    pub wifi: Arc<dyn NetworkControl>,
    /// The system's on-screen keyboard (`systemKeyboard`; added on slint-rebuild).
    pub keyboard: Arc<dyn SystemKeyboard>,
    /// The apps already on this PC, read only (the app library; added on slint-rebuild).
    pub apps: Arc<dyn AppScan>,
    /// Voice to text (added on slint-rebuild): the microphones, the
    /// recognizer and the model download.
    pub microphones: Arc<dyn crate::voice::Microphones>,
    pub recognizer: Arc<dyn crate::voice::Recognizer>,
    pub download: voice::DownloadFn,
    /// The signed updater (added on slint-rebuild): the release source, the
    /// installer runner, the key and the folders.
    pub update: crate::update::UpdateServices,
    /// Basic now playing (9 December 2026): the media worker's commands.
    /// The default goes nowhere (tests, a platform without media sessions).
    pub media: MediaLink,
}

fn no_http(_: &str) -> Result<String, String> {
    Err("no network in this build".into())
}

impl Default for Services {
    fn default() -> Services {
        Services {
            scripts: Arc::new(NoScripts),
            scripts_dir: None,
            input: InputShared::default(),
            jobs: None,
            network: Arc::new(crate::jellyfin::NoNetwork),
            http_get: no_http,
            wifi: Arc::new(NoNetworkControl),
            keyboard: Arc::new(NoSystemKeyboard),
            apps: Arc::new(NoAppScan),
            microphones: Arc::new(crate::voice::NoMicrophones),
            recognizer: Arc::new(crate::voice::NoRecognizer),
            download: Arc::new(voice::no_download),
            update: crate::update::UpdateServices::default(),
            media: MediaLink::default(),
        }
    }
}

/// A setup self-test in progress: open the app, go home, check.
#[derive(Clone, Debug)]
struct SelfTest {
    id: u64,
    app: String,
    since: Millis,
    /// Home was pressed after the app's window appeared.
    returning: bool,
}

/// How long a self-test may take before it counts as failed.
const SELF_TEST_LIMIT: Millis = 60_000;

/// The launcher UI process the daemon started.
#[derive(Clone, Copy, Debug)]
struct UiRun {
    pid: u32,
    started_at: Millis,
}

pub struct Daemon<D: Desktop> {
    desk: D,
    opts: Options,
    session: Session,
    watchdog: Watchdog,
    takeover: Takeover,
    handler: Box<dyn SessionHandler>,
    outbox: UiOutbox,
    config: Config,
    apps: BTreeMap<String, AppEntry>,
    ui: Option<UiRun>,
    /// A UI start waiting for its backoff: (when, safe theme).
    ui_pending: Option<(Millis, bool)>,
    ui_window: Option<WindowId>,
    safe_theme: bool,
    last_heartbeat: Option<Millis>,
    /// Foreign copies of the UI program and when they were first seen.
    foreign_ui: BTreeMap<u32, Millis>,
    /// Apps whose exit has been passed on, so it is passed on once.
    exit_reported: BTreeSet<String>,
    /// The launch that failed before its process started, with the message
    /// already sent (so the state machine's generic message is not sent too).
    quiet_failure: Option<String>,
    exit_requested: bool,
    log: VecDeque<String>,
    services: Services,
    self_test: Option<SelfTest>,
    /// The last launch failure (app, message), for a running self-test.
    last_failure: Option<(String, String)>,
    /// The last network status the watcher reported (`None` before its first look).
    network: Option<launcher_core::protocol::NetworkStatus>,
    /// The app library (`resources/catalog.json`, or the built-in copy).
    catalog: Arc<launcher_core::catalog::Catalog>,
    /// Voice to text: listening, recognizing, the model download.
    voice: crate::voice::VoiceRun,
    /// The updater: checks, the download, installing, going back.
    update: update::UpdateRun,
    /// What the media worker last said plays (sent again to a new UI).
    now_playing: Option<NowPlaying>,
    /// The running apps as last said to the UI (`None` before a UI is
    /// ready); a change is said at the next tick (review 12 December, #2).
    running_said: Option<Vec<String>>,
    /// Tenfoot stepped aside for the desktop (`desktop.rs`).
    aside: Option<desktop::Aside>,
    /// Shared PC: the other window seen in front at the last tick.
    aside_seen: Option<WindowId>,
}

fn phase_of(state: &State) -> Phase {
    match state {
        State::Booting { .. } => Phase::Starting,
        State::Home => Phase::Home,
        State::Launching { .. } | State::Returning { .. } => Phase::Busy,
        State::App { .. } => Phase::App,
    }
}

fn apps_of(state: &State) -> Vec<String> {
    match state {
        State::Launching { app, .. } => vec![app.clone()],
        State::App { apps } | State::Returning { apps, .. } => apps.clone(),
        State::Booting { .. } | State::Home => Vec::new(),
    }
}

impl<D: Desktop> Daemon<D> {
    /// Starts the session: loads the config folder and starts the UI.
    pub fn new(desk: D, opts: Options, outbox: UiOutbox, handler: Box<dyn SessionHandler>, now: Millis) -> Daemon<D> {
        let (session, effects) = Session::start(now);
        let mut d = Daemon {
            desk,
            opts,
            session,
            watchdog: Watchdog::default(),
            takeover: Takeover::new(),
            handler,
            outbox,
            config: Config::default(),
            apps: BTreeMap::new(),
            ui: None,
            ui_pending: None,
            ui_window: None,
            safe_theme: false,
            last_heartbeat: None,
            foreign_ui: BTreeMap::new(),
            exit_reported: BTreeSet::new(),
            quiet_failure: None,
            exit_requested: false,
            log: VecDeque::new(),
            services: Services::default(),
            self_test: None,
            last_failure: None,
            network: None,
            catalog: Arc::new(launcher_core::catalog::Catalog::builtin()),
            voice: crate::voice::VoiceRun::default(),
            update: update::UpdateRun::default(),
            now_playing: None,
            running_said: None,
            aside: None,
            aside_seen: None,
        };
        let (catalog, refused) = launcher_core::catalog::Catalog::load();
        if let Some(why) = refused {
            d.log(why);
        }
        d.catalog = Arc::new(catalog);
        d.reload();
        d.apply(effects, now);
        d
    }

    /// Plugs in the setup scripts, the input thread's shared state and the
    /// job channel (`run_with_desktop` does this; tests may use fakes).
    pub fn set_services(&mut self, services: Services) {
        self.services = services;
        self.services.media.send(MediaCommand::Show(self.config.show_now_playing));
        self.sync_input_context();
        self.update_start();
    }

    /// Tells the input thread and the media worker who is in front: the
    /// launcher at home, the desktop when Tenfoot stepped aside there, an app
    /// otherwise.
    fn sync_input_context(&self) {
        let home = *self.session.state() == State::Home;
        let ctx = match (home, self.aside.is_some()) {
            (true, true) => InputContext::Desktop,
            (true, false) => InputContext::Home,
            (false, _) => InputContext::App,
        };
        self.services.input.set_context(ctx);
        self.services.media.send(MediaCommand::AtHome(home));
    }

    pub fn desktop(&self) -> &D {
        &self.desk
    }

    pub fn desktop_mut(&mut self) -> &mut D {
        &mut self.desk
    }

    pub fn state(&self) -> &State {
        self.session.state()
    }

    pub fn takeover(&self) -> &Takeover {
        &self.takeover
    }

    /// The most recent log lines, oldest first.
    pub fn log_lines(&self) -> impl Iterator<Item = &str> {
        self.log.iter().map(String::as_str)
    }

    /// True after `exitToDesktop`: the loop ends and the desktop comes back.
    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    fn log(&mut self, line: impl Into<String>) {
        let line = line.into();
        if self.opts.echo_log {
            static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let secs = START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64();
            eprintln!("[{secs:7.1}s] launcherd: {line}");
        }
        if self.log.len() == LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }

    fn send(&mut self, message: DaemonMessage) {
        // No UI connected is normal (starting, restarting); the state is sent
        // again when it connects.
        let _ = self.outbox.send(message);
    }

    /// Re-reads `config.json` and the app files. Broken files are logged, never fatal.
    pub fn reload(&mut self) {
        let showed = self.config.show_now_playing;
        match self.opts.paths.load_config() {
            Ok(c) => self.config = c,
            Err(e) => self.log(format!("config.json could not be read, using defaults: {e}")),
        }
        // A hand-edited config.json may have turned now playing on or off.
        if self.config.show_now_playing != showed {
            self.services.media.send(MediaCommand::Show(self.config.show_now_playing));
        }
        match self.opts.paths.load_apps() {
            Ok((apps, broken)) => {
                self.apps = apps.into_iter().map(|a| (a.id.clone(), a)).collect();
                for b in broken {
                    self.log(format!("app file skipped: {b}"));
                }
            }
            Err(e) => self.log(format!("the apps folder could not be read: {e}")),
        }
    }

    fn feed(&mut self, event: Event, now: Millis) {
        let effects = self.session.handle(event, now);
        self.apply(effects, now);
    }

    fn apply(&mut self, effects: Vec<Effect>, now: Millis) {
        let mut spawn_failures = Vec::new();
        for effect in effects {
            match effect {
                Effect::RestartUi { after_ms, safe_theme } => self.schedule_ui(now, after_ms, safe_theme),
                Effect::ThemeReset => {
                    self.update_ui_failed_thrice();
                    self.log("the launcher screen failed three times in a row; starting it with the safe theme");
                    self.send(DaemonMessage::ThemeReset {
                        reason: "The launcher had trouble starting, so it is using the plain theme.".into(),
                    });
                }
                Effect::Spawn(app) => {
                    if let Err(message) = self.spawn_app(&app, now) {
                        spawn_failures.push((app, message));
                    }
                }
                Effect::HideUi => {
                    if let Some(id) = self.ui_window {
                        self.desk.set_visible(id, false);
                    }
                }
                Effect::ShowUi => {
                    if let Some(id) = self.ui_window {
                        self.desk.set_visible(id, true);
                    }
                }
                Effect::RaiseUi => self.raise_ui(),
                Effect::RequestClose(apps) => self.request_close(&apps),
                Effect::KillTree(apps) => {
                    for app in &apps {
                        self.log(format!("{app}: did not close in time; ending all its processes"));
                        self.desk.kill_tree(app);
                    }
                }
                Effect::HideApps(apps) => {
                    // Wave 2b fills this in (the background set); for now: out of the way.
                    for app in &apps {
                        for id in self.app_windows(app) {
                            self.desk.minimize(id);
                        }
                    }
                }
                Effect::Notify(state) => {
                    self.session_changed();
                    self.sync_input_context();
                    if state == SessionState::Home {
                        self.takeover.home(&mut self.desk);
                        self.exit_reported.clear();
                        // The UI was hidden and silent (plan §6.4 rule 7): its
                        // heartbeat clock starts again now that it is shown.
                        if self.last_heartbeat.is_some() {
                            self.last_heartbeat = Some(now);
                        }
                    }
                    self.send(DaemonMessage::State { state });
                }
                Effect::LaunchFailed { app, message } => {
                    if self.quiet_failure.as_deref() == Some(app.as_str()) {
                        self.quiet_failure = None;
                    } else {
                        self.log(format!("{app}: {message}"));
                        self.last_failure = Some((app.clone(), message.clone()));
                        self.send(DaemonMessage::LaunchFailed { app_id: app, message });
                    }
                }
            }
        }
        for (app, message) in spawn_failures {
            self.log(format!("{app}: could not start: {message}"));
            self.last_failure = Some((app.clone(), message.clone()));
            self.send(DaemonMessage::LaunchFailed { app_id: app.clone(), message });
            self.quiet_failure = Some(app);
            self.feed(Event::AppsGone, now);
            self.quiet_failure = None;
        }
    }

    // ----- the UI -------------------------------------------------------------

    fn schedule_ui(&mut self, now: Millis, after_ms: Millis, safe_theme: bool) {
        if self.ui.take().is_some() {
            self.desk.kill_tree(UI_KEY);
        }
        self.ui_window = None;
        self.last_heartbeat = None;
        self.watchdog.ui_restart_scheduled(now + after_ms + UI_START_ALLOWANCE);
        self.ui_pending = Some((now + after_ms, safe_theme));
        if after_ms == 0 {
            self.start_ui_if_due(now);
        }
    }

    fn start_ui_if_due(&mut self, now: Millis) {
        let Some((at, safe_theme)) = self.ui_pending else { return };
        if now < at {
            return;
        }
        self.ui_pending = None;
        let mut args = self.opts.ui.args.clone();
        if safe_theme {
            args.push(SAFE_THEME_FLAG.into());
        }
        let program = self.opts.ui.program.clone();
        match self.desk.spawn(UI_KEY, &program, &args, None) {
            Ok(pid) => {
                // `--setup` opens the wizard once; a restarted window opens home.
                self.opts.ui.args.retain(|a| a != SETUP_FLAG);
                self.safe_theme = safe_theme;
                self.ui = Some(UiRun { pid, started_at: now });
            }
            Err(e) => self.log(format!("could not start the launcher screen ({}): {e}", program.display())),
        }
    }

    fn ui_process_name(&self) -> String {
        self.opts.ui.program.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
    }

    /// Plan §4.3 ladder for the UI: show and raise it; if something else holds
    /// the front, minimize that and raise again. Closing the intruder is the
    /// watchdog's last step (rule 2, after three attempts).
    fn raise_ui(&mut self) {
        let Some(ui) = self.ui_window else { return };
        self.desk.set_visible(ui, true);
        if self.desk.raise(ui) {
            return;
        }
        let windows = self.desk.windows();
        let front = self.desk.foreground().and_then(|f| windows.into_iter().find(|w| w.id == f));
        if let Some(w) = front
            && w.id != ui
            && !DEFAULT_EXCEPTIONS.contains(&w.process.as_str())
        {
            self.desk.minimize(w.id);
            if self.desk.raise(ui) {
                return;
            }
        }
        self.log("could not bring the home screen to the front yet; trying again");
    }

    // ----- apps ---------------------------------------------------------------

    /// The browser for a website tile. A missing choice is never a failure:
    /// another installed browser stands in. `profile` is the tile's profile
    /// folder name (`None` for the person's own profile).
    fn pick_browser(&mut self, choice: BrowserChoice, profile: Option<&str>) -> Result<(BrowserKind, PathBuf), String> {
        let wanted = match choice {
            BrowserChoice::Auto => self.config.default_browser,
            BrowserChoice::Edge => Some(BrowserKind::Edge),
            BrowserChoice::Chrome => Some(BrowserKind::Chrome),
            BrowserChoice::Brave => Some(BrowserKind::Brave),
            BrowserChoice::Firefox => Some(BrowserKind::Firefox),
        };
        if let Some(kind) = wanted {
            if let Some(path) = self.opts.browsers.get(&kind) {
                return Ok((kind, path.clone()));
            }
            self.log(format!("{kind:?} is not installed; using another browser"));
        }
        // Brave first once it is there (it blocks ads; brother, 9 December);
        // Edge, which every Windows has, stands in. But a site that already
        // has a profile folder in a browser (signed in there) stays in it, so
        // installing Brave signs nobody out.
        let order = [BrowserKind::Brave, BrowserKind::Edge, BrowserKind::Chrome, BrowserKind::Firefox];
        let used = |kind: BrowserKind| {
            profile.is_some_and(|name| self.opts.profiles_root.join(format!("{name}-{}", kind_name(kind))).is_dir())
        };
        let kind = order
            .into_iter()
            .filter(|kind| self.opts.browsers.contains_key(kind))
            .find(|&kind| used(kind))
            .or_else(|| order.into_iter().find(|kind| self.opts.browsers.contains_key(kind)));
        if let Some(kind) = kind {
            return Ok((kind, self.opts.browsers[&kind].clone()));
        }
        let line = missing_line("a web browser (Edge, Brave or Chrome)", "install Brave or Chrome, then try again");
        if self.opts.echo_log {
            println!("{line}");
        }
        Err("No web browser is installed. Ask your helper to install one.".into())
    }

    /// The program and arguments for an app (plan §3.6 step 1).
    fn command_for(&mut self, app: &AppEntry) -> Result<(PathBuf, Vec<String>, Option<PathBuf>), String> {
        match &app.launch {
            Launch::Website { url, browser, window_mode, user_agent, profile, installed_app_id } => {
                let (kind, exe) = match (profile, installed_browser(*browser)) {
                    // An installed web app lives in one browser: no other stands in.
                    (ProfileMode::UserProfile(_), Some(kind)) => match self.opts.browsers.get(&kind) {
                        Some(path) => (kind, path.clone()),
                        None => {
                            return Err(format!("This web app needs {}, which is not installed.", browser_name(kind)));
                        }
                    },
                    _ => {
                        let folder = match profile {
                            ProfileMode::Separate => Some(app.id.as_str()),
                            ProfileMode::Shared(name) => Some(name.as_str()),
                            ProfileMode::UserProfile(_) => None,
                        };
                        self.pick_browser(*browser, folder)?
                    }
                };
                let monitor = self.desk.tv_monitor();
                let screen = (monitor.width.max(640) as u32, monitor.height.max(480) as u32);
                let launch = WebLaunch {
                    app_id: &app.id,
                    url,
                    window_mode: *window_mode,
                    fullscreen: app.fullscreen,
                    user_agent,
                    profile,
                    installed_app_id: installed_app_id.as_deref(),
                    profiles_root: &self.opts.profiles_root,
                    screen,
                };
                Ok((exe, backend(kind).args(&launch), None))
            }
            Launch::Program { command, args, working_dir } => {
                let program = PathBuf::from(command);
                if program.is_absolute() && !program.exists() {
                    return Err(format!("The program was not found: {command}"));
                }
                Ok((program, args.clone(), working_dir.as_ref().map(PathBuf::from)))
            }
            Launch::Shortcut { path } => {
                let program = PathBuf::from(path);
                if !program.exists() {
                    return Err(format!("The shortcut was not found: {path}"));
                }
                Ok((program, Vec::new(), None))
            }
            Launch::StoreApp { app_user_model_id } => {
                Ok((PathBuf::from(format!("{STORE_APP_PREFIX}{app_user_model_id}")), Vec::new(), None))
            }
        }
    }

    fn spawn_app(&mut self, id: &str, now: Millis) -> Result<(), String> {
        let app = self.apps.get(id).cloned().ok_or_else(|| format!("There is no app called {id}."))?;
        let (program, args, dir) = self.command_for(&app)?;
        let before = self.desk.windows();
        self.exit_reported.remove(id);
        self.desk.spawn(id, &program, &args, dir.as_deref()).map_err(|e| format!("The app could not start: {e}"))?;
        self.takeover.start(id, app.fullscreen, AppKind::of(&app.launch), &before, now);
        self.log(format!("{id}: started {}", program.display()));
        self.count_launch(id);
        Ok(())
    }

    /// Order by use: one more start of `id` in launches.json (kept in the
    /// config folder, never sent anywhere). A failure is logged, never fatal;
    /// a file that does not read is left as it is and nothing is counted
    /// until it reads again (one count must not replace all of them).
    fn count_launch(&mut self, id: &str) {
        let paths = &self.opts.paths;
        let mut counts = match paths.load_launches() {
            Ok(counts) => counts,
            Err(e) => {
                self.log(format!("the launch was not counted: launches.json does not read ({e}); it is left as it is"));
                return;
            }
        };
        counts.add(id);
        if let Err(e) = launcher_core::config::write_json(&paths.launches_file(), &counts) {
            self.log(format!("the launch count could not be saved: {e}"));
        }
    }

    /// The app's windows: those of its tree, and its main window when that
    /// belongs to a process outside the tree (shortcuts, Store apps).
    fn app_windows(&self, app: &str) -> Vec<WindowId> {
        let tree = self.desk.pids(app);
        let mut ids: Vec<WindowId> =
            self.desk.windows().into_iter().filter(|w| tree.contains(&w.pid)).map(|w| w.id).collect();
        if let Some((a, id)) = self.takeover.target()
            && a == app
            && !ids.contains(&id)
            && self.window_alive(id)
        {
            ids.push(id);
        }
        ids
    }

    fn window_alive(&self, id: WindowId) -> bool {
        self.desk.window_rect(id).is_some()
    }

    fn request_close(&mut self, apps: &[String]) {
        for app in apps {
            for id in self.app_windows(app) {
                self.desk.close(id);
            }
        }
    }

    /// True while anything of the app is left: a process in its tree, its
    /// main window, or (while launching a shortcut or Store app that hands over
    /// to another process) the chance of a window still to come.
    fn app_alive(&self, app: &str) -> bool {
        if !self.desk.pids(app).is_empty() {
            return true;
        }
        if let Some((a, id)) = self.takeover.target()
            && a == app
            && self.window_alive(id)
        {
            return true;
        }
        let outside = self.apps.get(app).is_some_and(|e| AppKind::of(&e.launch) == AppKind::OutsideTree);
        outside && matches!(self.session.state(), State::Launching { .. })
    }

    // ----- requests -------------------------------------------------------------

    /// Starts an app as if its tile was chosen.
    pub fn launch(&mut self, app_id: &str, now: Millis) -> Result<(), String> {
        if !self.apps.contains_key(app_id) {
            return Err(format!("There is no app called {app_id}."));
        }
        if *self.session.state() != State::Home {
            return Err("Another app is still open or starting.".into());
        }
        self.feed(Event::LaunchRequested(app_id.into()), now);
        Ok(())
    }

    /// One action from the remote, the keyboard or the gamepad (the input seam).
    /// At home the UI gets every action. In an app only Home is acted on (the
    /// rest went to the app itself); Wave 2b turns Home on a `keepOpen` app
    /// into `HidePressed`.
    pub fn input(&mut self, action: Action, now: Millis) {
        self.update_input(now);
        // The desktop key: step aside at home, or come back from the desktop.
        // Not while the Buttons screen records a key (it may be that key).
        if action == Action::Desktop {
            if self.services.input.testing() {
                return;
            }
            if self.aside() {
                self.come_back(now);
            } else {
                self.go_to_desktop(now);
            }
            return;
        }
        let at_home = *self.session.state() == State::Home;
        if at_home {
            self.send(DaemonMessage::Input { action });
        }
        if action == Action::Home {
            if self.aside() {
                self.come_back(now);
            }
            self.feed(Event::HomePressed, now);
        }
        // The voice button is the daemon's: it owns the microphone (rule 1).
        match action {
            Action::Voice => self.voice_button(true),
            Action::VoiceEnd => self.voice_button(false),
            _ => {}
        }
    }

    /// The hidden admin combination: bring the launcher to the front and ask
    /// for the admin code.
    pub fn admin_menu(&mut self) {
        self.log("the admin combination was pressed");
        self.raise_ui();
        self.send(DaemonMessage::AdminMenu);
    }

    pub fn status(&self) -> DaemonStatus {
        let windows = self.desk.windows();
        let foreground = self
            .desk
            .foreground()
            .and_then(|f| windows.iter().find(|w| w.id == f))
            .map(|w| format!("{} \"{}\"", w.process, w.title));
        DaemonStatus {
            state: self.session.public_state(),
            foreground,
            running: self.desk.running().into_iter().filter(|a| a != UI_KEY).collect(),
            background: Vec::new(),
            ui_failures: self.session.ui_failures(),
            safe_theme: self.safe_theme,
            autolaunch: self.handler.autolaunch_status(),
            shell_mode: self.handler.shell_mode_status(),
            network: self.network.clone().unwrap_or_default(),
        }
    }

    /// The last network status, as `launcherctl status` and the UI see it.
    pub fn network(&self) -> Option<&launcher_core::protocol::NetworkStatus> {
        self.network.as_ref()
    }

    /// The apps that run now, without the UI, sorted so two looks compare.
    /// Like `app_alive`: an app's own processes, plus the window a takeover
    /// follows (an app that handed over to a process outside its tree, such
    /// as Spotify from the Store), plus an outside-tree app while it starts.
    fn running_apps(&self) -> Vec<String> {
        // Not `self.status()`: that also asks for the session state, which may be slow.
        let mut app_ids: BTreeSet<String> = self.desk.running().into_iter().filter(|a| a != UI_KEY).collect();
        if let Some((app, id)) = self.takeover.target()
            && self.window_alive(id)
        {
            app_ids.insert(app.to_string());
        }
        if matches!(self.session.state(), State::Launching { .. }) {
            for app in apps_of(self.session.state()) {
                if self.apps.get(&app).is_some_and(|e| AppKind::of(&e.launch) == AppKind::OutsideTree) {
                    app_ids.insert(app);
                }
            }
        }
        app_ids.into_iter().collect()
    }

    /// Says which apps run, and remembers it so the tick says only changes.
    fn send_running(&mut self) {
        let app_ids = self.running_apps();
        self.say_running(app_ids);
    }

    fn say_running(&mut self, app_ids: Vec<String>) {
        self.running_said = Some(app_ids.clone());
        self.send(DaemonMessage::Running { app_ids, background: Vec::new() });
    }

    /// Says the running apps again when they changed since the UI last heard
    /// (an app started, ended or was closed), so "Still open" stays true.
    /// The list is worked out once per tick.
    fn say_running_changes(&mut self) {
        if self.running_said.is_none() {
            return;
        }
        let now_running = self.running_apps();
        if self.running_said.as_ref() != Some(&now_running) {
            self.say_running(now_running);
        }
    }

    /// One message from the pipe servers, the input thread or a job.
    pub fn handle(&mut self, incoming: Incoming, now: Millis) {
        match incoming {
            Incoming::UiConnected => {
                let state = self.session.public_state();
                self.send(DaemonMessage::State { state });
            }
            Incoming::UiDisconnected => self.log("the launcher screen disconnected"),
            Incoming::Ui(message) => self.handle_ui(message, now),
            Incoming::Ctl { request, reply } => {
                let response = self.handle_ctl(request, now);
                let _ = reply.send(response);
            }
            Incoming::Input(action) => self.input(action, now),
            Incoming::AdminMenu => self.admin_menu(),
            Incoming::AltTab => self.alt_tab(now),
            Incoming::RawPress(press) => {
                if self.services.input.testing() {
                    self.send(DaemonMessage::SetupEvent {
                        event: launcher_core::protocol::SetupEvent::RawPress { press },
                    });
                }
            }
            Incoming::JobDone(done) => self.job_done(done),
            Incoming::Voice(event) => self.voice_event(event),
            Incoming::Update(event) => self.update_event(event, now),
        }
    }

    fn handle_ui(&mut self, message: UiMessage, now: Millis) {
        match message {
            UiMessage::Ready { protocol, shell } => {
                if protocol != PROTOCOL_VERSION {
                    self.log(format!(
                        "the launcher screen speaks protocol {protocol}, this daemon {PROTOCOL_VERSION}; reinstall the launcher"
                    ));
                    return;
                }
                self.log(format!("the launcher screen is ready ({shell})"));
                self.last_heartbeat = Some(now);
                self.feed(Event::UiReady, now);
                self.send_running();
                let skin = self.skin_message();
                self.send(skin);
                let display = self.display_message();
                self.send(display);
                let settings = self.ui_settings_message();
                self.send(settings);
                // Always, `None` too: a UI that starts again after the music
                // stopped must not keep the old song (review 12 December, #7).
                self.send(DaemonMessage::NowPlaying { session: self.now_playing.clone() });
                let shells = self.shell_settings_message();
                self.send(shells);
                self.send_input_map();
                self.send_voice_status(false);
                self.update_ui_ready();
                self.send_update_status();
                if let Some(status) = self.network.clone() {
                    self.send(DaemonMessage::Network { status });
                }
            }
            UiMessage::Heartbeat { .. } => self.last_heartbeat = Some(now),
            UiMessage::Launch { app_id } => {
                if let Err(message) = self.launch(&app_id, now) {
                    self.send(DaemonMessage::LaunchFailed { app_id, message });
                }
            }
            UiMessage::Home => self.feed(Event::HomePressed, now),
            UiMessage::Running => self.send_running(),
            UiMessage::SaveApp { app } => match save_app_files(&self.opts.paths, &app) {
                Ok(()) => self.config_changed(ConfigFile::Apps),
                Err(e) => self.notice(format!("There was a problem saving the app {}: {e}", app.name)),
            },
            UiMessage::DeleteApp { app_id } => match remove_app_files(&self.opts.paths, &app_id) {
                Ok(()) => self.config_changed(ConfigFile::Apps),
                Err(e) => self.notice(format!("The app was not removed: {e}")),
            },
            UiMessage::SaveRows { rows } => match save_rows(&self.opts.paths, &rows) {
                Ok(()) => self.config_changed(ConfigFile::Rows),
                Err(e) => self.notice(format!("The rows were not saved: {e}")),
            },
            UiMessage::RenameApp { app_id, name } => match rename_app(&self.opts.paths, &app_id, &name) {
                Ok(()) => self.config_changed(ConfigFile::Apps),
                Err(e) => self.notice(format!("The tile was not renamed: {e}.")),
            },
            UiMessage::RenameRow { row_id, title } => match rename_row(&self.opts.paths, &row_id, &title) {
                Ok(()) => self.config_changed(ConfigFile::Rows),
                Err(e) => self.notice(format!("The row was not renamed: {e}.")),
            },
            UiMessage::AddRow { title, app_id } => {
                self.edit_rows("The row was not added", |rows| {
                    let id = rows.add_row(&title)?;
                    match app_id {
                        Some(app) => rows.move_app(&app, &id, None),
                        None => Ok(()),
                    }
                });
            }
            UiMessage::RemoveRow { row_id } => {
                self.edit_rows("The row was not removed", |rows| rows.remove_row(&row_id));
            }
            UiMessage::MoveRow { row_id, by, past_hidden } => {
                self.edit_rows_shown("The row was not moved", |rows, shown| match past_hidden {
                    true => rows.move_row_past_hidden(&row_id, by, shown),
                    false => rows.move_row(&row_id, by),
                });
            }
            UiMessage::MoveApp { app_id, row_id, index, by } => {
                self.edit_rows_shown("The tile was not moved", |rows, shown| match by {
                    Some(by) => rows.move_app_by(&app_id, by, shown),
                    None => rows.move_app(&app_id, &row_id, index),
                });
            }
            UiMessage::SetRowOrder { row_id, order } => {
                self.edit_rows("The row's order was not changed", |rows| rows.set_order(&row_id, order));
            }
            UiMessage::RecentRow { on } => {
                self.edit_rows("The Recently used row was not changed", |rows| {
                    rows.recently_used = on;
                    Ok(())
                });
            }
            UiMessage::Autolaunch(request) => {
                let reply = self.handler.autolaunch(request, now);
                self.forward(reply);
            }
            UiMessage::ShellMode(request) => {
                let reply = self.handler.shell_mode(request, now);
                self.forward(reply);
            }
            UiMessage::Eject { drive } => self.log(format!("eject {drive}: USB drives are not built yet")),
            UiMessage::Update(request) => self.update_request_ui(request, now),
            UiMessage::ExitToDesktop => {
                // Settings > General > Close Tenfoot: the window closes, the taskbar
                // comes back and the daemon ends. Apps still open stay open.
                self.log("closing Tenfoot for this session (the Start menu opens it again)");
                self.desk.set_taskbar_hidden(false);
                self.desk.kill_tree(UI_KEY);
                self.ui = None;
                self.ui_pending = None;
                self.exit_requested = true;
            }
            UiMessage::GoToDesktop => self.go_to_desktop(now),
            UiMessage::ScreenMode { mode } => self.set_screen_mode(mode),
            UiMessage::Theme(request) => self.theme(request),
            UiMessage::Icons { request } => self.icons(request),
            UiMessage::Setup { id, request } => self.setup(id, request, now),
            UiMessage::Display { text_scale, reduce_motion, lite } => self.display(text_scale, reduce_motion, lite),
            UiMessage::Weather(request) => self.weather(request),
            UiMessage::CloseApp { app_id } => self.close_app(&app_id, now),
            // The now-playing card's buttons; the worker ignores them while
            // "Show what's playing" is off.
            UiMessage::Media(request) => self.services.media.send(MediaCommand::Control(request)),
            UiMessage::AudioLevels { on } => {
                if on {
                    self.notice("The music picture is not built yet.");
                }
            }
            UiMessage::Radio(_) => self.send(DaemonMessage::Radio {
                reply: launcher_core::protocol::RadioReply::Failed { message: "Radio is not built yet.".into() },
            }),
            UiMessage::Catalog(request) => self.catalog(request),
            UiMessage::InstalledApps => {
                let scan = self.services.apps.clone();
                self.job("installed-apps", move |_| JobDone {
                    messages: vec![crate::library::installed(scan.as_ref())],
                    ..JobDone::default()
                });
            }
            UiMessage::AddApp { app, row_id } => {
                let (reply, changed) = crate::library::add_app(&self.opts.paths, &app, row_id.as_deref());
                if changed {
                    self.config_changed(ConfigFile::Apps);
                }
                self.send(reply);
            }
            UiMessage::CallForHelp { .. } => {
                self.send(DaemonMessage::HelpFailed { message: "Call for help is not built yet.".into() })
            }
            UiMessage::Wifi(request) => {
                let control = self.services.wifi.clone();
                self.job("wifi", move |_| JobDone {
                    messages: crate::network::handle(control.as_ref(), &request),
                    ..JobDone::default()
                });
            }
            UiMessage::UiSettings { on_screen_keyboard, home_widgets, code_asks, show_now_playing } => {
                self.ui_settings(on_screen_keyboard, home_widgets, code_asks, show_now_playing)
            }
            UiMessage::ShellSettings { shell, options } => self.shell_settings(&shell, &options),
            UiMessage::Buttons(request) => {
                let (reply, changed) = crate::input::map::buttons_request(&self.opts.paths, &request);
                if changed {
                    self.services.input.request_reload();
                }
                self.send(reply);
                if changed {
                    self.send_input_map();
                }
            }
            UiMessage::Voice(request) => self.voice_request(request),
            UiMessage::SystemKeyboard { show } => {
                let keyboard = self.services.keyboard.clone();
                self.job("keyboard", move |_| {
                    let result = if show { keyboard.show() } else { keyboard.hide() };
                    let messages = match result {
                        Ok(()) => Vec::new(),
                        Err(message) => vec![DaemonMessage::Notice { message }],
                    };
                    JobDone { messages, ..JobDone::default() }
                });
            }
        }
    }

    /// The app library (`library.rs`): a search runs as a job (it may list the
    /// Store apps once); adding writes the files here, on the loop.
    fn catalog(&mut self, request: launcher_core::protocol::CatalogRequest) {
        use launcher_core::protocol::{CatalogReply, CatalogRequest};
        match request {
            CatalogRequest::Categories => {
                let categories = self.catalog.categories.clone();
                self.send(DaemonMessage::Catalog { reply: CatalogReply::Categories { categories } });
            }
            CatalogRequest::Search { query, category } => {
                let (catalog, scan) = (self.catalog.clone(), self.services.apps.clone());
                self.job("catalog", move |_| JobDone {
                    messages: vec![crate::library::search(&catalog, scan.as_ref(), &query, category.as_deref())],
                    ..JobDone::default()
                });
            }
            CatalogRequest::Add { entry_id, row_id } => {
                let scan = self.services.apps.clone();
                let (reply, changed) =
                    crate::library::add_entry(&self.catalog, scan.as_ref(), &self.opts.paths, &entry_id, &row_id);
                if changed {
                    self.config_changed(ConfigFile::Apps);
                }
                self.send(reply);
            }
            CatalogRequest::Install { entry_id } => {
                let reply = crate::library::install(&self.catalog, &entry_id);
                self.send(reply);
            }
        }
    }

    /// `closeApp`: the app in front closes (like Home today). Closing an app
    /// kept in the background is Wave 2b.
    fn close_app(&mut self, app_id: &str, now: Millis) {
        let in_front = match self.session.state() {
            State::Launching { app, .. } => app == app_id,
            State::App { apps } => apps.iter().any(|a| a == app_id),
            _ => false,
        };
        if in_front {
            self.feed(Event::ClosePressed, now);
        } else {
            self.notice(launcher_core::sentences::close_not_in_front());
        }
    }

    /// A plain sentence on the TV (and in the log).
    fn notice(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.log(&message);
        self.send(DaemonMessage::Notice { message });
    }

    /// Sends a session handler's messages, and its error as a notice; keeps
    /// config.json's autolaunch and shellMode in line with the real state.
    fn forward(&mut self, reply: SessionReply) {
        reply.messages.into_iter().for_each(|m| self.send(m));
        if let Some(e) = reply.error {
            self.notice(e);
        }
        self.sync_session_config();
    }

    fn sync_session_config(&mut self) {
        if self.handler.sync_config(&mut self.config)
            && let Err(e) = self.opts.paths.save_config(&self.config)
        {
            self.log(format!("config.json not saved: {e}"));
        }
    }

    /// `inputMap`: the keys `input.json` remaps, so the UI leaves them alone.
    fn send_input_map(&mut self) {
        let remapped_keys = crate::input::map::remapped_keys(&self.opts.paths);
        self.send(DaemonMessage::InputMap { remapped_keys });
    }

    /// Rows your way: one change to rows.json, written by the daemon; a refused
    /// change leaves the file as it was and says why.
    fn edit_rows(&mut self, failed: &str, change: impl FnOnce(&mut RowsFile) -> Result<(), String>) {
        self.edit_rows_shown(failed, |rows, _| change(rows));
    }

    fn edit_rows_shown(
        &mut self,
        failed: &str,
        change: impl FnOnce(&mut RowsFile, &dyn Fn(&str) -> bool) -> Result<(), String>,
    ) {
        match edit_rows_shown(&self.opts.paths, change) {
            Ok(()) => self.config_changed(ConfigFile::Rows),
            Err(e) => self.notice(format!("{failed}: {e}.")),
        }
    }

    fn config_changed(&mut self, what: ConfigFile) {
        self.reload();
        self.send(DaemonMessage::ConfigChanged { what });
    }

    fn handle_ctl(&mut self, request: CtlRequest, now: Millis) -> CtlResponse {
        let ok = |message: Option<String>| CtlResponse { ok: true, message, status: None, update: None };
        let fail = |message: String| CtlResponse { ok: false, message: Some(message), status: None, update: None };
        match request {
            CtlRequest::Status => CtlResponse { ok: true, message: None, status: Some(self.status()), update: None },
            CtlRequest::Inject { action } => {
                self.input(action, now);
                ok(None)
            }
            CtlRequest::Launch { app_id } => match self.launch(&app_id, now) {
                Ok(()) => ok(Some(format!("starting {app_id}"))),
                Err(e) => fail(e),
            },
            CtlRequest::Reload { what } => {
                self.config_changed(what);
                match what {
                    ConfigFile::Skin => {
                        let skin = self.skin_message();
                        self.send(skin);
                    }
                    ConfigFile::Config => {
                        let display = self.display_message();
                        self.send(display);
                    }
                    ConfigFile::Apps | ConfigFile::Rows => {}
                }
                ok(None)
            }
            CtlRequest::Autolaunch(request) => {
                let reply = self.handler.autolaunch(request, now);
                self.ctl_session(reply)
            }
            CtlRequest::ShellMode(request) => {
                let reply = self.handler.shell_mode(request, now);
                self.ctl_session(reply)
            }
            CtlRequest::Cec(CecRequest::Status | CecRequest::On | CecRequest::Standby) => {
                fail("HDMI-CEC is not built yet.".into())
            }
            CtlRequest::Update(request) => self.update_request_ctl(request, now),
        }
    }

    fn ctl_session(&mut self, reply: SessionReply) -> CtlResponse {
        let text = reply.messages.iter().map(|m| serde_json::to_string(m).unwrap_or_default()).collect::<Vec<_>>();
        reply.messages.into_iter().for_each(|m| self.send(m));
        self.sync_session_config();
        match reply.error {
            None => CtlResponse { ok: true, message: Some(text.join("\n")), status: None, update: None },
            Some(e) => CtlResponse { ok: false, message: Some(e), status: None, update: None },
        }
    }

    // ----- background jobs -------------------------------------------------------

    /// Runs slow work (downloads, installers) off the loop. `work` may send
    /// progress to the UI through the outbox it is given; what it returns
    /// comes back as `Incoming::JobDone`. Without a job channel it runs now.
    fn job(&mut self, name: &str, work: impl FnOnce(&UiOutbox) -> JobDone + Send + 'static) {
        match self.services.jobs.clone() {
            Some(tx) => {
                let outbox = self.outbox.clone();
                let spawned = std::thread::Builder::new().name(format!("job-{name}")).spawn(move || {
                    let done = work(&outbox);
                    let _ = tx.send(Incoming::JobDone(done));
                });
                if let Err(e) = spawned {
                    self.notice(format!("Tenfoot could not start this ({e})."));
                }
            }
            None => {
                let done = work(&self.outbox);
                self.job_done(done);
            }
        }
    }

    fn job_done(&mut self, done: JobDone) {
        if done.rescan_browsers {
            self.opts.browsers = find_browsers();
        }
        for m in done.messages {
            // The network status is kept, and sent only when it changed.
            if let DaemonMessage::Network { status } = &m {
                if self.network.as_ref() == Some(status) {
                    continue;
                }
                self.log(format!("network: {}", describe_network(status)));
                self.network = Some(status.clone());
            }
            if let DaemonMessage::NowPlaying { session } = &m {
                self.now_playing.clone_from(session);
            }
            self.send(m);
        }
        if let Some(what) = done.changed {
            self.config_changed(what);
        }
        if let Some(prepared) = done.wallpaper {
            self.wallpaper_ready(prepared);
        }
    }

    /// Moves a running setup self-test along (each tick).
    fn self_test_step(&mut self, now: Millis) {
        let Some(test) = self.self_test.clone() else { return };
        let finish = |d: &mut Daemon<D>, ok: bool, message: String| {
            d.self_test = None;
            let result = launcher_core::protocol::SelfTestResult { app_id: test.app.clone(), ok, message };
            d.send(DaemonMessage::setup_ok(test.id, &result));
        };
        if let Some((app, message)) = self.last_failure.take()
            && app == test.app
        {
            return finish(self, false, message);
        }
        match self.session.state().clone() {
            State::App { apps } if !test.returning && apps.contains(&test.app) => {
                if let Some(t) = &mut self.self_test {
                    t.returning = true;
                }
                self.feed(Event::HomePressed, now);
            }
            State::Home if test.returning => finish(self, true, "Opened and came back.".into()),
            State::Home => finish(self, false, "The app closed before it opened.".into()),
            _ if now.saturating_sub(test.since) >= SELF_TEST_LIMIT => {
                self.feed(Event::HomePressed, now);
                finish(self, false, "The app did not open and come back in time.".into());
            }
            _ => {}
        }
    }

    // ----- the 500 ms step ------------------------------------------------------

    /// One pass of the loop: snapshot, exits, timeouts, watchdog, fullscreen.
    pub fn tick(&mut self, now: Millis) {
        self.start_ui_if_due(now);
        self.voice_check_front();
        let reply = self.handler.tick(now);
        if !reply.messages.is_empty() || reply.error.is_some() {
            self.forward(reply);
        }
        self.self_test_step(now);
        self.update_tick(now);
        let windows = self.desk.windows();
        let foreground = self.desk.foreground();

        // The UI: our process if it still runs, plus any other copy of it.
        let ui_tree = self.desk.pids(UI_KEY);
        if let Some(run) = self.ui
            && !ui_tree.contains(&run.pid)
        {
            self.log("the launcher screen has ended");
            self.ui = None;
            self.ui_window = None;
        }
        let ui_name = self.ui_process_name();
        let mut ui_processes: Vec<UiProcess> =
            self.ui.iter().map(|r| UiProcess { pid: r.pid, started_at: r.started_at }).collect();
        let mut seen_foreign = BTreeSet::new();
        for w in &windows {
            if w.process == ui_name && !ui_tree.contains(&w.pid) && seen_foreign.insert(w.pid) {
                let first = *self.foreign_ui.entry(w.pid).or_insert(now);
                // Always newer than ours, so the watchdog ends the copy.
                ui_processes.push(UiProcess { pid: w.pid, started_at: first.max(Millis::MAX / 2) });
            }
        }
        self.foreign_ui.retain(|pid, _| seen_foreign.contains(pid));
        if let Some(run) = self.ui
            && let Some(w) = windows.iter().find(|w| w.pid == run.pid)
        {
            self.ui_window = Some(w.id);
        }
        let ui_pids: BTreeSet<u32> = ui_processes.iter().map(|u| u.pid).collect();

        // Apps: exits and the end of the tree.
        let current = apps_of(self.session.state());
        if matches!(self.session.state(), State::Launching { .. } | State::App { .. }) {
            let launching = matches!(self.session.state(), State::Launching { .. });
            for app in &current {
                // A launcher stub that ends once it has started the real
                // program is not an exit: not while a window of the app is
                // left, and not while it starts and its tree still runs (the
                // window may come in the same tick, or later; the launch
                // timeout covers one that never comes). A shortcut or Store
                // app may hand over to a process outside the tree (Spotify
                // from the Store does), so while it launches an empty tree is
                // no exit either.
                let window_left = !self.app_windows(app).is_empty();
                let outside = self.apps.get(app).is_some_and(|e| AppKind::of(&e.launch) == AppKind::OutsideTree);
                let starting = launching && (outside || !self.desk.pids(app).is_empty());
                if let Some(code) = self.desk.exit_code(app)
                    && !window_left
                    && !starting
                    && self.exit_reported.insert(app.clone())
                {
                    self.log(format!("{app}: ended by itself (exit code {code})"));
                    self.send(DaemonMessage::AppExited { app_id: app.clone(), code: Some(code) });
                    self.feed(Event::AppExited(app.clone()), now);
                }
            }
        }
        let current = apps_of(self.session.state());
        if !current.is_empty() && !current.iter().any(|a| self.app_alive(a)) {
            self.feed(Event::AppsGone, now);
        } else if let State::Returning { since, .. } = self.session.state()
            && now.saturating_sub(*since) >= FORCE_HOME_AFTER
        {
            self.log("apps did not end in time; going home anyway (a window may be left behind)");
            self.feed(Event::AppsGone, now);
        }

        self.feed(Event::Tick, now);
        self.say_running_changes();

        // Stepped aside for the desktop, or back (`desktop.rs`).
        self.check_aside(&windows, foreground, now);

        // The watchdog. Other windows are pushed back in TV-only mode and in a TV
        // box; on a Shared PC, Alt+Tab to another program is the person's choice.
        // While Tenfoot is aside, nothing is pushed back and no heartbeat is due.
        let keep_in_front = self.config.shell_mode || self.config.screen_mode() == ScreenMode::TvBox;
        self.watchdog.set_keep_in_front(keep_in_front);
        self.takeover.set_keep_in_front(keep_in_front && self.aside.is_none());
        let state = self.session.state().clone();
        let mut app_pids = BTreeSet::new();
        for app in apps_of(&state) {
            app_pids.extend(self.desk.pids(&app));
        }
        if let Some((_, id)) = self.takeover.target()
            && let Some(w) = windows.iter().find(|w| w.id == id)
        {
            app_pids.insert(w.pid);
        }
        let snapshot = Snapshot {
            now,
            ui_processes,
            windows: windows.clone(),
            foreground,
            app_pids,
            last_heartbeat: self.last_heartbeat,
        };
        let phase = if self.aside.is_some() { Phase::Busy } else { phase_of(&state) };
        let actions = self.watchdog.check(&snapshot, phase);
        for action in actions {
            self.watchdog_action(action, &windows, now);
        }

        // Feature C.
        let state = self.session.state().clone();
        let tree = self.takeover.app().map(|a| self.desk.pids(a)).unwrap_or_default();
        let windows = self.desk.windows();
        let foreground = self.desk.foreground();
        let scene = Scene { now, windows: &windows, foreground, tree: &tree, ui_pids: &ui_pids };
        for event in self.takeover.tick(&mut self.desk, &scene, &state) {
            match event {
                fullscreen::Event::Found { app, .. } => self.feed(Event::AppWindowAppeared(app), now),
                fullscreen::Event::Log(line) => self.log(line),
            }
        }
    }

    fn watchdog_action(&mut self, action: WdAction, windows: &[watchdog::Window], now: Millis) {
        match action {
            WdAction::UiFailed(why) => {
                let heard = match self.last_heartbeat {
                    Some(t) => format!("last heartbeat {:.1} s ago", now.saturating_sub(t) as f64 / 1000.0),
                    None => "no heartbeat yet".to_owned(),
                };
                self.log(format!("restarting the launcher screen: {why} ({heard})"));
                self.feed(Event::UiFailed, now);
            }
            WdAction::EndUi(pid) => {
                self.log(format!("a second copy of the launcher screen (process {pid}) is being closed"));
                for w in windows.iter().filter(|w| w.pid == pid) {
                    self.desk.close(w.id);
                }
            }
            WdAction::RaiseUi => self.raise_ui(),
            WdAction::Minimize(id) => self.desk.minimize(id),
            WdAction::Close(id) => self.desk.close(id),
            WdAction::Log(line) => self.log(line),
        }
    }

    /// Leaves TV mode: ends the apps and the UI and shows the taskbar.
    pub fn shutdown(&mut self) {
        for app in self.desk.running() {
            self.desk.kill_tree(&app);
        }
        self.takeover.home(&mut self.desk);
    }
}

// ----- the loop -------------------------------------------------------------------

/// Milliseconds since the loop started.
pub trait Clock {
    fn now(&self) -> Millis;
}

pub struct RealClock(Instant);

impl RealClock {
    pub fn new() -> RealClock {
        RealClock(Instant::now())
    }
}

impl Default for RealClock {
    fn default() -> Self {
        RealClock::new()
    }
}

impl Clock for RealClock {
    fn now(&self) -> Millis {
        self.0.elapsed().as_millis() as Millis
    }
}

/// Runs until every sender of `incoming` is gone or the UI asks to leave TV
/// mode. Ticks every [`watchdog::PERIOD`] and handles messages in between.
pub fn run_loop<D: Desktop>(daemon: &mut Daemon<D>, incoming: &Receiver<Incoming>, clock: &dyn Clock) {
    let mut next_tick = clock.now();
    loop {
        // What queued up while the loop was busy comes first: a slow step in
        // the daemon must never count as a missed UI heartbeat.
        while let Ok(message) = incoming.try_recv() {
            daemon.handle(message, clock.now());
            if daemon.exit_requested() {
                daemon.shutdown();
                return;
            }
        }
        let now = clock.now();
        if now >= next_tick {
            daemon.tick(now);
            next_tick = now + watchdog::PERIOD;
        }
        if daemon.exit_requested() {
            break;
        }
        let wait = next_tick.saturating_sub(clock.now());
        match incoming.recv_timeout(Duration::from_millis(wait)) {
            Ok(message) => daemon.handle(message, clock.now()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if daemon.exit_requested() {
            break;
        }
    }
    daemon.shutdown();
}

/// What the platform parts plug into [`run_daemon_with`].
#[derive(Default)]
pub struct Hooks {
    /// Start the UI and control pipe servers. They send [`Incoming`] on the
    /// sender and write the receiver's messages to the UI.
    #[allow(clippy::type_complexity)]
    pub start_pipes: Option<Box<dyn FnOnce(Sender<Incoming>, Receiver<DaemonMessage>)>>,
    /// Start the input readers; send with [`send_action`]. The run loop keeps
    /// the [`InputShared`] up to date.
    #[allow(clippy::type_complexity)]
    pub start_input: Option<Box<dyn FnOnce(Sender<Incoming>, InputShared)>>,
    /// Features B and D.
    pub session: Option<Box<dyn SessionHandler>>,
    /// Runs the setup scripts (Windows PowerShell, hidden).
    pub scripts: Option<Arc<dyn Scripts>>,
    /// Network status and Wi-Fi; watched every `network::POLL`.
    pub network: Option<Arc<dyn NetworkControl>>,
    /// The system's on-screen keyboard (added on slint-rebuild).
    pub keyboard: Option<Arc<dyn SystemKeyboard>>,
    /// The apps already on this PC, read only (the app library; added on slint-rebuild).
    pub apps: Option<Arc<dyn AppScan>>,
    /// The microphones (voice to text; added on slint-rebuild).
    pub microphones: Option<Arc<dyn crate::voice::Microphones>>,
    /// Runs the updater's installer (added on slint-rebuild).
    pub installer: Option<Arc<dyn crate::update::RunInstaller>>,
    /// The system's media sessions (basic now playing, 9 December 2026).
    pub media: Option<Arc<dyn MediaSessions>>,
}

/// The network status in a log line (no network names: the log may be shared).
fn describe_network(status: &launcher_core::protocol::NetworkStatus) -> String {
    use launcher_core::protocol::ConnectionKind;
    let kind = match status.kind {
        ConnectionKind::Wired => "cable".to_string(),
        ConnectionKind::Wifi => format!("Wi-Fi, signal {}", status.signal.unwrap_or(0)),
        ConnectionKind::None => "not connected".to_string(),
    };
    let internet = if status.internet { "internet" } else { "no internet" };
    let adapter = if status.wifi_adapter { "" } else { ", no Wi-Fi adapter" };
    format!("{kind}, {internet}{adapter}")
}

/// The browser a tile names (`None` for `auto`).
fn installed_browser(choice: BrowserChoice) -> Option<BrowserKind> {
    match choice {
        BrowserChoice::Auto => None,
        BrowserChoice::Edge => Some(BrowserKind::Edge),
        BrowserChoice::Chrome => Some(BrowserKind::Chrome),
        BrowserChoice::Brave => Some(BrowserKind::Brave),
        BrowserChoice::Firefox => Some(BrowserKind::Firefox),
    }
}

/// A browser's name as people know it.
fn browser_name(kind: BrowserKind) -> &'static str {
    match kind {
        BrowserKind::Edge => "Microsoft Edge",
        BrowserKind::Chrome => "Google Chrome",
        BrowserKind::Brave => "Brave",
        BrowserKind::Firefox => "Firefox",
    }
}

/// `MISSING: <what>  How to fix: <how>` (CLAUDE.md).
pub fn missing_line(what: &str, how: &str) -> String {
    format!("MISSING: {what}  How to fix: {how}")
}

/// Browsers in their usual install folders.
pub fn find_browsers() -> HashMap<BrowserKind, PathBuf> {
    let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .iter()
        .filter_map(|v| std::env::var_os(v).map(PathBuf::from))
        .collect();
    let candidates: [(BrowserKind, &str); 4] = [
        (BrowserKind::Edge, r"Microsoft\Edge\Application\msedge.exe"),
        (BrowserKind::Brave, r"BraveSoftware\Brave-Browser\Application\brave.exe"),
        (BrowserKind::Chrome, r"Google\Chrome\Application\chrome.exe"),
        (BrowserKind::Firefox, r"Mozilla Firefox\firefox.exe"),
    ];
    let mut found = HashMap::new();
    for (kind, rel) in candidates {
        if let Some(path) = roots.iter().map(|r| r.join(rel)).find(|p| p.exists()) {
            found.insert(kind, path);
        }
    }
    found
}

/// The laptop-test gate (CLAUDE.md, safety on the build laptop): outside laptop test mode every
/// window may be changed; in it, only a window whose process the daemon started (`ours`), and never
/// one it cannot find.
pub fn touch_allowed(laptop_test: bool, window_pid: Option<u32>, ours: &BTreeSet<u32>) -> bool {
    if !laptop_test {
        return true;
    }
    window_pid.is_some_and(|pid| ours.contains(&pid))
}

/// The refusal for a synthetic key press in laptop test mode.
pub const NO_SYNTHETIC_INPUT: &str = "laptop test: no synthetic input";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_line_format() {
        assert_eq!(missing_line("a", "b"), "MISSING: a  How to fix: b");
    }

    #[test]
    fn send_action_is_an_input() {
        let (tx, rx) = channel();
        assert!(send_action(&tx, Action::Down));
        assert!(matches!(rx.recv().unwrap(), Incoming::Input(Action::Down)));
    }

    #[test]
    fn laptop_test_touches_only_windows_tenfoot_started() {
        let ours: BTreeSet<u32> = [10, 11].into_iter().collect();
        assert!(touch_allowed(false, Some(99), &ours), "outside laptop test every window may change");
        assert!(touch_allowed(false, None, &ours));
        assert!(touch_allowed(true, Some(11), &ours), "a window of a program Tenfoot started");
        assert!(!touch_allowed(true, Some(99), &ours), "someone else's window is left alone");
        assert!(!touch_allowed(true, None, &ours), "a window that cannot be found is left alone");
        assert!(!touch_allowed(true, Some(10), &BTreeSet::new()), "nothing started, nothing touched");
    }

    #[test]
    fn phases_follow_the_state() {
        assert_eq!(phase_of(&State::Home), Phase::Home);
        assert_eq!(phase_of(&State::Booting { since: 0 }), Phase::Starting);
        assert_eq!(phase_of(&State::Launching { app: "a".into(), since: 0 }), Phase::Busy);
        assert_eq!(phase_of(&State::Returning { apps: vec![], since: 0, killed: false }), Phase::Busy);
        assert_eq!(phase_of(&State::App { apps: vec![] }), Phase::App);
    }
}
