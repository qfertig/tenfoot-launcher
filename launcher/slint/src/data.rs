//! What the home screens draw: the rows of tiles, the weather and the clock
//! (docs/contracts.md §6 "Data"; launcher/src-tauri/src/home.rs and
//! launcher/ui/src/core/data/). Read from the config folder (read-only: the
//! daemon is the only writer, except the weather cache), or the sample data of
//! launcher/ui/src/core/data/sample.ts in offline mode.

use std::path::{Component, Path};
use std::rc::Rc;

use chrono::Local;
use launcher_core::apps::{AppEntry, IconRef, RowOrder, TileBackground};
use launcher_core::config::ConfigPaths;
use launcher_core::icons::picture::{self, VisibleBox};
use launcher_core::protocol::{ConnectionKind, NetworkStatus, NowPlaying, signal_bars};
use launcher_core::weather::{UiWeather, WeatherKind};
use slint::{Color, ComponentHandle, Image, ModelRc, SharedString, VecModel};

use crate::icons::{self, WeatherInk};
use crate::{AppWindow, DayData, HomeData, RowData, TileData, Tokens};

/// What choosing a tile does (core/actions.ts): start an app, or open a screen.
#[derive(Clone, Debug, PartialEq)]
pub enum TileAction {
    App,
    Screen(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum TileIcon {
    Monogram(String),
    Symbol(String),
    /// A picture file (the icon cache).
    Picture(std::path::PathBuf),
}

/// A tile's colours: the app's own, or the skin's surface and text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TileColors {
    /// The app's own colour; its label is the tile label token (light or
    /// dark) that reads better on it, chosen when the tile is drawn.
    Own {
        face: Color,
    },
    Plain,
    /// Sample data: the token colours of launcher/ui/src/theme/tokens.css.
    Sample {
        face: SampleColor,
        fg: SampleColor,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SampleColor {
    Tile1,
    Tile2,
    Tile3,
    Tile3Text,
    Action,
    Text,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub id: String,
    pub name: String,
    pub icon: TileIcon,
    pub colors: TileColors,
    pub action: TileAction,
    pub running: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub tiles: Vec<Tile>,
    /// Most used first (rows.json `order`): re-sorted when home starts again
    /// from its first item, never while the person moves through the row.
    pub most_used: bool,
}

fn sample_app(id: &str, name: &str, letters: &str, face: SampleColor, fg: SampleColor) -> Tile {
    Tile {
        id: id.into(),
        name: name.into(),
        icon: TileIcon::Monogram(letters.into()),
        colors: TileColors::Sample { face, fg },
        action: TileAction::App,
        running: false,
    }
}

fn sample_action(id: &str, name: &str, symbol: &str, screen: &str) -> Tile {
    Tile {
        id: id.into(),
        name: name.into(),
        icon: TileIcon::Symbol(symbol.into()),
        colors: TileColors::Sample { face: SampleColor::Action, fg: SampleColor::Text },
        action: TileAction::Screen(screen.into()),
        running: false,
    }
}

/// launcher/ui/src/core/data/sample.ts `sampleRows`.
pub fn sample_rows() -> Vec<Row> {
    use SampleColor::*;
    vec![
        Row {
            id: "watch".into(),
            title: "Watch".into(),
            tiles: vec![
                sample_app("stremio", "Stremio", "St", Tile1, Text),
                sample_app("roku", "The Roku Channel", "R", Tile2, Text),
                sample_app("youtube", "YouTube", "Yt", Tile3, Tile3Text),
                sample_action("settings", "Settings", "settings", "settings"),
            ],
            most_used: false,
        },
        Row {
            id: "make-it-yours".into(),
            title: "Make it yours".into(),
            tiles: vec![
                sample_action("add-app", "Add an app", "add", "addApp"),
                sample_action("add-row", "Add a row", "add-row", "addRow"),
                sample_action("wallpaper", "Wallpaper", "picture", "wallpaper"),
                sample_action("themes", "Themes", "themes", "themes"),
            ],
            most_used: false,
        },
    ]
}

/// The sample's launch history (offline mode, demos and screenshots), as
/// the daemon would keep it in launches.json: YouTube most used, The Roku
/// Channel opened last.
pub fn sample_launches() -> launcher_core::apps::LaunchCounts {
    launcher_core::apps::LaunchCounts {
        schema: 1,
        counts: [("youtube", 12), ("stremio", 7), ("roku", 3)].into_iter().map(|(id, n)| (id.to_string(), n)).collect(),
        recent: ["roku", "youtube", "stremio"].map(String::from).to_vec(),
    }
}

/// What offline mode keeps of rows.json, changed as the daemon would by the
/// messages the UI sends (`recentRow`, `setRowOrder`).
#[derive(Clone, Debug, Default)]
pub struct SampleRowsState {
    pub recent_on: bool,
    /// Rows in "Most used first" order.
    pub most_used: std::collections::BTreeSet<String>,
}

impl SampleRowsState {
    /// Applies a message the daemon would write to rows.json for.
    pub fn apply(&mut self, message: &launcher_core::protocol::UiMessage) {
        use launcher_core::protocol::UiMessage;
        match message {
            UiMessage::RecentRow { on } => self.recent_on = *on,
            UiMessage::SetRowOrder { row_id, order } => {
                if *order == RowOrder::MostUsed {
                    self.most_used.insert(row_id.clone());
                } else {
                    self.most_used.remove(row_id);
                }
            }
            _ => {}
        }
    }

    /// The sample rows with this state and the sample history applied (what
    /// `config_rows` gives for the daemon's files): app tiles of a most-used
    /// row sorted by use, other tiles kept in their places.
    pub fn rows(&self) -> ConfigRows {
        let counts = sample_launches();
        let mut rows = sample_rows();
        for row in rows.iter_mut().filter(|r| self.most_used.contains(&r.id)) {
            row.most_used = true;
            let slots: Vec<usize> = (0..row.tiles.len()).filter(|&i| row.tiles[i].action == TileAction::App).collect();
            let mut apps: Vec<Tile> = slots.iter().map(|&i| row.tiles[i].clone()).collect();
            apps.sort_by_key(|t| std::cmp::Reverse(counts.count(&t.id)));
            for (slot, tile) in slots.into_iter().zip(apps) {
                row.tiles[slot] = tile;
            }
        }
        ConfigRows {
            rows,
            broken: Vec::new(),
            recent_on: self.recent_on,
            recent: if self.recent_on { counts.recent } else { Vec::new() },
        }
    }
}

/// The automatic Recently used row's ID: never a rows.json ID (those are
/// `a-z0-9-` only), so it cannot clash with a row of the person's.
pub const RECENT_ROW: &str = "~recent";
/// How many apps the Recently used row shows.
pub const RECENT_SHOWN: usize = 8;

/// The rows from the config folder, and what the Recently used row needs.
pub struct ConfigRows {
    pub rows: Vec<Row>,
    /// App files that could not be read (listed, never fatal).
    pub broken: Vec<String>,
    /// rows.json `recentlyUsed`.
    pub recent_on: bool,
    /// launches.json `recent`, newest first (empty when the row is off).
    pub recent: Vec<String>,
}

/// The rows from the config folder (home.rs `load_home`).
pub fn config_rows(paths: &ConfigPaths) -> Result<ConfigRows, String> {
    let (apps, broken) = paths.load_apps().map_err(|e| e.to_string())?;
    let mut rows = paths.load_rows(&apps).map_err(|e| e.to_string())?;
    // Order by use and Recently used: launches.json, read only (the daemon writes it).
    let wants_counts = rows.recently_used || rows.rows.iter().any(|r| r.order == RowOrder::MostUsed);
    // A file that does not read sorts nothing (the daemon logs it and leaves it alone).
    let counts = if wants_counts { paths.load_launches().unwrap_or_default() } else { Default::default() };
    if rows.rows.iter().any(|r| r.order == RowOrder::MostUsed) {
        for row in &mut rows.rows {
            row.apps = row.ordered_apps(&counts);
        }
    }
    let recent = if rows.recently_used { counts.recent } else { Vec::new() };
    Ok(ConfigRows {
        rows: build_rows(&apps, &rows.rows, &paths.icons_dir()),
        broken,
        recent_on: rows.recently_used,
        recent,
    })
}

pub fn build_rows(apps: &[AppEntry], rows: &[launcher_core::apps::Row], icons_dir: &Path) -> Vec<Row> {
    let mut out: Vec<Row> = rows
        .iter()
        .map(|row| Row {
            id: row.id.clone(),
            title: row.title.clone(),
            most_used: row.order == RowOrder::MostUsed,
            tiles: row
                .apps
                .iter()
                .filter_map(|id| apps.iter().find(|a| &a.id == id))
                .map(|a| app_tile(a, icons_dir))
                .collect(),
        })
        .collect();
    if out.is_empty() {
        out.push(Row { id: "watch".into(), title: "Watch".into(), tiles: Vec::new(), most_used: false });
    }
    // Settings is always reachable from the first row (behind the admin code).
    out[0].tiles.push(Tile {
        id: "settings".into(),
        name: "Settings".into(),
        icon: TileIcon::Symbol("settings".into()),
        colors: TileColors::Plain,
        action: TileAction::Screen("settings".into()),
        running: false,
    });
    out
}

fn app_tile(app: &AppEntry, icons_dir: &Path) -> Tile {
    let resolved = app.icon.resolved.as_ref();
    let picture = |file: &str| {
        let path = icons_dir.join(file.trim_start_matches('/'));
        (safe_relative(file) && path.is_file()).then_some(TileIcon::Picture(path))
    };
    let icon = match &app.icon.custom {
        Some(IconRef::Cached { file }) => picture(file),
        // The bundled set is the icons screen's; until it is drawn, a monogram.
        Some(_) => None,
        None => resolved.and_then(|r| picture(&r.file)),
    }
    .unwrap_or_else(|| monogram(&app.name));
    let own = match &app.tile.background {
        TileBackground::Color { color } => Some(color.clone()),
        TileBackground::Auto => resolved.and_then(|r| r.dominant_color.clone()),
    };
    let colors = match own {
        Some(c) => TileColors::Own { face: crate::skin::color(&c) },
        None => TileColors::Plain,
    };
    Tile { id: app.id.clone(), name: app.name.clone(), icon, colors, action: TileAction::App, running: false }
}

/// "The Roku Channel" -> "TR"; "YouTube" -> "Y"; "🎬 Films" -> "F" (the
/// same letters as adding an app: launcher-core's `monogram_letters`).
pub fn monogram(name: &str) -> TileIcon {
    TileIcon::Monogram(launcher_core::icons::monogram_letters(name))
}

/// The tile label token, light or dark, that reads better on `face` in
/// every state the tile is drawn in (code-quality review #9: the values live
/// in the tokens only). Returns the face too: a face on which neither reaches
/// the label floor is darkened just enough for the light label.
fn readable_text(ui: &AppWindow, face: Color) -> (Color, Color) {
    let tokens = ui.global::<Tokens>();
    tile_label(face, tokens.get_tile_label_light(), tokens.get_tile_label_dark(), &tile_states(ui))
}

/// The states a home tile is drawn in, from the skin's tokens: the home
/// tiles' own colours, whichever screen shows (second review of 12 December,
/// #2: the Tiles colour picker and a tile built while a system screen is on
/// top read the system palette through `color-surface`). The row's surface
/// is translucent over the page, so the backdrop is the two together.
fn tile_states(ui: &AppWindow) -> TileStates {
    let tokens = ui.global::<Tokens>();
    TileStates {
        backdrop: over(tokens.get_skin_color_surface(), tokens.get_skin_color_background()),
        rest_opacity: tokens.get_unfocused_opacity(),
        lift: ui.global::<crate::LivingRoomTokens>().get_focus_lift(),
        brighten: tokens.get_skin_color_text().with_alpha(tokens.get_focus_lift_brighten()),
    }
}

/// What a tile colour will look like on home, for the Tiles colour picker
/// (review of 12 December, #10): the face as drawn (darkened when it must
/// be), its label, and the label's worst contrast over the tile's states.
pub fn tile_as_drawn(ui: &AppWindow, face: Color) -> (Color, Color, f64) {
    let (shown, label) = readable_text(ui, face);
    (shown, label, worst_contrast(shown, label, &tile_states(ui)))
}

/// Rule 8: a tile's name is an interactive label, at least 4.5:1 on its face.
pub const TILE_LABEL_CONTRAST: f64 = 4.5;

/// How a tile is drawn besides its plain face (Living Room, design audit of
/// 12 December 2026): resting tiles step back (their opacity over the row's
/// backdrop), the focused tile gets the lift and, in the lift focus style,
/// the brighten as well.
pub struct TileStates {
    pub backdrop: Color,
    pub rest_opacity: f32,
    pub lift: Color,
    pub brighten: Color,
}

/// `top` (with its alpha) over the opaque `bottom`.
fn over(top: Color, bottom: Color) -> Color {
    let a = f32::from(top.alpha()) / 255.0;
    let ch = |t: u8, b: u8| (f32::from(t) * a + f32::from(b) * (1.0 - a)).round() as u8;
    Color::from_rgb_u8(ch(top.red(), bottom.red()), ch(top.green(), bottom.green()), ch(top.blue(), bottom.blue()))
}

/// The worst contrast of `label` on `face` over the states the tile has:
/// resting (both faded over the backdrop), plain, and focused (lift, then
/// brighten).
fn worst_contrast(face: Color, label: Color, s: &TileStates) -> f64 {
    let fade = |c: Color| over(c.with_alpha(s.rest_opacity), s.backdrop);
    let focused = over(s.brighten, over(s.lift, face));
    let contrast = crate::style::contrast;
    contrast(fade(face), fade(label)).min(contrast(face, label)).min(contrast(focused, label))
}

/// The label (light or dark) with the better worst contrast, the same in
/// every state (the audit saw a label change colour between tiles of one
/// hue, not between states, so the choice is per face and fixed). When
/// neither reaches the floor, the face darkens towards black in small steps
/// until the light label does: a mid tone has no readable label otherwise.
pub fn tile_label(face: Color, light: Color, dark: Color, s: &TileStates) -> (Color, Color) {
    let pick = |f: Color| {
        let (l, d) = (worst_contrast(f, light, s), worst_contrast(f, dark, s));
        if d > l { (dark, d) } else { (light, l) }
    };
    let (label, worst) = pick(face);
    if worst >= TILE_LABEL_CONTRAST {
        return (face, label);
    }
    let mut darker = face;
    for step in 1..=20 {
        let k = 1.0 - f32::from(step as u8) * 0.05;
        let ch = |v: u8| (f32::from(v) * k).round() as u8;
        darker = Color::from_rgb_u8(ch(face.red()), ch(face.green()), ch(face.blue()));
        if worst_contrast(darker, light, s) >= TILE_LABEL_CONTRAST {
            break;
        }
    }
    (darker, light)
}

/// Graphics (a tile's glyph) need 3:1 against what is behind them (WCAG 1.4.11).
pub const GLYPH_CONTRAST: f64 = 3.0;

/// The plate behind a bare glyph (`plates`: faint, light, dark, each drawn
/// over the tile's face): the faint one when the glyph already stands out from
/// the tile, else the light or dark one, whichever the glyph stands out on
/// more (review of the README pictures, 12 December 2026: Spotify's green on
/// its green tile, Netflix's red on red). The glyph is judged by its darker
/// and lighter inks, in every state the tile is drawn in (second review, #7).
pub fn icon_plate(face: Color, inks: [Color; 2], plates: [Color; 3], s: &TileStates) -> Color {
    let on = |plate: Color| inks.iter().map(|&ink| glyph_contrast(ink, plate, face, s)).fold(f64::MAX, f64::min);
    let [faint, light, dark] = plates;
    if on(faint) >= GLYPH_CONTRAST {
        faint
    } else if on(dark) >= on(light) {
        dark
    } else {
        light
    }
}

/// The worst contrast of a glyph's `ink` on its `plate` over the tile's
/// states: resting (all faded over the backdrop), plain, and focused (the
/// lift and brighten under the plate).
fn glyph_contrast(ink: Color, plate: Color, face: Color, s: &TileStates) -> f64 {
    let fade = |c: Color| over(c.with_alpha(s.rest_opacity), s.backdrop);
    let behind = over(plate, face);
    let focused = over(plate, over(s.brighten, over(s.lift, face)));
    let contrast = crate::style::contrast;
    contrast(fade(ink), fade(behind)).min(contrast(ink, behind)).min(contrast(ink, focused))
}

/// A relative path inside the config folder: no `..`, no drive, no root.
fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && !path.contains(':')
        && Path::new(path).components().all(|c| matches!(c, Component::Normal(_)))
}

fn sample_color(ui: &AppWindow, c: SampleColor) -> Color {
    let t = ui.global::<Tokens>();
    match c {
        SampleColor::Tile1 => t.get_sample_tile_1(),
        SampleColor::Tile2 => t.get_sample_tile_2(),
        SampleColor::Tile3 => t.get_sample_tile_3(),
        SampleColor::Tile3Text => t.get_sample_tile_3_text(),
        SampleColor::Action => t.get_sample_tile_action(),
        SampleColor::Text => t.get_sample_tile_text(),
    }
}

fn tile_data(ui: &AppWindow, t: &Tile) -> TileData {
    let tokens = ui.global::<Tokens>();
    let (face, fg) = match t.colors {
        TileColors::Own { face } => readable_text(ui, face),
        // The skin's own colours, also when a system screen is on top while
        // the rows reload (second review of 12 December, #2).
        TileColors::Plain => (tokens.get_skin_color_surface_strong(), tokens.get_skin_color_text()),
        TileColors::Sample { face, fg } => (sample_color(ui, face), sample_color(ui, fg)),
    };
    let mut visible = None;
    let (kind, letters, icon) = match &t.icon {
        TileIcon::Monogram(l) => (0, l.clone(), Image::default()),
        TileIcon::Symbol(name) => (1, String::new(), icons::symbol(name).map(|s| icons::image(&s)).unwrap_or_default()),
        TileIcon::Picture(path) => match Image::load_from_path(path) {
            Ok(img) => {
                visible = visible_box_of(path);
                (2, String::new(), img)
            }
            Err(_) => match monogram(&t.name) {
                TileIcon::Monogram(l) => (0, l, Image::default()),
                _ => (0, String::new(), Image::default()),
            },
        },
    };
    TileData {
        id: t.id.as_str().into(),
        name: t.name.as_str().into(),
        kind,
        letters: letters.into(),
        icon,
        clip_x: visible.map_or(0, |v| v.x as i32),
        clip_y: visible.map_or(0, |v| v.y as i32),
        clip_side: visible.map_or(0, |v| v.side as i32),
        bare: visible.is_some_and(|v| v.bare),
        plate: visible.filter(|v| v.bare).map_or(Color::default(), |v| {
            let lr = ui.global::<crate::LivingRoomTokens>();
            icon_plate(
                face,
                v.inks.map(|[r, g, b]| Color::from_rgb_u8(r, g, b)),
                [lr.get_icon_plate(), lr.get_icon_plate_light(), lr.get_icon_plate_dark()],
                &tile_states(ui),
            )
        }),
        face,
        fg,
        running: t.running,
        group_start: false,
    }
}

/// Each tile picture's visible square, with the file's change time it was
/// worked out for.
type VisibleCache = std::collections::HashMap<std::path::PathBuf, (Option<std::time::SystemTime>, Option<VisibleBox>)>;

thread_local! {
    /// Worked out once per file and change time: the screens are rebuilt
    /// often, the pictures rarely change.
    static VISIBLE: std::cell::RefCell<VisibleCache> = std::cell::RefCell::new(VisibleCache::new());
}

/// The visible square of the tile picture at `path` (`None`: it does not
/// read, or nothing in it is visible; the tile then draws it whole).
fn visible_box_of(path: &Path) -> Option<VisibleBox> {
    let changed = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    if let Some(found) = VISIBLE.with(|v| v.borrow().get(path).filter(|(at, _)| *at == changed).map(|(_, b)| *b)) {
        return found;
    }
    let found =
        std::fs::read(path).ok().and_then(|bytes| picture::decode(&bytes).ok()).and_then(|p| picture::visible_box(&p));
    VISIBLE.with(|v| v.borrow_mut().insert(path.to_path_buf(), (changed, found)));
    found
}

/// Writes every row into HomeData.rows.
/// Order by use while the person is at home: a most-used row that was already
/// most-used keeps the order it shows now when the rows are read again (a rename,
/// a new tile), so tiles never move under the focus. Its app tiles take the
/// places they had; new ones go after them; other tiles (Settings) keep their
/// slots. A row just switched to Most used first is left sorted, so the choice
/// shows at once. Home starting again reads the rows fresh and sorts them.
pub fn keep_most_used_order(old: &[Row], new: &mut [Row]) {
    for row in new.iter_mut().filter(|r| r.most_used) {
        let Some(before) = old.iter().find(|o| o.id == row.id && o.most_used) else { continue };
        let slots: Vec<usize> = (0..row.tiles.len()).filter(|&i| row.tiles[i].action == TileAction::App).collect();
        let mut apps: Vec<(usize, Tile)> = slots
            .iter()
            .enumerate()
            .map(|(n, &i)| {
                let was = before.tiles.iter().position(|t| t.action == TileAction::App && t.id == row.tiles[i].id);
                (was.unwrap_or(before.tiles.len() + n), row.tiles[i].clone())
            })
            .collect();
        apps.sort_by_key(|(key, _)| *key);
        for (&slot, (_, tile)) in slots.iter().zip(apps) {
            row.tiles[slot] = tile;
        }
    }
}

pub fn show_rows(ui: &AppWindow, rows: &[Row]) {
    ui.global::<HomeData>().set_rows(rows_model(ui, rows));
}

/// A Slint model of these rows (a shell filters them first).
pub fn rows_model(ui: &AppWindow, rows: &[Row]) -> ModelRc<RowData> {
    let model: Vec<RowData> = rows
        .iter()
        .map(|r| {
            let tiles: Vec<TileData> = r.tiles.iter().map(|t| tile_data(ui, t)).collect();
            RowData {
                id: r.id.as_str().into(),
                title: r.title.as_str().into(),
                tiles: ModelRc::from(Rc::new(VecModel::from(tiles))),
            }
        })
        .collect();
    ModelRc::from(Rc::new(VecModel::from(model)))
}

/// launcher/ui/src/core/data/sample.ts `sampleWeather` (34 °F, partly cloudy).
pub fn sample_weather() -> UiWeather {
    use launcher_core::weather::{UiDay, UiNow};
    let today = Local::now().date_naive();
    let days = [
        (WeatherKind::PartlyCloudy, 38, 27),
        (WeatherKind::Clear, 41, 30),
        (WeatherKind::Rain, 36, 29),
        (WeatherKind::Snow, 33, 24),
        (WeatherKind::Clear, 39, 28),
    ];
    UiWeather {
        place: "Sample town".into(),
        unit: "F".into(),
        now: UiNow { temperature: 34, kind: WeatherKind::PartlyCloudy, description: "Partly cloudy".into() },
        days: days
            .iter()
            .enumerate()
            .map(|(i, (kind, high, low))| UiDay {
                date: (today + chrono::Duration::days(i as i64)).format("%Y-%m-%d").to_string(),
                kind: *kind,
                high: *high,
                low: *low,
            })
            .collect(),
        fetched_at: String::new(),
        stale: false,
        attribution: launcher_core::weather::ATTRIBUTION.into(),
    }
}

/// Why home has no weather yet, in words (Saturday item 11: the brother saw
/// "once the TV is online" while online, and looked for a location setting).
/// Tenfoot uses no Windows location: only the town chosen in Settings.
pub fn weather_note(town: Option<bool>, online: Option<bool>) -> &'static str {
    match (town, online) {
        (Some(false), _) => "Choose your town in Settings, General, to see the weather here.",
        (_, Some(false)) => "The weather will show here once the TV is online.",
        (Some(true), Some(true)) => "The weather service did not answer. Tenfoot tries again every 30 minutes.",
        _ => "The weather will show here soon.",
    }
}

fn day_date(d: &launcher_core::weather::UiDay) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(&d.date, "%Y-%m-%d").ok()
}

