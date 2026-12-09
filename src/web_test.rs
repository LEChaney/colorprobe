//! `colorprobe web-probe`: serve the patch page and measure whatever device
//! opens it (phone, tablet, handheld, another computer).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

use colorprobe::color::rgb_space::RgbSpace;
use colorprobe::color::xyz::{Xy, Xyz};
use colorprobe::device::measure::MeasureSettings;
use colorprobe::session::{Session, UnlockPolicy};
use colorprobe::web_probe::analysis::{self, PqStep};
use colorprobe::web_probe::png::{Primaries, Transfer};
use colorprobe::web_probe::{ClientInfo, WebPatch, WebProbe};

use crate::display_test::fmt_xy;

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

pub fn parse_suites(s: &str) -> Result<Vec<Suite>, String> {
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

const SDR_LEVELS: [u8; 16] = [0, 5, 10, 16, 24, 32, 48, 64, 80, 96, 128, 160, 192, 224, 240, 255];
const PQ_LADDER: [f64; 18] =
    [1.0, 5.0, 10.0, 25.0, 50.0, 100.0, 150.0, 203.0, 300.0, 400.0, 500.0, 600.0, 800.0, 1000.0, 1500.0, 2000.0, 4000.0, 10000.0];

struct Probe {
    session: Session,
    server: WebProbe,
    settings: MeasureSettings,
    area: f64,
    settle: Duration,
}

impl Probe {
    fn measure(&mut self, patch: &WebPatch) -> Result<Xyz> {
        self.server.show(patch, self.area, Duration::from_secs(30)).map_err(anyhow::Error::msg)?;
        std::thread::sleep(self.settle);
        let m = self.session.measure(&self.settings)?;
        eprintln!("  {:<44} {:9.3} cd/m²  xy {}", patch.label(), m.xyz.y, fmt_xy(m.xyz.xy()));
        Ok(m.xyz)
    }
}

pub fn run(ccss: Option<&Path>, bind: &str, port: u16, suites: &[Suite], area: f64, settle_ms: u64) -> Result<()> {
    let mut session = Session::connect(UnlockPolicy::UserKeysOnly)?;
    if let Some(path) = ccss {
        session.use_ccss(path).with_context(|| format!("loading {}", path.display()))?;
    }
    let server = WebProbe::start(bind, port).context("starting the web server")?;
    println!("Open this on the device to measure (same network):");
    for url in server.urls() {
        println!("  {url}");
    }
    println!("Waiting for a browser to connect...");
    let Some(client) = server.wait_for_client(Duration::from_secs(600)) else {
        bail!("no browser connected within 10 minutes");
    };
    print_client(&client);
    eprintln!("Starting in 5 seconds: place the colorimeter on the middle of the device's screen.");
    std::thread::sleep(Duration::from_secs(5));

    let mut p = Probe { session, server, settings: MeasureSettings::default(), area, settle: Duration::from_millis(settle_ms) };
    for suite in suites {
        match suite {
            Suite::Sdr => sdr(&mut p)?,
            Suite::Gamut => gamut(&mut p)?,
            Suite::Hdr => hdr(&mut p)?,
            Suite::Images => images(&mut p)?,
        }
    }
    p.server.show(&WebPatch::Css("#000".into()), 1.0, Duration::from_secs(5)).ok();
    Ok(())
}

fn print_client(c: &ClientInfo) {
    println!("\n== Browser ==\n  from {}", c.address);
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
        println!("  {label:<24} {}", c.field(key).unwrap_or_else(|| "?".into()));
    }
    println!();
}

