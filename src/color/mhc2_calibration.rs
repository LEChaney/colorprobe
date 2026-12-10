//! Turning measurements of a display into an MHC2 calibration profile.
//!
//! Windows' color pipeline (with Auto Color Management on) treats every
//! app's colors as linear light and converts them in three steps:
//!
//! 1. **Matrix.** scRGB → CIE XYZ → *our* 3×3 adjustment (the MHC2 matrix)
//!    → the panel's own RGB, using the primaries the profile declares.
//! 2. **Encode** for the wire, with the sRGB curve (SDR).
//! 3. **Lookup tables.** One curve per channel (the MHC2 LUTs), applied to
//!    the encoded signal just before it leaves the graphics card.
//!
//! So calibrating means three things:
//!
//! * **Declare the true primaries.** Measure full red, green and blue on the
//!   bare panel, so step 1 lands colors in the right place.
//! * **Fix the tone response** in step 3. Measure how much light each channel
//!   gives at each signal level, and build curves that make "sRGB-encoded
//!   value v" produce exactly the light the sRGB curve promises.
//! * **Pick the white** with the matrix. A panel's own white is rarely D65;
//!   the matrix can dim the strongest channel so that full white is D65.
//!
//! The panel is measured "bare" through a temporary pass-through profile
//! (sRGB primaries, identity matrix, identity curves), under which Windows
//! hands app values to the panel unchanged.

use super::adaptation::Method;
use super::icc::Mhc2;
use super::icc_write::{DisplayProfile, ToneCurve};
use super::matrix::Mat3;
use super::rgb_space::{RgbSpace, TransferFunction};
use super::temperature::D65;
use super::xyz::Xyz;

/// One measured patch: a signal level (0..1) and the light it produced.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub code: f64,
    pub xyz: Xyz,
}

/// Measurements of the bare panel.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeMeasurements {
    /// All channels at 0.
    pub black: Xyz,
    /// For red, green and blue: that channel alone at several levels, with
    /// the others at 0. Each ramp must include level 1.0.
    pub ramps: [Vec<Reading>; 3],
}

/// How one channel's light output grows with its signal.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelCurve {
    codes: Vec<f64>,
    /// Light as a fraction of the channel's maximum, raised to 1/2.2 so that
    /// it is close to a straight line in the signal (smooth to interpolate).
    shaped: Vec<f64>,
    slopes: Vec<f64>,
}

const SHAPE: f64 = 2.2;

impl ChannelCurve {
    /// Build from (signal, relative light) points. The light values are made
    /// non-decreasing (measurement noise near black can wobble).
    pub fn new(mut points: Vec<(f64, f64)>) -> Result<ChannelCurve, String> {
        points.retain(|p| p.0.is_finite() && p.1.is_finite());
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        points.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);
        if points.len() < 3 {
            return Err("a channel needs at least 3 measured levels".into());
        }
        let mut best = 0.0f64;
        let codes: Vec<f64> = points.iter().map(|p| p.0).collect();
        let shaped: Vec<f64> = points
            .iter()
            .map(|p| {
                best = best.max(p.1.clamp(0.0, 1.0));
                best.powf(1.0 / SHAPE)
            })
            .collect();
        let slopes = pchip_slopes(&codes, &shaped);
        Ok(ChannelCurve { codes, shaped, slopes })
    }

    /// Relative light (0..1) at signal `code` (0..1).
    pub fn light(&self, code: f64) -> f64 {
        pchip(&self.codes, &self.shaped, &self.slopes, code.clamp(0.0, 1.0)).max(0.0).powf(SHAPE)
    }

    /// The signal that gives relative light `target`.
    pub fn signal_for(&self, target: f64) -> f64 {
        let target = target.clamp(0.0, 1.0);
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..50 {
            let mid = 0.5 * (lo + hi);
            if self.light(mid) < target {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        0.5 * (lo + hi)
    }
}

/// Monotone cubic (Fritsch–Carlson) slopes: never overshoots, so a
/// non-decreasing set of points gives a non-decreasing curve.
fn pchip_slopes(x: &[f64], y: &[f64]) -> Vec<f64> {
    let n = x.len();
    let d: Vec<f64> = (0..n - 1).map(|i| (y[i + 1] - y[i]) / (x[i + 1] - x[i])).collect();
    let mut m = vec![0.0; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        if d[i - 1] * d[i] <= 0.0 {
            m[i] = 0.0;
        } else {
            let (h0, h1) = (x[i] - x[i - 1], x[i + 1] - x[i]);
            let (w1, w2) = (2.0 * h1 + h0, h1 + 2.0 * h0);
            m[i] = (w1 + w2) / (w1 / d[i - 1] + w2 / d[i]);
        }
    }
    m
}

fn pchip(x: &[f64], y: &[f64], m: &[f64], t: f64) -> f64 {
    let i = match x.iter().position(|&v| v > t) {
        Some(0) => 0,
        Some(i) => i - 1,
        None => x.len() - 2,
    };
    let h = x[i + 1] - x[i];
    let s = ((t - x[i]) / h).clamp(0.0, 1.0);
    let (s2, s3) = (s * s, s * s * s);
    (2.0 * s3 - 3.0 * s2 + 1.0) * y[i] + (s3 - 2.0 * s2 + s) * h * m[i] + (-2.0 * s3 + 3.0 * s2) * y[i + 1] + (s3 - s2) * h * m[i + 1]
}

/// What the bare panel does: its black, its primaries and its tone curves.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeModel {
    pub black: Xyz,
    /// Full red, green and blue with black subtracted, in cd/m².
    pub primaries: [Xyz; 3],
    pub curves: [ChannelCurve; 3],
}

