//! Command line entry point. With no arguments, opens the GUI.

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use clap::{Parser, Subcommand};

mod apply_test;
mod calibrate;
mod display_test;
mod preset_test;
mod web_test;

use colorprobe::device::measure::MeasureSettings;
use colorprobe::color::paint::LightPaint;
use colorprobe::color::patch_color::PatchColor;
use colorprobe::explain::{ambient, reading};
use colorprobe::explain::topics;
use colorprobe::color::mhc2_calibration::{Targets, WhiteTarget};
use colorprobe::color::rgb_space::TransferFunction;
use colorprobe::display_calibration::Steps;
use colorprobe::session::{Session, UnlockPolicy};

#[derive(Parser)]
#[command(version, about = "Probe what your displays really emit, with an i1Display Pro family colorimeter")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the graphical interface (the default).
    Gui,
    /// Show what the instrument says about itself.
    Info,
    /// Unlock the instrument once using an installed ArgyllCMS.
    Unlock,
    /// Take readings and explain them.
    Measure {
        /// Spectral correction file for the display being measured.
        #[arg(long)]
        ccss: Option<PathBuf>,
        /// Number of readings.
        #[arg(long, default_value_t = 1)]
        count: usize,
        /// The RGB value on screen, e.g. 255,0,0, to compare against sRGB.
        #[arg(long, value_parser = parse_rgb)]
        rgb: Option<[u8; 3]>,
        /// Integration time in milliseconds.
        #[arg(long, default_value_t = 200)]
        ms: u64,
    },
    /// Measure the room's light in lux (swing the diffuser dome over the sensor first).
    Ambient {
        /// Number of readings.
        #[arg(long, default_value_t = 1)]
        count: usize,
    },
    /// Print an explanation topic (omit the topic to list them).
    Explain { topic: Option<String> },
    /// List each display and how Windows color-manages it.
    Displays,
    /// Download the corrections users have shared in DisplayCAL's online
    /// database (about 35 MB). test-display and the Display check then rank
    /// them too.
    GetCorrections,
    /// Run the display tests: native gamut, then color space accuracy.
    TestDisplay {
        /// Spectral correction file for the display being measured.
        #[arg(long)]
        ccss: Option<PathBuf>,
        /// Skip the native gamut check.
        #[arg(long)]
        no_native: bool,
        /// Spaces to test: srgb, p3, adobe, rec2020, all or none.
        #[arg(long, default_value = "all", value_parser = display_test::parse_spaces)]
        spaces: std::vec::Vec<colorprobe::explain::accuracy::TestSpace>,
        /// Also measure sRGB with the display's profile associations removed
        /// (restored afterwards), to compare "no profile" with "current profile".
        #[arg(long)]
        profile_ab: bool,
        /// Also measure sRGB with this installed profile temporarily set as
        /// the display's default (e.g. a deliberately wrong one), then undo.
        #[arg(long)]
        test_profile: Option<String>,
        /// The display to test (e.g. DISPLAY2, as `displays` lists it).
        #[arg(long)]
        display: Option<String>,
        /// Also measure each space converted with the display's profile, as
        /// color-managed apps do. Only for displays without Auto Color
        /// Management or HDR.
        #[arg(long)]
        convert: bool,
    },
    /// Clear calibration curves (vcgt) an older profile left in the graphics
    /// card: loads the active profile's own curves, or straight lines if it
    /// has none. Profiles are not touched.
    ClearCurves {
        /// The display to clear (e.g. DISPLAY2, as `displays` lists it).
        display: String,
    },
    /// Make Windows really use the display's current profile after switching
    /// it in Settings: reloads its conversion and clears leftover curves.
    /// Switches ACM (or HDR) off and on, so the screen blanks briefly.
    ReloadProfile {
        /// The display, e.g. DISPLAY2, as `displays` lists it.
        display: String,
    },
    /// Measure one of the monitor's own color presets the way an uncalibrated
    /// user gets it: sRGB accuracy with no profile, ACM off and on. Select
    /// the preset on the monitor first. The profile and ACM are restored after.
    PresetTest {
        /// What to call the preset in the results, e.g. sRGB.
        preset: String,
        #[arg(long)]
        ccss: Option<PathBuf>,
        /// The display to test (e.g. DISPLAY2, as `displays` lists it).
        #[arg(long)]
        display: Option<String>,
    },
    /// Step through 8-bit colors and flag codes whose color jumps (banding,
    /// contour lines). Uses the patch window, fullscreen.
    Ramp {
        #[arg(long)]
        ccss: Option<PathBuf>,
        /// Start color, e.g. 64,64,64.
        #[arg(long, value_parser = parse_rgb, default_value = "0,0,0")]
        from: [u8; 3],
        /// End color, e.g. 255,255,255.
        #[arg(long, value_parser = parse_rgb, default_value = "255,255,255")]
        to: [u8; 3],
        /// Number of steps.
        #[arg(long, default_value_t = 64)]
        steps: usize,
    },
    /// Measure a list of 8-bit colors, e.g. "117,117,117;116,116,116".
    Patches {
        #[arg(long)]
        ccss: Option<PathBuf>,
        /// Colors separated by semicolons.
        colors: String,
    },
    /// Serve a patch page on the network and measure any device whose
    /// browser opens it: SDR tone curve, gamut, HDR (PQ) luminance.
    WebProbe {
        #[arg(long)]
        ccss: Option<PathBuf>,
        #[arg(long, default_value_t = 8723)]
        port: u16,
        /// Address to listen on: 0.0.0.0 = reachable from the network,
        /// 127.0.0.1 = this PC only.
        #[arg(long, default_value = "0.0.0.0")]
        bind: String,
        /// Comma-separated: sdr, gamut, hdr, images.
        #[arg(long, default_value = "sdr,gamut,hdr")]
        suites: String,
        /// Patch sizes as fractions of the screen, comma-separated. With two,
        /// every test runs at both and the readings are compared (OLEDs dim
        /// large bright areas).
        #[arg(long, default_value = "0.1,1")]
        area: String,
        /// Wait after each patch is drawn before measuring, in ms (HDR
        /// brightness can ramp in over a second on some devices).
        #[arg(long, default_value_t = 1500)]
        settle_ms: u64,
    },
    /// Calibrate the display under the patch window and install an MHC2
    /// profile for it (SDR, with or without Auto Color Management, or HDR: PQ tracking,
    /// D65). Changes the display's default color profile; the previous one stays associated.
    Calibrate {
        #[arg(long)]
        ccss: Option<PathBuf>,
        /// White to aim for: d65 or native.
        #[arg(long, default_value = "d65")]
        white: String,
        /// Tone response: srgb, or a gamma such as 2.2.
        #[arg(long, default_value = "srgb")]
        tone: String,
        /// Skip the "before" accuracy check.
        #[arg(long)]
        skip_baseline: bool,
        /// First adjust white and brightness with the display's own sliders,
        /// guided by a live readout; press Enter to go on (SDR with a D65
        /// white, or HDR).
        #[arg(long)]
        adjust_white: bool,
        /// Brightness to aim for while adjusting white, in cd/m², e.g. 120.
        #[arg(long, requires = "adjust_white", value_parser = parse_nits)]
        brightness: Option<f64>,
        /// Only calibrate this display (e.g. DISPLAY1, as `displays` lists
        /// it); the patch window opens there.
        #[arg(long)]
        display: Option<String>,
    },
    /// Test whether Windows applies MHC2 profiles on a display: installs two
    /// deliberately wrong temporary profiles in turn (one darkens grays with
    /// its curves, one tints white with its matrix), measures white and a mid
    /// gray over time and after a reload, then puts the previous profile back.
    ApplyTest {
        #[arg(long)]
        ccss: Option<PathBuf>,
        /// The display to test (e.g. DISPLAY2, as `displays` lists it).
        #[arg(long)]
        display: String,
        /// Also test this installed profile (a file name in the Windows
        /// color folder), and the curves test with its primaries and
        /// brightness range.
        #[arg(long)]
        profile: Option<String>,
    },
    /// Show what a display profile (.icc/.icm) contains: primaries, vcgt, MHC2.
    Profile {
        /// Path to the profile, or a file name in the Windows color folder.
        file: PathBuf,
    },
    /// Internal: the patch window process the GUI starts.
    #[command(hide = true)]
    PatchWindow,
}

