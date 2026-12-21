//! Turning measurements of a display in Windows HDR mode into an MHC2
//! calibration profile.
//!
//! In HDR, Windows' pipeline (per Microsoft's MHC2 documentation) is:
//!
//! 1. **Matrix.** The app's linear scRGB → CIE XYZ → *our* 3×3 adjustment
//!    (the MHC2 matrix) → linear BT.2020, the wire's color space. Unlike in
//!    SDR, the profile's declared primaries play no part here: the display
//!    itself maps BT.2020 onto its own primaries.
//! 2. **Encode** with PQ (SMPTE ST 2084), absolute luminance up to 10,000 cd/m².
//! 3. **Lookup tables**, one per channel, applied to the PQ-encoded signal
//!    just before it leaves the graphics card.
//!
//! So calibrating in HDR means:
//!
//! * **Tone.** Measure a gray ladder and fit, for each wire channel, which PQ
//!   signal gives which light. The tables then make every channel track PQ.
//!   The panel's overall level is kept as measured (on a laptop the
//!   brightness slider scales HDR too), so we fix the *shape* and the color
//!   of the grays, not the brightness. Above the range where the panel tracks
//!   (its peak, or where it dims large bright areas), the tables fade back to
//!   unchanged, so highlights are left to the display's own tone mapping.
//!   The grays are then measured once more through the first tables, and any
//!   tint left is corrected level by level.
//! * **Color.** Measure a few known colors to learn how the display renders
//!   BT.2020 signals, and set the matrix so colors come out right.
//! * **Metadata.** Record the real black, peak and primaries in the profile:
//!   Windows hands them to HDR apps and games for their tone mapping.

use super::icc::Mhc2;
use super::icc_write::{Colorants, DisplayProfile, ToneCurve};
use super::matrix::Mat3;
use super::mhc2_calibration::{ChannelCurve, GrayCorrection, GrayShares, LUT_SIZE, mhc2_matrix, xyz_of_column};
use super::rgb_space::{RgbSpace, TransferFunction};
use super::temperature::D65;
use super::xyz::{Xy, Xyz};

/// Gray levels measured, in cd/m² requested (absolute, as PQ means them).
pub const LADDER: [f64; 18] =
    [0.5, 1.0, 2.0, 3.0, 5.0, 8.0, 12.0, 20.0, 35.0, 50.0, 80.0, 120.0, 203.0, 300.0, 400.0, 600.0, 800.0, 1000.0];

/// The white level at which colors are measured, cd/m². Low enough that
/// every display shows it full-screen without dimming.
pub const REFERENCE_WHITE: f64 = 100.0;

/// The levels over which the panel's overall scale is judged.
const SCALE_RANGE: (f64, f64) = (25.0, 203.0);

/// Linear BT.709 (scRGB) values, in cd/m², for the sRGB primaries at the
/// reference white level.
pub fn srgb_inputs() -> [[f64; 3]; 3] {
    std::array::from_fn(|c| {
        let mut v = [0.0; 3];
        v[c] = REFERENCE_WHITE;
        v
    })
}

/// Linear BT.709 values (some negative) for the BT.2020 primaries at the
/// reference level. A display clips them to its own gamut, so they measure
/// the panel's real primaries.
pub fn wide_inputs() -> [[f64; 3]; 3] {
    let to709 = RgbSpace::srgb().xyz_to_rgb() * RgbSpace::rec2020().rgb_to_xyz();
    std::array::from_fn(|c| {
        let mut v = [0.0; 3];
        v[c] = REFERENCE_WHITE;
        to709.apply(v)
    })
}

/// Absolute XYZ (cd/m²) of a linear BT.709 input.
fn xyz_of_709(c: [f64; 3]) -> [f64; 3] {
    RgbSpace::srgb().rgb_to_xyz().apply(c)
}

