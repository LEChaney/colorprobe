//! Turning measurements of a display into an MHC2 calibration profile.
//!
//! One profile has to serve two situations:
//!
//! * **Auto Color Management (ACM) on.** Windows reads the primaries and
//!   white the profile declares, and converts every app's linear colors to
//!   that RGB space itself. Apps are told the display is sRGB.
//! * **ACM off.** Windows passes app values through. Color-managed apps read
//!   the profile and convert their colors to the same RGB space themselves.
//!
//! Either way the result is encoded with the sRGB curve and goes through the
//! MHC2 stage (matrix, then one lookup table per channel) in the graphics
//! card. So if *everything the panel needs* is either in the declared
//! primaries or in the lookup tables, both routes give the same light:
//!
//! * **Declared primaries**: the panel's real red, green and blue, with a D65
//!   white.
//! * **Lookup tables**: make each channel follow the target tone curve, and
//!   dim the stronger channels so that full R = G = B really is that white.
//! * **The MHC2 matrix stays identity.** Windows applies it between the two,
//!   in a space that depends on whether ACM is on, so a correction there
//!   would be right in one mode and wrong in the other.
//! * **The profile's own tone curves say sRGB**, whatever the target. That is
//!   the encoding Windows uses under ACM. Apps that use it too send the same
//!   values, and the tables then give them the same tone.
//!
//! The panel is measured "bare" through a temporary pass-through profile
//! (sRGB primaries, identity matrix, identity curves), under which Windows
//! hands app values to the panel unchanged.

use super::adaptation::Method;
use super::icc::Mhc2;
use super::icc_write::{Colorants, DisplayProfile, ToneCurve};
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

/// The RGB space the calibrated display offers to Windows and to apps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeviceSpace {
    /// Linear device RGB (1,1,1 = white) → XYZ, with a D65 white of Y = 1.
    /// This is what the profile declares.
    pub declared: Mat3,
    /// The share of its full light each panel channel gives at device value
    /// 1.0. The lookup tables apply it. The strongest channel has 1.
    pub gains: [f64; 3],
}

impl DeviceSpace {
    /// From the panel's measured primaries. With [`WhiteTarget::Native`] the
    /// primaries are declared as they look to an eye adapted to the panel's
    /// white, so that white counts as D65 and needs no correction.
    pub fn new(model: &NativeModel, white: WhiteTarget) -> Option<DeviceSpace> {
        let native = model.white();
        let panel = scale(model.matrix(), 1.0 / native.y);
        let seen = match white {
            WhiteTarget::D65 => panel,
            WhiteTarget::Native => Method::Bradford.matrix(native.scaled(1.0 / native.y), D65.to_xyz(1.0)) * panel,
        };
        DeviceSpace::with_d65_white(seen, [1.0; 3])
    }

    /// Move a space's white to D65 by dimming channels: `drive` is how much
    /// of each channel D65 takes.
    fn with_d65_white(declared: Mat3, gains: [f64; 3]) -> Option<DeviceSpace> {
        let drive = declared.inverse()?.apply(D65.to_xyz(1.0).to_array());
        let gains: [f64; 3] = std::array::from_fn(|c| gains[c] * drive[c]);
        let peak = gains.iter().copied().fold(f64::MIN, f64::max);
        if !gains.iter().all(|g| g.is_finite() && *g > 0.0) {
            return None;
        }
        Some(DeviceSpace { declared: declared * Mat3::diagonal(drive), gains: gains.map(|g| g / peak) })
    }

    /// Correct the space from how the display `responded` with it in use: a
    /// matrix from linear device RGB to XYZ in cd/m² (black subtracted).
    /// `target` is the light linear sRGB should give.
    ///
    /// A linear sRGB color c becomes device RGB d = declared⁻¹ · S · c, where
    /// S is sRGB's matrix, and gives the light response · d. For that to be
    /// target · c, declared must be S · target⁻¹ · response.
    pub fn refine(&self, response: &Mat3, target: &Mat3) -> Option<DeviceSpace> {
        let declared = RgbSpace::srgb().rgb_to_xyz() * target.inverse()? * *response;
        DeviceSpace::with_d65_white(declared, self.gains)
    }

