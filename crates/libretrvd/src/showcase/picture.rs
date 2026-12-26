//! The picture of a build: its blocks seen from above one corner, each a cube in its colour. A cube covers six
//! triangles of a grid on the picture, and each triangle keeps the block nearest to the eye alone, so a picture takes no
//! more memory than what it shows.

use std::collections::HashMap;
use std::io::Write;

use flate2::write::ZlibEncoder;
use flate2::{Compression, Crc};
use libretrv_content::tables::PlacementMaterial;
use libretrv_world::{COLOUR_TYPE, GLASS_TYPE, GLOW_TYPE};

/// The block types whose value is a colour: colour and metal blocks, glass, and glowing blocks.
const COLOURED: [i64; 3] = [COLOUR_TYPE, GLASS_TYPE, GLOW_TYPE];
/// The colour of the others, which are textures the server does not hold.
const PLAIN: [u8; 3] = [146, 146, 140];

/// The most dots a picture has each way.
const EDGE: i64 = 960;
/// The widest a block's half gets.
const HALF_MAX: i64 = 12;
/// The dots left free around a build.
const MARGIN: i64 = 4;

/// How bright the top of a block and its two sides are, in hundredths.
const BRIGHT: [u32; 3] = [100, 80, 62];

/// A triangle of the grid: its column, and twice the height of its middle.
type Triangle = (i32, i32);

#[derive(Default)]
pub(super) struct Scene {
    /// How near the block of each is, and its colour there.
    seen: HashMap<Triangle, (i32, [u8; 3])>,
}

/// The colour a block is drawn in.
pub(super) fn colour(material: Option<PlacementMaterial>) -> [u8; 3] {
    match material {
        Some(of) if COLOURED.contains(&of.block_type) => {
            let [.., r, g, b] = of.value.to_be_bytes();
            [r, g, b]
        }
        _ => PLAIN,
    }
}

fn lit(colour: [u8; 3], face: usize) -> [u8; 3] {
    colour.map(|part| u8::try_from(u32::from(part) * BRIGHT[face] / 100).unwrap_or(u8::MAX))
}

impl Scene {
    pub(super) fn put(&mut self, [x, y, z]: [i32; 3], colour: [u8; 3]) {
        let (column, top, near) = (x - z, x + z - 2 * (y + 1), x + y + z);
        let faces = [
            (column - 1, top + 1, 0),
            (column, top + 1, 0),
            (column - 1, top + 2, 1),
            (column - 1, top + 3, 1),
            (column, top + 2, 2),
            (column, top + 3, 2),
        ];
        for (column, row, face) in faces {
            let seen = self.seen.entry((column, row)).or_insert((i32::MIN, PLAIN));
            if near > seen.0 {
                *seen = (near, lit(colour, face));
            }
        }
    }

    /// As a PNG, its background clear; `None` without a block.
    pub(super) fn png(&self) -> Option<Vec<u8>> {
        let columns = self.seen.keys().map(|(column, _)| i64::from(*column));
        let rows = self.seen.keys().map(|(_, row)| i64::from(*row));
        let (left, right) = (columns.clone().min()?, columns.max()? + 1);
        let (top, bottom) = (rows.clone().min()? - 1, rows.max()? + 1);
        let half = (2 * (EDGE - 2 * MARGIN) / (2 * (right - left)).max(bottom - top))
            .clamp(2, HALF_MAX)
            / 2
            * 2;
        let width = (right - left) * half + 2 * MARGIN;
        let height = (bottom - top) * half / 2 + 2 * MARGIN;
        let mut dots = Vec::with_capacity(usize::try_from(height * (4 * width + 1)).ok()?);
        for down in 0..height {
            dots.push(0);
            for across in 0..width {
                let at = triangle(across - MARGIN, down - MARGIN, half, (left, top));
                match at.and_then(|at| self.seen.get(&at)) {
                    Some((_, [r, g, b])) => dots.extend([*r, *g, *b, u8::MAX]),
                    None => dots.extend([0; 4]),
                }
            }
        }
        encode(
            u32::try_from(width).ok()?,
            u32::try_from(height).ok()?,
            &dots,
        )
    }
}

/// The triangle of the grid that the middle of a dot lies in, `half` the dots of a column and `from` its first column
/// and row.
fn triangle(across: i64, down: i64, half: i64, from: (i64, i64)) -> Option<Triangle> {
    let column = from.0 + across.div_euclid(half);
    let row = from.1 + (2 * down).div_euclid(half);
    // In halves of a dot, how far it is over the column and, on the same scale, over the row.
    let over = 2 * across.rem_euclid(half) + 1;
    let under = 2 * (2 * down).rem_euclid(half) + 2;
    let points_right = (column + row).rem_euclid(2) == 1;
    let inside = match points_right {
        true => under < 2 * half - over,
        false => under < over,
    };
    let row = if inside { row } else { row + 1 };
    Some((i32::try_from(column).ok()?, i32::try_from(row).ok()?))
}

