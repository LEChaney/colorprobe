//! The i1Display Pro ("i1d3") USB HID wire protocol.
//!
//! Everything in this file is *pure*: it only builds request packets and
//! parses response packets. No USB access happens here, which keeps the
//! byte-level details easy to read and easy to unit test.
//!
//! # How the protocol works
//!
//! The instrument presents itself as a USB HID device (vendor `0x0765`,
//! product `0x5020`). Every exchange is one 64-byte request followed by one
//! 64-byte response.
//!
//! * Request byte 0 is the "major" command code. If it is `0x00`, byte 1 is a
//!   "minor" code, so the full command is 16 bits (e.g. `0x0010` = product name).
//! * Response byte 0 is a status code (`0` = OK) and byte 1 echoes the major
//!   code. The payload position depends on the command.
//!
//! # Sources
//!
//! Nothing here comes from a vendor specification (there is none public).
//! The layout was reverse engineered by Graeme Gill for ArgyllCMS
//! (`spectro/i1d3.c`, GPL-2.0-or-later) and documented independently in the
//! Wireshark `packet-usb-i1d3.c` dissector by Etienne Dechamps.

use std::fmt;

/// Every HID report exchanged with the instrument is exactly this long.
pub const PACKET_LEN: usize = 64;

/// The instrument's internal timer runs at 12 MHz. Integration times and
/// period measurements are expressed in ticks of this clock.
pub const CLOCK_HZ: f64 = 12.0e6;

/// USB vendor id shared by X-Rite / Calibrite i1Display Pro family devices.
pub const USB_VENDOR_ID: u16 = 0x0765;
/// USB product id shared by the whole i1Display Pro family, including
/// Calibrite ColorChecker Display (Pro / Plus / HL) variants.
pub const USB_PRODUCT_ID: u16 = 0x5020;

/// One 64-byte HID report.
pub type Packet = [u8; PACKET_LEN];

/// The commands this application uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Product name, firmware version and date as one string.
    GetInfo,
    /// Instrument status word.
    Status,
    /// Product name string, e.g. `"i1Display3 "`.
    ProductName,
    /// Product type number (`0x0001` DisplayPro, `0x0002` ColorMunki Display).
    ProductType,
    /// Firmware version string.
    FirmwareVersion,
    /// Firmware date string.
    FirmwareDate,
    /// Whether the instrument is locked (needs the unlock handshake).
    LockStatus,
    /// Count sensor edges for a fixed time ("frequency" measurement).
    MeasureFrequency,
    /// Time a fixed number of sensor edges ("period" measurement).
    MeasurePeriod,
    /// Read the small internal EEPROM (serial number, black level).
    ReadInternalEeprom,
    /// Read the 8 KiB external EEPROM (sensor spectral sensitivities).
    ReadExternalEeprom,
    /// Control the white status LED.
    SetLed,
    /// Which way the diffuser arm points (display or ambient).
    DiffuserPosition,
    /// Ask for an unlock challenge.
    LockChallenge,
    /// Send the unlock response.
    LockResponse,
}

impl Command {
    /// The 16-bit command code. The high byte is the "major" code.
    pub const fn code(self) -> u16 {
        match self {
            Command::GetInfo => 0x0000,
            Command::Status => 0x0001,
            Command::ProductName => 0x0010,
            Command::ProductType => 0x0011,
            Command::FirmwareVersion => 0x0012,
            Command::FirmwareDate => 0x0013,
            Command::LockStatus => 0x0020,
            Command::MeasureFrequency => 0x0100,
            Command::MeasurePeriod => 0x0200,
            Command::ReadInternalEeprom => 0x0800,
            Command::ReadExternalEeprom => 0x1200,
            Command::SetLed => 0x2100,
            Command::DiffuserPosition => 0x9400,
            Command::LockChallenge => 0x9900,
            Command::LockResponse => 0x9a00,
        }
    }

    /// The major code (request byte 0, echoed in response byte 1).
    pub const fn major(self) -> u8 {
        (self.code() >> 8) as u8
    }

    /// Whether the response echoes the major code in byte 1. The diffuser
    /// query is the one exception: it puts its answer in byte 1 instead.
    const fn echoes_major(self) -> bool {
        !matches!(self, Command::DiffuserPosition)
    }