/// Linear BT.2020 wire values (cd/m²) of a linear BT.709 input.
fn wire_of_709(c: [f64; 3]) -> [f64; 3] {
    (RgbSpace::rec2020().xyz_to_rgb() * RgbSpace::srgb().rgb_to_xyz()).apply(c)
}

fn pq_code(nits: f64) -> f64 {
    TransferFunction::Pq.encode(nits / 10_000.0)
}

fn pq_nits(code: f64) -> f64 {
    TransferFunction::Pq.decode(code) * 10_000.0
}

fn sub(a: Xyz, b: Xyz) -> [f64; 3] {
    [a.x - b.x, a.y - b.y, a.z - b.z]
}

/// A black reading that isn't light. Near black the instrument returns a
/// fixed noise value (about 0.074 cd/m² with impossible X and Z) instead of
/// a measurement; subtracting it would tint every dark gray. An OLED's black
/// is effectively zero, so use that.
pub fn physical_black(b: Xyz) -> Xyz {
    if b.y < 0.2 && (b.x.min(b.z) < 0.0 || b.x > 2.0 * b.y) { Xyz::new(0.0, 0.0, 0.0) } else { b }
}

/// What was measured through the pass-through profile.
#[derive(Debug, Clone, PartialEq)]
pub struct HdrMeasurements {
    pub black: Xyz,
    /// (requested cd/m², reading) for each [`LADDER`] level, gray.
    pub grays: Vec<(f64, Xyz)>,
    /// The [`srgb_inputs`] colors.
    pub srgb: [Xyz; 3],
    /// The [`wide_inputs`] colors.
    pub wide: [Xyz; 3],
}

/// What the display does with HDR signals.
#[derive(Debug, Clone, PartialEq)]
pub struct HdrModel {
    pub black: Xyz,
    /// Linear BT.2020 wire values (cd/m²) → XYZ (cd/m², black excluded), as
    /// the display renders them at the reference level.
    pub response: Mat3,
    /// Each wire channel's light versus its PQ signal, relative to `top`.
    pub curves: [ChannelCurve; 3],
    /// Each channel's output at the highest ladder level, in `response` units.
    pub top: [f64; 3],
    /// Measured / requested luminance over the mid levels (the brightness
    /// slider and the panel's own level). The calibration keeps it.
    pub scale: f64,
    /// Up to here (cd/m² requested) the panel tracks PQ within 10%.
    pub track_max: f64,
    /// The brightest gray measured, cd/m².
    pub peak: f64,
    /// The panel's own primaries (from the clipped BT.2020 primaries).
    pub primaries: [Option<Xy>; 3],
    /// Measured / requested luminance for each ladder level.
    pub tracking: Vec<(f64, f64)>,
}

