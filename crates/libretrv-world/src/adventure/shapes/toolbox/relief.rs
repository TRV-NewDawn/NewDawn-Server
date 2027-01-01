//! Noises for ground drawn as land rather than fitted to a recording: gradient noise with its
//! slope, octaves that die down where the ground is already steep ([`Eroded`]), and curves through
//! given points ([`Curve`]). Every one is a function of the seed and the position alone, so that a
//! column needs none of its neighbours. They use exactly rounded operations only.

use serde::Deserialize;

use crate::worldgen::mix;

/// The cosines of 11.25, 33.75, 56.25 and 78.75 degrees: a lattice point's gradient is one of the
/// sixteen directions they give, none along an axis.
const TURNS: [f64; 4] = [
    0.980_785_280_403_230_4,
    0.831_469_612_302_545_2,
    0.555_570_233_019_602_2,
    0.195_090_322_016_128_3,
];

/// What brings one octave near -1 to 1.
const SCALE: f64 = 1.5;

/// How many times shorter each octave's wavelength is than the last's: not 2, so that the octaves'
/// lattices do not fall together.
const LACUNARITY: f64 = 2.03;

/// The gradient of the lattice point `(ix, iz)`.
fn gradient(seed: u64, ix: i64, iz: i64) -> [f64; 2] {
    // The two's complement bits of the coordinates.
    let point = (ix as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (iz as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    let hash = mix(seed ^ point) >> 60;
    let turn = (hash & 3) as usize;
    let (x, z) = (TURNS[turn], TURNS[3 - turn]);
    [
        if hash & 4 == 0 { x } else { -x },
        if hash & 8 == 0 { z } else { -z },
    ]
}

/// Gradient noise with lattice spacing `wave` blocks at `(x, z)`, about -1 to 1, and its slope a
/// block along x and z.
pub(crate) fn sloped(seed: u64, x: f64, z: f64, wave: f64) -> (f64, [f64; 2]) {
    let (fx, fz) = (x / wave, z / wave);
    let (cx, cz) = (fx.floor(), fz.floor());
    let (sx, sz) = (fx - cx, fz - cz);
    // Whole numbers far inside the range of an i64: the conversion is exact.
    let (ix, iz) = (cx as i64, cz as i64);
    let corner = |dx: i64, dz: i64| {
        let [gx, gz] = gradient(seed, ix + dx, iz + dz);
        // 0 or 1: the conversion is exact.
        (gx, gz, gx * (sx - dx as f64) + gz * (sz - dz as f64))
    };
    let (a, b, c, d) = (corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1));
    let fade = |t: f64| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let rate = |t: f64| 30.0 * t * t * (t - 1.0) * (t - 1.0);
    let (u, v) = (fade(sx), fade(sz));
    let across =
        |a: f64, b: f64, c: f64, d: f64| a + u * (b - a) + v * (c - a) + u * v * (a - b - c + d);
    let twist = a.2 - b.2 - c.2 + d.2;
    let along_x = across(a.0, b.0, c.0, d.0) + rate(sx) * (b.2 - a.2 + v * twist);
    let along_z = across(a.1, b.1, c.1, d.1) + rate(sz) * (c.2 - a.2 + u * twist);
    (
        SCALE * across(a.2, b.2, c.2, d.2),
        [SCALE * along_x / wave, SCALE * along_z / wave],
    )
}

/// The seed of octave `k` of a noise of `seed`.
fn octave(seed: u64, k: u32) -> u64 {
    mix(seed ^ u64::from(k).wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

/// Octaves of gradient noise, each half the last's weight, over the weights' sum.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Swell {
    /// The longest wavelength, in blocks.
    pub(crate) wave: f64,
    pub(crate) octaves: u32,
}

impl Swell {
    pub(crate) fn at(&self, seed: u64, x: f64, z: f64) -> f64 {
        let (mut sum, mut total, mut weight, mut wave) = (0.0, 0.0, 1.0, self.wave);
        for k in 0..self.octaves {
            sum += weight * sloped(octave(seed, k), x, z, wave).0;
            total += weight;
            weight *= 0.5;
            wave /= LACUNARITY;
        }
        sum / total.max(1.0)
    }
}

/// Octaves of gradient noise, each weaker the steeper the ones before it already make the ground:
/// smooth floors and flanks under rough crests, as water leaves them, without a simulation.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Eroded {
    pub(crate) wave: f64,
    pub(crate) octaves: u32,
    /// How fast a slope weakens an octave: by `1 / (1 + wear * slope^2)`, the slope that of the
    /// octaves up to it, over the longest wavelength.
    pub(crate) wear: f64,
}

impl Eroded {
    pub(crate) fn at(&self, seed: u64, x: f64, z: f64) -> f64 {
        let (mut sum, mut total, mut weight, mut wave) = (0.0, 0.0, 1.0, self.wave);
        let (mut along_x, mut along_z) = (0.0, 0.0);
        for k in 0..self.octaves {
            let (value, [dx, dz]) = sloped(octave(seed, k), x, z, wave);
            along_x += dx * weight * self.wave;
            along_z += dz * weight * self.wave;
            let slope = along_x * along_x + along_z * along_z;
            sum += weight * value / (1.0 + self.wear * slope);
            total += weight;
            weight *= 0.5;
            wave /= LACUNARITY;
        }
        sum / total.max(1.0)
    }
}

/// A curve through points of rising `x`: smooth, and between two points never past either. Before
/// the first and after the last it stays level.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "Vec<[f64; 2]>")]
pub(crate) struct Curve {
    /// Each point's `x`, `y` and slope.
    points: Box<[[f64; 3]]>,
}

impl TryFrom<Vec<[f64; 2]>> for Curve {
    type Error = String;

    fn try_from(points: Vec<[f64; 2]>) -> Result<Self, String> {
        let rising = points.windows(2).all(|pair| pair[0][0] < pair[1][0]);
        if points.len() < 2 || !rising || points.iter().flatten().any(|v| !v.is_finite()) {
            return Err("a curve takes two points or more, their x rising".to_owned());
        }
        let secant =
            |i: usize| (points[i + 1][1] - points[i][1]) / (points[i + 1][0] - points[i][0]);
        let slope = |i: usize| {
            if i == 0 || i + 1 == points.len() {
                return 0.0;
            }
            // The harmonic mean of the two sides', 0 at a turn: the curve then overshoots no point.
            let (before, after) = (secant(i - 1), secant(i));
            if before * after <= 0.0 {
                0.0
            } else {
                2.0 * before * after / (before + after)
            }
        };
        Ok(Self {
            points: (0..points.len())
                .map(|i| [points[i][0], points[i][1], slope(i)])
                .collect(),
        })
    }
}

impl Curve {
    pub(crate) fn at(&self, x: f64) -> f64 {
        let after = self.points.partition_point(|point| point[0] <= x);
        if after == 0 {
            return self.points[0][1];
        }
        let [x0, y0, m0] = self.points[after - 1];
        let Some(&[x1, y1, m1]) = self.points.get(after) else {
            return y0;
        };
        let width = x1 - x0;
        let t = (x - x0) / width;
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * y0
            + (t3 - 2.0 * t2 + t) * width * m0
            + (3.0 * t2 - 2.0 * t3) * y1
            + (t3 - t2) * width * m1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPOTS: [(f64, f64); 4] = [(0.3, 0.7), (17.5, -300.25), (-1234.4, 987.1), (55.5, 55.5)];

    #[test]
    fn slope_matches_the_values() {
        for (x, z) in SPOTS {
            let (_, [gx, gz]) = sloped(42, x, z, 72.0);
            let at = |x: f64, z: f64| sloped(42, x, z, 72.0).0;
            let h = 1e-4;
            assert!((gx - (at(x + h, z) - at(x - h, z)) / (2.0 * h)).abs() < 1e-6);
            assert!((gz - (at(x, z + h) - at(x, z - h)) / (2.0 * h)).abs() < 1e-6);
        }
    }

    #[test]
    fn noises_stay_near_one() {
        let (swell, eroded) = (
            Swell {
                wave: 90.0,
                octaves: 3,
            },
            Eroded {
                wave: 90.0,
                octaves: 5,
                wear: 0.3,
            },
        );
        let (mut low, mut high) = (0.0f64, 0.0f64);
        for i in 0..40_000 {
            let (x, z) = (f64::from(i % 200) * 7.3, f64::from(i / 200) * 7.3);
            let v = swell.at(7, x, z);
            (low, high) = (low.min(v), high.max(v));
            assert!(v.abs() < 1.2 && eroded.at(7, x, z).abs() < 1.2);
        }
        assert!(low < -0.5 && high > 0.5, "{low} to {high}");
    }

    #[test]
    fn curve_goes_through_its_points_and_past_none() {
        let points = vec![
            [-1.0, 80.0],
            [-0.2, 90.0],
            [0.1, 90.0],
            [0.5, 150.0],
            [0.9, 140.0],
        ];
        let curve = Curve::try_from(points.clone()).expect("a curve");
        for &[x, y] in &points {
            assert!((curve.at(x) - y).abs() < 1e-9);
        }
        for pair in points.windows(2) {
            let ([x0, y0], [x1, y1]) = (pair[0], pair[1]);
            for i in 0..=20 {
                let y = curve.at(x0 + (x1 - x0) * f64::from(i) / 20.0);
                assert!(y >= y0.min(y1) - 1e-9 && y <= y0.max(y1) + 1e-9);
            }
        }
        assert_eq!((curve.at(-9.0), curve.at(9.0)), (80.0, 140.0));
        assert!(Curve::try_from(vec![[0.0, 1.0]]).is_err());
        assert!(Curve::try_from(vec![[0.0, 1.0], [0.0, 2.0]]).is_err());
    }
}