    /// The response (see [`DeviceSpace::refine`]) when what was measured is
    /// linear sRGB → XYZ, converted to this space on the way.
    pub fn response_from_srgb(&self, measured: &Mat3) -> Mat3 {
        *measured * RgbSpace::srgb().xyz_to_rgb() * self.declared
    }

    /// The 8-bit values a color-managed app sends for an sRGB color when ACM
    /// is off: converted to this space and encoded with the sRGB curve.
    pub fn app_values(&self, srgb: [f64; 3]) -> Option<[u8; 3]> {
        let space = RgbSpace::srgb();
        let xyz = space.rgb_to_xyz().apply(srgb.map(|v| space.transfer.decode(v)));
        let device = self.declared.inverse()?.apply(xyz);
        Some(device.map(|v| (space.transfer.encode(v.clamp(0.0, 1.0)) * 255.0).round() as u8))
    }
}

/// Adjust `target` so that white lands where it should, not just red, green
/// and blue.
///
/// [`DeviceSpace::refine`] gets the three primaries right and assumes white is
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

/// How much more or less light each channel should give in grays than its own
/// ramp says, by signal level.
///
/// The tables are built from red, green and blue measured one at a time, and
/// so assume a gray is the sum of the three. On many LCDs it isn't quite: a
/// channel gives a little more or less light when the others are lit, which
/// tints the grays between black and white. Measuring grays through the first
/// tables shows by how much. White itself is not corrected here, but by
/// [`balance_target`].
#[derive(Debug, Clone, PartialEq)]
pub struct GrayCorrection {
    /// One curve per channel, starting at signal 0.
    channels: [FactorCurve; 3],
}

#[derive(Debug, Clone, PartialEq)]
struct FactorCurve {
    codes: Vec<f64>,
    factors: Vec<f64>,
    slopes: Vec<f64>,
}

/// One gray as measured, split into the display's channels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrayShares {
    /// The encoded signal each channel's table gets.
    pub codes: [f64; 3],
    pub wanted: [f64; 3],
    pub got: [f64; 3],
    /// Its light above black, cd/m².
    pub light: f64,
}

impl GrayCorrection {
    /// Largest correction of a channel's light, up or down.
    const LIMIT: f64 = 0.25;
    /// Grays this dim (cd/m² above black) are corrected only half: readings
    /// get noisy there.
    const DIM: f64 = 0.05;

    /// Leaves everything as it is.
    pub fn none() -> GrayCorrection {
        GrayCorrection {
            channels: [(); 3].map(|()| FactorCurve { codes: vec![0.0, 1.0], factors: vec![1.0; 2], slopes: vec![0.0; 2] }),
        }
    }

    /// From grays measured through tables without a correction. They should
    /// have the color of `white` (measured the same way) and follow `tone`.
    /// `None` if the readings make no sense.
    pub fn from_grays(model: &NativeModel, tone: TransferFunction, white: Xyz, grays: &[Reading]) -> Option<GrayCorrection> {
        let to_channels = model.matrix().inverse()?;
        let shares = |xyz: Xyz| to_channels.apply(sub(xyz, model.black).to_array());
        let full = shares(white);
        if full.iter().any(|f| !f.is_finite() || *f <= 0.0) {
            return None;
        }
        let mut points: Vec<GrayShares> = grays
            .iter()
            .filter(|g| g.code > 0.0 && g.code < 1.0)
            .map(|gray| GrayShares {
                codes: [gray.code; 3],
                wanted: full.map(|f| f * tone.decode(gray.code)),
                got: shares(gray.xyz),
                light: gray.xyz.y - model.black.y,
            })
            .collect();
        if points.is_empty() {
            return None;
        }
        // White stays as it is.
        points.push(GrayShares { codes: [1.0; 3], wanted: full, got: full, light: white.y });
        Some(GrayCorrection::from_shares(&points))
    }

