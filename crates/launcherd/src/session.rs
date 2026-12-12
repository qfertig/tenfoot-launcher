//! Features B and D as pure rules: autolaunch, the shell-mode self-check, the
//! 30-second "keep these changes?" revert, and when settings may offer shell
//! mode. Everything the system does goes through [`SessionControl`]; tests use
//! `platform::fake::session` and a fake clock.
//!
//! # In the daemon
//!
//! [`DaemonSession`] is the run loop's `supervisor::SessionHandler`
//! ([`daemon_handler`] builds the Windows one): it wraps [`SessionManager`],
//! saves `session.json` after each change, starts Explorer when a sign-in
//! trial runs out, and does the startup check on its first tick.
//!
//! Crash restart is the daemon's job: the state machine restarts the UI
//! (`state.rs`); restarting `launcherd` itself is done by the scheduled task's
//! "restart on failure" (autolaunch) and by Shell Launcher where it is used.
//!
//! The shell value takes effect at the next sign-in, so there are two
//! confirmations: one in settings when shell mode is turned on (the contract's
//! `pendingConfirm`), and one at the first sign-in that starts the launcher as
//! the shell (`startup(.., as_shell = true)`), which is the one that protects
//! against a black screen: without an answer, Explorer comes back by itself.

use std::path::{Path, PathBuf};

use launcher_core::config::{Config, ConfigPaths, read_json, write_json};
use launcher_core::protocol::{
    AutolaunchRequest, AutolaunchStatus, CheckItem, DaemonMessage, ShellMethod, ShellModeRequest, ShellModeStatus,
};
use serde::{Deserialize, Serialize};

use crate::platform::SessionControl;
use crate::state::Millis;
use crate::supervisor::SessionReply;

/// Plan §4.13b: "Keep these changes?" for 30 seconds.
pub const CONFIRM_WINDOW: Millis = 30_000;
/// Settings offers shell mode after a week of normal use (owner, 6 December 2026).
pub const OFFER_AFTER_SECONDS: u64 = 7 * 24 * 60 * 60;

/// `session.json` in the config folder: what the session rules must remember
/// between sign-ins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionRecord {
    pub schema: u32,
    /// Unix seconds of the daemon's first start on this account.
    pub first_use: Option<u64>,
    /// Shell mode was kept in settings but has not yet been confirmed from a
    /// sign-in that started the launcher as the shell.
    pub shell_trial: bool,
}

impl Default for SessionRecord {
    fn default() -> SessionRecord {
        SessionRecord { schema: 1, first_use: None, shell_trial: false }
    }
}

impl SessionRecord {
    /// True when settings may offer shell mode (never the setup wizard).
    pub fn shell_mode_offered(&self, unix_now: u64) -> bool {
        self.first_use.is_some_and(|first| unix_now.saturating_sub(first) >= OFFER_AFTER_SECONDS)
    }
}

pub fn record_path(paths: &ConfigPaths) -> PathBuf {
    paths.root.join("session.json")
}

/// A missing or unreadable file gives a fresh record; it is never fatal. An unreadable one is logged:
/// a shell trial it held is lost (which safe default to use then is the owner's call, `docs/STATUS.md`).
pub fn load_record(paths: &ConfigPaths) -> SessionRecord {
    let path = record_path(paths);
    match read_json(&path) {
        Ok(record) => record.unwrap_or_default(),
        Err(e) => {
            eprintln!("launcherd: {} did not read ({e}); starting from a fresh session record", path.display());
            SessionRecord::default()
        }
    }
}

pub fn save_record(paths: &ConfigPaths, record: &SessionRecord) -> std::io::Result<()> {
    write_json(&record_path(paths), record)
}

/// The value Windows starts instead of Explorer. No arguments: the daemon
/// knows it is the shell when this value is set and Explorer is not running.
pub fn shell_command(daemon: &Path) -> String {
    format!("\"{}\"", daemon.display())
}

/// True for a shell value that starts the launcher (the path may have moved).
pub fn is_launcher_shell(value: &str) -> bool {
    value.to_ascii_lowercase().contains("launcherd")
}

/// One request from the UI or `launcherctl`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Autolaunch(AutolaunchRequest),
    ShellMode(ShellModeRequest),
}

impl From<AutolaunchRequest> for Request {
    fn from(r: AutolaunchRequest) -> Request {
        Request::Autolaunch(r)
    }
}

impl From<ShellModeRequest> for Request {
    fn from(r: ShellModeRequest) -> Request {
        Request::ShellMode(r)
    }
}

/// What the run loop does after a call.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    /// For the UI.
    pub messages: Vec<DaemonMessage>,
    /// In plain words, for `launcherctl` (and the UI once it has a notice message).
    pub error: Option<String>,
    /// A sign-in trial ran out: put Explorer on the screen now.
    pub start_explorer: bool,
}

