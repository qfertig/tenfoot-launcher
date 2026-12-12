//! The updater on the run loop (`crate::update` has the parts; owner,
//! 7 December 2026, "Windows updater, signed").
//!
//! - A check (asked, or the automatic one at most once a day) runs as a
//!   background job: manifest, signature, download, size and hash. The loop
//!   only hears the progress and the result.
//! - The installer runs only at home with no app open (an automatic install
//!   also waits for 10 quiet minutes). It is checked again just before, run
//!   silently and detached, and the daemon leaves; the installer starts
//!   Tenfoot again.
//! - The next start is on probation until the UI is ready; 3 failed UI starts
//!   in a row (the session's count, when it starts the safe theme) go back to
//!   the previous version on their own. So do 3 starts of the daemon itself
//!   that never got as far as a ready screen (counted in `state.json`).
//! - A failed check is tried again by the automatic check after an hour, then
//!   after 2, 4, ... hours (at most a day); a check that reaches the release
//!   waits a day.

use std::path::{Path, PathBuf};

use launcher_core::protocol::{CtlResponse, DaemonMessage, UpdateRequest, UpdateState, UpdateStatus};

use super::{Daemon, Desktop, State, UI_KEY};
use crate::ipc::Incoming;
use crate::state::Millis;
use crate::update::{
    CHECK_EVERY_SECS, CheckInput, CheckOutcome, Manifest, Pending, Record, StartKind, UpdateError, UpdateEvent,
    Version, installer_matches, previous_version, remove_downloads, retry_after, start_kind,
};

/// An automatic install waits until no button was pressed for this long.
pub const QUIET_BEFORE_AUTOMATIC_INSTALL: Millis = 10 * 60_000;
/// The automatic check never runs in the first minutes after a start.
pub const FIRST_AUTOMATIC_CHECK_AFTER: Millis = 5 * 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    /// Asked for: as soon as Tenfoot is at home with no app open.
    Asked,
    /// After an automatic check: also only after 10 quiet minutes.
    Automatic,
}

/// The updater's part of the daemon's state.
pub struct UpdateRun {
    state: UpdateState,
    checking: bool,
    ready: Option<(Manifest, PathBuf)>,
    want: Option<Want>,
    /// This start follows an update that has not been confirmed yet.
    probation: bool,
    /// Three failed starts during probation: go back once no app is open.
    rollback_due: bool,
    record: Record,
    last_input: Millis,
    /// This start follows an update from this version (for "What's new").
    updated_from: Option<String>,
    /// An installer was started: the daemon is leaving.
    leaving: bool,
}

impl Default for UpdateRun {
    fn default() -> UpdateRun {
        UpdateRun {
            state: UpdateState::Idle,
            checking: false,
            ready: None,
            want: None,
            probation: false,
            rollback_due: false,
            record: Record::default(),
            last_input: 0,
            updated_from: None,
            leaving: false,
        }
    }
}

impl UpdateRun {
    /// True while this start waits to be confirmed by a ready UI.
    pub fn on_probation(&self) -> bool {
        self.probation
    }
}

impl<D: Desktop> Daemon<D> {
    /// Reads `updates\state.json` once the services are in (`set_services`).
    pub(super) fn update_start(&mut self) {
        let Some(dir) = self.services.update.downloads.clone() else { return };
        let current = self.services.update.current;
        let mut record = Record::load(&dir);
        let before = record.clone();
        let mut go_back = false;
        match start_kind(&mut record, current) {
            StartKind::Normal => {}
            StartKind::Probation { from } => {
                self.log(format!("update: now on version {current} (from {from}); waiting for the screen to start"));
                self.update.probation = true;
                self.update.updated_from = Some(from);
            }
            StartKind::ProbationFailed { from } => {
                self.log(format!(
                    "update: version {current} started {} times without its screen ever being ready; going back",
                    record.probation_starts
                ));
                self.update.probation = true;
                self.update.updated_from = Some(from);
                go_back = true;
            }
            StartKind::RolledBack { from } => {
                self.log(format!("update: went back to version {current} from {from}"));
            }
            StartKind::DidNotInstall { to } => {
                self.log(format!("update: the installer for {to} ran, but this is still {current}"));
                self.update.state = UpdateState::Failed {
                    message: format!("The update to version {to} did not finish. Tenfoot is still on {current}."),
                };
            }
        }
        if record != before {
            self.save_update_record(&record);
        }
        self.update.record = record;
        if go_back {
            // Before the screen starts: this version may never get further.
            self.go_back_after_failed_starts();
        }
    }

