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
//! display's color pipeline. The previous default profile is put back
//! afterwards, also when a measurement fails (not when the program is
//! killed).

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

use colorprobe::color::mhc2_calibration::exaggerated_profile;
use colorprobe::color::xyz::Xyz;
use colorprobe::color::patch_color::PatchColor;
use colorprobe::gui::patch_protocol::Command;
use colorprobe::platform::{self, ColorMode};

use crate::display_test::{Runner, fmt_xy};

const CURVES: &str = "colorprobe apply test curves (temporary).icc";
const MATRIX: &str = "colorprobe apply test matrix (temporary).icc";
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
        for name in [CURVES, MATRIX] {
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

pub fn run(ccss: Option<&Path>, display: &str) -> Result<()> {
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
        test(&mut runner, &device)
    };
    runner.window.send(&Command::Quit);
    result
}

fn test(runner: &mut Runner, device: &str) -> Result<()> {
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
    for (file, what, profile) in [
        (CURVES, "curves", exaggerated_profile(1.6, [1.0; 3], "colorprobe apply test: curves (temporary)")),
        (MATRIX, "matrix", exaggerated_profile(1.0, [1.0, 1.0, 0.6], "colorprobe apply test: matrix (temporary)")),
    ] {
        println!("\n== Test profile: {what} ==");
        let path = std::env::temp_dir().join(file);
        std::fs::write(&path, profile.to_bytes())?;
        platform::install_profile(&path).map_err(anyhow::Error::msg)?;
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
        let applied: Vec<bool> = readings.iter().map(|r| shows(what, &base, r)).collect();
        if what == "curves" && applied[3] {
            // Does writing the graphics card's gamma ramp (as profile
            // loaders do) replace the profile's curves?
            if let Some(ramp) = platform::gamma_ramp(device) {
                let _ = platform::set_gamma_ramp(device, &ramp.slightly_changed());
                platform::set_gamma_ramp(device, &ramp).map_err(anyhow::Error::msg)?;
                std::thread::sleep(Duration::from_secs(2));
                let after = measure("after a gamma ramp write", start)?;
                ramp_write_kills = Some(!shows(what, &base, &after));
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
        println!("  {what:<7} {text}");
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
fn shows(what: &str, base: &Reading, now: &Reading) -> bool {
    match what {
        "curves" => now.ratio() < base.ratio() * 0.75,
        _ => base.white.uv().zip(now.white.uv()).is_some_and(|(a, b)| a.distance(b) > 0.015),
    }
}
