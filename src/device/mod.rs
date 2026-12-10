//! Driver for the i1Display Pro family of colorimeters
//! (X-Rite i1Display Pro / Plus, Calibrite ColorChecker Display Pro / Plus / HL).
//!
//! Layers, from the bottom up:
//!
//! * [`protocol`] — byte layout of requests and replies (pure, tested).
//! * [`transport`] — sends packets over USB HID.
//! * [`unlock`] — the challenge/response handshake that enables measuring.
//! * [`eeprom`] — decodes the per-unit calibration stored in the instrument.
//! * [`measure`] — strategy for turning sensor ticks into frequencies.
//! * [`Colorimeter`] (this file) — the friendly API the rest of the app uses.
//!
//! The colorimeter itself knows nothing about XYZ. It reports three sensor
//! frequencies; converting those to color is the job of
//! [`crate::color::calibration`].

pub mod argyll;
pub mod eeprom;
pub mod measure;
pub mod protocol;
pub mod transport;
pub mod unlock;

use std::time::Duration;

use thiserror::Error;

use eeprom::{EepromError, InternalInfo, FactoryCurves};
use measure::{ChannelMethod, MeasureSettings, SensorReading};
use protocol::{Command, Diffuser, Packet};
use transport::{HidTransport, Transport, TransportError};
use unlock::UnlockKey;

/// Normal timeout for quick commands.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
/// Status code the device returns when a period measurement saw no edges.
const STATUS_NO_EDGES: u8 = 0x83;

#[derive(Debug, Error)]
pub enum DeviceError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Eeprom(#[from] EepromError),
    #[error(
        "the instrument is locked and none of the {tried} unlock key(s) worked. \
         See README.md, section \"Unlocking\"."
    )]
    Locked { tried: usize },
    #[error("the diffuser arm is over the sensor; swing it away to measure a display")]
    DiffuserInAmbient,
    #[error("the white diffuser dome is not over the sensor; swing its arm over the lens to measure room light")]
    DiffuserNotInAmbient,
}

/// Static facts about the connected instrument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub product_name: String,
    pub product_type: u16,
    pub firmware_version: String,
    pub firmware_date: String,
    /// Serial number and hardware version live in EEPROM, which can only be
    /// read once the instrument is unlocked.
    pub serial: Option<String>,
    pub hardware_version: Option<String>,
}

/// A connected colorimeter.
pub struct Colorimeter<T: Transport = HidTransport> {
    transport: T,
}

impl Colorimeter<HidTransport> {
    /// Open the first instrument found on USB.
    pub fn open() -> Result<Self, DeviceError> {
        Ok(Self::with_transport(HidTransport::open_first()?))
    }
}

impl<T: Transport> Colorimeter<T> {
    /// Wrap an already-open transport (used by tests with a fake device).
    pub fn with_transport(transport: T) -> Self {
        Self { transport }
    }

    fn send(&mut self, command: Command, request: &Packet) -> Result<Packet, DeviceError> {
        Ok(self.transport.exchange(command, request, COMMAND_TIMEOUT)?)
    }

    fn simple(&mut self, command: Command) -> Result<Packet, DeviceError> {
        self.send(command, &command.new_request())
    }

    // ----- identity ------------------------------------------------------

    /// Read product name and firmware, plus the serial number if unlocked.
    pub fn identity(&mut self) -> Result<Identity, DeviceError> {
        let product_name = protocol::parse_string(&self.simple(Command::ProductName)?, 2);
        let product_type = protocol::parse_product_type(&self.simple(Command::ProductType)?);
        let firmware_version = protocol::parse_string(&self.simple(Command::FirmwareVersion)?, 2);
        let firmware_date = protocol::parse_string(&self.simple(Command::FirmwareDate)?, 2);
        let (serial, hardware_version) = if self.is_locked()? {
            (None, None)
        } else {
            let InternalInfo {
                serial,
                hardware_version,
            } = eeprom::parse_internal(&self.read_internal_eeprom()?)?;
            (Some(serial), Some(hardware_version))
        };
        Ok(Identity {
            product_name,
            product_type,
            firmware_version,
            firmware_date,
            serial,
            hardware_version,
        })
    }

    /// Whether the instrument still needs unlocking.
    pub fn is_locked(&mut self) -> Result<bool, DeviceError> {
        Ok(protocol::parse_locked(&self.simple(Command::LockStatus)?))
    }

    /// Unlock with the first key that works. Does nothing if already unlocked.
    pub fn unlock(&mut self, keys: &[UnlockKey]) -> Result<(), DeviceError> {
        if !self.is_locked()? {
            return Ok(());
        }
        for &key in keys {
            let challenge = self.simple(Command::LockChallenge)?;
            let response = unlock::unlock_response(key, &challenge);
            let reply = self.send(Command::LockResponse, &response)?;
            if reply[2] == unlock::UNLOCK_OK && !self.is_locked()? {
                return Ok(());
            }
        }
        Err(DeviceError::Locked { tried: keys.len() })
    }

    /// Which way the diffuser arm points.
    pub fn diffuser(&mut self) -> Result<Diffuser, DeviceError> {
        Ok(protocol::parse_diffuser(&self.simple(Command::DiffuserPosition)?))
    }