/// The forecast from `today` on: a forecast kept while the TV was offline
/// still holds past days, which must not show as today or later.
pub fn current_days(
    days: &[launcher_core::weather::UiDay],
    today: chrono::NaiveDate,
) -> &[launcher_core::weather::UiDay] {
    let start = days.iter().position(|d| day_date(d).is_none_or(|date| date >= today)).unwrap_or(days.len());
    &days[start..]
}

/// "Partly cloudy. High 38°, low 27°", with today's high and low only; just
/// the conditions when the forecast has no day for today.
pub fn forecast_summary(w: &UiWeather, today: chrono::NaiveDate) -> String {
    match w.days.iter().find(|d| day_date(d) == Some(today)) {
        Some(d) => format!("{}. High {}°, low {}°", w.now.description, d.high, d.low),
        None => w.now.description.clone(),
    }
}

/// Writes the weather card's data; the icons are drawn in `ink` (the skin's
/// text colour and the shell's sun and rain colours).
pub fn show_weather(ui: &AppWindow, weather: Option<&UiWeather>, ink: &WeatherInk) {
    let home = ui.global::<HomeData>();
    home.set_credit(launcher_core::weather::ATTRIBUTION.into());
    let Some(w) = weather else {
        home.set_has_weather(false);
        return;
    };
    let today = Local::now().date_naive();
    let days: Vec<DayData> = current_days(&w.days, today)
        .iter()
        .map(|d| {
            let date = chrono::NaiveDate::parse_from_str(&d.date, "%Y-%m-%d").ok();
            let name = match date {
                Some(date) if date == today => "Today".to_string(),
                Some(date) => date.format("%a").to_string(),
                None => String::new(),
            };
            DayData {
                name: name.into(),
                condition: icons::condition(d.kind).into(),
                icon: icons::image(&icons::weather(d.kind, ink)),
                high: format!("{}°", d.high).into(),
                low: format!("{}°", d.low).into(),
            }
        })
        .collect();
    let summary = forecast_summary(w, today);
    home.set_now_icon(icons::image(&icons::weather(w.now.kind, ink)));
    home.set_temperature(format!("{}°{}", w.now.temperature, w.unit).into());
    home.set_summary(summary.into());
    home.set_condition(w.now.description.to_lowercase().into());
    home.set_days(ModelRc::from(Rc::new(VecModel::from(days))));
    home.set_credit(w.attribution.as_str().into());
    home.set_stale(w.stale);
    home.set_has_weather(true);
}

