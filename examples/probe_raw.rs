//! Low-level smoke test: print what the instrument says about itself.
use colorprobe::device::protocol::{self, Command};
use colorprobe::device::transport::{HidTransport, Transport};
use std::time::Duration;

fn main() {
    let mut t = HidTransport::open_first().expect("open");
    for c in [Command::GetInfo, Command::Status, Command::ProductName, Command::ProductType,
              Command::FirmwareVersion, Command::FirmwareDate, Command::LockStatus, Command::DiffuserPosition] {
        match t.exchange(c, &c.new_request(), Duration::from_secs(2)) {
            Ok(r) => println!("{c:?}: {:02x?} {:?}", &r[..8], protocol::parse_string(&r, 2)),
            Err(e) => println!("{c:?}: error {e}"),
        }
    }
}
