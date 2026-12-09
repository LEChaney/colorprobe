//! `colorprobe calibrate`: measure the display under the patch window and
//! install an MHC2 calibration profile for it (SDR with Auto Color
//! Management). The steps live in [`colorprobe::display_calibration`]; this
//! drives them with the patch window and prints the report.

use std::path::Path;

use anyhow::{Context as _, Result};

use colorprobe::color::mhc2_calibration::Targets;
use colorprobe::display_calibration::{self, Flow};
use colorprobe::gui::patch_protocol::Command;

use crate::display_test::Runner;

pub fn run(ccss: Option<&Path>, targets: Targets, skip_baseline: bool, only: Option<&str>) -> Result<()> {
    let wanted = only.map(|d| if d.starts_with(r"\\") { d.to_owned() } else { format!(r"\\.\{d}") });
    if let Some(w) = &wanted {
        // SAFETY: set before any other thread of ours reads the environment;
        // the patch window process inherits it.
        unsafe { std::env::set_var(colorprobe::gui::patch_window::DISPLAY_ENV, w) };
    }
    let mut runner = Runner::open(ccss)?;
    let display = runner.display.clone().context("could not tell which display the patch window is on")?;
    if let Some(w) = &wanted
        && !display.device_name.eq_ignore_ascii_case(w)
    {
        runner.window.send(&Command::Quit);
        anyhow::bail!("the patch window opened on {} instead of {w}; nothing was changed", display.short_name());
    }
    let (mut flow, mut batch) = Flow::start(&display, targets, skip_baseline).map_err(anyhow::Error::msg)?;
    let result = loop {
        eprintln!("\n{} ({} patches)", batch.title, batch.patches.len());
        if let Some(wait) = &batch.wait_for {
            let start = std::time::Instant::now();
            while !wait.loaded() {
                if start.elapsed() > display_calibration::PROFILE_TIMEOUT {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            if !wait.loaded() {
                eprintln!("\nWindows did not start using {} in time.", wait.name);
                flow.abort();
                println!("{}", flow.report());
                runner.window.send(&Command::Quit);
                anyhow::bail!("Windows did not load the new profile; nothing was changed");
            }
        }
        std::thread::sleep(batch.settle_first);
        let readings: Result<Vec<_>> =
            batch.patches.iter().map(|(label, color)| runner.show_and_measure(label, *color)).collect();
        let next = readings.and_then(|r| flow.advance(&r).map_err(anyhow::Error::msg));
        match next {
            Ok(Some(b)) => batch = b,
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    if let Err(e) = &result {
        eprintln!("\nCalibration failed ({e:#}); putting the previous profile back.");
        flow.abort();
    }
    println!("{}", flow.report());
    runner.window.send(&Command::Quit);
    result
}
