//! The web probe's test suites: which patches each one shows, and the
//! plain-text report it makes from the readings. Shared by the command line
//! and the GUI.

use std::fmt::Write as _;

use super::analysis::{self, PqStep};
use super::png::{Primaries, Transfer};
use super::{ClientInfo, WebPatch};
use crate::color::rgb_space::{RgbSpace, TransferFunction};
use crate::color::temperature::D65;
use crate::color::xyz::{Xy, Xyz};

/// The tests a run can include.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suite {
    /// Gray ramp of CSS colors: which tone curve the device uses for SDR.
    Sdr,
    /// CSS sRGB, Display P3 and Rec.2020 primaries.
    Gamut,
    /// PQ (HDR) luminance ladder, plus SDR white for reference.
    Hdr,
    /// Untagged and tagged 8-bit PNGs against the same CSS colors.
    Images,
}

impl Suite {
    pub const ALL: [Suite; 4] = [Suite::Sdr, Suite::Gamut, Suite::Hdr, Suite::Images];

    pub fn name(self) -> &'static str {
        match self {
            Suite::Sdr => "SDR tone curve",
            Suite::Gamut => "Gamut (CSS color spaces)",
            Suite::Hdr => "HDR (PQ luminance)",
            Suite::Images => "Images vs CSS",
        }
    }

    pub fn explanation(self) -> &'static str {
        match self {
            Suite::Sdr => {
                "A ramp of gray CSS colors. Fits piecewise sRGB, gamma 2.2, gamma 2.4 and BT.1886 to show \
                 how this device turns SDR values into light."
            }
            Suite::Gamut => {
                "Full red, green and blue written as sRGB, Display P3 and Rec.2020 CSS colors. Shows which \
                 the device reproduces and which it clips."
            }
            Suite::Hdr => {
                "SDR white, then PNG images tagged BT.2020 + PQ that ask for 1 to 10,000 cd/m². Shows \
                 whether the browser shows HDR at all, how closely it follows PQ, and the peak."
            }
            Suite::Images => {
                "8-bit PNGs, untagged and tagged Display P3, against the same CSS colors. Untagged images \
                 should look exactly like CSS (both are sRGB)."
            }
        }
    }

    pub fn parse(s: &str) -> Result<Vec<Suite>, String> {
        s.split(',')
            .map(|t| match t.trim().to_ascii_lowercase().as_str() {
                "sdr" => Ok(Suite::Sdr),
                "gamut" => Ok(Suite::Gamut),
                "hdr" => Ok(Suite::Hdr),
                "images" => Ok(Suite::Images),
                other => Err(format!("unknown suite '{other}': use sdr, gamut, hdr, images")),
            })
            .collect()
    }

    /// The patches, in order.
    pub fn patches(self) -> Vec<WebPatch> {
        match self {
            Suite::Sdr => SDR_LEVELS.iter().map(|&l| WebPatch::css_gray(l)).collect(),
            Suite::Gamut => {
                let mut v: Vec<WebPatch> = GAMUT_SPACES
                    .iter()
                    .flat_map(|(_, css)| {
                        ["1 0 0", "0 1 0", "0 0 1"].map(|c| WebPatch::Css(format!("color({css} {c})")))
                    })
                    .collect();
                v.push(WebPatch::Css("#fff".into()));
                v
            }
            Suite::Hdr => {
                let mut v = vec![WebPatch::Css("#fff".into()), WebPatch::Png8 { rgb: [255; 3], tag: None }];
                v.extend(PQ_LADDER.iter().map(|&n| WebPatch::pq_gray(n)));
                v
            }
            Suite::Images => IMAGE_COLORS
                .iter()
                .flat_map(|&rgb| {
                    [
                        WebPatch::Css(format!("rgb({} {} {})", rgb[0], rgb[1], rgb[2])),
                        WebPatch::Png8 { rgb, tag: None },
                        WebPatch::Png8 { rgb, tag: Some((Primaries::DisplayP3, Transfer::Srgb)) },
                    ]
                })
                .collect(),
        }
    }

    /// The report, from one reading per patch (in [`Suite::patches`] order).
    pub fn report(self, readings: &[Xyz]) -> String {
        if readings.len() != self.patches().len() {
            return format!("{}: expected {} readings, got {}\n", self.name(), self.patches().len(), readings.len());
        }
        match self {
            Suite::Sdr => sdr_report(readings),
            Suite::Gamut => gamut_report(readings),
            Suite::Hdr => hdr_report(readings),
            Suite::Images => images_report(readings),
        }
    }
}

const SDR_LEVELS: [u8; 16] = [0, 5, 10, 16, 24, 32, 48, 64, 80, 96, 128, 160, 192, 224, 240, 255];
pub const PQ_LADDER: [f64; 18] =
    [1.0, 5.0, 10.0, 25.0, 50.0, 100.0, 150.0, 203.0, 300.0, 400.0, 500.0, 600.0, 800.0, 1000.0, 1500.0, 2000.0, 4000.0, 10000.0];
