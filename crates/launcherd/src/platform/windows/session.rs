//! `SessionControl` for Windows: the "at log on" scheduled task, the HKCU Run
//! key, the per-user Winlogon `Shell` value, Shell Launcher where the edition
//! has it, and the system facts for the self-check. Autolaunch-and-shell agent.
//!
//! - Autolaunch: `schtasks /Create /XML` with a logon trigger for this account,
//!   restart on failure, hidden, no time limit. Refused (e.g. by policy) → the
//!   HKCU Run key. The Run key is read by Explorer, so in shell mode it is the
//!   shell value itself that starts `launcherd`.
//! - Automatic sign-in: opens `netplwiz` (Windows asks for an administrator),
//!   or the sign-in settings page if that fails. No password is ever stored here.
//! - Shell Launcher: through `scripts/session/shell-launcher.ps1` (embedded),
//!   which needs administrator rights; without them `session.rs` falls back to
//!   the Winlogon value.
//!
//! Every external program runs with `CREATE_NO_WINDOW`, so nothing flashes on
//! the TV. Unsafe code only in this file's Win32 calls, each with a `SAFETY`
//! comment (CLAUDE.md rule 9).
#![allow(unsafe_code)]

use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::Mutex;

use launcher_core::protocol::{AutolaunchMethod, AutolaunchStatus, ShellMethod};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::NetworkManagement::NetManagement::{
    LOCALGROUP_MEMBERS_INFO_2, MAX_PREFERRED_LENGTH, NERR_Success, NetApiBufferFree, NetLocalGroupGetMembers,
    NetUserGetInfo, UF_ACCOUNTDISABLE, USER_INFO_1,
};
use windows_sys::Win32::Security::{
    CheckTokenMembership, CreateWellKnownSid, EqualSid, GetTokenInformation, LookupAccountSidW, PSID,
    SECURITY_MAX_SID_SIZE, SidTypeUser, TOKEN_QUERY, TOKEN_USER, TokenElevationType, TokenElevationTypeDefault,
    TokenUser, WinBuiltinAdministratorsSid,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
    RegSetKeyValueW,
};
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::platform::{SessionControl, SystemFacts};

const WINLOGON_USER: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
const WINLOGON_MACHINE: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "TV Launcher";
const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const SHELL_LAUNCHER_SCRIPT: &str = include_str!("../../../../../scripts/session/shell-launcher.ps1");

pub struct WindowsSession {
    user: String,
    domain: String,
    /// The Shell Launcher value from the last `get`, `set` or `remove`. Asking
    /// Windows means starting PowerShell, which takes 6–7 s on a Dell Wyse 5020:
    /// the run loop must never wait for that more than once (it blocked the
    /// heartbeat and the daemon restarted a healthy screen over and over).
    shell_launcher: Mutex<Option<Result<Option<String>, String>>>,
}

impl Default for WindowsSession {
    fn default() -> Self {
        WindowsSession {
            user: std::env::var("USERNAME").unwrap_or_default(),
            domain: std::env::var("USERDOMAIN").unwrap_or_default(),
            shell_launcher: Mutex::new(None),
        }
    }
}

impl WindowsSession {
    fn task_name(&self) -> String {
        format!("TV Launcher ({})", self.user)
    }

    fn account(&self) -> String {
        if self.domain.is_empty() { self.user.clone() } else { format!(r"{}\{}", self.domain, self.user) }
    }

    fn task_exists(&self) -> bool {
        run_hidden("schtasks.exe", &["/Query", "/TN", &self.task_name()]).is_ok_and(|o| o.status.success())
    }

    fn create_task(&self, daemon: &Path) -> Result<(), String> {
        let xml = task_xml(&self.account(), daemon);
        let file = std::env::temp_dir().join(format!("tv-launcher-task-{}.xml", std::process::id()));
        // Task Scheduler reads UTF-16 with a byte-order mark.
        let bytes: Vec<u8> = std::iter::once(0xFEFF).chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        std::fs::write(&file, bytes).map_err(|e| format!("could not write the task file: {e}"))?;
        let file_arg = file.to_string_lossy().into_owned();
        let result = run_hidden("schtasks.exe", &["/Create", "/TN", &self.task_name(), "/XML", &file_arg, "/F"]);
        let _ = std::fs::remove_file(&file);
        let output = result?;
        if output.status.success() { Ok(()) } else { Err(program_error("schtasks", &output)) }
    }

