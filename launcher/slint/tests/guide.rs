//! The Guide home screen (the owner's picture 12) with the remote: Down
//! walks every app line in order across the sections and reaches "Add an
//! app" and "Settings", Up goes back, Home lands on the first app, the
//! focused line stays in view at every text size, and the playing app's line
//! carries the player (Right from its name; Back returns to the name). The
//! shell contract test covers the rest (every item reachable, one ring,
//! Lite, text sizes, the mouse).
//!
//!   cargo test -p tenfoot-ui --test guide
//!
//! `guide_pictures` (ignored) draws the owner's picture with their app names
//! for comparing with the design, with DEMO data where the product has none
//! yet (the song's progress and times, "Resume • The Long Coast", "Live
//! TV"). Pictures go to shots/slint/guide/ or `TENFOOT_SHOTS_DIR`.
//!
//!   cargo test -p tenfoot-ui --test guide -- --ignored

mod common;
mod random;

use std::path::{Path, PathBuf};

use launcher_core::protocol::{self, Action, DaemonMessage, MediaRequest, UiMessage};
use slint::{ComponentHandle, Model};
use tenfoot_ui::app::{AppRc, Options};
use tenfoot_ui::{GuideState, HomeData, LavenderState, NowPlaying};

/// The owner's rows.
const OWNER_ROWS: &[(&str, &[&str])] = &[
    ("Watch", &["YouTube", "Jellyfin", "Stremio", "The Roku Channel"]),
    ("Listen", &["Spotify", "Bandcamp"]),
    ("Play", &["Steam"]),
];

/// The rows of the owner's picture (it has no Bandcamp).
const PICTURE_ROWS: &[(&str, &[&str])] = &[
    ("Watch", &["YouTube", "Jellyfin", "Stremio", "The Roku Channel"]),
    ("Listen", &["Spotify"]),
    ("Play", &["Steam"]),
];

/// Every app line, top to bottom.
const ORDER: [&str; 7] = ["tile-0-0", "tile-0-1", "tile-0-2", "tile-0-3", "tile-1-0", "tile-1-1", "tile-2-0"];

fn act(app: &AppRc, action: Action) {
    app.borrow_mut().action(action);
    common::settle();
    app.borrow_mut().refresh_focus(false);
}

fn focused(app: &AppRc) -> String {
    app.borrow().focused().unwrap_or_default()
}

fn on_guide(rig: &random::Rig, text: f64, lite: bool) {
    {
        let mut a = rig.app.borrow_mut();
        a.set_display(common::display(lite, text));
        a.set_home("guide");
    }
    common::settle();
    rig.app.borrow_mut().refresh_focus(false);
    act(&rig.app, Action::Home);
}

/// The TV safe area at the sides (96 px at 1920 px).
const SAFE_X: f32 = 96.0;

/// Is the focused item wholly on the screen, inside the safe area at the sides?
fn focused_in_view(app: &AppRc) -> bool {
    let id = focused(app);
    app.borrow().items().iter().find(|i| i.id == id).is_some_and(|i| {
        let (w, h) = (common::SIZE.0 as f32, common::SIZE.1 as f32);
        i.rect.x >= SAFE_X - 1.0
            && i.rect.x + i.rect.width <= w - SAFE_X + 1.0
            && i.rect.y >= 0.0
            && i.rect.y + i.rect.height <= h
    })
}

/// Something plays in Spotify (as the core shows a `nowPlaying` session
/// with "Show what's playing" on); the screen reads it on its next refresh.
/// Spotify starts playing, said the way the daemon says it: a `nowPlaying`
/// message (a new song rebuilds the screens; a repeated display does not).
fn spotify_plays(app: &AppRc, text: f64, lite: bool) {
    app.borrow_mut().set_display(common::display(lite, text));
    // "Show what's playing" is off until the person turns it on.
    app.borrow_mut().receive(DaemonMessage::UiSettings {
        on_screen_keyboard: Default::default(),
        home_widgets: Default::default(),
        code_asks: Default::default(),
        show_now_playing: true,
        screen_mode: Some(launcher_core::config::ScreenMode::SharedPc),
    });
    app.borrow_mut().receive(DaemonMessage::NowPlaying {
        session: Some(protocol::NowPlaying {
            source: Some("Spotify".into()),
            title: Some("Stillwater Tides".into()),
            artist: Some("Klara Lind".into()),
            playing: true,
            can_play_pause: true,
            can_next: true,
            can_previous: true,
            ..protocol::NowPlaying::default()
        }),
    });
    common::settle();
    app.borrow_mut().refresh_focus(false);
}

