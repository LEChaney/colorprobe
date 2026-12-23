//! `colorprobe test-display`: the Display check tab's two tests, from the
//! command line. Opens the patch window fullscreen on its default display
//! (drag it elsewhere before the first reading if needed), runs the native
//! gamut check and the color space accuracy tests, and prints the results.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

use colorprobe::color::matrix_shaper::MatrixShaper;
use colorprobe::color::patch_color::PatchColor;
use colorprobe::color::{ccss, ccss_database, ccss_match};
use colorprobe::color::gamut::Triangle;
use colorprobe::color::xyz::{Xy, Xyz};
use colorprobe::device::measure::MeasureSettings;
use colorprobe::explain::accuracy::{self, SpaceResult, TestSpace};
use colorprobe::explain::color_source::{self, DisplaySources};
use colorprobe::explain::display_check::{self, DisplayCheck, NATIVE_STEPS};
use colorprobe::explain::reading::{Context, Insight};
use colorprobe::gui::patch::{AppProfile, COVER_NOTICE, PatchProcess, swap_color_for};
use colorprobe::gui::patch_protocol::{Command, Report};
use colorprobe::platform::{self, ColorMode, DisplayInfo};
use colorprobe::session::{Session, UnlockPolicy};

/// Time for the display (and Windows) to settle after a color change.
const SETTLE: Duration = Duration::from_millis(800);

pub(crate) struct Runner {
    session: Session,
    pub(crate) window: PatchProcess,
    pub(crate) display: Option<DisplayInfo>,
    settings: MeasureSettings,
    /// Convert colors with this first, as color-managed apps do.
    shaper: Option<MatrixShaper>,
}

impl Runner {
    pub(crate) fn show_and_measure(&mut self, label: &str, color: PatchColor) -> Result<Xyz> {
        let xyz = self.show_and_measure_quietly(color)?;
        eprintln!("  {label:<24} {:8.3} cd/m²", xyz.y);
        Ok(xyz)
    }

    /// The same without printing the reading.
    pub(crate) fn show_and_measure_quietly(&mut self, color: PatchColor) -> Result<Xyz> {
        let color = self.shaper.as_ref().map_or(color, |s| PatchColor::Untagged8(s.convert(color)));
        let swap = swap_color_for(color, self.display.as_ref());
        if !self.window.show(swap) {
            bail!("the patch window closed, or could not show the color");
        }
        loop {
            std::thread::sleep(SETTLE);
            if !self.window.undisturbed() {
                if let Some(by) = self.window.covered() {
                    eprintln!("  Paused: the patch is {by}");
                }
                continue;
            }
            let measured = self.session.measure(&self.settings)?;
            std::thread::sleep(COVER_NOTICE);
            if self.window.undisturbed() {
                return Ok(measured.xyz);
            }
            eprintln!("  Something covered the patch: measuring it again");
        }
    }
}

impl Runner {
    /// Connect the instrument, open the patch window fullscreen, and find
    /// out which display it is on.
    pub(crate) fn open(ccss: Option<&Path>) -> Result<Runner> {
        let mut session = Session::connect(UnlockPolicy::UserKeysOnly)?;
        if let Some(path) = ccss {
            session.use_ccss(path).with_context(|| format!("loading {}", path.display()))?;
        }
        let mut window = PatchProcess::spawn(|| {})?;
        // Wait for the window to report which display it is on.
        let mut monitor = None;
        while let Some(r) = window.recv_timeout(Duration::from_secs(10)) {
            match r {
                Report::Monitor(m) => {
                    monitor = Some(m);
                    break;
                }
                Report::Error(e) => bail!("patch window: {e}"),
                Report::Closed => bail!("the patch window closed"),
                _ => {}
            }
        }
        let display = monitor.as_deref().and_then(platform::display_named);
        window.send(&Command::Fullscreen(true));
        window.send(&Command::Guard(true));
        std::thread::sleep(Duration::from_secs(2));

        println!(
            "Display: {}\nCalibration: {:?}\n",
            display.as_ref().map_or("unknown".into(), |d| format!("{} — {}", d.short_name(), d.mode.label())),
            session.calibration().source
        );
        Ok(Runner {
            session,
            window,
            display,
            settings: MeasureSettings::default(),
            shaper: None,
        })
    }
}

pub(crate) fn print_insights(insights: &[Insight]) {
    for i in insights {
        println!("  {}\n    {}", i.heading, i.text.replace('\n', "\n    "));
    }
}