/// "7:24", "PM", "Sunday, December 6".
pub fn clock() -> (SharedString, SharedString, SharedString) {
    let now = Local::now();
    (
        now.format("%-I:%M").to_string().into(),
        now.format("%p").to_string().into(),
        now.format("%A, %B %-d").to_string().into(),
    )
}

pub fn show_clock(ui: &AppWindow) {
    let home = ui.global::<HomeData>();
    let (time, period, date) = clock();
    home.set_time(time);
    home.set_period(period);
    home.set_date(date);
    home.set_date_short(Local::now().format("%a, %b %-d").to_string().into());
}

/// The status icons, in white (tinted where they are drawn).
pub fn show_icons(ui: &AppWindow) {
    let home = ui.global::<HomeData>();
    show_network(ui, None);
    home.set_gear_icon(icons::image(&icons::gear()));
    home.set_usb_icon(icons::image(&icons::usb()));
    home.set_warning_icon(icons::image(&icons::warning()));
}

/// The home chip for a network status: (icon, words on the chip, what a
/// screen reader says, warning colour). `None`: no `network` message yet.
pub fn network_chip(status: Option<&NetworkStatus>) -> (String, &'static str, String, bool) {
    let (icon, link) = network_words(status);
    let Some(s) = status else { return (icon, "", "Network".into(), false) };
    match (s.kind, s.internet) {
        (ConnectionKind::None, _) => (icon, "Not connected", format!("Network: {link}"), true),
        (_, true) => (icon, "", format!("Network: {link}"), false),
        (_, false) => (icon, "No internet", format!("Network: {link}, no internet"), true),
    }
}