fn parse_nits(s: &str) -> Result<f64, String> {
    match s.parse::<f64>() {
        Ok(n) if (20.0..=1000.0).contains(&n) => Ok(n),
        _ => Err("expected a brightness between 20 and 1000 cd/m²".into()),
    }
}

fn parse_rgb(s: &str) -> Result<[u8; 3], String> {
    let parts: Vec<u8> = s
        .split(',')
        .map(|p| p.trim().parse::<u8>().map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    parts.try_into().map_err(|_| "expected three values like 255,0,0".to_owned())
}

fn main() -> Result<()> {
    match Cli::parse().command.unwrap_or(Command::Gui) {
        Command::Gui => colorprobe::gui::run().map_err(|e| anyhow::anyhow!("{e}")),
        Command::Info => info(),
        Command::Unlock => {
            Session::connect(UnlockPolicy::AllowArgyll)?;
            println!("Unlocked. The instrument stays unlocked until it is unplugged.");
            Ok(())
        }
        Command::Measure { ccss, count, rgb, ms } => measure(ccss, count, rgb, ms),
        Command::Ambient { count } => measure_ambient(count),
        Command::Explain { topic } => explain(topic),
        Command::Displays => {
            displays();
            Ok(())
        }
        Command::GetCorrections => {
            let n = colorprobe::color::ccss_database::download().map_err(anyhow::Error::msg)?;
            let path = colorprobe::color::ccss_database::file().map_or_else(String::new, |p| p.display().to_string());
            println!("Downloaded {n} corrections to {path}");
            Ok(())
        }
        Command::PatchWindow => colorprobe::gui::patch_window::run(),
        Command::Profile { file } => show_profile(&file),
        Command::WebProbe { ccss, port, bind, suites, area, settle_ms } => {
            let suites = colorprobe::web_probe::suite::Suite::parse(&suites).map_err(anyhow::Error::msg)?;
            let areas = area
                .split(',')
                .map(|a| a.trim().parse::<f64>().map(|v| v.clamp(0.01, 1.0)))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| anyhow::anyhow!("--area takes numbers like 0.1,1"))?;
            web_test::run(ccss.as_deref(), &bind, port, &suites, &areas, settle_ms)
        }
        Command::Calibrate { ccss, white, tone, skip_baseline, adjust_white, brightness, display } => {
            let white = match white.to_ascii_lowercase().as_str() {
                "d65" => WhiteTarget::D65,
                "native" => WhiteTarget::Native,
                other => anyhow::bail!("unknown white '{other}': use d65 or native"),
            };
            let tone = match tone.to_ascii_lowercase().as_str() {
                "srgb" => TransferFunction::Srgb,
                g => TransferFunction::Gamma(g.trim_start_matches("gamma").trim().parse().map_err(|_| anyhow::anyhow!("unknown tone '{g}': use srgb or a gamma like 2.2"))?),
            };
            calibrate::run(ccss.as_deref(), Targets { white, tone }, Steps { skip_baseline, adjust_white, target_nits: brightness }, display.as_deref())
        }
        Command::ReloadProfile { display } => reload_profile(&display),
        Command::ApplyTest { ccss, display, profile } => apply_test::run(ccss.as_deref(), &display, profile.as_deref()),
        Command::ClearCurves { display } => clear_curves(&display),
        Command::PresetTest { preset, ccss, display } => preset_test::run(ccss.as_deref(), &preset, display.as_deref()),
        Command::Ramp { ccss, from, to, steps } => display_test::ramp(ccss.as_deref(), from, to, steps),
        Command::Patches { ccss, colors } => {
            let list = colors
                .split(';')
                .map(|c| parse_rgb(c).map_err(anyhow::Error::msg))
                .collect::<Result<Vec<_>>>()?;
            display_test::patches(ccss.as_deref(), &list)
        }
        Command::TestDisplay {
            ccss,
            no_native,
            spaces,
            profile_ab,
            test_profile,
            display,
            convert,
        } => {
            let display = display.as_deref().map(full_device_name);
            let options = display_test::Options { display: display.as_deref(), convert };
            display_test::run(&options, ccss.as_deref(), !no_native, &spaces, profile_ab, test_profile.as_deref())
        }
    }
}

