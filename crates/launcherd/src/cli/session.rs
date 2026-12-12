//! `launcherctl autolaunch …` and `launcherctl shell …` (features B and D).
//!
//! These work on Windows directly through the same rules as the daemon
//! (`session.rs`), so they need no running daemon: `shell off` in particular
//! must always work. `shell on` asks "keep this change?" in the console.

use std::path::{Path, PathBuf};
use std::time::Duration;

use launcher_core::config::ConfigPaths;
use launcher_core::protocol::{
    AutolaunchMethod, AutolaunchRequest, DaemonMessage, ShellMethod, ShellModeRequest, ShellModeStatus,
};

use crate::platform::SessionControl;
use crate::session::{self as rules, CONFIRM_WINDOW, SessionManager, SessionRecord, current_shell, self_check};

pub const AUTOLAUNCH_HELP: &str = "  launcherctl autolaunch on | off | status       start the launcher at sign-in";
pub const SHELL_HELP: &str = "  launcherctl shell on | off | status | check    the launcher instead of the desktop";

#[cfg_attr(not(windows), expect(unused_variables, reason = "Windows only so far"))]
pub fn run_autolaunch(args: &[String]) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut ctl = crate::platform::windows::session::WindowsSession::default();
        autolaunch(args, &mut ctl, &daemon_path()?, &mut |line| println!("{line}"))
    }
    #[cfg(not(windows))]
    {
        Err("autolaunch is built for Windows only so far".into())
    }
}

#[cfg_attr(not(windows), expect(unused_variables, reason = "Windows only so far"))]
pub fn run_shell(args: &[String]) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut ctl = crate::platform::windows::session::WindowsSession::default();
        let paths = ConfigPaths::from_env();
        shell(args, &mut ctl, &daemon_path()?, paths.as_ref(), &mut |line| println!("{line}"), &mut ask_yes)
    }
    #[cfg(not(windows))]
    {
        Err("shell mode is built for Windows only so far".into())
    }
}

/// `launcherd.exe` next to `launcherctl.exe`.
fn daemon_path() -> Result<PathBuf, String> {
    let me = std::env::current_exe().map_err(|e| format!("could not find launcherctl itself: {e}"))?;
    Ok(me.with_file_name(if cfg!(windows) { "launcherd.exe" } else { "launcherd" }))
}

/// Waits for "yes" on the console, at most `timeout`.
#[cfg(windows)]
fn ask_yes(timeout: Duration) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        let _ = tx.send(line);
    });
    rx.recv_timeout(timeout).is_ok_and(|line| matches!(line.trim().to_ascii_lowercase().as_str(), "yes" | "y"))
}

fn one_word<'a>(args: &'a [String], allowed: &str) -> Result<&'a str, String> {
    match args {
        [word] => Ok(word.as_str()),
        _ => Err(format!("use one of: {allowed}")),
    }
}

fn autolaunch(
    args: &[String],
    ctl: &mut dyn SessionControl,
    daemon: &Path,
    print: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let request = match one_word(args, "on, off, status")? {
        "on" => AutolaunchRequest::Enable,
        "off" => AutolaunchRequest::Disable,
        "status" => AutolaunchRequest::Status,
        other => return Err(format!("unknown \"{other}\"; use one of: on, off, status")),
    };
    let mut manager = SessionManager::new(daemon.to_path_buf(), SessionRecord::default());
    let out = manager.handle(request.into(), ctl, 0);
    if let Some(e) = out.error {
        return Err(e);
    }
    let status = ctl.autolaunch();
    print(&match status.method {
        AutolaunchMethod::ScheduledTask => "Autolaunch is on (scheduled task at sign-in).".to_string(),
        AutolaunchMethod::RunKey => "Autolaunch is on (Run key; the scheduled task was refused).".to_string(),
        AutolaunchMethod::None => "Autolaunch is off.".to_string(),
    });
    print(match status.auto_sign_in {
        Some(true) => "Automatic sign-in: on for this account.",
        Some(false) => "Automatic sign-in: off (set it up from the launcher's settings).",
        None => "Automatic sign-in: unknown.",
    });
    Ok(())
}

