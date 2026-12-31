//! Maps HDR video (PQ, HLG and Dolby Vision without a compatible base layer) to the SDR scene the compositor mixes.
use crate::native_hdr::{HLG_NOMINAL_PEAK_NITS, SDR_REFERENCE_WHITE_NITS};
use std::ffi::c_int;

const PQ: c_int = 1;
const HLG: c_int = 2;
const DOLBY_VISION: c_int = 3;
const PIECES: usize = 8;
/// Grid points per axis of the lookup table.
const GRID: usize = 49;
/// swscale uses as many for the step before this one.
const THREADS: usize = 4;

/// A table point holds its three channels in one integer, so one multiplication weighs all of them. A lane fits a
/// byte with `VALUE_BITS` of fraction after weighing.
const LANE_BITS: u32 = 21;
const VALUE_BITS: u32 = 6;
const WEIGHT_BITS: u32 = 7;
const ROUND: u64 =
    (1 << (VALUE_BITS + WEIGHT_BITS - 1)) * (1 | 1 << LANE_BITS | 1 << (2 * LANE_BITS));

const WHITE: f64 = SDR_REFERENCE_WHITE_NITS as f64;
const BT2020_TO_BT709: [f64; 9] = [
    1.660491, -0.587641, -0.072850, -0.124550, 1.132900, -0.008349, -0.018151, -0.100579, 1.118730,
];
const DOLBY_LMS_TO_BT2020: [f64; 9] = [
    3.06441879,
    -2.16597676,
    0.10155818,
    -0.65612108,
    1.78554118,
    -0.12943749,
    0.01736321,
    -0.04725154,
    1.03004253,
];

/// The adapter's `Color` in video/decoder.c.
#[repr(C)]
#[derive(Clone, PartialEq)]
pub(crate) struct Color {
    kind: c_int,
    full_range: c_int,
    bt709_matrix: c_int,
    pivots: [c_int; 3],
    mmr_order: [[c_int; PIECES]; 3],
    peak_nits: f64,
    code_max: f64,
    pivot: [[f64; PIECES + 1]; 3],
    coef: [[[f64; 22]; PIECES]; 3],
    ycc_to_rgb: [f64; 9],
    ycc_offset: [f64; 3],
    rgb_to_lms: [f64; 9],
}

impl Color {
    pub(crate) fn is_hdr(&self) -> bool {
        self.kind != 0
    }

    /// Linear BT.2020 light in nits for 16-bit code values given as 0..1.
    fn nits(&self, code: [f64; 3]) -> [f64; 3] {
        if self.kind == DOLBY_VISION {
            // The curves work on the code values of the base layer's own bit depth.
            let raw = code.map(|v| (v * (self.code_max + 1.) / self.code_max).min(1.));
            let ycc: [f64; 3] = std::array::from_fn(|c| self.reshape(c, raw) - self.ycc_offset[c]);
            let lms = multiply(&self.ycc_to_rgb, ycc).map(pq_to_nits);
            return multiply(&DOLBY_LMS_TO_BT2020, multiply(&self.rgb_to_lms, lms))
                .map(|v| v.max(0.));
        }
        let [y, u, v] = if self.full_range != 0 {
            [code[0], code[1] - 0.5, code[2] - 0.5]
        } else {
            [
                (code[0] * 256. - 16.) / 219.,
                (code[1] * 256. - 128.) / 224.,
                (code[2] * 256. - 128.) / 224.,
            ]
        };
        let (kr, kb) = if self.bt709_matrix != 0 {
            (0.2126, 0.0722)
        } else {
            (0.2627, 0.0593)
        };
        let r = y + 2. * (1. - kr) * v;
        let b = y + 2. * (1. - kb) * u;
        let g = (y - kr * r - kb * b) / (1. - kr - kb);
        let rgb = [r, g, b].map(|v| v.clamp(0., 1.));
        if self.kind == PQ {
            return rgb.map(pq_to_nits);
        }
        debug_assert_eq!(self.kind, HLG);
        let scene = rgb.map(|v| {
            if v <= 0.5 {
                v * v / 3.
            } else {
                (((v - 0.55991073) / 0.17883277).exp() + 0.28466892) / 12.
            }
        });
        let gain = f64::from(HLG_NOMINAL_PEAK_NITS) * luminance(scene).powf(0.2);
        scene.map(|v| v * gain)
    }