fn reload_profile(display: &str) -> Result<()> {
    use colorprobe::platform;
    let device = full_device_name(display);
    platform::reload_active_profile(&device).map_err(anyhow::Error::msg)?;
    println!("{display}: profile reloaded, leftover curves cleared.");
    Ok(())
}

/// "DISPLAY2" as the full device name Windows uses.
fn full_device_name(display: &str) -> String {
    if display.starts_with(r"\\") { display.to_owned() } else { format!(r"\\.\{display}") }
}

fn clear_curves(display: &str) -> Result<()> {
    use colorprobe::platform;
    let device = full_device_name(display);
    let info = platform::display_named(&device).with_context(|| format!("no active display named {display}"))?;
    let before = platform::gamma_ramp(&device).context("could not read the graphics card's curves")?;
    let wanted = platform::expected_gamma_ramp(&device);
    platform::refresh_gamma_ramp(&device).map_err(anyhow::Error::msg)?;
    println!(
        "{}: {}; now loaded: {}.",
        info.short_name(),
        if before.matches(&wanted) { "nothing to clear" } else { "leftover curves cleared" },
        if wanted.is_linear() { "straight lines" } else { "the active profile's own curves" }
    );
    Ok(())
}

fn info() -> Result<()> {
    // What this PC offers, before connecting (a locked instrument stops there).
    match colorprobe::device::argyll::find_spotread() {
        Some(path) => println!("ArgyllCMS: {}", path.display()),
        None => println!("ArgyllCMS: not found (needed only to unlock the instrument)"),
    }
    println!("Spectral corrections found: {}\n", colorprobe::color::ccss::discover_files().len());
    let session = Session::connect(UnlockPolicy::UserKeysOnly)?;
    let id = session.identity();
    println!("Product:   {}", id.product_name.trim());
    println!("Type:      0x{:04x}", id.product_type);
    println!("Firmware:  {} ({})", id.firmware_version.trim(), id.firmware_date);
    println!("Serial:    {}", id.serial.as_deref().unwrap_or("?"));
    println!("Hardware:  {}", id.hardware_version.as_deref().unwrap_or("?"));
    for (name, curve) in ["red", "green", "blue"].iter().zip(session.sensor_curves().as_array()) {
        println!("Sensor {name:5} peaks at {:.0} nm", curve.peak_nm());
    }
    Ok(())
}

