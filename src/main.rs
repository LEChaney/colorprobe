//! Command line entry point. With no arguments, opens the GUI.

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use clap::{Parser, Subcommand};

use colorprobe::device::measure::MeasureSettings;
use colorprobe::explain::reading::{self, Requested};
use colorprobe::explain::topics;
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
    /// Print an explanation topic (omit the topic to list them).
    Explain { topic: Option<String> },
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
        Command::Explain { topic } => explain(topic),
    }
}

fn info() -> Result<()> {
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
        for insight in reading::explain(&ctx, m.xyz, rgb.map(|rgb| Requested { rgb }), None) {
            println!("  {}: {}", insight.heading, insight.text);
        }
        println!();
    }
    Ok(())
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