fn sdr(p: &mut Probe) -> Result<()> {
    eprintln!("\nSDR gray ramp (CSS colors):");
    let mut rows = Vec::new();
    for level in SDR_LEVELS {
        rows.push((f64::from(level) / 255.0, p.measure(&WebPatch::css_gray(level))?));
    }
    let black = rows[0].1;
    let white = rows.last().map(|r| r.1).unwrap_or_default();
    let points: Vec<(f64, f64)> = rows.iter().map(|(v, xyz)| (*v, xyz.y)).collect();

    println!("== SDR tone curve ==");
    if white.y < black.y * 1.5 + 0.05 {
        println!("  White measured no brighter than black: the colorimeter is not seeing this device's patches.
");
        return Ok(());
    }
    println!("  white {:.2} cd/m² at xy {}, black {:.4} cd/m² (contrast {:.0}:1)", white.y, fmt_xy(white.xy()), black.y, white.y / black.y.max(1e-6));
    println!("  {:>5} {:>10} {:>9} {:>9} {:>9} {:>9} {:>9}", "level", "cd/m²", "% white", "sRGB pw", "2.2", "2.4", "Δu′v′");
    let span = white.y - black.y;
    for (v, xyz) in &rows {
        let pct = |f: f64| (black.y + span * f) / white.y * 100.0;
        let duv = match (xyz.uv(), white.uv()) {
            (Some(a), Some(b)) if *v > 0.05 => format!("{:.4}", a.distance(b)),
            _ => String::new(),
        };
        println!(
            "  {:>5.0} {:>10.4} {:>9.3} {:>9.3} {:>9.3} {:>9.3} {:>9}",
            v * 255.0,
            xyz.y,
            xyz.y / white.y * 100.0,
            pct(colorprobe::color::rgb_space::TransferFunction::Srgb.decode(*v)),
            pct(v.powf(2.2)),
            pct(v.powf(2.4)),
            duv
        );
    }
    println!("  Fits (RMS error in stops, smaller is better):");
    for f in analysis::tone_fits(&points, black.y, white.y) {
        println!("    {:<16} {:.3}", f.name, f.error_stops);
    }
    println!("  Best pure gamma: {:.2}\n", analysis::best_gamma(&points, black.y, white.y));
    Ok(())
}

fn gamut(p: &mut Probe) -> Result<()> {
    eprintln!("\nPrimaries (CSS colors):");
    let spaces = [("sRGB", "srgb", RgbSpace::srgb()), ("Display P3", "display-p3", RgbSpace::display_p3()), ("Rec.2020", "rec2020", RgbSpace::rec2020())];
    let mut rows: Vec<(String, Xy, Xyz)> = Vec::new();
    for (name, css, space) in &spaces {
        for (i, (cname, target)) in [("red", space.red), ("green", space.green), ("blue", space.blue)].into_iter().enumerate() {
            let mut c = [0.0; 3];
            c[i] = 1.0;
            let xyz = p.measure(&WebPatch::Css(format!("color({css} {} {} {})", c[0], c[1], c[2])))?;
            rows.push((format!("{name} {cname}"), target, xyz));
        }
    }
    let white = p.measure(&WebPatch::Css("#fff".into()))?;
    println!("== Primaries ==");
    println!("  {:<18} {:>15} {:>15} {:>8} {:>9}", "requested", "target xy", "measured xy", "Δu′v′", "cd/m²");
    for (name, target, xyz) in &rows {
        let d = xyz.uv().map_or(f64::NAN, |uv| uv.distance(target.to_uv()));
        println!("  {name:<18} {:>15} {:>15} {:>8.4} {:>9.2}", fmt_xy(Some(*target)), fmt_xy(xyz.xy()), d, xyz.y);
    }
    println!("  {:<18} {:>15} {:>15} {:>8} {:>9.2}", "white", fmt_xy(Some(colorprobe::color::temperature::D65)), fmt_xy(white.xy()), "", white.y);
    println!("  A Δu′v′ under ~0.005 means the color was reproduced; larger means the device clipped it to what its panel can show (or ignored the color space).\n");
    Ok(())
}

fn hdr(p: &mut Probe) -> Result<()> {
    eprintln!("\nHDR: SDR white, then a PQ gray ladder (BT.2020 PQ PNGs):");
    let sdr_white = p.measure(&WebPatch::Css("#fff".into()))?;
    let srgb_png = p.measure(&WebPatch::Png8 { rgb: [255; 3], tag: None })?;
    let mut steps = Vec::new();
    let mut readings = Vec::new();
    for nits in PQ_LADDER {
        let xyz = p.measure(&WebPatch::pq_gray(nits))?;
        steps.push(PqStep { requested: nits, measured: xyz.y });
        readings.push(xyz);
    }
    let s = analysis::summarize_pq(&steps, sdr_white.y);
    println!("== HDR (PQ) ==");
    println!("  SDR white (CSS #fff): {:.1} cd/m² at xy {}; white PNG: {:.1} cd/m²", sdr_white.y, fmt_xy(sdr_white.xy()), srgb_png.y);
    println!("  {:>9} {:>10} {:>8} {:>15}", "requested", "measured", "ratio", "xy");
    for (st, xyz) in steps.iter().zip(&readings) {
        println!("  {:>9.0} {:>10.2} {:>8.3} {:>15}", st.requested, st.measured, st.measured / st.requested, fmt_xy(xyz.xy()));
    }
    println!("  Peak: {:.0} cd/m². Follows PQ (±10%) up to: {}.", s.peak, s.tracks_to.map_or("not even 1 cd/m²".into(), |v| format!("{v:.0} cd/m²")));
    if !s.hdr_active {
        println!("  Nothing got brighter than SDR white: this browser/display showed the HDR images as SDR.");
    }
    println!();
    Ok(())
}

fn images(p: &mut Probe) -> Result<()> {
    eprintln!("\nImages vs CSS:");
    println!("== Images vs CSS (same values) ==");
    for rgb in [[255u8, 0, 0], [0, 255, 0], [0, 0, 255], [128, 128, 128]] {
        let css = p.measure(&WebPatch::Css(format!("rgb({} {} {})", rgb[0], rgb[1], rgb[2])))?;
        let untagged = p.measure(&WebPatch::Png8 { rgb, tag: None })?;
        let p3 = p.measure(&WebPatch::Png8 { rgb, tag: Some((Primaries::DisplayP3, Transfer::Srgb)) })?;
        println!(
            "  {:?}: CSS {} {:.1} · untagged PNG {} {:.1} · P3-tagged PNG {} {:.1}",
            rgb,
            fmt_xy(css.xy()),
            css.y,
            fmt_xy(untagged.xy()),
            untagged.y,
            fmt_xy(p3.xy()),
            p3.y
        );
    }
    println!("  Untagged should match CSS (both sRGB). The P3-tagged PNG of a primary should be more saturated on a wide-gamut device.\n");
    Ok(())
}