/// Where to run the tests, and how to send the colors.
pub struct Options<'a> {
    /// Open the patch window on this display (its full device name).
    pub display: Option<&'a str>,
    /// Also measure each space converted with the display's profile, as
    /// color-managed apps do where Windows doesn't manage colors.
    pub convert: bool,
}

/// The default profile's conversion for a display Windows doesn't manage.
fn profile_shaper(display: Option<&DisplayInfo>) -> Result<MatrixShaper> {
    let display = display.context("could not tell which display the patch window is on")?;
    if display.mode != ColorMode::Sdr {
        bail!("Windows already converts colors on {}, so there is nothing to convert", display.short_name());
    }
    let profile = AppProfile::default_for(&display.device_name).context("the display has no default profile")?;
    println!("Converting with {}\n", profile.name);
    profile.shaper.map_err(anyhow::Error::msg)
}

pub fn run(options: &Options, ccss: Option<&Path>, native: bool, spaces: &[TestSpace], profile_ab: bool, test_profile: Option<&str>) -> Result<()> {
    if let Some(d) = options.display {
        // SAFETY: set before any other thread of ours reads the environment;
        // the patch window process inherits it.
        unsafe { std::env::set_var(colorprobe::gui::patch_window::DISPLAY_ENV, d) };
    }
    let mut runner = Runner::open(ccss)?;
    if let (Some(wanted), Some(opened)) = (options.display, &runner.display)
        && !opened.device_name.eq_ignore_ascii_case(wanted)
    {
        bail!("the patch window opened on {} instead of {wanted}", opened.short_name());
    }
    let shaper = options.convert.then(|| profile_shaper(runner.display.as_ref())).transpose()?;
    let mode = runner.display.as_ref().map(|d| d.mode);
    let ctx = Context::new();

    let mut check: Option<DisplayCheck> = None;
    if native {
        eprintln!("Native gamut check:");
        let results = NATIVE_STEPS
            .iter()
            .map(|(label, color)| runner.show_and_measure(label, *color))
            .collect::<Result<Vec<_>>>()?;
        let c = DisplayCheck::from_native_results(&results, mode);
        println!("== Native gamut ==");
        for (name, xyz) in [("White", c.white), ("Black", c.black), ("Red", c.red), ("Green", c.green), ("Blue", c.blue)] {
            let xy = xyz.xy().map_or("—".into(), |xy| format!("{:.4}, {:.4}", xy.x, xy.y));
            println!("  {name:<6} {:9.3} cd/m²   xy {xy}", xyz.y);
        }
        print_insights(&display_check::summarize(&ctx, &c));
        println!();
        let model = runner.display.as_ref().map(|d| d.friendly_name.clone());
        print_ccss_ranking(&runner.session, &c, model.as_deref());
        check = Some(c);
    }

    let tri = check.as_ref().and_then(DisplayCheck::triangle);
    let mut srgb_result = None;
    for &space in spaces {
        let r = measure_space(&mut runner, space, tri.as_ref())?;
        print_space(&r);
        if space == TestSpace::Srgb8 {
            srgb_result = Some(r);
        }
    }
    if shaper.is_some() {
        println!("The same, converted with the display's profile as color-managed apps do:\n");
        runner.shaper = shaper;
        for &space in spaces {
            print_space(&measure_space(&mut runner, space, tri.as_ref())?);
        }
        runner.shaper = None;
    }

    // Where does Windows get this display's colors from?
    let device = runner.display.as_ref().map(|d| d.device_name.clone());
    if let (Some(device), Some(check)) = (&device, &check) {
        let sources = DisplaySources::read(device);
        let actual = color_source::measured(check);
        if let Some(test_name) = test_profile {
            if srgb_result.is_none() {
                srgb_result = Some(measure_space(&mut runner, TestSpace::Srgb8, tri.as_ref())?);
            }
            println!("Defaults before (per user, system): {:?}", platform::defaults_by_scope(device));
            let previous = platform::set_test_profile(device, test_name).map_err(anyhow::Error::msg)?;
            std::thread::sleep(Duration::from_secs(3));
            println!("Defaults during (per user, system): {:?}", platform::defaults_by_scope(device));
            let with_test = measure_space(&mut runner, TestSpace::Srgb8, tri.as_ref());
            let undone = platform::undo_test_profile(device, test_name, previous.as_deref());
            println!("Defaults after  (per user, system): {:?}", platform::defaults_by_scope(device));
            undone.map_err(anyhow::Error::msg)?;
            let with_test = with_test?;
            println!("== Test profile: {test_name} ==");
            print_profile_comparison(srgb_result.as_ref().expect("measured above"), &with_test, test_name);
            print_insights(&[color_source::profile_effect(srgb_result.as_ref().expect("measured"), &with_test)]);
            println!();
        }
        if profile_ab {
            println!("Defaults before (per user, system): {:?}", platform::defaults_by_scope(device));
            if srgb_result.is_none() {
                srgb_result = Some(measure_space(&mut runner, TestSpace::Srgb8, tri.as_ref())?);
            }
            eprintln!("Removing the display's profile associations for the comparison...");
            let saved = platform::remove_profiles(device).map_err(anyhow::Error::msg)?;
            std::thread::sleep(Duration::from_secs(3));
            println!("Defaults during (per user, system): {:?}", platform::defaults_by_scope(device));
            let without = measure_space(&mut runner, TestSpace::Srgb8, tri.as_ref());
            let restored = platform::restore_profiles(device, &saved);
            println!("Profiles removed and restored: {:?} (default {:?})", saved.profiles, saved.default_profile);
            restored.map_err(anyhow::Error::msg)?;
            let without = without?;
            let with = srgb_result.as_ref().expect("measured above");
            print_profile_comparison(with, &without, "no profile");
            print_insights(&[color_source::profile_effect(with, &without)]);
            println!();
            if let Some(a) = &actual {
                println!("== Which description explains the no-profile run? ==");
                for h in color_source::test_hypotheses(&color_source::candidates(&sources, a), a, &without) {
                    println!("  Δu′v′ {:.4}  {}", h.mean_error, h.label);
                }
                println!();
            }
        }
        let hypotheses = match (&actual, &srgb_result) {
            (Some(a), Some(r)) => color_source::test_hypotheses(&color_source::candidates(&sources, a), a, r),
            _ => Vec::new(),
        };
        if !hypotheses.is_empty() {
            println!("== sRGB colors: measured vs predicted from each description ==");
            print!("  {:<12} {:>15}", "patch", "measured");
            for (i, h) in hypotheses.iter().enumerate() {
                print!(" {:>15}", format!("[{}] Δ{:.4}", i + 1, h.mean_error));
            }
            println!();
            for (row, (name, _, measured)) in hypotheses[0].patches.iter().enumerate() {
                print!("  {name:<12} {:>15}", fmt_xy(Some(*measured)));
                for h in &hypotheses {
                    print!(" {:>15}", fmt_xy(h.patches.get(row).map(|p| p.1)));
                }
                println!();
            }
            for (i, h) in hypotheses.iter().enumerate() {
                println!("  [{}] {}", i + 1, h.label);
            }
            println!();
        }
        println!("== Where Windows gets this display's colors ==");
        print_insights(&color_source::summarize(&sources, actual.as_ref(), &hypotheses));
        println!();
    }
    runner.window.send(&Command::Quit);
    Ok(())
}

