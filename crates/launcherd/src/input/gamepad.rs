//! One gamepad's buttons and stick to actions: D-pad and left stick move with
//! a repeat delay, A = OK, B = Back, bumpers jump rows, Guide (where readable)
//! or Back+Start held = Home. While a game runs only the chord counts.

use launcher_core::protocol::Action;

use super::Context;
use super::map::{HOLD_FOR_HOME_MS, InputMap, PadButton, VoiceMode};
use crate::state::Millis;

/// XInput button bits.
pub mod bits {
    pub const DPAD_UP: u16 = 0x0001;
    pub const DPAD_DOWN: u16 = 0x0002;
    pub const DPAD_LEFT: u16 = 0x0004;
    pub const DPAD_RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const LS: u16 = 0x0040;
    pub const RS: u16 = 0x0080;
    pub const LB: u16 = 0x0100;
    pub const RB: u16 = 0x0200;
    /// Only through the undocumented `XInputGetStateEx`.
    pub const GUIDE: u16 = 0x0400;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

/// The stick counts as pushed past this (about half way)…
pub const STICK_PRESS: i32 = 16_000;
/// …and as let go below this, so it does not flicker at the edge.
pub const STICK_RELEASE: i32 = 11_000;

/// What the reader sees on one poll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadState {
    pub buttons: u16,
    /// Left stick, positive is right and up.
    pub lx: i16,
    pub ly: i16,
}

impl PadState {
    /// Nothing held: the reader may stop sending until something changes.
    pub fn is_idle(&self) -> bool {
        self.buttons == 0 && i32::from(self.lx).abs() < STICK_RELEASE && i32::from(self.ly).abs() < STICK_RELEASE
    }
}

const PRESS_BUTTONS: [(u16, PadButton); 9] = [
    (bits::A, PadButton::A),
    (bits::B, PadButton::B),
    (bits::X, PadButton::X),
    (bits::Y, PadButton::Y),
    (bits::LB, PadButton::Lb),
    (bits::RB, PadButton::Rb),
    (bits::LS, PadButton::Ls),
    (bits::RS, PadButton::Rs),
    (bits::GUIDE, PadButton::Guide),
];

const CHORD: u16 = bits::BACK | bits::START;

#[derive(Clone, Debug, Default)]
pub struct GamepadMapper {
    /// The XInput slot (`xinput-<slot>`): its own button changes apply.
    slot: u8,
    prev: u16,
    /// The direction held, and when it next repeats.
    held: Option<(Action, Millis)>,
    stick: Option<Action>,
    chord_since: Option<Millis>,
    chord_fired: bool,
    /// Back and Start were held together during this press: neither counts alone.
    chord_touched: bool,
    /// Back alone is down since then; `back_fired`: its hold already went home.
    back_since: Option<Millis>,
    back_fired: bool,
}

impl GamepadMapper {
    pub fn for_slot(slot: u8) -> GamepadMapper {
        GamepadMapper { slot, ..GamepadMapper::default() }
    }

    /// The pad was unplugged.
    pub fn reset(&mut self) {
        *self = GamepadMapper::for_slot(self.slot);
    }

