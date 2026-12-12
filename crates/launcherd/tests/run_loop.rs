//! The daemon's run loop on the fake desktop with a fake clock: the session
//! state machine, the watchdog, feature C and the IPC seam working together.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use launcher_core::apps::{AppEntry, BrowserChoice, FullscreenMode, Launch, ProfileMode, UserAgent, WindowMode};
use launcher_core::browsers::BrowserKind;
use launcher_core::config::{ConfigPaths, TemperatureUnit};
use launcher_core::protocol::{
    Action, ConfigFile, CtlRequest, CtlResponse, DaemonMessage, InstallChoice, PROTOCOL_VERSION, SessionState,
    SetupEvent, SetupRequest, ThemeRequest, UiMessage, WeatherRequest,
};
use launcherd::ipc::Incoming;
use launcherd::platform::fake::windows::{Call, FakeDesktop};
use launcherd::platform::{AppProcesses, FullscreenControl, WindowSystem};
use launcherd::setup::FakeScripts;
use launcherd::state::{CLOSE_GRACE, Millis, State};
use launcherd::supervisor::{
    Clock, Daemon, FORCE_HOME_AFTER, NoSession, Options, SAFE_THEME_FLAG, SETUP_FLAG, Services, UI_KEY, UiCommand,
    run_loop,
};
use launcherd::watchdog::WindowId;

const UI_WIN: WindowId = 1;

struct Rig {
    d: Daemon<FakeDesktop>,
    out: Receiver<DaemonMessage>,
    now: Millis,
    root: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn program(id: &str, mode: FullscreenMode) -> AppEntry {
    AppEntry {
        schema: 1,
        id: id.into(),
        name: id.into(),
        launch: Launch::Program { command: format!("{id}.exe"), args: vec![], working_dir: None },
        icon: Default::default(),
        tile: Default::default(),
        fullscreen: mode,
        keep_open: false,
        start_hidden: false,
    }
}

fn website(id: &str, browser: BrowserChoice) -> AppEntry {
    AppEntry {
        launch: Launch::Website {
            url: "https://www.youtube.com/tv".into(),
            browser,
            window_mode: WindowMode::Fullscreen,
            user_agent: UserAgent::Television,
            profile: ProfileMode::Separate,
            installed_app_id: None,
        },
        ..program(id, FullscreenMode::Auto)
    }
}

impl Rig {
    fn new(name: &str, apps: &[AppEntry], browsers: &[(BrowserKind, &str)]) -> Rig {
        Rig::build(name, apps, browsers, vec![], false)
    }

    fn with_ui_args(name: &str, apps: &[AppEntry], browsers: &[(BrowserKind, &str)], ui_args: Vec<String>) -> Rig {
        Rig::build(name, apps, browsers, ui_args, false)
    }

    /// TV-only mode on (config.json `shellMode`): Tenfoot keeps the screen.
    fn tv_only(name: &str) -> Rig {
        Rig::build(name, &[], &[], vec![], true)
    }

    fn build(
        name: &str,
        apps: &[AppEntry],
        browsers: &[(BrowserKind, &str)],
        ui_args: Vec<String>,
        tv_only: bool,
    ) -> Rig {
        let root = std::env::temp_dir().join(format!("tvl-runloop-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = ConfigPaths::new(&root);
        for app in apps {
            paths.save_app(app).unwrap();
        }
        if tv_only {
            let mut config = paths.load_config().unwrap();
            config.shell_mode = true;
            paths.save_config(&config).unwrap();
        }
        let opts = Options {
            paths,
            profiles_root: root.join("profiles"),
            ui: UiCommand { program: "tenfoot.exe".into(), args: ui_args },
            browsers: browsers.iter().map(|(k, p)| (*k, PathBuf::from(p))).collect::<HashMap<_, _>>(),
            echo_log: false,
        };
        let (tx, out) = channel();
        let d = Daemon::new(FakeDesktop::new(), opts, tx, Box::new(NoSession), 0);
        let mut rig = Rig { d, out, now: 0, root };
        rig.ui_appears();
        rig.ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() });
        // Past the UI's start allowance, so rules 1 and 6 are watching.
        rig.wait(4_000);
        rig.drain();
        rig
    }

    fn ui_pid(&self) -> u32 {
        *self.d.desktop().pids(UI_KEY).iter().next().expect("UI running")
    }

    /// The UI's process draws its window.
    fn ui_appears(&mut self) {
        let pid = self.ui_pid();
        let monitor = self.d.desktop().monitor;
        let desk = self.d.desktop_mut();
        desk.windows.retain(|w| w.window.id != UI_WIN);
        desk.open(UI_WIN, pid, "tenfoot.exe").rect = monitor;
        self.tick();
    }

    fn ui(&mut self, m: UiMessage) {
        self.d.handle(Incoming::Ui(m), self.now);
    }

    fn ctl(&mut self, request: CtlRequest) -> CtlResponse {
        let (reply, rx) = channel();
        self.d.handle(Incoming::Ctl { request, reply }, self.now);
        rx.recv().unwrap()
    }

    fn tick(&mut self) {
        self.d.tick(self.now);
    }

    /// Advances `ms`, ticking every 500 ms, with a heartbeat every 2 s.
    fn wait(&mut self, ms: Millis) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 500;
            if self.now.is_multiple_of(2_000) && *self.d.state() == State::Home {
                self.ui(UiMessage::Heartbeat { frame_ms: 16.0 });
            }
            self.tick();
        }
    }

    fn drain(&mut self) -> Vec<DaemonMessage> {
        self.out.try_iter().collect()
    }

    fn app_pid(&self, app: &str) -> u32 {
        self.d.desktop().spawned.iter().rev().find(|s| s.app == app).unwrap().pid
    }

    fn calls(&self) -> &[Call] {
        &self.d.desktop().calls
    }
}

