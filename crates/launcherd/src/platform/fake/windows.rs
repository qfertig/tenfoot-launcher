//! A fake desktop: windows, a foreground window, and app process trees.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::platform::{AppProcesses, FullscreenControl, Rect, WindowSystem};
use crate::watchdog::{Window, WindowId};

/// One fake window with what the fullscreen rules need.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeWindow {
    pub window: Window,
    pub rect: Rect,
    pub visible: bool,
    pub minimized: bool,
    pub fullscreen: bool,
    /// The window refuses to come to the front (foreground rules).
    pub refuses_raise: bool,
    /// The window puts its own frame back at once (some Electron apps): the
    /// borderless style does not stick, but F11 works.
    pub rejects_borderless: bool,
}

/// Every call the daemon made, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    Raise(WindowId),
    Minimize(WindowId),
    Close(WindowId),
    SetVisible(WindowId, bool),
    Borderless(WindowId),
    Maximise(WindowId),
    F11(WindowId),
    Taskbar(bool),
    Spawn(String),
    Kill(String),
}

#[derive(Clone, Debug, Default)]
pub struct FakeDesktop {
    /// Front to back.
    pub windows: Vec<FakeWindow>,
    pub foreground: Option<WindowId>,
    pub monitor: Rect,
    /// App ID to the process IDs in its tree.
    pub trees: BTreeMap<String, BTreeSet<u32>>,
    pub exit_codes: BTreeMap<String, i32>,
    pub calls: Vec<Call>,
    /// Every successful spawn: app, program and arguments.
    pub spawned: Vec<Spawned>,
    /// How often `running()` was asked (each look may cost a process snapshot).
    pub running_looks: std::cell::Cell<u32>,
    next_pid: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spawned {
    pub app: String,
    pub program: std::path::PathBuf,
    pub args: Vec<String>,
    pub pid: u32,
}

impl FakeDesktop {
    pub fn new() -> FakeDesktop {
        FakeDesktop {
            monitor: Rect { left: 0, top: 0, width: 1920, height: 1080 },
            next_pid: 1_000,
            ..FakeDesktop::default()
        }
    }

    /// Adds a window in front and gives it the focus.
    pub fn open(&mut self, id: WindowId, pid: u32, process: &str) -> &mut FakeWindow {
        self.windows.insert(
            0,
            FakeWindow {
                window: Window { id, pid, process: process.into(), title: format!("{process} window {id}") },
                rect: Rect { left: 100, top: 100, width: 800, height: 600 },
                visible: true,
                minimized: false,
                fullscreen: false,
                refuses_raise: false,
                rejects_borderless: false,
            },
        );
        self.foreground = Some(id);
        &mut self.windows[0]
    }

    pub fn window_mut(&mut self, id: WindowId) -> Option<&mut FakeWindow> {
        self.windows.iter_mut().find(|w| w.window.id == id)
    }

    /// Adds a window of the given size in front and gives it the focus.
    pub fn open_sized(&mut self, id: WindowId, pid: u32, process: &str, width: i32, height: i32) -> &mut FakeWindow {
        let w = self.open(id, pid, process);
        w.rect = Rect { left: 40, top: 40, width, height };
        w
    }

    /// Adds a window behind the front one (it does not take the focus).
    pub fn open_behind(&mut self, id: WindowId, pid: u32, process: &str, width: i32, height: i32) -> &mut FakeWindow {
        let foreground = self.foreground;
        self.open_sized(id, pid, process, width, height);
        self.foreground = foreground;
        let w = self.windows.remove(0);
        let at = self.windows.len().min(1);
        self.windows.insert(at, w);
        &mut self.windows[at]
    }

    /// The process `pid` of `app` ends on its own; its windows close.
    pub fn end_process(&mut self, app: &str, pid: u32) {
        if let Some(tree) = self.trees.get_mut(app) {
            tree.remove(&pid);
        }
        self.windows.retain(|w| w.window.pid != pid);
        if self.foreground.is_some_and(|f| !self.windows.iter().any(|w| w.window.id == f)) {
            self.foreground = None;
        }
        let main = self.spawned.iter().rev().find(|s| s.app == app).map(|s| s.pid);
        if main == Some(pid) {
            self.exit_codes.insert(app.into(), 0);
        }
    }

    /// The app's tree ends (all processes gone, windows closed).
    pub fn end_tree(&mut self, app: &str, code: i32) {
        if let Some(pids) = self.trees.remove(app) {
            self.windows.retain(|w| !pids.contains(&w.window.pid));
            if self.foreground.is_some_and(|f| !self.windows.iter().any(|w| w.window.id == f)) {
                self.foreground = None;
            }
        }
        self.exit_codes.insert(app.into(), code);
    }
}

impl WindowSystem for FakeDesktop {
    fn windows(&self) -> Vec<Window> {
        self.windows.iter().filter(|w| w.visible).map(|w| w.window.clone()).collect()
    }

    fn foreground(&self) -> Option<WindowId> {
        self.foreground
    }

