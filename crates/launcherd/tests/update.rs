//! The signed updater on the run loop (owner, 7 December 2026), against a
//! fake release in memory and an installer runner that only records: nothing
//! is downloaded from the internet, nothing is installed, and the real install
//! folder is never touched. The signing key is made here and thrown away.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use launcher_core::apps::{AppEntry, FullscreenMode, Launch};
use launcher_core::config::ConfigPaths;
use launcher_core::protocol::{CtlRequest, DaemonMessage, PROTOCOL_VERSION, UiMessage, UpdateRequest, UpdateState};
use launcherd::ipc::Incoming;
use launcherd::platform::AppProcesses;
use launcherd::platform::fake::windows::FakeDesktop;
use launcherd::state::{Millis, State};
use launcherd::supervisor::{Daemon, NoSession, Options, Services, UI_KEY, UiCommand};
use launcherd::update::fake::{FakeInstaller, FakeRelease};
use launcherd::update::{
    CHECK_EVERY_SECS, MANIFEST_NAME, Manifest, Pending, REPO, Record, SIGNATURE_NAME, UpdateServices, VERSIONS_DIR,
    Version, installer_name, installer_url, latest_url,
};

const CURRENT: Version = Version::new(0, 1, 0);
const NEXT: Version = Version::new(0, 2, 0);
const OLDER: Version = Version::new(0, 0, 9);
const DAY: u64 = CHECK_EVERY_SECS;
const HOUR: u64 = 60 * 60;

struct Key {
    public: String,
    pair: minisign::KeyPair,
}

impl Key {
    fn new() -> Key {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let public = pair.pk.to_box().unwrap().into_string();
        Key { public, pair }
    }

    fn sign(&self, bytes: &[u8]) -> String {
        minisign::sign(Some(&self.pair.pk), &self.pair.sk, Cursor::new(bytes), None, None).unwrap().into_string()
    }
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

struct Rig {
    d: Daemon<FakeDesktop>,
    out: Receiver<DaemonMessage>,
    now: Millis,
    root: PathBuf,
    key: Key,
    release: Arc<FakeRelease>,
    installer: Arc<FakeInstaller>,
    clock: Arc<AtomicU64>,
    /// The UI is up and sends its heartbeat every 2 s while time passes.
    alive: bool,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Setup {
    /// Written to `updates\state.json` before the daemon starts.
    record: Option<Record>,
    /// Installers kept in `<install>\versions\`.
    kept: Vec<Version>,
    /// The UI sends `ready` (false: it never starts).
    ui_starts: bool,
    /// Background jobs on threads (true) or on the loop (false).
    threads: bool,
}

impl Default for Setup {
    fn default() -> Setup {
        Setup { record: None, kept: Vec::new(), ui_starts: true, threads: false }
    }
}

impl Rig {
    fn new(name: &str) -> (Rig, Option<Receiver<Incoming>>) {
        Rig::with(name, Setup::default())
    }