/// The connection's icon and how it is linked, in lower case ("connected to
/// Home", "connected by cable", "not connected"; empty while unknown). The
/// home chip and the Network screen both say it from here (code-quality
/// review #10), so their words and icons cannot drift apart.
pub fn network_words(status: Option<&NetworkStatus>) -> (String, String) {
    let Some(s) = status else { return (icons::network(), String::new()) };
    match s.kind {
        ConnectionKind::Wired => (icons::wired(), "connected by cable".into()),
        ConnectionKind::Wifi => (
            icons::wifi(signal_bars(s.signal.unwrap_or(0))),
            match &s.ssid {
                Some(name) => format!("connected to {name}"),
                None => "connected by Wi-Fi".into(),
            },
        ),
        ConnectionKind::None => (icons::offline(), "not connected".into()),
    }
}

/// The connection in one word, for a chip that would otherwise be an icon
/// alone (design audit, 12 December 2026: a bare glyph is not clear from
/// the sofa): "Wi-Fi", "Cable", "Offline", or "Network" while unknown.
pub fn network_word(status: Option<&NetworkStatus>) -> &'static str {
    match status.map(|s| s.kind) {
        None => "Network",
        Some(ConnectionKind::Wired) => "Cable",
        Some(ConnectionKind::Wifi) => "Wi-Fi",
        Some(ConnectionKind::None) => "Offline",
    }
}