impl NativeModel {
    pub fn from_measurements(m: &NativeMeasurements) -> Result<NativeModel, String> {
        let names = ["red", "green", "blue"];
        let mut primaries = [Xyz::default(); 3];
        let mut curves = Vec::new();
        for (c, ramp) in m.ramps.iter().enumerate() {
            let full = ramp
                .iter()
                .find(|r| (r.code - 1.0).abs() < 1e-9)
                .ok_or_else(|| format!("the {} ramp has no full-level reading", names[c]))?;
            let p = sub(full.xyz, m.black);
            let pp: f64 = p.to_array().iter().map(|v| v * v).sum();
            if p.y <= 0.0 || pp <= 0.0 {
                return Err(format!("full {} measured no light", names[c]));
            }
            primaries[c] = p;
            // Each reading's share of full output: project onto the primary.
            let mut points = vec![(0.0, 0.0)];
            for r in ramp {
                let v = sub(r.xyz, m.black).to_array();
                let share = v.iter().zip(p.to_array()).map(|(a, b)| a * b).sum::<f64>() / pp;
                points.push((r.code, share));
            }
            curves.push(ChannelCurve::new(points)?);
        }
        let curves: [ChannelCurve; 3] = curves.try_into().map_err(|_| "three channels expected".to_owned())?;
        Ok(NativeModel { black: m.black, primaries, curves })
    }

    /// Linear panel RGB (each 0..1) → XYZ in cd/m², black excluded.
    pub fn matrix(&self) -> Mat3 {
        let [r, g, b] = self.primaries.map(Xyz::to_array);
        Mat3::from_columns(r, g, b)
    }

    /// Full white (black excluded), cd/m².
    pub fn white(&self) -> Xyz {
        Xyz::from_array(self.matrix().apply([1.0; 3]))
    }
}

fn sub(a: Xyz, b: Xyz) -> Xyz {
    Xyz::from_array([a.x - b.x, a.y - b.y, a.z - b.z])
}

fn scale(m: Mat3, k: f64) -> Mat3 {
    Mat3(m.0.map(|row| row.map(|v| v * k)))
}

/// Which white full R = G = B should produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhiteTarget {
    /// sRGB's own white. The panel's strongest channel is dimmed to get it,
    /// costing a little peak brightness.
    D65,
    /// The panel's own white, at full brightness. Colors are adapted to it
    /// (Bradford), the way your eye would adapt.
    Native,
}

/// What the calibration aims for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Targets {
    pub white: WhiteTarget,
    /// The tone response: sRGB, or a pure power such as 2.2.
    pub tone: TransferFunction,
}

/// The light every sRGB color should produce once calibrated: a matrix
/// from linear sRGB (1,1,1 = white) to XYZ in cd/m².
pub fn target_matrix(model: &NativeModel, white: WhiteTarget) -> Mat3 {
    let srgb = RgbSpace::srgb().rgb_to_xyz();
    match white {
        WhiteTarget::D65 => {
            // As bright as possible without any channel going past full.
            let drive = model.matrix().inverse().expect("primaries are independent").apply(srgb.apply([1.0; 3]));
            let peak = drive.iter().copied().fold(f64::MIN, f64::max);
            scale(srgb, 1.0 / peak)
        }
        WhiteTarget::Native => {
            let w = model.white();
            let adapt = Method::Bradford.matrix(D65.to_xyz(1.0), w.scaled(1.0 / w.y));
            scale(adapt * srgb, w.y)
        }
    }
}

