//! Versioned Protobuf messages for the authenticated native control channel.

use nexdesk_core::CONTROL_PACKET_LIMIT;
use prost::{Enumeration, Message, Oneof};
use serde::{Deserialize, Serialize};

const VERSION: u32 = 2;
pub const MAX_DESKTOP_DIMENSION: u32 = 16_384;
pub const LEGACY_DESKTOP_DIMENSION: u32 = 4096;
/// Stop sending or injecting input after four missed 750 ms heartbeats.
pub const INPUT_SILENCE: std::time::Duration = std::time::Duration::from_secs(3);
/// Keep the authenticated media transport alive through a transient interruption.
pub const RECOVERY_GRACE: std::time::Duration = std::time::Duration::from_secs(14);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Grant {
    View,
    Control,
}

#[derive(Clone, PartialEq, Message)]
struct Packet {
    #[prost(uint32, tag = "1")]
    version: u32,
    #[prost(oneof = "ControlMessage", tags = "2, 3, 4")]
    message: Option<ControlMessage>,
}

#[derive(Clone, PartialEq, Oneof)]
pub enum ControlMessage {
    #[prost(message, tag = "2")]
    Action(Action),
    #[prost(message, tag = "3")]
    State(DesktopState),
    #[prost(enumeration = "EndReason", tag = "4")]
    End(i32),
}

#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct Action {
    #[prost(enumeration = "ActionKind", tag = "1")]
    pub kind: i32,
    #[prost(uint64, tag = "2")]
    pub generation: u64,
    #[prost(sint32, tag = "3")]
    pub x: i32,
    #[prost(sint32, tag = "4")]
    pub y: i32,
    #[prost(uint32, tag = "5")]
    pub code: u32,
    #[prost(bool, tag = "6")]
    pub down: bool,
    #[prost(string, tag = "7")]
    pub display: String,
    /// A heartbeat may request video for this session. Older peers omit or ignore it.
    #[prost(bool, optional, tag = "8")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_visible: Option<bool>,
    /// Present only between peers which negotiated the separate pointer stream.
    #[prost(message, optional, tag = "9")]
    #[serde(skip)]
    pub pointer: Option<PointerOrder>,
}

#[derive(Clone, Copy, PartialEq, Message)]
pub struct PointerOrder {
    #[prost(uint64, tag = "1")]
    pub sequence: u64,
    /// Sequence of the last action committed to the ordered stream.
    #[prost(uint64, tag = "2")]
    pub after: u64,
    /// Normalized x/y for a wheel event even if its preceding move was lost.
    #[prost(fixed32, optional, tag = "3")]
    pub wheel_position: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Enumeration)]
#[repr(i32)]
pub enum ActionKind {
    Unspecified = 0,
    Move = 1,
    Button = 2,
    Wheel = 3,
    Key = 4,
    Release = 5,
    Select = 6,
    Close = 7,
    Heartbeat = 8,
}

#[derive(Clone, PartialEq, Message, Serialize)]
pub struct DesktopState {
    #[prost(uint64, tag = "1")]
    pub generation: u64,
    #[prost(bool, tag = "2")]
    pub can_input: bool,
    #[prost(string, tag = "3")]
    pub selected: String,
    #[prost(message, repeated, tag = "4")]
    pub displays: Vec<Display>,
    #[prost(uint32, tag = "5")]
    pub width: u32,
    #[prost(uint32, tag = "6")]
    pub height: u32,
    #[prost(string, tag = "7")]
    pub notice: String,
    #[prost(string, tag = "8")]
    pub os: String,
    #[prost(string, tag = "9")]
    pub app_version: String,
    /// Absent for a peer using an embedded cursor. Unknown shapes render as an arrow.
    #[prost(uint32, optional, tag = "10")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor_kind: Option<u32>,
    /// Reported when the host can verify which encoding path produced video.
    #[prost(bool, optional, tag = "11")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hardware_encoding: Option<bool>,
    #[prost(bool, optional, tag = "12")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture_zero_copy: Option<bool>,
    /// Parsed from the H.264 bitstream rather than the driver's requested profile.
    #[prost(uint32, optional, tag = "13")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub h264_profile_idc: Option<u32>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
pub struct Display {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub label: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Enumeration)]
#[repr(i32)]
pub enum EndReason {
    Closed = 0,
    Revoked = 1,
    CaptureUnavailable = 2,
    Protocol = 3,
}

impl ControlMessage {
    pub fn pack(self) -> Vec<u8> {
        Packet {
            version: VERSION,
            message: Some(self),
        }
        .encode_to_vec()
    }

    pub fn unpack(bytes: &[u8]) -> Option<Self> {
        if !(1..=CONTROL_PACKET_LIMIT).contains(&bytes.len()) {
            return None;
        }
        let packet = Packet::decode(bytes).ok()?;
        if packet.version != VERSION {
            return None;
        }
        let message = packet.message?;
        match &message {
            Self::Action(action) if action.valid() => Some(message),
            Self::State(state) if state.valid() => Some(message),
            Self::End(reason) if EndReason::try_from(*reason).is_ok() => Some(message),
            _ => None,
        }
    }
}

impl Action {
    pub fn simple(kind: ActionKind) -> Self {
        Self {
            kind: kind as i32,
            ..Self::default()
        }
    }