fn measure(ccss: Option<PathBuf>, count: usize, rgb: Option<[u8; 3]>, ms: u64) -> Result<()> {
    let mut session = Session::connect(UnlockPolicy::UserKeysOnly)?;
    if let Some(path) = &ccss {
        session
            .use_ccss(path)
            .with_context(|| format!("loading {}", path.display()))?;
    }
    println!("Calibration: {:?}\n", session.calibration().source);
    let settings = MeasureSettings {
        integration: std::time::Duration::from_millis(ms),
        ..Default::default()
    };
    let ctx = reading::Context::new();
    for i in 0..count {
        let m = session.measure(&settings)?;
        println!(
            "Reading {}: XYZ {:.4} {:.4} {:.4}   (sensor Hz {:.2} {:.2} {:.2})",
            i + 1,
            m.xyz.x,
            m.xyz.y,
            m.xyz.z,
            m.reading.hz[0],
            m.reading.hz[1],
            m.reading.hz[2]
        );
        for insight in reading::explain(&ctx, m.xyz, rgb.map(PatchColor::Untagged8), None, None) {
            println!("  {}: {}", insight.heading, insight.text);
        }
        println!();
    }
    Ok(())
}

fn measure_ambient(count: usize) -> Result<()> {
    let mut session = Session::connect(UnlockPolicy::UserKeysOnly)?;
    let ctx = reading::Context::new();
    for i in 0..count {
        let m = session.measure_ambient(&MeasureSettings::ambient())?;
        println!("Reading {}: {:.1} lux   (XYZ {:.3} {:.3} {:.3})", i + 1, m.xyz.y, m.xyz.x, m.xyz.y, m.xyz.z);
        for insight in ambient::explain(&ctx, m.xyz) {
            println!("  {}: {}", insight.heading, insight.text);
        }
        if let Some(paint) = LightPaint::smallest_space(m.xyz, m.xyz, false) {
            let [r, g, b] = paint.space.luminance_shares(m.xyz);
            let [wr, wg, wb] = paint.space.linear_rgb(m.xyz, 1.0);
            println!("  Lux per {} channel: red {r:.1}, green {g:.1}, blue {b:.1}", paint.space.name);
            println!("  Same as white light of: red {wr:.1}, green {wg:.1}, blue {wb:.1} lux");
            let ([r, g, b], [lr, lg, lb]) = (paint.encoded8(), paint.linear());
            println!(
                "  As paint for a multiply layer: {} {r}, {g}, {b} (linear {lr:.4}, {lg:.4}, {lb:.4})",
                paint.space.name
            );
        }
        println!();
    }
    Ok(())
}