    /// From any grays. Signals above the brightest one get the same
    /// correction as that one.
    pub fn from_shares(grays: &[GrayShares]) -> GrayCorrection {
        let channels = std::array::from_fn(|c| {
            let mut points = vec![(0.0, 1.0)];
            for gray in grays {
                let light = gray.light.max(0.0);
                let trust = light / (light + Self::DIM);
                let ratio = gray.wanted[c] / gray.got[c];
                // Too dark to tell the channel from black.
                let ratio = if gray.got[c] > 0.0 && ratio.is_finite() { ratio } else { 1.0 };
                points.push((gray.codes[c], 1.0 + (ratio - 1.0).clamp(-Self::LIMIT, Self::LIMIT) * trust));
            }
            points.sort_by(|a, b| a.0.total_cmp(&b.0));
            points.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);
            if points.len() < 2 {
                points.push((1.0, 1.0));
            }
            let (codes, factors): (Vec<f64>, Vec<f64>) = points.into_iter().unzip();
            let slopes = pchip_slopes(&codes, &factors);
            FactorCurve { codes, factors, slopes }
        });
        GrayCorrection { channels }
    }

    /// What to multiply a channel's light by at encoded signal `code`.
    pub fn factor(&self, channel: usize, code: f64) -> f64 {
        let FactorCurve { codes, factors, slopes } = &self.channels[channel];
        pchip(codes, factors, slopes, code.clamp(0.0, codes[codes.len() - 1]))
    }
}

