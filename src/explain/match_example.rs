//! A worked example of how a correction is matched to a display, for the
//! Learn tab: three made-up displays, seen by the connected colorimeter's
//! sensors (or by example sensors when none is connected).

use crate::color::calibration::sensor_response;
use crate::color::ccss_match::{SensorSplit, split, split_distance};
use crate::color::spectrum::Spectrum;
use crate::device::eeprom::SensorCurves;

/// The light of a display's red, green and blue.
pub struct ExampleDisplay {
    pub name: &'static str,
    pub primaries: [Spectrum; 3],
}

/// One correction file's score against the example display.
pub struct ExampleScore {
    pub name: &'static str,
    pub splits: [SensorSplit; 3],
    pub distances: [f64; 3],
}

impl ExampleScore {
    pub fn mean(&self) -> f64 {
        self.distances.iter().sum::<f64>() / 3.0
    }
}

/// The display being measured, then the two files it is compared with.
pub struct Example {
    pub display: ExampleDisplay,
    pub files: [ExampleDisplay; 2],
}

impl Example {
    /// Lights typical of a quantum dot display, of a file made for another
    /// one, and of a file for a PFS phosphor display.
    pub fn new() -> Example {
        let hump = |nm: f64, width: f64| light(&[(nm, width, 1.0)]);
        Example {
            display: ExampleDisplay {
                name: "Example display",
                primaries: [hump(630.0, 35.0), hump(531.0, 32.0), hump(449.0, 19.0)],
            },
            files: [
                ExampleDisplay {
                    name: "File A (quantum dot)",
                    primaries: [hump(628.5, 37.0), hump(532.0, 34.0), hump(450.0, 20.0)],
                },
                ExampleDisplay {
                    name: "File B (PFS phosphor)",
                    // PFS glows in a few thin lines. A little of the green
                    // phosphor's light leaks through the red filter.
                    primaries: [
                        light(&[(608.5, 4.0, 0.15), (613.5, 4.5, 0.42), (631.0, 5.0, 1.0), (635.0, 4.0, 0.45), (647.5, 5.0, 0.2), (596.0, 45.0, 0.035)]),
                        hump(533.0, 40.0),
                        hump(448.0, 19.0),
                    ],
                },
            ],
        }
    }

    pub fn display_splits(&self, sensors: &SensorCurves) -> [SensorSplit; 3] {
        splits(&self.display, sensors)
    }

    /// Score both files the way the app scores real ones.
    pub fn scores(&self, sensors: &SensorCurves) -> [ExampleScore; 2] {
        let display = self.display_splits(sensors);
        self.files.each_ref().map(|file| {
            let splits = splits(file, sensors);
            ExampleScore {
                name: file.name,
                splits,
                distances: std::array::from_fn(|i| split_distance(display[i], splits[i])),
            }
        })
    }
}

impl Default for Example {
    fn default() -> Self {
        Example::new()
    }
}

fn splits(display: &ExampleDisplay, sensors: &SensorCurves) -> [SensorSplit; 3] {
    display.primaries.each_ref().map(|s| split(sensor_response(sensors, s)).unwrap_or_default())
}

/// A sum of bell-shaped peaks: (center, width at half height, height).
fn light(peaks: &[(f64, f64, f64)]) -> Spectrum {
    Spectrum::from_fn(380.0, 730.0, 1.0, |nm| {
        peaks.iter().map(|(at, width, height)| height * (-4.0 * 2f64.ln() * ((nm - at) / width).powi(2)).exp()).sum()
    })
}

/// The sensor curves of one i1Display Pro type colorimeter (a Calibrite
/// Display Pro HL), to explain with when none can be read from an instrument.
/// Other units differ a little: never measure with these.
pub fn example_sensors() -> SensorCurves {
    let curve = |values: &[f64]| Spectrum::new(380.0, 5.0, values.to_vec());
    SensorCurves { red: curve(&RED), green: curve(&GREEN), blue: curve(&BLUE) }
}

