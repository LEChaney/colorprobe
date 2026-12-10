//! Decoding the calibration data stored inside the instrument.
//!
//! The i1Display Pro does **not** store a fixed "sensor to XYZ" matrix that
//! software simply applies. Instead the factory measures, for every single
//! unit, how strongly each of its three sensors responds to light at every
//! wavelength from 380 nm to 730 nm, and writes those three *spectral
//! sensitivity curves* into an external EEPROM.
//!
//! Software then computes the matrix itself (see
//! [`crate::color::calibration`]), choosing the matrix that works best for
//! the kind of display being measured. This is exactly why calibration apps
//! ask you to pick a "spectral correction" (CCSS) for your display.
//!
//! Layout (from ArgyllCMS `spectro/i1d3.c`):
//!
//! | where           | what                                                   |
//! |-----------------|--------------------------------------------------------|
//! | internal `0x10` | serial number, 20 bytes ASCII                          |
//! | internal `0x2C` | hardware version, 10 bytes ASCII                       |
//! | external `0x02` | 16-bit checksum (little endian)                        |
//! | external `0x26` | red sensor curve, 351 × f32 LE, 380..=730 nm, 1 nm step |
//! | external `0x5A2`| green sensor curve                                     |
//! | external `0xB1E`| blue sensor curve                                      |
//! | external `0x10BC`| how much light the ambient diffuser passes, same format |

use thiserror::Error;

use crate::color::spectrum::Spectrum;

/// Size of the internal EEPROM in bytes.
pub const INTERNAL_SIZE: usize = 256;
/// Size of the external EEPROM in bytes.
pub const EXTERNAL_SIZE: usize = 8192;

/// How many bytes of external EEPROM we need for the sensor curves.
pub const EXTERNAL_USED: usize = 0x179A;

const SERIAL_OFFSET: usize = 0x10;
const SERIAL_LEN: usize = 20;
const HW_VERSION_OFFSET: usize = 0x2C;
const HW_VERSION_LEN: usize = 10;

const CHECKSUM_OFFSET: usize = 2;
const SENSOR_CURVE_OFFSETS: [usize; 3] = [0x26, 0x5A2, 0xB1E];
const DIFFUSER_CURVE_OFFSET: usize = 0x10BC;
const CURVE_POINTS: usize = 351;
const CURVE_START_NM: f64 = 380.0;
const CURVE_STEP_NM: f64 = 1.0;

/// The checksum covers bytes 4..`CHECKSUM_END`. Some early units used a
/// shorter range, which ArgyllCMS also accepts.
const CHECKSUM_END: usize = 0x179A;
const CHECKSUM_END_ALT: usize = 0x178E;

#[derive(Debug, Error, PartialEq)]
pub enum EepromError {
    #[error("EEPROM image too short: {got} bytes, need {need}")]
    TooShort { got: usize, need: usize },
    #[error("calibration checksum mismatch (stored 0x{stored:04x}, computed 0x{computed:04x})")]
    BadChecksum { stored: u16, computed: u16 },
}

/// Identity fields from the internal EEPROM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalInfo {
    pub serial: String,
    pub hardware_version: String,
}

/// Decode the internal EEPROM.
pub fn parse_internal(data: &[u8]) -> Result<InternalInfo, EepromError> {
    let need = HW_VERSION_OFFSET + HW_VERSION_LEN;
    if data.len() < need {
        return Err(EepromError::TooShort {
            got: data.len(),
            need,
        });
    }
    Ok(InternalInfo {
        serial: ascii_field(&data[SERIAL_OFFSET..SERIAL_OFFSET + SERIAL_LEN]),
        hardware_version: ascii_field(&data[HW_VERSION_OFFSET..HW_VERSION_OFFSET + HW_VERSION_LEN]),
    })
}

fn ascii_field(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
}

/// The three sensor spectral sensitivity curves of this particular unit.
///
/// Units: sensor output frequency (Hz) per unit of spectral radiance
/// (mW/(sr·m²·nm)) — i.e. how many Hz the sensor ticks per "amount" of light
/// at each wavelength.
#[derive(Debug, Clone, PartialEq)]
pub struct SensorCurves {
    pub red: Spectrum,
    pub green: Spectrum,
    pub blue: Spectrum,
}

impl SensorCurves {
    /// The three curves in channel order.
    pub fn as_array(&self) -> [&Spectrum; 3] {
        [&self.red, &self.green, &self.blue]
    }