fn displays() {
    let displays = colorprobe::platform::displays();
    if displays.is_empty() {
        println!("The OS reported no display color modes.");
    }
    for d in displays {
        println!("{}{}", d.short_name(), if d.built_in { " (built-in screen)" } else { "" });
        println!("  Mode:      {}", d.mode.label());
        if let Some(n) = d.sdr_white_nits {
            println!("  SDR white: {n:.0} cd/m²");
        }
        if let Some(b) = d.bits_per_channel {
            println!("  Signal:    {b} bits per channel");
        }
        if let Some(s) = d.acm_supported {
            println!("  ACM:       {}", if s { "supported" } else { "not supported" });
        }
        match colorprobe::platform::mhc2_capabilities(&d.device_name) {
            Some(c) if c.supported => println!(
                "  MHC2:      supported by the driver ({}-entry curves, {}×{} matrix)",
                c.lut_entries, c.matrix_rows, c.matrix_columns
            ),
            Some(_) => println!("  MHC2:      NOT supported by the driver on this display: calibration profiles have no effect"),
            None => println!("  MHC2:      unknown (Windows didn't answer)"),
        }
        println!("  {}", d.mode.explanation());
        print_color_sources(&d.device_name);
        println!();
    }
}

fn show_profile(file: &std::path::Path) -> Result<()> {
    use colorprobe::color::icc::IccProfile;
    let path = if file.exists() { file.to_path_buf() } else { colorprobe::platform::color_directory().join(file) };
    let p = IccProfile::load(&path).with_context(|| format!("reading {}", path.display()))?;
    let fmt = |xy: colorprobe::color::xyz::Xy| format!("{:.4}, {:.4}", xy.x, xy.y);
    println!("{}", path.display());
    println!("  Description: {}", p.description.as_deref().unwrap_or("-"));
    println!("  Tags:        {}", p.tags.join(" "));
    if let Some([r, g, b]) = p.primaries() {
        println!("  Primaries:   R {}  G {}  B {}", fmt(r), fmt(g), fmt(b));
    }
    if let Some(w) = p.white {
        println!("  White:       {}", fmt(w));
    }
    if let Some([r, g, b]) = p.table_corners {
        println!("  A2B0 table:  R {}  G {}  B {}  (pure colors through the table, D50-relative)", fmt(r), fmt(g), fmt(b));
    }
    if let Some(l) = p.luminance {
        println!("  Luminance:   {l:.1} cd/m2");
    }
    println!("  vcgt:        {}", if p.has_vcgt { "yes" } else { "no" });
    if let Some(m) = &p.mhc2 {
        println!("  MHC2:        {:.4}-{:.1} cd/m2, {}-entry curves", m.min_nits, m.max_nits, m.lut_size);
        for row in &m.matrix {
            println!("               [{:+.5} {:+.5} {:+.5} {:+.5}]", row[0], row[1], row[2], row[3]);
        }
        for (name, lut) in ["red", "green", "blue"].iter().zip(&m.luts) {
            let drops = lut.windows(2).filter(|w| w[1] < w[0]).count();
            let steps: Vec<f64> = lut.windows(2).map(|w| w[1] - w[0]).collect();
            let max_step = steps.iter().cloned().fold(0.0, f64::max);
            println!(
                "               {name:5} curve: {:.4} .. {:.4}, {} decreasing steps, largest step {:.4} (mean {:.4})",
                lut.first().copied().unwrap_or(0.0),
                lut.last().copied().unwrap_or(0.0),
                drops,
                max_step,
                steps.iter().sum::<f64>() / steps.len().max(1) as f64
            );
            let at = |v: f64| colorprobe::color::mhc2_calibration::lut_at(lut, v);
            println!("                     at 25/50/75/100%: {:.4} / {:.4} / {:.4} / {:.4}", at(0.25), at(0.5), at(0.75), at(1.0));
        }
    }
    Ok(())
}