/// A first guess at the MHC2 matrix, assuming Windows maps colors by their
/// absolute XYZ: scRGB white (D65, Y = 1) stays D65 and the profile's white
/// has Y = 1. [`refine_matrix`] corrects it from a measurement.
pub fn initial_matrix(model: &NativeModel, target: &Mat3) -> Mat3 {
    let to_srgb = RgbSpace::srgb().xyz_to_rgb();
    scale(*target * to_srgb, 1.0 / model.white().y)
}

/// Correct the MHC2 matrix from what full red, green and blue actually
/// measured (black subtracted) with `current` installed.
///
/// The whole chain is linear: measured = Q · current · S, where S is sRGB's
/// matrix and Q is whatever Windows and the panel do afterwards. We want
/// Q · new · S = target, so new = current · S · measured⁻¹ · target · S⁻¹.
pub fn refine_matrix(current: &Mat3, measured: &Mat3, target: &Mat3) -> Option<Mat3> {
    let s = RgbSpace::srgb().rgb_to_xyz();
    Some(*current * s * measured.inverse()? * *target * s.inverse()?)
}

/// Adjust `target` so that white lands where it should, not just red, green
/// and blue.
///
/// [`refine_matrix`] gets the three primaries right and assumes white is
/// their sum. Real panels deviate: full sRGB red also drives green and blue a
/// little, and small errors at those low levels get "corrected" in a way that
/// adds up to a tint in white. `sum` is what the primaries added up to and
/// `white` what white really measured, both with the same matrix installed
/// and black subtracted. Each panel channel's share of the target is changed
/// by the ratio of the two, also returned. `None` if the readings make no sense.
pub fn balance_target(model: &NativeModel, target: &Mat3, sum: Xyz, white: Xyz) -> Option<(Mat3, [f64; 3])> {
    let to_channels = model.matrix().inverse()?;
    let want = to_channels.apply(sum.to_array());
    let got = to_channels.apply(white.to_array());
    if want.iter().chain(&got).any(|v| !v.is_finite() || *v <= 0.0) {
        return None;
    }
    let gains: [f64; 3] = std::array::from_fn(|c| want[c] / got[c]);
    Some((model.matrix() * Mat3::diagonal(gains) * to_channels * *target, gains))
}

/// Dim `matrix` just enough that white asks no panel channel for more than
/// full, which would clip and tint it.
pub fn fit_white_in_range(model: &NativeModel, matrix: &Mat3) -> Mat3 {
    let white = matrix.apply(D65.to_xyz(model.white().y).to_array());
    let Some(to_channels) = model.matrix().inverse() else { return *matrix };
    let peak = to_channels.apply(white).into_iter().fold(1.0, f64::max);
    scale(*matrix, 1.0 / peak)
}

/// The MHC2 lookup tables: for each encoded signal v, the panel signal
/// that gives the light the target tone curve promises for v.
pub fn lookup_tables(model: &NativeModel, tone: TransferFunction, size: usize) -> [Vec<f64>; 3] {
    std::array::from_fn(|c| {
        (0..size)
            .map(|i| {
                let v = i as f64 / (size - 1) as f64;
                // Windows encoded the color's linear light d as v = sRGB(d).
                // For an sRGB tone the panel should show d itself; for a
                // gamma 2.2 tone it should show v^2.2 (which is what an app's
                // sRGB-encoded gray value v looks like on a 2.2 display).
                let wanted = tone.decode(v);
                model.curves[c].signal_for(wanted)
            })
            .collect()
    })
}

/// Entries in each SDR lookup table.
pub const LUT_SIZE: usize = 1024;

pub(crate) fn xyz_of_column(m: &Mat3, c: usize) -> Xyz {
    Xyz::from_array([m.0[0][c], m.0[1][c], m.0[2][c]])
}

pub(crate) fn mhc2_matrix(m: &Mat3) -> [[f64; 4]; 3] {
    m.0.map(|row| [row[0], row[1], row[2], 0.0])
}