    fn auto_sign_in(&self) -> Option<bool> {
        let auto = reg_get(HKEY_LOCAL_MACHINE, WINLOGON_MACHINE, "AutoAdminLogon").ok()?;
        let user = reg_get(HKEY_LOCAL_MACHINE, WINLOGON_MACHINE, "DefaultUserName").ok()?;
        Some(auto.as_deref() == Some("1") && user.is_some_and(|u| u.eq_ignore_ascii_case(&self.user)))
    }
}

impl SessionControl for WindowsSession {
    fn autolaunch(&self) -> AutolaunchStatus {
        let method = if self.task_exists() {
            AutolaunchMethod::ScheduledTask
        } else if matches!(reg_get(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE), Ok(Some(_))) {
            AutolaunchMethod::RunKey
        } else {
            AutolaunchMethod::None
        };
        AutolaunchStatus { enabled: method != AutolaunchMethod::None, method, auto_sign_in: self.auto_sign_in() }
    }

    fn enable_autolaunch(&mut self, daemon: &Path) -> Result<AutolaunchMethod, String> {
        if !daemon.is_file() {
            return Err(format!("{} was not found", daemon.display()));
        }
        match self.create_task(daemon) {
            Ok(()) => {
                // One way only, so the launcher never starts twice.
                reg_delete(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE)?;
                Ok(AutolaunchMethod::ScheduledTask)
            }
            Err(task_error) => {
                reg_set(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, &format!("\"{}\"", daemon.display()))
                    .map_err(|e| format!("{task_error}; the Run key fallback failed too: {e}"))?;
                Ok(AutolaunchMethod::RunKey)
            }
        }
    }

    fn disable_autolaunch(&mut self) -> Result<(), String> {
        if self.task_exists() {
            let output = run_hidden("schtasks.exe", &["/Delete", "/TN", &self.task_name(), "/F"])?;
            if !output.status.success() {
                return Err(program_error("schtasks", &output));
            }
        }
        reg_delete(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE)
    }

    fn open_sign_in_settings(&mut self) -> Result<(), String> {
        // Windows asks for an administrator here, which may take a while: the
        // daemon must not wait for it.
        std::thread::Builder::new()
            .name("sign-in-settings".into())
            .spawn(|| {
                if !shell_open("netplwiz.exe") {
                    shell_open("ms-settings:signinoptions");
                }
            })
            .map(|_| ())
            .map_err(|e| format!("could not open the sign-in settings: {e}"))
    }

    fn facts(&self) -> SystemFacts {
        let accounts = accounts();
        let mut shell_methods = vec![ShellMethod::WinlogonUser];
        if shell_launcher_available() {
            shell_methods.push(ShellMethod::ShellLauncher);
        }
        SystemFacts {
            admin_account_exists: accounts.other_admin,
            tv_account_is_standard: !accounts.me_admin,
            shell_methods,
        }
    }

    fn shell(&self, method: ShellMethod) -> Result<Option<String>, String> {
        match method {
            ShellMethod::WinlogonUser => reg_get(HKEY_CURRENT_USER, WINLOGON_USER, "Shell"),
            ShellMethod::ShellLauncher if !shell_launcher_available() => Ok(None),
            ShellMethod::ShellLauncher => {
                let mut cached = self.shell_launcher.lock().unwrap_or_else(|e| e.into_inner());
                cached
                    .get_or_insert_with(|| run_shell_launcher("get", "").map(|v| Some(v).filter(|v| !v.is_empty())))
                    .clone()
            }
        }
    }

    fn set_shell(&mut self, method: ShellMethod, command: Option<&str>) -> Result<(), String> {
        let result = match (method, command) {
            (ShellMethod::WinlogonUser, Some(c)) => reg_set(HKEY_CURRENT_USER, WINLOGON_USER, "Shell", c),
            (ShellMethod::WinlogonUser, None) => reg_delete(HKEY_CURRENT_USER, WINLOGON_USER, "Shell"),
            (ShellMethod::ShellLauncher, _) if !shell_launcher_available() => {
                Err("this Windows edition does not have Shell Launcher".into())
            }
            (ShellMethod::ShellLauncher, Some(c)) => run_shell_launcher("set", c).map(|_| ()),
            (ShellMethod::ShellLauncher, None) => run_shell_launcher("remove", "").map(|_| ()),
        };
        if method == ShellMethod::ShellLauncher {
            // A change that worked is the new value; after a refusal, Windows is asked again.
            let known = result.as_ref().ok().map(|()| Ok(command.map(str::to_owned)));
            *self.shell_launcher.get_mut().unwrap_or_else(|e| e.into_inner()) = known;
        }
        result
    }
}