/// The home chips' network state (the daemon's `network` message).
pub fn show_network(ui: &AppWindow, status: Option<&NetworkStatus>) {
    let (icon, text, label, warning) = network_chip(status);
    let home = ui.global::<HomeData>();
    home.set_network_word(network_word(status).into());
    home.set_network_icon(icons::image(&icon));
    home.set_network_text(text.into());
    home.set_network_label(label.into());
    home.set_network_warning(warning);
    home.set_online(status.is_none_or(|s| s.internet));
}

/// The album art the daemon wrote, if it is a picture in `art_dir` (the
/// daemon's `<config>/cache/now-playing/`): a path from anywhere else is not read.
fn art_in(art: Option<&str>, art_dir: Option<&Path>) -> Option<Image> {
    let path = Path::new(art?);
    let dir = art_dir?;
    let inside = path.parent() == Some(dir)
        && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg"))
        && path.components().all(|c| matches!(c, Component::Prefix(_) | Component::RootDir | Component::Normal(_)));
    if !inside {
        return None;
    }
    Image::load_from_path(path).ok()
}

/// The now-playing card (the daemon's `nowPlaying`): `None` hides it.
/// `art_dir` is where the daemon keeps the album art.
pub fn show_now_playing(ui: &AppWindow, session: Option<&NowPlaying>, art_dir: Option<&Path>) {
    let g = ui.global::<crate::NowPlaying>();
    POSITION.with(|p| p.set(session.and_then(Position::of)));
    catch_up_position(ui);
    let Some(s) = session else {
        g.set_shown(false);
        g.set_has_art(false);
        g.set_art(Image::default());
        return;
    };
    let title = s.title.clone().unwrap_or_default();
    let artist = s.artist.clone().unwrap_or_default();
    let spoken = if artist.is_empty() { title.clone() } else { format!("{title} by {artist}") };
    let art = art_in(s.art.as_deref(), art_dir);
    g.set_source(crate::screens::now_playing::source_name(s.source.as_deref().unwrap_or("")).into());
    g.set_title(title.into());
    g.set_artist(artist.into());
    g.set_spoken(spoken.into());
    g.set_has_art(art.is_some());
    g.set_art(art.unwrap_or_default());
    g.set_playing(s.playing);
    g.set_can_play_pause(s.can_play_pause);
    g.set_can_next(s.can_next);
    g.set_can_previous(s.can_previous);
    g.set_shown(true);
}

