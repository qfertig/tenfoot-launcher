//! Decoding pictures and fitting them into the 512 x 512 tile icon.
//!
//! PNG, JPG, ICO (the largest picture inside) and SVG (drawn at 512 pixels,
//! without text or embedded pictures). Every decode is limited in size, so a
//! hostile file cannot use up the Wyse's memory.

use std::io::Cursor;

use image::imageops::{self, FilterType};
use image::{ImageEncoder, ImageFormat, ImageReader, Limits, RgbaImage};
use serde::{Deserialize, Serialize};

use super::ICON_SIZE;

/// The largest picture file read from a folder or USB stick.
pub const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
/// The largest picture side decoded, in pixels.
const MAX_SIDE: u32 = 8192;
/// Memory one decode may use.
const MAX_DECODE_BYTES: u64 = 160 * 1024 * 1024;
/// "Bigger" in the crop preview stops here.
pub const MAX_ZOOM: f64 = 4.0;

/// A picture format the icon code understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Ico,
    Bmp,
    Svg,
}

/// Recognises a format from the first bytes; the file name is never trusted.
pub fn sniff(bytes: &[u8]) -> Option<Format> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(Format::Png);
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some(Format::Jpeg);
    }
    if bytes.starts_with(&[0, 0, 1, 0]) {
        return Some(Format::Ico);
    }
    if bytes.starts_with(b"BM") {
        return Some(Format::Bmp);
    }
    looks_like_svg(bytes).then_some(Format::Svg)
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    (text.starts_with('<')) && text.contains("<svg")
}

/// Decodes a picture to straight (not premultiplied) RGBA.
pub fn decode(bytes: &[u8]) -> Result<RgbaImage, String> {
    match sniff(bytes) {
        None => Err("this file is not a PNG, JPG, ICO or SVG picture".into()),
        Some(Format::Svg) => render_svg(bytes, ICON_SIZE),
        Some(format) => {
            let format = match format {
                Format::Png => ImageFormat::Png,
                Format::Jpeg => ImageFormat::Jpeg,
                Format::Ico => ImageFormat::Ico,
                Format::Bmp => ImageFormat::Bmp,
                Format::Svg => unreachable!("handled above"),
            };
            let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
            let mut limits = Limits::default();
            limits.max_image_width = Some(MAX_SIDE);
            limits.max_image_height = Some(MAX_SIDE);
            limits.max_alloc = Some(MAX_DECODE_BYTES);
            reader.limits(limits);
            let picture = reader.decode().map_err(|e| format!("the picture could not be read ({e})"))?;
            let rgba = picture.to_rgba8();
            if rgba.width() == 0 || rgba.height() == 0 {
                return Err("the picture is empty".into());
            }
            Ok(rgba)
        }
    }
}

/// Draws an SVG so that its longer side is `size` pixels, centred on a square.
pub fn render_svg(bytes: &[u8], size: u32) -> Result<RgbaImage, String> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default())
        .map_err(|e| format!("the SVG picture could not be read ({e})"))?;
    let (w, h) = (tree.size().width(), tree.size().height());
    if !(w > 0.0 && h > 0.0) {
        return Err("the SVG picture has no size".into());
    }
    let side = size as f32;
    let scale = (side / w).min(side / h);
    let mut pixmap = tiny_skia::Pixmap::new(size, size).ok_or("the SVG picture could not be drawn")?;
    let transform = tiny_skia::Transform::from_scale(scale, scale)
        .post_translate((side - w * scale) / 2.0, (side - h * scale) / 2.0);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let mut out = RgbaImage::new(size, size);
    for (dst, src) in out.pixels_mut().zip(pixmap.pixels()) {
        let c = src.demultiply();
        *dst = image::Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Ok(out)
}

/// How a picture fills the square tile icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FitMode {
    /// The whole picture shows; the rest of the square stays clear.
    #[default]
    Fit,
    /// The picture covers the square; the edges of the longer side are cut off.
    Fill,
}

/// The owner's crop-and-fit choice in the preview.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Crop {
    pub mode: FitMode,
    /// 1.0 = as fitted; up to `MAX_ZOOM`.
    pub zoom: f64,
    /// The point of the picture kept in the middle, 0.0–1.0 from the left / top.
    pub center_x: f64,
    pub center_y: f64,
}

impl Default for Crop {
    fn default() -> Crop {
        Crop { mode: FitMode::Fit, zoom: 1.0, center_x: 0.5, center_y: 0.5 }
    }
}

