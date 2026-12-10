//! `colorprobe calibrate`: measure the display under the patch window and
//! install an MHC2 calibration profile for it (SDR with Auto Color
//! Management). The steps live in [`colorprobe::display_calibration`]; this
//! drives them with the patch window and prints the report.

use std::path::Path;
use std::sync::mpsc::{Receiver, channel};

use anyhow::{Context as _, Result};

use colorprobe::color::mhc2_calibration::Targets;
use colorprobe::color::white_balance::WhiteBalance;
use colorprobe::display_calibration::{self, Flow, Steps};
use colorprobe::gui::patch_protocol::Command;
use colorprobe::platform;

use crate::display_test::Runner;

pub fn run(ccss: Option<&Path>, targets: Targets, steps: Steps, only: Option<&str>) -> Result<()> {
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
    let (mut flow, mut batch) = Flow::start(&display, targets, steps).map_err(anyhow::Error::msg)?;
    let mut typed: Option<Receiver<String>> = None;
    let result = loop {
        if let Some(balance) = flow.white_balance() {
            let typed = typed.get_or_insert_with(|| {
                if flow.hdr_level().is_some() {
                    eprintln!(
                        "\nIn this order:\n\
                         1. Display brightness (a laptop's usual brightness slider), until HDR shows 100%.\n\
                         2. The monitor's red, green and blue sliders, if it has them in HDR mode.\n\
                         3. SDR content brightness, in Settings > System > Display > HDR."
                    );
                } else {
                    eprintln!("\nAdjust white with the monitor's red, green and blue sliders (and set brightness).");
                }
                eprintln!(
                    "Press Enter here when you are done, or type q and Enter to cancel.\n\
                     Don't change the monitor's settings after that.\n"
                );
                typed_line()
            });
            eprintln!("{}", white_line(&flow, balance));
            match typed.try_recv() {
                Ok(line) if line.trim().eq_ignore_ascii_case("q") => break Err(anyhow::anyhow!("cancelled")),
                Ok(_) => {
                    eprintln!("Continuing with the calibration.");
                    flow.finish_white_adjustment();
                }
                Err(_) => {}
            }
        } else {
            eprintln!("\n{} ({} patches)", batch.title, batch.patches.len());
        }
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
        // SDR content brightness may have changed, and scRGB patches scale with it.
        runner.display = platform::display_named(&display.device_name).or(runner.display.take());
        let readings: Result<Vec<_>> =
            batch.patches.iter().map(|(label, color)| match flow.white_balance() {
                Some(_) => runner.show_and_measure_quietly(*color),
                None => runner.show_and_measure(label, *color),
            }).collect();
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

/// Delivers the next line the user types.
fn typed_line() -> Receiver<String> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        // At end of input (no console) nobody can type: deliver nothing.
        if std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
            let _ = tx.send(line);
        }
    });
    rx
}

/// One line of the live white readout.
fn white_line(flow: &Flow, b: &WhiteBalance) -> String {
    let xy = b.white.xy().map_or("—".into(), |xy| format!("{:.4}, {:.4}", xy.x, xy.y));
    let mut line = format!("  white {xy}  off by {:.4}  {:4.0} cd/m²   {}", b.delta_uv, b.white.y, b.summary());
    if let Some(brightness) = b.brightness_summary(flow.brightness_slider()) {
        line.push_str("; ");
        line.push_str(&brightness);
    }
    if let Some(level) = flow.hdr_level() {
        line.push_str("; ");
        line.push_str(&level.summary());
    }
    line
}
