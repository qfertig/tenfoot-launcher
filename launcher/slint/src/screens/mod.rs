//! The screen registry and the contract between a screen and the core.
//! Lead-only: a new screen adds one line to `REGISTRY` (and one `if` line and
//! one export line in ui/app.slint). Everything else a screen needs lives in
//! its own folders: `ui/screens/<id>/` and `src/screens/<id_with_underscores>/`.
//!
//! A screen never starts anything itself and never touches another window
//! (CLAUDE.md rule 1): it asks the core through `Ctx` (send a message to the
//! daemon, open or close a screen, focus an item, take Back for a sub-view).

pub mod add_app;
pub mod buttons;
pub mod guide;
pub mod icons;
pub mod lavender;
pub mod living_room;
pub mod lock;
pub mod network;
pub mod now_playing;
pub mod one_row;
#[cfg(feature = "shell-packs")]
pub mod pack;
pub mod settings;
pub mod setup;
pub mod split;
pub mod themes;

pub use launcher_core::admin::Guarded;
use launcher_core::admin::{CodeAsks, Gate};
use launcher_core::protocol::{Action, DaemonMessage, SetupRequest, UiMessage};
use launcher_core::weather::UiWeather;

pub use crate::core::keyboard::{TextMode, TextRequest};

use crate::AppWindow;
use crate::data::{Row, Tile, TileAction};
use crate::skin::{Display, Look};

/// One entry of the registry.
pub struct ScreenDef {
    /// The id: the folder names, `Nav.screen` in Slint, and what `Ctx::open` takes.
    pub id: &'static str,
    /// A shell's home screen (one of them is the home screen at a time).
    pub home: bool,
    /// The views the contract test and the screenshots visit; the first is
    /// where the screen starts. `enter` receives one of these.
    pub views: &'static [&'static str],
    pub make: fn() -> Box<dyn Screen>,
}

pub const REGISTRY: &[ScreenDef] = &[
    ScreenDef { id: "living-room", home: true, views: HOME_WITH_CARD, make: living_room::make },
    ScreenDef { id: "lavender", home: true, views: HOME_WITH_CARD, make: lavender::make },
    ScreenDef { id: "guide", home: true, views: HOME_WITH_CARD, make: guide::make },
    ScreenDef { id: "one-row", home: true, views: HOME_WITH_CARD, make: one_row::make },
    ScreenDef { id: "split", home: true, views: HOME_WITH_CARD, make: split::make },
    ScreenDef { id: "settings", home: false, views: settings::VIEWS, make: settings::make },
    ScreenDef { id: "icons", home: false, views: icons::VIEWS, make: icons::make },
    ScreenDef { id: "themes", home: false, views: themes::VIEWS, make: themes::make },
    ScreenDef { id: "setup", home: false, views: setup::VIEWS, make: setup::make },
    ScreenDef { id: "network", home: false, views: network::VIEWS, make: network::make },
    ScreenDef { id: "add-app", home: false, views: add_app::VIEWS, make: add_app::make },
    ScreenDef { id: "buttons", home: false, views: buttons::VIEWS, make: buttons::make },
    ScreenDef { id: "lock", home: false, views: &[""], make: lock::make },
    // Spike 0.14: a shell pack's home. No views: the contract test visits it
    // through the pack self-check (src/packs/check.rs, tests/packs.rs).
    #[cfg(feature = "shell-packs")]
    ScreenDef { id: "pack", home: true, views: &[], make: pack::make },
];

/// The views of a home screen with the now-playing card: the start, then the
/// card with sample data (offline only; `now_playing::VIEWS`).
const HOME_WITH_CARD: &[&str] = &["", now_playing::VIEWS[0], now_playing::VIEWS[1]];

/// What `Screen::text` receives for Backspace in a text field.
pub const BACKSPACE: &str = "\u{8}";

/// The shell used when the configured one is unknown.
pub const DEFAULT_HOME: &str = "living-room";

