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
/// Status code the device returns when a period measurement took too long
/// (about 11 s). One channel that sees no light is enough: then the others'
/// results are lost too.
const STATUS_TOO_LONG: u8 = 0x83;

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

    /// Period measurement. `None` if any channel was too dark to finish.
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
                status: STATUS_TOO_LONG,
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
        let counts = self.measure_frequency(settings.integration)?;
        let frequency = |count: u32, time: Duration| {
            (measure::frequency_mode_hz(count, time.as_secs_f64()), ChannelMethod::Frequency { edges: count })
        };
        let mut channels = counts.map(|c| frequency(c, settings.integration));

        if settings.adaptive {
            // A few edges say little about how dark a channel is. Count those
            // channels again for longer, which also tells which of them see
            // light at all.
            let mut dark = [false; 3];
            let mut unclear = counts.map(|c| c < measure::FEW_EDGES);
            for time in [settings.max_dark_time / 3, settings.max_dark_time] {
                if !unclear.contains(&true) {
                    break;
                }
                let longer = self.measure_frequency(time)?;
                for i in (0..3).filter(|&i| unclear[i]) {
                    channels[i] = frequency(measure::without_stray_edge(longer[i]), time);
                    dark[i] = longer[i] < measure::MIN_TIMED_EDGES;
                }
                unclear = dark;
            }
            // Time the edges of every channel that sees light, but not enough
            // for an exact count. Dark channels must stay out of this: one
            // that never finishes spoils the others' results.
            let timed: [bool; 3] = std::array::from_fn(|i| counts[i] < measure::EXACT_EDGES && !dark[i]);
            if timed.contains(&true) {
                let edges: [u16; 3] = std::array::from_fn(|i| {
                    let time = match counts[i] {
                        c if c < measure::VERY_DIM_EDGES => settings.max_dark_time,
                        c if c < measure::DIM_EDGES => settings.max_dark_time / 3,
                        _ => settings.integration,
                    };
                    measure::edges_for_target(channels[i].0, time.as_secs_f64())
                });
                let mask = (0..3).filter(|&i| timed[i]).fold(0u8, |m, i| m | (1 << i));
                // Allow for our estimate being low by a generous margin.
                if let Some(ticks) = self.measure_period(edges, mask, settings.max_dark_time * 4)? {
                    for i in (0..3).filter(|&i| timed[i] && ticks[i] > 0) {
                        let method = ChannelMethod::Period { edges: edges[i], ticks: ticks[i] };
                        channels[i] = (measure::period_mode_hz(edges[i], ticks[i]), method);
                    }
                }
            }
        }

        // Was the light the same before, during and after?
        let after = self.measure_frequency(settings.integration)?;
        let time = settings.integration.as_secs_f64();
        let steady = (0..3).all(|i| [counts[i], after[i]].iter().all(|&c| measure::count_agrees(c, time, channels[i].0)));

        let hz = channels.map(|c| c.0);
        let methods = channels.map(|c| c.1);
        let saturated = hz.iter().any(|&f| f > measure::SATURATION_HZ);
        Ok(SensorReading {
            hz,
            methods,
            saturated,
            steady,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::CLOCK_HZ;

    /// An instrument whose sensors see steady light: it answers as the real
    /// one does, including giving up when a channel is too dark.
    struct FakeInstrument {
        hz: [f64; 3],
        /// From this command on, the light is ten times dimmer.
        dims_at: u32,
    }

    impl Transport for FakeInstrument {
        fn exchange(&mut self, command: Command, request: &Packet, _: Duration) -> Result<Packet, TransportError> {
            if self.dims_at == 0 {
                self.hz = self.hz.map(|f| f / 10.0);
            }
            self.dims_at = self.dims_at.wrapping_sub(1);
            let mut reply = [0u8; protocol::PACKET_LEN];
            reply[1] = command.major();
            let values: [u32; 3] = match command {
                Command::MeasureFrequency => {
                    let ticks = u32::from_le_bytes(request[1..5].try_into().unwrap());
                    self.hz.map(|f| (2.0 * f * f64::from(ticks) / CLOCK_HZ) as u32)
                }
                Command::MeasurePeriod => {
                    let mut ticks = [0; 3];
                    for i in (0..3).filter(|i| request[7] & (1 << i) != 0) {
                        let edges = u16::from_le_bytes(request[1 + 2 * i..3 + 2 * i].try_into().unwrap());
                        let time = f64::from(edges) / (2.0 * self.hz[i]);
                        if time > 11.0 {
                            let status = STATUS_TOO_LONG;
                            return Err(protocol::ProtocolError::DeviceStatus { command, status }.into());
                        }
                        ticks[i] = (time * CLOCK_HZ).round() as u32;
                    }
                    ticks
                }
                other => panic!("unexpected {other:?}"),
            };
            for (i, v) in values.iter().enumerate() {
                reply[2 + 4 * i..6 + 4 * i].copy_from_slice(&v.to_le_bytes());
            }
            Ok(reply)
        }
    }

    fn read_dimming(hz: [f64; 3], dims_at: u32) -> SensorReading {
        let instrument = FakeInstrument { hz, dims_at };
        Colorimeter::with_transport(instrument).read_sensors(&MeasureSettings::default()).unwrap()
    }

    fn read(hz: [f64; 3]) -> [f64; 3] {
        let reading = read_dimming(hz, u32::MAX);
        assert!(reading.steady, "{hz:?}");
        reading.hz
    }

    #[test]
    fn a_change_of_light_during_the_reading_is_noticed() {
        // Count, time the edges, count again: the light changes before the second or third.
        for dims_at in [1, 2] {
            assert!(!read_dimming([500.0, 400.0, 400.0], dims_at).steady);
        }
    }

    #[test]
    fn readings_are_exact_at_every_brightness() {
        for hz in [[1.7, 1.3, 1.4], [18.7, 14.5, 14.7], [306.2, 336.4, 1083.7], [1871.3, 1449.2, 1471.1], [30_000.0, 9.3, 2.1]] {
            for (got, want) in read(hz).iter().zip(hz) {
                assert!((got / want - 1.0).abs() < 1e-3, "{hz:?}: {got} instead of {want}");
            }
        }
    }

    #[test]
    fn a_dark_channel_does_not_spoil_the_others() {
        let got = read([51.3, 7.7, 0.0]);
        assert!((got[0] / 51.3 - 1.0).abs() < 1e-3 && (got[1] / 7.7 - 1.0).abs() < 1e-3, "{got:?}");
        assert_eq!(got[2], 0.0);
        assert_eq!(read([0.0; 3]), [0.0; 3]);
    }
}