impl HdrModel {
    pub fn from_measurements(m: &HdrMeasurements) -> Result<HdrModel, String> {
        if m.grays.len() < 4 {
            return Err("too few gray levels measured".into());
        }
        let m = &HdrMeasurements { black: physical_black(m.black), ..m.clone() };
        // How wire values become light: measured = R · wire.
        let measured = Mat3::from_columns(sub(m.srgb[0], m.black), sub(m.srgb[1], m.black), sub(m.srgb[2], m.black));
        let inputs = srgb_inputs().map(wire_of_709);
        let wire = Mat3::from_columns(inputs[0], inputs[1], inputs[2]);
        let response = measured * wire.inverse().ok_or("bad input colors")?;
        let unmix = response.inverse().ok_or("the measured colors are not independent: is the sensor on the screen?")?;

        let tracking: Vec<(f64, f64)> = m.grays.iter().map(|&(n, xyz)| (n, (xyz.y - m.black.y) / n)).collect();
        let mut mid: Vec<f64> =
            tracking.iter().filter(|(n, _)| (SCALE_RANGE.0..=SCALE_RANGE.1).contains(n)).map(|&(_, r)| r).collect();
        if mid.is_empty() {
            return Err("no gray levels between 25 and 203 cd/m² were measured".into());
        }
        mid.sort_by(f64::total_cmp);
        let scale = mid[mid.len() / 2];
        if scale <= 0.01 {
            return Err("the grays measured almost no light: is the sensor on the screen?".into());
        }
        let mut track_max = SCALE_RANGE.0;
        for &(n, r) in tracking.iter().filter(|(n, _)| *n >= SCALE_RANGE.0) {
            if (r / scale - 1.0).abs() > 0.1 {
                break;
            }
            track_max = n;
        }
        let peak = m.grays.iter().map(|g| g.1.y).fold(0.0, f64::max);

        // Each gray's light split into the three wire channels.
        let outputs: Vec<(f64, [f64; 3])> = m.grays.iter().map(|&(n, xyz)| (n, unmix.apply(sub(xyz, m.black)))).collect();
        let top = outputs.last().map(|o| o.1).ok_or("no grays")?;
        if top.iter().any(|&t| t <= 0.0) {
            return Err("a channel gave no light at the brightest gray".into());
        }
        let mut curves = Vec::new();
        for c in 0..3 {
            let mut points = vec![(0.0, 0.0)];
            points.extend(outputs.iter().map(|(n, o)| (pq_code(*n), o[c] / top[c])));
            curves.push(ChannelCurve::new(points)?);
        }
        let curves: [ChannelCurve; 3] = curves.try_into().map_err(|_| "three channels expected".to_owned())?;
        let primaries = std::array::from_fn(|c| Xyz::from_array(sub(m.wide[c], m.black)).xy());
        Ok(HdrModel { black: m.black, response, curves, top, scale, track_max, peak, primaries, tracking })
    }

    /// The [`LADDER`] levels where the panel tracks PQ, so the tables can
    /// correct them.
    pub fn tracked_levels(&self) -> impl Iterator<Item = f64> + '_ {
        LADDER.into_iter().filter(|n| *n <= self.track_max)
    }

    /// The PQ signal each channel's table gets for a gray of `nits`, with
    /// `matrix` in use.
    pub fn gray_codes(matrix: &Mat3, nits: f64) -> [f64; 3] {
        (RgbSpace::rec2020().xyz_to_rgb() * *matrix).apply(xyz_of_709([nits; 3])).map(|n| pq_code(n.max(0.0)))
    }

    /// How to correct grays, from (requested cd/m², reading) pairs measured
    /// with `matrix` and uncorrected tables. They should have the color of
    /// `white`, measured the same way at [`REFERENCE_WHITE`], and be as much
    /// brighter or dimmer as asked. `None` if the readings make no sense.
    pub fn gray_correction(&self, matrix: &Mat3, white: Xyz, grays: &[(f64, Xyz)]) -> Option<GrayCorrection> {
        let to_channels = self.response.inverse()?;
        let shares = |xyz: Xyz| to_channels.apply(sub(xyz, self.black));
        let full = shares(white);
        if grays.is_empty() || full.iter().any(|f| !f.is_finite() || *f <= 0.0) {
            return None;
        }
        let points: Vec<GrayShares> = grays
            .iter()
            .map(|&(n, xyz)| GrayShares {
                codes: Self::gray_codes(matrix, n),
                wanted: full.map(|f| f * n / REFERENCE_WHITE),
                got: shares(xyz),
                light: xyz.y - self.black.y,
            })
            .collect();
        Some(GrayCorrection::from_shares(&points))
    }

    /// The MHC2 lookup tables (PQ signal in → PQ signal out).
    pub fn lookup_tables(&self, gray: &GrayCorrection, size: usize) -> [Vec<f64>; 3] {
        let (fade_from, fade_to) = (pq_code(self.track_max), pq_code(2.0 * self.track_max));
        std::array::from_fn(|c| {
            let mut best = 0.0f64;
            (0..size)
                .map(|i| {
                    let v = i as f64 / (size - 1) as f64;
                    // In `response` units a channel should give exactly the
                    // nits it is asked for; the matrix sets the final level.
                    let wanted = pq_nits(v) * gray.factor(c, v) / self.top[c];
                    let fixed = if wanted <= 1.0 { self.curves[c].signal_for(wanted) } else { v };
                    let weight = ((fade_to - v) / (fade_to - fade_from)).clamp(0.0, 1.0);
                    best = best.max(weight * fixed + (1.0 - weight) * v);
                    best
                })
                .collect()
        })
    }

    /// The matrix that makes every color come out at `scale` × its absolute
    /// XYZ, once the tables make the channels track.
    pub fn initial_matrix(&self) -> Option<Mat3> {
        let b = RgbSpace::rec2020().rgb_to_xyz();
        Some(scale(b * self.response.inverse()?, self.scale))
    }
}