fn states(messages: &[DaemonMessage]) -> Vec<SessionState> {
    messages
        .iter()
        .filter_map(|m| match m {
            DaemonMessage::State { state } => Some(state.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn boots_starts_the_ui_and_goes_home() {
    let mut r = Rig::new("boot", &[], &[]);
    assert_eq!(*r.d.state(), State::Home);
    assert_eq!(r.d.desktop().spawned[0].app, UI_KEY);
    assert!(r.calls().contains(&Call::Raise(UI_WIN)));
    // Quiet at home with heartbeats.
    r.wait(30_000);
    assert_eq!(*r.d.state(), State::Home);
    assert_eq!(r.d.desktop().spawned.len(), 1, "no restarts");
    let status = r.ctl(CtlRequest::Status).status.unwrap();
    assert_eq!(status.state, SessionState::Home);
    assert!(status.running.is_empty());
    assert!(!status.safe_theme);
    assert!(status.foreground.unwrap().contains("tenfoot.exe"));
}

#[test]
fn launch_fullscreen_home_and_back() {
    let mut r = Rig::new("cycle", &[program("game", FullscreenMode::Auto)], &[]);
    r.ui(UiMessage::Launch { app_id: "game".into() });
    assert!(matches!(r.d.state(), State::Launching { .. }));
    let pid = r.app_pid("game");
    r.wait(1_000);
    r.d.desktop_mut().open_sized(50, pid, "game.exe", 1024, 768);
    r.wait(500);
    assert_eq!(*r.d.state(), State::App { apps: vec!["game".into()] });
    assert!(r.calls().contains(&Call::SetVisible(UI_WIN, false)), "UI hidden");
    assert!(r.calls().contains(&Call::Borderless(50)));
    assert!(r.calls().contains(&Call::Taskbar(true)));
    assert_eq!(r.d.desktop().foreground, Some(50));
    let m = r.drain();
    assert!(states(&m).contains(&SessionState::App { app_ids: vec!["game".into()] }), "{m:?}");

    // Home from the remote: graceful close, then the whole tree after 3 s.
    assert!(r.ctl(CtlRequest::Inject { action: Action::Home }).ok);
    assert!(matches!(r.d.state(), State::Returning { .. }));
    assert!(r.calls().contains(&Call::Close(50)));
    r.wait(CLOSE_GRACE + 500);
    assert!(r.calls().contains(&Call::Kill("game".into())));
    r.wait(500);
    assert_eq!(*r.d.state(), State::Home);
    assert!(r.calls().contains(&Call::SetVisible(UI_WIN, true)));
    assert!(r.calls().contains(&Call::Taskbar(false)));
    assert_eq!(r.d.desktop().foreground, Some(UI_WIN));
    assert_eq!(states(&r.drain()).last(), Some(&SessionState::Home));
}

#[test]
fn an_app_that_closes_itself_returns_home() {
    let mut r = Rig::new("selfexit", &[program("game", FullscreenMode::Auto)], &[]);
    r.ctl(CtlRequest::Launch { app_id: "game".into() });
    let pid = r.app_pid("game");
    r.d.desktop_mut().open_sized(50, pid, "game.exe", 1024, 768);
    r.wait(1_000);
    r.d.desktop_mut().end_tree("game", 0);
    r.wait(1_000);
    assert_eq!(*r.d.state(), State::Home);
    let m = r.drain();
    assert!(
        m.iter().any(|x| matches!(x, DaemonMessage::AppExited { app_id, code: Some(0) } if app_id == "game")),
        "{m:?}"
    );
}

/// Review 12 December, #2: the UI's "Still open" follows the daemon's running
/// set, so a change to it is said without being asked (launch and exit).
#[test]
fn the_running_apps_are_said_whenever_they_change() {
    let running = |m: &[DaemonMessage]| -> Vec<Vec<String>> {
        m.iter()
            .filter_map(|x| match x {
                DaemonMessage::Running { app_ids, .. } => Some(app_ids.clone()),
                _ => None,
            })
            .collect()
    };
    let mut r = Rig::new("runningsaid", &[program("game", FullscreenMode::Auto)], &[]);
    r.ctl(CtlRequest::Launch { app_id: "game".into() });
    let pid = r.app_pid("game");
    r.d.desktop_mut().open_sized(50, pid, "game.exe", 1024, 768);
    r.wait(1_000);
    let m = r.drain();
    assert_eq!(running(&m), vec![vec!["game".to_string()]], "said once when it starts: {m:?}");
    r.wait(2_000);
    assert!(running(&r.drain()).is_empty(), "nothing changed, nothing said");
    r.d.desktop_mut().end_tree("game", 0);
    r.wait(1_000);
    let m = r.drain();
    assert_eq!(running(&m), vec![Vec::<String>::new()], "said once when it ends: {m:?}");
}

/// Second review 12 December, #1: asking which apps run may cost a process
/// snapshot, so a tick asks once, also on a tick where the list changed.
#[test]
fn a_tick_asks_once_which_apps_run() {
    let mut r = Rig::new("runningonce", &[program("game", FullscreenMode::Auto)], &[]);
    r.wait(1_000);
    r.ctl(CtlRequest::Launch { app_id: "game".into() });
    let before = r.d.desktop().running_looks.get();
    r.wait(500);
    assert!(running_of(&r.drain()).iter().any(|ids| ids == &vec!["game".to_string()]), "the change is said");
    assert_eq!(r.d.desktop().running_looks.get() - before, 1, "one look on the tick that said the change");
    let before = r.d.desktop().running_looks.get();
    r.wait(2_000);
    assert_eq!(r.d.desktop().running_looks.get() - before, 4, "one look per quiet tick");
}

/// Second review 12 December, #4: an app that hands over to a process outside
/// its tree (Spotify from the Store) stays "running" while its window is open,
/// so its "Still open" never flickers off a second after it starts.
#[test]
fn an_app_that_hands_over_outside_its_tree_stays_running() {
    let store = AppEntry {
        launch: Launch::StoreApp { app_user_model_id: "Contoso.Music_abc!App".into() },
        ..program("music", FullscreenMode::Auto)
    };
    let mut r = Rig::new("store-running", &[store], &[]);
    r.ctl(CtlRequest::Launch { app_id: "music".into() });
    r.wait(500);
    r.d.desktop_mut().end_tree("music", 0);
    r.wait(1_000);
    r.d.desktop_mut().open_sized(72, 7_200, "music.exe", 1200, 800);
    r.wait(2_000);
    assert_eq!(*r.d.state(), State::App { apps: vec!["music".into()] });
    let said = running_of(&r.drain());
    assert!(!said.is_empty(), "said at least once");
    assert!(said.iter().all(|ids| ids == &vec!["music".to_string()]), "never said as ended: {said:?}");
}

fn running_of(m: &[DaemonMessage]) -> Vec<Vec<String>> {
    m.iter()
        .filter_map(|x| match x {
            DaemonMessage::Running { app_ids, .. } => Some(app_ids.clone()),
            _ => None,
        })
        .collect()
}

/// Review 12 December, #7: a UI that starts again after the music stopped is
/// told that nothing plays, so an old song card never stays.
#[test]
fn a_new_ui_is_told_when_nothing_plays() {
    let mut r = Rig::new("nothingplays", &[], &[]);
    r.ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() });
    let m = r.drain();
    assert!(m.contains(&DaemonMessage::NowPlaying { session: None }), "{m:?}");
}

#[test]
fn a_launcher_process_that_exits_after_starting_its_game_is_not_an_exit() {
    let mut r = Rig::new("handover", &[program("launcher", FullscreenMode::Auto)], &[]);
    r.ctl(CtlRequest::Launch { app_id: "launcher".into() });
    let pid = r.app_pid("launcher");
    r.d.desktop_mut().trees.get_mut("launcher").unwrap().insert(9_999);
    r.d.desktop_mut().open_sized(50, pid, "launcher.exe", 500, 300);
    r.wait(2_000);
    r.d.desktop_mut().open_sized(51, 9_999, "game.exe", 1280, 720);
    r.wait(500);
    r.d.desktop_mut().end_process("launcher", pid);
    r.wait(3_000);
    assert_eq!(*r.d.state(), State::App { apps: vec!["launcher".into()] });
    assert_eq!(r.d.takeover().target(), Some(("launcher", 51)));
    assert!(r.d.desktop().is_fullscreen(51));
}

#[test]
fn website_uses_the_browser_profile_and_falls_back_when_the_choice_is_missing() {
    let mut r =
        Rig::new("web", &[website("youtube", BrowserChoice::Edge)], &[(BrowserKind::Brave, r"C:\Brave\brave.exe")]);
    r.ctl(CtlRequest::Launch { app_id: "youtube".into() });
    let s = r.d.desktop().spawned.last().unwrap().clone();
    assert_eq!(s.program, PathBuf::from(r"C:\Brave\brave.exe"));
    assert!(s.args.iter().any(|a| a == "--app=https://www.youtube.com/tv"));
    assert!(s.args.iter().any(|a| a == "--start-fullscreen"));
    assert!(s.args.iter().any(|a| a.starts_with("--user-data-dir=") && a.ends_with("youtube-brave")));
    assert!(s.args.iter().any(|a| a == "--window-size=1920,1080"));
    assert!(r.d.log_lines().any(|l| l.contains("Edge is not installed")));
}

/// Brother, 9 December: once Brave is there, website tiles use it (it blocks
/// ads); Edge stands in only when Brave and Chrome are missing.
#[test]
fn an_automatic_website_prefers_brave_over_edge() {
    let browsers = [(BrowserKind::Edge, r"C:\Edge\msedge.exe"), (BrowserKind::Brave, r"C:\Brave\brave.exe")];
    let mut r = Rig::new("brave-first", &[website("youtube", BrowserChoice::Auto)], &browsers);
    r.ctl(CtlRequest::Launch { app_id: "youtube".into() });
    let s = r.d.desktop().spawned.last().unwrap().clone();
    assert_eq!(s.program, PathBuf::from(r"C:\Brave\brave.exe"));
}

/// Review #1: installing Brave must not sign the family out. A site that
/// already has an Edge profile folder (signed in there) stays in Edge; a site
/// never opened before gets Brave.
#[test]
fn an_automatic_website_keeps_the_browser_it_is_signed_in_with() {
    let browsers = [(BrowserKind::Edge, r"C:\Edge\msedge.exe"), (BrowserKind::Brave, r"C:\Brave\brave.exe")];
    let apps = [website("youtube", BrowserChoice::Auto), website("netflix", BrowserChoice::Auto)];
    let mut r = Rig::new("keep-profile", &apps, &browsers);
    std::fs::create_dir_all(r.root.join("profiles").join("youtube-edge")).unwrap();
    r.ctl(CtlRequest::Launch { app_id: "youtube".into() });
    let s = r.d.desktop().spawned.last().unwrap().clone();
    assert_eq!(s.program, PathBuf::from(r"C:\Edge\msedge.exe"), "signed in under Edge: stays in Edge");
    assert!(s.args.iter().any(|a| a.ends_with("youtube-edge")), "{:?}", s.args);

    let mut r = Rig::new("fresh-profile", &apps, &browsers);
    r.ctl(CtlRequest::Launch { app_id: "netflix".into() });
    assert_eq!(r.d.desktop().spawned.last().unwrap().program, PathBuf::from(r"C:\Brave\brave.exe"), "new: Brave");
}

#[test]
fn no_browser_means_one_plain_launch_failed_and_home() {
    let mut r = Rig::new("nobrowser", &[website("youtube", BrowserChoice::Auto)], &[]);
    r.ui(UiMessage::Launch { app_id: "youtube".into() });
    assert_eq!(*r.d.state(), State::Home);
    let m = r.drain();
    let failures: Vec<_> = m.iter().filter(|x| matches!(x, DaemonMessage::LaunchFailed { .. })).collect();
    assert_eq!(failures.len(), 1, "{m:?}");
    assert!(matches!(failures[0], DaemonMessage::LaunchFailed { message, .. } if message.contains("browser")));
    assert_eq!(states(&m).last(), Some(&SessionState::Home));
}

#[test]
fn unknown_app_and_second_launch_are_refused() {
    let mut r = Rig::new("refuse", &[program("game", FullscreenMode::Auto)], &[]);
    assert!(!r.ctl(CtlRequest::Launch { app_id: "nope".into() }).ok);
    r.ui(UiMessage::Launch { app_id: "nope".into() });
    assert!(r.drain().iter().any(|x| matches!(x, DaemonMessage::LaunchFailed { .. })));
    let second = r.ctl(CtlRequest::Launch { app_id: "game".into() });
    assert!(second.ok, "{:?}", second.message);
    assert!(!r.ctl(CtlRequest::Launch { app_id: "game".into() }).ok);
}

#[test]
fn a_window_that_never_appears_times_out_and_goes_home() {
    let mut r = Rig::new("timeout", &[program("slow", FullscreenMode::Auto)], &[]);
    r.ctl(CtlRequest::Launch { app_id: "slow".into() });
    r.wait(21_000);
    assert!(r.calls().contains(&Call::Kill("slow".into())));
    assert_eq!(*r.d.state(), State::Home);
    assert!(r.drain().iter().any(|x| matches!(x, DaemonMessage::LaunchFailed { .. })));
}

#[test]
fn t23_splash_then_main_window_through_the_whole_daemon() {
    let mut r = Rig::new("t23", &[program("splashy", FullscreenMode::Auto)], &[]);
    r.ctl(CtlRequest::Launch { app_id: "splashy".into() });
    let pid = r.app_pid("splashy");
    r.wait(500);
    r.d.desktop_mut().open_sized(60, pid, "splashy.exe", 480, 270);
    r.wait(3_000);
    r.d.desktop_mut().open_behind(61, pid, "splashy.exe", 1280, 720);
    r.wait(500);
    r.d.desktop_mut().close(60);
    r.wait(1_000);
    assert_eq!(r.d.takeover().target(), Some(("splashy", 61)));
    assert!(r.d.desktop().is_fullscreen(61));
    assert_eq!(r.d.desktop().foreground, Some(61));
    assert!(r.now <= 15_000 + 1_000);
    // Home still closes it.
    r.ctl(CtlRequest::Inject { action: Action::Home });
    assert!(r.calls().contains(&Call::Close(61)));
    r.d.desktop_mut().end_tree("splashy", 0);
    r.wait(500);
    assert_eq!(*r.d.state(), State::Home);
}

#[test]
fn a_store_app_window_outside_the_tree_is_closed_and_home_is_forced_if_it_stays() {
    let store = AppEntry {
        launch: Launch::StoreApp { app_user_model_id: "Contoso.Tv_abc!App".into() },
        ..program("tvapp", FullscreenMode::Auto)
    };
    let mut r = Rig::new("store", &[store], &[]);
    r.ctl(CtlRequest::Launch { app_id: "tvapp".into() });
    assert!(r.d.desktop().spawned.last().unwrap().program.to_string_lossy().starts_with("shell:AppsFolder\\"));
    // The activated process ends at once; the frame window belongs to another process.
    r.d.desktop_mut().trees.remove("tvapp");
    r.d.desktop_mut().open_sized(70, 7_000, "applicationframehost.exe", 1200, 800);
    r.wait(500);
    assert!(matches!(r.d.state(), State::App { .. }), "{:?}", r.d.state());
    // A window that ignores WM_CLOSE: Home still ends in Home.
    r.ctl(CtlRequest::Inject { action: Action::Home });
    assert!(r.calls().contains(&Call::Close(70)));
    // The fake removes closed windows; put it back to model one that refused.
    r.d.desktop_mut().open_sized(70, 7_000, "applicationframehost.exe", 1200, 800);
    r.wait(FORCE_HOME_AFTER + 1_000);
    assert_eq!(*r.d.state(), State::Home);
    assert!(r.d.log_lines().any(|l| l.contains("going home anyway")));
}

/// Real-app test, 8 December 2026 (Spotify from the Store): the activated
/// process hands over to another one and ends with code 0 before any window;
/// the app's window comes a moment later from a process outside the tree.
#[test]
fn a_store_app_whose_activated_process_hands_over_before_its_window_still_opens() {
    let store = AppEntry {
        launch: Launch::StoreApp { app_user_model_id: "Contoso.Music_abc!App".into() },
        ..program("music", FullscreenMode::Auto)
    };
    let mut r = Rig::new("store-handover", &[store], &[]);
    r.ctl(CtlRequest::Launch { app_id: "music".into() });
    r.d.desktop_mut().end_tree("music", 0);
    r.wait(1_500);
    assert!(matches!(r.d.state(), State::Launching { .. }), "still waiting for its window: {:?}", r.d.state());
    r.d.desktop_mut().open_sized(72, 7_200, "music.exe", 1200, 800);
    r.wait(500);
    assert_eq!(*r.d.state(), State::App { apps: vec!["music".into()] });
    assert!(!r.drain().iter().any(|m| matches!(m, DaemonMessage::LaunchFailed { .. })));
}

/// ... and one whose window never comes still times out with a message.
#[test]
fn a_store_app_that_hands_over_and_never_shows_a_window_times_out() {
    let store = AppEntry {
        launch: Launch::StoreApp { app_user_model_id: "Contoso.Music_abc!App".into() },
        ..program("music", FullscreenMode::Auto)
    };
    let mut r = Rig::new("store-never", &[store], &[]);
    r.ctl(CtlRequest::Launch { app_id: "music".into() });
    r.d.desktop_mut().end_tree("music", 0);
    r.wait(21_000);
    assert_eq!(*r.d.state(), State::Home);
    let m = r.drain();
    assert!(
        m.iter().any(|x| matches!(x, DaemonMessage::LaunchFailed { message, .. } if message.contains("did not open"))),
        "{m:?}"
    );
}

/// `launcherd --setup` (the installer's last page) opens the wizard once. A restarted window
/// (closed by hand, or crashed) must open home, not the wizard again.
#[test]
fn setup_flag_reaches_only_the_first_ui_start() {
    let mut r = Rig::with_ui_args("setuponce", &[], &[], vec![SETUP_FLAG.into()]);
    let first = r.d.desktop().spawned.first().unwrap();
    assert_eq!(first.app, UI_KEY);
    assert!(first.args.iter().any(|a| a == SETUP_FLAG), "first start opens setup");

    r.d.desktop_mut().end_tree(UI_KEY, 1);
    r.wait(500);
    r.wait(1_000);
    let last = r.d.desktop().spawned.last().unwrap();
    assert_eq!(last.app, UI_KEY);
    assert_eq!(r.d.desktop().spawned.iter().filter(|s| s.app == UI_KEY).count(), 2, "restarted once");
    assert!(!last.args.iter().any(|a| a == SETUP_FLAG), "a restart opens home: {:?}", last.args);
}

#[test]
fn ui_crash_restarts_with_backoff_and_safe_theme_after_three() {
    let mut r = Rig::new("uicrash", &[], &[]);
    for round in 1..=3u32 {
        r.d.desktop_mut().end_tree(UI_KEY, 1);
        r.wait(500);
        let before = r.d.desktop().spawned.len();
        r.wait(1_000u64 << (round - 1));
        assert_eq!(r.d.desktop().spawned.len(), before + 1, "round {round}");
        let last = r.d.desktop().spawned.last().unwrap();
        assert_eq!(last.app, UI_KEY);
        assert_eq!(last.args.iter().any(|a| a == SAFE_THEME_FLAG), round == 3, "round {round}");
        r.ui_appears();
        r.ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() });
        r.wait(4_000);
    }
    assert!(r.drain().iter().any(|m| matches!(m, DaemonMessage::ThemeReset { .. })));
    let status = r.ctl(CtlRequest::Status).status.unwrap();
    assert!(status.safe_theme);
    assert_eq!(status.ui_failures, 3);
    assert_eq!(*r.d.state(), State::Home);
}