fn nothing_plays(app: &AppRc) {
    app.borrow_mut().set_display(common::display(false, 1.0));
    app.borrow_mut().receive(DaemonMessage::NowPlaying { session: None });
    common::settle();
    app.borrow_mut().refresh_focus(false);
}

const SIZES: [(f64, bool); 4] = [(1.0, false), (1.0, true), (1.5, false), (2.0, false)];

#[test]
fn guide_with_the_remote() {
    common::init();
    let rig = random::Rig::named(OWNER_ROWS, Options::default());
    let app = &rig.app;
    for (text, lite) in SIZES {
        on_guide(&rig, text, lite);
        let what = format!("{text}x{}", if lite { " lite" } else { "" });
        assert_eq!(focused(app), "tile-0-0", "{what}: Home lands on the first app");
        // Down walks every app in order, across the sections, in view.
        for (i, id) in ORDER.iter().enumerate().skip(1) {
            act(app, Action::Down);
            assert_eq!(focused(app), *id, "{what}: Down from {}", ORDER[i - 1]);
            assert!(focused_in_view(app), "{what}: {id} in view");
        }
        // Right and Left stay on a line without a player.
        act(app, Action::Right);
        assert_eq!(focused(app), "tile-2-0", "{what}: nothing right of Steam");
        // Down from the last line reaches the bottom line.
        act(app, Action::Down);
        let footer = focused(app);
        assert!(footer == "guide-add-app" || footer == "guide-settings", "{what}: Down from Steam: {footer}");
        assert!(common::focus(app, "guide-add-app"));
        act(app, Action::Right);
        assert_eq!(focused(app), "guide-settings", "{what}");
        assert!(focused_in_view(app), "{what}: Settings in view");
        act(app, Action::Left);
        assert_eq!(focused(app), "guide-add-app", "{what}");
        act(app, Action::Up);
        assert_eq!(focused(app), "tile-2-0", "{what}: Up goes back to the last line");
        // Up walks back to the first app.
        for (i, id) in ORDER.iter().enumerate().rev().skip(1) {
            act(app, Action::Up);
            assert_eq!(focused(app), *id, "{what}: Up from {}", ORDER[i + 1]);
            assert!(focused_in_view(app), "{what}: {id} in view");
        }
        // Home from the bottom line.
        assert!(common::focus(app, "guide-settings"));
        act(app, Action::Home);
        assert_eq!(focused(app), "tile-0-0", "{what}: Home");
        assert!(app.borrow().sent().iter().any(|m| matches!(m, UiMessage::Home)), "{what}: Home tells the daemon");
        // OK on Settings opens it.
        assert!(common::focus(app, "guide-settings"));
        act(app, Action::Ok);
        assert_eq!(app.borrow().current_screen(), "settings", "{what}");
        act(app, Action::Home);
    }
}