impl Crop {
    /// The same crop with every number inside its range (bad input is not an error).
    pub fn clamped(self) -> Crop {
        let unit = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.5 };
        Crop {
            mode: self.mode,
            zoom: if self.zoom.is_finite() { self.zoom.clamp(1.0, MAX_ZOOM) } else { 1.0 },
            center_x: unit(self.center_x),
            center_y: unit(self.center_y),
        }
    }
}

/// Scales and places `picture` on a clear `size` x `size` square.
pub fn crop_and_fit(picture: &RgbaImage, crop: &Crop, size: u32) -> RgbaImage {
    let crop = crop.clamped();
    let mut canvas = RgbaImage::new(size, size);
    let (w, h) = (f64::from(picture.width()), f64::from(picture.height()));
    if w < 1.0 || h < 1.0 {
        return canvas;
    }
    let side = f64::from(size);
    let base = match crop.mode {
        FitMode::Fit => (side / w).min(side / h),
        FitMode::Fill => (side / w).max(side / h),
    };
    let scale = base * crop.zoom;
    let (sw, sh) = (w * scale, h * scale);
    // Where the scaled picture's top-left corner lands on the square.
    let place = |len: f64, center: f64| {
        if len <= side { (side - len) / 2.0 } else { (side / 2.0 - center * len).clamp(side - len, 0.0) }
    };
    let (ox, oy) = (place(sw, crop.center_x), place(sh, crop.center_y));
    // Only the part that shows is resized, so zooming in stays cheap.
    let src = |offset: f64, len: f64, full: u32| {
        let from = ((-offset).max(0.0) / scale).floor().clamp(0.0, f64::from(full - 1));
        let to = ((side - offset).min(len) / scale).ceil().clamp(from + 1.0, f64::from(full));
        (from as u32, to as u32)
    };
    let (x0, x1) = src(ox, sw, picture.width());
    let (y0, y1) = src(oy, sh, picture.height());
    let part = imageops::crop_imm(picture, x0, y0, x1 - x0, y1 - y0).to_image();
    let out_w = ((f64::from(x1 - x0) * scale).round() as u32).max(1);
    let out_h = ((f64::from(y1 - y0) * scale).round() as u32).max(1);
    let scaled = imageops::resize(&part, out_w, out_h, FilterType::Lanczos3);
    let at_x = (ox + f64::from(x0) * scale).round() as i64;
    let at_y = (oy + f64::from(y0) * scale).round() as i64;
    imageops::overlay(&mut canvas, &scaled, at_x, at_y);
    canvas
}

/// The 512 x 512 icon for an automatically found picture: whole picture, centred.
pub fn to_icon(picture: &RgbaImage) -> RgbaImage {
    crop_and_fit(picture, &Crop::default(), ICON_SIZE)
}

/// Encodes a PNG.
pub fn encode_png(picture: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(picture.as_raw(), picture.width(), picture.height(), image::ExtendedColorType::Rgba8)
        .expect("encoding an RGBA picture to memory cannot fail");
    out
}

/// The part of a tile picture worth showing (design audit, 12 December 2026):
/// a square around what is visible, so logos saved with wide empty borders
/// draw at the same visible size as logos that fill their picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisibleBox {
    pub x: u32,
    pub y: u32,
    pub side: u32,
    /// A glyph on nothing (every corner transparent): the tile puts it on a
    /// plate. A picture with its own background is kept whole (`side` 0).
    pub bare: bool,
    /// The glyph's darker and lighter colours (its visible pixels at a tenth
    /// and nine tenths of the way up in lightness, weighted by alpha), so the
    /// tile can give it a plate both stand out on: a mean of a black and
    /// white logo is a grey that neither half is (second review of
    /// 12 December 2026, #7).
    pub inks: [[u8; 3]; 2],
}

/// Alpha at or above which a pixel counts as visible.
const VISIBLE_ALPHA: u8 = 16;

/// The smallest share of the picture's shorter side the square may have: a
/// tiny mark is not blown up to the whole icon (review, 12 December 2026).
const MIN_SIDE_SHARE: u32 = 4;