#[test]
fn missing_heartbeat_restarts_the_ui() {
    let mut r = Rig::new("heartbeat", &[], &[]);
    let first = r.ui_pid();
    for _ in 0..16 {
        r.now += 500;
        r.tick();
    }
    assert!(r.d.log_lines().any(|l| l.contains("stopped responding")));
    r.wait(1_500);
    assert_ne!(r.ui_pid(), first);
}

#[test]
fn wrong_protocol_is_not_ready() {
    let mut r = Rig::new("protocol", &[], &[]);
    r.d.desktop_mut().end_tree(UI_KEY, 1);
    r.wait(2_000);
    r.ui_appears();
    r.ui(UiMessage::Ready { protocol: PROTOCOL_VERSION + 1, shell: "x".into() });
    assert!(matches!(r.d.state(), State::Booting { .. }));
}

#[test]
fn input_goes_to_the_ui_only_at_home() {
    let mut r = Rig::new("input", &[program("game", FullscreenMode::Off)], &[]);
    r.ctl(CtlRequest::Inject { action: Action::Down });
    assert!(r.drain().contains(&DaemonMessage::Input { action: Action::Down }));
    r.ctl(CtlRequest::Launch { app_id: "game".into() });
    let pid = r.app_pid("game");
    r.d.desktop_mut().open_sized(50, pid, "game.exe", 800, 600);
    r.wait(500);
    r.drain();
    r.ctl(CtlRequest::Inject { action: Action::Down });
    assert!(!r.drain().iter().any(|m| matches!(m, DaemonMessage::Input { .. })));
}

#[test]
fn intruder_at_home_is_raised_over_then_closed() {
    let mut r = Rig::tv_only("intruder");
    r.d.desktop_mut().open(90, 900, "updater.exe").refuses_raise = false;
    r.d.desktop_mut().window_mut(UI_WIN).unwrap().refuses_raise = true;
    r.wait(3_000);
    assert!(r.calls().contains(&Call::Minimize(90)), "the ladder minimizes the intruder");
}

/// Settings > General > Close Tenfoot: the window ends, the taskbar is shown, the loop stops.
#[test]
fn close_tenfoot_ends_the_window_and_shows_the_taskbar() {
    let mut r = Rig::new("exit", &[], &[]);
    r.ui(UiMessage::ExitToDesktop);
    assert!(r.d.exit_requested());
    assert!(r.calls().contains(&Call::Kill(UI_KEY.into())), "{:?}", r.calls());
    assert!(r.calls().contains(&Call::Taskbar(false)));
}

/// With the Windows desktop there (TV-only mode off), Alt+Tab to another program
/// is left alone: nothing is raised over it, minimized or closed.
#[test]
fn with_the_desktop_another_window_at_home_is_left_alone() {
    let mut r = Rig::new("alttab", &[], &[]);
    r.d.desktop_mut().open(90, 900, "notepad.exe");
    r.d.desktop_mut().foreground = Some(90);
    r.wait(5_000);
    let calls = r.calls();
    assert!(!calls.contains(&Call::Minimize(90)) && !calls.contains(&Call::Close(90)), "{calls:?}");
    assert_eq!(r.d.desktop().foreground, Some(90));
}

// ----- Shared PC, TV box and going to the desktop (Saturday list items 1 to 3) -----

/// The rig with an input context the test can read.
fn with_input(r: &mut Rig) -> launcherd::input::InputShared {
    let shared = launcherd::input::InputShared::default();
    r.d.set_services(Services { input: shared.clone(), ..Services::default() });
    shared
}

fn input(r: &mut Rig, action: Action) {
    r.d.handle(Incoming::Input(action), r.now);
}

/// Shared PC: another program in front at home means Tenfoot stepped aside.
/// The desktop gets its keys (the Windows key opens Start) and the controller
/// stops driving the hidden home screen; Home brings Tenfoot back.
#[test]
fn shared_pc_steps_aside_for_another_program_and_home_comes_back() {
    use launcherd::input::Context;
    let mut r = Rig::new("shared-aside", &[], &[]);
    let shared = with_input(&mut r);
    assert_eq!(shared.context(), Context::Home);
    r.d.desktop_mut().open(90, 900, "notepad.exe");
    r.d.desktop_mut().foreground = Some(90);
    r.wait(1_000);
    assert_eq!(shared.context(), Context::Desktop);
    // No heartbeats while it is aside (a hidden window may go quiet): no restart.
    let first = r.ui_pid();
    for _ in 0..30 {
        r.now += 500;
        r.tick();
    }
    assert_eq!(r.ui_pid(), first, "the screen was not restarted while aside");
    input(&mut r, Action::Home);
    r.tick();
    assert_eq!(r.d.desktop().foreground, Some(UI_WIN));
    assert_eq!(shared.context(), Context::Home);
    let calls = r.calls();
    assert!(!calls.contains(&Call::Minimize(90)) && !calls.contains(&Call::Close(90)), "{calls:?}");
}

