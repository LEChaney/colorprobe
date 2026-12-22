//! `colorprobe apply-test`: does Windows apply MHC2 profiles on a display,
//! and which parts?
//!
//! Calibration checks its own profile with small corrections, which can be
//! hard to tell from drift. This uses two deliberately wrong temporary
//! profiles instead, so the answer is unmistakable:
//!
//! * **Curves**: every curve raised to the power 1.6. White stays put; a mid
//!   gray gets much darker compared with white.
//! * **Matrix**: blue scaled to 60%. Grays keep their brightness; white turns
//!   clearly yellow.
//!
//! Each is made the default, then white and gray 128 are measured a few
//! times (Windows can apply a profile late), and again after a reload of the
//! display's color pipeline.
//!
//! With `--profile`, that profile is tested too, against the bare panel
//! (measured through a pass-through profile), with what its curves predict;
//! and so is the curves test given the profile's primaries and brightness
//! range, then its brightness range only, to find what stops curves from
//! applying. The previous default profile is put back
//! afterwards, also when a measurement fails (not when the program is
//! killed).

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

use colorprobe::color::icc::IccProfile;
use colorprobe::color::icc_write::{Colorants, DisplayProfile};
use colorprobe::color::mhc2_calibration::{exaggerate, exaggerated_profile, lut_at, passthrough_profile, uncorrected_profile};
use colorprobe::color::rgb_space::{RgbSpace, TransferFunction};
use colorprobe::color::xyz::Xyz;
use colorprobe::color::patch_color::PatchColor;
use colorprobe::gui::patch_protocol::Command;
use colorprobe::platform::{self, ColorMode};

use crate::display_test::{Runner, fmt_xy};

const CURVES: &str = "colorprobe apply test curves (temporary).icc";
const MATRIX: &str = "colorprobe apply test matrix (temporary).icc";
const BARE: &str = "colorprobe apply test pass-through (temporary).icc";
const LIKE: &str = "colorprobe apply test curves, its primaries (temporary).icc";
const RANGE: &str = "colorprobe apply test curves, its range (temporary).icc";
const TEMPORARY: [&str; 5] = [CURVES, MATRIX, BARE, LIKE, RANGE];
const GRAY: u8 = 128;

/// What was in use before the test; put back when dropped.
struct Restore {
    device: String,
    profile: Option<String>,
}

impl Drop for Restore {
    fn drop(&mut self) {
        let mut problems = Vec::new();
        if let Some(p) = &self.profile
            && let Err(e) = platform::add_default_profile(&self.device, p)
        {
            problems.push(e);
        }
        for name in TEMPORARY {
            let _ = platform::remove_profile(&self.device, name);
            let _ = platform::uninstall_profile(name);
        }
        if let Err(e) = platform::reload_active_profile(&self.device) {
            problems.push(e);
        }
        let before = self.profile.as_deref().unwrap_or("none");
        if problems.is_empty() {
            eprintln!("\nRestored the default profile: {before}.");
        } else {
            eprintln!("\nCould not restore everything ({}). The default profile was {before}: set it in Settings → Display.", problems.join("; "));
        }
    }
}

/// White and gray 128, black not subtracted (it is small next to both).
#[derive(Clone, Copy)]
struct Reading {
    white: Xyz,
    gray: Xyz,
}

impl Reading {
    fn ratio(&self) -> f64 {
        self.gray.y / self.white.y
    }
}