    fn reshape(&self, c: usize, raw: [f64; 3]) -> f64 {
        let pieces = (self.pivots[c].max(1) - 1) as usize;
        if pieces == 0 {
            return raw[c];
        }
        let pivots = &self.pivot[c][..=pieces];
        let x = raw[c].clamp(pivots[0], pivots[pieces]);
        let piece = pivots[1..pieces]
            .iter()
            .filter(|pivot| x >= **pivot)
            .count();
        let coef = &self.coef[c][piece];
        let order = self.mmr_order[c][piece] as usize;
        if order == 0 {
            return (coef[0] + (coef[1] + coef[2] * x) * x).clamp(0., 1.);
        }
        let [a, b, d] = raw;
        let terms = [a, b, d, a * b, a * d, b * d, a * b * d];
        let mut sum = coef[0];
        for power in 0..order {
            for (term, coef) in terms.iter().zip(&coef[1 + power * 7..]) {
                sum += coef * term.powi(power as i32 + 1);
            }
        }
        sum.clamp(0., 1.)
    }
}

fn multiply(m: &[f64; 9], v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|row| (0..3).map(|c| m[row * 3 + c] * v[c]).sum())
}

fn luminance([r, g, b]: [f64; 3]) -> f64 {
    0.2627 * r + 0.6780 * g + 0.0593 * b
}

fn pq_to_nits(value: f64) -> f64 {
    let e = value.clamp(0., 1.).powf(32. / 2523.);
    let ratio = (e - 0.8359375).max(0.) / (18.8515625 - 18.6875 * e);
    10000. * ratio.powf(16384. / 2610.)
}

fn nits_to_pq(nits: f64) -> f64 {
    let y = (nits / 10000.).clamp(0., 1.).powf(2610. / 16384.);
    ((0.8359375 + 18.8515625 * y) / (1. + 18.6875 * y)).powf(2523. / 32.)
}

/// The BT.2390 curve: keeps darker light as it is and rolls the source peak off to SDR white.
fn roll_off(nits: f64, peak: f64) -> f64 {
    let source = nits_to_pq(peak);
    let limit = nits_to_pq(WHITE) / source;
    if limit >= 1. {
        return nits;
    }
    let e = (nits_to_pq(nits) / source).min(1.);
    let knee = 1.5 * limit - 0.5;
    if e <= knee {
        return nits;
    }
    let t = (e - knee) / (1. - knee);
    let (t2, t3) = (t * t, t * t * t);
    let rolled = (2. * t3 - 3. * t2 + 1.) * knee
        + (t3 - 2. * t2 + t) * (1. - knee)
        + (3. * t2 - 2. * t3) * limit;
    pq_to_nits(rolled * source)
}

fn to_sdr(nits: [f64; 3], peak: f64) -> u64 {
    let brightest = nits[0].max(nits[1]).max(nits[2]);
    let gain = if brightest > 0. {
        roll_off(brightest, peak) / brightest / WHITE
    } else {
        0.
    };
    let light = nits.map(|v| v * gain);
    let gray = luminance(light).min(1.);
    let rgb = multiply(&BT2020_TO_BT709, light);
    // A color outside BT.709 moves toward its own gray just far enough to fit, which keeps its hue.
    let keep = rgb.iter().fold(1f64, |keep, &v| {
        if v < 0. {
            keep.min(gray / (gray - v))
        } else if v > 1. {
            keep.min((1. - gray) / (v - gray))
        } else {
            keep
        }
    });
    let [r, g, b] = rgb.map(|v| {
        let v = (gray + (v - gray) * keep).clamp(0., 1.);
        let encoded = if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        (encoded * f64::from(255 << VALUE_BITS)).round() as u64
    });
    r | g << LANE_BITS | b << (2 * LANE_BITS)
}