    // ----- EEPROM --------------------------------------------------------

    /// Read the whole 256-byte internal EEPROM.
    pub fn read_internal_eeprom(&mut self) -> Result<Vec<u8>, DeviceError> {
        let mut data = Vec::with_capacity(eeprom::INTERNAL_SIZE);
        while data.len() < eeprom::INTERNAL_SIZE {
            let len = protocol::INTERNAL_EEPROM_CHUNK.min(eeprom::INTERNAL_SIZE - data.len());
            let request = protocol::internal_eeprom_request(data.len() as u8, len as u8);
            let reply = self.send(Command::ReadInternalEeprom, &request)?;
            data.extend_from_slice(protocol::internal_eeprom_payload(&reply, len));
        }
        Ok(data)
    }

    /// Read the first `len` bytes of the external EEPROM.
    pub fn read_external_eeprom(&mut self, len: usize) -> Result<Vec<u8>, DeviceError> {
        let len = len.min(eeprom::EXTERNAL_SIZE);
        let mut data = Vec::with_capacity(len);
        while data.len() < len {
            let chunk = protocol::EXTERNAL_EEPROM_CHUNK.min(len - data.len());
            let request = protocol::external_eeprom_request(data.len() as u16, chunk as u8);
            let reply = self.send(Command::ReadExternalEeprom, &request)?;
            data.extend_from_slice(protocol::external_eeprom_payload(&reply, chunk));
        }
        Ok(data)
    }

    /// Read and decode this unit's factory-measured sensor and diffuser curves.
    pub fn factory_curves(&mut self) -> Result<FactoryCurves, DeviceError> {
        let data = self.read_external_eeprom(eeprom::EXTERNAL_USED)?;
        Ok(eeprom::parse_factory_curves(&data)?)
    }

    // ----- measuring -----------------------------------------------------

    fn measure_frequency(&mut self, integration: Duration) -> Result<protocol::RawTriple, DeviceError> {
        let request = protocol::frequency_request(measure::duration_to_ticks(integration));
        let timeout = integration + COMMAND_TIMEOUT;
        let reply = self
            .transport
            .exchange(Command::MeasureFrequency, &request, timeout)?;
        Ok(protocol::parse_measurement(&reply))
    }

    /// Period measurement. Returns `None` for channels that saw no edges at all.
    fn measure_period(
        &mut self,
        edges: [u16; 3],
        mask: u8,
        timeout: Duration,
    ) -> Result<Option<protocol::RawTriple>, DeviceError> {
        let request = protocol::period_request(edges, mask);
        match self
            .transport
            .exchange(Command::MeasurePeriod, &request, timeout + COMMAND_TIMEOUT)
        {
            Ok(reply) => Ok(Some(protocol::parse_measurement(&reply))),
            Err(TransportError::Protocol(protocol::ProtocolError::DeviceStatus {
                status: STATUS_NO_EDGES,
                ..
            })) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Take one raw reading of a display, with the diffuser out of the way.
    pub fn measure(&mut self, settings: &MeasureSettings) -> Result<SensorReading, DeviceError> {
        if self.diffuser()? == Diffuser::Ambient {
            return Err(DeviceError::DiffuserInAmbient);
        }
        self.read_sensors(settings)
    }

    /// Take one raw reading of the room's light, through the diffuser.
    pub fn measure_ambient(&mut self, settings: &MeasureSettings) -> Result<SensorReading, DeviceError> {
        if self.diffuser()? != Diffuser::Ambient {
            return Err(DeviceError::DiffuserNotInAmbient);
        }
        self.read_sensors(settings)
    }

    fn read_sensors(&mut self, settings: &MeasureSettings) -> Result<SensorReading, DeviceError> {
        let t = settings.integration.as_secs_f64();
        let counts = self.measure_frequency(settings.integration)?;
        let mut hz = counts.map(|c| measure::frequency_mode_hz(c, t));
        let mut methods = counts.map(|edges| ChannelMethod::Frequency { edges });

        let dim = measure::dim_channels(counts);
        if settings.adaptive && dim.iter().any(|&d| d) {
            // Aim each dim channel at about max_dark_time, but never ask for
            // fewer than 2 edges. A channel with zero edges is treated as
            // ~1 Hz so the request stays bounded.
            let target = settings.max_dark_time.as_secs_f64();
            let edges: [u16; 3] =
                std::array::from_fn(|i| measure::edges_for_target(hz[i].max(1.0), target));
            let mask = (0..3).filter(|&i| dim[i]).fold(0u8, |m, i| m | (1 << i));
            // Allow for our estimate being low by a generous margin.
            let timeout = settings.max_dark_time * 4;
            if let Some(ticks) = self.measure_period(edges, mask, timeout)? {
                for i in (0..3).filter(|&i| dim[i]) {
                    if ticks[i] > 0 {
                        hz[i] = measure::period_mode_hz(edges[i], ticks[i]);
                        methods[i] = ChannelMethod::Period {
                            edges: edges[i],
                            ticks: ticks[i],
                        };
                    }
                }
            }
        }

        let saturated = hz.iter().any(|&f| f > measure::SATURATION_HZ);
        Ok(SensorReading {
            hz,
            methods,
            saturated,
        })
    }
}