pub fn run(ccss: Option<&Path>, display: &str, profile: Option<&str>) -> Result<()> {
    let real = match profile {
        Some(name) => {
            let path = platform::color_directory().join(name);
            let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
            let parsed = IccProfile::parse(&bytes).map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
            if parsed.mhc2.is_none() {
                bail!("{name} has no MHC2 tag");
            }
            Some((name.to_owned(), parsed))
        }
        None => None,
    };
    let name = if display.starts_with(r"\\") { display.to_owned() } else { format!(r"\\.\{display}") };
    // SAFETY: set before any other thread of ours reads the environment;
    // the patch window process inherits it.
    unsafe { std::env::set_var(colorprobe::gui::patch_window::DISPLAY_ENV, &name) };
    let mut runner = Runner::open(ccss)?;
    let info = runner.display.clone().context("could not tell which display the patch window is on")?;
    if !info.device_name.eq_ignore_ascii_case(&name) {
        bail!("the patch window opened on {} instead of {display}; nothing was changed", info.short_name());
    }
    if info.mode == ColorMode::Hdr {
        bail!("{} is in HDR mode; this test is for SDR (switch HDR off first)", info.short_name());
    }
    let device = info.device_name.clone();
    let setup = platform::profile_setup(&device);
    println!(
        "Mode: {}. Profile list: {}. MHC2: {}.",
        info.mode.label(),
        match platform::uses_per_user_profiles(&device) {
            Some(true) => "your own",
            Some(false) => "system-wide",
            None => "unknown",
        },
        match platform::mhc2_capabilities(&device) {
            Some(c) if c.supported => "the driver says it's supported",
            Some(_) => "the driver says it is NOT supported",
            None => "unknown",
        }
    );
    println!("Default profile now: {}\n", setup.as_ref().and_then(|s| s.default_profile.as_deref()).unwrap_or("none"));

    let result = {
        let _restore = Restore { device: device.clone(), profile: setup.and_then(|s| s.default_profile) };
        test(&mut runner, &device, real.as_ref())
    };
    runner.window.send(&Command::Quit);
    result
}

/// Which effect a test profile should show.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Curves,
    Matrix,
    /// A real profile: compared with what its curves predict.
    Real,
    /// Only measured: the bare panel.
    Bare,
}

fn test(runner: &mut Runner, device: &str, real: Option<&(String, IccProfile)>) -> Result<()> {
    let mut measure = |label: &str, start: Instant| -> Result<Reading> {
        let white = runner.show_and_measure_quietly(PatchColor::Untagged8([255; 3]))?;
        let gray = runner.show_and_measure_quietly(PatchColor::Untagged8([GRAY; 3]))?;
        let r = Reading { white, gray };
        println!(
            "  {label:<26} {:>5.0} s   white {} {:7.2} cd/m²   gray {GRAY} / white {:.3}",
            start.elapsed().as_secs_f64(),
            fmt_xy(white.xy()),
            white.y,
            r.ratio()
        );
        Ok(r)
    };
    println!("== Before (current profile) ==");
    let base = measure("as it is", Instant::now())?;

    let mut verdicts = Vec::new();
    let mut ramp_write_kills = None;
    let mut bare = None;
    let mut tests: Vec<(&str, String, Kind, Option<DisplayProfile>)> = vec![
        (CURVES, "curves".into(), Kind::Curves, Some(exaggerated_profile(1.6, [1.0; 3], "colorprobe apply test: curves (temporary)"))),
        (MATRIX, "matrix".into(), Kind::Matrix, Some(exaggerated_profile(1.0, [1.0, 1.0, 0.6], "colorprobe apply test: matrix (temporary)"))),
    ];
    if let Some((name, p)) = real {
        tests.push((BARE, "pass-through (bare panel)".into(), Kind::Bare, Some(passthrough_profile())));
        tests.push((name, name.clone(), Kind::Real, None));
        if let Some(like) = like_profile(p, true) {
            tests.push((LIKE, "curves, with its primaries and range".into(), Kind::Curves, Some(like)));
        }
        if let Some(range) = like_profile(p, false) {
            tests.push((RANGE, "curves, with its range only".into(), Kind::Curves, Some(range)));
        }
    }
    for (file, what, kind, profile) in tests {
        println!("\n== Test profile: {what} ==");
        if let Some(profile) = profile {
            let path = std::env::temp_dir().join(file);
            std::fs::write(&path, profile.to_bytes())?;
            platform::install_profile(&path).map_err(anyhow::Error::msg)?;
        }
        platform::add_default_profile(device, file).map_err(anyhow::Error::msg)?;
        let start = Instant::now();
        let mut readings = Vec::new();
        for wait in [2, 8, 20] {
            std::thread::sleep(Duration::from_secs(wait).saturating_sub(start.elapsed()));
            readings.push(measure("made default", start)?);
        }
        platform::reload_active_profile(device).map_err(anyhow::Error::msg)?;
        std::thread::sleep(Duration::from_secs(2));
        readings.push(measure("after a reload", start)?);
        let last = *readings.last().context("no readings")?;
        match kind {
            Kind::Bare => {
                bare = Some(last);
                continue;
            }
            Kind::Real => {
                if let (Some(b), Some((_, p))) = (bare, real) {
                    report_real(p, &b, &last);
                }
                continue;
            }
            _ => {}
        }
        let applied: Vec<bool> = readings.iter().map(|r| shows(kind, &base, r)).collect();
        if kind == Kind::Curves && ramp_write_kills.is_none() && applied[3] {
            // Does writing the graphics card's gamma ramp (as profile
            // loaders do) replace the profile's curves?
            if let Some(ramp) = platform::gamma_ramp(device) {
                let _ = platform::set_gamma_ramp(device, &ramp.slightly_changed());
                platform::set_gamma_ramp(device, &ramp).map_err(anyhow::Error::msg)?;
                std::thread::sleep(Duration::from_secs(2));
                let after = measure("after a gamma ramp write", start)?;
                ramp_write_kills = Some(!shows(kind, &base, &after));
            }
        }
        verdicts.push((what, applied));
    }

    println!("\n== Result ==");
    for (what, applied) in verdicts {
        let first = applied.iter().position(|&a| a);
        let text = match first {
            Some(0) => "applied within 2 seconds".into(),
            Some(i) if i < 3 => format!("applied, but late (by {} s)", [2, 8, 20][i]),
            Some(_) => "applied only after a reload (ACM or display mode switched off and on)".into(),
            None => "NOT applied, even after a reload".into(),
        };
        println!("  {what:<40} {text}");
    }
    match ramp_write_kills {
        Some(true) => println!("  Writing the graphics card's gamma ramp REMOVED the profile's curves."),
        Some(false) => println!("  Writing the graphics card's gamma ramp left the profile's curves in place."),
        None => {}
    }
    println!("\nThe test profiles change grays or white far more than a calibration does, so \"not applied\" is not drift.");
    Ok(())
}