/// 380 to 730 nm in 5 nm steps, relative to the highest value of the three.
const RED: [f64; 71] = [
    0.0, 0.0, 0.0, 0.0, 0.0, 0.0001, 0.0006, 0.0007, 0.0006, 0.0004,
    0.0003, 0.0002, 0.0002, 0.0004, 0.0006, 0.0012, 0.0034, 0.008, 0.0143, 0.0229,
    0.0351, 0.0518, 0.0736, 0.102, 0.1401, 0.191, 0.2591, 0.3375, 0.4073, 0.4599,
    0.5107, 0.5696, 0.6192, 0.6525, 0.6804, 0.7079, 0.7297, 0.7425, 0.7488, 0.7511,
    0.7503, 0.7465, 0.7385, 0.7222, 0.6909, 0.6418, 0.5871, 0.5329, 0.4776, 0.4191,
    0.3555, 0.2873, 0.2259, 0.18, 0.1434, 0.1109, 0.082, 0.0574, 0.0392, 0.0275,
    0.0196, 0.0139, 0.0097, 0.0067, 0.0045, 0.0031, 0.0021, 0.0015, 0.001, 0.0006,
    0.0,
];
const GREEN: [f64; 71] = [
    0.0, 0.0, 0.0, 0.0, 0.0, 0.0001, 0.0007, 0.0018, 0.0027, 0.0029,
    0.0043, 0.0085, 0.0162, 0.0269, 0.0365, 0.0441, 0.058, 0.0793, 0.0966, 0.1092,
    0.1267, 0.1551, 0.1939, 0.2412, 0.2943, 0.3536, 0.4276, 0.5108, 0.582, 0.6292,
    0.6628, 0.6904, 0.7009, 0.692, 0.6755, 0.6539, 0.6148, 0.5543, 0.4891, 0.4322,
    0.3832, 0.3388, 0.2906, 0.2357, 0.179, 0.1269, 0.089, 0.0659, 0.0499, 0.0357,
    0.0236, 0.0151, 0.009, 0.0043, 0.0015, 0.0003, 0.0, 0.0, 0.0, 0.0,
    0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0,
];
const BLUE: [f64; 71] = [
    0.0, 0.0047, 0.0123, 0.023, 0.0376, 0.0613, 0.1228, 0.2505, 0.4395, 0.6635,
    0.8453, 0.9464, 0.9899, 1.0, 0.9946, 0.977, 0.9185, 0.8105, 0.6818, 0.5512,
    0.4268, 0.3164, 0.2283, 0.1645, 0.1222, 0.0965, 0.0747, 0.0524, 0.0352, 0.026,
    0.0202, 0.0139, 0.0089, 0.0059, 0.0042, 0.003, 0.0022, 0.0015, 0.001, 0.0008,
    0.0008, 0.0007, 0.0006, 0.0006, 0.0004, 0.0001, 0.0, 0.0, 0.0, 0.0,
    0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0001, 0.0001, 0.0002,
    0.0003, 0.0004, 0.0005, 0.0004, 0.0003, 0.0002, 0.0001, 0.0001, 0.0001, 0.0,
    0.0,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_of_the_same_kind_is_closer() {
        let [a, b] = Example::new().scores(&example_sensors());
        assert!(a.mean() < b.mean(), "{} {}", a.mean(), b.mean());
    }

    #[test]
    fn each_primary_lands_mostly_on_its_own_sensor() {
        let splits = Example::new().display_splits(&example_sensors());
        println!("{splits:?} {:?}", Example::new().scores(&example_sensors()).map(|s| (s.splits, s.distances)));
        for (i, s) in splits.iter().enumerate() {
            assert!((s.iter().sum::<f64>() - 1.0).abs() < 1e-9);
            assert!(s.iter().all(|v| *v <= s[i]));
        }
    }
}