/// The song's position as the daemon last said it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub position_ms: u64,
    pub duration_ms: u64,
    /// When the player said so (unix ms).
    pub at_unix_ms: Option<u64>,
    pub playing: bool,
}

impl Position {
    /// `None` when the session gives no position or no length.
    pub fn of(s: &NowPlaying) -> Option<Position> {
        let duration_ms = s.duration_ms.filter(|d| *d > 0)?;
        Some(Position { position_ms: s.position_ms?, duration_ms, at_unix_ms: s.position_at, playing: s.playing })
    }

    /// Where the song is at `now_unix_ms`: while playing, counted on from
    /// when the player said; paused, where it was. Never past the end.
    pub fn at(&self, now_unix_ms: u64) -> u64 {
        let since = match (self.playing, self.at_unix_ms) {
            (true, Some(at)) => now_unix_ms.saturating_sub(at),
            _ => 0,
        };
        self.position_ms.saturating_add(since).min(self.duration_ms)
    }
}

/// A position the player gave without a time counts from when it came
/// (review finding 3): kept with the session, so a redraw (coming home, an
/// app starting) counts on instead of snapping back to where it came.
pub fn anchor_position(mut s: NowPlaying, now_unix_ms: u64) -> NowPlaying {
    if s.position_ms.is_some() && s.position_at.is_none() {
        s.position_at = Some(now_unix_ms);
    }
    s
}

thread_local! {
    /// The last position the daemon gave (the UI thread's).
    static POSITION: std::cell::Cell<Option<Position>> = const { std::cell::Cell::new(None) };
}