const GAMUT_SPACES: [(&str, &str); 3] = [("sRGB", "srgb"), ("Display P3", "display-p3"), ("Rec.2020", "rec2020")];
const IMAGE_COLORS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [128, 128, 128]];

pub fn fmt_xy(xy: Option<Xy>) -> String {
    xy.map_or("—".into(), |xy| format!("{:.4},{:.4}", xy.x, xy.y))
}

/// What the browser said about itself.
pub fn client_report(c: &ClientInfo) -> String {
    let mut s = format!("Browser at {}\n", c.address);
    for (key, label) in [
        ("userAgent", "user agent"),
        ("screen", "screen (CSS px)"),
        ("devicePixelRatio", "pixel ratio"),
        ("colorDepth", "color depth"),
        ("gamutP3", "reports P3 gamut"),
        ("gamutRec2020", "reports Rec.2020 gamut"),
        ("dynamicRangeHigh", "reports HDR"),
        ("cssDisplayP3", "CSS display-p3 colors"),
        ("cssRec2020", "CSS rec2020 colors"),
    ] {
        let _ = writeln!(s, "  {label:<24} {}", c.field(key).unwrap_or_else(|| "?".into()));
    }
    s
}

fn sdr_report(readings: &[Xyz]) -> String {
    let mut s = String::from("== SDR tone curve ==
");
    // Near zero light the colorimeter can return non-physical XYZ (a
    // negative component, or X far above Y for a gray). That is sensor
    // noise, not light: count it as black.
    let is_noise = |c: &Xyz| c.y < 0.2 && (c.x.min(c.z) < 0.0 || c.x > c.y * 2.0);
    let cleaned: Vec<Xyz> =
        readings.iter().map(|c| if is_noise(c) { Xyz { x: 0.0, y: 0.0, z: 0.0 } } else { *c }).collect();
    if readings.iter().any(is_noise) {
        s.push_str("  (near-black readings that were sensor noise, not light, are shown as 0)
");
    }
    let readings = &cleaned[..];
    let (black, white) = (readings[0], readings[readings.len() - 1]);
    if white.y < black.y * 1.5 + 0.05 {
        s.push_str("  White measured no brighter than black: the colorimeter is not seeing this device's patches.\n");
        return s;
    }
    // Below about 0.002 cd/m² the colorimeter reads noise: an OLED's black
    // is off, so a contrast ratio would be meaningless.
    let contrast = if black.y < 0.002 {
        "below what the sensor can read: true black".to_string()
    } else {
        format!("contrast {:.0}:1", white.y / black.y)
    };
    let _ = writeln!(
        s,
        "  white {:.2} cd/m² at xy {}, black {:.4} cd/m² ({contrast})",
        white.y,
        fmt_xy(white.xy()),
        black.y,
    );
    let _ = writeln!(s, "  {:>5} {:>10} {:>9} {:>9} {:>9} {:>9} {:>8}", "level", "cd/m²", "% white", "sRGB pw", "2.2", "2.4", "Δu′v′");
    let span = white.y - black.y;
    let pct = |f: f64| (black.y + span * f) / white.y * 100.0;
    let mut points = Vec::new();
    for (level, xyz) in SDR_LEVELS.iter().zip(readings) {
        let v = f64::from(*level) / 255.0;
        points.push((v, xyz.y));
        let duv = match (xyz.uv(), white.uv()) {
            (Some(a), Some(b)) if v > 0.05 => format!("{:.4}", a.distance(b)),
            _ => String::new(),
        };
        let _ = writeln!(
            s,
            "  {level:>5} {:>10.4} {:>9.3} {:>9.3} {:>9.3} {:>9.3} {duv:>8}",
            xyz.y,
            xyz.y / white.y * 100.0,
            pct(TransferFunction::Srgb.decode(v)),
            pct(v.powf(2.2)),
            pct(v.powf(2.4)),
        );
    }
    s.push_str("  Fits (RMS error in stops, smaller is better):\n");
    for f in analysis::tone_fits(&points, black.y, white.y) {
        let _ = writeln!(s, "    {:<16} {:.3}", f.name, f.error_stops);
    }
    let _ = writeln!(s, "  Best pure gamma: {:.2}", analysis::best_gamma(&points, black.y, white.y));
    s.push_str("  Δu′v′ is each gray's color difference from white: above ~0.004 the gray looks tinted.\n");
    s
}

fn gamut_report(readings: &[Xyz]) -> String {
    let mut s = String::from("== Primaries (CSS colors) ==\n");
    let _ = writeln!(s, "  {:<18} {:>15} {:>15} {:>8} {:>9}", "requested", "target xy", "measured xy", "Δu′v′", "cd/m²");
    let spaces = [RgbSpace::srgb(), RgbSpace::display_p3(), RgbSpace::rec2020()];
    for (i, xyz) in readings.iter().take(9).enumerate() {
        let (space, (name, _)) = (&spaces[i / 3], GAMUT_SPACES[i / 3]);
        let (cname, target) = [("red", space.red), ("green", space.green), ("blue", space.blue)][i % 3];
        let d = xyz.uv().map_or(f64::NAN, |uv| uv.distance(target.to_uv()));
        let _ = writeln!(s, "  {:<18} {:>15} {:>15} {d:>8.4} {:>9.2}", format!("{name} {cname}"), fmt_xy(Some(target)), fmt_xy(xyz.xy()), xyz.y);
    }
    let white = readings[9];
    let _ = writeln!(s, "  {:<18} {:>15} {:>15} {:>8} {:>9.2}", "white", fmt_xy(Some(D65)), fmt_xy(white.xy()), "", white.y);
    s.push_str(
        "  Δu′v′ under ~0.005: reproduced. Larger: the device clipped it to what its panel can show, or ignored the color space.\n",
    );
    s
}

fn hdr_report(readings: &[Xyz]) -> String {
    let mut s = String::from("== HDR (PQ) ==\n");
    let (sdr_white, png_white) = (readings[0], readings[1]);
    let steps: Vec<PqStep> =
        PQ_LADDER.iter().zip(&readings[2..]).map(|(&r, xyz)| PqStep { requested: r, measured: xyz.y }).collect();
    let sum = analysis::summarize_pq(&steps, sdr_white.y);
    let _ = writeln!(
        s,
        "  SDR white (CSS #fff): {:.1} cd/m² at xy {}; untagged white PNG: {:.1} cd/m²",
        sdr_white.y,
        fmt_xy(sdr_white.xy()),
        png_white.y
    );
    pq_table(&mut s, &steps, &readings[2..], sdr_white);
    if !sum.hdr_active {
        s.push_str("  Nothing got brighter than SDR white: this browser or display showed the HDR images as SDR.\n");
    }
    s
}

/// Windows' own HDR path: scRGB from a native window, which Windows sends
/// to the display as absolute PQ. `ladder` follows [`PQ_LADDER`].
pub fn native_hdr_report(sdr_white: Xyz, ladder: &[Xyz]) -> String {
    let mut s = String::from("== Windows HDR (scRGB → PQ, native window) ==\n");
    let steps: Vec<PqStep> =
        PQ_LADDER.iter().zip(ladder).map(|(&r, xyz)| PqStep { requested: r, measured: xyz.y }).collect();
    let _ = writeln!(s, "  SDR white (untagged 8-bit white): {:.1} cd/m² at xy {}", sdr_white.y, fmt_xy(sdr_white.xy()));
    pq_table(&mut s, &steps, ladder, sdr_white);
    s.push_str(
        "  Windows asks for these luminances exactly (scRGB 1.0 = 80 cd/m²). Where the display falls short,\n  \
         it is the display's own tone mapping, or the limits Windows HDR Calibration stored for it.\n",
    );
    s
}

/// The requested/measured table and its summary lines.
fn pq_table(s: &mut String, steps: &[PqStep], readings: &[Xyz], sdr_white: Xyz) {
    let sum = analysis::summarize_pq(steps, sdr_white.y);
    let _ = writeln!(s, "  {:>9} {:>10} {:>8} {:>15}", "requested", "measured", "ratio", "xy");
    for (st, xyz) in steps.iter().zip(readings) {
        let _ = writeln!(s, "  {:>9.0} {:>10.2} {:>8.3} {:>15}", st.requested, st.measured, st.measured / st.requested, fmt_xy(xyz.xy()));
    }
    let _ = writeln!(
        s,
        "  Peak: {:.0} cd/m², {:.1}× SDR white. Follows absolute PQ (±10%) up to: {}.",
        sum.peak,
        sum.headroom,
        sum.tracks_to.map_or("not even 5 cd/m²".into(), |v| format!("{v:.0} cd/m²"))
    );
    if (sum.scale - 1.0).abs() > 0.15 {
        let _ = writeln!(
            s,
            "  Relative, not absolute: HDR comes out ×{:.2} of what PQ asks (203 cd/m², HDR's reference white, shows \
             at {:.0} cd/m²; SDR white is {:.0}). The device scales HDR with its brightness setting. Follows the \
             scaled curve (±10%) up to: {}.",
            sum.scale,
            203.0 * sum.scale,
            sdr_white.y,
            sum.tracks_scaled_to.map_or("—".into(), |v| format!("{v:.0} cd/m²"))
        );
    }
}

fn images_report(readings: &[Xyz]) -> String {
    let mut s = String::from("== Images vs CSS (same values) ==\n");
    for (rgb, r) in IMAGE_COLORS.iter().zip(readings.chunks(3)) {
        let _ = writeln!(
            s,
            "  {:?}: CSS {} {:.1} · untagged PNG {} {:.1} · P3-tagged PNG {} {:.1}",
            rgb,
            fmt_xy(r[0].xy()),
            r[0].y,
            fmt_xy(r[1].xy()),
            r[1].y,
            fmt_xy(r[2].xy()),
            r[2].y
        );
    }
    s.push_str("  Untagged should match CSS (both sRGB). A P3-tagged primary should be more saturated on a wide-gamut device.\n");
    s
}

/// Every reading as a table: suite, patch size, patch, XYZ. Saved with the
/// reports so a run can be re-analysed later.
pub fn raw_readings(rows: &[(Suite, f64, String, Xyz)]) -> String {
    let mut s = String::from("== Raw readings ==\n  suite\tarea\tpatch\tX\tY\tZ\n");
    for (suite, area, label, xyz) in rows {
        let _ = writeln!(s, "  {:?}\t{area:.3}\t{label}\t{:.5}\t{:.5}\t{:.5}", suite, xyz.x, xyz.y, xyz.z);
    }
    s
}

/// A UTC date and time for file names, e.g. "2026-12-09 0812".
pub fn file_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86400, secs % 86400);
    // Days since 1970 to a civil date (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}{:02}", rest / 3600, rest / 60 % 60)
}