/// The Menu button on a home screen's tile at `(row, column)`: the tile menu,
/// for an app tile (the Settings and Add an app tiles have none).
pub fn tile_menu(ctx: &mut Ctx, rows: &[Row], (r, c): (usize, usize)) {
    if let Some(row) = rows.get(r)
        && let Some(tile) = row.tiles.get(c)
        && tile.action == TileAction::App
    {
        ctx.open_tile_menu(&tile.id, &row.id);
    }
}

pub fn find(id: &str) -> Option<&'static ScreenDef> {
    REGISTRY.iter().find(|d| d.id == id)
}

/// What every screen can read (the React stores of core/data/store.ts).
#[derive(Default)]
pub struct Shared {
    /// The person's rows (rows.json), without the Recently used row.
    pub rows: Vec<Row>,
    /// The Recently used row is on (rows.json `recentlyUsed`).
    pub recent_on: bool,
    /// Its apps, newest first (launches.json `recent`); read when the rows load.
    pub recent: Vec<String>,
    pub weather: Option<UiWeather>,
    /// A town is chosen for the weather (`None`: not read yet).
    pub weather_town: Option<bool>,
    pub display: Display,
    pub look: Option<Look>,
    /// The app being opened: set the moment its tile is chosen (before the
    /// daemon answers) and cleared when it is in front, fails or Home is
    /// pressed; "Opening ..." shows while it is set.
    pub launching: Option<String>,
    /// The active shell's home screen id.
    pub home: String,
    /// `adminCodeHash` from config.json (`None`: no code set yet, settings opens).
    pub admin_code_hash: Option<String>,
    /// Offline mode (`--sample`, tests, screenshots): no daemon, sample data.
    pub offline: bool,
    pub safe_theme: bool,
    /// The daemon's last `network` message (`None` until the first).
    pub network: Option<launcher_core::protocol::NetworkStatus>,
    /// config.json's `onScreenKeyboard` (the daemon's `uiSettings`).
    pub keyboard: launcher_core::config::OnScreenKeyboard,
    /// config.json's `homeWidgets`: each shell's widgets (`core::widgets`).
    pub home_widgets: launcher_core::config::HomeWidgets,
    /// config.json's `shellOptions`: each shell's own settings (`shell.json`
    /// `options`; the daemon's `shellSettings`). Read them with `shell_option`.
    pub shell_options: launcher_core::config::ShellOptions,
    /// The saved skin each shell comes back with (the daemon's `shellSettings`).
    pub shell_skins: std::collections::BTreeMap<String, launcher_core::skin::SkinV1>,
    /// config.json's `codeAsks`: what the settings code protects.
    pub code_asks: CodeAsks,
    /// The startup code screen was answered (until Tenfoot restarts).
    pub startup_unlocked: bool,
    /// The code was typed right since Tenfoot was last on its home screen.
    pub visit_ok: bool,
    /// Voice to text: the daemon's last `voiceStatus` (`None` before the first).
    pub voice: Option<launcher_core::protocol::VoiceStatus>,
    /// "search <words>" said aloud: the app library takes the words when it opens.
    pub voice_search: std::cell::RefCell<Option<String>>,
    /// The updater: the daemon's last `updateStatus` (`None` before the first).
    pub update: Option<launcher_core::protocol::UpdateStatus>,
    /// config.json's `showNowPlaying` (the daemon's `uiSettings`).
    pub show_now_playing: bool,
    /// config.json's `screenMode` (Shared PC or TV box; `None` until chosen).
    pub screen_mode: Option<launcher_core::config::ScreenMode>,
    /// The daemon's last `nowPlaying` (`None`: nothing plays).
    pub now_playing: Option<launcher_core::protocol::NowPlaying>,
    /// The daemon's last `running` list: the apps "Still open" is shown on.
    /// Kept here, not only on the tiles, so a tile that comes back with a
    /// reload of the rows gets its flag again.
    pub running: std::collections::BTreeSet<String>,
}

/// The code in offline mode (`--sample`, tests, screenshots), as the React
/// browser preview had it.
pub const OFFLINE_CODE: &str = "1234";

impl Shared {
    pub fn find_tile(&self, id: &str) -> Option<&Tile> {
        self.rows.iter().flat_map(|r| r.tiles.iter()).find(|t| t.id == id)
    }