    fn with(name: &str, setup: Setup) -> (Rig, Option<Receiver<Incoming>>) {
        let root = std::env::temp_dir().join(format!("tvl-updater-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = ConfigPaths::new(root.join("config"));
        paths
            .save_app(&AppEntry {
                schema: 1,
                id: "kodi".into(),
                name: "Kodi".into(),
                launch: Launch::Program { command: "kodi.exe".into(), args: vec![], working_dir: None },
                icon: Default::default(),
                tile: Default::default(),
                fullscreen: FullscreenMode::Off,
                keep_open: false,
                start_hidden: false,
            })
            .unwrap();
        let downloads = root.join("updates");
        let install_dir = root.join("Programs").join("Tenfoot");
        std::fs::create_dir_all(install_dir.join(VERSIONS_DIR)).unwrap();
        for v in &setup.kept {
            std::fs::write(install_dir.join(VERSIONS_DIR).join(installer_name(v)), b"kept installer").unwrap();
        }
        if let Some(record) = &setup.record {
            std::fs::create_dir_all(&downloads).unwrap();
            record.save(&downloads).unwrap();
        }
        let opts = Options {
            paths,
            profiles_root: root.join("profiles"),
            ui: UiCommand { program: "tenfoot.exe".into(), args: vec![] },
            browsers: HashMap::new(),
            echo_log: false,
        };
        let (tx, out) = channel();
        let mut d = Daemon::new(FakeDesktop::new(), opts, tx, Box::new(NoSession), 0);
        let key = Key::new();
        let release = Arc::new(FakeRelease::default());
        let installer = Arc::new(FakeInstaller::default());
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let c = clock.clone();
        let (jobs, done) = if setup.threads {
            let (t, r) = channel();
            (Some(t), Some(r))
        } else {
            (None, None)
        };
        d.set_services(Services {
            jobs,
            update: UpdateServices {
                fetch: release.clone(),
                runner: installer.clone(),
                key: Some(key.public.clone()),
                repo: REPO.into(),
                current: CURRENT,
                downloads: Some(downloads),
                install_dir: Some(install_dir),
                unix_now: Arc::new(move || c.load(Ordering::SeqCst)),
            },
            ..Services::default()
        });
        let mut rig = Rig { d, out, now: 0, root, key, release, installer, clock, alive: setup.ui_starts };
        if setup.ui_starts {
            let pid = *rig.d.desktop().pids(UI_KEY).iter().next().expect("UI running");
            let monitor = rig.d.desktop().monitor;
            rig.d.desktop_mut().open(1, pid, "tenfoot.exe").rect = monitor;
            rig.d.tick(0);
            rig.ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() });
            rig.wait(4_000);
        }
        rig.drain();
        (rig, done)
    }

    fn ui(&mut self, m: UiMessage) {
        self.d.handle(Incoming::Ui(m), self.now);
    }

    fn update(&mut self, request: UpdateRequest) {
        self.ui(UiMessage::Update(request));
    }

    fn wait(&mut self, ms: Millis) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 500;
            if self.alive && self.now.is_multiple_of(2_000) {
                self.ui(UiMessage::Heartbeat { frame_ms: 16.0 });
            }
            self.d.tick(self.now);
        }
    }

    fn drain(&mut self) -> Vec<DaemonMessage> {
        self.out.try_iter().collect()
    }

    fn downloads(&self) -> PathBuf {
        self.root.join("updates")
    }

    fn install_dir(&self) -> PathBuf {
        self.root.join("Programs").join("Tenfoot")
    }

    fn download_files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.downloads())
            .map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.retain(|n| n != "state.json");
        names.sort();
        names
    }

    fn record(&self) -> Record {
        Record::load(&self.downloads())
    }

    fn state(&self) -> UpdateState {
        self.d.update_status().state
    }

    /// Publishes `version` with the right signature, size and hash.
    fn publish(&self, version: Version) -> Vec<u8> {
        self.publish_with_notes(version, None)
    }

    /// Publishes `version` with "What's new" notes in its manifest.
    fn publish_with_notes(&self, version: Version, notes: Option<&str>) -> Vec<u8> {
        let installer: Vec<u8> = (0..30_000u32).map(|i| (i % 253) as u8).collect();
        let manifest = Manifest {
            version,
            file: installer_name(&version),
            size: installer.len() as u64,
            sha256: sha256(&installer),
            notes: notes.map(str::to_string),
        };
        let json = manifest.to_json();
        self.release.put(latest_url(REPO, MANIFEST_NAME), json.clone());
        self.release.put(latest_url(REPO, SIGNATURE_NAME), self.key.sign(json.as_bytes()));
        self.release.put(installer_url(REPO, &manifest), installer.clone());
        installer
    }

    /// Opens Kodi and gives it a window: an app is in front.
    fn open_kodi(&mut self) {
        self.ui(UiMessage::Launch { app_id: "kodi".into() });
        let pid = self.d.desktop().spawned.iter().rev().find(|s| s.app == "kodi").unwrap().pid;
        self.d.desktop_mut().open_sized(50, pid, "kodi.exe", 1920, 1080);
        self.wait(1_000);
        assert_eq!(*self.d.state(), State::App { apps: vec!["kodi".into()] });
    }
}

fn statuses(m: &[DaemonMessage]) -> Vec<UpdateState> {
    m.iter()
        .filter_map(|x| match x {
            DaemonMessage::UpdateStatus { status } => Some(status.state.clone()),
            _ => None,
        })
        .collect()
}

