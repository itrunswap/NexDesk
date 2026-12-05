use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use crate::{
    Error,
    fec::{Decoder, Parity},
    feedback::Nack,
    packet::{PacketType, Wire},
};

pub const SHARD_PAYLOAD: usize = 1160;
pub(crate) const MAX_DATA_SHARDS: u16 = 1800;
const MAX_FEC_SHARDS: u16 = 64;
pub const MAX_FRAME_BYTES: usize = MAX_DATA_SHARDS as usize * SHARD_PAYLOAD;
const VIDEO_HEADER: usize = 16;
pub(crate) const VIDEO_PAYLOAD: usize = VIDEO_HEADER + SHARD_PAYLOAD;
const TRACKED: usize = 3;
const SHARD_STALL_DEADLINE: Duration = Duration::from_millis(80);
const DELTA_FRAME_DEADLINE: Duration = Duration::from_millis(250);
pub(crate) const KEYFRAME_DEADLINE: Duration = Duration::from_secs(1);
const SHARD_GAP: Duration = Duration::from_millis(12);
pub(crate) const KEYFRAME_INTERVAL: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VideoCodec {
    H264 = 1,
    Hevc = 2,
    Av1 = 3,
}

impl VideoCodec {
    fn decode(value: u8) -> Result<Self, Error> {
        match value {
            1 => Ok(Self::H264),
            2 => Ok(Self::Hevc),
            3 => Ok(Self::Av1),
            _ => Err(Error::InvalidPacket),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoFlags {
    pub key_frame: bool,
    pub has_metadata: bool,
    /// Sent only after both peers advertise BT.709 full-range support.
    pub bt709_full: bool,
    pub chroma_444: bool,
}

impl VideoFlags {
    fn encode(self) -> u8 {
        u8::from(self.key_frame)
            | (u8::from(self.has_metadata) << 1)
            | (u8::from(self.bt709_full) << 2)
            | (u8::from(self.chroma_444) << 3)
    }

    fn decode(value: u8) -> Result<Self, Error> {
        if value & !15 != 0 || (value & 8 != 0 && value & 4 == 0) {
            return Err(Error::InvalidPacket);
        }
        Ok(Self {
            key_frame: value & 1 != 0,
            has_metadata: value & 2 != 0,
            bt709_full: value & 4 != 0,
            chroma_444: value & 8 != 0,
        })
    }
}

/// An opaque encoded access unit. Frame IDs increase once per frame and may
/// wrap at 32 bits. The metadata flag accompanies the bytes unchanged.
pub struct VideoFrame {
    pub frame_id: u32,
    pub codec: VideoCodec,
    pub flags: VideoFlags,
    pub data: Vec<u8>,
}

impl VideoFrame {
    pub(crate) fn validate(&self) -> Result<(), Error> {
        if self.data.is_empty() || self.data.len() > MAX_FRAME_BYTES {
            return Err(Error::Payload);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Layout {
    id: u32,
    codec: VideoCodec,
    flags: VideoFlags,
    k: u16,
    m: u16,
    bytes: u32,
}

impl Layout {
    fn decode(kind: PacketType, payload: &[u8]) -> Result<(Self, u16, &[u8]), Error> {
        if payload.len() != VIDEO_PAYLOAD {
            return Err(Error::InvalidPacket);
        }
        let mut wire = Wire::new(payload);
        let id = wire.u32()?;
        let codec = VideoCodec::decode(wire.byte()?)?;
        let flags = VideoFlags::decode(wire.byte()?)?;
        let k = wire.u16()?;
        let m = wire.u16()?;
        let index = wire.u16()?;
        let bytes = wire.u32()?;
        let max_m = if flags.key_frame { k.max(2) } else { k };
        if !(1..=MAX_DATA_SHARDS).contains(&k)
            || m > MAX_FEC_SHARDS.min(max_m)
            || bytes == 0
            || bytes as usize > MAX_FRAME_BYTES
            || (bytes as usize).div_ceil(SHARD_PAYLOAD) != usize::from(k)
            || index >= k + m
            || kind
                != if index < k {
                    PacketType::VideoData
                } else {
                    PacketType::VideoFec
                }
        {
            return Err(Error::InvalidPacket);
        }
        Ok((
            Self {
                id,
                codec,
                flags,
                k,
                m,
                bytes,
            },
            index,
            wire.rest(),
        ))
    }

    fn write(self, index: u16, out: &mut [u8]) {
        out[0..4].copy_from_slice(&self.id.to_be_bytes());
        out[4] = self.codec as u8;
        out[5] = self.flags.encode();
        out[6..8].copy_from_slice(&self.k.to_be_bytes());
        out[8..10].copy_from_slice(&self.m.to_be_bytes());
        out[10..12].copy_from_slice(&index.to_be_bytes());
        out[12..16].copy_from_slice(&self.bytes.to_be_bytes());
    }
}

pub(crate) struct EncodedFrame {
    layout: Layout,
    data: Vec<u8>,
    parity: Parity,
}

impl EncodedFrame {
    pub(crate) fn new(frame: VideoFrame, recovery: u16, parity: Parity) -> Self {
        Self {
            layout: Layout {
                id: frame.frame_id,
                codec: frame.codec,
                flags: frame.flags,
                k: frame.data.len().div_ceil(SHARD_PAYLOAD) as u16,
                m: recovery,
                bytes: frame.data.len() as u32,
            },
            data: frame.data,
            parity,
        }
    }

    pub(crate) fn id(&self) -> u32 {
        self.layout.id
    }
    pub(crate) fn key(&self) -> bool {
        self.layout.flags.key_frame
    }
    pub(crate) fn data_shards(&self) -> u16 {
        self.layout.k
    }
    pub(crate) fn shards(&self) -> u16 {
        self.layout.k + self.layout.m
    }

    pub(crate) fn write_shard(&self, index: u16, out: &mut [u8]) -> PacketType {
        self.layout.write(index, out);
        let data = &mut out[VIDEO_HEADER..VIDEO_PAYLOAD];
        if index >= self.layout.k {
            data.copy_from_slice(self.parity.shard(usize::from(index - self.layout.k)));
            return PacketType::VideoFec;
        }
        let start = usize::from(index) * SHARD_PAYLOAD;
        let source = &self.data[start..(start + SHARD_PAYLOAD).min(self.data.len())];
        data[..source.len()].copy_from_slice(source);
        data[source.len()..].fill(0);
        PacketType::VideoData
    }
}

pub(crate) struct Assembly {
    layout: Layout,
    data: Vec<u8>,
    parity: Vec<u8>,
    original_present: Vec<bool>,
    parity_present: Vec<bool>,
    received: u16,
    received_original: u16,
}

impl Assembly {
    fn new(layout: Layout) -> Self {
        Self {
            layout,
            data: vec![0; usize::from(layout.k) * SHARD_PAYLOAD],
            parity: Vec::new(),
            original_present: vec![false; usize::from(layout.k)],
            parity_present: vec![false; usize::from(layout.m)],
            received: 0,
            received_original: 0,
        }
    }

    fn insert(&mut self, index: u16, block: &[u8]) {
        let original = index < self.layout.k;
        let (index, seen, bytes) = if original {
            (
                usize::from(index),
                &mut self.original_present,
                &mut self.data,
            )
        } else {
            if self.parity.is_empty() {
                self.parity
                    .resize(usize::from(self.layout.m) * SHARD_PAYLOAD, 0);
            }
            (
                usize::from(index - self.layout.k),
                &mut self.parity_present,
                &mut self.parity,
            )
        };
        if !std::mem::replace(&mut seen[index], true) {
            bytes[index * SHARD_PAYLOAD..(index + 1) * SHARD_PAYLOAD].copy_from_slice(block);
            self.received += 1;
            self.received_original += u16::from(original);
        }
    }

    pub(crate) fn needs_recovery(&self) -> bool {
        self.received_original < self.layout.k
    }

    pub(crate) fn finish(mut self, decoder: &mut Decoder) -> Result<(VideoFrame, usize), Error> {
        let recovered = if self.needs_recovery() {
            decoder.recover(
                &mut self.data,
                &self.parity,
                &self.original_present,
                &self.parity_present,
            )?
        } else {
            0
        };
        self.data.truncate(self.layout.bytes as usize);
        Ok((
            VideoFrame {
                frame_id: self.layout.id,
                codec: self.layout.codec,
                flags: self.layout.flags,
                data: self.data,
            },
            recovered,
        ))
    }
}

enum FrameState {
    Missing,
    Shards(Assembly),
    Complete,
    Dropped,
}

struct Slot {
    id: u32,
    first: Instant,
    last_shard: Instant,
    state: FrameState,
    nacked: bool,
}

impl Slot {
    fn age_limit(&self) -> Duration {
        match &self.state {
            FrameState::Shards(frame) if frame.layout.flags.key_frame => KEYFRAME_DEADLINE,
            _ => DELTA_FRAME_DEADLINE,
        }
    }

    fn expired(&self, now: Instant) -> bool {
        now - self.first >= self.age_limit() || now - self.last_shard >= SHARD_STALL_DEADLINE
    }
}

#[derive(Default)]
pub(crate) struct Reassembler {
    frames: VecDeque<Slot>,
    key_floor: Option<u32>,
    key_requested_at: Option<Instant>,
    key_pending: bool,
    consecutive_drops: u8,
    pub(crate) dropped: u64,
}

pub(crate) fn newer(id: u32, than: u32) -> bool {
    let delta = id.wrapping_sub(than);
    delta != 0 && delta < (1 << 31)
}

impl Reassembler {
    pub(crate) fn output_allowed(&self, id: u32) -> bool {
        self.key_floor.is_none_or(|key| id == key || newer(id, key))
    }

    pub(crate) fn accept(
        &mut self,
        kind: PacketType,
        payload: &[u8],
        now: Instant,
    ) -> Result<Option<Assembly>, Error> {
        let (layout, index, data) = Layout::decode(kind, payload)?;
        if !self.output_allowed(layout.id) {
            return Ok(None);
        }
        self.advance(layout.id, now);
        let Some(slot) = self.frames.iter_mut().find(|slot| slot.id == layout.id) else {
            return Ok(None);
        };
        if slot.expired(now) && matches!(slot.state, FrameState::Missing | FrameState::Shards(_)) {
            slot.state = FrameState::Dropped;
            self.dropped += 1;
            self.key_pending = true;
        }
        if matches!(slot.state, FrameState::Missing) {
            slot.state = FrameState::Shards(Assembly::new(layout));
        }
        let FrameState::Shards(frame) = &mut slot.state else {
            return Ok(None);
        };
        if layout != frame.layout {
            return Err(Error::InvalidPacket);
        }
        let received = frame.received;
        frame.insert(index, data);
        if frame.received != received {
            slot.last_shard = now;
        }
        if frame.received < layout.k {
            return Ok(None);
        }
        let FrameState::Shards(complete) = std::mem::replace(&mut slot.state, FrameState::Complete)
        else {
            return Ok(None);
        };
        if layout.flags.key_frame {
            self.key_floor = Some(layout.id);
            for slot in &mut self.frames {
                if newer(layout.id, slot.id)
                    && matches!(slot.state, FrameState::Missing | FrameState::Shards(_))
                {
                    slot.state = FrameState::Dropped;
                    self.dropped += 1;
                }
            }
            self.key_pending = false;
            self.consecutive_drops = 0;
        }
        Ok(Some(complete))
    }

    fn advance(&mut self, id: u32, now: Instant) {
        let delta = self.frames.back().map_or(1, |slot| {
            if newer(id, slot.id) {
                id.wrapping_sub(slot.id)
            } else {
                0
            }
        });
        let fresh = delta.min(TRACKED as u32);
        if delta > fresh {
            while let Some(slot) = self.frames.pop_front() {
                self.retire(slot);
            }
            self.dropped += u64::from(delta - fresh);
            self.consecutive_drops = self
                .consecutive_drops
                .saturating_add((delta - fresh).min(2) as u8);
        }
        for offset in (0..fresh).rev() {
            if self.frames.len() == TRACKED
                && let Some(slot) = self.frames.pop_front()
            {
                self.retire(slot);
            }
            self.frames.push_back(Slot {
                id: id.wrapping_sub(offset),
                first: now,
                last_shard: now,
                state: FrameState::Missing,
                nacked: false,
            });
        }
        self.key_pending |= self.consecutive_drops >= 2;
    }

    fn retire(&mut self, slot: Slot) {
        match slot.state {
            FrameState::Missing | FrameState::Shards(_) => {
                self.dropped += 1;
                self.consecutive_drops = self.consecutive_drops.saturating_add(1);
            }
            FrameState::Complete => self.consecutive_drops = 0,
            FrameState::Dropped => {}
        }
    }

    pub(crate) fn failed_output(&mut self) {
        self.dropped += 1;
        self.key_pending = true;
    }

    pub(crate) fn feedback(&mut self, now: Instant, rtt: Option<Duration>) -> (Vec<Nack>, bool) {
        let mut nacks = Vec::new();
        let newest = self.frames.back().map(|slot| slot.id);
        for slot in &mut self.frames {
            if matches!(slot.state, FrameState::Complete | FrameState::Dropped) {
                continue;
            }
            let elapsed = now - slot.first;
            if slot.expired(now) {
                self.dropped += 1;
                self.key_pending = true;
                slot.state = FrameState::Dropped;
            } else if let FrameState::Shards(frame) = &slot.state
                && !slot.nacked
                && let Some(rtt) = rtt
                && rtt < Duration::from_millis(40)
                && elapsed >= (rtt * 3 / 4).max(SHARD_GAP)
                && elapsed + rtt < slot.age_limit()
                // A pacer can spread a frame past the first NACK timer. Wait
                // for its tail, a following frame, or a gap in arrivals.
                && (newest != Some(slot.id)
                    || frame.original_present.last() == Some(&true)
                    || frame.received > frame.received_original
                    || now - slot.last_shard >= SHARD_GAP)
                && frame.layout.k - frame.received_original > frame.layout.m
            {
                nacks.push(Nack::new(
                    slot.id,
                    frame.layout.k,
                    frame
                        .original_present
                        .iter()
                        .enumerate()
                        .filter_map(|(index, &present)| (!present).then_some(index as u16)),
                ));
                slot.nacked = true;
            }
        }
        let key = self.key_pending
            && self
                .key_requested_at
                .is_none_or(|at| now - at >= KEYFRAME_INTERVAL);
        if key {
            self.key_requested_at = Some(now);
            self.key_pending = false;
            self.consecutive_drops = 0;
        }
        (nacks, key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fec::Encoder;

    fn encoded(id: u32, key: bool, len: usize) -> EncodedFrame {
        let frame = VideoFrame {
            frame_id: id,
            codec: VideoCodec::H264,
            flags: VideoFlags {
                key_frame: key,
                has_metadata: false,
                bt709_full: false,
                chroma_444: false,
            },
            data: vec![0; len],
        };
        let parity = Encoder::default().encode(&frame.data, 0).unwrap();
        EncodedFrame::new(frame, 0, parity)
    }

    fn feed(
        rx: &mut Reassembler,
        frame: &EncodedFrame,
        index: u16,
        at: Instant,
    ) -> Option<Assembly> {
        let mut payload = [0; VIDEO_PAYLOAD];
        let kind = frame.write_shard(index, &mut payload);
        rx.accept(kind, &payload, at).unwrap()
    }

    #[test]
    fn full_range_uses_a_spare_flag_bit_without_changing_legacy_packets() {
        let mut frame = encoded(1, true, 100);
        let mut shard = [0; VIDEO_PAYLOAD];
        let kind = frame.write_shard(0, &mut shard);
        assert_eq!(shard[5], 1);
        let (legacy, _, _) = Layout::decode(kind, &shard).unwrap();
        assert!(!legacy.flags.bt709_full);
        frame.layout.flags.bt709_full = true;
        frame.layout.flags.has_metadata = true;
        frame.write_shard(0, &mut shard);
        assert_eq!(shard[5], 7);
        let (full, _, _) = Layout::decode(kind, &shard).unwrap();
        assert_eq!(full.flags, frame.layout.flags);
        frame.layout.flags.chroma_444 = true;
        frame.write_shard(0, &mut shard);
        assert_eq!(shard[5], 15);
        assert_eq!(
            Layout::decode(kind, &shard).unwrap().0.flags,
            frame.layout.flags
        );
        shard[5] &= !4;
        assert!(Layout::decode(kind, &shard).is_err());
        shard[5] |= 4 | 16;
        assert!(Layout::decode(kind, &shard).is_err());
    }

    #[test]
    fn reassembly_retains_three_frames_and_complete_idr_discards_older_partials() {
        let now = Instant::now();
        let mut rx = Reassembler::default();
        let mut previous = None;
        for id in [u32::MAX - 1, u32::MAX, 0, 1] {
            let frame = encoded(id, false, 2000);
            assert!(feed(&mut rx, &frame, 0, now).is_none());
            if previous.is_none() {
                previous = Some(frame);
            }
        }
        assert_eq!(rx.frames.len(), TRACKED);
        assert_eq!(rx.dropped, 1);
        assert!(feed(&mut rx, &previous.unwrap(), 1, now).is_none());
        let key = encoded(2, true, 1);
        assert!(feed(&mut rx, &key, 0, now).is_some());
        assert!(feed(&mut rx, &key, 0, now).is_none());
        assert_eq!(rx.dropped, 4);
        assert!(!rx.output_allowed(1));
        assert!(rx.output_allowed(2));
        assert!(rx.feedback(now + SHARD_STALL_DEADLINE, None).0.is_empty());
        assert!(!rx.feedback(now + SHARD_STALL_DEADLINE, None).1);
    }

    #[test]
    fn nacks_exact_missing_indices_once_and_debounces_keyframe_requests() {
        let now = Instant::now();
        let mut rx = Reassembler::default();
        let frame = encoded(99, false, 4000);
        assert!(feed(&mut rx, &frame, 1, now).is_none());
        assert!(feed(&mut rx, &frame, 3, now).is_none());
        let rtt = Some(Duration::from_millis(20));
        assert!(
            rx.feedback(now + Duration::from_millis(14), rtt)
                .0
                .is_empty()
        );
        let (missing, key) = rx.feedback(now + Duration::from_millis(15), rtt);
        assert_eq!(missing[0].indices().collect::<Vec<_>>(), [0, 2]);
        assert!(!key);
        assert!(
            rx.feedback(now + Duration::from_millis(20), rtt)
                .0
                .is_empty()
        );
        assert!(rx.feedback(now + SHARD_STALL_DEADLINE, rtt).1);
        let at = now + Duration::from_millis(85);
        assert!(feed(&mut rx, &encoded(100, false, 3000), 1, at).is_none());
        assert!(
            rx.feedback(
                at + Duration::from_millis(50),
                Some(Duration::from_millis(40))
            )
            .0
            .is_empty()
        );
        assert!(!rx.feedback(at + SHARD_STALL_DEADLINE, rtt).1);
        assert!(
            rx.feedback(now + SHARD_STALL_DEADLINE + KEYFRAME_INTERVAL, rtt)
                .1
        );
    }

    #[test]
    fn a_continuous_trickle_is_still_bounded_by_the_delta_frame_deadline() {
        let start = Instant::now();
        let mut rx = Reassembler::default();
        let frame = encoded(1, false, 5000);
        for index in 0..4 {
            let at = start + Duration::from_millis(70) * index;
            assert!(feed(&mut rx, &frame, index as u16, at).is_none());
            assert!(!rx.feedback(at, None).1);
        }
        assert_eq!(rx.dropped, 0);
        assert!(rx.feedback(start + DELTA_FRAME_DEADLINE, None).1);
        assert_eq!(rx.dropped, 1);
    }

    #[test]
    fn a_stalled_keyframe_is_dropped_at_the_shard_deadline() {
        let start = Instant::now();
        let mut rx = Reassembler::default();
        let frame = encoded(1, true, 5000);
        assert!(feed(&mut rx, &frame, 0, start).is_none());
        assert!(!rx.feedback(start + Duration::from_millis(79), None).1);
        assert_eq!(rx.dropped, 0);
        assert!(rx.feedback(start + Duration::from_millis(80), None).1);
        assert_eq!(rx.dropped, 1);
    }

    #[test]
    fn pacing_a_frame_past_the_nack_timer_does_not_request_its_unsent_tail() {
        let start = Instant::now();
        let mut rx = Reassembler::default();
        let frame = encoded(1, false, 4000);
        assert!(feed(&mut rx, &frame, 0, start).is_none());
        assert!(feed(&mut rx, &frame, 1, start + Duration::from_millis(9)).is_none());
        let rtt = Some(Duration::from_millis(5));
        assert!(
            rx.feedback(start + Duration::from_millis(13), rtt)
                .0
                .is_empty()
        );
        assert!(feed(&mut rx, &frame, 3, start + Duration::from_millis(16)).is_none());
        let feedback = rx.feedback(start + Duration::from_millis(17), rtt);
        assert_eq!(feedback.0[0].indices().collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn reorder_does_not_request_shards_within_the_recovery_budget() {
        let now = Instant::now();
        let mut rx = Reassembler::default();
        let frame = VideoFrame {
            frame_id: 11,
            codec: VideoCodec::Hevc,
            flags: VideoFlags {
                key_frame: true,
                has_metadata: false,
                bt709_full: false,
                chroma_444: false,
            },
            data: vec![11; 4000],
        };
        let parity = Encoder::default().encode(&frame.data, 2).unwrap();
        let frame = EncodedFrame::new(frame, 2, parity);
        for index in [0, 2] {
            assert!(feed(&mut rx, &frame, index, now).is_none());
        }
        let late = now + Duration::from_millis(18);
        assert!(
            rx.feedback(late, Some(Duration::from_millis(20)))
                .0
                .is_empty()
        );
        assert!(feed(&mut rx, &frame, 5, late).is_none());
        let (complete, recovered) = feed(&mut rx, &frame, 4, late)
            .unwrap()
            .finish(&mut Decoder::default())
            .unwrap();
        assert_eq!(recovered, 2);
        assert_eq!(complete.data, vec![11; 4000]);
    }

    #[test]
    fn malformed_video_is_rejected_before_reserving_a_frame() {
        let now = Instant::now();
        let mut rx = Reassembler::default();
        let mut payload = [0; VIDEO_PAYLOAD];
        let frame = encoded(1, true, 1);
        frame.write_shard(0, &mut payload);
        assert!(rx.accept(PacketType::VideoFec, &payload, now).is_err());
        payload[12..16].copy_from_slice(&((MAX_FRAME_BYTES + 1) as u32).to_be_bytes());
        assert!(rx.accept(PacketType::VideoData, &payload, now).is_err());
        payload[12..16].copy_from_slice(&1u32.to_be_bytes());
        payload[6..8].copy_from_slice(&u16::MAX.to_be_bytes());
        assert!(rx.accept(PacketType::VideoData, &payload, now).is_err());
        assert!(rx.frames.is_empty());
    }
}