/// Show one space's test patches and score them.
pub(crate) fn measure_space(runner: &mut Runner, space: TestSpace, native: Option<&Triangle>) -> Result<SpaceResult> {
    eprintln!("{} accuracy:", space.name());
    let results = accuracy::test_patches(space)
        .iter()
        .map(|p| runner.show_and_measure(p.name, p.color))
        .collect::<Result<Vec<_>>>()?;
    Ok(accuracy::evaluate(space, &results, native))
}

pub(crate) fn fmt_xy(xy: Option<Xy>) -> String {
    xy.map_or("—".into(), |xy| format!("{:.4},{:.4}", xy.x, xy.y))
}

pub(crate) fn print_space(r: &SpaceResult) {
    println!("== {} ==", r.space.name());
    println!("  {:<12} {:>15} {:>15} {:>16} {:>7} {:>8}", "patch", "target xy", "measured xy", "Y % (target)", "ΔE00", "adapted");
    for p in &r.patches {
        println!(
            "  {:<12} {:>15} {:>15} {:>7.1} ({:>5.1}) {:>7.2} {:>8.2}{}",
            p.patch.name,
            fmt_xy(p.target_xy),
            fmt_xy(p.measured_xy),
            p.measured_y * 100.0,
            p.target_y * 100.0,
            p.delta_e,
            p.delta_e_adapted,
            if p.reproducible { "" } else { "  beyond panel" }
        );
    }
    print_insights(&accuracy::summarize(r));
    println!();
}