#[test]
fn the_playing_app_carries_the_player() {
    common::init();
    let rig = random::Rig::named(OWNER_ROWS, Options::default());
    let app = &rig.app;
    let media = |app: &AppRc| -> Vec<MediaRequest> {
        app.borrow()
            .sent()
            .iter()
            .filter_map(|m| match m {
                UiMessage::Media(r) => Some(*r),
                _ => None,
            })
            .collect()
    };
    for (text, lite) in SIZES {
        on_guide(&rig, text, lite);
        let what = format!("{text}x{}", if lite { " lite" } else { "" });
        assert!(!common::focus(app, "guide-player-pause"), "{what}: no player while nothing plays");
        spotify_plays(app, text, lite);
        let ui = app.borrow().ui().clone_strong();
        let state = ui.global::<GuideState>();
        assert_eq!(state.get_player_name(), "Spotify", "{what}");
        assert_eq!(state.get_kicker(), "SPOTIFY • PLAYING NOW", "{what}");
        let lines = state.get_lines();
        assert_eq!((0..lines.row_count()).filter(|i| lines.row_data(*i).is_some_and(|l| l.player)).count(), 1);
        // Home still lands on the first app; Down reaches Spotify.
        act(app, Action::Home);
        if focused(app) != "tile-0-0" {
            for i in app.borrow().items() {
                eprintln!("{} {:?}", i.id, i.rect);
            }
        }
        assert_eq!(focused(app), "tile-0-0", "{what}");
        for _ in 0..4 {
            act(app, Action::Down);
        }
        assert_eq!(focused(app), "tile-1-0", "{what}: Spotify");
        assert!(focused_in_view(app), "{what}: Spotify in view");
        // Right from its name: the player's buttons.
        act(app, Action::Right);
        assert_eq!(focused(app), "guide-player-previous", "{what}");
        act(app, Action::Right);
        assert_eq!(focused(app), "guide-player-pause", "{what}");
        assert!(focused_in_view(app), "{what}: the pause button in view");
        let before = media(app).len();
        act(app, Action::Ok);
        act(app, Action::Right);
        act(app, Action::Ok);
        assert_eq!(media(app)[before..], [MediaRequest::PlayPause, MediaRequest::Next], "{what}");
        // Back returns to the app's name; Back again does nothing more here.
        act(app, Action::Back);
        assert_eq!(focused(app), "tile-1-0", "{what}: Back to Spotify");
        // Down from a button leaves the line for the next app.
        assert!(common::focus(app, "guide-player-pause"));
        act(app, Action::Down);
        assert_eq!(focused(app), "tile-1-1", "{what}: Down from the player");
        act(app, Action::Up);
        assert!(
            focused(app) == "tile-1-0" || focused(app).starts_with("guide-player-"),
            "{what}: Up: {}",
            focused(app)
        );
        // Nothing plays any more: the player goes, the focus stays on screen.
        assert!(common::focus(app, "guide-player-next"));
        nothing_plays(app);
        assert!(!focused(app).starts_with("guide-player-"), "{what}: the focus left the player");
        assert!(focused_in_view(app), "{what}: the focus is on screen: {}", focused(app));
    }
}

/// The design audit's picture (12 December 2026): at 2x, with Spotify
/// playing and Steam focused, the Spotify line was cut in half under the
/// banner. A line the scroll cuts is now hidden whole; the remote still
/// reaches it, and then it is shown whole.
#[test]
fn a_line_cut_by_the_scroll_is_hidden_whole() {
    common::init();
    let rig = random::Rig::named(OWNER_ROWS, Options::default());
    let app = &rig.app;
    let cover = |app: &AppRc| app.borrow().ui().global::<GuideState>().get_top_cover();
    on_guide(&rig, 2.0, false);
    spotify_plays(app, 2.0, false);
    act(app, Action::Home);
    assert_eq!(cover(app), 0.0, "at the top nothing is cut");
    assert!(common::focus(app, "tile-2-0"));
    act(app, Action::Down);
    act(app, Action::Up);
    assert_eq!(focused(app), "tile-2-0");
    assert!(cover(app) > 0.0, "the line cut at the top is covered");
    // Up still walks every line back, each shown whole when it has the focus.
    for id in ["tile-1-1", "tile-1-0", "tile-0-3"] {
        act(app, Action::Up);
        assert_eq!(focused(app), id);
        assert!(focused_in_view(app), "{id} in view");
    }
    // Home from below: the first app whole in view (at 2x the "Watch"
    // heading above it may be cut by the scroll, and is then hidden whole).
    act(app, Action::Home);
    assert_eq!(focused(app), "tile-0-0");
    assert!(focused_in_view(app), "the first app in view");
}