    /// The rows a home screen shows: the Recently used row first when it is
    /// on and has apps (copies of their tiles, so a running app shows there
    /// too), then the person's rows.
    pub fn home_rows(&self) -> Vec<Row> {
        let mut rows = Vec::with_capacity(self.rows.len() + 1);
        if self.recent_on {
            let tiles: Vec<Tile> = self
                .recent
                .iter()
                .filter_map(|id| self.find_tile(id))
                .filter(|t| t.action == TileAction::App)
                .take(crate::data::RECENT_SHOWN)
                .cloned()
                .collect();
            if !tiles.is_empty() {
                rows.push(Row {
                    id: crate::data::RECENT_ROW.into(),
                    title: "Recently used".into(),
                    tiles,
                    most_used: false,
                });
            }
        }
        rows.extend(self.rows.iter().cloned());
        rows
    }

    /// One of a shell's own settings: what is stored if its `shell.json`
    /// allows it, else the default ("" for an option the shell does not have).
    pub fn shell_option(&self, shell: &str, option: &str) -> String {
        launcher_core::theme::find_shell(shell)
            .map(|info| info.resolve_options(self.shell_options.get(shell)))
            .and_then(|mut all| all.remove(option))
            .unwrap_or_default()
    }

    /// What decides whether something asks for the settings code now
    /// (`launcher_core::admin::Gate`; the only place that decides it).
    pub fn gate(&self) -> Gate {
        Gate {
            code_set: self.admin_code_hash.is_some(),
            asks: self.code_asks,
            startup_unlocked: self.startup_unlocked,
            visit_ok: self.visit_ok,
        }
    }

    /// True when `typed` is the settings code.
    pub fn code_is_right(&self, typed: &str) -> bool {
        self.admin_code_hash.as_deref().is_some_and(|stored| launcher_core::admin::code_matches(stored, typed))
    }
}

/// What a screen asks the core to do; run after the screen returns.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Open {
        screen: String,
        view: String,
    },
    Close,
    Home,
    Focus(String),
    PushBack(String),
    PopBack(String),
    Send(UiMessage),
    Notice(String),
    /// Input capture on or off (see `Ctx::capture_input`).
    Capture(bool),
    /// Text entry (see `Ctx::request_text`).
    RequestText(TextRequest),
    /// The settings code was typed right (see `Ctx::code_entered`).
    CodeEntered,
    /// The settings code's stored hash changed (see `Ctx::code_changed`).
    CodeChanged(Option<String>),
}

/// The core, as a screen sees it during one call.
pub struct Ctx<'a> {
    pub ui: &'a AppWindow,
    pub shared: &'a Shared,
    pub(crate) screen: &'static str,
    pub(crate) commands: &'a mut Vec<Command>,
    pub(crate) next_id: &'a mut u64,
}