/// Settings > General > Go to the desktop, and the desktop key: Tenfoot steps
/// aside without closing; the key again (or Home) brings it back.
#[test]
fn go_to_the_desktop_steps_aside_without_quitting() {
    use launcherd::input::Context;
    let mut r = Rig::new("go-desktop", &[], &[]);
    let shared = with_input(&mut r);
    r.ui(UiMessage::GoToDesktop);
    assert!(!r.d.exit_requested(), "Tenfoot keeps running");
    assert!(r.calls().contains(&Call::Minimize(UI_WIN)), "{:?}", r.calls());
    assert!(!r.calls().contains(&Call::Kill(UI_KEY.into())));
    assert_eq!(shared.context(), Context::Desktop);
    r.wait(3_000);
    assert_eq!(shared.context(), Context::Desktop, "it stays aside");
    input(&mut r, Action::Desktop);
    r.tick();
    assert_eq!((r.d.desktop().foreground, shared.context()), (Some(UI_WIN), Context::Home));
    // The key at home steps aside too.
    input(&mut r, Action::Desktop);
    assert_eq!(shared.context(), Context::Desktop);
    assert_eq!(r.calls().iter().filter(|c| **c == Call::Minimize(UI_WIN)).count(), 2);
    // While the Buttons screen records a key, the desktop key is only a key.
    input(&mut r, Action::Desktop);
    shared.set_testing(true);
    input(&mut r, Action::Desktop);
    assert_eq!(r.calls().iter().filter(|c| **c == Call::Minimize(UI_WIN)).count(), 2, "not a third time");
}

/// TV box: other windows are pushed back, except when the person switches on
/// purpose (Alt+Tab): that pauses until Tenfoot is in front again.
#[test]
fn a_tv_box_keeps_the_screen_until_alt_tab_pauses_it() {
    use launcher_core::config::ScreenMode;
    use launcherd::input::Context;
    let mut r = Rig::new("tv-box", &[], &[]);
    let shared = with_input(&mut r);
    r.ui(UiMessage::ScreenMode { mode: ScreenMode::TvBox });
    assert_eq!(ConfigPaths::new(&r.root).load_config().unwrap().screen_mode, Some(ScreenMode::TvBox), "saved");
    assert!(
        r.drain().iter().any(|m| matches!(m, DaemonMessage::UiSettings { screen_mode: Some(ScreenMode::TvBox), .. })),
        "the UI hears it"
    );
    r.d.desktop_mut().open(90, 900, "updater.exe");
    r.d.desktop_mut().foreground = Some(90);
    r.wait(500);
    assert_eq!(r.d.desktop().foreground, Some(UI_WIN), "pushed back");
    assert_eq!(shared.context(), Context::Home);
    // Alt+Tab to it: left alone.
    r.d.handle(Incoming::AltTab, r.now);
    r.d.desktop_mut().foreground = Some(90);
    r.wait(5_000);
    assert_eq!(r.d.desktop().foreground, Some(90));
    assert_eq!(shared.context(), Context::Desktop);
    assert!(!r.calls().contains(&Call::Close(90)));
    // Back in Tenfoot (clicked, or Alt+Tab back): kept in front again.
    r.d.desktop_mut().foreground = Some(UI_WIN);
    r.tick();
    assert_eq!(shared.context(), Context::Home);
    r.d.desktop_mut().foreground = Some(90);
    r.wait(500);
    assert_eq!(r.d.desktop().foreground, Some(UI_WIN), "pushed back again");
}

/// TV-only mode has no desktop: Go to the desktop and Alt+Tab change nothing.
#[test]
fn tv_only_mode_never_steps_aside() {
    use launcherd::input::Context;
    let mut r = Rig::tv_only("tv-only-aside");
    let shared = with_input(&mut r);
    r.ui(UiMessage::GoToDesktop);
    r.d.handle(Incoming::AltTab, r.now);
    input(&mut r, Action::Desktop);
    assert!(!r.calls().contains(&Call::Minimize(UI_WIN)));
    assert_eq!(shared.context(), Context::Home);
}

#[test]
fn config_requests_are_written_by_the_daemon() {
    let mut r = Rig::new("config", &[program("game", FullscreenMode::Auto)], &[]);
    let mut app = program("game", FullscreenMode::Auto);
    app.fullscreen = FullscreenMode::SendF11;
    r.ui(UiMessage::SaveApp { app: Box::new(app) });
    let saved = launcher_core::config::read_json::<AppEntry>(&r.root.join("apps").join("game.json")).unwrap().unwrap();
    assert_eq!(saved.fullscreen, FullscreenMode::SendF11);
    r.ui(UiMessage::Theme(launcher_core::protocol::ThemeRequest::Lite { on: true }));
    let config = ConfigPaths::new(&r.root).load_config().unwrap();
    assert!(config.lite);
    r.ui(UiMessage::DeleteApp { app_id: "game".into() });
    assert!(!r.root.join("apps").join("game.json").exists());
    let m = r.drain();
    assert_eq!(m.iter().filter(|x| matches!(x, DaemonMessage::ConfigChanged { .. })).count(), 3);
    assert!(!r.ctl(CtlRequest::Launch { app_id: "game".into() }).ok, "reloaded after delete");
    assert!(!r.ctl(CtlRequest::Autolaunch(launcher_core::protocol::AutolaunchRequest::Status)).ok);
}

/// The tile menu (Saturday items 5 and 7): a tile and a row get new names,
/// written by the daemon; a name that is empty or too long is refused with a
/// notice and nothing changes.
#[test]
fn tiles_and_rows_are_renamed_by_the_daemon() {
    use launcher_core::apps::RowsFile;
    let mut r = Rig::new("rename", &[program("game", FullscreenMode::Auto)], &[]);
    let paths = ConfigPaths::new(&r.root);
    launcher_core::config::write_json(&paths.rows_file(), &RowsFile::single_row(vec!["game".into()])).unwrap();
    r.drain();
    let app = |r: &Rig| {
        launcher_core::config::read_json::<AppEntry>(&r.root.join("apps").join("game.json")).unwrap().unwrap()
    };
    r.ui(UiMessage::RenameApp { app_id: "game".into(), name: "  Weekend game ".into() });
    assert_eq!(app(&r).name, "Weekend game", "trimmed and saved");
    assert!(r.drain().contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Apps }));
    for bad in ["   ", &"n".repeat(41)] {
        r.ui(UiMessage::RenameApp { app_id: "game".into(), name: bad.into() });
        assert_eq!(app(&r).name, "Weekend game");
        assert!(r.drain().iter().any(|m| matches!(m, DaemonMessage::Notice { .. })), "{bad:?} refused");
    }
    r.ui(UiMessage::RenameApp { app_id: "nothing".into(), name: "X".into() });
    assert!(r.drain().iter().any(|m| matches!(m, DaemonMessage::Notice { .. })));

    let row_id = RowsFile::single_row(vec![]).rows[0].id.clone();
    r.ui(UiMessage::RenameRow { row_id: row_id.clone(), title: "Games".into() });
    let rows: RowsFile = launcher_core::config::read_json(&paths.rows_file()).unwrap().unwrap();
    assert_eq!((rows.rows[0].title.as_str(), &rows.rows[0].apps[..]), ("Games", &["game".to_string()][..]));
    assert!(r.drain().contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Rows }));
    r.ui(UiMessage::RenameRow { row_id: "nowhere".into(), title: "X".into() });
    assert!(r.drain().iter().any(|m| matches!(m, DaemonMessage::Notice { .. })));
}

/// Rows your way (Projectivy): the daemon adds, removes and moves rows and
/// moves tiles; removing a row keeps its apps; the last row stays.
/// Order by use (owner, 9 December): every start that worked is counted in
/// launches.json (one that failed is not), and a row's order is saved.
#[test]
fn launches_are_counted_and_a_row_orders_by_use() {
    use launcher_core::apps::{RowOrder, RowsFile};
    let mut r =
        Rig::new("by-use", &[program("game", FullscreenMode::Auto), program("news", FullscreenMode::Auto)], &[]);
    let paths = ConfigPaths::new(&r.root);
    launcher_core::config::write_json(&paths.rows_file(), &RowsFile::single_row(vec!["game".into(), "news".into()]))
        .unwrap();
    assert_eq!(paths.load_launches().unwrap().count("news"), 0, "nothing counted yet");
    assert!(r.ctl(CtlRequest::Launch { app_id: "news".into() }).ok);
    assert_eq!(paths.load_launches().unwrap().count("news"), 1);
    assert_eq!(paths.load_launches().unwrap().count("game"), 0);
    assert!(!r.ctl(CtlRequest::Launch { app_id: "nope".into() }).ok);
    assert!(!paths.load_launches().unwrap().counts.contains_key("nope"), "a refused launch is not counted");

    r.drain();
    r.ui(UiMessage::SetRowOrder { row_id: "watch".into(), order: RowOrder::MostUsed });
    assert!(r.drain().contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Rows }));
    let rows: RowsFile = launcher_core::config::read_json(&paths.rows_file()).unwrap().unwrap();
    assert_eq!(rows.rows[0].order, RowOrder::MostUsed);
    r.ui(UiMessage::SetRowOrder { row_id: "nothing".into(), order: RowOrder::Own });
    assert!(r.drain().iter().any(|m| matches!(m, DaemonMessage::Notice { .. })), "an unknown row is refused");
}

/// The Recently used row: launches.json keeps the apps opened, newest first,
/// and `recentRow` switches the row on and off in rows.json.
#[test]
fn the_recently_used_row_is_switched_and_fed_by_the_daemon() {
    use launcher_core::apps::RowsFile;
    let mut r =
        Rig::new("recent", &[program("game", FullscreenMode::Auto), program("news", FullscreenMode::Auto)], &[]);
    let paths = ConfigPaths::new(&r.root);
    launcher_core::config::write_json(&paths.rows_file(), &RowsFile::single_row(vec!["game".into(), "news".into()]))
        .unwrap();
    let second = r.ctl(CtlRequest::Launch { app_id: "game".into() });
    assert!(second.ok, "{:?}", second.message);
    assert_eq!(paths.load_launches().unwrap().recent, ["game"], "the app just opened");

    r.drain();
    let rows = || -> RowsFile { launcher_core::config::read_json(&paths.rows_file()).unwrap().unwrap() };
    assert!(!rows().recently_used, "off by default");
    r.ui(UiMessage::RecentRow { on: true });
    assert!(r.drain().contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Rows }));
    assert!(rows().recently_used);
    r.ui(UiMessage::RecentRow { on: false });
    assert!(!rows().recently_used);
}

