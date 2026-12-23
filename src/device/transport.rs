//! Moving 64-byte packets to and from the instrument over USB HID.
//!
//! This is the only file that touches the operating system's USB stack.
//! Everything above it works with [`Packet`]s, so the rest of the driver can
//! be tested with a fake transport.

use std::time::Duration;

use hidapi::{HidApi, HidDevice};
use thiserror::Error;

use super::protocol::{self, Command, PACKET_LEN, Packet, ProtocolError};

/// Errors from talking to the instrument.
#[derive(Debug, Error)]
pub enum TransportError {
    #[error("USB HID error: {0}")]
    Hid(#[from] hidapi::HidError),
    #[error(
        "no i1Display Pro family colorimeter found (USB {:04x}:{:04x}). \
         Is it plugged in, and is no other calibration app holding it open?",
        protocol::USB_VENDOR_ID,
        protocol::USB_PRODUCT_ID
    )]
    NotFound,
    #[error("timed out waiting for the instrument to answer {0:?}")]
    Timeout(Command),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
}

/// Anything that can perform one request/response exchange.
///
/// The real implementation is [`HidTransport`]; tests use a scripted fake.
pub trait Transport {
    /// Send `request` and wait up to `timeout` for the reply.
    fn exchange(
        &mut self,
        command: Command,
        request: &Packet,
        timeout: Duration,
    ) -> Result<Packet, TransportError>;
}

/// The instrument, opened through `hidapi`.
pub struct HidTransport {
    device: HidDevice,
}

impl HidTransport {
    /// Open the first i1Display Pro family device found.
    pub fn open_first() -> Result<Self, TransportError> {
        let api = HidApi::new()?;
        let info = api
            .device_list()
            .find(|d| {
                d.vendor_id() == protocol::USB_VENDOR_ID
                    && d.product_id() == protocol::USB_PRODUCT_ID
            })
            .ok_or(TransportError::NotFound)?;
        let device = info.open_device(&api)?;
        Ok(Self { device })
    }
}

impl Transport for HidTransport {
    fn exchange(
        &mut self,
        command: Command,
        request: &Packet,
        timeout: Duration,
    ) -> Result<Packet, TransportError> {
        // hidapi wants the HID report id as the first byte. This device does
        // not use numbered reports, so the report id is 0 and the 64 data
        // bytes follow it.
        let mut out = [0u8; PACKET_LEN + 1];
        out[1..].copy_from_slice(request);
        let mut reply = [0u8; PACKET_LEN];
        // An answer that came after an earlier timeout must not pass for the
        // answer to this request.
        while self.device.read_timeout(&mut reply, 0)? > 0 {}
        self.device.write(&out)?;

        let millis = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
        let n = self.device.read_timeout(&mut reply, millis)?;
        if n == 0 {
            return Err(TransportError::Timeout(command));
        }
        protocol::check_response(command, &reply)?;
        Ok(reply)
    }
}
