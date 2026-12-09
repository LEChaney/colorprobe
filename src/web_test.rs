//! `colorprobe web-probe`: serve the patch page and measure whatever device
//! opens it (phone, tablet, handheld, another computer).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

use colorprobe::device::measure::MeasureSettings;
use colorprobe::session::{Session, UnlockPolicy};
use colorprobe::web_probe::suite::{self, Suite};
use colorprobe::web_probe::{WebPatch, WebProbe};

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
    println!("\n{}", suite::client_report(&client));
    eprintln!("Starting in 5 seconds: place the colorimeter on the middle of the device's screen.");
    std::thread::sleep(Duration::from_secs(5));

    let settings = MeasureSettings::default();
    for s in suites {
        eprintln!("\n{}:", s.name());
        let mut readings = Vec::new();
        for patch in s.patches() {
            server.show(&patch, area, Duration::from_secs(30)).map_err(anyhow::Error::msg)?;
            std::thread::sleep(Duration::from_millis(settle_ms));
            let xyz = session.measure(&settings)?.xyz;
            eprintln!("  {:<44} {:9.3} cd/m²  xy {}", patch.label(), xyz.y, suite::fmt_xy(xyz.xy()));
            readings.push(xyz);
        }
        println!("{}", s.report(&readings));
    }
    server.show(&WebPatch::Css("#000".into()), 1.0, Duration::from_secs(5)).ok();
    Ok(())
}