/// A list that gets shorter while a line is cut never keeps the old cover
/// (review, 12 December 2026: the cut line's index was gone, its cover stayed).
#[test]
fn a_shorter_list_is_never_left_covered() {
    common::init();
    let rig = random::Rig::named(OWNER_ROWS, Options::default());
    let app = &rig.app;
    let cover = |app: &AppRc| app.borrow().ui().global::<GuideState>().get_top_cover();
    on_guide(&rig, 2.0, false);
    spotify_plays(app, 2.0, false);
    act(app, Action::Home);
    assert!(common::focus(app, "tile-2-0"));
    act(app, Action::Down);
    act(app, Action::Up);
    assert!(cover(app) > 0.0, "a line is cut and covered");
    // Only one app is left: nothing can be cut any more.
    let mut first = tenfoot_ui::data::sample_rows().into_iter().next().unwrap();
    first.tiles.truncate(1);
    app.borrow_mut().set_rows_for_test(vec![first]);
    common::settle();
    assert_eq!(cover(app), 0.0, "no cover over the shorter list");
}

#[test]
fn a_sections_first_app_shows_its_heading() {
    common::init();
    let rig = random::Rig::named(OWNER_ROWS, Options::default());
    let app = &rig.app;
    let hidden = |app: &AppRc| app.borrow().ui().global::<GuideState>().get_heading_hidden();
    for (text, lite) in SIZES {
        on_guide(&rig, text, lite);
        spotify_plays(app, text, lite);
        act(app, Action::Home);
        let what = format!("{text}x{}", if lite { " lite" } else { "" });
        // Down to the bottom, then Up back: each section's first app shows
        // the heading above it ("Watch", "Listen").
        for _ in 0..ORDER.len() {
            act(app, Action::Down);
        }
        for _ in 0..ORDER.len() {
            act(app, Action::Up);
            let id = focused(app);
            if id.ends_with("-0") {
                assert!(!hidden(app), "{what}: {id}'s heading in view");
            }
        }
        act(app, Action::Home);
        assert_eq!(focused(app), "tile-0-0", "{what}");
        assert!(!hidden(app), "{what}: Home shows Watch above the first app");
    }
}

#[test]
fn no_apps_offers_add_an_app() {
    common::init();
    let rig = random::Rig::named(&[], Options::default());
    let app = &rig.app;
    on_guide(&rig, 1.0, false);
    assert!(app.borrow().ui().global::<GuideState>().get_empty());
    assert!(focused(app) == "guide-add-app" || focused(app) == "guide-settings", "{}", focused(app));
}

// ----- Review of 12 December 2026 -----

/// The id and line of the first app in the guide.
fn first_line(app: &AppRc) -> tenfoot_ui::GuideLine {
    let lines = app.borrow().ui().global::<GuideState>().get_lines();
    lines.iter().find(|l| l.fid == "tile-0-0").expect("the first app's line")
}

fn first_app_id(app: &AppRc) -> String {
    let rows = app.borrow().ui().global::<HomeData>().get_rows();
    rows.row_data(0).and_then(|r| r.tiles.row_data(0)).expect("a first tile").id.to_string()
}

/// #2: the daemon says what runs only when that changes; a rename reloads
/// the tiles and "Still open" stays.
#[test]
fn still_open_survives_a_rename() {
    common::init();
    let rig = random::Rig::named(OWNER_ROWS, Options::default());
    let app = &rig.app;
    on_guide(&rig, 1.0, false);
    let id = first_app_id(app);
    app.borrow_mut().receive(DaemonMessage::Running { app_ids: vec![id.clone()], background: vec![] });
    common::settle();
    assert_eq!(first_line(app).what, "Still open");

    let paths = launcher_core::config::ConfigPaths::new(&rig.root);
    launcherd::registry::rename_app(&paths, &id, "Films").expect("renamed");
    app.borrow_mut().receive(DaemonMessage::ConfigChanged { what: protocol::ConfigFile::Apps });
    common::settle();
    let line = first_line(app);
    assert_eq!((line.name.as_str(), line.what.as_str()), ("Films", "Still open"));
}