    /// A zeroed request packet with the command code filled in.
    pub fn new_request(self) -> Packet {
        let mut packet = [0u8; PACKET_LEN];
        let [major, minor] = self.code().to_be_bytes();
        packet[0] = major;
        // Only the 0x00xx family carries a minor code; for the others byte 1
        // is the first parameter byte.
        if major == 0 {
            packet[1] = minor;
        }
        packet
    }
}

/// Something about a response packet was not what the protocol expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    /// The instrument returned a non-zero status code.
    DeviceStatus { command: Command, status: u8 },
    /// Response byte 1 did not echo the command we sent.
    EchoMismatch { command: Command, got: u8 },
    /// A payload field we need was outside the packet.
    BadLength { command: Command },
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProtocolError::DeviceStatus { command, status } => write!(
                f,
                "instrument rejected {command:?} with status 0x{status:02x}"
            ),
            ProtocolError::EchoMismatch { command, got } => write!(
                f,
                "reply to {command:?} echoed 0x{got:02x} instead of 0x{:02x}",
                command.major()
            ),
            ProtocolError::BadLength { command } => {
                write!(f, "reply to {command:?} was too short")
            }
        }
    }
}

impl std::error::Error for ProtocolError {}

/// Check the status and echo bytes common to every response.
pub fn check_response(command: Command, response: &Packet) -> Result<(), ProtocolError> {
    if response[0] != 0 {
        return Err(ProtocolError::DeviceStatus {
            command,
            status: response[0],
        });
    }
    if command.echoes_major() && response[1] != command.major() {
        return Err(ProtocolError::EchoMismatch {
            command,
            got: response[1],
        });
    }
    Ok(())
}

/// Read a NUL-terminated ASCII string starting at `offset`.
pub fn parse_string(response: &Packet, offset: usize) -> String {
    let bytes = &response[offset..];
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn u32_le(response: &Packet, offset: usize) -> u32 {
    u32::from_le_bytes(response[offset..offset + 4].try_into().expect("4 bytes"))
}

// ---------------------------------------------------------------------------
// Lock status
// ---------------------------------------------------------------------------

/// Parse the reply to [`Command::LockStatus`].
///
/// ArgyllCMS treats the instrument as locked only when byte 2 is zero and
/// byte 3 is non-zero.
pub fn parse_locked(response: &Packet) -> bool {
    response[2] == 0 && response[3] != 0
}

/// Parse the 16-bit product type (big-endian, bytes 2..4). A Calibrite
/// Display Pro HL replies `00 00 00 01`, i.e. type `0x0001` ("DisplayPro").
pub fn parse_product_type(response: &Packet) -> u16 {
    u16::from_be_bytes([response[2], response[3]])
}

// ---------------------------------------------------------------------------
// EEPROM reads
// ---------------------------------------------------------------------------

/// Largest chunk the internal EEPROM read returns per request.
pub const INTERNAL_EEPROM_CHUNK: usize = 60;
/// Largest chunk the external EEPROM read returns per request.
pub const EXTERNAL_EEPROM_CHUNK: usize = 59;

/// Build a request for `len` bytes of internal EEPROM at `addr`.
pub fn internal_eeprom_request(addr: u8, len: u8) -> Packet {
    let mut packet = Command::ReadInternalEeprom.new_request();
    packet[1] = addr;
    packet[2] = len;
    packet
}

/// The internal EEPROM payload starts at byte 4 of the reply.
pub fn internal_eeprom_payload(response: &Packet, len: usize) -> &[u8] {
    &response[4..4 + len]
}

/// Build a request for `len` bytes of external EEPROM at `addr`
/// (the address is big-endian).
pub fn external_eeprom_request(addr: u16, len: u8) -> Packet {
    let mut packet = Command::ReadExternalEeprom.new_request();
    packet[1..3].copy_from_slice(&addr.to_be_bytes());
    packet[3] = len;
    packet
}

/// The external EEPROM payload starts at byte 5 of the reply.
pub fn external_eeprom_payload(response: &Packet, len: usize) -> &[u8] {
    &response[5..5 + len]
}

// ---------------------------------------------------------------------------
// Measurements
// ---------------------------------------------------------------------------

/// Raw counts for the three sensor channels, in the order the device sends
/// them. The channels are named R, G, B after the colored filters on the
/// three light-to-frequency sensors, but they are *not* display RGB values.
pub type RawTriple = [u32; 3];

/// Build a "count edges for a fixed time" request.
///
/// `clock_ticks` is the integration time in 12 MHz ticks.
pub fn frequency_request(clock_ticks: u32) -> Packet {
    let mut packet = Command::MeasureFrequency.new_request();
    packet[1..5].copy_from_slice(&clock_ticks.to_le_bytes());
    packet
}

/// Build a "time a fixed number of edges" request.
///
/// `edges` is how many sensor output edges to wait for on each channel. The
/// `mask` byte selects which channels to measure (bit 0 = R, 1 = G, 2 = B).
pub fn period_request(edges: [u16; 3], mask: u8) -> Packet {
    let mut packet = Command::MeasurePeriod.new_request();
    for (i, e) in edges.iter().enumerate() {
        packet[1 + 2 * i..3 + 2 * i].copy_from_slice(&e.to_le_bytes());
    }
    packet[7] = mask;
    packet
}

/// Both measurement replies carry three little-endian u32 values at 2, 6, 10.
/// For a frequency measurement they are edge counts; for a period
/// measurement they are durations in clock ticks.
pub fn parse_measurement(response: &Packet) -> RawTriple {
    [u32_le(response, 2), u32_le(response, 6), u32_le(response, 10)]
}

// ---------------------------------------------------------------------------
// Diffuser and LED
// ---------------------------------------------------------------------------

/// Which way the diffuser arm is turned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Diffuser {
    /// Arm folded away: the sensor looks straight at a display.
    Display,
    /// Arm over the sensor: it measures ambient light.
    Ambient,
    /// A value we do not know.
    Unknown(u8),
}