    pub fn update(&mut self, s: PadState, now: Millis, ctx: Context, map: &InputMap) -> Vec<Action> {
        let mut out = Vec::new();
        let pressed = s.buttons & !self.prev;
        let released = self.prev & !s.buttons;
        let home_screen = ctx == Context::Home;

        // The chord: Back+Start held, once per hold. Works everywhere.
        if s.buttons & CHORD == CHORD {
            self.chord_touched = true;
            // Back's own hold already went home in this press: not twice.
            self.chord_fired |= self.back_fired;
            let since = *self.chord_since.get_or_insert(now);
            if !self.chord_fired && now.saturating_sub(since) >= map.chord_hold_ms {
                self.chord_fired = true;
                out.push(Action::Home);
            }
        } else {
            self.chord_since = None;
            self.chord_fired = false;
        }
        // Back (View) alone held: Home, once per hold (hold Esc's twin). Not
        // in a game, where a held View is often the game's map or scoreboard.
        if map.hold_for_home && ctx != Context::Game && s.buttons & CHORD == bits::BACK && !self.chord_touched {
            let since = *self.back_since.get_or_insert(now);
            if !self.back_fired && now.saturating_sub(since) >= HOLD_FOR_HOME_MS {
                self.back_fired = true;
                out.push(Action::Home);
            }
        } else {
            self.back_since = None;
        }
        if s.buttons & CHORD == 0 {
            // Back or Start alone counts when let go, never as part of the
            // chord, and Back not after its hold went home.
            if !self.chord_touched {
                for (bit, button) in [(bits::BACK, PadButton::Back), (bits::START, PadButton::Start)] {
                    if released & bit != 0 && !(bit == bits::BACK && self.back_fired) {
                        self.press(button, ctx, map, &mut out);
                    }
                }
            }
            self.chord_touched = false;
            self.back_fired = false;
        }

        for (bit, button) in PRESS_BUTTONS {
            if pressed & bit != 0 {
                self.press(button, ctx, map, &mut out);
            }
            // The voice button let go, when it is held to talk (at home only).
            if released & bit != 0
                && home_screen
                && map.voice_mode == VoiceMode::Hold
                && map.pad_at(self.slot, button) == Some(Action::Voice)
            {
                out.push(Action::VoiceEnd);
            }
        }

        let direction = self.direction(s);
        if !home_screen {
            self.held = None;
        } else {
            match (direction, self.held) {
                (None, _) => self.held = None,
                (Some(d), Some((h, next))) if d == h => {
                    if now >= next {
                        out.push(d);
                        // After a long gap (a slow poll) start counting again rather than bursting.
                        let next = next + map.repeat_interval_ms;
                        self.held = Some((d, if next <= now { now + map.repeat_interval_ms } else { next }));
                    }
                }
                (Some(d), _) => {
                    out.push(d);
                    self.held = Some((d, now + map.repeat_delay_ms));
                }
            }
        }

        self.prev = s.buttons;
        out
    }

    fn press(&self, button: PadButton, ctx: Context, map: &InputMap, out: &mut Vec<Action>) {
        let Some(action) = map.pad_at(self.slot, button) else { return };
        // In an app only Home counts; on the desktop Home and the desktop
        // button; in a game only the chord (handled above).
        let allowed = match ctx {
            Context::Home => true,
            Context::App => action == Action::Home,
            Context::Desktop => matches!(action, Action::Home | Action::Desktop),
            Context::Game => false,
        };
        if allowed {
            out.push(action);
        }
    }

    /// The D-pad wins over the stick; the stick has a dead zone with hysteresis.
    fn direction(&mut self, s: PadState) -> Option<Action> {
        let b = s.buttons;
        let dpad = [
            (bits::DPAD_UP, Action::Up),
            (bits::DPAD_DOWN, Action::Down),
            (bits::DPAD_LEFT, Action::Left),
            (bits::DPAD_RIGHT, Action::Right),
        ]
        .into_iter()
        .find(|(bit, _)| b & bit != 0)
        .map(|(_, a)| a);

        let (x, y) = (i32::from(s.lx), i32::from(s.ly));
        let axis_of = |a: Action| match a {
            Action::Left => -x,
            Action::Right => x,
            Action::Up => y,
            _ => -y,
        };
        let stick = match self.stick {
            Some(a) if axis_of(a) >= STICK_RELEASE && !Self::other_axis_wins(a, x, y) => Some(a),
            _ => {
                if x.abs().max(y.abs()) < STICK_PRESS {
                    None
                } else if x.abs() > y.abs() {
                    Some(if x > 0 { Action::Right } else { Action::Left })
                } else {
                    Some(if y > 0 { Action::Up } else { Action::Down })
                }
            }
        };
        self.stick = stick;
        dpad.or(stick)
    }