/// sRGB patches with the current profile vs with no profile.
fn print_profile_comparison(with: &SpaceResult, without: &SpaceResult, other: &str) {
    println!("== sRGB with the current profile vs {other} ==");
    println!("  {:<12} {:>15} {:>15} {:>7} {:>15} {:>7}", "patch", "target xy", "current xy", "ΔE00", "other xy", "ΔE00");
    for (a, b) in with.patches.iter().zip(&without.patches) {
        println!(
            "  {:<12} {:>15} {:>15} {:>7.2} {:>15} {:>7.2}",
            a.patch.name,
            fmt_xy(a.target_xy),
            fmt_xy(a.measured_xy),
            a.delta_e,
            fmt_xy(b.measured_xy),
            b.delta_e
        );
    }
    let (wa, wb) = (accuracy::averages(with), accuracy::averages(without));
    println!("  average ΔE00: current {:.2} (white-adapted {:.2}), other {:.2} (white-adapted {:.2})", wa.0, wa.1, wb.0, wb.1);
    println!();
}

/// Step through 8-bit colors from `from` to `to` (untagged, like ordinary
/// apps) and report how each step's chromaticity departs from its
/// neighbours. Banding or contour artifacts show up as single codes whose
/// color jumps away and back.
pub fn ramp(ccss: Option<&Path>, from: [u8; 3], to: [u8; 3], steps: usize) -> Result<()> {
    let mut runner = Runner::open(ccss)?;
    let steps = steps.max(2);
    let mut rows: Vec<([u8; 3], Xyz)> = Vec::new();
    for i in 0..steps {
        let t = i as f64 / (steps - 1) as f64;
        let rgb: [u8; 3] = std::array::from_fn(|c| (f64::from(from[c]) + t * (f64::from(to[c]) - f64::from(from[c]))).round() as u8);
        if rows.last().is_some_and(|(prev, _)| *prev == rgb) {
            continue;
        }
        let xyz = runner.show_and_measure(&format!("{},{},{}", rgb[0], rgb[1], rgb[2]), PatchColor::Untagged8(rgb))?;
        rows.push((rgb, xyz));
    }
    runner.window.send(&Command::Quit);

    println!("== Ramp {:?} -> {:?} ==", from, to);
    println!("  {:<13} {:>10} {:>15} {:>9} {:>9}  note", "rgb", "cd/m²", "xy", "du′", "dv′");
    for (i, (rgb, xyz)) in rows.iter().enumerate() {
        let uv = xyz.uv();
        // Departure from the average of the two neighbours.
        let dev = (i > 0 && i + 1 < rows.len())
            .then(|| Some((rows[i - 1].1.uv()?, rows[i + 1].1.uv()?, uv?)))
            .flatten()
            .map(|(a, b, c)| (c.u - (a.u + b.u) / 2.0, c.v - (a.v + b.v) / 2.0));
        let note = match dev {
            Some((du, dv)) if du.hypot(dv) > 0.002 => {
                if du > 0.0 && dv < 0.0 { "jump toward magenta/violet" } else if dv > 0.0 && du < 0.0 { "jump toward green" } else { "jump" }
            }
            _ => "",
        };
        println!(
            "  {:<13} {:>10.3} {:>15} {:>9} {:>9}  {note}",
            format!("{},{},{}", rgb[0], rgb[1], rgb[2]),
            xyz.y,
            fmt_xy(xyz.xy()),
            dev.map_or("".into(), |d| format!("{:+.4}", d.0)),
            dev.map_or("".into(), |d| format!("{:+.4}", d.1)),
        );
    }
    Ok(())
}

/// Measure a list of 8-bit colors (untagged) and print each reading next
/// to the sRGB chromaticity it should have.
pub fn patches(ccss: Option<&Path>, colors: &[[u8; 3]]) -> Result<()> {
    let mut runner = Runner::open(ccss)?;
    let mut rows = Vec::new();
    for rgb in colors {
        let xyz = runner.show_and_measure(&format!("{},{},{}", rgb[0], rgb[1], rgb[2]), PatchColor::Untagged8(*rgb))?;
        rows.push((*rgb, xyz));
    }
    runner.window.send(&Command::Quit);
    println!("  {:<13} {:>10} {:>15} {:>15}", "rgb", "cd/m²", "measured xy", "sRGB target xy");
    for (rgb, xyz) in rows {
        println!(
            "  {:<13} {:>10.3} {:>15} {:>15}",
            format!("{},{},{}", rgb[0], rgb[1], rgb[2]),
            xyz.y,
            fmt_xy(xyz.xy()),
            fmt_xy(PatchColor::Untagged8(rgb).target_xy()),
        );
    }
    Ok(())
}