/// Where the visible part of a picture is; `None` when nothing is visible.
pub fn visible_box(picture: &RgbaImage) -> Option<VisibleBox> {
    let (w, h) = picture.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let seen = |x: u32, y: u32| picture.get_pixel(x, y).0[3] >= VISIBLE_ALPHA;
    let bare = !(seen(0, 0) || seen(w - 1, 0) || seen(0, h - 1) || seen(w - 1, h - 1));
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    // Per lightness step: the colours summed and the weight (alpha).
    let mut bins = vec![([0u64; 3], 0u64); 256];
    for (x, y, p) in picture.enumerate_pixels() {
        let a = u64::from(p.0[3]);
        if p.0[3] >= VISIBLE_ALPHA {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
            let [r, g, b, _] = p.0.map(u32::from);
            let bin = &mut bins[((r * 299 + g * 587 + b * 114) / 1000) as usize];
            for (s, c) in bin.0.iter_mut().zip(p.0) {
                *s += u64::from(c) * a;
            }
            bin.1 += a;
        }
    }
    if x0 == u32::MAX {
        return None;
    }
    let inks = [1, 9].map(|tenths| ink_at(&bins, tenths));
    if !bare {
        // Its own background: drawn whole, whatever its shape.
        return Some(VisibleBox { x: 0, y: 0, side: 0, bare: false, inks });
    }
    // A square around the glyph's middle, at least a quarter of the picture,
    // moved to stay inside the picture.
    let short = w.min(h);
    let side = (x1 - x0 + 1).max(y1 - y0 + 1).max(short.div_ceil(MIN_SIDE_SHARE)).min(short);
    let fit = |lo: u32, hi: u32, limit: u32| -> u32 {
        let mid = (lo + hi).div_ceil(2);
        mid.saturating_sub(side / 2).min(limit - side)
    };
    Some(VisibleBox { x: fit(x0, x1, w), y: fit(y0, y1, h), side, bare: true, inks })
}

/// The colour `tenths` of the way up the glyph's lightness (by weight): the
/// mean colour of the lightness step that point falls in.
fn ink_at(bins: &[([u64; 3], u64)], tenths: u64) -> [u8; 3] {
    let total: u64 = bins.iter().map(|b| b.1).sum();
    let at = total * tenths / 10;
    let mut seen = 0;
    for (sum, weight) in bins.iter().filter(|b| b.1 > 0) {
        seen += weight;
        if seen > at {
            return sum.map(|s| u8::try_from(s / weight).unwrap_or(u8::MAX));
        }
    }
    [0; 3]
}

