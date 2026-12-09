//! `colorprobe calibrate`: measure the display under the patch window and
//! install an MHC2 calibration profile for it (SDR with Auto Color
//! Management).
//!
//! The run changes the display's default color profile three times, and puts
//! the previous default back if anything fails:
//!
//! 1. a temporary pass-through profile, to measure the bare panel;
//! 2. a first calibrated profile, to see what Windows actually does with it;
//! 3. the refined calibrated profile, which stays as the default.
//!
//! The previous default stays associated with the display, so it can be
//! chosen again in Settings → Display → Color profile.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

use colorprobe::color::icc_write::DisplayProfile;
use colorprobe::color::matrix::Mat3;
use colorprobe::color::mhc2_calibration::{self as cal, NativeMeasurements, NativeModel, Reading, Targets, WhiteTarget};
use colorprobe::color::patch_color::PatchColor;
use colorprobe::color::temperature::D65;
use colorprobe::color::xyz::Xyz;
use colorprobe::explain::accuracy::{self, SpaceResult, TestSpace};
use colorprobe::gui::patch_protocol::Command;
use colorprobe::platform::{self, ColorMode};

use crate::display_test::{Runner, fmt_xy, measure_space, print_space};

/// Signal levels (8-bit) measured for each channel of the bare panel.
const LEVELS: [u8; 19] = [8, 16, 24, 32, 40, 48, 64, 80, 96, 112, 128, 144, 160, 176, 192, 208, 224, 240, 255];

/// Time for Windows to load a newly associated profile.
const PROFILE_SETTLE: Duration = Duration::from_secs(4);

pub fn run(ccss: Option<&Path>, targets: Targets, skip_baseline: bool) -> Result<()> {
    let mut runner = Runner::open(ccss)?;
    let display = runner.display.clone().context("could not tell which display the patch window is on")?;
    match display.mode {
        ColorMode::AutoColorManaged => {}
        ColorMode::Hdr => bail!("this display is in HDR mode; SDR calibration needs it in SDR with Auto Color Management on"),
        ColorMode::Sdr => bail!(
            "Auto Color Management is off for this display. Windows only applies MHC2 calibration with ACM (or HDR) on: \
             turn it on in Settings → Display, then run again"
        ),
    }
    let device = display.device_name.clone();

    let baseline = if skip_baseline {
        None
    } else {
        eprintln!("\nBefore: sRGB accuracy with the current profile");
        Some(measure_space(&mut runner, TestSpace::Srgb8, None)?)
    };

    let stamp = timestamp();
    let short = display.friendly_name.trim().replace(|c: char| !c.is_ascii_alphanumeric(), "");
    let short = if short.is_empty() { "display".to_owned() } else { short };
    let pass_name = format!("colorprobe passthrough {stamp}.icc");
    let first_name = format!("colorprobe {short} {stamp} (pass 1).icc");
    let final_name = format!("colorprobe {short} {stamp}.icc");

    let previous = platform::profile_setup(&device).and_then(|s| s.default_profile);
    println!("Current default profile: {}", previous.as_deref().unwrap_or("none"));

    // Everything that touches the display's profile goes through `steps`;
    // on failure the previous default is put back.
    let mut installed: Vec<String> = Vec::new();
    let result = steps(&mut runner, &device, targets, &pass_name, &first_name, &final_name, &mut installed);
    match &result {
        Ok(_) => {
            for name in installed.iter().filter(|n| **n != final_name) {
                let _ = platform::remove_profile(&device, name);
                let _ = platform::uninstall_profile(name);
            }
        }
        Err(e) => {
            eprintln!("\nCalibration failed ({e:#}); putting the previous profile back.");
            if let Some(p) = &previous {
                platform::add_default_profile(&device, p).map_err(anyhow::Error::msg)?;
            }
            for name in &installed {
                let _ = platform::remove_profile(&device, name);
                let _ = platform::uninstall_profile(name);
            }
        }
    }
    let (model, after, grays) = result?;

    println!("\n== Calibrated: {final_name} ==");
    print_model(&model, targets);
    if let Some(b) = &baseline {
        print_space(b);
    }
    print_space(&after);
    print_grays(&grays, targets);
    if let Some(b) = &baseline {
        let (wb, wa) = (accuracy::averages(b), accuracy::averages(&after));
        println!("Average sRGB ΔE00: before {:.2}, after {:.2}", wb.0, wa.0);
    }
    println!(
        "\nThe new profile is the default for {}. Your previous default ({}) is still associated: \
         pick it in Settings → Display → Color profile to switch back.",
        display.short_name(),
        previous.as_deref().unwrap_or("none")
    );
    runner.window.send(&Command::Quit);
    Ok(())
}

