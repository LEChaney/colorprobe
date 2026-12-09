//! `colorprobe test-display`: the Display check tab's two tests, from the
//! command line. Opens the patch window fullscreen on its default display
//! (drag it elsewhere before the first reading if needed), runs the native
//! gamut check and the color space accuracy tests, and prints the results.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

use colorprobe::color::patch_color::PatchColor;
use colorprobe::color::{ccss, ccss_match};
use colorprobe::color::xyz::Xyz;
use colorprobe::device::measure::MeasureSettings;
use colorprobe::explain::accuracy::{self, TestSpace};
use colorprobe::explain::display_check::{self, DisplayCheck, NATIVE_STEPS};
use colorprobe::explain::reading::{Context, Insight};
use colorprobe::gui::patch::{PatchProcess, swap_color_for};
use colorprobe::gui::patch_protocol::{Command, Report};
use colorprobe::platform::{self, DisplayInfo};
use colorprobe::session::{Session, UnlockPolicy};

/// Time for the display (and Windows) to settle after a color change.
const SETTLE: Duration = Duration::from_millis(800);

struct Runner {
    session: Session,
    window: PatchProcess,
    display: Option<DisplayInfo>,
    settings: MeasureSettings,
}

impl Runner {
    fn show_and_measure(&mut self, label: &str, color: PatchColor) -> Result<Xyz> {
        let swap = swap_color_for(color, self.display.as_ref());
        if !self.window.send(&Command::Color(swap)) {
            bail!("the patch window closed");
        }
        std::thread::sleep(SETTLE);
        let m = self.session.measure(&self.settings)?;
        eprintln!("  {label:<24} {:8.3} cd/m²", m.xyz.y);
        Ok(m.xyz)
    }
}

fn print_insights(insights: &[Insight]) {
    for i in insights {
        println!("  {}\n    {}", i.heading, i.text.replace('\n', "\n    "));
    }
}

pub fn run(ccss: Option<&Path>, native: bool, spaces: &[TestSpace]) -> Result<()> {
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
    std::thread::sleep(Duration::from_secs(2));

    let mode = display.as_ref().map(|d| d.mode);
    println!(
        "Display: {}\nCalibration: {:?}\n",
        display.as_ref().map_or("unknown".into(), |d| format!("{} — {}", d.short_name(), d.mode.label())),
        session.calibration().source
    );
    let mut runner = Runner {
        session,
        window,
        display,
        settings: MeasureSettings::default(),
    };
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
        print_ccss_ranking(&runner.session, &c);
        check = Some(c);
    }

    let tri = check.as_ref().and_then(DisplayCheck::triangle);
    for &space in spaces {
        eprintln!("{} accuracy:", space.name());
        let results = accuracy::test_patches(space)
            .iter()
            .map(|p| runner.show_and_measure(p.name, p.color))
            .collect::<Result<Vec<_>>>()?;
        let r = accuracy::evaluate(space, &results, tri.as_ref());
        println!("== {} ==", space.name());
        println!("  {:<12} {:>15} {:>15} {:>16} {:>7} {:>8}", "patch", "target xy", "measured xy", "Y % (target)", "ΔE00", "adapted");
        for p in &r.patches {
            let fmt = |xy: Option<colorprobe::color::xyz::Xy>| xy.map_or("—".into(), |xy| format!("{:.4},{:.4}", xy.x, xy.y));
            println!(
                "  {:<12} {:>15} {:>15} {:>7.1} ({:>5.1}) {:>7.2} {:>8.2}{}",
                p.patch.name,
                fmt(p.target_xy),
                fmt(p.measured_xy),
                p.measured_y * 100.0,
                p.target_y * 100.0,
                p.delta_e,
                p.delta_e_adapted,
                if p.reproducible { "" } else { "  beyond panel" }
            );
        }
        print_insights(&accuracy::summarize(&r));
        println!();
    }
    runner.window.send(&Command::Quit);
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
fn print_ccss_ranking(session: &Session, check: &DisplayCheck) {
    let cal = session.calibration();
    let raw = [check.red, check.green, check.blue].map(|xyz| ccss_match::raw_from_xyz(cal, xyz));
    let [Some(r), Some(g), Some(b)] = raw else { return };
    let ranked = ccss_match::rank(&ccss::discover_files(), session.sensor_curves(), [r, g, b]);
    if ranked.is_empty() {
        return;
    }
    println!("== Which correction fits? (sensor fingerprint of the primaries; lower is closer) ==");
    println!("  {:>6} {:>6} {:>6} {:>6}  file — technology", "mean", "red", "green", "blue");
    for c in &ranked {
        let p = c.score.per_primary;
        println!(
            "  {:>6.1} {:>6.1} {:>6.1} {:>6.1}  {} — {}",
            c.score.mean,
            p[0],
            p[1],
            p[2],
            ccss_match::short_name(&c.path),
            c.technology
        );
    }
    println!();
}