    /// The curves of these sensors with a filter in front of them.
    pub fn behind(&self, filter: &Spectrum) -> SensorCurves {
        let filtered = |sensor: &Spectrum| {
            let values = (0..sensor.values().len())
                .map(|i| sensor.values()[i] * filter.value_at(sensor.wavelength(i)))
                .collect();
            Spectrum::new(sensor.start_nm(), sensor.step_nm(), values)
        };
        SensorCurves {
            red: filtered(&self.red),
            green: filtered(&self.green),
            blue: filtered(&self.blue),
        }
    }
}

/// Everything the factory measured about this unit's optics.
#[derive(Debug, Clone, PartialEq)]
pub struct FactoryCurves {
    pub sensors: SensorCurves,
    /// How the ambient diffuser changes each wavelength. Its scale also turns
    /// "light arriving from one direction" (cd/m²) into "light falling on the
    /// diffuser from everywhere" (lux).
    pub diffuser: Spectrum,
}

/// Sum of bytes `4..end`, truncated to 16 bits.
fn checksum(data: &[u8], end: usize) -> u16 {
    data[4..end]
        .iter()
        .fold(0u16, |acc, &b| acc.wrapping_add(u16::from(b)))
}

/// Decode the factory curves from the external EEPROM, verifying its checksum.
pub fn parse_factory_curves(data: &[u8]) -> Result<FactoryCurves, EepromError> {
    if data.len() < EXTERNAL_USED {
        return Err(EepromError::TooShort {
            got: data.len(),
            need: EXTERNAL_USED,
        });
    }
    let stored = u16::from_le_bytes([data[CHECKSUM_OFFSET], data[CHECKSUM_OFFSET + 1]]);
    let computed = checksum(data, CHECKSUM_END);
    if stored != computed && stored != checksum(data, CHECKSUM_END_ALT) {
        return Err(EepromError::BadChecksum { stored, computed });
    }

    let curve = |offset: usize| {
        let values = (0..CURVE_POINTS)
            .map(|i| {
                let at = offset + 4 * i;
                f64::from(f32::from_le_bytes(data[at..at + 4].try_into().expect("4 bytes")))
            })
            .collect();
        Spectrum::new(CURVE_START_NM, CURVE_STEP_NM, values)
    };
    // Stored as Hz per W/nm; ArgyllCMS divides by 1000 to get Hz per mW/nm,
    // which keeps the resulting matrix in cd/m².
    let [red, green, blue] = SENSOR_CURVE_OFFSETS.map(|offset| curve(offset).scaled(1.0 / 1000.0));
    Ok(FactoryCurves {
        sensors: SensorCurves { red, green, blue },
        diffuser: curve(DIFFUSER_CURVE_OFFSET),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_external() -> Vec<u8> {
        let mut data = vec![0u8; EXTERNAL_SIZE];
        for (ch, &offset) in SENSOR_CURVE_OFFSETS.iter().enumerate() {
            for i in 0..CURVE_POINTS {
                let v = (ch as f32 + 1.0) * 1000.0;
                data[offset + 4 * i..offset + 4 * i + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        for i in 0..CURVE_POINTS {
            let at = DIFFUSER_CURVE_OFFSET + 4 * i;
            data[at..at + 4].copy_from_slice(&0.25f32.to_le_bytes());
        }
        let sum = checksum(&data, CHECKSUM_END);
        data[2..4].copy_from_slice(&sum.to_le_bytes());
        data
    }

    #[test]
    fn decodes_curves() {
        let FactoryCurves { sensors: curves, diffuser } = parse_factory_curves(&fake_external()).unwrap();
        assert_eq!(curves.red.values().len(), 351);
        assert!((curves.green.value_at(500.0) - 2.0).abs() < 1e-9);
        assert!((curves.blue.value_at(730.0) - 3.0).abs() < 1e-9);
        assert!((diffuser.value_at(550.0) - 0.25).abs() < 1e-9);
        assert!((curves.behind(&diffuser).green.value_at(500.0) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut data = fake_external();
        data[0x30] ^= 0xff;
        assert!(matches!(
            parse_factory_curves(&data),
            Err(EepromError::BadChecksum { .. })
        ));
    }

    #[test]
    fn decodes_serial() {
        let mut data = vec![0u8; INTERNAL_SIZE];
        data[0x10..0x10 + 6].copy_from_slice(b"I1-11.");
        data[0x2C..0x2C + 4].copy_from_slice(b"B-02");
        let info = parse_internal(&data).unwrap();
        assert_eq!(info.serial, "I1-11.");
        assert_eq!(info.hardware_version, "B-02");
    }
}