#[test]
fn rows_are_added_removed_and_moved_by_the_daemon() {
    use launcher_core::apps::RowsFile;
    let mut r = Rig::new("rows", &[program("game", FullscreenMode::Auto), program("news", FullscreenMode::Auto)], &[]);
    let paths = ConfigPaths::new(&r.root);
    launcher_core::config::write_json(&paths.rows_file(), &RowsFile::single_row(vec!["game".into(), "news".into()]))
        .unwrap();
    r.drain();
    let rows = || -> RowsFile { launcher_core::config::read_json(&paths.rows_file()).unwrap().unwrap() };
    let changed = |r: &mut Rig| r.drain().contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Rows });
    let refused = |r: &mut Rig| r.drain().iter().any(|m| matches!(m, DaemonMessage::Notice { .. }));

    r.ui(UiMessage::AddRow { title: " Games ".into(), app_id: None });
    assert!(changed(&mut r));
    assert_eq!(
        rows().rows.iter().map(|r| (r.id.as_str(), r.title.as_str())).collect::<Vec<_>>(),
        [("watch", "Watch"), ("games", "Games")]
    );
    r.ui(UiMessage::AddRow { title: "  ".into(), app_id: None });
    assert!(refused(&mut r));

    r.ui(UiMessage::MoveApp { app_id: "game".into(), row_id: "games".into(), index: None, by: None });
    assert!(changed(&mut r));
    assert_eq!((rows().rows[0].apps.clone(), rows().rows[1].apps.clone()), (vec!["news".into()], vec!["game".into()]));
    r.ui(UiMessage::MoveApp { app_id: "nothing".into(), row_id: "games".into(), index: None, by: None });
    assert!(refused(&mut r));

    r.ui(UiMessage::MoveRow { row_id: "games".into(), by: -1, past_hidden: false });
    assert!(changed(&mut r));
    assert_eq!(rows().rows[0].id, "games");

    r.ui(UiMessage::RemoveRow { row_id: "games".into() });
    assert!(changed(&mut r));
    let left = rows();
    assert_eq!((left.rows.len(), left.rows[0].apps.clone()), (1, vec!["news".to_string(), "game".into()]));
    r.ui(UiMessage::RemoveRow { row_id: "watch".into() });
    assert!(refused(&mut r), "the last row stays");
    assert_eq!(rows().rows.len(), 1);

    // A new row that starts with a tile (the tile menu's "A new row").
    r.ui(UiMessage::AddRow { title: "Films".into(), app_id: Some("news".into()) });
    assert!(changed(&mut r));
    let now = rows();
    assert_eq!(
        (now.rows[0].apps.clone(), now.rows[1].id.as_str(), now.rows[1].apps.clone()),
        (vec!["game".to_string()], "films", vec!["news".to_string()])
    );
}

/// Review #2/#3/#8: Move left/right is relative and resolved by the daemon
/// against rows.json, past tiles whose app file does not load ("ghost"),
/// so two quick presses move twice. Review #7: home's Move the row steps
/// over rows home hides; the Rows list (no `pastHidden`) moves one place.
#[test]
fn tiles_and_rows_move_past_what_home_hides() {
    use launcher_core::apps::{Row, RowOrder, RowsFile};
    let mut r = Rig::new(
        "move-by",
        &[program("a", FullscreenMode::Auto), program("b", FullscreenMode::Auto), program("c", FullscreenMode::Auto)],
        &[],
    );
    let paths = ConfigPaths::new(&r.root);
    let row = |id: &str, apps: &[&str]| Row {
        id: id.into(),
        title: id.into(),
        apps: apps.iter().map(|a| (*a).to_string()).collect(),
        order: RowOrder::Own,
    };
    let mut file = RowsFile::single_row(vec!["a".into(), "ghost".into(), "b".into()]);
    file.rows.push(row("empty", &[]));
    file.rows.push(row("games", &["c"]));
    launcher_core::config::write_json(&paths.rows_file(), &file).unwrap();
    r.drain();
    let rows = || -> RowsFile { launcher_core::config::read_json(&paths.rows_file()).unwrap().unwrap() };
    let changed = |r: &mut Rig| r.drain().contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Rows });
    let refused = |r: &mut Rig| r.drain().iter().any(|m| matches!(m, DaemonMessage::Notice { .. }));
    let by = |app: &str, by: i32| UiMessage::MoveApp {
        app_id: app.into(),
        row_id: "watch".into(),
        index: None,
        by: Some(by),
    };

    r.ui(by("b", -1));
    assert!(changed(&mut r));
    assert_eq!(rows().rows[0].apps, ["b", "ghost", "a"], "past the ghost, one shown tile");
    r.ui(by("b", 1));
    r.ui(by("b", 1));
    assert!(refused(&mut r), "the second press finds it already last");
    assert_eq!(rows().rows[0].apps, ["a", "ghost", "b"]);

    let ids = || rows().rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    r.ui(UiMessage::MoveRow { row_id: "watch".into(), by: 1, past_hidden: true });
    assert!(changed(&mut r));
    assert_eq!(ids(), ["empty", "games", "watch"], "past the empty row home hides");
    r.ui(UiMessage::MoveRow { row_id: "watch".into(), by: -1, past_hidden: false });
    assert!(changed(&mut r));
    assert_eq!(ids(), ["empty", "watch", "games"], "the Rows list moves one place");
}

/// Review #12: a launches.json that does not read is left alone (not
/// overwritten with one count). A missing file starts empty: see
/// `launches_are_counted_and_a_row_orders_by_use`.
#[test]
fn a_launches_file_that_does_not_read_is_not_overwritten() {
    let mut r = Rig::new("bad-launches", &[program("news", FullscreenMode::Auto)], &[]);
    let paths = ConfigPaths::new(&r.root);
    std::fs::write(paths.launches_file(), b"{ not json").unwrap();
    assert!(r.ctl(CtlRequest::Launch { app_id: "news".into() }).ok, "the app still starts");
    assert_eq!(std::fs::read(paths.launches_file()).unwrap(), b"{ not json");
    assert!(paths.load_launches().is_err());
}

/// The owner's "adding our own apps doesn't add apps": a new app saved by the
/// UI gets a place in `rows.json`, or the home screen has no tile for it.
#[test]
fn a_new_app_gets_a_place_in_the_rows() {
    use launcher_core::apps::RowsFile;
    let mut r = Rig::new("newapp", &[program("game", FullscreenMode::Auto)], &[]);
    let paths = ConfigPaths::new(&r.root);
    launcher_core::config::write_json(&paths.rows_file(), &RowsFile::single_row(vec!["game".into()])).unwrap();
    r.drain();

    r.ui(UiMessage::SaveApp { app: Box::new(website("news", BrowserChoice::Auto)) });
    let rows: RowsFile = launcher_core::config::read_json(&paths.rows_file()).unwrap().unwrap();
    assert_eq!(rows.rows[0].apps, ["game", "news"]);
    assert!(r.drain().contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Apps }));
    assert!(r.ctl(CtlRequest::Launch { app_id: "news".into() }).ok, "the daemon reloaded its apps");

    // Saving it again (a changed setting) does not add it twice, and an app
    // taken out of the rows stays out when it is saved again.
    r.ui(UiMessage::SaveApp { app: Box::new(website("news", BrowserChoice::Auto)) });
    launcher_core::config::write_json(&paths.rows_file(), &RowsFile::single_row(vec!["news".into()])).unwrap();
    r.ui(UiMessage::SaveApp { app: Box::new(program("game", FullscreenMode::SendF11)) });
    let rows: RowsFile = launcher_core::config::read_json(&paths.rows_file()).unwrap().unwrap();
    assert_eq!(rows.rows[0].apps, ["news"]);

    // No rows.json: every app shows already, and none is written.
    std::fs::remove_file(paths.rows_file()).unwrap();
    r.ui(UiMessage::SaveApp { app: Box::new(program("radio", FullscreenMode::Auto)) });
    assert!(!paths.rows_file().exists());
    // A rows.json with no rows: the new app starts the first row.
    launcher_core::config::write_json(&paths.rows_file(), &RowsFile { schema: 1, rows: vec![], recently_used: false })
        .unwrap();
    r.ui(UiMessage::SaveApp { app: Box::new(program("music", FullscreenMode::Auto)) });
    let rows: RowsFile = launcher_core::config::read_json(&paths.rows_file()).unwrap().unwrap();
    assert_eq!(rows.rows[0].apps, ["music"]);
}

/// A clock that moves 100 ms each time it is read.
struct Stepping(std::cell::Cell<Millis>);

impl Clock for Stepping {
    fn now(&self) -> Millis {
        let t = self.0.get();
        self.0.set(t + 100);
        t
    }
}

