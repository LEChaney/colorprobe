use anyhow::Result;
use colorprobe::device::{Colorimeter, measure::MeasureSettings};

fn main() -> Result<()> {
    let mut dev = Colorimeter::open()?;
    println!("locked: {}", dev.is_locked()?);
    println!("{:#?}", dev.identity()?);
    let curves = dev.sensor_curves()?;
    for c in curves.as_array() {
        println!("peak {} nm, max {:.3}", c.peak_nm(), c.values().iter().cloned().fold(0.0, f64::max));
    }
    for _ in 0..3 {
        println!("{:?}", dev.measure(&MeasureSettings::default())?);
    }
    Ok(())
}