    /// Runs the previous version's installer after failed starts on probation.
    fn go_back_after_failed_starts(&mut self) {
        self.update.rollback_due = false;
        self.update.probation = false;
        let services = self.services.update.clone();
        match services.install_dir.as_deref().and_then(|d| previous_version(d, services.current)) {
            Some((version, installer)) => self.run_installer(&installer, version, true),
            None => {
                self.log("update: no earlier version is kept on this TV; staying on this one");
                let mut record = self.update.record.clone();
                record.pending = None;
                record.probation_starts = 0;
                self.save_update_record(&record);
                self.update.record = record;
            }
        }
    }

    fn save_update_record(&mut self, record: &Record) -> bool {
        let Some(dir) = self.services.update.downloads.clone() else { return false };
        match record.save(&dir) {
            Ok(()) => true,
            Err(e) => {
                self.log(format!("update: {} could not be written ({e})", Record::file(&dir).display()));
                false
            }
        }
    }

    /// A press on the remote, keyboard or gamepad (for the quiet time).
    pub(super) fn update_input(&mut self, now: Millis) {
        self.update.last_input = now;
    }

    /// `update {action}` from the UI: a refusal is a notice.
    pub(super) fn update_request_ui(&mut self, request: UpdateRequest, now: Millis) {
        if let Err(message) = self.update_request(request, now) {
            self.notice(message);
        }
    }

    /// `update {action}` from `launcherctl`.
    pub(super) fn update_request_ctl(&mut self, request: UpdateRequest, now: Millis) -> CtlResponse {
        let result = self.update_request(request, now);
        let update = Some(self.update_status());
        match result {
            Ok(message) => {
                CtlResponse { ok: true, message: (!message.is_empty()).then_some(message), status: None, update }
            }
            Err(message) => CtlResponse { ok: false, message: Some(message), status: None, update },
        }
    }

    fn update_request(&mut self, request: UpdateRequest, now: Millis) -> Result<String, String> {
        let result = match request {
            UpdateRequest::Status => Ok(String::new()),
            UpdateRequest::Check => self.update_check(false),
            UpdateRequest::Install => self.update_install_asked(now),
            UpdateRequest::Rollback => self.update_rollback(),
            UpdateRequest::Settings { automatic } => {
                self.config.updates.automatic = automatic;
                if !automatic && self.update.want == Some(Want::Automatic) {
                    // An update found by the automatic check now waits to be asked for.
                    self.update.want = None;
                }
                self.save_config_and_tell();
                Ok(if automatic {
                    "Tenfoot will look for updates once a day.".into()
                } else {
                    "Tenfoot will look for updates only when asked.".into()
                })
            }
        };
        self.send_update_status();
        result
    }

    fn update_check(&mut self, automatic: bool) -> Result<String, String> {
        if self.update.leaving {
            return Err("Tenfoot is already installing.".into());
        }
        if self.update.checking {
            return Ok("Tenfoot is already looking for updates.".into());
        }
        let services = self.services.update.clone();
        let Some(key) = services.key.clone() else {
            let message = UpdateError::NoKey.message();
            self.update.state = UpdateState::Failed { message: message.clone() };
            return Err(message);
        };
        let Some(downloads) = services.downloads.clone() else {
            let message = "Tenfoot has no folder for downloads on this computer.".to_string();
            self.update.state = UpdateState::Failed { message: message.clone() };
            return Err(message);
        };
        self.update.checking = true;
        self.update.state = UpdateState::Checking;
        self.send_update_status();
        let skip = if automatic { self.update.record.skip.as_deref().and_then(|s| s.parse().ok()) } else { None };
        self.log(if automatic { "update: the daily check" } else { "update: checking" });
        let work = move |send: &dyn Fn(UpdateEvent)| {
            let input = CheckInput {
                fetch: services.fetch.as_ref(),
                key: &key,
                repo: &services.repo,
                current: services.current,
                downloads: &downloads,
                skip,
            };
            let mut last = None::<u8>;
            let result = crate::update::check(&input, &mut |version, percent| {
                // The start, every 5 % and the end: enough for a bar, few messages.
                if last.is_none_or(|l| percent >= l.saturating_add(5) || (percent == 100 && l != 100)) {
                    last = Some(percent);
                    send(UpdateEvent::Progress { version, percent });
                }
            });
            send(UpdateEvent::Checked { result, automatic });
        };
        match self.services.jobs.clone() {
            Some(tx) => {
                let spawned = std::thread::Builder::new().name("update-check".into()).spawn(move || {
                    work(&|event| {
                        let _ = tx.send(Incoming::Update(event));
                    })
                });
                if spawned.is_err() {
                    self.update.checking = false;
                    self.update.state = UpdateState::Failed { message: "The check could not start.".into() };
                }
            }
            None => {
                let events = std::cell::RefCell::new(Vec::new());
                work(&|event| events.borrow_mut().push(event));
                for event in events.into_inner() {
                    self.update_event(event, 0);
                }
            }
        }
        Ok("Looking for updates.".into())
    }