    /// The stick has swung clearly to the other axis.
    fn other_axis_wins(held: Action, x: i32, y: i32) -> bool {
        let (along, across) = match held {
            Action::Left | Action::Right => (x.abs(), y.abs()),
            _ => (y.abs(), x.abs()),
        };
        across >= STICK_PRESS && across > along
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(buttons: u16) -> PadState {
        PadState { buttons, ..PadState::default() }
    }

    fn run(m: &mut GamepadMapper, steps: &[(Millis, PadState)], ctx: Context) -> Vec<(Millis, Action)> {
        let map = InputMap::default();
        steps.iter().flat_map(|&(t, s)| m.update(s, t, ctx, &map).into_iter().map(move |a| (t, a))).collect()
    }

    /// Polls every 16 ms from `from` to `to` with the same state.
    fn hold(from: Millis, to: Millis, s: PadState) -> Vec<(Millis, PadState)> {
        (from..=to).step_by(16).map(|t| (t, s)).collect()
    }

    /// Hold Esc's twin (Saturday item 8): Back (View) held a second is Home,
    /// once, and then it is not also Back; a short press is still Back.
    #[test]
    fn holding_back_goes_home() {
        let mut m = GamepadMapper::default();
        let mut steps = hold(0, 1_200, pad(bits::BACK));
        steps.push((1_216, pad(0)));
        assert_eq!(run(&mut m, &steps, Context::Home), [(1_008, Action::Home)]);
        let mut steps = hold(2_000, 2_200, pad(bits::BACK));
        steps.push((2_216, pad(0)));
        assert_eq!(run(&mut m, &steps, Context::Home), [(2_216, Action::Back)]);
        let mut steps = hold(3_000, 4_200, pad(bits::BACK));
        steps.push((4_216, pad(0)));
        assert_eq!(run(&mut m, &steps, Context::App), [(4_008, Action::Home)], "in an app too");
    }

    /// Review of 11 December: in a game a held Back is the game's (a map, a
    /// scoreboard); only the Back+Start chord goes home there.
    #[test]
    fn holding_back_in_a_game_stays_with_the_game() {
        let mut m = GamepadMapper::default();
        let mut steps = hold(0, 1_500, pad(bits::BACK));
        steps.push((1_516, pad(0)));
        assert!(run(&mut m, &steps, Context::Game).is_empty());
        let chord = hold(2_000, 2_600, pad(bits::BACK | bits::START));
        assert_eq!(run(&mut m, &chord, Context::Game).len(), 1, "the chord still works");
    }

    /// Review of 11 December: Back held went home, then Start joined it: the
    /// chord must not send Home a second time in the same press.
    #[test]
    fn back_held_then_start_goes_home_once() {
        let mut m = GamepadMapper::default();
        let mut steps = hold(0, 1_200, pad(bits::BACK));
        steps.extend(hold(1_216, 2_400, pad(bits::BACK | bits::START)));
        steps.push((2_416, pad(0)));
        assert_eq!(run(&mut m, &steps, Context::App), [(1_008, Action::Home)]);
    }

    #[test]
    fn holding_a_direction_repeats_at_a_steady_pace() {
        let mut m = GamepadMapper::default();
        let mut steps = hold(0, 1_008, pad(bits::DPAD_DOWN));
        steps.push((1_024, pad(0)));
        let got = run(&mut m, &steps, Context::Home);
        let times: Vec<Millis> = got.iter().map(|(t, _)| *t).collect();
        assert!(got.iter().all(|(_, a)| *a == Action::Down));
        // Press at 0, first repeat at 400, then every 120 ms (to the next 16 ms poll).
        assert_eq!(times, [0, 400, 528, 640, 768, 880, 1_008]);
        assert!(run(&mut m, &hold(1_040, 1_500, pad(0)), Context::Home).is_empty());
    }

    /// A slow poll (the PC was busy): one repeat, then the pace starts again
    /// from that poll rather than bursting to catch up.
    #[test]
    fn a_slow_poll_repeats_once_and_counts_again_from_there() {
        let mut m = GamepadMapper::default();
        let down = pad(bits::DPAD_DOWN);
        let steps = [(0, down), (5_000, down), (5_001, down), (5_119, down), (5_120, down)];
        let times: Vec<Millis> = run(&mut m, &steps, Context::Home).iter().map(|(t, _)| *t).collect();
        assert_eq!(times, [0, 5_000, 5_120]);
    }

    #[test]
    fn the_stick_moves_with_a_dead_zone() {
        let mut m = GamepadMapper::default();
        let small = PadState { lx: 10_000, ..PadState::default() };
        assert!(run(&mut m, &[(0, small)], Context::Home).is_empty());
        let right = PadState { lx: 20_000, ly: 3_000, ..PadState::default() };
        assert_eq!(run(&mut m, &[(16, right)], Context::Home), [(16, Action::Right)]);
        // Easing off a little keeps the same direction without a new press.
        let eased = PadState { lx: 12_000, ..PadState::default() };
        assert!(run(&mut m, &[(32, eased)], Context::Home).is_empty());
        let up = PadState { lx: 9_000, ly: 30_000, ..PadState::default() };
        assert_eq!(run(&mut m, &[(48, up)], Context::Home), [(48, Action::Up)]);
        let down = PadState { ly: -30_000, ..PadState::default() };
        assert_eq!(run(&mut m, &[(64, PadState::default()), (80, down)], Context::Home), [(80, Action::Down)]);
    }

    #[test]
    fn buttons_and_bumpers() {
        let mut m = GamepadMapper::default();
        let got = run(
            &mut m,
            &[(0, pad(bits::A)), (16, pad(bits::A)), (32, pad(0)), (48, pad(bits::B | bits::RB)), (64, pad(bits::LB))],
            Context::Home,
        );
        assert_eq!(got, [(0, Action::Ok), (48, Action::Back), (48, Action::RowNext), (64, Action::RowPrev)]);
    }

    #[test]
    fn back_and_start_held_half_a_second_is_home_once() {
        let mut m = GamepadMapper::default();
        let mut steps = vec![(0, pad(bits::BACK))];
        steps.extend(hold(16, 2_000, pad(bits::BACK | bits::START)));
        steps.push((2_016, pad(bits::START)));
        steps.push((2_032, pad(0)));
        let got = run(&mut m, &steps, Context::Home);
        assert_eq!(got, [(528, Action::Home)], "once, after 500 ms; neither button counts alone afterwards");
    }

    #[test]
    fn a_short_chord_does_nothing_and_solo_buttons_count_on_release() {
        let mut m = GamepadMapper::default();
        let got = run(
            &mut m,
            &[(0, pad(bits::BACK | bits::START)), (200, pad(0)), (300, pad(bits::BACK)), (400, pad(0))],
            Context::Home,
        );
        assert_eq!(got, [(400, Action::Back)]);
        let got = run(&mut m, &[(500, pad(bits::START)), (600, pad(0))], Context::Home);
        assert_eq!(got, [(600, Action::Menu)]);
    }

    #[test]
    fn in_an_app_only_home_and_in_a_game_only_the_chord() {
        let mut m = GamepadMapper::default();
        let busy = pad(bits::A | bits::DPAD_UP | bits::LB);
        assert!(run(&mut m, &hold(0, 1_000, busy), Context::App).is_empty());
        assert_eq!(run(&mut m, &[(1_016, pad(0)), (1_032, pad(bits::GUIDE))], Context::App), [(1_032, Action::Home)]);

        let mut m = GamepadMapper::default();
        assert!(
            run(&mut m, &[(0, pad(bits::GUIDE)), (16, pad(0)), (32, pad(bits::BACK)), (48, pad(0))], Context::Game)
                .is_empty()
        );
        let got = run(&mut m, &hold(64, 600, pad(CHORD)), Context::Game);
        assert_eq!(got, [(576, Action::Home)]);
    }

    #[test]
    fn idle_state() {
        assert!(PadState::default().is_idle());
        assert!(!pad(bits::A).is_idle());
        assert!(!PadState { ly: -20_000, ..PadState::default() }.is_idle());
    }
}