/// The diffuser position is in byte 1 of the reply.
pub fn parse_diffuser(response: &Packet) -> Diffuser {
    match response[1] {
        0 => Diffuser::Display,
        1 => Diffuser::Ambient,
        other => Diffuser::Unknown(other),
    }
}

/// Build an LED request. `on` lights it steadily; otherwise it is turned off.
pub fn led_request(on: bool) -> Packet {
    let mut packet = Command::SetLed.new_request();
    // Mode 1 = "blink": off time, on time, then pulse count (0x80 = forever).
    packet[1] = 1;
    if on {
        packet[2] = 0; // off time
        packet[3] = 0xff; // on time
        packet[4] = 0x80; // repeat forever, i.e. steady on
    } else {
        packet[2] = 0xff;
        packet[3] = 0;
        packet[4] = 0x80;
    }
    packet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minor_code_only_for_00xx_family() {
        let p = Command::ProductName.new_request();
        assert_eq!(&p[..2], &[0x00, 0x10]);
        let p = Command::MeasureFrequency.new_request();
        assert_eq!(&p[..2], &[0x01, 0x00]);
    }

    #[test]
    fn frequency_request_is_little_endian_ticks() {
        let p = frequency_request(2_400_000); // 0.2 s
        assert_eq!(p[0], 0x01);
        assert_eq!(&p[1..5], &2_400_000u32.to_le_bytes());
    }

    #[test]
    fn period_request_layout() {
        let p = period_request([2, 4, 6], 0x07);
        assert_eq!(&p[..8], &[0x02, 2, 0, 4, 0, 6, 0, 7]);
    }

    #[test]
    fn external_eeprom_address_is_big_endian() {
        let p = external_eeprom_request(0x0123, 59);
        assert_eq!(&p[..4], &[0x12, 0x01, 0x23, 59]);
    }

    #[test]
    fn response_checks() {
        let mut r = [0u8; PACKET_LEN];
        r[1] = 0x01;
        assert!(check_response(Command::MeasureFrequency, &r).is_ok());
        r[1] = 0x02;
        assert!(check_response(Command::MeasureFrequency, &r).is_err());
        r[0] = 0x83;
        assert!(matches!(
            check_response(Command::MeasureFrequency, &r),
            Err(ProtocolError::DeviceStatus { status: 0x83, .. })
        ));
    }

    #[test]
    fn lock_status_rule() {
        let mut r = [0u8; PACKET_LEN];
        assert!(!parse_locked(&r));
        r[3] = 1;
        assert!(parse_locked(&r));
        r[2] = 1;
        assert!(!parse_locked(&r));
    }
}