/// Warn when SDR white, measured at several points of a run, changed by
/// more than 10%: the device dimmed (heat, power limits, auto-dim or a
/// brightness change) and readings from before and after don't compare.
/// `whites` holds (step, suite, patch size, cd/m²) in run order.
pub fn drift_warning(whites: &[(usize, Suite, f64, f64)]) -> Option<String> {
    let first = whites.first()?;
    let (lo, hi) = whites.iter().fold((f64::MAX, 0.0f64), |(lo, hi), w| (lo.min(w.3), hi.max(w.3)));
    if hi < lo * 1.10 {
        return None;
    }
    let mut s = format!(
        "!! The screen's brightness changed during the run: SDR white measured from {lo:.1} to {hi:.1} cd/m².
            Readings taken before and after the change don't compare. Likely causes: the device dimming to protect          itself from heat, auto-dim before auto-lock, auto-brightness, or the brightness slider moving.
"
    );
    let mut last = first.3;
    for w in whites {
        let flag = if (w.3 / last - 1.0).abs() > 0.10 { "  <- changed" } else { "" };
        let _ = writeln!(s, "   step {:>3}  {:<8} {:>4.0}% patch  {:8.1} cd/m²{flag}", w.0 + 1, w.1.name(), w.2 * 100.0, w.3);
        last = w.3;
    }
    Some(s)
}