impl Ctx<'_> {
    /// A message to the daemon.
    pub fn send(&mut self, message: UiMessage) {
        self.commands.push(Command::Send(message));
    }

    /// A setup request; the answer comes back as `setupReply {id}` through
    /// `Screen::message`. Returns the id.
    pub fn setup(&mut self, request: SetupRequest) -> u64 {
        *self.next_id += 1;
        let id = *self.next_id;
        self.send(UiMessage::Setup { id, request });
        id
    }

    /// Opens a screen of the registry on top of this one (Back closes it).
    pub fn open(&mut self, screen: &str, view: &str) {
        self.commands.push(Command::Open { screen: screen.into(), view: view.into() });
    }

    /// Closes this screen (what Back does when no sub-view takes it).
    pub fn close(&mut self) {
        self.commands.push(Command::Close);
    }

    /// Goes home, as the Home button does.
    pub fn home(&mut self) {
        self.commands.push(Command::Home);
    }

    /// Moves the focus to an item (a new view's first choice), once the
    /// screen has been redrawn. Ignored if there is no such item.
    pub fn focus_item(&mut self, id: &str) {
        self.commands.push(Command::Focus(id.into()));
    }

    /// A sub-view takes Back until `pop_back` (most recent first). Back then
    /// calls `Screen::back` with this key. Home is never affected; keep a
    /// visible Back button too, for mouse users.
    pub fn push_back(&mut self, key: &str) {
        self.commands.push(Command::PushBack(key.into()));
    }

    pub fn pop_back(&mut self, key: &str) {
        self.commands.push(Command::PopBack(key.into()));
    }

    /// A short message at the bottom of the screen.
    pub fn notice(&mut self, message: &str) {
        self.commands.push(Command::Notice(message.into()));
    }

    /// While on, the core acts on no key and no daemon `input` but Home: the
    /// screen listens for raw presses (the setup wizard's input test, which
    /// gets them as `setupEvent {rawPress}`). The admin combination is the
    /// daemon's and keeps working. Ends by itself when the screen closes.
    pub fn capture_input(&mut self, on: bool) {
        self.commands.push(Command::Capture(on));
    }

    /// Asks for text (a password, a town, an address). The core decides how
    /// it is typed (`core::keyboard::choice`: Tenfoot's on-screen keyboard,
    /// the system's, or none, when a real keyboard types in place) and gives
    /// it back through `Screen::text_entered` with the request's `key`. A
    /// screen never shows a keyboard itself. Typed in place, every change
    /// arrives as `text_entered` with `done` false, and Enter as done.
    pub fn request_text(&mut self, request: TextRequest) {
        self.commands.push(Command::RequestText(request));
    }

    /// True when `what` must ask for the settings code first (the gate in
    /// `launcher_core::admin`, from config.json `codeAsks`). Screens ask this
    /// and never decide themselves.
    pub fn needs_code(&self, what: Guarded) -> bool {
        self.shared.gate().needs_code(what)
    }

    /// True when `typed` is the settings code.
    pub fn code_is_right(&self, typed: &str) -> bool {
        self.shared.code_is_right(typed)
    }

    /// The code was typed right: nothing else asks until Tenfoot is back on
    /// its home screen, and the startup code screen is answered.
    pub fn code_entered(&mut self) {
        self.commands.push(Command::CodeEntered);
    }

    /// The daemon confirmed a new code (`Some`) or its removal (`None`): the
    /// gate uses it at once (the daemon's `configChanged` follows).
    pub fn code_changed(&mut self, code: Option<&str>) {
        let hash = code.and_then(|c| launcher_core::admin::hash_code(c).ok());
        self.commands.push(Command::CodeChanged(hash));
    }

    /// Opens `screen`, through the settings code first when `what` asks for
    /// it (Settings' code view, "code-then-<screen>").
    pub fn open_guarded(&mut self, what: Guarded, screen: &str) {
        if self.needs_code(what) {
            self.open("settings", &format!("code-then-{screen}"));
        } else {
            self.open(screen, "");
        }
    }

    /// What choosing a tile does (core/actions.ts): an app tile asks the
    /// daemon to start it; an action tile opens a screen.
    pub fn open_tile(&mut self, tile: &Tile) {
        // An app is already starting: a second OK must not start another.
        if self.shared.launching.is_some() {
            return;
        }
        match &tile.action {
            TileAction::App => self.send(UiMessage::Launch { app_id: tile.id.clone() }),
            TileAction::Screen(s) => match s.as_str() {
                "settings" => self.open("settings", ""),
                "themes" | "wallpaper" => self.open_guarded(Guarded::Look, "themes"),
                "setup" => self.open_guarded(Guarded::Setup, "setup"),
                "addApp" => self.open_guarded(Guarded::AddingApps, "add-app"),
                "addRow" => self.open_icons(icons::ADD_ROW_VIEW),
                _ => self.notice("This is not built yet."),
            },
        }
    }

    /// The tile menu for an app tile on a home screen (the Menu button):
    /// rename, its row, remove, picture. Changing apps asks for the settings
    /// code when "adding apps" does.
    pub fn open_tile_menu(&mut self, app_id: &str, row_id: &str) {
        self.open_icons(&format!("{}{app_id}/{row_id}", icons::TILE_VIEW));
    }

    /// A view of Tiles from a home screen (the tile menu, Add a row), behind
    /// the settings code when "adding apps" asks for it.
    fn open_icons(&mut self, view: &str) {
        if self.needs_code(Guarded::AddingApps) {
            self.open("settings", &format!("code-then-icons/{view}"));
        } else {
            self.open("icons", view);
        }
    }

    /// The id of the screen this call is for.
    pub fn screen_id(&self) -> &'static str {
        self.screen
    }
}