type Outcome = (NativeModel, SpaceResult, Vec<(f64, Xyz)>);

fn steps(
    runner: &mut Runner,
    device: &str,
    targets: Targets,
    pass_name: &str,
    first_name: &str,
    final_name: &str,
    installed: &mut Vec<String>,
) -> Result<Outcome> {
    // 1. The bare panel.
    install_as_default(device, pass_name, &cal::passthrough_profile(), installed)?;
    eprintln!("\nMeasuring the bare panel ({} patches)", 1 + 3 * LEVELS.len());
    let black = runner.show_and_measure("black", PatchColor::Untagged8([0, 0, 0]))?;
    let mut ramps: [Vec<Reading>; 3] = Default::default();
    for (c, ramp) in ramps.iter_mut().enumerate() {
        for &level in &LEVELS {
            let mut rgb = [0u8; 3];
            rgb[c] = level;
            let label = format!("{} {level}", ["red", "green", "blue"][c]);
            let xyz = runner.show_and_measure(&label, PatchColor::Untagged8(rgb))?;
            ramp.push(Reading { code: f64::from(level) / 255.0, xyz });
        }
    }
    let model = NativeModel::from_measurements(&NativeMeasurements { black, ramps }).map_err(anyhow::Error::msg)?;
    print_model(&model, targets);

    // 2. First calibrated profile, assuming Windows maps colors absolutely.
    let target = cal::target_matrix(&model, targets.white);
    let first = cal::initial_matrix(&model, &target);
    let description = |pass: &str| format!("colorprobe calibration {pass}");
    let profile = cal::calibrated_profile(&model, targets, &first, description("(pass 1)"));
    install_as_default(device, first_name, &profile, installed)?;
    eprintln!("\nChecking how Windows applies it");
    let measured = primaries_matrix(runner)?;
    let refined = cal::refine_matrix(&first, &measured, &target).context("measured primaries are not independent")?;
    println!("Matrix after pass 1:\n{}\nRefined:\n{}", fmt_mat(&first), fmt_mat(&refined));

    // 3. The refined profile.
    let profile = cal::calibrated_profile(&model, targets, &refined, description(&timestamp()));
    install_as_default(device, final_name, &profile, installed)?;
    eprintln!("\nAfter: sRGB accuracy with the new profile");
    let after = measure_space(runner, TestSpace::Srgb8, None)?;
    eprintln!("Gray ramp");
    let mut grays = Vec::new();
    for level in [26u8, 51, 77, 102, 128, 153, 179, 204, 230, 255] {
        let xyz = runner.show_and_measure(&format!("gray {level}"), PatchColor::Untagged8([level; 3]))?;
        grays.push((f64::from(level) / 255.0, xyz));
    }
    Ok((model, after, grays))
}