/// True when an `explorer.exe` runs (the desktop is up); false in shell mode.
pub fn explorer_running() -> bool {
    // SAFETY: the snapshot handle is closed at the end; PROCESSENTRY32W is plain
    // data with dwSize set as the API requires.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            // Unknown: assume the desktop is there, so no sign-in trial starts by mistake.
            return true;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut more = Process32FirstW(snap, &mut entry) != 0;
        while more && !found {
            found = from_wide(&entry.szExeFile).eq_ignore_ascii_case("explorer.exe");
            more = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        found
    }
}

/// Puts the desktop on the screen after a sign-in trial ran out.
pub fn start_explorer() -> Result<(), String> {
    let windir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    let program = Path::new(&windir).join("explorer.exe");
    Command::new(&program).spawn().map(drop).map_err(|e| format!("{}: {e}", program.display()))
}

fn run_hidden(program: &str, args: &[&str]) -> Result<Output, String> {
    Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("could not run {program}: {e}"))
}

fn program_error(name: &str, output: &Output) -> String {
    let text = String::from_utf8_lossy(if output.stderr.is_empty() { &output.stdout } else { &output.stderr });
    format!("{name} failed: {}", text.trim())
}

/// The scheduled task: at log on of this account, hidden, no time limit,
/// restarted up to three times a minute apart, normal priority (the default 7
/// would slow the launcher down).
fn task_xml(account: &str, daemon: &Path) -> String {
    let account = xml_escape(account);
    let command = xml_escape(&daemon.display().to_string());
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Starts the TV launcher when this account signs in.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{account}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{account}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <Enabled>true</Enabled>
    <Hidden>true</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
    <RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure>
  </Settings>
  <Actions Context="Author"><Exec><Command>{command}</Command></Exec></Actions>
</Task>
"#
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Shell Launcher exists on Enterprise, Education and IoT editions only.
fn shell_launcher_available() -> bool {
    let host = std::env::var_os("WINDIR")
        .is_some_and(|w| Path::new(&w).join("System32").join("CustomShellHost.exe").is_file());
    host && reg_get(HKEY_LOCAL_MACHINE, CURRENT_VERSION, "EditionID")
        .ok()
        .flatten()
        .is_some_and(|e| edition_has_shell_launcher(&e))
}

fn edition_has_shell_launcher(edition: &str) -> bool {
    let e = edition.to_ascii_lowercase();
    ["enterprise", "education", "iot"].iter().any(|k| e.contains(k))
}

fn run_shell_launcher(action: &str, shell: &str) -> Result<String, String> {
    let command =
        format!("& {{\n{SHELL_LAUNCHER_SCRIPT}\n}} -Action '{action}' -Shell '{}'", shell.replace('\'', "''"));
    let utf16: Vec<u8> = command.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let output = run_hidden(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &base64(&utf16)],
    )?;
    parse_helper_output(&String::from_utf8_lossy(&output.stdout))
}