/// A screen. Every method has a default, so a screen implements only what it
/// uses. The core calls them on the UI thread, one at a time.
pub trait Screen {
    /// Shown (opened, or back on top after the screen above closed is not a
    /// new `enter`). `view` is one of the registry's views ("" = the start).
    fn enter(&mut self, _ctx: &mut Ctx, _view: &str) {}

    /// Leaving: the screen above it closed it, or Home.
    fn leave(&mut self, _ctx: &mut Ctx) {}

    /// The daemon link dropped or came back: anything sent and not yet
    /// answered is lost (the pipe link drops what was sent without a daemon),
    /// so a screen waiting for an answer stops waiting.
    fn link_lost(&mut self, _ctx: &mut Ctx) {}

    /// OK or a click on the item with this focus id.
    fn select(&mut self, _ctx: &mut Ctx, _item: &str) {}

    /// The focus moved to this item (by arrows, the mouse or the core).
    fn focus_changed(&mut self, _ctx: &mut Ctx, _item: &str) {}

    /// An arrow from the focused item `from`: the screen may name where it
    /// goes (the setup wizard keeps Down inside its scrolling body before the
    /// footer). `from` itself: the focus stays (the end of a row). `None`,
    /// the default: the core's walk decides.
    fn arrow(&mut self, _ctx: &mut Ctx, _from: &str, _action: Action) -> Option<String> {
        None
    }

    /// Back, while this screen's back handler `key` is the most recent.
    fn back(&mut self, _ctx: &mut Ctx, _key: &str) {}

    /// Any other action while the screen is on top (digits, play/pause ...).
    fn action(&mut self, _ctx: &mut Ctx, _action: Action) {}

    /// The Menu button with the focus on `focused` (a home screen opens the
    /// tile menu for an app tile).
    fn menu(&mut self, _ctx: &mut Ctx, _focused: &str) {}

    /// Home while the screen is on top. Return true to handle it here (the
    /// setup wizard opens its step list and stays open); false (the default)
    /// goes to the home screen's first item and tells the daemon. Not asked
    /// while "Opening ..." shows: Home then always goes home.
    fn home(&mut self, _ctx: &mut Ctx) -> bool {
        false
    }

    /// A printable character typed on a real keyboard (letters, punctuation;
    /// digits arrive as `action`), for an on-screen keyboard's text field.
    /// While a `TextField` (ui/core/focus.slint) is focused, Space arrives here
    /// as " " and Backspace as [`BACKSPACE`] (not as OK and Back).
    fn text(&mut self, _ctx: &mut Ctx, _text: &str) {}

    /// The answer to `Ctx::request_text` with this `key`: `done` after Done
    /// (or Enter when typed in place), false after Back (or Home), which keeps
    /// what was typed so far, and after each change while typed in place.
    fn text_entered(&mut self, _ctx: &mut Ctx, _key: &str, _text: &str, _done: bool) {}

    /// Every message from the daemon, whether or not the screen is on top.
    fn message(&mut self, _ctx: &mut Ctx, _message: &DaemonMessage) {}

    /// A home screen back on top, after a screen above it closed or after an
    /// app: the item to focus instead of the first one, if it is still on
    /// screen. `None` (the default): the first item. Home itself always goes
    /// to the first item (the shell contract).
    fn return_focus(&mut self, _ctx: &mut Ctx) -> Option<String> {
        None
    }

    /// The skin changed (a home screen applies its shell tokens here).
    fn skin_changed(&mut self, _ctx: &mut Ctx, _look: &Look) {}

    /// The shared data changed (rows, weather, display).
    fn data_changed(&mut self, _ctx: &mut Ctx) {}
}