/// True when the picture has no visible pixel.
pub fn is_blank(picture: &RgbaImage) -> bool {
    picture.pixels().all(|p| p.0[3] < 8)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::Rgba;

    /// A `w` x `h` picture: left half red, right half blue.
    pub(crate) fn two_colour(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, _| if x < w / 2 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 255, 255]) })
    }

    pub(crate) fn png_of(picture: &RgbaImage) -> Vec<u8> {
        encode_png(picture)
    }

    #[test]
    fn sniffs_formats_by_content() {
        assert_eq!(sniff(&png_of(&two_colour(4, 4))), Some(Format::Png));
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0]), Some(Format::Jpeg));
        assert_eq!(sniff(&[0, 0, 1, 0, 1, 0]), Some(Format::Ico));
        assert_eq!(sniff(b"\xef\xbb\xbf  <?xml version=\"1.0\"?>\n<svg xmlns=\"x\"/>"), Some(Format::Svg));
        assert_eq!(sniff(b"<html><body>no</body></html>"), None);
        assert_eq!(sniff(b"GIF89a"), None);
    }

    #[test]
    fn decodes_png_jpeg_ico_and_svg() {
        let pic = two_colour(64, 32);
        assert_eq!(decode(&png_of(&pic)).unwrap().dimensions(), (64, 32));

        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgba8(pic.clone())
            .to_rgb8()
            .write_to(&mut Cursor::new(&mut jpeg), ImageFormat::Jpeg)
            .unwrap();
        assert_eq!(decode(&jpeg).unwrap().dimensions(), (64, 32));

        // An ICO with a 16 and a 48 pixel picture: the larger one is used.
        let small = RgbaImage::from_pixel(16, 16, Rgba([0, 255, 0, 255]));
        let large = RgbaImage::from_pixel(48, 48, Rgba([0, 0, 255, 255]));
        let frames = [&small, &large]
            .iter()
            .map(|p| {
                image::codecs::ico::IcoFrame::as_png(p.as_raw(), p.width(), p.height(), image::ExtendedColorType::Rgba8)
                    .unwrap()
            })
            .collect::<Vec<_>>();
        let mut ico = Vec::new();
        image::codecs::ico::IcoEncoder::new(&mut ico).encode_images(&frames).unwrap();
        let decoded = decode(&ico).unwrap();
        assert_eq!(decoded.dimensions(), (48, 48));

        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 10"><rect width="20" height="10" fill="#00ff00"/></svg>"##;
        let drawn = decode(svg).unwrap();
        assert_eq!(drawn.dimensions(), (ICON_SIZE, ICON_SIZE));
        // Wide SVG: centred, clear above and below.
        assert_eq!(drawn.get_pixel(256, 256).0, [0, 255, 0, 255]);
        assert_eq!(drawn.get_pixel(256, 10).0[3], 0);
    }

    #[test]
    fn refuses_garbage_and_broken_files() {
        assert!(decode(b"hello").is_err());
        let mut png = png_of(&two_colour(8, 8));
        png.truncate(30);
        assert!(decode(&png).is_err());
        assert!(decode(b"<svg").is_err());
    }

    #[test]
    fn fit_keeps_the_whole_picture() {
        let out = crop_and_fit(&two_colour(200, 100), &Crop::default(), 512);
        assert_eq!(out.dimensions(), (512, 512));
        // 512 x 256, centred: clear band at the top, red at left, blue at right.
        assert_eq!(out.get_pixel(256, 20).0[3], 0);
        assert_eq!(out.get_pixel(10, 256).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(500, 256).0, [0, 0, 255, 255]);
    }

    #[test]
    fn fill_covers_and_centre_moves_the_cut() {
        let fill = Crop { mode: FitMode::Fill, ..Crop::default() };
        let out = crop_and_fit(&two_colour(200, 100), &fill, 512);
        assert!(out.pixels().all(|p| p.0[3] == 255), "fill leaves no clear pixel");
        assert_eq!(out.get_pixel(10, 10).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(500, 500).0, [0, 0, 255, 255]);

        // Keep the far left in view: the whole square is red.
        let left = Crop { center_x: 0.0, ..fill };
        let out = crop_and_fit(&two_colour(200, 100), &left, 512);
        assert_eq!(out.get_pixel(500, 256).0, [255, 0, 0, 255]);
    }

    #[test]
    fn zoom_is_clamped_and_bad_numbers_are_ignored() {
        let wild = Crop { mode: FitMode::Fit, zoom: 99.0, center_x: f64::NAN, center_y: -3.0 }.clamped();
        assert_eq!(wild.zoom, MAX_ZOOM);
        assert_eq!(wild.center_x, 0.5);
        assert_eq!(wild.center_y, 0.0);
        let out = crop_and_fit(&two_colour(100, 100), &Crop { zoom: 2.0, ..Crop::default() }, 64);
        assert!(out.pixels().all(|p| p.0[3] == 255));
        // Tiny pictures are scaled up, not left tiny.
        let out = crop_and_fit(&two_colour(2, 2), &Crop::default(), 64);
        assert_eq!(out.get_pixel(63, 63).0, [0, 0, 255, 255]);
    }

    #[test]
    fn png_round_trip_and_blank_check() {
        let pic = two_colour(10, 10);
        assert_eq!(decode(&encode_png(&pic)).unwrap(), pic);
        assert!(is_blank(&RgbaImage::new(4, 4)));
        assert!(!is_blank(&pic));
    }

    /// A `size` square, transparent, with an opaque `side` square at (x, y).
    fn glyph(size: u32, x: u32, y: u32, side: u32) -> RgbaImage {
        let mut pic = RgbaImage::new(size, size);
        for py in y..y + side {
            for px in x..x + side {
                pic.put_pixel(px, py, Rgba([200, 30, 30, 255]));
            }
        }
        pic
    }

    #[test]
    fn a_glyph_with_room_around_it_is_shown_at_its_visible_size() {
        // Two icons of one logo, one with wide empty borders: both end up
        // showing only the logo, so they draw at the same visible size.
        let small = visible_box(&glyph(512, 192, 192, 128)).unwrap();
        let full = visible_box(&glyph(512, 16, 16, 480)).unwrap();
        let red = [200, 30, 30];
        assert_eq!(small, VisibleBox { x: 192, y: 192, side: 128, bare: true, inks: [red, red] });
        assert_eq!(full, VisibleBox { x: 16, y: 16, side: 480, bare: true, inks: [red, red] });
    }

    #[test]
    fn a_wide_glyph_is_squared_around_its_middle_and_kept_inside() {
        // 200 wide, 50 high, near the top: the square is 200 a side, centred
        // on the glyph, moved down to stay inside the picture.
        let mut pic = RgbaImage::new(256, 256);
        for py in 0..50 {
            for px in 28..228 {
                pic.put_pixel(px, py, Rgba([0, 0, 0, 255]));
            }
        }
        assert_eq!(visible_box(&pic), Some(VisibleBox { x: 28, y: 0, side: 200, bare: true, inks: [[0, 0, 0]; 2] }));
    }

    #[test]
    fn a_tiny_mark_is_not_blown_up_to_the_whole_icon() {
        // A 6 pixel mark in a 512 picture: the square is a quarter of the
        // picture (128), around the mark, not 6 pixels.
        let b = visible_box(&glyph(512, 300, 300, 6)).unwrap();
        assert_eq!(b.side, 128);
        assert!(b.x <= 300 && b.x + b.side >= 306 && b.y <= 300 && b.y + b.side >= 306, "{b:?}");
    }

    #[test]
    fn the_inks_are_the_glyphs_dark_and_light_colours_weighted_by_alpha() {
        // Mostly opaque green, a little faint white: both inks are the green
        // (the white weighs less than a tenth).
        let mut pic = RgbaImage::new(64, 64);
        for py in 16..48 {
            for px in 16..40 {
                pic.put_pixel(px, py, Rgba([30, 215, 96, 255]));
            }
            for px in 40..48 {
                pic.put_pixel(px, py, Rgba([255, 255, 255, 32]));
            }
        }
        assert_eq!(visible_box(&pic).unwrap().inks, [[30, 215, 96]; 2]);
    }

    /// Second review of 12 December, #7: half black, half white is two inks,
    /// not one grey.
    #[test]
    fn a_black_and_white_logo_has_both_inks() {
        let mut pic = RgbaImage::new(64, 64);
        for py in 16..48 {
            for px in 16..32 {
                pic.put_pixel(px, py, Rgba([0, 0, 0, 255]));
            }
            for px in 32..48 {
                pic.put_pixel(px, py, Rgba([255, 255, 255, 255]));
            }
        }
        assert_eq!(visible_box(&pic).unwrap().inks, [[0, 0, 0], [255, 255, 255]]);
    }

    #[test]
    fn a_picture_with_its_own_background_stays_whole() {
        let mut pic = glyph(64, 8, 8, 48);
        for p in pic.pixels_mut() {
            p.0[3] = 255;
        }
        assert_eq!(visible_box(&pic).map(|b| (b.x, b.y, b.side, b.bare)), Some((0, 0, 0, false)));
        // Not square either: still drawn whole, never its top-left square.
        let wide = RgbaImage::from_pixel(80, 40, Rgba([10, 10, 10, 255]));
        assert_eq!(visible_box(&wide).map(|b| (b.side, b.bare)), Some((0, false)));
        assert_eq!(visible_box(&RgbaImage::new(16, 16)), None, "nothing visible");
    }

    /// Mutation-testing gaps: one visible corner is enough for "own
    /// background", a tall glyph squares on its height, a mark near the far
    /// corner is kept inside, an empty picture has no box, and the blank
    /// check's limit is exact.
    #[test]
    fn edges_of_the_visible_box() {
        for (x, y) in [(0, 0), (31, 0), (0, 31), (31, 31)] {
            let mut pic = glyph(32, 12, 12, 8);
            pic.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            assert!(!visible_box(&pic).unwrap().bare, "one visible corner at ({x}, {y}) means a background");
        }

        let mut tall = RgbaImage::new(256, 256);
        for py in 28..228 {
            for px in 100..150 {
                tall.put_pixel(px, py, Rgba([0, 0, 0, 255]));
            }
        }
        assert_eq!(visible_box(&tall).map(|b| (b.side, b.y)), Some((200, 28)));

        let b = visible_box(&glyph(512, 500, 500, 6)).unwrap();
        assert_eq!((b.x, b.y, b.side), (384, 384, 128), "moved back inside at the far corner");

        assert_eq!(visible_box(&RgbaImage::new(0, 5)), None);
        assert_eq!(visible_box(&RgbaImage::new(5, 0)), None);

        assert!(is_blank(&RgbaImage::from_pixel(2, 2, Rgba([9, 9, 9, 7]))));
        assert!(!is_blank(&RgbaImage::from_pixel(2, 2, Rgba([9, 9, 9, 8]))));
    }
}