fn scale(m: Mat3, k: f64) -> Mat3 {
    Mat3(m.0.map(|row| row.map(|v| v * k)))
}

/// Correct the matrix from what the [`srgb_inputs`] measured (black
/// subtracted) with `current` installed. The chain after the matrix is
/// linear, measured = P · current · X, and we want P · new · X = k · X.
pub fn refine_matrix(current: &Mat3, measured: &Mat3, k: f64) -> Option<Mat3> {
    let inputs = srgb_inputs().map(xyz_of_709);
    let x = Mat3::from_columns(inputs[0], inputs[1], inputs[2]);
    Some(scale(*current * x * measured.inverse()?, k))
}

/// Per-channel gains that put white where the primaries say it should be.
///
/// The matrix is fitted to the three primaries, which assumes the display
/// adds light linearly: white = red + green + blue. Real panels deviate a
/// little (the channels' tables, their interaction), so white can land off
/// D65 even when every primary is right. `predicted` is the sum of the
/// measured primaries (black subtracted), `measured` the white they should
/// add up to, both with the same matrix installed. The gains are found in
/// the display's own channels (`response`) and applied to the BT.2020 wire
/// channels the matrix feeds, so the primaries' colors don't move; only
/// their balance does. Returns the XYZ→XYZ correction to put after the
/// matrix (`correction · matrix`), or `None` if the readings make no sense.
pub fn white_correction(response: &Mat3, predicted: [f64; 3], measured: [f64; 3]) -> Option<(Mat3, [f64; 3])> {
    let to_channels = response.inverse()?;
    let want = to_channels.apply(predicted);
    let got = to_channels.apply(measured);
    if want.iter().chain(&got).any(|v| *v <= 0.0) {
        return None;
    }
    let gains: [f64; 3] = std::array::from_fn(|c| want[c] / got[c]);
    let b = RgbSpace::rec2020().rgb_to_xyz();
    Some((b * Mat3::diagonal(gains) * b.inverse()?, gains))
}

/// The HDR profile. `primaries` are declared as metadata only (in HDR they
/// don't affect the conversion); `None` declares BT.2020.
pub fn hdr_profile(
    description: String,
    primaries: [Option<Xy>; 3],
    min_nits: f64,
    max_nits: f64,
    matrix: &Mat3,
    luts: [Vec<f64>; 3],
    note: &str,
) -> DisplayProfile {
    let r2020 = RgbSpace::rec2020();
    let space = RgbSpace {
        name: "display",
        red: primaries[0].unwrap_or(r2020.red),
        green: primaries[1].unwrap_or(r2020.green),
        blue: primaries[2].unwrap_or(r2020.blue),
        white: D65,
        transfer: TransferFunction::Pq,
    };
    let m = space.rgb_to_xyz();
    DisplayProfile {
        description,
        copyright: "Made with colorprobe".into(),
        red: xyz_of_column(&m, 0),
        green: xyz_of_column(&m, 1),
        blue: xyz_of_column(&m, 2),
        white: D65.to_xyz(1.0),
        luminance: max_nits,
        tone: ToneCurve::Srgb,
        colorants: Colorants::Absolute,
        mhc2: Mhc2 {
            // Windows may refuse a zero black; an OLED's is "unmeasurably low".
            min_nits: min_nits.max(0.0005),
            max_nits,
            matrix: mhc2_matrix(matrix),
            lut_size: luts[0].len() as u32,
            luts,
        },
        note: Some(format!("{{'Generator':'colorprobe','Mode':'HDR',{note}}}")),
    }
}