/// Second review, #3: a tile that was missing when the daemon said what runs
/// (its app file did not read for a moment) gets "Still open" when it comes
/// back; and a dropped link leaves no badge behind.
#[test]
fn still_open_follows_the_daemons_list_not_the_old_tiles() {
    common::init();
    let rig = random::Rig::named(OWNER_ROWS, Options::default());
    let app = &rig.app;
    on_guide(&rig, 1.0, false);
    let id = first_app_id(app);
    let paths = launcher_core::config::ConfigPaths::new(&rig.root);
    let file = paths.app_file(&id);
    let good = std::fs::read(&file).expect("the app file");
    std::fs::write(&file, "{ broken").expect("written");
    app.borrow_mut().receive(DaemonMessage::ConfigChanged { what: protocol::ConfigFile::Apps });
    common::settle();
    assert_ne!(first_app_id(app), id, "the tile is gone while its file does not read");
    app.borrow_mut().receive(DaemonMessage::Running { app_ids: vec![id.clone()], background: vec![] });
    std::fs::write(&file, good).expect("written back");
    app.borrow_mut().receive(DaemonMessage::ConfigChanged { what: protocol::ConfigFile::Apps });
    common::settle();
    assert_eq!(first_app_id(app), id);
    assert_eq!(first_line(app).what, "Still open", "the flag comes back with the tile");

    app.borrow_mut().link_lost();
    common::settle();
    assert_ne!(first_line(app).what, "Still open", "no daemon, nothing known to run");
}

/// Second review, #5: Remove in Tiles waits for the tile to go. Another
/// change to the app files (a picture fetched for another tile) answers with
/// the same `configChanged`; that is not this removal's answer.
#[test]
fn a_removal_is_said_when_the_tile_has_gone() {
    common::init();
    let rig = random::Rig::named(OWNER_ROWS, Options::default());
    let app = &rig.app;
    let id = first_app_id(app);
    app.borrow_mut().show_view("icons", "");
    rig.settled();
    for item in [format!("icons-tile-{id}"), "icons-remove".into(), "icons-remove-yes".into()] {
        assert!(common::focus(app, &item), "{item} can take the focus");
        act(app, Action::Ok);
    }
    assert_eq!(app.borrow().sent().last(), Some(&UiMessage::DeleteApp { app_id: id.clone() }));
    let status = || app.borrow().ui().global::<tenfoot_ui::IconsState>().get_status().to_string();
    // The stand-in daemon answers at once without removing anything.
    rig.settled();
    app.borrow_mut().receive(DaemonMessage::ConfigChanged { what: protocol::ConfigFile::Apps });
    common::settle();
    assert_eq!(status(), "", "the tile is still there: nothing said yet");

    let paths = launcher_core::config::ConfigPaths::new(&rig.root);
    launcherd::registry::remove_app_files(&paths, &id).expect("removed");
    app.borrow_mut().receive(DaemonMessage::ConfigChanged { what: protocol::ConfigFile::Apps });
    common::settle();
    assert!(status().ends_with("is off the home screen."), "{}", status());
}

/// #3: a new forecast while a song plays (nothing else rebuilds the
/// screens) updates Guide's "Weather in ..." and Living Room's credit.
#[test]
fn a_new_forecast_redraws_the_weather_words() {
    common::init();
    let rig = random::Rig::named(OWNER_ROWS, Options::default());
    let app = &rig.app;
    on_guide(&rig, 1.0, false);
    spotify_plays(app, 1.0, false);
    let weather = launcher_core::weather::UiWeather {
        place: "Testville".into(),
        fetched_at: "2026-12-12T19:05:00-05:00".into(),
        stale: true,
        ..tenfoot_ui::data::sample_weather()
    };
    app.borrow_mut().weather_arrived(Some(true), Some(weather));
    common::settle();
    let ui = app.borrow().ui().clone_strong();
    assert_eq!(ui.global::<GuideState>().get_weather_label(), "Weather in Testville");
    let lr = ui.global::<tenfoot_ui::LivingRoomState>();
    assert_eq!(lr.get_weather_label(), "Weather in Testville");
    assert!(lr.get_credit().starts_with("Last checked at "), "{}", lr.get_credit());
}

/// #7: when the daemon link drops, what it last said plays is forgotten
/// (it says it again on the new connection).
#[test]
fn a_dropped_link_forgets_the_song() {
    common::init();
    let rig = random::Rig::named(OWNER_ROWS, Options::default());
    let app = &rig.app;
    on_guide(&rig, 1.0, false);
    spotify_plays(app, 1.0, false);
    assert_eq!(app.borrow().ui().global::<GuideState>().get_player_name(), "Spotify");
    app.borrow_mut().link_lost();
    common::settle();
    let ui = app.borrow().ui().clone_strong();
    assert!(!ui.global::<NowPlaying>().get_shown(), "the card goes");
    assert!(!a_line_carries_the_player(app), "no app carries the player");
}

