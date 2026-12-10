//! `colorprobe preset-test`: what an uncalibrated user gets from one of the
//! monitor's own color presets (sRGB, Adobe RGB, P3, native ...).
//!
//! A temporary profile stands in for "no profile": it declares exactly the
//! primaries and white the monitor's EDID does and corrects nothing. (Really
//! removing the profiles isn't reliable: Windows may fall back to another
//! one.) The same sRGB colors are then measured with Auto Color Management
//! (ACM) off and on:
//!
//! * ACM off: pixels reach the monitor unchanged, so the primaries measured
//!   here are the preset's own.
//! * ACM on: Windows converts sRGB to the primaries it believes the monitor
//!   has. If the preset changed them and the EDID didn't follow, colors are
//!   converted for the wrong display.
//!
//! The profile, gamma ramp and ACM setting are put back afterwards, also when a
//! measurement fails (but not when the program is killed).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

use colorprobe::color::icc::IccProfile;
use colorprobe::color::mhc2_calibration::uncorrected_profile;
use colorprobe::color::rgb_space::{RgbSpace, TransferFunction};
use colorprobe::explain::accuracy::{self, SpaceResult, TestSpace};
use colorprobe::gui::patch_protocol::Command;
use colorprobe::platform::edid::EdidColor;
use colorprobe::platform::{self, ColorMode, GammaRamp, edid};

use crate::display_test::{Runner, fmt_xy, measure_space, print_space};

/// Time for Windows and the monitor to settle after a mode or profile change.
const MODE_SETTLE: Duration = Duration::from_secs(4);

/// How far (in x or y) Windows' idea of a primary may be from the EDID's and
/// still count as the same.
const SAME_PRIMARY: f64 = 0.004;

/// The stand-in profile's file name.
const EDID_PROFILE: &str = "colorprobe EDID stand-in (temporary).icc";

/// What was in use before the test; put back when dropped.
struct Restore {
    device: String,
    profile: Option<String>,
    ramp: Option<GammaRamp>,
    acm: bool,
}

impl Restore {
    fn put_back(&self) -> Result<(), String> {
        if let Some(p) = &self.profile {
            platform::add_default_profile(&self.device, p)?;
        }
        platform::remove_profile(&self.device, EDID_PROFILE)?;
        platform::uninstall_profile(EDID_PROFILE)?;
        // Switching ACM off first makes Windows reload the restored profile.
        platform::set_auto_color_management(&self.device, false)?;
        std::thread::sleep(MODE_SETTLE);
        // Curves the profile doesn't contain are another profile's leftovers.
        match &self.ramp {
            Some(ramp) if self.profile.as_deref().is_some_and(has_vcgt) => platform::set_gamma_ramp(&self.device, ramp)?,
            _ => platform::set_gamma_ramp(&self.device, &GammaRamp::linear())?,
        }
        if self.acm {
            platform::set_auto_color_management(&self.device, true)?;
            std::thread::sleep(MODE_SETTLE);
        }
        Ok(())
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        let before = format!(
            "profile {}, ACM {}",
            self.profile.as_deref().unwrap_or("none"),
            if self.acm { "on" } else { "off" }
        );
        match self.put_back() {
            Ok(()) => eprintln!("\nRestored: {before}."),
            Err(e) => eprintln!("\nCould not restore everything ({e}). Before the test: {before}. Set it in Settings → Display."),
        }
    }
}

/// Does an installed profile carry graphics card curves?
fn has_vcgt(name: &str) -> bool {
    std::fs::read(platform::color_directory().join(name))
        .ok()
        .and_then(|b| IccProfile::parse(&b).ok())
        .is_some_and(|p| p.has_vcgt)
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
    let claimed = platform::edid(&device).and_then(|b| edid::parse(&b)).context("could not read the monitor's EDID")?;

    let result = {
        let mut restore = Restore {
            device: device.clone(),
            profile: platform::profile_setup(&device).and_then(|s| s.default_profile),
            ramp: None,
            acm: info.mode == ColorMode::AutoColorManaged,
        };
        use_edid_profile(&device, &claimed).and_then(|()| measure_both(&mut runner, &device, &mut restore))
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

/// Install the stand-in profile and make it the display's default.
fn use_edid_profile(device: &str, claimed: &EdidColor) -> Result<()> {
    let space = RgbSpace {
        name: "EDID",
        red: claimed.red,
        green: claimed.green,
        blue: claimed.blue,
        white: claimed.white,
        transfer: TransferFunction::Srgb,
    };
    let path = std::env::temp_dir().join(EDID_PROFILE);
    std::fs::write(&path, uncorrected_profile(&space, "colorprobe EDID stand-in (temporary)").to_bytes())?;
    platform::install_profile(&path).map_err(anyhow::Error::msg)?;
    platform::add_default_profile(device, EDID_PROFILE).map_err(anyhow::Error::msg)
}

fn measure_both(runner: &mut Runner, device: &str, restore: &mut Restore) -> Result<(SpaceResult, SpaceResult)> {
    switch_acm(device, false)?;
    // An older calibration's curves may still sit in the graphics card.
    restore.ramp = platform::gamma_ramp(device);
    platform::set_gamma_ramp(device, &GammaRamp::linear()).map_err(anyhow::Error::msg)?;
    let off = measure_space(runner, TestSpace::Srgb8, None)?;
    if !platform::gamma_ramp(device).is_some_and(|r| r.is_linear()) {
        bail!("a calibration curve was loaded into the graphics card during the test");
    }
    switch_acm(device, true)?;
    check_windows_uses_edid(device)?;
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

/// Make sure the primaries ACM converts to are the EDID's.
fn check_windows_uses_edid(device: &str) -> Result<()> {
    let used = platform::dxgi_colorimetry(device).context("could not read which primaries Windows uses")?;
    let claimed = platform::edid(device).and_then(|b| edid::parse(&b)).context("could not read the monitor's EDID")?;
    let text = |r, g, b| format!("R {}  G {}  B {}", fmt_xy(Some(r)), fmt_xy(Some(g)), fmt_xy(Some(b)));
    println!("Windows believes: {}", text(used.red, used.green, used.blue));
    println!("The EDID says:    {}\n", text(claimed.red, claimed.green, claimed.blue));
    let same = [(used.red, claimed.red), (used.green, claimed.green), (used.blue, claimed.blue)]
        .iter()
        .all(|(a, b)| (a.x - b.x).abs() < SAME_PRIMARY && (a.y - b.y).abs() < SAME_PRIMARY);
    if !same {
        bail!("Windows is using other primaries than the EDID's, so this wouldn't show what an uncalibrated user gets");
    }
    Ok(())
}

fn print_summary(preset: &str, off: &SpaceResult, on: &SpaceResult) {
    println!("== {preset}: summary (average ΔE00 against sRGB) ==");
    for (label, r) in [("ACM off", off), ("ACM on, no profile", on)] {
        let (absolute, adapted) = accuracy::averages(r);
        let white = r.patches.first().map_or(0.0, |p| p.measured.y);
        println!("  {label:<20} {absolute:>6.2}   white-adapted {adapted:>6.2}   white {white:.0} cd/m²");
    }
}
