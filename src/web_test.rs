//! `colorprobe web-probe`: serve the patch page and measure whatever device
//! opens it (phone, tablet, handheld, another computer).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

use colorprobe::device::measure::MeasureSettings;
use colorprobe::session::{Session, UnlockPolicy};
use colorprobe::web_probe::suite::{self, Suite};
use colorprobe::web_probe::{WebPatch, WebProbe};

pub fn run(ccss: Option<&Path>, bind: &str, port: u16, suites: &[Suite], areas: &[f64], settle_ms: u64) -> Result<()> {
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
    println!("\n{}", suite::client_report(&client));
    match &session.calibration().source {
        colorprobe::color::calibration::CalibrationSource::Generic => eprintln!(
            "\nWARNING: no spectral correction (--ccss). Readings use the sensor's generic calibration, \
             which can be off by 0.01 or more in xy on wide-gamut and OLED screens."
        ),
        colorprobe::color::calibration::CalibrationSource::Ccss { display, technology } => {
            println!("Spectral correction: {technology} — {display}")
        }
    }
    let smallest = areas.iter().copied().fold(1.0, f64::min);
    server.set(&WebPatch::Target, smallest);
    eprintln!("Center the colorimeter on the crosshair shown on the device, then press Enter.");
    let _ = std::io::stdin().read_line(&mut String::new());

    let settings = MeasureSettings::default();
    for s in suites {
        let mut per_area = Vec::new();
        for &area in areas {
            eprintln!("\n{} ({:.0}% of the screen):", s.name(), area * 100.0);
            let mut readings = Vec::new();
            for patch in s.patches() {
                server.show(&patch, area, Duration::from_secs(30)).map_err(anyhow::Error::msg)?;
                std::thread::sleep(Duration::from_millis(settle_ms));
                let xyz = session.measure(&settings)?.xyz;
                eprintln!("  {:<44} {:9.3} cd/m²  xy {}", patch.label(), xyz.y, suite::fmt_xy(xyz.xy()));
                readings.push(xyz);
            }
            println!("Patch size: {:.0}% of the screen\n{}", area * 100.0, s.report(&readings));
            per_area.push((area, readings));
        }
        if let [(small_area, small), (_, full)] = &per_area[..] {
            println!("{}", suite::size_comparison(*s, *small_area, small, full));
        }
    }
    server.show(&WebPatch::Css("#000".into()), 1.0, Duration::from_secs(5)).ok();
    Ok(())
}