/// What Windows knows about a display's colors: EDID and profiles.
fn print_color_sources(device_name: &str) {
    use colorprobe::explain::color_source::DisplaySources;
    let sources = DisplaySources::read(device_name);
    let fmt = |xy: colorprobe::color::xyz::Xy| format!("{:.4}, {:.4}", xy.x, xy.y);
    if let Some(e) = &sources.edid {
        println!(
            "  EDID:      {}  R {}  G {}  B {}  W {}{}",
            e.label(),
            fmt(e.red),
            fmt(e.green),
            fmt(e.blue),
            fmt(e.white),
            if e.green_blue_swapped() { "  (green and blue swapped!)" } else { "" }
        );
    }
    if let Some(c) = &sources.dxgi {
        println!(
            "  DXGI:      R {}  G {}  B {}  W {}  {:.3}-{:.0} cd/m2 (full frame {:.0}), {} bits, color space {}",
            fmt(c.red),
            fmt(c.green),
            fmt(c.blue),
            fmt(c.white),
            c.min_nits,
            c.max_nits,
            c.max_full_frame_nits,
            c.bits_per_color,
            c.color_space
        );
    }
    if let Some(m) = &sources.dxgi_match {
        println!("             {}", m.label());
    }
    if let Some(ramp) = colorprobe::platform::gamma_ramp(device_name) {
        let state = if ramp.is_linear() {
            "none loaded (straight lines)"
        } else if ramp.matches(&colorprobe::platform::expected_gamma_ramp(device_name)) {
            "the active profile's own (vcgt)"
        } else {
            "LEFTOVERS that don't belong to the active profile; `clear-curves` removes them"
        };
        println!("  Curves:    {state}");
        if !ramp.is_linear() {
            match colorprobe::platform::profiles_with_curves(&ramp).as_slice() {
                [] => println!("             (no installed profile has these curves; another program loaded them)"),
                names => println!("             they are the curves (vcgt) of: {}", names.join(", ")),
            }
        }
    }
    if let Some(s) = &sources.setup {
        println!(
            "  Profiles:  {} ({}), default: {}",
            s.profiles.len(),
            if s.per_user { "per user" } else { "system-wide" },
            s.default_profile.as_deref().unwrap_or("none")
        );
    }
    match &sources.profile {
        Some((_, Ok(p))) => {
            if let (Some([r, g, b]), Some(w)) = (p.primaries(), p.white) {
                println!("  Profile:   R {}  G {}  B {}  W {}", fmt(r), fmt(g), fmt(b), fmt(w));
            }
            if let Some([r, g, b]) = p.table_corners {
                println!("  Table:     R {}  G {}  B {}  (A2B0 corners, D50-relative)", fmt(r), fmt(g), fmt(b));
            }
            println!(
                "             vcgt: {}, MHC2: {}",
                if p.has_vcgt { "yes" } else { "no" },
                p.mhc2.as_ref().map_or("no".to_owned(), |m| format!(
                    "{:.2}-{:.0} cd/m2, identity matrix: {}",
                    m.min_nits,
                    m.max_nits,
                    m.matrix_is_identity()
                ))
            );
        }
        Some((path, Err(e))) => println!("  Profile:   could not read {}: {e}", path.display()),
        None => {}
    }
}

fn explain(topic: Option<String>) -> Result<()> {
    let Some(id) = topic else {
        for t in topics::all() {
            println!("{:18} {}", t.id, t.summary);
        }
        return Ok(());
    };
    let Some(t) = topics::find(&id) else {
        bail!("no topic {id:?}; run `colorprobe explain` to list them");
    };
    println!("{}\n{}\n", t.title, "=".repeat(t.title.chars().count()));
    for (heading, text) in t.sections {
        println!("{heading}\n{}\n{text}\n", "-".repeat(heading.chars().count()));
    }
    Ok(())
}