    fn raise(&mut self, id: WindowId) -> bool {
        self.calls.push(Call::Raise(id));
        let ok = self.window_mut(id).is_some_and(|w| {
            w.minimized = false;
            !w.refuses_raise
        });
        if ok {
            self.foreground = Some(id);
        }
        ok
    }

    fn minimize(&mut self, id: WindowId) {
        self.calls.push(Call::Minimize(id));
        if let Some(w) = self.window_mut(id) {
            w.minimized = true;
        }
        if self.foreground == Some(id) {
            self.foreground = self.windows.iter().find(|w| w.visible && !w.minimized).map(|w| w.window.id);
        }
    }

    fn close(&mut self, id: WindowId) {
        self.calls.push(Call::Close(id));
        self.windows.retain(|w| w.window.id != id);
        if self.foreground == Some(id) {
            self.foreground = self.windows.first().map(|w| w.window.id);
        }
    }

    fn set_visible(&mut self, id: WindowId, visible: bool) {
        self.calls.push(Call::SetVisible(id, visible));
        if let Some(w) = self.window_mut(id) {
            w.visible = visible;
        }
    }
}

impl FullscreenControl for FakeDesktop {
    fn tv_monitor(&self) -> Rect {
        self.monitor
    }

    fn window_rect(&self, id: WindowId) -> Option<Rect> {
        self.windows.iter().find(|w| w.window.id == id).map(|w| w.rect)
    }

    fn is_fullscreen(&self, id: WindowId) -> bool {
        self.windows.iter().any(|w| w.window.id == id && w.fullscreen && w.rect == self.monitor)
    }

    fn make_borderless_fullscreen(&mut self, id: WindowId, monitor: Rect) -> Result<(), String> {
        self.calls.push(Call::Borderless(id));
        let w = self.window_mut(id).ok_or("no such window")?;
        if !w.rejects_borderless {
            w.rect = monitor;
            w.fullscreen = true;
        }
        Ok(())
    }

    fn maximise(&mut self, id: WindowId) -> Result<(), String> {
        self.calls.push(Call::Maximise(id));
        let monitor = self.monitor;
        let w = self.window_mut(id).ok_or("no such window")?;
        w.rect = monitor;
        Ok(())
    }

    fn send_f11(&mut self, id: WindowId) -> Result<(), String> {
        self.calls.push(Call::F11(id));
        let monitor = self.monitor;
        let w = self.window_mut(id).ok_or("no such window")?;
        w.rect = monitor;
        w.fullscreen = true;
        Ok(())
    }

    fn set_taskbar_hidden(&mut self, hidden: bool) {
        self.calls.push(Call::Taskbar(hidden));
    }
}

impl AppProcesses for FakeDesktop {
    fn spawn(
        &mut self,
        app: &str,
        program: &Path,
        args: &[String],
        _working_dir: Option<&Path>,
    ) -> Result<u32, String> {
        self.calls.push(Call::Spawn(app.into()));
        if program.as_os_str().is_empty() {
            return Err("no program given".into());
        }
        self.next_pid += 1;
        let pid = self.next_pid;
        self.trees.entry(app.into()).or_default().insert(pid);
        self.exit_codes.remove(app);
        self.spawned.push(Spawned { app: app.into(), program: program.to_path_buf(), args: args.to_vec(), pid });
        Ok(pid)
    }

    fn pids(&self, app: &str) -> BTreeSet<u32> {
        self.trees.get(app).cloned().unwrap_or_default()
    }

    fn exit_code(&self, app: &str) -> Option<i32> {
        self.exit_codes.get(app).copied()
    }

    fn kill_tree(&mut self, app: &str) {
        self.calls.push(Call::Kill(app.into()));
        self.end_tree(app, 1);
    }

    fn running(&self) -> Vec<String> {
        self.running_looks.set(self.running_looks.get() + 1);
        self.trees.iter().filter(|(_, p)| !p.is_empty()).map(|(a, _)| a.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_window_kill() {
        let mut d = FakeDesktop::new();
        let pid = d.spawn("app", Path::new("app.exe"), &[], None).unwrap();
        d.open(5, pid, "app.exe");
        assert_eq!(d.foreground(), Some(5));
        assert!(!d.is_fullscreen(5));
        d.make_borderless_fullscreen(5, d.tv_monitor()).unwrap();
        assert!(d.is_fullscreen(5));
        d.kill_tree("app");
        assert!(d.windows().is_empty());
        assert_eq!(d.foreground(), None);
        assert_eq!(d.exit_code("app"), Some(1));
        assert!(d.running().is_empty());
    }

    #[test]
    fn minimizing_activates_the_next_window() {
        let mut d = FakeDesktop::new();
        d.open(1, 10, "launcher.exe");
        d.open(2, 20, "intruder.exe");
        d.minimize(2);
        assert_eq!(d.foreground(), Some(1));
        assert_eq!(d.windows().len(), 2, "minimized windows are still listed");
        d.window_mut(1).unwrap().refuses_raise = true;
        d.foreground = Some(2);
        assert!(!d.raise(1));
    }
}
