//! `colorprobe preset-test`: what an uncalibrated user gets from one of the
//! monitor's own color presets (sRGB, Adobe RGB, P3, native ...).
//!
//! The display's color profiles are taken away for the duration of the test,
//! so Windows knows only what the monitor's EDID says. The same sRGB colors
//! are then measured with Auto Color Management (ACM) off and on:
//!
//! * ACM off: pixels reach the monitor unchanged, so the primaries measured
//!   here are the preset's own.
//! * ACM on: Windows converts sRGB to the primaries it believes the monitor
//!   has. If the preset changed them and the EDID didn't follow, colors are
//!   converted for the wrong display.
//!
//! The profiles and the ACM setting are put back afterwards, also when a
//! measurement fails (but not when the program is killed).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

use colorprobe::explain::accuracy::{self, SpaceResult, TestSpace};
use colorprobe::gui::patch_protocol::Command;
use colorprobe::platform::{self, ColorMode, ProfileSetup, edid};

use crate::display_test::{Runner, fmt_xy, measure_space, print_space};

/// Time for Windows and the monitor to settle after a mode or profile change.
const MODE_SETTLE: Duration = Duration::from_secs(4);

/// How far (in x or y) Windows' idea of a primary may be from the EDID's and
/// still count as the same.
const SAME_PRIMARY: f64 = 0.004;

/// Puts the profiles and the ACM setting back when dropped.
struct Restore {
    device: String,
    profiles: ProfileSetup,
    acm: bool,
}

impl Drop for Restore {
    fn drop(&mut self) {
        match platform::restore_profiles(&self.device, &self.profiles) {
            Ok(()) => eprintln!("\nProfiles restored (default: {}).", self.profiles.default_profile.as_deref().unwrap_or("none")),
            Err(e) => eprintln!("\nCould not restore the profiles: {e}. They were: {:?}", self.profiles),
        }
        // Switching ACM off first makes Windows reload the restored profile.
        let toggled = platform::set_auto_color_management(&self.device, false).and_then(|()| {
            std::thread::sleep(MODE_SETTLE);
            if self.acm { platform::set_auto_color_management(&self.device, true) } else { Ok(()) }
        });
        if let Err(e) = toggled {
            eprintln!("Could not restore Auto Color Management ({e}); it was {}.", if self.acm { "on" } else { "off" });
        }
    }
}

pub fn run(ccss: Option<&Path>, preset: &str, display: Option<&str>) -> Result<()> {
    if let Some(d) = display {
        let name = if d.starts_with(r"\\") { d.to_owned() } else { format!(r"\\.\{d}") };
        // SAFETY: set before any other thread of ours reads the environment;
        // the patch window process inherits it.
        unsafe { std::env::set_var(colorprobe::gui::patch_window::DISPLAY_ENV, name) };
    }
    let mut runner = Runner::open(ccss)?;
    let info = runner.display.clone().context("could not tell which display the patch window is on")?;
    if let Some(d) = display
        && !info.device_name.to_ascii_lowercase().ends_with(&d.to_ascii_lowercase())
    {
        bail!("the patch window opened on {} instead of {d}; nothing was changed", info.short_name());
    }
    if info.mode == ColorMode::Hdr {
        bail!("{} is in HDR mode; switch HDR off first", info.short_name());
    }
    if info.acm_supported != Some(true) {
        bail!("{} does not support Auto Color Management", info.short_name());
    }
    let device = info.device_name.clone();

    let result = {
        let _restore = Restore {
            device: device.clone(),
            profiles: platform::remove_profiles(&device).map_err(anyhow::Error::msg)?,
            acm: info.mode == ColorMode::AutoColorManaged,
        };
        measure_both(&mut runner, &device)
    };
    runner.window.send(&Command::Quit);
    let (off, on) = result?;

    println!("##### Preset: {preset} — ACM off #####");
    print_space(&off);
    println!("##### Preset: {preset} — ACM on, no profile #####");
    print_space(&on);
    print_summary(preset, &off, &on);
    Ok(())
}

fn measure_both(runner: &mut Runner, device: &str) -> Result<(SpaceResult, SpaceResult)> {
    switch_acm(device, false)?;
    if platform::gamma_ramp_is_linear(device) == Some(false) {
        println!("Note: a calibration curve (vcgt) is loaded in the graphics card and affects the ACM-off readings.\n");
    }
    let off = measure_space(runner, TestSpace::Srgb8, None)?;
    switch_acm(device, true)?;
    print_what_windows_believes(device);
    let on = measure_space(runner, TestSpace::Srgb8, None)?;
    Ok((off, on))
}

fn switch_acm(device: &str, on: bool) -> Result<()> {
    platform::set_auto_color_management(device, on).map_err(anyhow::Error::msg)?;
    std::thread::sleep(MODE_SETTLE);
    let wanted = if on { ColorMode::AutoColorManaged } else { ColorMode::Sdr };
    let mode = platform::display_named(device).map(|d| d.mode);
    if mode != Some(wanted) {
        bail!("Windows did not switch Auto Color Management {} (mode: {mode:?})", if on { "on" } else { "off" });
    }
    Ok(())
}

/// The primaries ACM converts to, and whether they are the EDID's.
fn print_what_windows_believes(device: &str) {
    let Some(d) = platform::dxgi_colorimetry(device) else { return };
    println!("Windows believes: R {}  G {}  B {}", fmt_xy(Some(d.red)), fmt_xy(Some(d.green)), fmt_xy(Some(d.blue)));
    let Some(e) = platform::edid(device).and_then(|b| edid::parse(&b)) else { return };
    println!("The EDID says:    R {}  G {}  B {}", fmt_xy(Some(e.red)), fmt_xy(Some(e.green)), fmt_xy(Some(e.blue)));
    let same = [(d.red, e.red), (d.green, e.green), (d.blue, e.blue)]
        .iter()
        .all(|(a, b)| (a.x - b.x).abs() < SAME_PRIMARY && (a.y - b.y).abs() < SAME_PRIMARY);
    if !same {
        println!("WARNING: these differ, so another description (a profile?) is still in use; don't trust the ACM-on results.");
    }
    println!();
}

fn print_summary(preset: &str, off: &SpaceResult, on: &SpaceResult) {
    println!("== {preset}: summary (average ΔE00 against sRGB) ==");
    for (label, r) in [("ACM off", off), ("ACM on, no profile", on)] {
        let (absolute, adapted) = accuracy::averages(r);
        let white = r.patches.first().map_or(0.0, |p| p.measured.y);
        println!("  {label:<20} {absolute:>6.2}   white-adapted {adapted:>6.2}   white {white:.0} cd/m²");
    }
}
