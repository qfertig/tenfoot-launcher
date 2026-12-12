//! The app side of the daemon link: every daemon message, handled.

use super::*;

impl App {
    // ----- The daemon -----

    /// Handles every daemon message waiting in the inbox.
    pub fn pump(&mut self) {
        loop {
            let next = self.inbox.borrow_mut().pop_front();
            let Some(message) = next else { break };
            self.daemon(message);
        }
    }

    /// One daemon message. Nothing runs when nothing changes (plan §6.4,
    /// review #13): the screens rebuild their data once, and only when what
    /// they show changed; the screen is looked at again for its focusable
    /// items only when they could have changed. A repeated `nowPlaying` does
    /// nothing; one that only moves the song's position updates the
    /// position the progress line counts from, nothing else.
    pub(super) fn daemon(&mut self, message: DaemonMessage) {
        // Whether the screens' shared data changed (rebuild them once), and
        // whether the focusable items could have (look at the screen again).
        let mut rebuild = false;
        let mut look_again = true;
        match &message {
            DaemonMessage::State { state } => self.session(state),
            DaemonMessage::Input { action } => {
                self.set_pointer(false);
                self.action(*action);
            }
            DaemonMessage::LaunchFailed { message, .. } => {
                self.show_notice(message);
                self.launch_ended();
            }
            DaemonMessage::AppExited { .. } => self.launch_ended(),
            DaemonMessage::Notice { message } => self.show_notice(message),
            DaemonMessage::Display { text_scale, reduce_motion, lite } => {
                let display = Display { text_scale: *text_scale, reduce_motion: *reduce_motion, lite: *lite };
                if display == self.shared.display {
                    look_again = false;
                } else {
                    self.shared.display = display;
                    skin::apply_display(&self.ui, self.shared.display);
                    rebuild = true;
                }
            }
            DaemonMessage::Skin { shell, skin, safe } => {
                let look = match (skin, safe) {
                    (Some(s), false) => Look { skin: (**s).clone(), folder: None },
                    _ => Look::shell_default(shell),
                };
                let shell_changed = *shell != self.shared.home && screens::find(shell).is_some_and(|d| d.home);
                self.shared.safe_theme = *safe;
                self.ui.global::<Nav>().set_safe_theme(*safe);
                self.set_look(look);
                if shell_changed {
                    self.shared.home = shell.clone();
                    let on_home = self.stack.len() == 1;
                    if on_home {
                        self.stack.clear();
                    }
                    let home = self.home_id();
                    if on_home {
                        self.go_home(false);
                    } else if let Some(bottom) = self.stack.first_mut() {
                        *bottom = home;
                        // The new home is under another screen: it draws itself now.
                        self.run_screen(home, |s, ctx| s.data_changed(ctx));
                    }
                }
            }
            DaemonMessage::ThemeReset { .. } => {
                let look = Look::shell_default(&self.shared.home);
                self.shared.safe_theme = true;
                self.set_look(look);
            }
            DaemonMessage::AdminMenu => self.open("settings", ""),
            DaemonMessage::ConfigChanged { .. } => {
                if let Some(c) = self.paths.as_ref().and_then(|p| p.load_config().ok()) {
                    self.shared.admin_code_hash = c.admin_code_hash;
                }
                self.read_rows(false);
                // A new town or unit: the forecast now, not at the next half hour
                // (`refresh` asks only when the place or unit changed, or it is due).
                self.refresh_weather();
            }
            DaemonMessage::InputMap { remapped_keys } => self.keys.set_remapped(remapped_keys),
            DaemonMessage::Running { app_ids, .. } => {
                self.shared.running = app_ids.iter().cloned().collect();
                if self.mark_running() {
                    data::show_rows(&self.ui, &self.shared.home_rows());
                    rebuild = true;
                } else {
                    look_again = false;
                }
            }
            DaemonMessage::Usb { drives } => {
                self.ui.global::<crate::HomeData>().set_usb(!drives.is_empty());
            }
            DaemonMessage::Network { status } => {
                let was_online = self.shared.network.as_ref().is_some_and(|n| n.internet);
                self.shared.network = Some(status.clone());
                data::show_network(&self.ui, Some(status));
                self.show_weather();
                // Back online with no forecast yet: ask now, not in up to 30 minutes.
                if status.internet && !was_online && self.shared.weather.is_none() {
                    self.refresh_weather();
                }
            }
            DaemonMessage::UiSettings {
                on_screen_keyboard,
                home_widgets,
                code_asks,
                show_now_playing,
                screen_mode,
            } => {
                self.shared.keyboard = *on_screen_keyboard;
                self.shared.screen_mode = *screen_mode;
                // An install from before the choice existed is told once
                // (Saturday item 1); Setup asks a new one in its start-up step.
                if screen_mode.is_none() && !self.options.setup {
                    self.link.send(&UiMessage::ScreenMode { mode: launcher_core::config::ScreenMode::SharedPc });
                    self.show_notice(
                        "New: Tenfoot can keep itself in front, like a TV box. Choose it in Settings, General.",
                    );
                }
                self.shared.home_widgets = home_widgets.clone();
                self.shared.code_asks = *code_asks;
                self.shared.show_now_playing = *show_now_playing;
                self.show_now_playing();
                rebuild = true;
                // config.json could not be read at the start: the daemon's word decides.
                self.lock_at_startup();
            }
            DaemonMessage::ShellSettings { options, skins } => {
                if *options == self.shared.shell_options && *skins == self.shared.shell_skins {
                    look_again = false;
                } else {
                    self.shared.shell_options = options.clone();
                    self.shared.shell_skins = skins.clone();
                    rebuild = true;
                }
            }
            DaemonMessage::NowPlaying { session } => {
                if *session == self.now_playing_said {
                    // The same again: nothing at all runs.
                    return;
                }
                let only_moved = match (session, &self.now_playing_said) {
                    (Some(new), Some(old)) => same_but_position(new, old),
                    _ => false,
                };
                self.now_playing_said = session.clone();
                let now = data::now_unix_ms();
                self.shared.now_playing = session.clone().map(|s| data::anchor_position(s, now));
                // Sets the global (the cards read it) and the position the
                // progress line counts from.
                self.show_now_playing();
                if only_moved {
                    // No screen copies the position into its own data.
                    look_again = false;
                } else {
                    rebuild = true;
                }
            }
            DaemonMessage::VoiceStatus { status } => self.shared.voice = Some(status.clone()),
            DaemonMessage::UpdateStatus { status } => {
                // A downloaded update is told once per version (Saturday item 12);
                // nothing installs until the person chooses it in Updates.
                if let launcher_core::protocol::UpdateState::Ready { version } = &status.state
                    && self.update_told.as_deref() != Some(version.as_str())
                {
                    self.update_told = Some(version.clone());
                    self.show_notice(&format!("Tenfoot {version} is ready. Install it in Settings, Updates."));
                }
                self.shared.update = Some(status.clone());
            }
            DaemonMessage::Voice { state } => self.voice_state(state),
            _ => {}
        }
        if rebuild {
            self.rebuild_screens();
        }
        self.for_all_screens(|s, ctx| s.message(ctx, &message));
        if look_again {
            self.refresh_focus(false);
            // A new text size, skin or rows can move the focused item below the
            // fold without the focus moving: scroll it back on screen.
            self.keep_in_view();
        }
    }