#[test]
fn run_loop_handles_messages_and_ends_when_the_pipes_close() {
    let root = std::env::temp_dir().join(format!("tvl-runloop-loop-{}", std::process::id()));
    let opts = Options {
        paths: ConfigPaths::new(&root),
        profiles_root: root.join("profiles"),
        ui: UiCommand { program: "tenfoot.exe".into(), args: vec![] },
        browsers: HashMap::new(),
        echo_log: false,
    };
    let (out_tx, out_rx) = channel();
    let mut d = Daemon::new(FakeDesktop::new(), opts, out_tx, Box::new(NoSession), 0);
    let (tx, rx) = channel();
    let (reply, replies) = channel();
    tx.send(Incoming::UiConnected).unwrap();
    tx.send(Incoming::Ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() })).unwrap();
    tx.send(Incoming::Ctl { request: CtlRequest::Status, reply }).unwrap();
    drop(tx);
    run_loop(&mut d, &rx, &Stepping(std::cell::Cell::new(0)));
    assert_eq!(*d.state(), State::Home);
    assert!(replies.recv().unwrap().status.is_some());
    assert!(out_rx.try_iter().any(|m| m == DaemonMessage::State { state: SessionState::Home }));
    // The loop's end shows the taskbar and ends what it started.
    assert!(d.desktop().calls.contains(&Call::Kill(UI_KEY.into())));
    assert!(d.desktop().running().is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn exit_to_desktop_ends_the_loop() {
    let root = std::env::temp_dir().join(format!("tvl-runloop-exit-{}", std::process::id()));
    let opts = Options {
        paths: ConfigPaths::new(&root),
        profiles_root: root.join("profiles"),
        ui: UiCommand { program: "tenfoot.exe".into(), args: vec![] },
        browsers: HashMap::new(),
        echo_log: false,
    };
    let (out_tx, _out_rx) = channel();
    let mut d = Daemon::new(FakeDesktop::new(), opts, out_tx, Box::new(NoSession), 0);
    let (tx, rx) = channel();
    tx.send(Incoming::Ui(UiMessage::ExitToDesktop)).unwrap();
    run_loop(&mut d, &rx, &Stepping(std::cell::Cell::new(0)));
    assert!(d.exit_requested());
    assert!(d.desktop().running().is_empty());
    drop(tx);
}

// ----- the requests wired between waves -----------------------------------------

fn setup_replies(messages: &[DaemonMessage]) -> Vec<(u64, bool, String)> {
    messages
        .iter()
        .filter_map(|m| match m {
            DaemonMessage::SetupReply { id, ok, result, message } => {
                Some((*id, *ok, result.as_ref().map(|r| r.to_string()).or_else(|| message.clone()).unwrap_or_default()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn ready_sends_the_skin_and_display() {
    let root = std::env::temp_dir().join(format!("tvl-runloop-ready-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let opts = Options {
        paths: ConfigPaths::new(&root),
        profiles_root: root.join("profiles"),
        ui: UiCommand { program: "tenfoot.exe".into(), args: vec![] },
        browsers: HashMap::new(),
        echo_log: false,
    };
    let (tx, out) = channel();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("input.json"), r#"{"schema":1,"keyboard":[{"vk":166,"action":"back"}]}"#).unwrap();
    let mut d = Daemon::new(FakeDesktop::new(), opts, tx, Box::new(NoSession), 0);
    // The wizard asks for its progress straight after connecting, maybe before `ready`.
    d.handle(Incoming::UiConnected, 5);
    d.handle(Incoming::Ui(UiMessage::Setup { id: 1, request: SetupRequest::LoadProgress }), 6);
    let m: Vec<DaemonMessage> = out.try_iter().collect();
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::SetupReply { id: 1, ok: true, .. })), "{m:?}");
    d.handle(Incoming::Ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() }), 10);
    let m: Vec<DaemonMessage> = out.try_iter().collect();
    assert!(m.contains(&DaemonMessage::InputMap { remapped_keys: vec![166] }), "{m:?}");
    assert!(
        m.iter().any(|x| matches!(x, DaemonMessage::Skin { skin: None, safe: false, shell } if shell == "living-room"))
    );
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::Display { text_scale, .. } if *text_scale == 1.0)));
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::Running { .. })));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn theme_display_and_weather_requests() {
    let mut r = Rig::new("theme", &[], &[]);
    r.ui(UiMessage::Theme(ThemeRequest::Export));
    let m = r.drain();
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::ThemeCode { code } if code.starts_with("TVL2-"))), "{m:?}");
    r.ui(UiMessage::Theme(ThemeRequest::Import { code: "TVL1-nonsense-00000000".into() }));
    assert!(r.drain().iter().any(|x| matches!(x, DaemonMessage::ThemeError { .. })));
    r.ui(UiMessage::Theme(ThemeRequest::Shell { shell: "lavender".into() }));
    let m = r.drain();
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::Skin { shell, .. } if shell == "lavender")), "{m:?}");
    assert!(m.contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Skin }));
    assert!(m.contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Config }), "activeShell changed: {m:?}");

    r.ui(UiMessage::Display { text_scale: Some(1.3), reduce_motion: Some(true), lite: None });
    let m = r.drain();
    assert!(m.contains(&DaemonMessage::Display { text_scale: 1.25, reduce_motion: true, lite: false }), "{m:?}");
    let config = ConfigPaths::new(&r.root).load_config().unwrap();
    assert_eq!((config.text_scale, config.reduce_motion), (1.25, true));

    r.ui(UiMessage::Weather(WeatherRequest::Unit { unit: TemperatureUnit::Celsius }));
    assert!(r.drain().contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Config }));
    assert_eq!(ConfigPaths::new(&r.root).load_config().unwrap().temperature_unit, TemperatureUnit::Celsius);
}

/// Saturday item 10: the daemon copies the person's own picture into the
/// wallpapers folder and makes it the background; anything else is refused.
#[test]
fn own_picture_as_the_background() {
    let mut r = Rig::new("wallpaper", &[], &[]);
    let paths = ConfigPaths::new(&r.root);
    let pics = r.root.join("usb");
    std::fs::create_dir_all(&pics).unwrap();
    let file = pics.join("garden.png");
    image::RgbImage::from_pixel(40, 30, image::Rgb([40, 160, 90])).save(&file).unwrap();
    r.drain();
    r.ui(UiMessage::Theme(ThemeRequest::Wallpaper { file: Some(file.to_string_lossy().into()) }));
    let m = r.drain();
    let uses = |m: &[DaemonMessage], user: bool| {
        m.iter().any(|x| {
            matches!(x, DaemonMessage::Skin { skin: Some(s), .. } if s.wallpaper.reference.starts_with("user:") == user)
        })
    };
    assert!(uses(&m, true), "{m:?}");
    assert!(m.contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Skin }));
    let kept: Vec<_> = std::fs::read_dir(paths.wallpapers_dir()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(kept.len(), 1, "copied under a name made from its content: {kept:?}");

    // Review #5: a network path is refused before anything is opened.
    r.ui(UiMessage::Theme(ThemeRequest::Wallpaper { file: Some(r"\\server\share\a.png".into()) }));
    assert!(r.drain().iter().any(|x| matches!(x, DaemonMessage::ThemeError { .. })), "network path");

    // A picture a worker prepared is applied when its job comes back.
    let prepared = launcher_core::theme::prepare_wallpaper(&paths, &file).unwrap();
    r.d.handle(
        Incoming::JobDone(launcherd::ipc::JobDone { wallpaper: Some(Ok(prepared)), ..Default::default() }),
        r.now,
    );
    assert!(uses(&r.drain(), true), "applied from the job");

    std::fs::write(pics.join("list.txt"), "x").unwrap();
    r.ui(UiMessage::Theme(ThemeRequest::Wallpaper { file: Some(pics.join("list.txt").to_string_lossy().into()) }));
    assert!(r.drain().iter().any(|x| matches!(x, DaemonMessage::ThemeError { .. })), "not a picture");

    r.ui(UiMessage::Theme(ThemeRequest::Wallpaper { file: None }));
    let m = r.drain();
    assert!(uses(&m, false), "{m:?}");
}

/// Per-shell looks (slint-rebuild): settings are kept by shell, a shell comes
/// back with its own colours, a reset touches one shell, and codes go through
/// files in `theme-codes`.
#[test]
fn shell_settings_reset_and_code_files() {
    use std::collections::BTreeMap;

    let mut r = Rig::new("shell-settings", &[], &[]);
    r.ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() });
    let m = r.drain();
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::ShellSettings { options, .. } if options.is_empty())), "{m:?}");

    // Lavender's name on; an unknown option and a bad value are dropped.
    let opts = BTreeMap::from([("name".to_string(), "on".to_string()), ("warp".to_string(), "on".to_string())]);
    r.ui(UiMessage::ShellSettings { shell: "lavender".into(), options: opts });
    let m = r.drain();
    let stored = |m: &[DaemonMessage]| {
        m.iter().find_map(|x| match x {
            DaemonMessage::ShellSettings { options, .. } => Some(options.clone()),
            _ => None,
        })
    };
    let options = stored(&m).expect("answered");
    assert_eq!(options["lavender"], BTreeMap::from([("name".to_string(), "on".to_string())]));
    r.ui(UiMessage::ShellSettings { shell: "nowhere".into(), options: BTreeMap::new() });
    r.drain();

    // Living Room colours saved, away to Lavender and back: they come back.
    let mut skin = launcher_core::theme::safe_skin("living-room");
    skin.name = "Blue".into();
    skin.colors.accent = launcher_core::skin::HexColor::parse("#7fb2ff").unwrap();
    r.ui(UiMessage::Theme(ThemeRequest::Save { skin: Box::new(skin.clone()) }));
    let m = r.drain();
    assert!(
        m.iter().any(
            |x| matches!(x, DaemonMessage::ShellSettings { skins, .. } if skins.get("living-room") == Some(&skin))
        ),
        "{m:?}"
    );
    r.ui(UiMessage::Theme(ThemeRequest::Shell { shell: "lavender".into() }));
    r.ui(UiMessage::Theme(ThemeRequest::Shell { shell: "living-room".into() }));
    let m = r.drain();
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::Skin { skin: Some(s), .. } if **s == skin)), "{m:?}");

    // Export to a file, then list the files.
    r.ui(UiMessage::Theme(ThemeRequest::ExportFile));
    let m = r.drain();
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::ThemeCode { code } if code.starts_with("TVL2-"))), "{m:?}");
    assert!(
        m.iter().any(|x| matches!(x, DaemonMessage::ThemeCodeFiles { files, saved: Some(f), .. } if f == "blue.txt" && files.contains(f))),
        "{m:?}"
    );
    r.ui(UiMessage::Theme(ThemeRequest::ImportFile { file: "../config.json".into() }));
    assert!(r.drain().iter().any(|x| matches!(x, DaemonMessage::ThemeError { .. })));
    r.ui(UiMessage::Theme(ThemeRequest::ImportFile { file: "blue.txt".into() }));
    assert!(r.drain().iter().any(|x| matches!(x, DaemonMessage::Skin { skin: Some(_), .. })));

    // Reset Lavender: its name setting goes, the Living Room keeps its colours.
    r.ui(UiMessage::Theme(ThemeRequest::ResetShell { shell: "lavender".into() }));
    let m = r.drain();
    assert!(stored(&m).expect("answered").is_empty(), "{m:?}");
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::UiSettings { .. })), "{m:?}");
    let config = ConfigPaths::new(&r.root).load_config().unwrap();
    assert!(config.shell_skins.contains_key("living-room"));
    // Reset the Living Room: its own colours again.
    r.ui(UiMessage::Theme(ThemeRequest::ResetShell { shell: "living-room".into() }));
    let m = r.drain();
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::Skin { skin: None, .. })), "{m:?}");
}