/// The helper's answer line: `SHELL=<value>`, `OK` or `ERROR=<why>`.
fn parse_helper_output(stdout: &str) -> Result<String, String> {
    let line = stdout
        .lines()
        .map(str::trim)
        .rfind(|l| l.starts_with("SHELL=") || l.starts_with("ERROR=") || *l == "OK")
        .unwrap_or("");
    if let Some(value) = line.strip_prefix("SHELL=") {
        Ok(value.to_string())
    } else if line == "OK" {
        Ok(String::new())
    } else {
        let why = line.strip_prefix("ERROR=").unwrap_or(line);
        Err(format!("Shell Launcher: {}", if why.is_empty() { "no answer from PowerShell" } else { why }))
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// A string value; `Ok(None)` when the key or value does not exist.
fn reg_get(root: HKEY, key: &str, name: &str) -> Result<Option<String>, String> {
    let (key_w, name_w) = (wide(key), wide(name));
    let mut size = 0u32;
    // SAFETY: the first call asks for the size in bytes only; the second fills
    // a buffer of at least that size. Both strings are NUL-terminated.
    unsafe {
        let status = RegGetValueW(
            root,
            key_w.as_ptr(),
            name_w.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        );
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != 0 {
            return Err(format!(r"could not read {key}\{name} (error {status})"));
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut size = (buf.len() * 2) as u32;
        let status = RegGetValueW(
            root,
            key_w.as_ptr(),
            name_w.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        );
        match status {
            0 => Ok(Some(from_wide(&buf))),
            ERROR_FILE_NOT_FOUND => Ok(None),
            e => Err(format!(r"could not read {key}\{name} (error {e})")),
        }
    }
}

fn reg_set(root: HKEY, key: &str, name: &str, value: &str) -> Result<(), String> {
    let (key_w, name_w, value_w) = (wide(key), wide(name), wide(value));
    // SAFETY: NUL-terminated strings; the data length in bytes includes the NUL.
    let status = unsafe {
        RegSetKeyValueW(
            root,
            key_w.as_ptr(),
            name_w.as_ptr(),
            REG_SZ,
            value_w.as_ptr().cast(),
            (value_w.len() * 2) as u32,
        )
    };
    if status == 0 { Ok(()) } else { Err(format!(r"could not write {key}\{name} (error {status})")) }
}

/// Deleting a value that is not there is fine.
fn reg_delete(root: HKEY, key: &str, name: &str) -> Result<(), String> {
    let (key_w, name_w) = (wide(key), wide(name));
    // SAFETY: NUL-terminated strings.
    let status = unsafe { RegDeleteKeyValueW(root, key_w.as_ptr(), name_w.as_ptr()) };
    if status == 0 || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!(r"could not remove {key}\{name} (error {status})"))
    }
}

fn shell_open(target: &str) -> bool {
    let (verb, file) = (wide("open"), wide(target));
    // SAFETY: NUL-terminated strings; no window owner, parameters or directory.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute reports success with a value above 32.
    result as usize > 32
}

struct Accounts {
    /// This account has administrator rights (elevated, split token, or member).
    me_admin: bool,
    /// Another enabled account in the Administrators group.
    other_admin: bool,
}

fn accounts() -> Accounts {
    let mut admins_sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut sid_size = SECURITY_MAX_SID_SIZE;
    // SAFETY: the buffer has room for any SID, as SECURITY_MAX_SID_SIZE promises.
    let made = unsafe {
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            std::ptr::null_mut(),
            admins_sid.as_mut_ptr().cast(),
            &mut sid_size,
        )
    };
    if made == 0 {
        return Accounts { me_admin: false, other_admin: false };
    }
    let admins: PSID = admins_sid.as_mut_ptr().cast();
    let me = current_user();
    let me_admin = me.as_ref().is_some_and(|m| m.elevation_type != TokenElevationTypeDefault) || {
        let mut member = 0;
        // SAFETY: a null token means this thread's own token; `admins` is a valid SID.
        unsafe { CheckTokenMembership(std::ptr::null_mut(), admins, &mut member) != 0 && member != 0 }
    };
    let other_admin = group_name(admins).is_some_and(|group| other_enabled_admin(&group, me.as_ref()));
    Accounts { me_admin, other_admin }
}

struct CurrentUser {
    /// TOKEN_USER and the SID it points into, kept together.
    token_user: Vec<u64>,
    elevation_type: i32,
}

impl CurrentUser {
    fn sid(&self) -> PSID {
        // SAFETY: the buffer was filled by GetTokenInformation(TokenUser).
        unsafe { (*(self.token_user.as_ptr() as *const TOKEN_USER)).User.Sid }
    }
}

fn current_user() -> Option<CurrentUser> {
    // SAFETY: the token handle is closed below; buffers are sized from the
    // first call's answer and aligned for TOKEN_USER by using u64 elements.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut needed = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        let mut token_user = vec![0u64; (needed as usize).div_ceil(8)];
        let got_user = GetTokenInformation(
            token,
            TokenUser,
            token_user.as_mut_ptr().cast(),
            (token_user.len() * 8) as u32,
            &mut needed,
        );
        let mut elevation_type = TokenElevationTypeDefault;
        GetTokenInformation(
            token,
            TokenElevationType,
            (&mut elevation_type as *mut i32).cast(),
            size_of::<i32>() as u32,
            &mut needed,
        );
        CloseHandle(token);
        (got_user != 0).then_some(CurrentUser { token_user, elevation_type })
    }
}

/// The Administrators group's name in this Windows' language.
fn group_name(sid: PSID) -> Option<Vec<u16>> {
    let mut name = vec![0u16; 256];
    let mut domain = vec![0u16; 256];
    let (mut name_len, mut domain_len, mut kind) = (256u32, 256u32, 0);
    // SAFETY: both buffers have the lengths passed in characters.
    let ok = unsafe {
        LookupAccountSidW(
            std::ptr::null(),
            sid,
            name.as_mut_ptr(),
            &mut name_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        )
    };
    (ok != 0).then(|| {
        name.truncate(name_len as usize);
        name.push(0);
        name
    })
}