pub fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Puts the song's position, counted on to now, in the `NowPlaying` global
/// and starts its count again. A progress line counts only while it shows,
/// so a screen with one calls this when it shows (time spent elsewhere).
pub fn catch_up_position(ui: &AppWindow) {
    let g = ui.global::<crate::NowPlaying>();
    let ms = |v: u64| i32::try_from(v).unwrap_or(i32::MAX);
    match POSITION.with(std::cell::Cell::get) {
        Some(p) => {
            g.set_position_ms(ms(p.at(now_unix_ms())));
            g.set_duration_ms(ms(p.duration_ms));
        }
        None => {
            g.set_position_ms(0);
            g.set_duration_ms(0);
        }
    }
    g.set_since_ms(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str) -> Tile {
        Tile {
            id: id.into(),
            name: id.into(),
            icon: TileIcon::Monogram(id.into()),
            colors: TileColors::Plain,
            action: TileAction::App,
            running: false,
        }
    }

    fn ids(row: &Row) -> Vec<&str> {
        row.tiles.iter().map(|t| t.id.as_str()).collect()
    }

    #[test]
    fn a_most_used_row_keeps_its_order_until_home_starts_again() {
        let settings = Tile { action: TileAction::Screen("settings".into()), id: "settings".into(), ..app("settings") };
        let row =
            |tiles: Vec<Tile>, most_used: bool| Row { id: "watch".into(), title: "Watch".into(), tiles, most_used };
        let old = [row(vec![app("a"), app("b"), settings.clone()], true)];
        // Read again, sorted by the new counts, with a new tile and one removed.
        let mut new = [row(vec![app("c"), app("b"), settings.clone()], true)];
        keep_most_used_order(&old, &mut new);
        assert_eq!(
            ids(&new[0]),
            ["b", "c", "settings"],
            "known tiles first, in their old order; Settings keeps its slot"
        );

        // Just switched to Most used first: the sorted order shows at once.
        let old = [row(vec![app("a"), app("b")], false)];
        let mut new = [row(vec![app("b"), app("a")], true)];
        keep_most_used_order(&old, &mut new);
        assert_eq!(ids(&new[0]), ["b", "a"]);

        // A row in its own order is never touched.
        let old = [row(vec![app("a"), app("b")], true)];
        let mut new = [row(vec![app("b"), app("a")], false)];
        keep_most_used_order(&old, &mut new);
        assert_eq!(ids(&new[0]), ["b", "a"]);
    }

    /// Several new tiles all go after the known ones, in the order they came,
    /// wherever the new counts put them.
    #[test]
    fn new_tiles_in_a_most_used_row_go_after_the_known_ones() {
        let row =
            |tiles: Vec<Tile>, most_used: bool| Row { id: "watch".into(), title: "Watch".into(), tiles, most_used };
        let old = [row(vec![app("a"), app("b"), app("c")], true)];
        let mut new = [row(vec![app("x"), app("a"), app("y"), app("b"), app("c")], true)];
        keep_most_used_order(&old, &mut new);
        assert_eq!(ids(&new[0]), ["a", "b", "c", "x", "y"]);
    }

    #[test]
    fn a_position_without_a_time_counts_from_when_it_came() {
        let song = NowPlaying {
            playing: true,
            position_ms: Some(60_000),
            duration_ms: Some(200_000),
            position_at: None,
            ..NowPlaying::default()
        };
        let anchored = anchor_position(song.clone(), 1_000_000);
        assert_eq!(anchored.position_at, Some(1_000_000), "the time it came");
        // A redraw 5 s later counts on; it never snaps back to where it came.
        assert_eq!(Position::of(&anchored).expect("a position").at(1_005_000), 65_000);
        // The player's own time is kept, and no position stays none.
        let timed = NowPlaying { position_at: Some(900_000), ..song.clone() };
        assert_eq!(anchor_position(timed, 1_000_000).position_at, Some(900_000));
        let none = NowPlaying { position_ms: None, ..song };
        assert_eq!(anchor_position(none, 1_000_000).position_at, None);
    }

    #[test]
    fn the_position_counts_on_while_playing_and_stops_at_the_end() {
        let song = NowPlaying {
            playing: true,
            position_ms: Some(60_000),
            duration_ms: Some(200_000),
            position_at: Some(1_000_000),
            ..NowPlaying::default()
        };
        let p = Position::of(&song).expect("a position");
        assert_eq!(p.at(1_000_000), 60_000);
        assert_eq!(p.at(1_005_000), 65_000, "5 s later");
        assert_eq!(p.at(999_000), 60_000, "a clock behind the player's: no going back");
        assert_eq!(p.at(9_000_000), 200_000, "never past the end");
        let paused = Position::of(&NowPlaying { playing: false, ..song.clone() }).unwrap();
        assert_eq!(paused.at(1_005_000), 60_000, "paused: where it was");
        let no_time = Position::of(&NowPlaying { position_at: None, ..song.clone() }).unwrap();
        assert_eq!(no_time.at(1_005_000), 60_000);
        assert_eq!(Position::of(&NowPlaying { duration_ms: None, ..song.clone() }), None);
        assert_eq!(Position::of(&NowPlaying { duration_ms: Some(0), ..song.clone() }), None);
        assert_eq!(Position::of(&NowPlaying { position_ms: None, ..song }), None);
    }

    #[test]
    fn album_art_is_read_only_from_the_cache_folder() {
        let dir = std::env::temp_dir().join(format!("tenfoot-art-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("art-1.jpg");
        // A 1 x 1 PNG, made a JPEG as the daemon writes them.
        const PNG: [u8; 67] = [
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
            0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00,
            0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D,
            0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        std::fs::write(&file, launcherd::media::small_art(&PNG).expect("a JPEG")).unwrap();
        let elsewhere = std::env::temp_dir().join("art-1.jpg");
        assert!(art_in(file.to_str(), Some(&dir)).is_some());
        assert!(art_in(file.to_str(), None).is_none(), "no config folder: no picture");
        assert!(art_in(elsewhere.to_str(), Some(&dir)).is_none());
        assert!(art_in(dir.join("..").join("art-1.jpg").to_str(), Some(&dir)).is_none());
        assert!(art_in(dir.join("art-1.txt").to_str(), Some(&dir)).is_none());
        std::fs::copy(&file, dir.join("art-2.png")).unwrap();
        assert!(art_in(dir.join("art-2.png").to_str(), Some(&dir)).is_none(), "only the daemon's own .jpg");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_is_always_on_the_first_row() {
        let rows = build_rows(&[], &[], Path::new("."));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].tiles.last().map(|t| t.id.as_str()), Some("settings"));
        assert_eq!(rows[0].tiles[0].action, TileAction::Screen("settings".into()));
    }

    #[test]
    fn monograms_take_two_initials() {
        assert_eq!(monogram("The Roku Channel"), TileIcon::Monogram("TR".into()));
        assert_eq!(monogram("YouTube"), TileIcon::Monogram("Y".into()));
        // An emoji is not a letter (it drew as a colour glyph on the plate).
        assert_eq!(monogram("🎬 Films"), TileIcon::Monogram("F".into()));
    }

    #[test]
    fn icon_paths_stay_inside_the_cache() {
        assert!(safe_relative("auto/youtube.png"));
        assert!(!safe_relative("../secret.png"));
        assert!(!safe_relative("C:/x.png"));
        assert!(!safe_relative("/x.png"));
    }

    #[test]
    fn sample_rows_match_the_react_sample() {
        let rows = sample_rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].tiles.len(), 4);
        assert_eq!(rows[1].tiles[3].action, TileAction::Screen("themes".into()));
        assert_eq!(sample_weather().days.len(), 5);
    }
}

#[cfg(test)]
mod forecast_day_tests {
    use super::*;

    /// A forecast kept from yesterday (the TV was offline): yesterday is not
    /// shown as a day, and the summary's high and low are today's, never
    /// yesterday's.
    #[test]
    fn a_forecast_from_yesterday_starts_today() {
        let mut w = sample_weather();
        let today = Local::now().date_naive();
        let yesterday = (today - chrono::Duration::days(1)).format("%Y-%m-%d").to_string();
        w.days.insert(0, launcher_core::weather::UiDay { date: yesterday, kind: WeatherKind::Rain, high: 99, low: 88 });
        let days = current_days(&w.days, today);
        assert_eq!(days.len(), 5, "yesterday is dropped");
        assert_eq!(days[0].high, 38);
        assert_eq!(forecast_summary(&w, today), "Partly cloudy. High 38°, low 27°");
    }