/// `rows`, each a zero and its dots as red, green, blue and opacity, as a PNG.
fn encode(width: u32, height: u32, rows: &[u8]) -> Option<Vec<u8>> {
    let mut packed = ZlibEncoder::new(Vec::new(), Compression::default());
    packed.write_all(rows).ok()?;
    let packed = packed.finish().ok()?;
    let mut head = [width.to_be_bytes(), height.to_be_bytes()].concat();
    head.extend([8, 6, 0, 0, 0]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [(b"IHDR", &head[..]), (b"IDAT", &packed), (b"IEND", &[])] {
        png.extend(u32::try_from(data.len()).ok()?.to_be_bytes());
        let mut sum = Crc::new();
        sum.update(kind);
        sum.update(data);
        png.extend(kind);
        png.extend(data);
        png.extend(sum.sum().to_be_bytes());
    }
    Some(png)
}

/// The corner of the square of `window` columns each way that holds the most of `sizes`, each a column and what it holds.
pub(super) fn busiest(sizes: &[([i32; 2], i64)], window: i32) -> Option<[i32; 2]> {
    let mut held: HashMap<[i32; 2], i64> = HashMap::new();
    for ([x, z], size) in sizes {
        for dx in 0..window {
            for dz in 0..window {
                *held.entry([x - dx, z - dz]).or_default() += size;
            }
        }
    }
    let most = held.into_iter().max_by_key(|(at, size)| (*size, *at))?;
    Some(most.0)
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    /// The size and the dots of `png`.
    fn read(png: &[u8]) -> (usize, usize, Vec<u8>) {
        let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        let mut rows = Vec::new();
        let packed = &png[41..41 + number(33)];
        flate2::read::ZlibDecoder::new(packed)
            .read_to_end(&mut rows)
            .unwrap();
        (number(16), number(20), rows)
    }

    #[test]
    fn a_block_is_a_cube_with_three_faces() {
        let mut scene = Scene::default();
        assert!(scene.png().is_none());
        scene.put([5, 7, 5], [200, 100, 50]);
        let (width, height, rows) = read(&scene.png().unwrap());
        assert_eq!((width, height), (32, 32));
        let dot = |x: usize, y: usize| {
            let at = y * (4 * width + 1) + 1 + 4 * x;
            <[u8; 4]>::try_from(&rows[at..at + 4]).unwrap()
        };
        assert_eq!(dot(16, 10), [200, 100, 50, 255]);
        assert_eq!(dot(8, 18), [160, 80, 40, 255]);
        assert_eq!(dot(24, 18), [124, 62, 31, 255]);
        assert_eq!(dot(0, 0)[3], 0);
        let filled = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .filter(|(x, y)| dot(*x, *y)[3] > 0)
            .count();
        assert!((400..=464).contains(&filled), "{filled}");
    }

    #[test]
    fn the_nearer_block_hides_the_other_in_any_order() {
        let mut one = Scene::default();
        let mut other = Scene::default();
        one.put([0, 0, 0], [255, 0, 0]);
        one.put([1, 1, 1], [0, 255, 0]);
        other.put([1, 1, 1], [0, 255, 0]);
        other.put([0, 0, 0], [255, 0, 0]);
        assert_eq!(one.png(), other.png());
        assert_eq!(one.seen.len(), 6, "the back one is covered whole");
        assert!(one.seen.values().all(|(_, [r, ..])| *r == 0));
    }

    #[test]
    fn a_big_build_fits() {
        let mut scene = Scene::default();
        for x in 0..160 {
            for z in 0..160 {
                scene.put([x, (x * z) % 200, z], [9, 9, 9]);
            }
        }
        let (width, height, _) = read(&scene.png().unwrap());
        assert!(width <= 960 && height <= 960, "{width} {height}");
    }

    #[test]
    fn the_fullest_part_is_found() {
        let sizes = [([0, 0], 50), ([20, 20], 30), ([22, 21], 30), ([-9, 4], 40)];
        let [x, z] = busiest(&sizes, 5).unwrap();
        assert!((18..=20).contains(&x) && (17..=20).contains(&z));
        assert_eq!(busiest(&[], 5), None);
    }
}