    pub(super) fn session(&mut self, state: &SessionState) {
        // The heartbeat follows the session, not the window (the Wyse restart-loop fix).
        let app_in_front = matches!(state, SessionState::App { .. });
        self.link.set_heartbeat(!app_in_front);
        match state {
            SessionState::Launching { app_id } => {
                if let Some(l) = &mut self.launched {
                    l.away = true;
                } else {
                    // Started from elsewhere (launcherctl, autolaunch): still "Opening ...".
                    self.launched = Some(Launched { screen: self.top(), item: None, back_to_item: false, away: true });
                }
                self.set_opening(Some(app_id));
            }
            // Plan §3.3: hidden while an app runs, which frees memory. "Opening ..."
            // stays drawn underneath, so the last frame is never an empty one.
            SessionState::App { .. } => {
                if let Some(l) = &mut self.launched {
                    l.away = true;
                }
                if self.visible {
                    self.visible = false;
                    if self.options.manage_window {
                        let _ = self.ui.hide();
                        crate::platform::trim_memory();
                    }
                }
            }
            // On the way back (`returning`) the home screen is drawn and shown
            // straight away, before the daemon shows the window at `home`: a
            // window shown by the daemon before Slint has drawn into it again
            // could flash an empty frame.
            SessionState::Returning | SessionState::Home | SessionState::Booting => {
                if self.launched.as_ref().is_some_and(|l| l.away) {
                    self.set_opening(None);
                    self.came_back();
                } else if !matches!(state, SessionState::Booting) && self.launched.is_none() {
                    self.set_opening(None);
                }
                if !self.visible && !matches!(state, SessionState::Booting) {
                    self.visible = true;
                    if self.options.manage_window {
                        let _ = self.ui.show();
                    }
                    self.refresh_weather();
                }
            }
        }
    }
}

/// Two sessions that differ only in where the song is (its position and when
/// that was said): the same song, length, state and buttons.
fn same_but_position(a: &launcher_core::protocol::NowPlaying, b: &launcher_core::protocol::NowPlaying) -> bool {
    let strip = |s: &launcher_core::protocol::NowPlaying| launcher_core::protocol::NowPlaying {
        position_ms: None,
        position_at: None,
        ..s.clone()
    };
    strip(a) == strip(b)
}