/// Does the reading show the test profile's effect? The curves profile
/// lowers gray/white to about (gray/white)^1.6 (≈ 0.23 → 0.10); the matrix
/// profile moves white about Δu′v′ 0.03 toward yellow. Half of either counts.
fn shows(kind: Kind, base: &Reading, now: &Reading) -> bool {
    match kind {
        Kind::Curves => now.ratio() < base.ratio() * 0.75,
        _ => base.white.uv().zip(now.white.uv()).is_some_and(|(a, b)| a.distance(b) > 0.015),
    }
}

/// The curves test profile, given a real profile's brightness range and,
/// with `primaries`, also its primaries, white and D50-adapted colorants.
fn like_profile(p: &IccProfile, primaries: bool) -> Option<DisplayProfile> {
    let mhc2 = p.mhc2.as_ref()?;
    let mut base = if primaries {
        let space = RgbSpace { name: "profile", red: p.red?, green: p.green?, blue: p.blue?, white: p.white?, transfer: TransferFunction::Srgb };
        let mut b = uncorrected_profile(&space, "colorprobe apply test: curves, its primaries (temporary)");
        b.colorants = Colorants::AdaptedToD50;
        b
    } else {
        passthrough_profile()
    };
    base.description = format!("colorprobe apply test: curves, its {} (temporary)", if primaries { "primaries" } else { "range" });
    base.luminance = p.luminance.unwrap_or(mhc2.max_nits);
    base.mhc2.min_nits = mhc2.min_nits;
    base.mhc2.max_nits = mhc2.max_nits;
    Some(exaggerate(base, 1.6, [1.0; 3]))
}

/// How a real profile's gray compares with the bare panel and with what
/// its curves predict (the panel's gamma estimated from the bare reading).
fn report_real(p: &IccProfile, bare: &Reading, now: &Reading) {
    let Some(mhc2) = &p.mhc2 else { return };
    let v = f64::from(GRAY) / 255.0;
    let gamma = bare.ratio().ln() / v.ln();
    let green = &mhc2.luts[1];
    let predicted = (lut_at(green, v) / lut_at(green, 1.0)).powf(gamma);
    println!(
        "  gray {GRAY} / white: bare panel {:.3}, this profile {:.3}, its curves predict {:.3} (panel gamma {:.2}, green curve at {GRAY}: {:.4})",
        bare.ratio(),
        now.ratio(),
        predicted,
        gamma,
        lut_at(green, v)
    );
    let verdict = if (now.ratio() - predicted).abs() < (now.ratio() - bare.ratio()).abs() { "its curves are applied" } else { "its curves look NOT applied" };
    println!("  => {verdict}");
}