    /// Progress and the result of a check.
    pub(super) fn update_event(&mut self, event: UpdateEvent, now: Millis) {
        match event {
            UpdateEvent::Progress { version, percent } => {
                if !self.update.checking {
                    return;
                }
                self.update.state = UpdateState::Downloading { version: version.to_string(), percent };
            }
            UpdateEvent::Checked { result, automatic } => {
                self.update.checking = false;
                // A check that reached the release waits a day; a failed one is
                // tried again sooner (`retry_after`).
                let unix_now = (self.services.update.unix_now)();
                let mut record = self.update.record.clone();
                if result.is_ok() {
                    record.last_check = Some(unix_now);
                    record.failed_checks = 0;
                    record.last_failure = None;
                } else {
                    record.failed_checks = record.failed_checks.saturating_add(1);
                    record.last_failure = Some(unix_now);
                }
                self.save_update_record(&record);
                self.update.record = record;
                match result {
                    Ok(CheckOutcome::UpToDate { latest }) => {
                        self.log(format!("update: up to date (latest release {latest})"));
                        self.update.ready = None;
                        self.update.state = UpdateState::UpToDate;
                    }
                    Ok(CheckOutcome::Ready { manifest, installer }) => {
                        let version = manifest.version.to_string();
                        self.log(format!("update: version {version} is downloaded and checked"));
                        self.update.ready = Some((manifest, installer));
                        self.update.state = UpdateState::Ready { version };
                        if automatic && self.config.updates.automatic && self.update.want.is_none() {
                            self.update.want = Some(Want::Automatic);
                        }
                    }
                    Err(e) => {
                        self.log(format!("update: the check failed ({e:?})"));
                        self.update.state = UpdateState::Failed { message: e.message() };
                    }
                }
                if self.update.want.is_some() {
                    self.update_try_install(now);
                }
            }
        }
        self.send_update_status();
    }

    fn update_install_asked(&mut self, now: Millis) -> Result<String, String> {
        if self.update.leaving {
            return Err("Tenfoot is already installing.".into());
        }
        let Some((manifest, _)) = &self.update.ready else {
            return Err("There is no update ready. Check for updates first.".into());
        };
        let version = manifest.version.to_string();
        self.update.want = Some(Want::Asked);
        if self.update_try_install(now) {
            return Ok(format!("Installing version {version}. Tenfoot will restart."));
        }
        self.update.state = UpdateState::Waiting { version };
        Ok("Tenfoot will update when it is back at home with no app open.".into())
    }

    /// Nothing is open: Tenfoot is at home, or starting, with no app running.
    fn no_app_open(&self) -> bool {
        self.desk.running().iter().all(|a| a == UI_KEY)
    }

    /// Installs the ready update if now is a good time. True when an
    /// installer was started or the update was dropped.
    fn update_try_install(&mut self, now: Millis) -> bool {
        let (Some(want), Some((manifest, path))) = (self.update.want, self.update.ready.clone()) else {
            return false;
        };
        if *self.session.state() != State::Home || !self.no_app_open() {
            return false;
        }
        if want == Want::Automatic && now.saturating_sub(self.update.last_input) < QUIET_BEFORE_AUTOMATIC_INSTALL {
            return false;
        }
        self.update.want = None;
        // Checked again just before it runs: the file could have changed since.
        if !installer_matches(&path, &manifest) {
            self.log("update: the downloaded installer changed since it was checked; deleted");
            let _ = std::fs::remove_file(&path);
            self.update.ready = None;
            self.update.state = UpdateState::Failed { message: UpdateError::BadHash.message() };
            return true;
        }
        self.run_installer(&path, manifest.version, false);
        true
    }