    pub fn heartbeat(video_visible: bool) -> Self {
        Self {
            video_visible: Some(video_visible),
            ..Self::simple(ActionKind::Heartbeat)
        }
    }

    pub fn valid(&self) -> bool {
        match self.kind() {
            ActionKind::Move => (0..=65535).contains(&self.x) && (0..=65535).contains(&self.y),
            ActionKind::Button => {
                (1..=5).contains(&self.code)
                    && (0..=65535).contains(&self.x)
                    && (0..=65535).contains(&self.y)
            }
            ActionKind::Wheel => {
                (-1200..=1200).contains(&self.x) && (-1200..=1200).contains(&self.y)
            }
            ActionKind::Key => (0x0007_0004..=0x0007_00e7).contains(&self.code),
            ActionKind::Select => !self.display.is_empty() && self.display.len() <= 64,
            ActionKind::Release | ActionKind::Close | ActionKind::Heartbeat => true,
            ActionKind::Unspecified => false,
        }
    }
}

impl DesktopState {
    fn valid(&self) -> bool {
        self.selected.len() <= 64
            && self.notice.len() <= 96
            && self.os.len() <= 24
            && self.app_version.len() <= 48
            && self.displays.len() <= 32
            && self.width <= MAX_DESKTOP_DIMENSION
            && self.height <= MAX_DESKTOP_DIMENSION
            && self.displays.iter().all(|display| {
                !display.id.is_empty() && display.id.len() <= 64 && display.label.len() <= 100
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_is_optional_and_unknown_shapes_remain_compatible() {
        use nexdesk_core::CursorKind;
        #[derive(Clone, PartialEq, Message)]
        struct OldState {
            #[prost(uint64, tag = "1")]
            generation: u64,
        }
        let old = OldState { generation: 7 };
        let mut state = DesktopState::decode(old.encode_to_vec().as_slice()).unwrap();
        assert_eq!(state.cursor_kind, None);
        assert_eq!(state.hardware_encoding, None);
        assert_eq!(state.capture_zero_copy, None);
        assert_eq!(state.h264_profile_idc, None);
        for encoding in [Some(true), Some(false)] {
            state.hardware_encoding = encoding;
            state.capture_zero_copy = encoding;
            state.h264_profile_idc = (encoding == Some(true)).then_some(100);
            let packet = ControlMessage::State(state.clone());
            assert_eq!(ControlMessage::unpack(&packet.clone().pack()), Some(packet));
            assert_eq!(
                OldState::decode(state.encode_to_vec().as_slice()).unwrap(),
                old
            );
        }
        for value in 0..12 {
            state.cursor_kind = Some(value);
            assert_eq!(CursorKind::from_wire(value) as u32, value);
            assert_eq!(
                OldState::decode(state.encode_to_vec().as_slice()).unwrap(),
                old
            );
            let packet = ControlMessage::State(state.clone());
            assert_eq!(ControlMessage::unpack(&packet.clone().pack()), Some(packet));
        }
        assert_eq!(CursorKind::from_wire(u32::MAX), CursorKind::Arrow);
    }

    #[test]
    fn accepts_large_desktop_dimensions_within_the_protocol_limit() {
        for (width, height) in [
            (5120, 2880),
            (6016, 3384),
            (7680, 4320),
            (MAX_DESKTOP_DIMENSION, 1440),
        ] {
            let state = ControlMessage::State(DesktopState {
                width,
                height,
                ..Default::default()
            });
            assert_eq!(ControlMessage::unpack(&state.clone().pack()), Some(state));
        }
        for (width, height) in [
            (MAX_DESKTOP_DIMENSION + 1, 1),
            (1, MAX_DESKTOP_DIMENSION + 1),
        ] {
            let state = ControlMessage::State(DesktopState {
                width,
                height,
                ..Default::default()
            });
            assert!(ControlMessage::unpack(&state.pack()).is_none());
        }
    }

    #[test]
    fn visibility_is_optional_on_heartbeats() {
        let old_heartbeat = [0x08, 0x02, 0x12, 0x02, 0x08, 0x08];
        assert_eq!(
            ControlMessage::unpack(&old_heartbeat),
            Some(ControlMessage::Action(Action::simple(
                ActionKind::Heartbeat
            )))
        );
        for visible in [false, true] {
            let message = ControlMessage::Action(Action::heartbeat(visible));
            assert_eq!(
                ControlMessage::unpack(&message.clone().pack()),
                Some(message)
            );
        }
    }

    #[test]
    fn rejects_out_of_range_coordinates_and_unversioned_messages() {
        let invalid = Action {
            kind: ActionKind::Button as i32,
            x: 65_536,
            y: 10,
            code: 1,
            ..Action::default()
        };
        assert!(ControlMessage::unpack(&ControlMessage::Action(invalid).pack()).is_none());
        let release = ControlMessage::Action(Action::simple(ActionKind::Release));
        assert_eq!(
            ControlMessage::unpack(&release.clone().pack()),
            Some(release.clone())
        );
        let legacy = Packet {
            version: 1,
            message: Some(release),
        }
        .encode_to_vec();
        assert!(ControlMessage::unpack(&legacy).is_none());
    }
}