/// Parse "srgb,p3,adobe,rec2020" (or "all").
pub fn parse_spaces(s: &str) -> Result<Vec<TestSpace>, String> {
    use colorprobe::color::patch_color::StandardSpace;
    if s == "all" {
        return Ok(TestSpace::ALL.to_vec());
    }
    if s == "none" {
        return Ok(Vec::new());
    }
    s.split(',')
        .map(|p| match p.trim().to_ascii_lowercase().as_str() {
            "srgb" => Ok(TestSpace::Srgb8),
            "p3" | "displayp3" => Ok(TestSpace::Wide(StandardSpace::DisplayP3)),
            "adobe" | "adobergb" => Ok(TestSpace::Wide(StandardSpace::AdobeRgb)),
            "rec2020" | "2020" => Ok(TestSpace::Wide(StandardSpace::Rec2020)),
            other => Err(format!("unknown space {other:?}; use srgb, p3, adobe, rec2020, all or none")),
        })
        .collect()
}

/// Which correction files' spectra behave most like this panel's primaries.
fn print_ccss_ranking(session: &Session, check: &DisplayCheck, runner_model: Option<&str>) {
    let primaries = [check.red, check.green, check.blue];
    let Some(display) = ccss_match::Fingerprint::from_xyz(session.calibration(), primaries, check.white) else { return };
    let database = match ccss_database::file().map(|p| ccss_database::load(&p)) {
        Some(Ok(entries)) => entries,
        Some(Err(e)) => {
            eprintln!("Could not read the downloaded corrections: {e}");
            Vec::new()
        }
        None => Vec::new(),
    };
    let model = runner_model.unwrap_or_default();
    let matcher = ccss_match::Matcher { sensors: session.sensor_curves(), observer: session.observer(), display, model };
    let ranking = matcher.rank(&ccss::discover_files(), &database);
    if ranking.candidates.is_empty() {
        return;
    }
    println!("== Which correction fits? (sensor fingerprint of the primaries; lower is closer) ==");
    let votes: Vec<String> = ranking.votes.iter().map(|(b, n)| format!("{n} {}", b.name())).collect();
    if !votes.is_empty() {
        println!("  Backlight of the {} closest display models: {}", ranking.voters(), votes.join(", "));
    }
    if let Some(i) = ranking.recommended {
        println!("  Suggested: {}", ranking.candidates[i].name);
    }
    if let Some(r) = ranking.reliability() {
        println!(
            "  (Tested on 1,000 other displays, suggestions like this had the right kind {:.0}% of the time; white was typically off by {:.4} Δu′v′, one in ten by over {:.4}. Measure in the monitor's native mode: an sRGB mode misleads this.)",
            r.kind_right * 100.0, r.white_typical, r.white_worst_tenth
        );
    }
    if database.is_empty() {
        println!("  (Run `colorprobe get-corrections` to compare with thousands more.)");
    }
    println!("  {:>6} {:>6} {:>6} {:>6} {:>7}  correction — backlight from its spectra", "mean", "red", "green", "blue", "white");
    println!("  (white: how far from the suggested correction's reading of the same white, in Δu′v′)");
    let shown = if database.is_empty() { usize::MAX } else { 40 };
    let suggested = ranking.recommended.and_then(|i| ranking.candidates.get(i)).filter(|_| ranking.recommended >= Some(shown));
    for c in ranking.candidates.iter().take(shown).chain(suggested) {
        let p = c.score.per_primary;
        let mut notes = String::new();
        if c.same_model {
            notes.push_str("  [this model]");
        }
        println!(
            "  {:>6.2} {:>6.2} {:>6.2} {:>6.2} {:>7}  {} — {}{notes}",
            c.score.mean,
            p[0],
            p[1],
            p[2],
            c.white_shift.map_or("—".into(), |s| format!("{s:.4}")),
            c.name,
            c.backlight.map_or("?", |b| b.name()),
        );
    }
    if ranking.candidates.len() > shown {
        println!("  … and {} more", ranking.candidates.len() - shown);
    }
    println!("  White: how far white moves (Δu′v′) from the suggested correction's reading; up to 0.002 is hard to see.");
    println!();
}
