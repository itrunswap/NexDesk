//! The 16-byte cleartext, authenticated NMP header.

use crate::Error;

pub const VERSION: u8 = 1;
pub const HEADER_LEN: usize = 16;
pub const TIMESTAMP_LEN: usize = 4;
pub const TAG_LEN: usize = 16;
pub const MTU: usize = 1280;
/// Maximum application bytes excluding the encrypted timestamp.
pub const MAX_PAYLOAD: usize = MTU - HEADER_LEN - TIMESTAMP_LEN - TAG_LEN;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PacketType {
    HandshakePing = 0x01,
    HandshakePong = 0x02,
    InputUnreliable = 0x03,
    ReliableStream = 0x04,
    ControlFeedback = 0x05,
    AudioFrame = 0x06,
    VideoData = 0x07,
    VideoFec = 0x08,
}

impl TryFrom<u8> for PacketType {
    type Error = Error;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Ok(match value {
            0x01 => Self::HandshakePing,
            0x02 => Self::HandshakePong,
            0x03 => Self::InputUnreliable,
            0x04 => Self::ReliableStream,
            0x05 => Self::ControlFeedback,
            0x06 => Self::AudioFrame,
            0x07 => Self::VideoData,
            0x08 => Self::VideoFec,
            _ => return Err(Error::InvalidPacket),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: PacketType,
    pub flags: u16,
    pub session_id: u32,
    pub sequence: u64,
}

impl Header {
    pub fn encode(self) -> [u8; HEADER_LEN] {
        let mut header = [0; HEADER_LEN];
        header[0] = VERSION;
        header[1] = self.kind as u8;
        header[2..4].copy_from_slice(&self.flags.to_be_bytes());
        header[4..8].copy_from_slice(&self.session_id.to_be_bytes());
        header[8..16].copy_from_slice(&self.sequence.to_be_bytes());
        header
    }

    /// Reads the untrusted header after validating the full datagram length.
    pub fn decode(datagram: &[u8]) -> Result<Self, Error> {
        if !(HEADER_LEN + TIMESTAMP_LEN + TAG_LEN..=MTU).contains(&datagram.len()) {
            return Err(Error::InvalidPacket);
        }
        let mut wire = Wire::new(&datagram[..HEADER_LEN]);
        if wire.byte()? != VERSION {
            return Err(Error::InvalidPacket);
        }
        Ok(Self {
            kind: wire.byte()?.try_into()?,
            flags: wire.u16()?,
            session_id: wire.u32()?,
            sequence: wire.u64()?,
        })
    }
}

/// A checked cursor for authenticated binary records and the fixed header.
pub(crate) struct Wire<'a>(&'a [u8]);

impl<'a> Wire<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self(data)
    }

    pub(crate) fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let (head, tail) = self.0.split_at_checked(count).ok_or(Error::InvalidPacket)?;
        self.0 = tail;
        Ok(head)
    }

    pub(crate) fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    pub(crate) fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub(crate) fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    pub(crate) fn u64(&mut self) -> Result<u64, Error> {
        Ok(u64::from_be_bytes(self.array()?))
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        self.take(N)?.try_into().map_err(|_| Error::InvalidPacket)
    }

    pub(crate) fn rest(self) -> &'a [u8] {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_has_exact_big_endian_layout_and_datagram_limits() {
        let header = Header {
            kind: PacketType::VideoFec,
            flags: 0x1234,
            session_id: 0x5678_9abc,
            sequence: 0xdead_beef_0123_4567,
        };
        assert_eq!(
            header.encode(),
            [
                1, 8, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xad, 0xbe, 0xef, 1, 0x23, 0x45,
                0x67
            ]
        );
        let mut bytes = [0; MTU + 1];
        bytes[..HEADER_LEN].copy_from_slice(&header.encode());
        for size in [HEADER_LEN + TIMESTAMP_LEN + TAG_LEN, MTU] {
            assert_eq!(Header::decode(&bytes[..size]).unwrap(), header);
        }
        for size in [0, HEADER_LEN, HEADER_LEN + TAG_LEN, MTU + 1] {
            assert!(Header::decode(&bytes[..size]).is_err());
        }
        bytes[1] = 9;
        assert!(Header::decode(&bytes[..MTU]).is_err());
        bytes[1] = 1;
        bytes[0] = 0;
        assert!(Header::decode(&bytes[..MTU]).is_err());
    }
}