/// A 3D table from HDR code values to SDR bytes. Computing the color math for every pixel is far too slow.
pub(crate) struct ToneTable {
    color: Color,
    points: Vec<u64>,
}

impl ToneTable {
    pub(crate) fn new(color: &Color) -> Self {
        let peak = if color.peak_nits > 0. {
            color.peak_nits.min(10000.)
        } else {
            f64::from(HLG_NOMINAL_PEAK_NITS)
        };
        let mut points = vec![0; GRID * GRID * GRID];
        std::thread::scope(|scope| {
            let layers = GRID.div_ceil(THREADS);
            for (part, points) in points.chunks_mut(layers * GRID * GRID).enumerate() {
                scope.spawn(move || {
                    for (index, point) in points.iter_mut().enumerate() {
                        let index = index + part * layers * GRID * GRID;
                        let code = [index / (GRID * GRID), index / GRID % GRID, index % GRID]
                            .map(|v| v as f64 / (GRID - 1) as f64);
                        *point = to_sdr(color.nits(code), peak);
                    }
                });
            }
        });
        Self {
            color: color.clone(),
            points,
        }
    }

    pub(crate) fn fits(&self, color: &Color) -> bool {
        self.color == *color
    }

    /// `planes` holds the rows of the three 16-bit little-endian planes; the result is packed RGB.
    pub(crate) fn convert(&self, planes: &[Vec<&[u8]>; 3], row: usize) -> Vec<u8> {
        let height = planes[0].len();
        let mut pixels = vec![0; row * height];
        let rows = height.div_ceil(THREADS);
        std::thread::scope(|scope| {
            for (part, pixels) in pixels.chunks_mut(rows * row).enumerate() {
                scope.spawn(move || {
                    for (y, pixels) in pixels.chunks_exact_mut(row).enumerate() {
                        let y = y + part * rows;
                        let [a, b, c] = [0, 1, 2].map(|p| planes[p][y].as_chunks::<2>().0);
                        for (((pixel, a), b), c) in pixels
                            .as_chunks_mut::<3>()
                            .0
                            .iter_mut()
                            .zip(a)
                            .zip(b)
                            .zip(c)
                        {
                            let code = [a, b, c].map(|v| u16::from_le_bytes(*v));
                            *pixel = self.sample(code);
                        }
                    }
                });
            }
        });
        pixels
    }

    /// Tetrahedral interpolation. The odd grid has points at neutral chroma, so grays stay gray.
    #[inline]
    fn sample(&self, code: [u16; 3]) -> [u8; 3] {
        const STEP: [u32; 3] = [(GRID * GRID) as u32, GRID as u32, 1];
        const STEP_BITS: u32 = 12;
        const _: () = assert!(STEP[0] < 1 << STEP_BITS);
        let mut base = 0;
        // Each axis packs its position inside the cell above its table step, so ordering them needs no branches.
        let [x, y, z] = [0, 1, 2].map(|axis| {
            let position = u32::from(code[axis]) * (GRID as u32 - 1);
            base += (position >> 16) * STEP[axis];
            (position >> (16 - WEIGHT_BITS) & ((1 << WEIGHT_BITS) - 1)) << STEP_BITS | STEP[axis]
        });
        let high = x.max(y).max(z);
        let low = x.min(y).min(z);
        let middle = x + y + z - high - low;
        let step = |axis: u32| axis & ((1 << STEP_BITS) - 1);
        let [high_weight, middle_weight, low_weight] =
            [high, middle, low].map(|axis| u64::from(axis >> STEP_BITS));
        let last = base + STEP[0] + STEP[1] + STEP[2];
        let point = |index: u32| self.points[index as usize];
        let mixed = point(base) * ((1 << WEIGHT_BITS) - high_weight)
            + point(base + step(high)) * (high_weight - middle_weight)
            + point(last - step(low)) * (middle_weight - low_weight)
            + point(last) * low_weight
            + ROUND;
        [0, 1, 2].map(|c| (mixed >> (c * LANE_BITS + VALUE_BITS + WEIGHT_BITS)) as u8)
    }
}
