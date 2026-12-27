//! The picture of one who arrives: its avatar, its name and a few words, on a ground that is ready made.

use std::io::Cursor;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use image::imageops::{FilterType, overlay, resize};
use image::{ImageFormat, ImageReader, Limits, Rgb, RgbImage, Rgba, RgbaImage};

/// The bot's own ground.
const GROUND: &[u8] = include_bytes!("../assets/arrival.png");
const FONT: &[u8] = include_bytes!("../assets/OpenSans-Bold.ttf");

/// How large a ground is.
const SIZE: (u32, u32) = (1000, 320);

/// Where the ground leaves room for the avatar, and how wide it is.
const AVATAR: (i64, i64, u32) = (48, 56, 208);
/// Where text begins and how wide it may be.
const LEFT: f32 = 296.0;
const WIDE: f32 = 396.0;

const NAME_SIZES: [f32; 4] = [80.0, 64.0, 50.0, 40.0];
const WHITE: Rgb<u8> = Rgb([255, 255, 255]);
const GOLD: Rgb<u8> = Rgb([252, 200, 48]);
const TEAL: Rgb<u8> = Rgb([150, 205, 205]);

/// The most pixels that an avatar has on a side.
const AVATAR_MAX: u32 = 1024;

pub(crate) struct Arrival<'a> {
    pub(crate) ground: &'a RgbImage,
    /// A PNG.
    pub(crate) avatar: Option<&'a [u8]>,
    /// The first of these that the font can write is shown.
    pub(crate) names: [&'a str; 2],
    pub(crate) lines: [String; 2],
}

/// The ground of the PNG `own`, or the bot's own.
pub(crate) fn ground(own: Option<&[u8]>) -> Result<RgbImage, String> {
    let ground = read(own.unwrap_or(GROUND)).ok_or("the picture is no PNG of 1000 by 320")?;
    if ground.dimensions() != SIZE {
        return Err("the picture is not 1000 by 320".to_owned());
    }
    Ok(image::DynamicImage::ImageRgba8(ground).to_rgb8())
}

/// The picture as a PNG.
pub(crate) fn draw(of: &Arrival<'_>) -> Result<Vec<u8>, String> {
    let font = FontRef::try_from_slice(FONT).map_err(|error| error.to_string())?;
    let mut picture = of.ground.clone();

    let name = of.names.iter().map(|name| name.trim());
    let name = name.clone().find(|name| writes(&font, name));
    let name = name.unwrap_or("New member");
    let (x, y, side) = AVATAR;
    if let Some(avatar) = of.avatar.and_then(read) {
        let avatar = resize(&avatar, side, side, FilterType::CatmullRom);
        // An avatar may be see-through.
        let mut under = RgbaImage::from_pixel(side, side, Rgba([34, 37, 41, 255]));
        overlay(&mut under, &avatar, 0, 0);
        let whole = image::DynamicImage::ImageRgba8(under).to_rgb8();
        overlay(&mut picture, &whole, x, y);
    }

    let size = NAME_SIZES
        .into_iter()
        .find(|&size| width(&font, size, name) <= WIDE);
    let (size, name) = size.map_or_else(
        || {
            let least = NAME_SIZES[NAME_SIZES.len() - 1];
            (least, cut(&font, least, name))
        },
        |size| (size, name.to_owned()),
    );
    write(&mut picture, &font, size, 148.0, WHITE, &name);
    write(&mut picture, &font, 38.0, 196.0, GOLD, &of.lines[0]);
    write(&mut picture, &font, 32.0, 236.0, TEAL, &of.lines[1]);

    let mut png = Cursor::new(Vec::new());
    let done = picture.write_to(&mut png, ImageFormat::Png);
    done.map_err(|error| error.to_string())?;
    Ok(png.into_inner())
}

