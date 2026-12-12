//! Tile pictures at one optical size (design audit, 12 December 2026): a
//! logo saved with wide empty borders shows as large as one that fills its
//! picture, and a glyph on nothing sits on a plate.
//!
//!   cargo test -p tenfoot-ui --test tile_icons

mod common;

use std::path::{Path, PathBuf};

use slint::{ComponentHandle, Model};
use tenfoot_ui::data::{self, Row, Tile, TileAction, TileColors, TileIcon};
use tenfoot_ui::{HomeData, TileData};

/// A 512 square PNG, transparent but for an opaque `side` square at (at, at).
fn logo(dir: &Path, name: &str, at: u32, side: u32, filled: bool) -> PathBuf {
    let mut pixels = Vec::with_capacity(512 * 512 * 4);
    for y in 0..512 {
        for x in 0..512 {
            let inside = (at..at + side).contains(&x) && (at..at + side).contains(&y);
            pixels.extend_from_slice(if inside || filled { &[230, 30, 30, 255] } else { &[0, 0, 0, 0] });
        }
    }
    let path = dir.join(format!("{name}.png"));
    let mut encoder = png::Encoder::new(std::fs::File::create(&path).unwrap(), 512, 512);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
    path
}

fn tile(id: &str, picture: PathBuf) -> Tile {
    Tile {
        id: id.into(),
        name: id.into(),
        icon: TileIcon::Picture(picture),
        colors: TileColors::Plain,
        action: TileAction::App,
        running: false,
    }
}

fn shown(app: &tenfoot_ui::app::AppRc) -> Vec<TileData> {
    let rows = app.borrow().ui().global::<HomeData>().get_rows();
    rows.row_data(0).unwrap().tiles.iter().collect()
}

#[test]
fn logos_with_different_borders_show_at_one_size() {
    common::init();
    let dir = std::env::temp_dir().join(format!("tenfoot-tile-icons-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let app = common::app();
    // The same logo: 128 px in a wide empty border, and 480 px nearly filling.
    let small = logo(&dir, "small", 192, 128, false);
    let large = logo(&dir, "large", 16, 480, false);
    let own = logo(&dir, "own", 0, 0, true);
    let row = Row {
        id: "watch".into(),
        title: "Watch".into(),
        tiles: vec![tile("small", small), tile("large", large), tile("own", own)],
        most_used: false,
    };
    data::show_rows(app.borrow().ui(), &[row]);
    let tiles = shown(&app);
    // The share of the icon box the logo fills: its side over the square shown.
    let share = |t: &TileData, logo_side: i32| f64::from(logo_side) / f64::from(t.clip_side);
    assert_eq!(tiles[0].kind, 2);
    assert!(tiles[0].bare && tiles[1].bare, "glyphs on nothing get a plate");
    assert_eq!(share(&tiles[0], 128), share(&tiles[1], 480), "both logos fill the box alike");
    assert_eq!((tiles[0].clip_x, tiles[0].clip_y), (192, 192));
    // A picture with its own background stays whole, with no plate.
    assert!(!tiles[2].bare);
    assert_eq!((tiles[2].clip_x, tiles[2].clip_y, tiles[2].clip_side), (0, 0, 0), "drawn whole");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A glyph close to its tile's colour gets a plate it stands out on (README
/// pictures, 12 December 2026: Spotify's green on its green tile).
#[test]
fn a_glyph_like_its_tile_gets_a_plate_it_stands_out_on() {
    use slint::Color;
    let rgb = Color::from_rgb_u8;
    let plates = [
        Color::from_argb_u8(0x26, 255, 255, 255),
        Color::from_argb_u8(0xe6, 255, 255, 255),
        Color::from_argb_u8(0xb3, 0, 0, 0),
    ];
    // Plain states: nothing fades and nothing lifts.
    let plain = data::TileStates {
        backdrop: rgb(0, 0, 0),
        rest_opacity: 1.0,
        lift: Color::from_argb_u8(0, 0, 0, 0),
        brighten: Color::from_argb_u8(0, 0, 0, 0),
    };
    let spotify_green = rgb(30, 215, 96);
    let tile_green = rgb(29, 185, 84);
    let on = |plate: Color, face: Color, ink: Color| {
        let a = f32::from(plate.alpha()) / 255.0;
        let ch = |t: u8, b: u8| (f32::from(t) * a + f32::from(b) * (1.0 - a)).round() as u8;
        let behind = rgb(ch(plate.red(), face.red()), ch(plate.green(), face.green()), ch(plate.blue(), face.blue()));
        tenfoot_ui::style::contrast(ink, behind)
    };
    // Green on green: a plate the glyph reaches 3:1 on.
    let plate = data::icon_plate(tile_green, [spotify_green; 2], plates, &plain);
    assert!(on(plate, tile_green, spotify_green) >= data::GLYPH_CONTRAST, "{plate:?}");
    // White on red already stands out: the faint plate stays.
    assert_eq!(data::icon_plate(rgb(200, 20, 30), [rgb(255, 255, 255); 2], plates, &plain), plates[0]);
    // Red on red: a plate too.
    let red = rgb(229, 9, 20);
    let plate = data::icon_plate(rgb(178, 7, 16), [red; 2], plates, &plain);
    assert!(on(plate, rgb(178, 7, 16), red) >= data::GLYPH_CONTRAST, "{plate:?}");

    // Second review of 12 December, #7: a black and white logo on a black
    // tile. Its mean grey stands out on the faint plate; its black half does not.
    let black_and_white = [rgb(0, 0, 0), rgb(255, 255, 255)];
    assert_ne!(data::icon_plate(rgb(0, 0, 0), black_and_white, plates, &plain), plates[0]);

    // ... and the resting tile counts: faded far over the row, white on red
    // no longer stands out on the faint plate.
    let faded = data::TileStates { rest_opacity: 0.3, ..plain };
    assert_ne!(data::icon_plate(rgb(200, 20, 30), [rgb(255, 255, 255); 2], plates, &faded), plates[0]);
}