/// The calibrated profile.
pub fn calibrated_profile(model: &NativeModel, targets: Targets, matrix: &Mat3, description: String) -> DisplayProfile {
    let n = model.matrix();
    let white = model.white();
    let normalized = scale(n, 1.0 / white.y);
    let tone = match targets.tone {
        TransferFunction::Gamma(g) => ToneCurve::Gamma(g),
        _ => ToneCurve::Srgb,
    };
    DisplayProfile {
        description,
        copyright: "Made with colorprobe".into(),
        red: xyz_of_column(&normalized, 0),
        green: xyz_of_column(&normalized, 1),
        blue: xyz_of_column(&normalized, 2),
        white: white.scaled(1.0 / white.y),
        luminance: white.y,
        tone,
        mhc2: Mhc2 {
            min_nits: model.black.y.max(0.0),
            max_nits: white.y,
            matrix: mhc2_matrix(matrix),
            lut_size: LUT_SIZE as u32,
            luts: lookup_tables(model, targets.tone, LUT_SIZE),
        },
        note: Some(format!(
            "{{'Generator':'colorprobe','White':'{}','Tone':'{}'}}",
            match targets.white {
                WhiteTarget::D65 => "D65",
                WhiteTarget::Native => "native",
            },
            match targets.tone {
                TransferFunction::Gamma(g) => format!("gamma {g}"),
                _ => "sRGB".into(),
            }
        )),
    }
}

/// The temporary profile used to measure the bare panel: sRGB primaries and
/// white, identity matrix, identity curves. Windows converts sRGB to
/// "sRGB" and leaves the values alone.
pub fn passthrough_profile() -> DisplayProfile {
    uncorrected_profile(&RgbSpace::srgb(), "colorprobe pass-through (temporary)")
}