/// Identity tables of the usual size.
pub fn identity_luts() -> [Vec<f64>; 3] {
    std::array::from_fn(|_| (0..LUT_SIZE).map(|i| i as f64 / (LUT_SIZE - 1) as f64).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_correction_undoes_a_channel_imbalance() {
        // A display whose white comes out with red 3% high and blue 2% low
        // relative to what its primaries add up to.
        let response = RgbSpace::rec2020().rgb_to_xyz();
        let predicted = response.apply([60.0, 60.0, 60.0]);
        let measured = response.apply([61.8, 60.0, 58.8]);
        let (c, gains) = white_correction(&response, predicted, measured).unwrap();
        assert!((gains[0] - 60.0 / 61.8).abs() < 1e-9 && (gains[2] - 60.0 / 58.8).abs() < 1e-9);
        let fixed = c.apply(measured);
        for i in 0..3 {
            assert!((fixed[i] - predicted[i]).abs() < 1e-6, "{fixed:?} vs {predicted:?}");
        }
    }

    /// A fake HDR display: renders BT.2020 accurately but at 0.8 × level,
    /// each channel with a slightly wrong curve, and a peak at 600 cd/m².
    fn render(wire: [f64; 3]) -> Xyz {
        let warp = [1.05, 1.0, 0.93];
        let lin = std::array::from_fn::<f64, 3, _>(|c| {
            let n = (wire[c] * 0.8).clamp(0.0, 600.0);
            // A gamma-like error in the PQ domain.
            pq_nits(pq_code(n).powf(warp[c]))
        });
        Xyz::from_array(RgbSpace::rec2020().rgb_to_xyz().apply(lin))
    }

    fn measure() -> HdrMeasurements {
        HdrMeasurements {
            black: Xyz::new(0.0, 0.0, 0.0),
            grays: LADDER.iter().map(|&n| (n, render([n; 3]))).collect(),
            srgb: srgb_inputs().map(|c| render(wire_of_709(c))),
            wide: wide_inputs().map(|c| render(wire_of_709(c))),
        }
    }

    #[test]
    fn noise_black_counts_as_zero() {
        assert_eq!(physical_black(Xyz::new(0.196, 0.0744, -0.0003)), Xyz::new(0.0, 0.0, 0.0));
        let lcd = Xyz::new(0.145, 0.153, 0.17);
        assert_eq!(physical_black(lcd), lcd);
    }

    #[test]
    fn model_finds_scale_and_peak() {
        let model = HdrModel::from_measurements(&measure()).unwrap();
        assert!((model.scale - 0.8).abs() < 0.05, "scale {}", model.scale);
        assert!(model.track_max >= 300.0 && model.track_max < 1000.0, "track {}", model.track_max);
        assert!(model.peak > 450.0 && model.peak <= 600.5, "peak {}", model.peak);
    }

    #[test]
    fn tables_are_monotonic_and_fade_to_identity() {
        let model = HdrModel::from_measurements(&measure()).unwrap();
        for lut in model.lookup_tables(&GrayCorrection::none(), 1024) {
            assert!(lut.windows(2).all(|w| w[1] >= w[0]));
            assert!((lut[1023] - 1.0).abs() < 1e-9);
        }
    }

    /// The whole pipeline: input XYZ → matrix → BT.2020 → PQ → tables → display.
    fn calibrated(model: &HdrModel, m: &Mat3, luts: &[Vec<f64>; 3], c709: [f64; 3]) -> Xyz {
        let wire = (RgbSpace::rec2020().xyz_to_rgb() * *m).apply(xyz_of_709(c709));
        let out = std::array::from_fn(|c| {
            let lut = &luts[c];
            let x = pq_code(wire[c].max(0.0)) * (lut.len() - 1) as f64;
            let (i, f) = (x.floor() as usize, x.fract());
            let v = if i + 1 < lut.len() { lut[i] * (1.0 - f) + lut[i + 1] * f } else { lut[i] };
            pq_nits(v)
        });
        let _ = model;
        render(out)
    }

    #[test]
    fn calibration_fixes_grays_and_colors() {
        let model = HdrModel::from_measurements(&measure()).unwrap();
        let m = model.initial_matrix().unwrap();
        let luts = model.lookup_tables(&GrayCorrection::none(), 4096);
        for n in [5.0, 50.0, 100.0, 200.0] {
            let g = calibrated(&model, &m, &luts, [n; 3]);
            assert!((g.y / (model.scale * n) - 1.0).abs() < 0.03, "gray {n}: {}", g.y);
            let duv = g.uv().unwrap().distance(D65.to_uv());
            assert!(duv < 0.003, "gray {n}: duv {duv}");
        }
        let red = calibrated(&model, &m, &luts, [100.0, 0.0, 0.0]).xy().unwrap();
        assert!((red.x - 0.64).abs() < 0.005 && (red.y - 0.33).abs() < 0.005, "red {red:?}");
    }

    /// A display whose grays pick up a yellow tint between black and white
    /// once the first tables are in use.
    #[test]
    fn gray_correction_removes_a_tint() {
        let model = HdrModel::from_measurements(&measure()).unwrap();
        let m = model.initial_matrix().unwrap();
        let show = |luts: &[Vec<f64>; 3], n: f64| {
            let light = calibrated(&model, &m, luts, [n; 3]);
            let space = RgbSpace::rec2020();
            let mut rgb = space.xyz_to_rgb().apply(light.to_array());
            // Strongest at 10 cd/m², gone at 1 and 100.
            rgb[2] *= 1.0 - 0.08 * (1.0 - (n / 10.0).log10().abs()).max(0.0);
            Xyz::from_array(space.rgb_to_xyz().apply(rgb))
        };
        let first = model.lookup_tables(&GrayCorrection::none(), 4096);
        let white = show(&first, REFERENCE_WHITE);
        let grays: Vec<(f64, Xyz)> = model.tracked_levels().map(|n| (n, show(&first, n))).collect();
        let correction = model.gray_correction(&m, white, &grays).unwrap();
        let second = model.lookup_tables(&correction, 4096);
        let tint = |luts: &[Vec<f64>; 3], n: f64| show(luts, n).uv().unwrap().distance(white.uv().unwrap());
        assert!(tint(&first, 10.0) > 0.004, "{}", tint(&first, 10.0));
        for n in [2.0, 4.0, 10.0, 30.0, 60.0, 100.0, 200.0] {
            assert!(tint(&second, n) < 0.001, "at {n}: {}", tint(&second, n));
            let level = show(&second, n).y / (white.y * n / REFERENCE_WHITE);
            assert!((level - 1.0).abs() < 0.01, "at {n}: {level}");
        }
        for lut in &second {
            assert!(lut.windows(2).all(|w| w[1] >= w[0]) && (lut[4095] - 1.0).abs() < 1e-9);
        }
    }

    #[test]
    fn refine_is_identity_when_already_right() {
        let current = Mat3::IDENTITY;
        let inputs = srgb_inputs().map(xyz_of_709);
        let measured = scale(Mat3::from_columns(inputs[0], inputs[1], inputs[2]), 0.8);
        let new = refine_matrix(&current, &measured, 0.8).unwrap();
        for (i, row) in new.0.iter().enumerate() {
            for (j, v) in row.iter().enumerate() {
                assert!((v - if i == j { 1.0 } else { 0.0 }).abs() < 1e-9);
            }
        }
    }
}