fn shell(
    args: &[String],
    ctl: &mut dyn SessionControl,
    daemon: &Path,
    paths: Option<&ConfigPaths>,
    print: &mut dyn FnMut(&str),
    ask: &mut dyn FnMut(Duration) -> bool,
) -> Result<(), String> {
    let record = paths.map(rules::load_record).unwrap_or_default();
    let mut manager = SessionManager::new(daemon.to_path_buf(), record);
    if let Some(paths) = paths.cloned() {
        manager =
            manager.with_saver(Box::new(move |record| rules::save_record(&paths, record).map_err(|e| e.to_string())));
    }
    let result = match one_word(args, "on, off, status, check")? {
        "status" => {
            print(&describe(&current_shell(ctl)));
            Ok(())
        }
        "check" => {
            let items = self_check(ctl);
            print_checks(&items, print);
            if items.iter().all(|i| i.ok) {
                print("Every check passes: shell mode can be turned on.");
                Ok(())
            } else {
                Err("not every check passes yet".into())
            }
        }
        "off" => match manager.handle(ShellModeRequest::Disable.into(), ctl, 0).error {
            Some(e) => Err(e),
            None => {
                print("Shell mode is off. The desktop comes back at the next sign-in.");
                Ok(())
            }
        },
        "on" => shell_on(&mut manager, ctl, print, ask),
        other => Err(format!("unknown \"{other}\"; use one of: on, off, status, check")),
    };
    if let (Some(paths), Some(record)) = (paths, manager.take_record()) {
        rules::save_record(paths, &record).map_err(|e| format!("could not save session.json: {e}"))?;
    }
    result
}

fn shell_on(
    manager: &mut SessionManager,
    ctl: &mut dyn SessionControl,
    print: &mut dyn FnMut(&str),
    ask: &mut dyn FnMut(Duration) -> bool,
) -> Result<(), String> {
    let out = manager.handle(ShellModeRequest::Enable.into(), ctl, 0);
    if let Some(error) = out.error {
        for message in &out.messages {
            if let DaemonMessage::SelfCheck { items } = message {
                print_checks(items, print);
            }
        }
        return Err(error);
    }
    if !manager.pending() {
        print(&describe(&manager.status(ctl, 0)));
        return Ok(());
    }
    print("Shell mode starts at the next sign-in, instead of the desktop.");
    print(&format!(
        "Keep this change? Type yes and press Enter within {} seconds, or it is undone.",
        CONFIRM_WINDOW / 1_000
    ));
    if ask(Duration::from_millis(CONFIRM_WINDOW)) {
        manager.handle(ShellModeRequest::Confirm.into(), ctl, 0);
        print("Kept. At the first sign-in the launcher asks once more; without an answer the desktop comes back.");
        print("Way out at any time: Ctrl+Alt+Del, Task Manager, then launcherctl shell off.");
        Ok(())
    } else {
        let out = manager.tick(ctl, CONFIRM_WINDOW);
        if let Some(e) = out.error {
            return Err(e);
        }
        Err("no answer, so shell mode is off again".into())
    }
}

fn describe(status: &ShellModeStatus) -> String {
    match status {
        ShellModeStatus::Off => "Shell mode is off: Windows starts the desktop.".into(),
        ShellModeStatus::On { method } => {
            format!("Shell mode is on ({}): Windows starts the launcher.", method_words(*method))
        }
        ShellModeStatus::PendingConfirm { seconds_left, .. } => {
            format!("Shell mode is waiting to be kept ({seconds_left} seconds left).")
        }
    }
}

fn method_words(method: ShellMethod) -> &'static str {
    match method {
        ShellMethod::WinlogonUser => "this account's Winlogon shell value",
        ShellMethod::ShellLauncher => "Shell Launcher",
    }
}