/// The UI's own settings (slint-rebuild): `uiSettings` changes only what it
/// names, is kept in config.json, is answered and sent again on `ready`; the
/// system keyboard opens through the platform (a fake: never the real one).
#[test]
fn ui_settings_and_the_system_keyboard() {
    use launcher_core::admin::CodeAsks;
    use launcher_core::config::{HomeWidgets, OnScreenKeyboard, WidgetPlacement};
    use launcherd::platform::fake::keyboard::FakeSystemKeyboard;

    let mut r = Rig::new("uisettings", &[], &[]);
    r.ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() });
    let m = r.drain();
    let default = DaemonMessage::UiSettings {
        on_screen_keyboard: OnScreenKeyboard::Tenfoot,
        home_widgets: HomeWidgets::new(),
        code_asks: CodeAsks::default(),
        show_now_playing: false,
        screen_mode: None,
    };
    assert!(m.contains(&default), "ready carries the settings: {m:?}");

    r.ui(UiMessage::UiSettings {
        on_screen_keyboard: Some(OnScreenKeyboard::Off),
        home_widgets: None,
        code_asks: None,
        show_now_playing: None,
    });
    let place = |w: &str, s: &str, on| WidgetPlacement { widget: w.into(), slot: s.into(), on };
    let lr = vec![place("clock", "card", true), place("weather", "main", false)];
    let widgets = HomeWidgets::from([("living-room".to_string(), lr.clone())]);
    r.ui(UiMessage::UiSettings {
        on_screen_keyboard: None,
        home_widgets: Some(widgets.clone()),
        code_asks: None,
        show_now_playing: None,
    });
    let asks = CodeAsks { wifi_changes: false, on_startup: true, ..CodeAsks::default() };
    r.ui(UiMessage::UiSettings {
        on_screen_keyboard: None,
        home_widgets: None,
        code_asks: Some(asks),
        show_now_playing: None,
    });
    let m = r.drain();
    let want = DaemonMessage::UiSettings {
        on_screen_keyboard: OnScreenKeyboard::Off,
        home_widgets: widgets,
        code_asks: asks,
        show_now_playing: false,
        screen_mode: None,
    };
    assert!(m.contains(&want), "{m:?}");
    assert!(m.contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Config }));
    let config = ConfigPaths::new(&r.root).load_config().unwrap();
    assert_eq!(config.on_screen_keyboard, OnScreenKeyboard::Off);
    assert_eq!(config.home_widgets["living-room"], lr);
    assert_eq!(config.code_asks, asks);
    // Another shell's widgets leave this one's alone.
    let bc = HomeWidgets::from([("lavender".to_string(), vec![place("date", "side", true)])]);
    r.ui(UiMessage::UiSettings {
        on_screen_keyboard: None,
        home_widgets: Some(bc),
        code_asks: None,
        show_now_playing: None,
    });
    let config = ConfigPaths::new(&r.root).load_config().unwrap();
    assert_eq!(config.home_widgets.len(), 2);
    r.drain();

    // No system keyboard plugged in: a plain sentence, nothing else.
    r.ui(UiMessage::SystemKeyboard { show: true });
    assert!(matches!(r.drain().as_slice(), [DaemonMessage::Notice { .. }]));
    let fake = Arc::new(FakeSystemKeyboard::default());
    r.d.set_services(Services { keyboard: fake.clone(), ..Services::default() });
    r.ui(UiMessage::SystemKeyboard { show: true });
    r.ui(UiMessage::SystemKeyboard { show: false });
    assert_eq!(fake.calls(), vec![true, false]);
    assert!(r.drain().is_empty(), "nothing to say when it opened");
}

#[test]
fn setup_requests_run_scripts_through_the_runner() {
    let mut r = Rig::new("setup", &[], &[]);
    let scripts = Arc::new(
        FakeScripts::default()
            .answer("Test-Components.ps1", &[r#"[{"id":"mpv","present":false,"installers":["mpv"]}]"#], 0)
            .answer(
                "Install-BackWhenTV.ps1",
                &["STAGE: downloading", r#"RESULT: {"component":"backWhenTv","ok":true,"message":"Ready."}"#],
                0,
            ),
    );
    r.d.set_services(Services {
        scripts: scripts.clone(),
        scripts_dir: Some(PathBuf::from("C:/setup")),
        ..Services::default()
    });
    let setup = |r: &mut Rig, id: u64, request: SetupRequest| r.ui(UiMessage::Setup { id, request });
    setup(&mut r, 1, SetupRequest::SystemCheck);
    setup(&mut r, 2, SetupRequest::Install { installer: InstallChoice::BackWhenTv });
    setup(&mut r, 3, SetupRequest::SetAdminCode { code: "2468".into() });
    setup(&mut r, 4, SetupRequest::SetAdminCode { code: "24".into() });
    setup(&mut r, 5, SetupRequest::LoadProgress);
    setup(&mut r, 6, SetupRequest::WeatherCountries);
    setup(&mut r, 7, SetupRequest::JellyfinCheck { address: "".into() });
    setup(&mut r, 8, SetupRequest::Install { installer: InstallChoice::Mpv });
    let m = r.drain();
    let replies = setup_replies(&m);
    assert_eq!(replies[0], (1, true, r#"[{"id":"mpv","installers":["mpv"],"present":false}]"#.into()));
    assert_eq!(replies[1], (2, true, r#"{"message":"Ready.","ok":true}"#.into()));
    assert_eq!(replies[2], (3, true, "null".into()));
    assert!(!replies[3].1);
    assert_eq!(replies[4], (5, true, "null".into()));
    assert!(replies[5].2.contains("United States"));
    assert!(replies[6].2.contains(r#""ok":false"#));
    assert!(replies[7].2.contains(r#""ok":false"#), "no Install-Mpv answer set up: {:?}", replies[7]);
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::SetupEvent { event: SetupEvent::InstallProgress { .. } })));
    assert_eq!(scripts.calls()[..2], ["Test-Components.ps1".to_string(), "Install-BackWhenTV.ps1".to_string()]);
    let config = ConfigPaths::new(&r.root).load_config().unwrap();
    assert!(launcher_core::admin::code_matches(config.admin_code_hash.as_deref().unwrap(), "2468"));
    assert!(config.first_run_at.is_some());
    // The UI hears that the code changed, so it counts at once.
    assert!(m.contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Config }));

    // Removing the code: nothing asks any more.
    setup(&mut r, 9, SetupRequest::ClearAdminCode);
    let m = r.drain();
    assert_eq!(setup_replies(&m), vec![(9, true, "null".to_string())]);
    assert!(m.contains(&DaemonMessage::ConfigChanged { what: ConfigFile::Config }));
    assert_eq!(ConfigPaths::new(&r.root).load_config().unwrap().admin_code_hash, None);
}

/// Network status and Wi-Fi (slint-rebuild, owner's request): the watcher's
/// changes reach the UI once each, `ready` and `launcherctl status` carry the
/// last one, and Wi-Fi requests run as jobs on the fake network.
#[test]
fn network_status_and_wifi_on_the_fake() {
    use launcher_core::protocol::{ConnectionKind, NetworkStatus, WifiRequest};
    use launcherd::ipc::JobDone;
    use launcherd::platform::fake::network::{FakeNetwork, NetCall};

    let mut r = Rig::new("network", &[], &[]);
    let fake = Arc::new(FakeNetwork::sample());
    r.d.set_services(Services { wifi: fake.clone(), ..Services::default() });
    let wired = NetworkStatus { kind: ConnectionKind::Wired, internet: true, wifi_adapter: true, ..Default::default() };
    let watcher = |status: &NetworkStatus| {
        Incoming::JobDone(JobDone {
            messages: vec![DaemonMessage::Network { status: status.clone() }],
            ..Default::default()
        })
    };
    let networks = |m: &[DaemonMessage]| m.iter().filter(|x| matches!(x, DaemonMessage::Network { .. })).count();

    // Before the watcher's first look, `ready` sends no guess.
    assert!(r.d.network().is_none());
    r.d.handle(watcher(&wired), r.now);
    r.d.handle(watcher(&wired), r.now);
    assert_eq!(networks(&r.drain()), 1, "the same status is sent once");
    r.ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() });
    assert!(r.drain().contains(&DaemonMessage::Network { status: wired.clone() }), "ready carries the status");
    assert_eq!(r.ctl(CtlRequest::Status).status.unwrap().network, wired);

    // Scan, then join a new secured network with its password.
    r.ui(UiMessage::Wifi(WifiRequest::Scan));
    let m = r.drain();
    assert!(matches!(&m[0], DaemonMessage::WifiNetworks { networks } if networks[0].ssid == "Home-5G"));
    r.ui(UiMessage::Wifi(WifiRequest::Connect { ssid: "Upstairs".into(), password: Some("correct horse".into()) }));
    let m = r.drain();
    assert!(m.contains(&DaemonMessage::WifiResult { ok: true, message: "Connected to Upstairs.".into() }), "{m:?}");
    assert!(
        fake.calls().contains(&NetCall::Connect { ssid: "Upstairs".into(), password: Some("correct horse".into()) })
    );

    // Off the cable: the job's own status reaches the UI and `launcherctl status`.
    fake.with(|n| n.status.kind = ConnectionKind::None);
    r.ui(UiMessage::Wifi(WifiRequest::Connect { ssid: "Home-5G".into(), password: None }));
    let status = r.ctl(CtlRequest::Status).status.unwrap().network;
    assert_eq!((status.kind, status.ssid.as_deref()), (ConnectionKind::Wifi, Some("Home-5G")));
    let m = r.drain();
    assert_eq!(networks(&m), 1);
    r.ui(UiMessage::Wifi(WifiRequest::Forget { ssid: "Nowhere".into() }));
    assert!(matches!(r.drain().last(), Some(DaemonMessage::WifiResult { ok: false, .. })));
}

#[test]
fn setup_self_test_opens_and_comes_back() {
    let mut r = Rig::new("selftest", &[program("game", FullscreenMode::Auto)], &[]);
    r.ui(UiMessage::Setup { id: 9, request: SetupRequest::SelfTest { app_id: "game".into() } });
    let pid = r.app_pid("game");
    r.wait(1_000);
    r.d.desktop_mut().open_sized(50, pid, "game.exe", 1024, 768);
    r.wait(1_000);
    r.wait(CLOSE_GRACE + 2_000);
    assert_eq!(*r.d.state(), State::Home);
    let replies = setup_replies(&r.drain());
    assert_eq!(replies.len(), 1, "{replies:?}");
    assert!(replies[0].1 && replies[0].2.contains(r#""ok":true"#), "{replies:?}");

    r.ui(UiMessage::Setup { id: 10, request: SetupRequest::SelfTest { app_id: "nope".into() } });
    assert!(!setup_replies(&r.drain())[0].1);
}

#[test]
fn input_admin_menu_close_app_and_the_wave_2b_stubs() {
    let mut r = Rig::new("input-2b-stubs", &[program("game", FullscreenMode::Auto)], &[]);
    r.d.handle(Incoming::Input(Action::Down), r.now);
    assert!(r.drain().contains(&DaemonMessage::Input { action: Action::Down }));
    r.d.handle(Incoming::AdminMenu, r.now);
    assert!(r.drain().contains(&DaemonMessage::AdminMenu));

    r.ui(UiMessage::Launch { app_id: "game".into() });
    let pid = r.app_pid("game");
    r.d.desktop_mut().open_sized(50, pid, "game.exe", 1024, 768);
    r.wait(1_000);
    assert!(matches!(r.d.state(), State::App { .. }));
    r.drain();
    // In an app, only Home is acted on.
    r.d.handle(Incoming::Input(Action::Down), r.now);
    assert!(r.drain().is_empty());
    r.ui(UiMessage::CloseApp { app_id: "game".into() });
    assert!(matches!(r.d.state(), State::Returning { .. }));
    r.wait(CLOSE_GRACE + 1_000);
    assert_eq!(*r.d.state(), State::Home);
    r.drain();

    r.ui(UiMessage::CloseApp { app_id: "game".into() });
    r.ui(UiMessage::Radio(launcher_core::protocol::RadioRequest::Stop));
    r.ui(UiMessage::CallForHelp { note: None });
    let m = r.drain();
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::Notice { message } if message.contains("not built yet"))));
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::Radio { .. })));
    assert!(m.iter().any(|x| matches!(x, DaemonMessage::HelpFailed { .. })));
    let cec = r.ctl(CtlRequest::Cec(launcher_core::protocol::CecRequest::Status));
    assert!(!cec.ok && cec.message.unwrap().contains("not built yet"));
    let status = r.ctl(CtlRequest::Status).status.unwrap();
    assert!(status.background.is_empty());
}