/// Write `profile` to a file, install it, and make it the display's default.
fn install_as_default(device: &str, name: &str, profile: &DisplayProfile, installed: &mut Vec<String>) -> Result<()> {
    let path = save_path(name)?;
    std::fs::write(&path, profile.to_bytes()).with_context(|| format!("writing {}", path.display()))?;
    platform::install_profile(&path).map_err(anyhow::Error::msg)?;
    installed.push(name.to_owned());
    platform::add_default_profile(device, name).map_err(anyhow::Error::msg)?;
    eprintln!("Default profile is now {name}");
    std::thread::sleep(PROFILE_SETTLE);
    Ok(())
}

/// Where profile files are written before installing (a copy stays there).
fn save_path(name: &str) -> Result<PathBuf> {
    let dir = std::env::current_dir()?.join("calibrations");
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(name))
}

/// Full sRGB red, green and blue as measured, black subtracted, as matrix columns.
fn primaries_matrix(runner: &mut Runner) -> Result<Mat3> {
    let black = runner.show_and_measure("black", PatchColor::Untagged8([0, 0, 0]))?;
    let mut cols = [[0.0; 3]; 3];
    for (c, col) in cols.iter_mut().enumerate() {
        let mut rgb = [0u8; 3];
        rgb[c] = 255;
        let xyz = runner.show_and_measure(["sRGB red", "sRGB green", "sRGB blue"][c], PatchColor::Untagged8(rgb))?;
        *col = [xyz.x - black.x, xyz.y - black.y, xyz.z - black.z];
    }
    Ok(Mat3::from_columns(cols[0], cols[1], cols[2]))
}

fn print_model(model: &NativeModel, targets: Targets) {
    println!("\n== Bare panel ==");
    let white = model.white();
    println!("  black  {:8.3} cd/m²  xy {}", model.black.y, fmt_xy(model.black.xy()));
    for (name, p) in ["red", "green", "blue"].iter().zip(model.primaries) {
        println!("  {name:<6} {:8.3} cd/m²  xy {}", p.y, fmt_xy(p.xy()));
    }
    println!("  white  {:8.3} cd/m²  xy {}", white.y, fmt_xy(white.xy()));
    for (name, curve) in ["red", "green", "blue"].iter().zip(&model.curves) {
        let gammas: Vec<String> = [0.25, 0.5, 0.75]
            .iter()
            .map(|&v| format!("{:.2}", curve.light(v).ln() / f64::ln(v)))
            .collect();
        println!("  {name:<6} effective gamma at 25/50/75%: {}", gammas.join(" / "));
    }
    let target = Xyz::from_array(cal::target_matrix(model, targets.white).apply([1.0; 3]));
    println!("  calibrated white: {:.1} cd/m² at xy {}", target.y, fmt_xy(target.xy()));
}

fn print_grays(grays: &[(f64, Xyz)], targets: Targets) {
    let Some(&(_, white)) = grays.last() else { return };
    let want_white = match targets.white {
        WhiteTarget::D65 => D65,
        WhiteTarget::Native => white.xy().unwrap_or(D65),
    };
    println!("== Gray ramp ==");
    println!("  {:<6} {:>9} {:>10} {:>10} {:>15} {:>8}", "level", "cd/m²", "% white", "% target", "xy", "Δu′v′");
    for &(v, xyz) in grays {
        let target = targets.tone.decode(v) * 100.0;
        let duv = xyz.uv().map_or(f64::NAN, |uv| uv.distance(want_white.to_uv()));
        println!(
            "  {:<6.0} {:>9.3} {:>10.2} {:>10.2} {:>15} {:>8.4}",
            v * 255.0,
            xyz.y,
            xyz.y / white.y * 100.0,
            target,
            fmt_xy(xyz.xy()),
            duv
        );
    }
}

fn fmt_mat(m: &Mat3) -> String {
    m.0.iter()
        .map(|r| format!("  {:+.5} {:+.5} {:+.5}", r[0], r[1], r[2]))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Local-ish timestamp for file names (UTC, to the minute).
fn timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    // Days → civil date (same algorithm as the ICC writer).
    let (days, rest) = (secs / 86400, secs % 86400);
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