fn print_checks(items: &[launcher_core::protocol::CheckItem], print: &mut dyn FnMut(&str)) {
    for item in items {
        print(&format!("  [{}] {}", if item.ok { "ok" } else { "needs fixing" }, item.message));
        if let Some(fix) = &item.how_to_fix {
            print(&format!("        How to fix: {fix}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::fake::session::FakeSession;

    const DAEMON: &str = r"C:\TV\launcherd.exe";

    fn args(words: &str) -> Vec<String> {
        words.split_whitespace().map(String::from).collect()
    }

    fn auto(words: &str, ctl: &mut FakeSession) -> (Result<(), String>, String) {
        let mut text = String::new();
        let r = autolaunch(&args(words), ctl, Path::new(DAEMON), &mut |l| {
            text.push_str(l);
            text.push('\n');
        });
        (r, text)
    }

    fn sh(
        words: &str,
        ctl: &mut FakeSession,
        answer: bool,
        paths: Option<&ConfigPaths>,
    ) -> (Result<(), String>, String) {
        let mut text = String::new();
        let r = shell(
            &args(words),
            ctl,
            Path::new(DAEMON),
            paths,
            &mut |l| {
                text.push_str(l);
                text.push('\n');
            },
            &mut |_| answer,
        );
        (r, text)
    }

    #[test]
    fn autolaunch_commands() {
        let mut ctl = FakeSession::default();
        let (r, text) = auto("on", &mut ctl);
        assert_eq!(r, Ok(()));
        assert!(text.contains("on (scheduled task"));
        assert!(auto("status", &mut ctl).1.contains("Automatic sign-in: off"));
        assert!(auto("off", &mut ctl).1.contains("Autolaunch is off."));
        assert!(auto("", &mut ctl).0.is_err());
        assert!(auto("maybe", &mut ctl).0.is_err());
    }

    #[test]
    fn shell_check_and_status() {
        let mut ctl = FakeSession::default();
        let (r, text) = sh("check", &mut ctl, false, None);
        assert!(r.is_err(), "autolaunch is off");
        assert!(text.contains("[needs fixing] The launcher does not start by itself yet."));
        assert!(text.contains("How to fix:"));
        ctl.enable_autolaunch(Path::new(DAEMON)).unwrap();
        assert_eq!(sh("check", &mut ctl, false, None).0, Ok(()));
        assert!(sh("status", &mut ctl, false, None).1.contains("Shell mode is off"));
    }

    #[test]
    fn shell_on_needs_a_yes_and_off_always_works() {
        let dir = std::env::temp_dir().join(format!("tvl-cli-session-{}", std::process::id()));
        let paths = ConfigPaths::new(&dir);
        let mut ctl = FakeSession::default();
        ctl.enable_autolaunch(Path::new(DAEMON)).unwrap();

        let (r, _) = sh("on", &mut ctl, false, Some(&paths));
        assert!(r.is_err());
        assert_eq!(ctl.winlogon_shell, None, "no answer: undone");

        let (r, text) = sh("on", &mut ctl, true, Some(&paths));
        assert_eq!(r, Ok(()), "{text}");
        assert!(ctl.winlogon_shell.as_deref().is_some_and(rules::is_launcher_shell));
        assert!(rules::load_record(&paths).shell_trial, "the first sign-in asks again");
        assert!(
            sh("status", &mut ctl, false, None).1.contains("Shell mode is on (this account's Winlogon shell value)")
        );

        let (r, text) = sh("off", &mut ctl, false, Some(&paths));
        assert_eq!(r, Ok(()));
        assert!(text.contains("desktop comes back"));
        assert_eq!(ctl.winlogon_shell, None);
        assert!(!rules::load_record(&paths).shell_trial);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn shell_on_refused_by_the_check_says_why() {
        let mut ctl = FakeSession::default();
        let (r, text) = sh("on", &mut ctl, true, None);
        assert!(r.unwrap_err().contains("every check passes"));
        assert!(text.contains("How to fix"));
        assert_eq!(ctl.winlogon_shell, None);
    }
}
