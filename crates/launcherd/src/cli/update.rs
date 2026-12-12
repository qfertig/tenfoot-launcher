//! `launcherctl update status | check | install | rollback | auto on|off |
//! verify <folder>` (added on slint-rebuild; the signed updater). Everything
//! but `verify` asks the running daemon, which owns the updater (rule 1).
//! `verify` checks a release folder offline before it is published:
//! the manifest's signature with the key built into this launcherctl (or
//! `--key <minisign.pub>`), then the installer's size and SHA-256.

use std::path::Path;
use std::time::{Duration, Instant};

use launcher_core::protocol::{UpdateRequest, UpdateState, UpdateStatus};

use crate::update::{MANIFEST_NAME, SIGNATURE_NAME, installer_matches, release_key, verify_manifest};

pub const HELP: &str =
    "  launcherctl update status | check | install | rollback | auto on|off | verify <folder> [--key <file>]";

/// A check gives up waiting after this long (the download keeps going).
const CHECK_WAIT: Duration = Duration::from_secs(15 * 60);

#[cfg(windows)]
fn ask(request: UpdateRequest) -> Result<(bool, Option<String>, UpdateStatus), String> {
    let response = crate::ipc::pipe::CtlClient::connect()
        .and_then(|mut c| c.request(&launcher_core::protocol::CtlRequest::Update(request)))
        .map_err(|e| e.to_string())?;
    let status = response.update.ok_or("the launcher is too old to update itself")?;
    Ok((response.ok, response.message, status))
}

#[cfg(not(windows))]
fn ask(_request: UpdateRequest) -> Result<(bool, Option<String>, UpdateStatus), String> {
    Err("the launcher is not running".into())
}

/// The state in words, for the console.
pub fn describe(state: &UpdateState) -> String {
    match state {
        UpdateState::Idle => "No check yet.".into(),
        UpdateState::Checking => "Looking for updates…".into(),
        UpdateState::UpToDate => "Tenfoot is up to date.".into(),
        UpdateState::Downloading { version, percent } => format!("Downloading version {version}: {percent} %"),
        UpdateState::Ready { version } => {
            format!("Version {version} is downloaded and checked. Install it with: launcherctl update install")
        }
        UpdateState::Waiting { version } => format!("Version {version} installs when Tenfoot is back at home."),
        UpdateState::Installing { version } => format!("Installing version {version}; Tenfoot restarts."),
        UpdateState::RollingBack { version } => format!("Going back to version {version}; Tenfoot restarts."),
        UpdateState::Failed { message } => message.clone(),
    }
}

fn answer(request: UpdateRequest) -> Result<(), String> {
    let (ok, message, status) = ask(request)?;
    if !ok {
        return Err(message.unwrap_or_else(|| describe(&status.state)));
    }
    println!("{}", message.unwrap_or_else(|| describe(&status.state)));
    Ok(())
}

pub fn run(args: &[String]) -> Result<(), String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["status"] => {
            let (_, _, status) = ask(UpdateRequest::Status)?;
            println!("{}", serde_json::to_string_pretty(&status).map_err(|e| e.to_string())?);
            eprintln!("{}", describe(&status.state));
            Ok(())
        }
        ["check"] => check(),
        ["install"] => answer(UpdateRequest::Install),
        ["rollback"] => answer(UpdateRequest::Rollback),
        ["auto", "on"] => answer(UpdateRequest::Settings { automatic: true }),
        ["auto", "off"] => answer(UpdateRequest::Settings { automatic: false }),
        ["verify", folder] => verify(Path::new(folder), None),
        ["verify", folder, "--key", key] => verify(Path::new(folder), Some(Path::new(key))),
        _ => Err(format!("say what to do.\n{HELP}")),
    }
}

/// Starts a check and follows it until it is over.
fn check() -> Result<(), String> {
    let (ok, message, _) = ask(UpdateRequest::Check)?;
    if !ok {
        return Err(message.unwrap_or_else(|| "the check did not start".into()));
    }
    let started = Instant::now();
    let mut last = String::new();
    loop {
        let (_, _, status) = ask(UpdateRequest::Status)?;
        let line = describe(&status.state);
        if line != last {
            println!("{line}");
            last = line;
        }
        match after(status.state, started.elapsed()) {
            Some(result) => return result,
            None => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

/// What a check's state means after `waited`: `None` while it is still
/// running, the command's result once it is over (or waited out).
fn after(state: UpdateState, waited: Duration) -> Option<Result<(), String>> {
    match state {
        UpdateState::Checking | UpdateState::Downloading { .. } if waited < CHECK_WAIT => None,
        UpdateState::Checking | UpdateState::Downloading { .. } => Some(Err(format!(
            "still downloading after {} minutes; see `launcherctl update status` later",
            CHECK_WAIT.as_secs() / 60
        ))),
        UpdateState::Failed { message } => Some(Err(message)),
        _ => Some(Ok(())),
    }
}

/// Checks a release folder (manifest, signature, installer) offline.
fn verify(folder: &Path, key_file: Option<&Path>) -> Result<(), String> {
    let key = match key_file {
        Some(path) => std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?,
        None => release_key()
            .ok_or("this launcherctl has no release key built in; give one with --key <minisign.pub>")?
            .to_owned(),
    };
    let read = |name: &str| std::fs::read(folder.join(name)).map_err(|e| format!("{name}: {e}"));
    let manifest_bytes = read(MANIFEST_NAME)?;
    let signature = String::from_utf8(read(SIGNATURE_NAME)?).map_err(|_| format!("{SIGNATURE_NAME} is not text"))?;
    let manifest = verify_manifest(&manifest_bytes, &signature, &key).map_err(|e| format!("{e:?}: {}", e.message()))?;
    println!("Signature: good. Version {}, {} ({} bytes).", manifest.version, manifest.file, manifest.size);
    let installer = folder.join(&manifest.file);
    if !installer_matches(&installer, &manifest) {
        return Err(format!("{} is missing or its size or SHA-256 is not the manifest's", installer.display()));
    }
    println!("Installer: size and SHA-256 match. Ready to publish as release v{}.", manifest.version);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_that_is_still_going_after_the_wait_is_not_a_success() {
        let downloading = || UpdateState::Downloading { version: "0.2.0".into(), percent: 40 };
        assert_eq!(after(downloading(), Duration::from_secs(60)), None);
        assert!(after(downloading(), CHECK_WAIT).is_some_and(|r| r.is_err()));
        assert!(after(UpdateState::Checking, CHECK_WAIT).is_some_and(|r| r.is_err()));
        assert_eq!(after(UpdateState::UpToDate, Duration::ZERO), Some(Ok(())));
        assert_eq!(after(UpdateState::Failed { message: "no".into() }, Duration::ZERO), Some(Err("no".into())));
    }

    #[test]
    fn bad_words_are_refused_with_the_help() {
        assert!(run(&[]).unwrap_err().contains("launcherctl update"));
        assert!(run(&["auto".into(), "maybe".into()]).is_err());
    }

    #[test]
    fn verify_says_what_is_wrong() {
        let dir = std::env::temp_dir().join(format!("tvl-ctl-verify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("key.pub");
        std::fs::write(&key, "untrusted comment: x\nRWQ\n").unwrap();
        let err = verify(&dir, Some(&key)).unwrap_err();
        assert!(err.contains(MANIFEST_NAME), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