fn notices(m: &[DaemonMessage]) -> Vec<String> {
    m.iter()
        .filter_map(|x| match x {
            DaemonMessage::Notice { message } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

fn failed(state: &UpdateState) -> Option<&str> {
    match state {
        UpdateState::Failed { message } => Some(message),
        _ => None,
    }
}

#[test]
fn the_ui_hears_the_status_when_it_connects() {
    let (mut r, _) = Rig::with("ready", Setup { ui_starts: false, ..Setup::default() });
    r.ui(UiMessage::Ready { protocol: PROTOCOL_VERSION, shell: "living-room".into() });
    let m = r.drain();
    let status = m
        .iter()
        .find_map(|x| match x {
            DaemonMessage::UpdateStatus { status } => Some(status.clone()),
            _ => None,
        })
        .expect("updateStatus after ready");
    assert_eq!(status.current, "0.1.0");
    assert!(status.can_update && !status.automatic);
    assert_eq!(status.state, UpdateState::Idle);
}

#[test]
fn check_downloads_a_newer_version_and_install_runs_the_installer_then_leaves() {
    let (mut r, _) = Rig::new("install");
    let bytes = r.publish(NEXT);
    r.update(UpdateRequest::Check);
    let m = r.drain();
    let seen = statuses(&m);
    assert_eq!(seen.first(), Some(&UpdateState::Checking), "{seen:?}");
    assert!(seen.iter().any(|s| matches!(s, UpdateState::Downloading { version, .. } if version == "0.2.0")));
    assert_eq!(r.state(), UpdateState::Ready { version: "0.2.0".into() });
    assert_eq!(r.download_files(), vec!["Tenfoot-Setup-0.2.0.exe"]);
    assert_eq!(std::fs::read(r.downloads().join("Tenfoot-Setup-0.2.0.exe")).unwrap(), bytes);
    assert!(r.record().last_check.is_some());
    assert!(r.installer.runs().is_empty(), "a check never installs");

    r.update(UpdateRequest::Install);
    let runs = r.installer.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].0, r.downloads().join("Tenfoot-Setup-0.2.0.exe"));
    assert_eq!(runs[0].1, r.install_dir());
    assert_eq!(r.state(), UpdateState::Installing { version: "0.2.0".into() });
    assert!(r.d.exit_requested(), "the daemon leaves; the installer starts Tenfoot again");
    assert_eq!(
        r.record().pending,
        Some(Pending { from: "0.1.0".into(), to: "0.2.0".into(), rollback: false }),
        "the next start knows an update is on probation"
    );
}

#[test]
fn same_and_older_releases_are_up_to_date() {
    for (name, version) in [("same", CURRENT), ("older", OLDER)] {
        let (mut r, _) = Rig::new(name);
        r.publish(version);
        r.update(UpdateRequest::Check);
        assert_eq!(r.state(), UpdateState::UpToDate, "{name}");
        assert!(r.download_files().is_empty());
        r.update(UpdateRequest::Install);
        assert!(r.installer.runs().is_empty());
        assert!(notices(&r.drain()).iter().any(|n| n.contains("Check for updates first")));
    }
}

#[test]
fn a_bad_signature_is_refused_and_nothing_is_kept() {
    let (mut r, _) = Rig::new("badsig");
    r.publish(NEXT);
    let stranger = Key::new();
    let json = r.release.files.lock().unwrap()[&latest_url(REPO, MANIFEST_NAME)].clone();
    r.release.put(latest_url(REPO, SIGNATURE_NAME), stranger.sign(&json));
    r.update(UpdateRequest::Check);
    let state = r.state();
    assert!(failed(&state).unwrap().contains("signature"), "{state:?}");
    assert!(r.download_files().is_empty());
    r.update(UpdateRequest::Install);
    assert!(r.installer.runs().is_empty());
}

#[test]
fn a_bad_hash_is_refused_and_deleted() {
    let (mut r, _) = Rig::new("badhash");
    r.publish(NEXT);
    let url = r.release.files.lock().unwrap().keys().find(|u| u.ends_with(".exe")).unwrap().clone();
    let mut evil = r.release.files.lock().unwrap()[&url].clone();
    evil[100] ^= 0xff;
    r.release.put(url, evil);
    r.update(UpdateRequest::Check);
    let state = r.state();
    assert!(failed(&state).unwrap().contains("refused and deleted"), "{state:?}");
    assert!(r.download_files().is_empty(), "{:?}", r.download_files());
}

#[test]
fn a_wrong_size_is_refused() {
    let (mut r, _) = Rig::new("size");
    r.publish(NEXT);
    let url = r.release.files.lock().unwrap().keys().find(|u| u.ends_with(".exe")).unwrap().clone();
    let mut longer = r.release.files.lock().unwrap()[&url].clone();
    longer.push(0);
    r.release.put(url, longer);
    r.update(UpdateRequest::Check);
    assert!(failed(&r.state()).is_some());
    assert!(r.download_files().is_empty());
}

#[test]
fn an_interrupted_download_fails_plainly_and_the_next_check_completes() {
    let (mut r, _) = Rig::new("cut");
    r.publish(NEXT);
    r.release.set_cut_after(Some(10_000));
    r.update(UpdateRequest::Check);
    let state = r.state();
    assert!(failed(&state).unwrap().contains("stopped before the end"), "{state:?}");
    assert!(r.download_files().is_empty(), "no half file is left: {:?}", r.download_files());
    r.release.set_cut_after(None);
    r.update(UpdateRequest::Check);
    assert_eq!(r.state(), UpdateState::Ready { version: "0.2.0".into() });
}

#[test]
fn no_network_is_a_plain_failure_and_no_notice() {
    let (mut r, _) = Rig::new("offline");
    r.release.set_offline(true);
    r.update(UpdateRequest::Check);
    let state = r.state();
    assert!(failed(&state).unwrap().contains("could not reach the internet"), "{state:?}");
    assert!(notices(&r.drain()).is_empty(), "the status says it; no extra notice");
}

#[test]
fn no_update_while_an_app_is_open_it_waits_for_home() {
    let (mut r, _) = Rig::new("app-open");
    r.publish(NEXT);
    r.update(UpdateRequest::Check);
    r.open_kodi();
    r.update(UpdateRequest::Install);
    assert_eq!(r.state(), UpdateState::Waiting { version: "0.2.0".into() });
    r.wait(5_000);
    assert!(r.installer.runs().is_empty(), "never while Kodi is open");
    assert!(!r.d.exit_requested());
    // Kodi closes; Tenfoot is back home with nothing open: now it installs.
    r.d.desktop_mut().end_tree("kodi", 0);
    r.wait(2_000);
    assert_eq!(*r.d.state(), State::Home);
    assert_eq!(r.installer.runs().len(), 1);
    assert!(r.d.exit_requested());
}

#[test]
fn a_downloaded_installer_changed_before_install_is_not_run() {
    let (mut r, _) = Rig::new("swapped");
    r.publish(NEXT);
    r.update(UpdateRequest::Check);
    std::fs::write(r.downloads().join("Tenfoot-Setup-0.2.0.exe"), b"something else").unwrap();
    r.update(UpdateRequest::Install);
    assert!(r.installer.runs().is_empty());
    assert!(failed(&r.state()).is_some());
    assert!(r.download_files().is_empty());
}

#[test]
fn an_installer_that_will_not_start_leaves_tenfoot_running() {
    let (mut r, _) = Rig::new("refused");
    r.publish(NEXT);
    r.update(UpdateRequest::Check);
    *r.installer.fail.lock().unwrap() = Some("The installer did not start (test).".into());
    r.update(UpdateRequest::Install);
    assert!(!r.d.exit_requested());
    assert_eq!(failed(&r.state()), Some("The installer did not start (test)."));
    assert_eq!(r.record().pending, None);
}

#[test]
fn the_automatic_check_runs_at_most_daily_and_only_when_on() {
    let (mut r, _) = Rig::new("daily");
    r.publish(CURRENT);
    r.wait(10 * 60_000);
    assert!(r.release.asked().is_empty(), "off by default: nothing runs");
    r.update(UpdateRequest::Settings { automatic: true });
    assert!(r.d.update_status().automatic);
    r.wait(1_000);
    assert_eq!(r.release.asked().len(), 2, "manifest and signature");
    assert_eq!(r.state(), UpdateState::UpToDate);
    r.wait(10 * 60_000);
    r.clock.fetch_add(DAY - 10, Ordering::SeqCst);
    r.wait(1_000);
    assert_eq!(r.release.asked().len(), 2, "not again within a day");
    r.clock.fetch_add(20, Ordering::SeqCst);
    r.wait(1_000);
    assert_eq!(r.release.asked().len(), 4, "again the next day");
    // A failed check is silent and is tried again after an hour, then two.
    r.release.set_offline(true);
    r.clock.fetch_add(DAY, Ordering::SeqCst);
    r.wait(1_000);
    assert_eq!(r.release.asked().len(), 5);
    r.wait(60_000);
    assert_eq!(r.release.asked().len(), 5);
    r.clock.fetch_add(HOUR - 10, Ordering::SeqCst);
    r.wait(1_000);
    assert_eq!(r.release.asked().len(), 5, "not within the hour");
    r.clock.fetch_add(20, Ordering::SeqCst);
    r.wait(1_000);
    assert_eq!(r.release.asked().len(), 6, "again after an hour");
    r.clock.fetch_add(HOUR + 10, Ordering::SeqCst);
    r.wait(1_000);
    assert_eq!(r.release.asked().len(), 6, "the second retry waits two hours");
    // Back online: the next retry reaches the release and the wait is a day again.
    r.release.set_offline(false);
    r.clock.fetch_add(HOUR, Ordering::SeqCst);
    r.wait(1_000);
    assert_eq!(r.release.asked().len(), 8);
    assert_eq!(r.record().failed_checks, 0);
    r.clock.fetch_add(HOUR * 2, Ordering::SeqCst);
    r.wait(1_000);
    assert_eq!(r.release.asked().len(), 8);
    assert!(notices(&r.drain()).is_empty());
}

#[test]
fn an_automatic_update_installs_only_after_quiet_minutes_at_home() {
    let (mut r, _) = Rig::new("auto-install");
    r.publish(NEXT);
    r.update(UpdateRequest::Settings { automatic: true });
    r.wait(6 * 60_000);
    assert_eq!(r.state(), UpdateState::Ready { version: "0.2.0".into() });
    // Someone is using the TV: a press every minute keeps it waiting.
    for _ in 0..12 {
        r.d.handle(Incoming::Input(launcher_core::protocol::Action::Down), r.now);
        r.wait(60_000);
    }
    assert!(r.installer.runs().is_empty());
    r.wait(11 * 60_000);
    assert_eq!(r.installer.runs().len(), 1);
}

#[test]
fn a_good_start_after_an_update_is_confirmed() {
    let record = Record {
        pending: Some(Pending { from: "0.0.9".into(), to: "0.1.0".into(), rollback: false }),
        ..Record::default()
    };
    let (r, _) = Rig::with("confirm", Setup { record: Some(record), ..Setup::default() });
    assert!(!r.d.updater().on_probation());
    assert_eq!(r.record().pending, None);
    // Settings, Updates can say "Updated to 0.1.0: see what's new".
    assert_eq!(r.d.update_status().updated_from.as_deref(), Some("0.0.9"));
}

#[test]
fn the_version_on_offer_brings_its_notes() {
    let (mut r, _) = Rig::new("notes");
    assert_eq!(r.d.update_status().updated_from, None);
    r.publish_with_notes(NEXT, Some("- Rows your way.\n- **Faster** start."));
    assert_eq!(r.d.update_status().notes, None, "no notes before a check");
    r.update(UpdateRequest::Check);
    r.drain();
    assert_eq!(r.state(), UpdateState::Ready { version: "0.2.0".into() });
    assert_eq!(r.d.update_status().notes.as_deref(), Some("Rows your way.\nFaster start."));
}

#[test]
fn three_failed_starts_after_an_update_go_back_on_their_own() {
    let record = Record {
        pending: Some(Pending { from: "0.0.9".into(), to: "0.1.0".into(), rollback: false }),
        ..Record::default()
    };
    let setup = Setup { record: Some(record), kept: vec![OLDER, CURRENT], ui_starts: false, threads: false };
    let (mut r, _) = Rig::with("rollback-auto", setup);
    assert!(r.d.updater().on_probation());
    // The new screen never says ready: 15 s boot timeout, three times.
    r.wait(30_000);
    assert!(r.installer.runs().is_empty(), "not after two failures");
    r.wait(30_000);
    let runs = r.installer.runs();
    assert_eq!(runs.len(), 1, "after the third");
    assert!(
        runs[0].0.ends_with("versions/Tenfoot-Setup-0.0.9.exe")
            || runs[0].0.ends_with("versions\\Tenfoot-Setup-0.0.9.exe")
    );
    assert!(r.d.exit_requested());
    let record = r.record();
    assert_eq!(record.pending, Some(Pending { from: "0.1.0".into(), to: "0.0.9".into(), rollback: true }));
    assert_eq!(record.skip.as_deref(), Some("0.1.0"), "the daily check will not bring it back");
}

#[test]
fn a_new_version_whose_daemon_keeps_dying_goes_back_at_the_third_start() {
    // Two starts already ended before the screen was ready (the daemon died or hung).
    let record = Record {
        pending: Some(Pending { from: "0.0.9".into(), to: "0.1.0".into(), rollback: false }),
        probation_starts: 2,
        ..Record::default()
    };
    let setup = Setup { record: Some(record), kept: vec![OLDER, CURRENT], ui_starts: false, threads: false };
    let (r, _) = Rig::with("rollback-daemon", setup);
    let runs = r.installer.runs();
    assert_eq!(runs.len(), 1, "the third start goes back at once, before waiting for a screen");
    assert!(runs[0].0.to_string_lossy().contains("Tenfoot-Setup-0.0.9.exe"));
    assert!(r.d.exit_requested());
    let record = r.record();
    assert_eq!(record.pending, Some(Pending { from: "0.1.0".into(), to: "0.0.9".into(), rollback: true }));
    assert_eq!(record.probation_starts, 0);
}

#[test]
fn each_unconfirmed_start_is_counted_in_the_record() {
    let record = Record {
        pending: Some(Pending { from: "0.0.9".into(), to: "0.1.0".into(), rollback: false }),
        ..Record::default()
    };
    let setup = Setup { record: Some(record), kept: vec![OLDER, CURRENT], ui_starts: false, threads: false };
    let (r, _) = Rig::with("probation-count", setup);
    assert_eq!(r.record().probation_starts, 1, "saved before the screen is started");
    assert!(r.installer.runs().is_empty());
}

#[test]
fn failed_starts_without_an_update_change_nothing() {
    let setup = Setup { kept: vec![OLDER], ui_starts: false, ..Setup::default() };
    let (mut r, _) = Rig::with("no-probation", setup);
    r.wait(70_000);
    assert!(r.installer.runs().is_empty());
    assert!(!r.d.exit_requested());
}

#[test]
fn go_back_to_the_previous_version_when_asked() {
    let setup = Setup { kept: vec![OLDER, CURRENT], ..Setup::default() };
    let (mut r, _) = Rig::with("rollback-asked", setup);
    assert_eq!(r.d.update_status().previous.as_deref(), Some("0.0.9"));
    r.update(UpdateRequest::Rollback);
    assert_eq!(r.state(), UpdateState::RollingBack { version: "0.0.9".into() });
    assert_eq!(r.installer.runs().len(), 1);
    assert!(r.d.exit_requested());
}

#[test]
fn go_back_is_refused_with_nothing_kept_or_an_app_open() {
    let (mut r, _) = Rig::new("rollback-none");
    assert_eq!(r.d.update_status().previous, None);
    r.update(UpdateRequest::Rollback);
    assert!(notices(&r.drain()).iter().any(|n| n.contains("No earlier version")));
    let setup = Setup { kept: vec![OLDER], ..Setup::default() };
    let (mut r, _) = Rig::with("rollback-app", setup);
    r.open_kodi();
    r.update(UpdateRequest::Rollback);
    assert!(notices(&r.drain()).iter().any(|n| n.contains("Close the app first")));
    assert!(r.installer.runs().is_empty());
}

#[test]
fn an_installer_that_did_not_take_is_reported() {
    let record = Record {
        pending: Some(Pending { from: "0.1.0".into(), to: "0.2.0".into(), rollback: false }),
        ..Record::default()
    };
    let (r, _) = Rig::with("did-not-take", Setup { record: Some(record), ..Setup::default() });
    let state = r.state();
    assert!(failed(&state).unwrap().contains("did not finish"), "{state:?}");
    assert_eq!(r.record().pending, None);
}

#[test]
fn launcherctl_gets_the_status_with_every_answer() {
    let (mut r, _) = Rig::new("ctl");
    let (tx, rx) = channel();
    r.d.handle(Incoming::Ctl { request: CtlRequest::Update(UpdateRequest::Status), reply: tx }, r.now);
    let response = rx.recv().unwrap();
    assert!(response.ok);
    assert_eq!(response.update.unwrap().current, "0.1.0");
    let (tx, rx) = channel();
    r.d.handle(Incoming::Ctl { request: CtlRequest::Update(UpdateRequest::Install), reply: tx }, r.now);
    let response = rx.recv().unwrap();
    assert!(!response.ok);
    assert!(response.message.unwrap().contains("Check for updates first"));
}

#[test]
fn the_check_runs_off_the_loop_and_reports_progress() {
    let (mut r, done) = Rig::with("threads", Setup { threads: true, ..Setup::default() });
    let done = done.unwrap();
    r.publish(NEXT);
    r.update(UpdateRequest::Check);
    assert_eq!(r.state(), UpdateState::Checking, "the loop does not wait for the network");
    let mut seen = statuses(&r.drain());
    while let Ok(event) = done.recv_timeout(Duration::from_secs(10)) {
        let last = matches!(&event, Incoming::Update(launcherd::update::UpdateEvent::Checked { .. }));
        r.d.handle(event, r.now);
        seen.extend(statuses(&r.drain()));
        if last {
            break;
        }
    }
    let percents: Vec<u8> = seen
        .iter()
        .filter_map(|s| match s {
            UpdateState::Downloading { percent, .. } => Some(*percent),
            _ => None,
        })
        .collect();
    assert!(percents.len() >= 3 && percents.len() <= 22, "{percents:?}");
    assert!(percents.windows(2).all(|w| w[0] < w[1]), "{percents:?}");
    assert_eq!(seen.last(), Some(&UpdateState::Ready { version: "0.2.0".into() }));
}

#[test]
fn a_build_without_the_release_key_cannot_update() {
    let (mut r, _) = Rig::new("nokey");
    let mut services = Services::default();
    services.update.key = None;
    services.update.downloads = Some(r.downloads());
    r.d.set_services(services);
    assert!(!r.d.update_status().can_update);
    r.update(UpdateRequest::Check);
    assert!(failed(&r.state()).unwrap().contains("without the release key"));
    assert!(r.release.asked().is_empty());
}

#[test]
fn launcherctl_verifies_a_release_folder_before_it_is_published() {
    let dir = std::env::temp_dir().join(format!("tvl-updater-verify-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = Key::new();
    let installer = vec![3u8; 4096];
    let manifest = Manifest {
        version: NEXT,
        file: installer_name(&NEXT),
        size: installer.len() as u64,
        sha256: sha256(&installer),
        notes: None,
    };
    let json = manifest.to_json();
    std::fs::write(dir.join(MANIFEST_NAME), &json).unwrap();
    std::fs::write(dir.join(SIGNATURE_NAME), key.sign(json.as_bytes())).unwrap();
    std::fs::write(dir.join(&manifest.file), &installer).unwrap();
    std::fs::write(dir.join("key.pub"), &key.public).unwrap();
    let folder = dir.to_string_lossy().into_owned();
    let key_file = dir.join("key.pub").to_string_lossy().into_owned();
    let verify = || launcherd::cli::main(["update", "verify", &folder, "--key", &key_file].map(String::from).to_vec());
    assert_eq!(verify(), 0);
    std::fs::write(dir.join(&manifest.file), [4u8; 4096]).unwrap();
    assert_eq!(verify(), 1, "a changed installer is caught");
    std::fs::write(dir.join(&manifest.file), &installer).unwrap();
    std::fs::write(dir.join("key.pub"), Key::new().public).unwrap();
    assert_eq!(verify(), 1, "another key is caught");
    let _ = std::fs::remove_dir_all(&dir);
}
