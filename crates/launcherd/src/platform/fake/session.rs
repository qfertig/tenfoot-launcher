//! A fake session: autolaunch entries, the shell value and system facts.

use std::path::Path;

use launcher_core::protocol::{AutolaunchMethod, AutolaunchStatus, ShellMethod};

use crate::platform::{SessionControl, SystemFacts};

#[derive(Clone, Debug)]
pub struct FakeSession {
    pub task_allowed: bool,
    pub autolaunch: AutolaunchStatus,
    pub facts: SystemFacts,
    pub winlogon_shell: Option<String>,
    pub shell_launcher: Option<String>,
    /// Shell Launcher refuses changes (no administrator rights).
    pub shell_launcher_denied: bool,
    pub opened_sign_in_settings: u32,
}

impl Default for FakeSession {
    fn default() -> Self {
        FakeSession {
            task_allowed: true,
            autolaunch: AutolaunchStatus { enabled: false, method: AutolaunchMethod::None, auto_sign_in: Some(false) },
            facts: SystemFacts {
                admin_account_exists: true,
                tv_account_is_standard: true,
                shell_methods: vec![ShellMethod::WinlogonUser],
            },
            winlogon_shell: None,
            shell_launcher: None,
            shell_launcher_denied: false,
            opened_sign_in_settings: 0,
        }
    }
}

impl SessionControl for FakeSession {
    fn autolaunch(&self) -> AutolaunchStatus {
        self.autolaunch.clone()
    }

    fn enable_autolaunch(&mut self, _daemon: &Path) -> Result<AutolaunchMethod, String> {
        let method = if self.task_allowed { AutolaunchMethod::ScheduledTask } else { AutolaunchMethod::RunKey };
        self.autolaunch.enabled = true;
        self.autolaunch.method = method;
        Ok(method)
    }

    fn disable_autolaunch(&mut self) -> Result<(), String> {
        self.autolaunch.enabled = false;
        self.autolaunch.method = AutolaunchMethod::None;
        Ok(())
    }

    fn open_sign_in_settings(&mut self) -> Result<(), String> {
        self.opened_sign_in_settings += 1;
        Ok(())
    }

    fn facts(&self) -> SystemFacts {
        self.facts.clone()
    }

    fn shell(&self, method: ShellMethod) -> Result<Option<String>, String> {
        Ok(match method {
            ShellMethod::WinlogonUser => self.winlogon_shell.clone(),
            ShellMethod::ShellLauncher => self.shell_launcher.clone(),
        })
    }

    fn set_shell(&mut self, method: ShellMethod, command: Option<&str>) -> Result<(), String> {
        if !self.facts.shell_methods.contains(&method) {
            return Err("this Windows edition does not have that shell method".into());
        }
        if method == ShellMethod::ShellLauncher && self.shell_launcher_denied {
            return Err("Shell Launcher needs administrator rights".into());
        }
        let slot = match method {
            ShellMethod::WinlogonUser => &mut self.winlogon_shell,
            ShellMethod::ShellLauncher => &mut self.shell_launcher,
        };
        *slot = command.map(str::to_string);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autolaunch_falls_back_to_run_key() {
        let mut s = FakeSession { task_allowed: false, ..FakeSession::default() };
        assert_eq!(s.enable_autolaunch(Path::new("launcherd.exe")), Ok(AutolaunchMethod::RunKey));
        assert!(s.autolaunch().enabled);
    }

    #[test]
    fn shell_launcher_needs_the_edition() {
        let mut s = FakeSession::default();
        assert!(s.set_shell(ShellMethod::ShellLauncher, Some("x")).is_err());
        s.set_shell(ShellMethod::WinlogonUser, Some("launcherd.exe")).unwrap();
        assert_eq!(s.shell(ShellMethod::WinlogonUser), Ok(Some("launcherd.exe".into())));
        s.set_shell(ShellMethod::WinlogonUser, None).unwrap();
        assert_eq!(s.shell(ShellMethod::WinlogonUser), Ok(None));
    }
}