fn read(png: &[u8]) -> Option<RgbaImage> {
    let mut reader = ImageReader::with_format(Cursor::new(png), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(AVATAR_MAX);
    limits.max_image_height = Some(AVATAR_MAX);
    reader.limits(limits);
    Some(reader.decode().ok()?.to_rgba8())
}

fn writes(font: &FontRef<'_>, text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| font.glyph_id(c).0 != 0)
}

fn width(font: &FontRef<'_>, size: f32, text: &str) -> f32 {
    let font = font.as_scaled(size);
    text.chars().map(|c| font.h_advance(font.glyph_id(c))).sum()
}

/// As much of `text` as there is room for.
fn cut(font: &FontRef<'_>, size: f32, text: &str) -> String {
    let mut kept: Vec<char> = text.chars().take(100).collect();
    loop {
        kept.pop();
        let shown: String = kept.iter().chain(&['…']).collect();
        if kept.is_empty() || width(font, size, &shown) <= WIDE {
            return shown;
        }
    }
}

fn write(on: &mut RgbImage, font: &FontRef<'_>, size: f32, line: f32, color: Rgb<u8>, text: &str) {
    let scaled = font.as_scaled(size);
    let mut x = LEFT;
    for c in text.chars() {
        let id = font.glyph_id(c);
        let glyph = id.with_scale_and_position(PxScale::from(size), point(x, line));
        x += scaled.h_advance(id);
        let Some(shape) = font.outline_glyph(glyph) else {
            continue;
        };
        let from = shape.px_bounds().min;
        shape.draw(|dx, dy, covered| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a place left of the picture or above it becomes 0"
            )]
            let (x, y) = (from.x as u32 + dx, from.y as u32 + dy);
            if let Some(pixel) = on.get_pixel_mut_checked(x, y) {
                for (under, over) in pixel.0.iter_mut().zip(color.0) {
                    let (from, to) = (f32::from(*under), f32::from(over));
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "it is between two bytes"
                    )]
                    let mixed = (from + (to - from) * covered.clamp(0.0, 1.0)) as u8;
                    *under = mixed;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(names: [&str; 2], avatar: Option<&[u8]>) -> RgbImage {
        let lines = [
            "Member 19".to_owned(),
            "On Discord since May 2020".to_owned(),
        ];
        let png = draw(&Arrival {
            ground: &ground(None).unwrap(),
            avatar,
            names,
            lines,
        })
        .unwrap();
        image::load_from_memory(&png).unwrap().to_rgb8()
    }

    #[test]
    fn the_picture_has_the_avatar_and_a_name_that_can_be_written() {
        let mut red = Cursor::new(Vec::new());
        let square = RgbaImage::from_pixel(8, 8, Rgba([200, 0, 0, 255]));
        square.write_to(&mut red, ImageFormat::Png).unwrap();
        let picture = drawn(["zq_one", "x"], Some(red.get_ref()));
        assert_eq!(*picture.get_pixel(150, 150), Rgb([200, 0, 0]));
        assert_eq!(drawn(["\u{d55c}", "zq"], None), drawn(["zq", "x"], None));
        assert_eq!(drawn([" ", ""], None), drawn(["New member", ""], None));
        assert_eq!(drawn(["zq", ""], Some(b"no PNG")), drawn(["zq", ""], None));
    }

    #[test]
    fn a_long_name_stays_clear_of_the_logo() {
        let (long, short) = ("W".repeat(32), "i");
        let (long, short) = (drawn([&long, ""], None), drawn([short, ""], None));
        assert_ne!(long, short);
        for (x, y, pixel) in long.enumerate_pixels().filter(|(x, ..)| *x > 696) {
            assert_eq!(pixel, short.get_pixel(x, y));
        }
    }

    #[test]
    fn a_ground_of_its_own_has_the_same_size() {
        let png = |width, height| {
            let mut png = Cursor::new(Vec::new());
            let plain = RgbImage::from_pixel(width, height, Rgb([1, 2, 3]));
            plain.write_to(&mut png, ImageFormat::Png).unwrap();
            png.into_inner()
        };
        let own = ground(Some(&png(1000, 320))).unwrap();
        assert_eq!(own.get_pixel(999, 319), &Rgb([1, 2, 3]));
        assert!(ground(Some(&png(320, 1000))).is_err());
        assert!(ground(Some(b"no picture")).is_err());
    }
}