fn other_enabled_admin(group: &[u16], me: Option<&CurrentUser>) -> bool {
    let mut buffer: *mut u8 = std::ptr::null_mut();
    let (mut read, mut total) = (0u32, 0u32);
    // SAFETY: NetLocalGroupGetMembers allocates `buffer` with `read` entries of
    // LOCALGROUP_MEMBERS_INFO_2 (level 2); it is freed with NetApiBufferFree.
    unsafe {
        let status = NetLocalGroupGetMembers(
            std::ptr::null(),
            group.as_ptr(),
            2,
            &mut buffer,
            MAX_PREFERRED_LENGTH,
            &mut read,
            &mut total,
            std::ptr::null_mut(),
        );
        if status != NERR_Success || buffer.is_null() {
            return false;
        }
        let members = std::slice::from_raw_parts(buffer as *const LOCALGROUP_MEMBERS_INFO_2, read as usize);
        let found = members.iter().any(|m| {
            m.lgrmi2_sidusage == SidTypeUser
                && !me.is_some_and(|me| EqualSid(m.lgrmi2_sid, me.sid()) != 0)
                && user_enabled(m.lgrmi2_domainandname)
        });
        NetApiBufferFree(buffer.cast());
        found
    }
}

/// Local accounts must be enabled (the built-in Administrator usually is not);
/// an account Windows cannot look up locally counts as present.
///
/// # Safety
/// `domain_and_name` is a NUL-terminated string from NetLocalGroupGetMembers.
unsafe fn user_enabled(domain_and_name: *const u16) -> bool {
    // SAFETY: the caller passes a valid NUL-terminated string.
    let full = unsafe {
        let len = (0..).take_while(|&i| *domain_and_name.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(domain_and_name, len))
    };
    let name = wide(full.rsplit('\\').next().unwrap_or(&full));
    let mut info: *mut u8 = std::ptr::null_mut();
    // SAFETY: level 1 returns a USER_INFO_1, freed with NetApiBufferFree.
    unsafe {
        if NetUserGetInfo(std::ptr::null(), name.as_ptr(), 1, &mut info) != NERR_Success || info.is_null() {
            return true;
        }
        let enabled = (*(info as *const USER_INFO_1)).usri1_flags & UF_ACCOUNTDISABLE == 0;
        NetApiBufferFree(info.cast());
        enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_xml_is_escaped_and_complete() {
        let xml = task_xml(r"WYSE\TV & Co", Path::new(r"C:\Program Files\TV <1>\launcherd.exe"));
        assert!(xml.contains(r"<UserId>WYSE\TV &amp; Co</UserId>"));
        assert!(xml.contains(r"<Command>C:\Program Files\TV &lt;1&gt;\launcherd.exe</Command>"));
        for needed in ["<LogonTrigger>", "<Hidden>true</Hidden>", "<ExecutionTimeLimit>PT0S", "<RestartOnFailure>"] {
            assert!(xml.contains(needed), "{needed}");
        }
    }

    #[test]
    fn editions_with_shell_launcher() {
        for e in ["Enterprise", "EnterpriseS", "IoTEnterpriseS", "Education"] {
            assert!(edition_has_shell_launcher(e), "{e}");
        }
        for e in ["Core", "Professional", ""] {
            assert!(!edition_has_shell_launcher(e), "{e}");
        }
    }

    #[test]
    fn helper_output() {
        assert_eq!(parse_helper_output("noise\r\nSHELL=\"C:\\a.exe\" --shell\r\n"), Ok("\"C:\\a.exe\" --shell".into()));
        assert_eq!(parse_helper_output("OK\n\n"), Ok(String::new()));
        assert_eq!(parse_helper_output("#< CLIXML\nERROR=Not found\n<Objs/>"), Err("Shell Launcher: Not found".into()));
        assert_eq!(parse_helper_output("ERROR=Access denied"), Err("Shell Launcher: Access denied".into()));
        assert!(parse_helper_output("").is_err());
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    /// Reads only: the facts and status of this computer, without changing anything.
    #[test]
    fn reading_this_computer_changes_nothing() {
        let s = WindowsSession::default();
        let facts = s.facts();
        assert!(facts.shell_methods.contains(&ShellMethod::WinlogonUser));
        assert!(s.shell(ShellMethod::WinlogonUser).is_ok());
        assert!(explorer_running(), "this laptop has its desktop");
        assert!(reg_get(HKEY_CURRENT_USER, r"Software\TV Launcher Test\Missing", "Nothing").unwrap().is_none());
    }
}