fn installed_pwa(id: &str) -> AppEntry {
    AppEntry {
        launch: Launch::Website {
            url: String::new(),
            browser: BrowserChoice::Chrome,
            window_mode: WindowMode::App,
            user_agent: UserAgent::Default,
            profile: ProfileMode::UserProfile("Default".into()),
            installed_app_id: Some("abcdefghijklmnopabcdefghijklmnop".into()),
        },
        ..program(id, FullscreenMode::Auto)
    }
}

/// An installed web app (PWA) opens in the person's own browser profile. When
/// that browser already runs, the started process hands over and ends; the
/// app's window comes from the running browser, outside the tree. Home closes
/// that window only: the person's browser is not ended.
#[test]
fn an_installed_web_app_hands_over_to_a_running_browser_and_home_closes_only_its_window() {
    let mut r = Rig::new(
        "pwa",
        &[installed_pwa("music")],
        &[(BrowserKind::Chrome, r"C:\Chrome\chrome.exe"), (BrowserKind::Edge, r"C:\Edge\msedge.exe")],
    );
    // The person's own browser, open before the launch.
    r.d.desktop_mut().open_sized(80, 8_000, "chrome.exe", 1000, 700);
    r.wait(500);
    r.ctl(CtlRequest::Launch { app_id: "music".into() });
    let s = r.d.desktop().spawned.last().unwrap().clone();
    assert_eq!(s.program, PathBuf::from(r"C:\Chrome\chrome.exe"));
    assert!(s.args.iter().any(|a| a == "--profile-directory=Default"), "{:?}", s.args);
    assert!(s.args.iter().any(|a| a == "--app-id=abcdefghijklmnopabcdefghijklmnop"));
    assert!(!s.args.iter().any(|a| a.starts_with("--user-data-dir=")), "never a Tenfoot profile: {:?}", s.args);
    r.d.desktop_mut().end_tree("music", 0);
    r.wait(1_000);
    assert!(matches!(r.d.state(), State::Launching { .. }), "a hand-over is not an exit: {:?}", r.d.state());
    r.d.desktop_mut().open_sized(81, 8_000, "chrome.exe", 1200, 800);
    r.wait(500);
    assert_eq!(*r.d.state(), State::App { apps: vec!["music".into()] });
    assert_eq!(r.d.takeover().target(), Some(("music", 81)));
    r.ctl(CtlRequest::Inject { action: Action::Home });
    assert!(r.calls().contains(&Call::Close(81)));
    assert!(!r.calls().contains(&Call::Close(80)), "the person's own browser window stays");
    r.wait(1_000);
    assert_eq!(*r.d.state(), State::Home);
}

/// The web app is installed in one browser only: another browser never stands in.
#[test]
fn an_installed_web_app_whose_browser_is_missing_fails_plainly() {
    let mut r = Rig::new("pwa-missing", &[installed_pwa("music")], &[(BrowserKind::Edge, r"C:\Edge\msedge.exe")]);
    r.ui(UiMessage::Launch { app_id: "music".into() });
    assert_eq!(*r.d.state(), State::Home);
    assert!(r.d.desktop().spawned.iter().all(|s| s.app != "music"), "Edge did not stand in");
    let m = r.drain();
    assert!(
        m.iter().any(|x| matches!(x, DaemonMessage::LaunchFailed { message, .. } if message.contains("Chrome"))),
        "{m:?}"
    );
}

/// Basic now playing (9 December 2026): the setting reaches the media worker
/// and config.json, the card's buttons go to the worker, what it says plays
/// reaches the UI (again after a restart), and it hears whether home shows.
#[test]
fn now_playing_follows_the_setting_and_home() {
    use launcher_core::protocol::{MediaRequest, NowPlaying};
    use launcherd::ipc::JobDone;
    use launcherd::media::{MediaCommand, MediaLink};

    let mut r = Rig::new("nowplaying", &[program("game", FullscreenMode::Auto)], &[]);
    let (media, commands) = MediaLink::for_test();
    r.d.set_services(Services { media, ..Services::default() });
    let got = |rx: &Receiver<MediaCommand>| rx.try_iter().collect::<Vec<_>>();
    assert_eq!(got(&commands), vec![MediaCommand::Show(false), MediaCommand::AtHome(true)], "off by default");

    r.ui(UiMessage::UiSettings {
        on_screen_keyboard: None,
        home_widgets: None,
        code_asks: None,
        show_now_playing: Some(true),
    });
    assert_eq!(got(&commands), vec![MediaCommand::Show(true)]);
    assert!(ConfigPaths::new(&r.root).load_config().unwrap().show_now_playing, "saved");
    let m = r.drain();
    assert!(m.iter().any(|m| matches!(m, DaemonMessage::UiSettings { show_now_playing: true, .. })), "{m:?}");

    // The card's buttons.
    r.ui(UiMessage::Media(MediaRequest::Next));
    assert_eq!(got(&commands), vec![MediaCommand::Control(MediaRequest::Next)]);
    assert!(r.drain().is_empty(), "no 'not built yet' notice any more");

    // The worker's answer reaches the UI, and a restarted UI hears it again.
    let song = NowPlaying { title: Some("Song".into()), playing: true, ..NowPlaying::default() };
    let message = DaemonMessage::NowPlaying { session: Some(song) };
    r.d.handle(Incoming::JobDone(JobDone { messages: vec![message.clone()], ..JobDone::default() }), r.now);
    assert_eq!(r.drain(), vec![message.clone()]);
    r.ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() });
    assert!(r.drain().contains(&message), "sent again after ready");

    // An app in front, then home again.
    r.ui(UiMessage::Launch { app_id: "game".into() });
    assert_eq!(got(&commands), vec![MediaCommand::AtHome(false)]);
    assert!(r.ctl(CtlRequest::Inject { action: Action::Home }).ok);
    r.wait(CLOSE_GRACE + 1_000);
    assert_eq!(*r.d.state(), State::Home);
    assert!(got(&commands).ends_with(&[MediaCommand::AtHome(true)]));

    // Off: the worker hears it; once it says nothing plays, a new UI hears
    // that nothing plays (review 12 December, #7: no old card stays).
    r.ui(UiMessage::UiSettings {
        on_screen_keyboard: None,
        home_widgets: None,
        code_asks: None,
        show_now_playing: Some(false),
    });
    assert_eq!(got(&commands), vec![MediaCommand::Show(false)]);
    let none = DaemonMessage::NowPlaying { session: None };
    r.d.handle(Incoming::JobDone(JobDone { messages: vec![none], ..JobDone::default() }), r.now);
    r.drain();
    r.ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() });
    let m = r.drain();
    assert!(m.contains(&DaemonMessage::NowPlaying { session: None }), "{m:?}");
    assert!(!m.iter().any(|m| matches!(m, DaemonMessage::NowPlaying { session: Some(_) })));
}
