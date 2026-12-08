use anyhow::Result;
use colorprobe::color::{calibration::Calibration, observer::Observer};
use colorprobe::device::{Colorimeter, measure::MeasureSettings};

fn main() -> Result<()> {
    let mut dev = Colorimeter::open()?;
    let obs = Observer::cie1931();
    let cal = Calibration::generic(&dev.sensor_curves()?, &obs)?;
    println!("{:?}", cal.matrix);
    for _ in 0..2 {
        let r = dev.measure(&MeasureSettings::default())?;
        let xyz = cal.to_xyz(r.hz);
        println!("XYZ {:.4} {:.4} {:.4}  xy {:?}", xyz.x, xyz.y, xyz.z, xyz.xy());
    }
    Ok(())
}