/// A profile that only tells Windows which primaries and white the display
/// has (`claimed`), and corrects nothing: identity matrix and curves.
pub fn uncorrected_profile(claimed: &RgbSpace, description: &str) -> DisplayProfile {
    let s = claimed.rgb_to_xyz();
    DisplayProfile {
        description: description.into(),
        copyright: "Made with colorprobe".into(),
        red: xyz_of_column(&s, 0),
        green: xyz_of_column(&s, 1),
        blue: xyz_of_column(&s, 2),
        white: claimed.white.to_xyz(1.0),
        luminance: 100.0,
        tone: ToneCurve::Srgb,
        mhc2: Mhc2 {
            min_nits: 0.1,
            max_nits: 100.0,
            matrix: mhc2_matrix(&Mat3::IDENTITY),
            // Full-size identity curves: Windows appears to ignore an MHC2
            // tag with tiny (2-entry) curves while still reporting the
            // profile's primaries, leaving the previous calibration active.
            lut_size: LUT_SIZE as u32,
            luts: std::array::from_fn(|_| (0..LUT_SIZE).map(|i| i as f64 / (LUT_SIZE - 1) as f64).collect()),
        },
        note: Some("{'Generator':'colorprobe','Purpose':'temporary, for measuring without a correction'}".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake panel: Display P3-ish primaries, 200 cd/m², bluish white,
    /// gamma 2.4 per channel, 0.2 cd/m² black.
    fn fake_panel() -> (Mat3, f64, Xyz) {
        let p3 = RgbSpace::display_p3().rgb_to_xyz();
        let tint = Mat3::diagonal([0.95, 1.0, 1.08]);
        (scale(p3 * tint, 200.0), 2.4, Xyz::new(0.19, 0.2, 0.23))
    }

    fn measure(panel: &(Mat3, f64, Xyz), rgb: [f64; 3]) -> Xyz {
        let lin = rgb.map(|v| v.powf(panel.1));
        let v = panel.0.apply(lin);
        Xyz::from_array([v[0] + panel.2.x, v[1] + panel.2.y, v[2] + panel.2.z])
    }

    fn native(panel: &(Mat3, f64, Xyz)) -> NativeModel {
        let levels = [0.03, 0.06, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0];
        let ramps = std::array::from_fn(|c| {
            levels
                .iter()
                .map(|&code| {
                    let mut rgb = [0.0; 3];
                    rgb[c] = code;
                    Reading { code, xyz: measure(panel, rgb) }
                })
                .collect()
        });
        NativeModel::from_measurements(&NativeMeasurements { black: measure(panel, [0.0; 3]), ramps }).unwrap()
    }

    #[test]
    fn recovers_primaries_and_tone() {
        let panel = fake_panel();
        let model = native(&panel);
        for c in 0..3 {
            let want = xyz_of_column(&panel.0, c);
            assert!((model.primaries[c].y - want.y).abs() < 1e-9);
            for code in [0.05, 0.25, 0.5, 0.75] {
                let got = model.curves[c].light(code);
                assert!((got - code.powf(2.4)).abs() < 0.004, "channel {c} at {code}: {got}");
            }
        }
    }

    #[test]
    fn tables_make_the_panel_follow_srgb() {
        let panel = fake_panel();
        let model = native(&panel);
        let luts = lookup_tables(&model, TransferFunction::Srgb, LUT_SIZE);
        for v in [0.1, 0.3, 0.5, 0.8] {
            let i = (v * (LUT_SIZE - 1) as f64).round() as usize;
            let v = i as f64 / (LUT_SIZE - 1) as f64;
            let light = luts[0][i].powf(2.4);
            let want = TransferFunction::Srgb.decode(v);
            assert!((light - want).abs() < 0.003 * want.max(0.05), "at {v}: {light} vs {want}");
        }
        assert!(luts.iter().all(|l| l[0] < 1e-3 && (l[LUT_SIZE - 1] - 1.0).abs() < 1e-6));
    }

    #[test]
    fn d65_target_uses_one_channel_fully_and_hits_d65() {
        let model = native(&fake_panel());
        let t = target_matrix(&model, WhiteTarget::D65);
        let white = Xyz::from_array(t.apply([1.0; 3]));
        let xy = white.xy().unwrap();
        assert!((xy.x - D65.x).abs() < 1e-6 && (xy.y - D65.y).abs() < 1e-6);
        let drive = model.matrix().inverse().unwrap().apply(white.to_array());
        let peak = drive.iter().copied().fold(f64::MIN, f64::max);
        assert!((peak - 1.0).abs() < 1e-9 && drive.iter().all(|&d| d <= 1.0 + 1e-9));
    }

    #[test]
    fn refining_reaches_the_target_whatever_windows_does() {
        // Pretend Windows maps colors relative to white (not absolute): the
        // chain after the matrix is some unknown Q.
        let model = native(&fake_panel());
        let target = target_matrix(&model, WhiteTarget::D65);
        let s = RgbSpace::srgb().rgb_to_xyz();
        let q = scale(Method::Bradford.matrix(D65.to_xyz(1.0), model.white().scaled(1.0 / model.white().y)), 150.0);
        let x0 = initial_matrix(&model, &target);
        let measured = q * x0 * s;
        let x1 = refine_matrix(&x0, &measured, &target).unwrap();
        let after = q * x1 * s;
        for (a, b) in after.0.iter().flatten().zip(target.0.iter().flatten()) {
            assert!((a - b).abs() < 1e-9);
        }
    }

    #[test]
    fn balancing_puts_white_on_target_when_the_panel_does_not_add_up() {
        // White comes out with less red and more blue than the sum of the
        // primaries, as measured on a real panel.
        let model = native(&fake_panel());
        let target = target_matrix(&model, WhiteTarget::D65);
        let n = model.matrix();
        let uneven = n * Mat3::diagonal([0.985, 1.002, 1.008]) * n.inverse().unwrap();
        let s = RgbSpace::srgb().rgb_to_xyz();
        let q = Mat3::diagonal([model.white().y; 3]);
        let white_of = |m: &Mat3| Xyz::from_array((uneven * q * *m * s).apply([1.0; 3]));

        let first = initial_matrix(&model, &target);
        let primaries = q * first * s;
        let sum = Xyz::from_array(primaries.apply([1.0; 3]));
        let (balanced, gains) = balance_target(&model, &target, sum, white_of(&first)).unwrap();
        assert!((gains[0] - 1.0 / 0.985).abs() < 1e-6, "{gains:?}");
        let refined = refine_matrix(&first, &primaries, &balanced).unwrap();

        let before = white_of(&first).xy().unwrap();
        let after = white_of(&refined).xy().unwrap();
        assert!((before.x - D65.x).abs() > 0.001);
        assert!((after.x - D65.x).abs() < 1e-6 && (after.y - D65.y).abs() < 1e-6, "{after:?}");

        let fitted = fit_white_in_range(&model, &refined);
        let drive = n.inverse().unwrap().apply((q * fitted * s).apply([1.0; 3]));
        assert!(drive.iter().all(|&d| d <= 1.0 + 1e-9), "{drive:?}");
    }

    #[test]
    fn the_calibrated_profile_reads_back() {
        let model = native(&fake_panel());
        let targets = Targets { white: WhiteTarget::D65, tone: TransferFunction::Srgb };
        let m = initial_matrix(&model, &target_matrix(&model, targets.white));
        let bytes = calibrated_profile(&model, targets, &m, "test".into()).to_bytes();
        let back = crate::color::icc::IccProfile::parse(&bytes).unwrap();
        let p3 = RgbSpace::display_p3();
        assert!((back.red.unwrap().x - p3.red.x).abs() < 1e-4);
        assert_eq!(back.mhc2.unwrap().lut_size, LUT_SIZE as u32);
        assert!(crate::color::icc::IccProfile::parse(&passthrough_profile().to_bytes()).is_ok());
    }
}
