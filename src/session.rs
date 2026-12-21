//! A measuring session: an unlocked instrument plus the calibration in use.
//!
//! This glues the [`device`](crate::device) layer (which yields sensor
//! frequencies) to the [`color`](crate::color) layer (which turns them into
//! XYZ). Both the GUI and the command line use it, so the connection and
//! unlock logic lives in exactly one place.

use std::path::Path;

use thiserror::Error;

use crate::color::calibration::{Calibration, CalibrationError, CalibrationSource};
use crate::color::ccss::{Ccss, CcssError};
use crate::color::observer::Observer;
use crate::color::xyz::Xyz;
use crate::device::argyll::{self, ArgyllError};
use crate::device::eeprom::{FactoryCurves, SensorCurves};
use crate::device::measure::{MeasureSettings, SensorReading};
use crate::device::{Colorimeter, DeviceError, Identity, unlock};

#[derive(Debug, Error)]
pub enum SessionError {
    #[error(transparent)]
    Device(#[from] DeviceError),
    #[error(transparent)]
    Calibration(#[from] CalibrationError),
    #[error(transparent)]
    Ccss(#[from] CcssError),
    #[error(
        "the instrument is locked. Unlock it once with ArgyllCMS (button \"Unlock with \
         ArgyllCMS\", or `colorprobe unlock`), or add your own key; see README.md, \"Unlocking\"."
    )]
    Locked { identity: Box<Identity> },
    #[error(transparent)]
    Argyll(#[from] ArgyllError),
}

/// How hard to try when the instrument is locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlockPolicy {
    /// Only try keys from the user's key file / environment.
    UserKeysOnly,
    /// Also run ArgyllCMS's spotread once if it is installed.
    AllowArgyll,
}

/// One reading, as sensor frequencies and as XYZ.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measurement {
    pub reading: SensorReading,
    /// XYZ in cd/m², computed with the calibration active at the time.
    /// For room light ([`Session::measure_ambient`]) it is in lux instead.
    pub xyz: Xyz,
}

/// A connected, unlocked instrument ready to measure.
pub struct Session {
    device: Colorimeter,
    identity: Identity,
    curves: SensorCurves,
    observer: Observer,
    calibration: Calibration,
    /// For readings through the diffuser. Its XYZ is in lux.
    ambient_calibration: Calibration,
}

impl Session {
    /// Open the instrument, unlock it, and read its calibration data.
    pub fn connect(policy: UnlockPolicy) -> Result<Session, SessionError> {
        let mut device = Colorimeter::open()?;
        if device.is_locked()? {
            let keys = unlock::load_user_keys();
            if !keys.is_empty() {
                // Ignore failure here: we may still succeed via ArgyllCMS.
                let _ = device.unlock(&keys);
            }
        }
        if device.is_locked()? && policy == UnlockPolicy::AllowArgyll
            && let Some(spotread) = argyll::find_spotread() {
                drop(device); // spotread needs the device to itself
                argyll::unlock_with_spotread(&spotread)?;
                device = Colorimeter::open()?;
            }
        if device.is_locked()? {
            return Err(SessionError::Locked {
                identity: Box::new(device.identity()?),
            });
        }

        let identity = device.identity()?;
        let FactoryCurves { sensors: curves, diffuser } = device.factory_curves()?;
        let observer = Observer::cie1931();
        let calibration = Calibration::generic(&curves, &observer)?;
        // Room light can have any spectrum, so it gets a generic matrix too,
        // for the sensors as they see the world through the diffuser.
        let ambient_calibration = Calibration::generic(&curves.behind(&diffuser), &observer)?;
        Ok(Session {
            device,
            identity,
            curves,
            observer,
            calibration,
            ambient_calibration,
        })
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The color matching functions readings are given for.
    pub fn observer(&self) -> &Observer {
        &self.observer
    }

    pub fn sensor_curves(&self) -> &SensorCurves {
        &self.curves
    }

    pub fn calibration(&self) -> &Calibration {
        &self.calibration
    }

    /// Switch to the generic (no display information) calibration.
    pub fn use_generic(&mut self) -> Result<(), SessionError> {
        self.calibration = Calibration::generic(&self.curves, &self.observer)?;
        Ok(())
    }

    /// Switch to a calibration tuned to the display spectra in a CCSS file.
    pub fn use_ccss(&mut self, path: &Path) -> Result<(), SessionError> {
        let ccss = Ccss::load(path)?;
        let source = CalibrationSource::Ccss {
            display: ccss.display().to_owned(),
            technology: ccss.technology().to_owned(),
        };
        self.calibration = Calibration::from_spectra(&self.curves, &self.observer, &ccss.spectra, source)?;
        Ok(())
    }

    /// Measure the light falling on the diffuser. Y is the illuminance in lux.
    /// The display's spectral correction plays no part.
    pub fn measure_ambient(&mut self, settings: &MeasureSettings) -> Result<Measurement, SessionError> {
        let reading = self.device.measure_ambient(settings)?;
        Ok(Measurement {
            reading,
            xyz: self.ambient_calibration.to_xyz(reading.hz),
        })
    }

    /// Take one reading of a display.
    pub fn measure(&mut self, settings: &MeasureSettings) -> Result<Measurement, SessionError> {
        let reading = self.device.measure(settings)?;
        Ok(Measurement {
            reading,
            xyz: self.calibration.to_xyz(reading.hz),
        })
    }
}