    /// Every kept day is in the past: no days, and the summary says only the
    /// current conditions instead of an old high and low.
    #[test]
    fn a_forecast_with_only_past_days_shows_no_high_or_low() {
        let w = sample_weather();
        let later = Local::now().date_naive() + chrono::Duration::days(10);
        assert!(current_days(&w.days, later).is_empty());
        assert_eq!(forecast_summary(&w, later), "Partly cloudy");
    }
}

#[cfg(test)]
mod network_word_tests {
    use super::*;

    #[test]
    fn the_chip_says_how_the_tv_is_connected_in_one_word() {
        let status = |kind| NetworkStatus { kind, ssid: None, signal: None, internet: true, wifi_adapter: true };
        assert_eq!(network_word(None), "Network");
        assert_eq!(network_word(Some(&status(ConnectionKind::Wired))), "Cable");
        assert_eq!(network_word(Some(&status(ConnectionKind::Wifi))), "Wi-Fi");
        assert_eq!(network_word(Some(&status(ConnectionKind::None))), "Offline");
    }
}

#[cfg(test)]
mod tile_label_tests {
    use super::*;

    /// The Living Room's values (tokens.slint, living-room/tokens.slint).
    fn states() -> TileStates {
        TileStates {
            backdrop: Color::from_rgb_u8(0x12, 0x1a, 0x30),
            rest_opacity: 0.85,
            lift: Color::from_argb_u8(0x1a, 0xff, 0xff, 0xff),
            brighten: Color::from_argb_u8(31, 0xff, 0xff, 0xff),
        }
    }
    const LIGHT: Color = Color::from_rgb_u8(0xff, 0xff, 0xff);
    const DARK: Color = Color::from_rgb_u8(0x11, 0x11, 0x11);

    #[test]
    fn every_face_gets_a_readable_label_in_every_state() {
        let s = states();
        // Every 17th step of each channel: 4,096 faces, mid tones included.
        for r in (0..=255u16).step_by(17) {
            for g in (0..=255u16).step_by(17) {
                for b in (0..=255u16).step_by(17) {
                    let face = Color::from_rgb_u8(r as u8, g as u8, b as u8);
                    let (shown, label) = tile_label(face, LIGHT, DARK, &s);
                    let worst = worst_contrast(shown, label, &s);
                    assert!(worst >= TILE_LABEL_CONTRAST, "{face:?} -> {shown:?}: {worst:.2}");
                }
            }
        }
    }

    /// A face that needs darkening is darkened only as far as it must be:
    /// one 5 % step less and the light label would not read. Its colour
    /// stays its own rather than going to black.
    #[test]
    fn a_darkened_face_is_only_as_dark_as_it_must_be() {
        let s = states();
        let darken = |face: Color, step: u8| {
            let k = 1.0 - f32::from(step) * 0.05;
            let ch = |v: u8| (f32::from(v) * k).round() as u8;
            Color::from_rgb_u8(ch(face.red()), ch(face.green()), ch(face.blue()))
        };
        let mut darkened = 0;
        for r in (0..=255u16).step_by(17) {
            for g in (0..=255u16).step_by(17) {
                for b in (0..=255u16).step_by(17) {
                    let face = Color::from_rgb_u8(r as u8, g as u8, b as u8);
                    let (shown, label) = tile_label(face, LIGHT, DARK, &s);
                    if shown == face {
                        continue;
                    }
                    darkened += 1;
                    assert_eq!(label, LIGHT, "{face:?}: a darkened face takes the light label");
                    let step = (1..=20).find(|&n| darken(face, n) == shown);
                    let step = step.unwrap_or_else(|| panic!("{face:?} -> {shown:?} is not a 5 % step darker"));
                    assert!(step < 20, "{face:?} went to black");
                    if step > 1 {
                        let lighter = darken(face, step - 1);
                        assert!(
                            worst_contrast(lighter, LIGHT, &s) < TILE_LABEL_CONTRAST,
                            "{face:?}: darker than needed"
                        );
                    }
                }
            }
        }
        assert!(darkened > 0, "the grid has mid tones that need darkening");
    }

    #[test]
    fn a_face_that_already_reads_is_left_alone() {
        let s = states();
        // Brand colours from the README pictures: YouTube, Netflix, Stremio, Twitch, Spotify.
        for hex in [0xff1744u32, 0xc4101b, 0x6a4fd8, 0x5b3e96, 0x1db954] {
            let face = Color::from_rgb_u8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
            let (shown, _) = tile_label(face, LIGHT, DARK, &s);
            if worst_contrast(face, LIGHT, &s).max(worst_contrast(face, DARK, &s)) >= TILE_LABEL_CONTRAST {
                assert_eq!(shown, face, "{hex:06x} kept its colour");
            }
        }
    }

    #[test]
    fn the_label_is_judged_on_the_lifted_face_too() {
        let s = states();
        // Plain, white reads 4.5:1 or more here, but the lift brightens the face.
        let face = Color::from_rgb_u8(0x76, 0x76, 0x76);
        let lifted = over(s.brighten, over(s.lift, face));
        assert!(crate::style::contrast(face, LIGHT) >= 4.5);
        assert!(crate::style::contrast(lifted, LIGHT) < 4.5);
        let (shown, label) = tile_label(face, LIGHT, DARK, &s);
        assert!(worst_contrast(shown, label, &s) >= TILE_LABEL_CONTRAST);
    }
}

#[cfg(test)]
mod weather_note_tests {
    use super::weather_note;

    #[test]
    fn the_note_says_why_there_is_no_weather() {
        assert!(weather_note(Some(false), Some(true)).starts_with("Choose your town"), "no town, online");
        assert!(weather_note(Some(false), Some(false)).starts_with("Choose your town"), "the town comes first");
        assert!(weather_note(Some(true), Some(false)).contains("once the TV is online"));
        assert!(weather_note(Some(true), Some(true)).contains("did not answer"));
        assert!(weather_note(None, None).contains("soon"), "nothing known yet");
    }
}