fn a_line_carries_the_player(app: &AppRc) -> bool {
    let lines = app.borrow().ui().global::<GuideState>().get_lines();
    lines.iter().any(|l| l.player)
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("TENFOOT_SHOTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../shots/slint/guide"));
    std::fs::create_dir_all(&dir).expect("the pictures folder");
    dir
}

fn save(app: &AppRc, out: &Path, name: &str) {
    let buf = app.borrow().ui().window().take_snapshot().expect("a snapshot");
    let file = std::fs::File::create(out.join(format!("{name}.png"))).expect("the picture file");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), buf.width(), buf.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(buf.as_bytes())).expect("the picture is written");
}

/// The top line of the owner's picture (the rigs have no clock or weather).
fn owners_top_line(app: &AppRc) {
    let a = app.borrow();
    let home = a.ui().global::<HomeData>();
    home.set_has_weather(true);
    home.set_temperature("34°".into());
    home.set_summary("Partly cloudy".into());
    home.set_condition("partly cloudy".into());
    home.set_date("Tuesday 8 December".into());
    home.set_time("8:42".into());
    home.set_period("PM".into());
}

/// DEMO data for the pictures: the art (Lavender's bundled photo stands in
/// for the album), a song's position, and the "what"
/// words of Jellyfin and The Roku Channel.
fn demo(app: &AppRc) {
    let a = app.borrow();
    let ui = a.ui();
    let p = ui.global::<NowPlaying>();
    p.set_art(ui.global::<LavenderState>().get_backdrop());
    p.set_has_art(true);
    let s = ui.global::<GuideState>();
    // 1:42 of 3:58: the line and the times follow the NowPlaying global.
    p.set_position_ms(102_000);
    p.set_duration_ms(238_000);
    p.set_since_ms(0);
    let lines = s.get_lines();
    for i in 0..lines.row_count() {
        let Some(mut l) = lines.row_data(i) else { continue };
        let what = match l.name.as_str() {
            "Jellyfin" => "Resume • The Long Coast",
            "The Roku Channel" => "Live TV",
            _ => continue,
        };
        l.what = what.into();
        lines.set_row_data(i, l);
    }
}

#[test]
#[ignore = "writes pictures; run with --ignored"]
fn guide_pictures() {
    common::init();
    let out = out_dir();
    let rig = random::Rig::named(PICTURE_ROWS, Options::default());
    let app = &rig.app;
    for (name, text, lite) in [("1x", 1.0, false), ("lite-1x", 1.0, true), ("1.5x", 1.5, false), ("2x", 2.0, false)] {
        on_guide(&rig, text, lite);
        spotify_plays(app, text, lite);
        owners_top_line(app);
        demo(app);
        common::settle();
        // The owner's picture: the pause button focused on Spotify's line.
        assert!(common::focus(app, "guide-player-pause"));
        save(app, &out, &format!("guide-DEMO-player-{name}"));
        assert!(common::focus(app, "tile-0-1"));
        save(app, &out, &format!("guide-DEMO-jellyfin-{name}"));
    }
    // Nothing playing: no banner, the guide moves up.
    on_guide(&rig, 1.0, false);
    nothing_plays(app);
    owners_top_line(app);
    assert!(common::focus(app, "tile-0-0"));
    save(app, &out, "guide-nothing-playing-1x");
    assert!(common::focus(app, "guide-settings"));
    save(app, &out, "guide-settings-1x");

    // The owner's rows with Bandcamp, at 2x: the guide scrolls.
    let rig = random::Rig::named(OWNER_ROWS, Options::default());
    let app = &rig.app;
    on_guide(&rig, 2.0, false);
    spotify_plays(app, 2.0, false);
    owners_top_line(app);
    assert!(common::focus(app, "tile-2-0"));
    save(app, &out, "guide-owner-rows-steam-2x");
}
