#![forbid(unsafe_code)]

mod cursor;
mod target;
pub use cursor::CursorKind;

pub use target::{DEFAULT_LAN_PORT, DeviceId, LanEndpoint, TargetError, local_listener_ip};

pub const CONTROL_PACKET_LIMIT: usize = 16 * 1024;

pub const PAIRING_HEADER: &str = "x-nexdesk-pairing";
pub const SCOPED_PAIRING_VERSION: u8 = 2;