    /// Runs `installer` and leaves; on refusal says why and stays.
    fn run_installer(&mut self, installer: &Path, to: Version, rollback: bool) {
        let services = self.services.update.clone();
        let Some(dir) = services.install_dir.clone() else {
            self.update.state = UpdateState::Failed { message: "Tenfoot does not know where it is installed.".into() };
            return;
        };
        let current = services.current;
        let mut record = self.update.record.clone();
        record.pending = Some(Pending { from: current.to_string(), to: to.to_string(), rollback });
        record.probation_starts = 0;
        if rollback {
            record.skip = Some(current.to_string());
        }
        if !self.save_update_record(&record) {
            self.update.state = UpdateState::Failed { message: UpdateError::Disk(String::new()).message() };
            return;
        }
        self.update.record = record;
        let version = to.to_string();
        self.update.state = if rollback {
            UpdateState::RollingBack { version: version.clone() }
        } else {
            UpdateState::Installing { version: version.clone() }
        };
        self.send_update_status();
        match services.runner.run(installer, &dir) {
            Ok(()) => {
                self.log(format!("update: {} started for version {version}; leaving", installer.display()));
                self.update.leaving = true;
                self.exit_requested = true;
            }
            Err(message) => {
                self.log(format!("update: the installer did not run: {message}"));
                self.update.record.pending = None;
                let record = self.update.record.clone();
                self.save_update_record(&record);
                self.update.state = UpdateState::Failed { message };
            }
        }
    }

    fn update_rollback(&mut self) -> Result<String, String> {
        if self.update.leaving {
            return Err("Tenfoot is already installing.".into());
        }
        let services = self.services.update.clone();
        let previous = services.install_dir.as_deref().and_then(|d| previous_version(d, services.current));
        let Some((version, installer)) = previous else {
            return Err("No earlier version is kept on this TV.".into());
        };
        if *self.session.state() != State::Home || !self.no_app_open() {
            return Err("Close the app first, then go back to the previous version.".into());
        }
        self.run_installer(&installer, version, true);
        match &self.update.state {
            UpdateState::Failed { message } => Err(message.clone()),
            _ => Ok(format!("Going back to version {version}. Tenfoot will restart.")),
        }
    }

    /// The UI sent `ready`: an update on probation has started fine.
    pub(super) fn update_ui_ready(&mut self) {
        if !self.update.probation {
            return;
        }
        self.update.probation = false;
        self.update.rollback_due = false;
        let mut record = self.update.record.clone();
        record.pending = None;
        record.probation_starts = 0;
        self.save_update_record(&record);
        self.update.record = record;
        self.log(format!("update: version {} started fine", self.services.update.current));
        if let Some(dir) = self.services.update.downloads.clone() {
            remove_downloads(&dir, None);
        }
    }

    /// The session counted 3 failed UI starts in a row (it starts the safe
    /// theme): during probation that means going back.
    pub(super) fn update_ui_failed_thrice(&mut self) {
        if self.update.probation && !self.update.rollback_due {
            self.log("update: the new version's screen failed to start 3 times; going back to the previous version");
            self.update.rollback_due = true;
        }
    }

    /// Every 500 ms: a due rollback, a waiting install, the daily check.
    pub(super) fn update_tick(&mut self, now: Millis) {
        if self.update.leaving {
            return;
        }
        if self.update.rollback_due && self.no_app_open() {
            self.go_back_after_failed_starts();
            self.send_update_status();
            return;
        }
        if self.update.want.is_some() && self.update_try_install(now) {
            self.send_update_status();
            return;
        }
        let services = &self.services.update;
        let unix_now = (services.unix_now)();
        let record = &self.update.record;
        let due = self.config.updates.automatic
            && !self.update.checking
            && self.update.ready.is_none()
            && services.key.is_some()
            && services.downloads.is_some()
            && now >= FIRST_AUTOMATIC_CHECK_AFTER
            && record.last_check.is_none_or(|t| unix_now.saturating_sub(t) >= CHECK_EVERY_SECS)
            && record.last_failure.is_none_or(|t| unix_now.saturating_sub(t) >= retry_after(record.failed_checks));
        if due {
            let _ = self.update_check(true);
            self.send_update_status();
        }
    }

    pub fn update_status(&self) -> UpdateStatus {
        let services = &self.services.update;
        let previous = services
            .install_dir
            .as_deref()
            .and_then(|d| previous_version(d, services.current))
            .map(|(v, _)| v.to_string());
        // The notes go with the version on offer, as long as it is on offer.
        let offered = matches!(
            self.update.state,
            UpdateState::Ready { .. } | UpdateState::Waiting { .. } | UpdateState::Installing { .. }
        );
        let notes = self.update.ready.as_ref().filter(|_| offered).and_then(|(m, _)| m.notes.clone());
        UpdateStatus {
            current: services.current.to_string(),
            previous,
            automatic: self.config.updates.automatic,
            last_check: self.update.record.last_check,
            can_update: services.key.is_some(),
            state: self.update.state.clone(),
            notes,
            updated_from: self.update.updated_from.clone(),
        }
    }

    pub(super) fn send_update_status(&mut self) {
        let status = self.update_status();
        self.send(DaemonMessage::UpdateStatus { status });
    }

    /// The updater's state, for tests.
    pub fn updater(&self) -> &UpdateRun {
        &self.update
    }
}