/// The MHC2 lookup tables: for each encoded signal v, the panel signal
/// that gives the light the target tone curve promises for v, with each
/// channel dimmed to its share (`gains`) and adjusted for grays.
pub fn lookup_tables(model: &NativeModel, tone: TransferFunction, gains: [f64; 3], gray: &GrayCorrection, size: usize) -> [Vec<f64>; 3] {
    std::array::from_fn(|c| {
        let mut highest = 0.0f64;
        (0..size)
            .map(|i| {
                let v = i as f64 / (size - 1) as f64;
                // The color's linear light d arrives encoded as v = sRGB(d).
                // For an sRGB tone the panel should show d itself; for a
                // gamma 2.2 tone it should show v^2.2 (which is what an app's
                // sRGB-encoded gray value v looks like on a 2.2 display).
                let signal = model.curves[c].signal_for(gains[c] * tone.decode(v) * gray.factor(c, v));
                // A table that went down again would reverse a gradient.
                highest = highest.max(signal);
                highest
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
pub fn calibrated_profile(
    model: &NativeModel,
    targets: Targets,
    space: &DeviceSpace,
    gray: &GrayCorrection,
    description: String,
) -> DisplayProfile {
    let peak = model.matrix().apply(space.gains)[1];
    DisplayProfile {
        description,
        copyright: "Made with colorprobe".into(),
        red: xyz_of_column(&space.declared, 0),
        green: xyz_of_column(&space.declared, 1),
        blue: xyz_of_column(&space.declared, 2),
        white: D65.to_xyz(1.0),
        luminance: peak,
        // Not the target tone: see the module docs.
        tone: ToneCurve::Srgb,
        colorants: Colorants::AdaptedToD50,
        mhc2: Mhc2 {
            min_nits: model.black.y.max(0.0),
            max_nits: peak,
            matrix: mhc2_matrix(&Mat3::IDENTITY),
            lut_size: LUT_SIZE as u32,
            luts: lookup_tables(model, targets.tone, space.gains, gray, LUT_SIZE),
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

/// A lookup table's value at signal `v` (0..1), interpolated.
pub fn lut_at(lut: &[f64], v: f64) -> f64 {
    let Some(last) = lut.len().checked_sub(1) else { return v };
    let x = v.clamp(0.0, 1.0) * last as f64;
    let i = (x.floor() as usize).min(last.saturating_sub(1));
    let t = x - i as f64;
    lut[i] + (lut[(i + 1).min(last)] - lut[i]) * t
}

/// A deliberately wrong profile, to see whether Windows applies a profile's
/// matrix and curves at all: identity except that every curve is raised to
/// `power` and the matrix scales each channel by `scale`.
pub fn exaggerated_profile(power: f64, scale: [f64; 3], description: &str) -> DisplayProfile {
    exaggerate(uncorrected_profile(&RgbSpace::srgb(), description), power, scale)
}

/// Replace a profile's MHC2 matrix and curves with the deliberately wrong
/// ones of [`exaggerated_profile`], keeping everything else.
pub fn exaggerate(mut profile: DisplayProfile, power: f64, scale: [f64; 3]) -> DisplayProfile {
    profile.mhc2.luts = std::array::from_fn(|_| (0..LUT_SIZE).map(|i| i as f64 / (LUT_SIZE - 1) as f64).collect());
    profile.mhc2.matrix = mhc2_matrix(&Mat3::diagonal(scale));
    for lut in &mut profile.mhc2.luts {
        for v in lut.iter_mut() {
            *v = v.powf(power);
        }
    }
    profile.note = Some("{'Generator':'colorprobe','Purpose':'temporary, to test whether Windows applies profiles'}".into());
    profile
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
        colorants: Colorants::Absolute,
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
        let luts = lookup_tables(&model, TransferFunction::Srgb, [1.0; 3], &GrayCorrection::none(), LUT_SIZE);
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

    /// What the calibrated display shows for encoded device values: through
    /// the lookup tables, then the panel.
    fn shown(panel: &(Mat3, f64, Xyz), profile: &DisplayProfile, encoded: [f64; 3]) -> Xyz {
        measure(panel, std::array::from_fn(|c| {
            let lut = &profile.mhc2.luts[c];
            let at = encoded[c].clamp(0.0, 1.0) * (lut.len() - 1) as f64;
            let i = (at as usize).min(lut.len() - 2);
            lut[i] + (lut[i + 1] - lut[i]) * (at - i as f64)
        }))
    }

    const COLORS: [[f64; 3]; 7] = [
        [1.0, 1.0, 1.0], [0.5, 0.5, 0.5], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.8, 0.5, 0.3], [0.1, 0.2, 0.4],
    ];

    /// The two routes to the screen, each using only what it can read from
    /// the profile file, must give the same light.
    #[test]
    fn same_light_with_acm_on_and_off() {
        let panel = fake_panel();
        let model = native(&panel);
        let srgb = RgbSpace::srgb();
        for white in [WhiteTarget::D65, WhiteTarget::Native] {
            for tone in [TransferFunction::Srgb, TransferFunction::Gamma(2.2)] {
                let space = DeviceSpace::new(&model, white).unwrap();
                let profile = calibrated_profile(&model, Targets { white, tone }, &space, &GrayCorrection::none(), "test".into());
                let bytes = profile.to_bytes();
                assert!(profile.mhc2.matrix == mhc2_matrix(&Mat3::IDENTITY));

                // ACM on: Windows undoes the D50 adaptation and converts XYZ
                // to the declared primaries and white.
                let file = crate::color::icc::IccProfile::parse(&bytes).unwrap();
                let [red, green, blue] = file.primaries().unwrap();
                let windows = RgbSpace { name: "declared", red, green, blue, white: D65, transfer: TransferFunction::Srgb };
                // ACM off: the app works in D50, with the stored colorants.
                let tag = |sig: &[u8; 4]| {
                    let entry = (0..).map(|i| 132 + 12 * i).find(|&o| &bytes[o..o + 4] == sig).unwrap();
                    let at = u32::from_be_bytes(bytes[entry + 4..entry + 8].try_into().unwrap()) as usize + 8;
                    std::array::from_fn::<f64, 3, _>(|k| {
                        f64::from(i32::from_be_bytes(bytes[at + 4 * k..at + 4 * k + 4].try_into().unwrap())) / 65536.0
                    })
                };
                let app = Mat3::from_columns(tag(b"rXYZ"), tag(b"gXYZ"), tag(b"bXYZ")).inverse().unwrap();
                let d50 = Method::Bradford.matrix(D65.to_xyz(1.0), Xyz::new(0.9642, 1.0, 0.8249));

                for color in COLORS {
                    let xyz = srgb.rgb_to_xyz().apply(color.map(|v| srgb.transfer.decode(v)));
                    let encode = |v: [f64; 3]| v.map(|v| srgb.transfer.encode(v));
                    let on = shown(&panel, &profile, encode(windows.xyz_to_rgb().apply(xyz)));
                    let off = shown(&panel, &profile, encode(app.apply(d50.apply(xyz))));
                    for (a, b) in on.to_array().iter().zip(off.to_array()) {
                        assert!((a - b).abs() < 0.001 * on.y.max(1.0), "{white:?} {tone:?} {color:?}: {on:?} vs {off:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_calibrated_space_shows_srgb_colors_right() {
        let panel = fake_panel();
        let model = native(&panel);
        let target = target_matrix(&model, WhiteTarget::D65);
        let srgb = RgbSpace::srgb();
        let targets = Targets { white: WhiteTarget::D65, tone: TransferFunction::Srgb };
        let space = DeviceSpace::new(&model, targets.white).unwrap();
        let profile = calibrated_profile(&model, targets, &space, &GrayCorrection::none(), "test".into());
        for color in COLORS {
            let linear = color.map(|v| srgb.transfer.decode(v));
            let device = space.declared.inverse().unwrap().apply(srgb.rgb_to_xyz().apply(linear));
            let got = sub(shown(&panel, &profile, device.map(|v| srgb.transfer.encode(v))), model.black);
            let want = Xyz::from_array(target.apply(linear));
            assert!((got.y - want.y).abs() < 0.01 * want.y + 0.05, "{color:?}: {got:?} vs {want:?}");
            let (g, w) = (got.xy().unwrap(), want.xy().unwrap());
            assert!((g.x - w.x).abs() < 0.002 && (g.y - w.y).abs() < 0.002, "{color:?}: {g:?} vs {w:?}");
        }
    }

    #[test]
    fn refining_reaches_the_target_whatever_the_display_does() {
        let model = native(&fake_panel());
        let target = target_matrix(&model, WhiteTarget::D65);
        let s = RgbSpace::srgb().rgb_to_xyz();
        let first = DeviceSpace::new(&model, WhiteTarget::D65).unwrap();
        // The channels' light with the gains on, plus something unexpected.
        let odd = Mat3([[1.01, 0.01, 0.0], [0.0, 0.99, 0.01], [0.005, 0.0, 1.02]]);
        let light = |d: &DeviceSpace| odd * model.matrix() * Mat3::diagonal(d.gains);
        let refined = first.refine(&light(&first), &target).unwrap();
        let after = light(&refined) * refined.declared.inverse().unwrap() * s;
        // Right colors; overall brightness may differ a little, since the
        // strongest channel always runs at full.
        let k = after.0[1][1] / target.0[1][1];
        assert!((k - 1.0).abs() < 0.05, "{k}");
        for (a, b) in after.0.iter().flatten().zip(target.0.iter().flatten()) {
            assert!((a / k - b).abs() < 1e-6, "{after:?}");
        }
        let response = first.response_from_srgb(&(light(&first) * first.declared.inverse().unwrap() * s));
        for (a, b) in response.0.iter().flatten().zip(light(&first).0.iter().flatten()) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn balancing_puts_white_on_target_when_the_panel_does_not_add_up() {
        // White comes out with less red and more blue than the sum of the
        // primaries, as measured on a real panel.
        let model = native(&fake_panel());
        let target = target_matrix(&model, WhiteTarget::D65);
        let light = |d: &DeviceSpace| model.matrix() * Mat3::diagonal(d.gains);
        let uneven = [0.985, 1.002, 1.008];
        let white_of = |d: &DeviceSpace| {
            let drive: [f64; 3] = std::array::from_fn(|c| d.gains[c] * uneven[c]);
            Xyz::from_array(model.matrix().apply(drive))
        };

        let first = DeviceSpace::new(&model, WhiteTarget::D65).unwrap();
        let sum = Xyz::from_array(light(&first).apply([1.0; 3]));
        let (balanced, gains) = balance_target(&model, &target, sum, white_of(&first)).unwrap();
        assert!((gains[0] - 1.0 / 0.985).abs() < 1e-6, "{gains:?}");
        let refined = first.refine(&light(&first), &balanced).unwrap();

        let before = white_of(&first).xy().unwrap();
        let after = white_of(&refined).xy().unwrap();
        assert!((before.x - D65.x).abs() > 0.001);
        assert!((after.x - D65.x).abs() < 1e-6 && (after.y - D65.y).abs() < 1e-6, "{after:?}");
        assert!(refined.gains.iter().all(|&g| g <= 1.0 + 1e-9));
    }

    /// Grays through the tables on a panel where channels influence each
    /// other between black and white, as measured on a real TN panel.
    #[test]
    fn gray_correction_removes_the_tint_of_a_panel_that_does_not_add_up() {
        let panel = fake_panel();
        let model = native(&panel);
        let targets = Targets { white: WhiteTarget::D65, tone: TransferFunction::Gamma(2.2) };
        let space = DeviceSpace::new(&model, targets.white).unwrap();
        // `noise` is a relative error of the reading, alternating by level.
        let gray = |profile: &DisplayProfile, code: f64, noise: f64| {
            let lut = |c: usize| {
                let at = code * (LUT_SIZE - 1) as f64;
                let i = (at as usize).min(LUT_SIZE - 2);
                let l: &Vec<f64> = &profile.mhc2.luts[c];
                l[i] + (l[i + 1] - l[i]) * (at - i as f64)
            };
            let light: [f64; 3] = std::array::from_fn(|c| lut(c).powf(2.4));
            let mid = code * (1.0 - code) * 4.0;
            let odd = [1.0 + 0.02 * mid, 1.0 - 0.05 * mid, 1.0 + 0.04 * mid];
            let v = panel.0.apply(std::array::from_fn(|c| light[c] * odd[c] * (1.0 + noise)));
            Xyz::from_array([v[0] + model.black.x, v[1] + model.black.y, v[2] + model.black.z])
        };
        let first = calibrated_profile(&model, targets, &space, &GrayCorrection::none(), "test".into());
        let grays: Vec<Reading> = (1..16)
            .map(|i| f64::from(i) / 16.0)
            .enumerate()
            .map(|(i, code)| Reading { code, xyz: gray(&first, code, if i % 2 == 0 { 0.001 } else { -0.001 }) })
            .collect();
        let correction = GrayCorrection::from_grays(&model, targets.tone, gray(&first, 1.0, 0.0), &grays).unwrap();
        let second = calibrated_profile(&model, targets, &space, &correction, "test".into());

        let white = gray(&second, 1.0, 0.0);
        let error = |profile: &DisplayProfile, code: f64| {
            let light = sub(gray(profile, code, 0.0), model.black);
            let level = light.y / (sub(white, model.black).y * code.powf(2.2)) - 1.0;
            (light.uv().unwrap().distance(D65.to_uv()), level.abs())
        };
        assert!(error(&first, 0.5).0 > 0.004);
        // Also between the measured levels.
        for code in [0.2, 0.34, 0.5, 0.66, 0.8, 0.97] {
            let (tint, level) = error(&second, code);
            assert!(tint < 0.0008 && level < 0.01, "at {code}: tint {tint}, level {level}");
        }
        assert!((error(&second, 1.0).0 - error(&first, 1.0).0).abs() < 1e-9, "white must not move");
        for lut in &second.mhc2.luts {
            assert!(lut.windows(2).all(|w| w[1] >= w[0]));
        }
    }

    #[test]
    fn gray_correction_ignores_what_it_cannot_measure() {
        let model = native(&fake_panel());
        let white = Xyz::from_array(model.matrix().apply([1.0; 3]));
        // Exactly black, and slightly below it: no usable color.
        let dark = [0.02, 0.05].map(|code| Reading { code, xyz: model.black.scaled(1.0 - code) });
        let c = GrayCorrection::from_grays(&model, TransferFunction::Srgb, white, &dark).unwrap();
        assert!((0..3).all(|ch| (0..=20).all(|i| (c.factor(ch, f64::from(i) / 20.0) - 1.0).abs() < 1e-9)));
        assert!(GrayCorrection::from_grays(&model, TransferFunction::Srgb, white, &[]).is_none());
        assert!(GrayCorrection::from_grays(&model, TransferFunction::Srgb, model.black, &dark).is_none());
    }

    #[test]
    fn the_calibrated_profile_reads_back() {
        let model = native(&fake_panel());
        let targets = Targets { white: WhiteTarget::D65, tone: TransferFunction::Srgb };
        let space = DeviceSpace::new(&model, targets.white).unwrap();
        let bytes = calibrated_profile(&model, targets, &space, &GrayCorrection::none(), "test".into()).to_bytes();
        let back = crate::color::icc::IccProfile::parse(&bytes).unwrap();
        let p3 = RgbSpace::display_p3();
        assert!((back.red.unwrap().x - p3.red.x).abs() < 0.002);
        assert_eq!(back.mhc2.unwrap().lut_size, LUT_SIZE as u32);
        assert!(crate::color::icc::IccProfile::parse(&passthrough_profile().to_bytes()).is_ok());
        let test = exaggerated_profile(1.6, [1.0, 1.0, 0.6], "test");
        assert!(crate::color::icc::IccProfile::parse(&test.to_bytes()).is_ok());
        let mid = test.mhc2.luts[0][LUT_SIZE / 2];
        assert!((mid - (0.5f64).powf(1.6)).abs() < 0.002, "{mid}");
        assert_eq!(*test.mhc2.luts[2].last().unwrap(), 1.0);
    }
}