/// How a patch's reading changes between a small patch and the full
/// screen. Large bright areas make many screens (OLED especially) dim.
pub fn size_comparison(suite: Suite, small_area: f64, small: &[Xyz], full: &[Xyz]) -> String {
    let mut s = format!("== {}: {:.0}% patch vs full screen ==
", suite.name(), small_area * 100.0);
    let _ = writeln!(s, "  {:<44} {:>10} {:>10} {:>7}", "patch", "small", "full", "full/small");
    for ((p, a), b) in suite.patches().iter().zip(small).zip(full) {
        let ratio = if a.y > 0.05 { format!("{:.3}", b.y / a.y) } else { String::new() };
        let _ = writeln!(s, "  {:<44} {:>10.2} {:>10.2} {:>7}", p.label(), a.y, b.y, ratio);
    }
    s.push_str("  A ratio below 1 means the screen dims when more of it is bright (automatic brightness limiting).
");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_hdr_report_recognizes_absolute_pq_with_a_peak() {
        let gray = |y: f64| Xyz { x: y * 0.9505, y, z: y * 1.089 };
        // An ideal display: exact up to 1000 cd/m², clipped there.
        let ladder: Vec<Xyz> = PQ_LADDER.iter().map(|&n| gray(n.min(1000.0))).collect();
        let r = native_hdr_report(gray(200.0), &ladder);
        assert!(r.contains("Follows absolute PQ (±10%) up to: 1000 cd/m²"), "{r}");
        assert!(!r.contains("Relative, not absolute"), "{r}");
    }

    #[test]
    fn every_suite_reports_on_its_own_patches() {
        for suite in Suite::ALL {
            let n = suite.patches().len();
            let readings: Vec<Xyz> = (0..n).map(|i| D65.to_xyz(1.0 + i as f64)).collect();
            let r = suite.report(&readings);
            assert!(r.starts_with("=="), "{suite:?}: {r}");
        }
    }
}