impl Outcome {
    fn send(message: DaemonMessage) -> Outcome {
        Outcome { messages: vec![message], ..Outcome::default() }
    }

    fn with_error(mut self, error: impl Into<String>) -> Outcome {
        self.error = Some(error.into());
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Pending {
    method: ShellMethod,
    /// What the shell value was before; restored when nobody confirms.
    previous: Option<String>,
    deadline: Millis,
    /// Started at a sign-in with the launcher as the shell (see the module docs).
    at_sign_in: bool,
    last_seconds_sent: u32,
}

/// Writes the record to disk at once (`session.json`); used before the shell value changes.
pub type SaveRecord = Box<dyn FnMut(&SessionRecord) -> Result<(), String>>;

pub struct SessionManager {
    daemon: PathBuf,
    record: SessionRecord,
    record_dirty: bool,
    pending: Option<Pending>,
    save_now: Option<SaveRecord>,
}

impl SessionManager {
    /// `daemon`: the full path of `launcherd.exe`, used for the task and the shell value.
    pub fn new(daemon: PathBuf, record: SessionRecord) -> SessionManager {
        SessionManager { daemon, record, record_dirty: false, pending: None, save_now: None }
    }

    /// Saves the record before the shell value is written, so a crash or a
    /// power cut during the question still leads to a sign-in trial.
    pub fn with_saver(mut self, save: SaveRecord) -> SessionManager {
        self.save_now = Some(save);
        self
    }

    pub fn record(&self) -> &SessionRecord {
        &self.record
    }

    /// The record, once, after it changed (the run loop saves it).
    pub fn take_record(&mut self) -> Option<SessionRecord> {
        std::mem::take(&mut self.record_dirty).then(|| self.record.clone())
    }

    /// True while a "keep these changes?" question is open.
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    /// At daemon start. `as_shell`: Windows started `launcherd` as the shell
    /// (our shell value is set and Explorer is not running).
    pub fn startup(&mut self, ctl: &mut dyn SessionControl, now: Millis, unix_now: u64, as_shell: bool) -> Outcome {
        if self.record.first_use.is_none() {
            self.record.first_use = Some(unix_now);
            self.record_dirty = true;
        }
        if as_shell
            && self.record.shell_trial
            && let ShellModeStatus::On { method } = self.status(ctl, now)
        {
            self.pending = Some(Pending {
                method,
                previous: None,
                deadline: now + CONFIRM_WINDOW,
                at_sign_in: true,
                last_seconds_sent: seconds_left(now + CONFIRM_WINDOW, now),
            });
        }
        Outcome::send(DaemonMessage::ShellMode { status: self.status(ctl, now) })
    }

    pub fn handle(&mut self, request: Request, ctl: &mut dyn SessionControl, now: Millis) -> Outcome {
        match request {
            Request::Autolaunch(r) => self.handle_autolaunch(r, ctl),
            Request::ShellMode(r) => self.handle_shell(r, ctl, now),
        }
    }

    fn handle_autolaunch(&mut self, request: AutolaunchRequest, ctl: &mut dyn SessionControl) -> Outcome {
        let result = match request {
            AutolaunchRequest::Status => Ok(()),
            AutolaunchRequest::Enable => ctl.enable_autolaunch(&self.daemon).map(|_| ()),
            AutolaunchRequest::Disable => ctl.disable_autolaunch(),
            AutolaunchRequest::OpenSignInSettings => ctl.open_sign_in_settings(),
        };
        let out = Outcome::send(DaemonMessage::Autolaunch { status: ctl.autolaunch() });
        match result {
            Ok(()) => out,
            Err(e) => out.with_error(e),
        }
    }

    fn handle_shell(&mut self, request: ShellModeRequest, ctl: &mut dyn SessionControl, now: Millis) -> Outcome {
        match request {
            ShellModeRequest::Status => Outcome::send(DaemonMessage::ShellMode { status: self.status(ctl, now) }),
            ShellModeRequest::SelfCheck => Outcome::send(DaemonMessage::SelfCheck { items: self_check(ctl) }),
            ShellModeRequest::Enable => self.enable_shell(ctl, now),
            ShellModeRequest::Confirm => {
                let Some(pending) = self.pending.take() else {
                    return Outcome::send(DaemonMessage::ShellMode { status: self.status(ctl, now) })
                        .with_error("There is nothing to confirm.");
                };
                // Kept in settings: confirm once more at the first sign-in as the shell.
                // Kept at that sign-in: done.
                self.record.shell_trial = !pending.at_sign_in;
                self.record_dirty = true;
                Outcome::send(DaemonMessage::ShellMode { status: self.status(ctl, now) })
            }
            ShellModeRequest::Disable => {
                self.pending = None;
                self.clear_trial();
                let result = turn_off_shell(ctl);
                let out = Outcome::send(DaemonMessage::ShellMode { status: self.status(ctl, now) });
                match result {
                    Ok(()) => out,
                    Err(e) => out.with_error(e),
                }
            }
        }
    }

    fn enable_shell(&mut self, ctl: &mut dyn SessionControl, now: Millis) -> Outcome {
        let status = self.status(ctl, now);
        if !matches!(status, ShellModeStatus::Off) {
            return Outcome::send(DaemonMessage::ShellMode { status });
        }
        let items = self_check(ctl);
        if items.iter().any(|i| !i.ok) {
            return Outcome {
                messages: vec![DaemonMessage::SelfCheck { items }, DaemonMessage::ShellMode { status }],
                ..Outcome::default()
            }
            .with_error("Shell mode can be turned on only when every check passes.");
        }
        // Until someone confirms, the next sign-in as the shell asks again (and
        // reverts when nobody answers). Saved first: the shell value comes after.
        let had_trial = self.record.shell_trial;
        self.record.shell_trial = true;
        self.record_dirty = true;
        if let Some(save) = &mut self.save_now
            && let Err(e) = save(&self.record)
        {
            self.record.shell_trial = had_trial;
            return Outcome::send(DaemonMessage::ShellMode { status })
                .with_error(format!("Shell mode was not turned on: session.json was not saved ({e})."));
        }
        let command = shell_command(&self.daemon);
        let mut errors = Vec::new();
        for method in preferred_methods(ctl) {
            let previous = ctl.shell(method).ok().flatten();
            match ctl.set_shell(method, Some(&command)) {
                Ok(()) => {
                    let deadline = now + CONFIRM_WINDOW;
                    self.pending = Some(Pending {
                        method,
                        previous,
                        deadline,
                        at_sign_in: false,
                        last_seconds_sent: seconds_left(deadline, now),
                    });
                    return Outcome::send(DaemonMessage::ShellMode { status: self.status(ctl, now) });
                }
                Err(e) => errors.push(e),
            }
        }
        self.clear_trial();
        Outcome::send(DaemonMessage::ShellMode { status: self.status(ctl, now) })
            .with_error(format!("Shell mode could not be turned on: {}", errors.join("; ")))
    }

    /// Counts down the open question and reverts when time runs out.
    pub fn tick(&mut self, ctl: &mut dyn SessionControl, now: Millis) -> Outcome {
        let Some(pending) = &mut self.pending else { return Outcome::default() };
        if now < pending.deadline {
            let left = seconds_left(pending.deadline, now);
            if left == pending.last_seconds_sent {
                return Outcome::default();
            }
            pending.last_seconds_sent = left;
            return Outcome::send(DaemonMessage::ShellMode {
                status: ShellModeStatus::PendingConfirm { seconds_left: left, method: pending.method },
            });
        }
        let Some(pending) = self.pending.take() else { return Outcome::default() };
        self.clear_trial();
        let result = ctl.set_shell(pending.method, pending.previous.as_deref());
        let mut out = Outcome::send(DaemonMessage::ShellMode { status: self.status(ctl, now) });
        out.start_explorer = pending.at_sign_in;
        match result {
            Ok(()) => out,
            Err(e) => out.with_error(format!("The old shell could not be put back: {e}")),
        }
    }

    fn clear_trial(&mut self) {
        if self.record.shell_trial {
            self.record.shell_trial = false;
            self.record_dirty = true;
        }
    }

    pub fn status(&self, ctl: &dyn SessionControl, now: Millis) -> ShellModeStatus {
        if let Some(p) = &self.pending {
            return ShellModeStatus::PendingConfirm { seconds_left: seconds_left(p.deadline, now), method: p.method };
        }
        current_shell(ctl)
    }

    /// Writes the real state into `config.json`'s wishes; true when it changed.
    pub fn sync_config(&self, ctl: &dyn SessionControl, now: Millis, config: &mut Config) -> bool {
        let autolaunch = ctl.autolaunch().enabled;
        let shell_mode = !matches!(self.status(ctl, now), ShellModeStatus::Off);
        let changed = config.autolaunch != autolaunch || config.shell_mode != shell_mode;
        config.autolaunch = autolaunch;
        config.shell_mode = shell_mode;
        changed
    }
}

/// The run loop's handler for features B and D (`supervisor::SessionHandler`).
pub struct DaemonSession<C: SessionControl> {
    ctl: C,
    manager: SessionManager,
    paths: Option<ConfigPaths>,
    /// Windows started the daemon as the shell; checked on the first tick.
    as_shell: bool,
    started: bool,
    now: Millis,
    start_explorer: Box<dyn FnMut() -> Result<(), String>>,
}

impl<C: SessionControl> DaemonSession<C> {
    pub fn new(
        ctl: C,
        daemon: PathBuf,
        paths: Option<ConfigPaths>,
        as_shell: bool,
        start_explorer: Box<dyn FnMut() -> Result<(), String>>,
    ) -> DaemonSession<C> {
        let record = paths.as_ref().map(load_record).unwrap_or_default();
        let mut manager = SessionManager::new(daemon, record);
        if let Some(paths) = paths.clone() {
            manager =
                manager.with_saver(Box::new(move |record| save_record(&paths, record).map_err(|e| e.to_string())));
        }
        DaemonSession { ctl, manager, paths, as_shell, started: false, now: 0, start_explorer }
    }

    /// Carries out the outcome's side effects; returns its messages and error.
    fn finish(&mut self, out: Outcome) -> (Vec<DaemonMessage>, Option<String>) {
        let mut error = out.error;
        if out.start_explorer
            && let Err(e) = (self.start_explorer)()
        {
            eprintln!("launcherd: the desktop (Explorer) did not start: {e}");
            error.get_or_insert(format!("The desktop did not start: {e}"));
        }
        if let (Some(paths), Some(record)) = (&self.paths, self.manager.take_record())
            && let Err(e) = save_record(paths, &record)
        {
            error.get_or_insert(format!("session.json was not saved: {e}"));
        }
        (out.messages, error)
    }

    fn answer(&mut self, request: Request, now: Millis) -> SessionReply {
        self.now = now;
        let out = self.manager.handle(request, &mut self.ctl, now);
        let (messages, error) = self.finish(out);
        SessionReply { messages, error }
    }
}

impl<C: SessionControl> crate::supervisor::SessionHandler for DaemonSession<C> {
    fn autolaunch(&mut self, request: AutolaunchRequest, now: Millis) -> SessionReply {
        self.answer(request.into(), now)
    }

    fn shell_mode(&mut self, request: ShellModeRequest, now: Millis) -> SessionReply {
        self.answer(request.into(), now)
    }

    fn sync_config(&self, config: &mut Config) -> bool {
        self.manager.sync_config(&self.ctl, self.now, config)
    }

    fn facts(&self) -> crate::platform::SystemFacts {
        self.ctl.facts()
    }

    fn tick(&mut self, now: Millis) -> SessionReply {
        self.now = now;
        let out = if self.started {
            self.manager.tick(&mut self.ctl, now)
        } else {
            self.started = true;
            let unix_now =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            self.manager.startup(&mut self.ctl, now, unix_now, self.as_shell)
        };
        // A failed revert still sends the new status, and the error with it.
        let (messages, error) = self.finish(out);
        SessionReply { messages, error }
    }

    fn autolaunch_status(&self) -> AutolaunchStatus {
        self.ctl.autolaunch()
    }

    fn shell_mode_status(&self) -> ShellModeStatus {
        self.manager.status(&self.ctl, self.now)
    }
}

/// The Windows handler for `supervisor::Hooks::session`.
#[cfg(windows)]
pub fn daemon_handler() -> Box<dyn crate::supervisor::SessionHandler> {
    use crate::platform::windows::session::{WindowsSession, explorer_running, start_explorer};
    let ctl = WindowsSession::default();
    let daemon = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("launcherd.exe"));
    let as_shell = !matches!(current_shell(&ctl), ShellModeStatus::Off) && !explorer_running();
    Box::new(DaemonSession::new(ctl, daemon, ConfigPaths::from_env(), as_shell, Box::new(start_explorer)))
}

fn seconds_left(deadline: Millis, now: Millis) -> u32 {
    u32::try_from(deadline.saturating_sub(now).div_ceil(1_000)).unwrap_or(u32::MAX)
}

/// Shell Launcher where the edition has it, the per-user Winlogon value otherwise
/// (and as the fallback when Shell Launcher refuses, e.g. without administrator rights).
fn preferred_methods(ctl: &dyn SessionControl) -> Vec<ShellMethod> {
    let available = ctl.facts().shell_methods;
    [ShellMethod::ShellLauncher, ShellMethod::WinlogonUser].into_iter().filter(|m| available.contains(m)).collect()
}

/// `On` when a shell method starts the launcher, `Off` otherwise.
pub fn current_shell(ctl: &dyn SessionControl) -> ShellModeStatus {
    for method in preferred_methods(ctl) {
        if let Ok(Some(value)) = ctl.shell(method)
            && is_launcher_shell(&value)
        {
            return ShellModeStatus::On { method };
        }
    }
    ShellModeStatus::Off
}

/// Puts Explorer back for every method that starts the launcher. Needs no
/// running daemon (`launcherctl shell off`). Another program's shell value is
/// left alone.
pub fn turn_off_shell(ctl: &mut dyn SessionControl) -> Result<(), String> {
    let mut errors = Vec::new();
    for method in [ShellMethod::WinlogonUser, ShellMethod::ShellLauncher] {
        match ctl.shell(method) {
            Ok(Some(value)) if is_launcher_shell(&value) => {
                if let Err(e) = ctl.set_shell(method, None) {
                    errors.push(e);
                }
            }
            Ok(_) => {}
            // A method this edition lacks has nothing to turn off.
            Err(_) if !ctl.facts().shell_methods.contains(&method) => {}
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(format!("Shell mode could not be turned off: {}", errors.join("; "))) }
}

/// The shell-mode self-check, in plain words. Every item must pass.
pub fn self_check(ctl: &dyn SessionControl) -> Vec<CheckItem> {
    let facts = ctl.facts();
    let item = |id: &str, ok: bool, yes: String, no: &str, fix: &str| CheckItem {
        id: id.into(),
        ok,
        message: if ok { yes } else { no.into() },
        how_to_fix: (!ok).then(|| fix.into()),
    };
    vec![
        item(
            "autolaunch",
            ctl.autolaunch().enabled,
            "The launcher starts by itself when this account signs in.".into(),
            "The launcher does not start by itself yet.",
            "Turn on \"Start with Windows\" first.",
        ),
        item(
            "adminAccount",
            facts.admin_account_exists,
            "Another account with administrator rights exists, so there is always a way back.".into(),
            "There is no other account with administrator rights.",
            "Create an administrator account with a password first, then check again.",
        ),
        item(
            "standardAccount",
            facts.tv_account_is_standard,
            "This TV account is a standard account.".into(),
            "This TV account has administrator rights.",
            "Use a standard account for the TV and keep the administrator account separate.",
        ),
        item(
            "shellMethod",
            !facts.shell_methods.is_empty(),
            "This Windows can start the launcher instead of the desktop.".into(),
            "This Windows cannot start the launcher instead of the desktop.",
            "Use Windows 10 or later.",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::fake::session::FakeSession;
    use launcher_core::protocol::AutolaunchMethod;

    const DAEMON: &str = r"C:\TV\launcherd.exe";

    fn manager() -> SessionManager {
        SessionManager::new(PathBuf::from(DAEMON), SessionRecord::default())
    }

    fn ready_session() -> FakeSession {
        let mut s = FakeSession::default();
        s.enable_autolaunch(Path::new(DAEMON)).unwrap();
        s
    }

    fn shell_status(out: &Outcome) -> Option<ShellModeStatus> {
        out.messages.iter().rev().find_map(|m| match m {
            DaemonMessage::ShellMode { status } => Some(status.clone()),
            _ => None,
        })
    }

    #[test]
    fn autolaunch_enable_disable_status() {
        let mut ctl = FakeSession::default();
        let mut m = manager();
        let out = m.handle(AutolaunchRequest::Enable.into(), &mut ctl, 0);
        assert_eq!(out.error, None);
        let DaemonMessage::Autolaunch { status } = &out.messages[0] else { panic!() };
        assert!(status.enabled);
        assert_eq!(status.method, AutolaunchMethod::ScheduledTask);

        m.handle(AutolaunchRequest::Disable.into(), &mut ctl, 0);
        assert!(!ctl.autolaunch().enabled);

        m.handle(AutolaunchRequest::OpenSignInSettings.into(), &mut ctl, 0);
        assert_eq!(ctl.opened_sign_in_settings, 1);
    }

    #[test]
    fn autolaunch_uses_the_run_key_when_the_task_is_refused() {
        let mut ctl = FakeSession { task_allowed: false, ..FakeSession::default() };
        let out = manager().handle(AutolaunchRequest::Enable.into(), &mut ctl, 0);
        let DaemonMessage::Autolaunch { status } = &out.messages[0] else { panic!() };
        assert_eq!(status.method, AutolaunchMethod::RunKey);
    }

    #[test]
    fn self_check_names_each_problem_in_plain_words() {
        let mut ctl = FakeSession::default();
        ctl.facts.admin_account_exists = false;
        ctl.facts.tv_account_is_standard = false;
        let items = self_check(&ctl);
        let failed: Vec<&str> = items.iter().filter(|i| !i.ok).map(|i| i.id.as_str()).collect();
        assert_eq!(failed, ["autolaunch", "adminAccount", "standardAccount"]);
        // The Tenfoot screen is drawn without WebView2, so its absence never blocks shell mode.
        assert!(items.iter().all(|i| i.id != "webview2"));
        assert!(items.iter().filter(|i| !i.ok).all(|i| i.how_to_fix.is_some()));
        assert!(self_check(&ready_session()).iter().all(|i| i.ok && i.how_to_fix.is_none()));
    }

    #[test]
    fn enable_is_refused_until_the_self_check_passes() {
        let mut ctl = FakeSession::default(); // autolaunch is off
        let out = manager().handle(ShellModeRequest::Enable.into(), &mut ctl, 0);
        assert!(out.error.is_some());
        assert!(matches!(out.messages[0], DaemonMessage::SelfCheck { .. }));
        assert_eq!(shell_status(&out), Some(ShellModeStatus::Off));
        assert_eq!(ctl.winlogon_shell, None);
    }

    #[test]
    fn unconfirmed_enable_reverts_after_30_seconds() {
        let mut ctl = ready_session();
        ctl.winlogon_shell = Some("previous.exe".into()); // someone else's value comes back
        let mut m = manager();
        let out = m.handle(ShellModeRequest::Enable.into(), &mut ctl, 1_000);
        assert_eq!(
            shell_status(&out),
            Some(ShellModeStatus::PendingConfirm { seconds_left: 30, method: ShellMethod::WinlogonUser })
        );
        assert_eq!(ctl.winlogon_shell.as_deref(), Some(r#""C:\TV\launcherd.exe""#));

        // One countdown message per second, none in between.
        assert!(m.tick(&mut ctl, 1_500).messages.is_empty());
        assert_eq!(
            shell_status(&m.tick(&mut ctl, 2_000)),
            Some(ShellModeStatus::PendingConfirm { seconds_left: 29, method: ShellMethod::WinlogonUser })
        );
        assert!(m.tick(&mut ctl, 2_400).messages.is_empty());

        let out = m.tick(&mut ctl, 31_000);
        assert_eq!(shell_status(&out), Some(ShellModeStatus::Off));
        assert!(!out.start_explorer, "the settings question never starts Explorer");
        assert_eq!(ctl.winlogon_shell.as_deref(), Some("previous.exe"));
        assert!(!m.pending());
    }

    #[test]
    fn confirmed_enable_stays_and_asks_again_at_the_first_shell_sign_in() {
        let mut ctl = ready_session();
        let mut m = manager();
        m.handle(ShellModeRequest::Enable.into(), &mut ctl, 0);
        let out = m.handle(ShellModeRequest::Confirm.into(), &mut ctl, 10_000);
        assert_eq!(shell_status(&out), Some(ShellModeStatus::On { method: ShellMethod::WinlogonUser }));
        assert!(m.tick(&mut ctl, 60_000).messages.is_empty());
        let record = m.take_record().unwrap();
        assert!(record.shell_trial);
        assert_eq!(m.take_record(), None, "the record is handed out once per change");

        // Next sign-in: Windows starts launcherd as the shell. Nobody answers.
        let mut m = SessionManager::new(PathBuf::from(DAEMON), record.clone());
        let out = m.startup(&mut ctl, 0, 1_000, true);
        assert!(matches!(shell_status(&out), Some(ShellModeStatus::PendingConfirm { seconds_left: 30, .. })));
        let out = m.tick(&mut ctl, CONFIRM_WINDOW);
        assert!(out.start_explorer);
        assert_eq!(shell_status(&out), Some(ShellModeStatus::Off));
        assert_eq!(ctl.winlogon_shell, None, "Explorer is the shell again");
        assert!(!m.take_record().unwrap().shell_trial);

        // The same sign-in, answered this time: kept for good.
        ctl.winlogon_shell = Some(shell_command(Path::new(DAEMON)));
        let mut m = SessionManager::new(PathBuf::from(DAEMON), record);
        m.startup(&mut ctl, 0, 1_000, true);
        m.handle(ShellModeRequest::Confirm.into(), &mut ctl, 5_000);
        assert!(!m.take_record().unwrap().shell_trial);
        let mut m = SessionManager::new(PathBuf::from(DAEMON), m.record().clone());
        let out = m.startup(&mut ctl, 0, 2_000, true);
        assert_eq!(shell_status(&out), Some(ShellModeStatus::On { method: ShellMethod::WinlogonUser }));
        assert!(!m.pending());
    }

    #[test]
    fn a_crash_during_the_question_still_leads_to_a_sign_in_trial() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let saved: Rc<RefCell<Vec<SessionRecord>>> = Rc::default();
        let log = saved.clone();
        let mut ctl = ready_session();
        let mut m = manager().with_saver(Box::new(move |r| {
            log.borrow_mut().push(r.clone());
            Ok(())
        }));
        m.handle(ShellModeRequest::Enable.into(), &mut ctl, 0);
        assert!(m.pending());
        assert_eq!(saved.borrow().last().map(|r| r.shell_trial), Some(true), "saved before anyone answers");

        // The daemon dies here: nobody confirms, nothing reverts. The next sign-in asks.
        let record = saved.borrow().last().unwrap().clone();
        let mut m = SessionManager::new(PathBuf::from(DAEMON), record);
        let out = m.startup(&mut ctl, 0, 1_000, true);
        assert!(matches!(shell_status(&out), Some(ShellModeStatus::PendingConfirm { .. })));
        assert!(m.tick(&mut ctl, CONFIRM_WINDOW).start_explorer);
        assert_eq!(ctl.winlogon_shell, None);
    }

    #[test]
    fn the_shell_is_not_set_when_the_trial_cannot_be_saved() {
        let mut ctl = ready_session();
        let mut m = manager().with_saver(Box::new(|_| Err("disk full".into())));
        let out = m.handle(ShellModeRequest::Enable.into(), &mut ctl, 0);
        assert!(out.error.is_some_and(|e| e.contains("disk full")));
        assert_eq!(ctl.winlogon_shell, None);
        assert!(!m.pending());
        assert!(!m.record().shell_trial);
    }

    #[test]
    fn a_reverted_or_refused_enable_clears_the_trial() {
        let mut ctl = ready_session();
        let mut m = manager();
        m.handle(ShellModeRequest::Enable.into(), &mut ctl, 0);
        m.tick(&mut ctl, CONFIRM_WINDOW + 1);
        assert!(!m.record().shell_trial);
    }

    #[test]
    fn a_normal_start_never_asks() {
        let mut ctl = ready_session();
        ctl.winlogon_shell = Some(shell_command(Path::new(DAEMON)));
        let record = SessionRecord { shell_trial: true, ..SessionRecord::default() };
        let mut m = SessionManager::new(PathBuf::from(DAEMON), record);
        m.startup(&mut ctl, 0, 0, false);
        assert!(!m.pending());
    }

    #[test]
    fn disable_works_any_time_and_leaves_other_shells_alone() {
        let mut ctl = ready_session();
        let mut m = manager();
        m.handle(ShellModeRequest::Enable.into(), &mut ctl, 0);
        let out = m.handle(ShellModeRequest::Disable.into(), &mut ctl, 5_000);
        assert_eq!(shell_status(&out), Some(ShellModeStatus::Off));
        assert_eq!(ctl.winlogon_shell, None);
        assert!(m.tick(&mut ctl, 40_000).messages.is_empty(), "no revert after turning off");

        ctl.winlogon_shell = Some("someone-else.exe".into());
        assert_eq!(turn_off_shell(&mut ctl), Ok(()));
        assert_eq!(ctl.winlogon_shell.as_deref(), Some("someone-else.exe"));
    }

    #[test]
    fn shell_launcher_first_where_the_edition_has_it_with_winlogon_as_fallback() {
        let mut ctl = ready_session();
        ctl.facts.shell_methods = vec![ShellMethod::WinlogonUser, ShellMethod::ShellLauncher];
        let mut m = manager();
        let out = m.handle(ShellModeRequest::Enable.into(), &mut ctl, 0);
        assert!(matches!(
            shell_status(&out),
            Some(ShellModeStatus::PendingConfirm { method: ShellMethod::ShellLauncher, .. })
        ));
        assert!(ctl.shell_launcher.is_some() && ctl.winlogon_shell.is_none());
        m.handle(ShellModeRequest::Disable.into(), &mut ctl, 1_000);
        assert!(ctl.shell_launcher.is_none());

        // Shell Launcher refuses (no administrator rights): the Winlogon value is used.
        ctl.shell_launcher_denied = true;
        let out = m.handle(ShellModeRequest::Enable.into(), &mut ctl, 2_000);
        assert!(matches!(
            shell_status(&out),
            Some(ShellModeStatus::PendingConfirm { method: ShellMethod::WinlogonUser, .. })
        ));
    }

    #[test]
    fn confirm_without_a_question_is_an_error_and_enable_twice_is_harmless() {
        let mut ctl = ready_session();
        let mut m = manager();
        assert!(m.handle(ShellModeRequest::Confirm.into(), &mut ctl, 0).error.is_some());
        m.handle(ShellModeRequest::Enable.into(), &mut ctl, 0);
        let out = m.handle(ShellModeRequest::Enable.into(), &mut ctl, 3_000);
        assert_eq!(out.error, None);
        assert!(matches!(shell_status(&out), Some(ShellModeStatus::PendingConfirm { seconds_left: 27, .. })));
    }

    #[test]
    fn shell_mode_is_offered_after_a_week_of_use() {
        let mut ctl = FakeSession::default();
        let mut m = manager();
        m.startup(&mut ctl, 0, 1_000_000, false);
        assert!(!m.record().shell_mode_offered(1_000_000 + OFFER_AFTER_SECONDS - 1));
        assert!(m.record().shell_mode_offered(1_000_000 + OFFER_AFTER_SECONDS));
        assert!(m.take_record().is_some());
        // The first-use date is never moved by later starts.
        let mut m = SessionManager::new(PathBuf::from(DAEMON), m.record().clone());
        m.startup(&mut ctl, 0, 2_000_000, false);
        assert_eq!(m.record().first_use, Some(1_000_000));
        assert_eq!(m.take_record(), None);
        assert!(!SessionRecord::default().shell_mode_offered(u64::MAX));
    }

    #[test]
    fn config_follows_the_real_state() {
        let mut ctl = ready_session();
        let mut m = manager();
        let mut config = Config::default();
        assert!(m.sync_config(&ctl, 0, &mut config));
        assert!(config.autolaunch && !config.shell_mode);
        m.handle(ShellModeRequest::Enable.into(), &mut ctl, 0);
        assert!(m.sync_config(&ctl, 0, &mut config));
        assert!(config.shell_mode);
        assert!(!m.sync_config(&ctl, 0, &mut config));
    }

    #[test]
    fn record_file_round_trip_and_broken_file() {
        let dir = std::env::temp_dir().join(format!("tvl-session-{}", std::process::id()));
        let paths = ConfigPaths::new(&dir);
        assert_eq!(load_record(&paths), SessionRecord::default());
        let record = SessionRecord { schema: 1, first_use: Some(5), shell_trial: true };
        save_record(&paths, &record).unwrap();
        assert_eq!(load_record(&paths), record);
        std::fs::write(record_path(&paths), "{ broken").unwrap();
        assert_eq!(load_record(&paths), SessionRecord::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn daemon_handler_saves_the_record_and_starts_explorer_when_a_sign_in_trial_runs_out() {
        use crate::supervisor::SessionHandler;
        use std::cell::Cell;
        use std::rc::Rc;

        let dir = std::env::temp_dir().join(format!("tvl-session-handler-{}", std::process::id()));
        let paths = ConfigPaths::new(&dir);
        let started = Rc::new(Cell::new(0));
        let handler = |ctl: FakeSession, as_shell: bool| {
            let started = started.clone();
            DaemonSession::new(
                ctl,
                PathBuf::from(DAEMON),
                Some(paths.clone()),
                as_shell,
                Box::new(move || {
                    started.set(started.get() + 1);
                    Ok(())
                }),
            )
        };

        // Settings: turn on and keep. The record says "ask again at sign-in".
        let mut h = handler(ready_session(), false);
        h.tick(0);
        assert!(load_record(&paths).first_use.is_some());
        let reply = h.shell_mode(ShellModeRequest::Enable, 500);
        assert_eq!(reply.error, None);
        assert!(matches!(
            reply.messages[0],
            DaemonMessage::ShellMode { status: ShellModeStatus::PendingConfirm { .. } }
        ));
        assert_eq!(h.shell_mode(ShellModeRequest::Confirm, 1_000).error, None);
        assert!(load_record(&paths).shell_trial);
        assert_eq!(h.shell_mode_status(), ShellModeStatus::On { method: ShellMethod::WinlogonUser });
        assert!(h.autolaunch_status().enabled);
        // A refusal carries the status and the reason together.
        let reply = h.shell_mode(ShellModeRequest::Confirm, 2_000);
        assert!(reply.error.is_some() && !reply.messages.is_empty());
        let mut config = Config::default();
        assert!(h.sync_config(&mut config));
        assert!(config.autolaunch && config.shell_mode);
        assert!(!h.sync_config(&mut config));

        // The sign-in as the shell, unanswered: Explorer is put back and started.
        let mut ctl = ready_session();
        ctl.winlogon_shell = Some(shell_command(Path::new(DAEMON)));
        let mut h = handler(ctl, true);
        assert!(matches!(
            h.tick(0).messages[..],
            [DaemonMessage::ShellMode { status: ShellModeStatus::PendingConfirm { seconds_left: 30, .. } }]
        ));
        assert!(h.tick(500).messages.is_empty());
        assert_eq!(started.get(), 0);
        let messages = h.tick(CONFIRM_WINDOW).messages;
        assert_eq!(messages, [DaemonMessage::ShellMode { status: ShellModeStatus::Off }]);
        assert_eq!(started.get(), 1);
        assert!(!load_record(&paths).shell_trial);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_desktop_that_does_not_start_is_reported() {
        use crate::supervisor::SessionHandler;

        let dir = std::env::temp_dir().join(format!("tvl-session-explorer-{}", std::process::id()));
        let paths = ConfigPaths::new(&dir);
        // Settings: turn on and keep, so the next sign-in is a trial.
        let mut h =
            DaemonSession::new(ready_session(), PathBuf::from(DAEMON), Some(paths.clone()), false, Box::new(|| Ok(())));
        h.tick(0);
        assert_eq!(h.shell_mode(ShellModeRequest::Enable, 500).error, None);
        assert_eq!(h.shell_mode(ShellModeRequest::Confirm, 1_000).error, None);
        // The sign-in as the shell, unanswered, and Explorer will not start.
        let mut ctl = ready_session();
        ctl.winlogon_shell = Some(shell_command(Path::new(DAEMON)));
        let mut h = DaemonSession::new(
            ctl,
            PathBuf::from(DAEMON),
            Some(paths.clone()),
            true,
            Box::new(|| Err("explorer.exe was not found".into())),
        );
        h.tick(0);
        let reply = h.tick(CONFIRM_WINDOW);
        assert_eq!(reply.messages, [DaemonMessage::ShellMode { status: ShellModeStatus::Off }]);
        assert_eq!(reply.error.as_deref(), Some("The desktop did not start: explorer.exe was not found"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
