use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

use tokio::sync::mpsc;

use crate::{
    Error,
    packet::{MAX_PAYLOAD, Wire},
};

pub const MAX_STREAM_PAYLOAD: usize = MAX_PAYLOAD - 5;
pub(crate) const ACK_TIMEOUT: Duration = Duration::from_secs(12);
const WINDOW: u32 = 64;
const MAX_RETRANSMIT_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum StreamId {
    ControlInput = 0,
    Collaboration = 1,
    Files = 2,
    Shell = 3,
    Still = 4,
}

impl StreamId {
    pub(crate) const ALL: [Self; 5] = [
        Self::ControlInput,
        Self::Collaboration,
        Self::Files,
        Self::Shell,
        Self::Still,
    ];

    pub(crate) fn decode(value: u8) -> Result<Self, Error> {
        Self::ALL
            .get(value as usize)
            .copied()
            .ok_or(Error::InvalidPacket)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ack {
    pub(crate) stream: StreamId,
    pub(crate) through: u32,
    pub(crate) mask: u64,
}

pub(crate) fn segment(payload: &[u8]) -> Result<(StreamId, u32, &[u8]), Error> {
    let mut wire = Wire::new(payload);
    let stream = StreamId::decode(wire.byte()?)?;
    let sequence = wire.u32()?;
    let data = wire.rest();
    if sequence == 0 || data.is_empty() || data.len() > MAX_STREAM_PAYLOAD {
        return Err(Error::InvalidPacket);
    }
    Ok((stream, sequence, data))
}

struct Segment {
    sequence: u32,
    data: Vec<u8>,
    sent: Option<Instant>,
    attempts: u8,
    queued: bool,
    fast: bool,
}

impl Segment {
    fn due(&self, now: Instant, rto: Duration) -> bool {
        !self.queued
            && (self.fast && self.attempts == 1
                || self.sent.is_none_or(|time| {
                    let backoff = 1 << self.attempts.saturating_sub(1).min(7);
                    now - time >= (rto * backoff).min(MAX_RETRANSMIT_INTERVAL)
                }))
    }
}

pub(crate) struct SendWindow {
    next: u32,
    through: u32,
    sent_high: u32,
    unacknowledged_since: Option<Instant>,
    pending: VecDeque<Segment>,
}

impl Default for SendWindow {
    fn default() -> Self {
        Self {
            next: 1,
            through: 0,
            sent_high: 0,
            unacknowledged_since: None,
            pending: VecDeque::new(),
        }
    }
}

impl SendWindow {
    pub(crate) fn has_capacity(&self) -> bool {
        self.next - self.through <= WINDOW
    }

    pub(crate) fn push(&mut self, data: Vec<u8>) -> Result<(), Error> {
        if !self.has_capacity() {
            return Err(Error::QueueFull);
        }
        let sequence = self.next;
        self.next = self.next.checked_add(1).ok_or(Error::KeyExhausted)?;
        self.pending.push_back(Segment {
            sequence,
            data,
            sent: None,
            attempts: 0,
            queued: false,
            fast: false,
        });
        Ok(())
    }

    pub(crate) fn ack_timed_out(&self, now: Instant) -> bool {
        self.unacknowledged_since
            .is_some_and(|since| now - since >= ACK_TIMEOUT)
    }

    pub(crate) fn reserve(&mut self, now: Instant, rto: Duration) -> Option<u32> {
        let segment = self.pending.iter_mut().find(|s| s.due(now, rto))?;
        segment.queued = true;
        Some(segment.sequence)
    }

    pub(crate) fn write(&self, stream: StreamId, sequence: u32, out: &mut [u8]) -> Option<usize> {
        let segment = self.pending.iter().find(|s| s.sequence == sequence)?;
        out[0] = stream as u8;
        out[1..5].copy_from_slice(&sequence.to_be_bytes());
        out[5..5 + segment.data.len()].copy_from_slice(&segment.data);
        Some(5 + segment.data.len())
    }

    pub(crate) fn sent(&mut self, sequence: u32, now: Instant) -> bool {
        let Some(segment) = self.pending.iter_mut().find(|s| s.sequence == sequence) else {
            return false;
        };
        self.sent_high = self.sent_high.max(sequence);
        self.unacknowledged_since.get_or_insert(now);
        segment.queued = false;
        segment.sent = Some(now);
        segment.attempts = segment.attempts.saturating_add(1);
        segment.attempts > 1
    }

    pub(crate) fn acknowledge(&mut self, ack: Ack, now: Instant) {
        if ack.through > self.sent_high {
            return;
        }
        let previous_through = self.through;
        let previous_len = self.pending.len();
        self.through = self.through.max(ack.through);
        let published = self.sent_high - ack.through;
        let mask = if published < WINDOW {
            ack.mask & ((1 << published) - 1)
        } else {
            ack.mask
        };
        let highest = ack.through.saturating_add(u64::BITS - mask.leading_zeros());
        self.pending.retain_mut(|segment| {
            if segment.attempts == 0 {
                return true;
            }
            if segment.sequence <= ack.through {
                return false;
            }
            let offset = segment.sequence - ack.through - 1;
            if offset < WINDOW && mask & (1 << offset) != 0 {
                return false;
            }
            if segment.sequence < highest {
                segment.fast = true;
            }
            true
        });
        // Only ACK progress renews the budget. Queuing, retrying and duplicate
        // acknowledgments do not postpone the deadline of an in-flight stream.
        if self.through > previous_through || self.pending.len() < previous_len {
            self.unacknowledged_since =
                self.pending.iter().any(|s| s.sent.is_some()).then_some(now);
        }
    }
}

#[derive(Default)]
pub(crate) struct ReceiveWindow {
    through: u32,
    pending: BTreeMap<u32, Vec<u8>>,
    dirty: bool,
}

impl ReceiveWindow {
    pub(crate) fn receive(&mut self, sequence: u32, data: &[u8]) {
        self.dirty = true;
        if sequence > self.through && sequence - self.through <= WINDOW {
            self.pending
                .entry(sequence)
                .or_insert_with(|| data.to_vec());
        }
    }

    pub(crate) fn deliver(&mut self, sink: &mpsc::Sender<Vec<u8>>) {
        while let Some(next) = self.through.checked_add(1)
            && self.pending.contains_key(&next)
        {
            let Ok(permit) = sink.try_reserve() else {
                break;
            };
            if let Some(data) = self.pending.remove(&next) {
                permit.send(data);
                self.through = next;
                self.dirty = true;
            }
        }
    }

    pub(crate) fn ack(&mut self, stream: StreamId) -> Option<Ack> {
        if !std::mem::take(&mut self.dirty) {
            return None;
        }
        let mask = self.pending.keys().fold(0, |bits, sequence| {
            bits | (1 << (sequence - self.through - 1))
        });
        Some(Ack {
            stream,
            through: self.through,
            mask,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receiver_reorders_deduplicates_and_withholds_credit_when_reader_is_full() {
        let mut window = ReceiveWindow::default();
        let (tx, mut rx) = mpsc::channel(1);
        window.receive(2, &[2]);
        window.receive(65, &[9]);
        window.receive(2, &[9]);
        window.deliver(&tx);
        assert!(rx.try_recv().is_err());
        assert_eq!(window.ack(StreamId::Files).unwrap().mask, 2);
        window.receive(1, &[1]);
        window.deliver(&tx);
        assert_eq!(rx.try_recv().unwrap(), &[1]);
        let ack = window.ack(StreamId::Files).unwrap();
        assert_eq!((ack.through, ack.mask), (1, 1));
        window.deliver(&tx);
        assert_eq!(rx.try_recv().unwrap(), &[2]);
        assert_eq!(window.ack(StreamId::Files).unwrap().through, 2);
        window.receive(1, &[1]);
        window.deliver(&tx);
        assert!(rx.try_recv().is_err());
        assert!(window.ack(StreamId::Files).is_some());
    }

    #[test]
    fn selective_ack_fast_retransmits_a_gap_and_never_credits_unsent_segments() {
        let now = Instant::now();
        let rto = Duration::from_millis(15);
        let mut window = SendWindow::default();
        window.push(vec![1]).unwrap();
        window.push(vec![2]).unwrap();
        assert_eq!(window.reserve(now, rto), Some(1));
        assert!(!window.sent(1, now));
        window.acknowledge(
            Ack {
                stream: StreamId::ControlInput,
                through: 2,
                mask: 0,
            },
            now,
        );
        assert_eq!(window.reserve(now, rto), Some(2));
        assert!(!window.sent(2, now));
        window.acknowledge(
            Ack {
                stream: StreamId::ControlInput,
                through: 0,
                mask: 2,
            },
            now,
        );
        assert_eq!(window.reserve(now, rto), Some(1));
        assert!(window.sent(1, now));
        assert_eq!(window.reserve(now + rto, rto), None);
        assert_eq!(window.reserve(now + rto * 2, rto), Some(1));
        window.acknowledge(
            Ack {
                stream: StreamId::ControlInput,
                through: 2,
                mask: 0,
            },
            now + rto * 2,
        );
        assert!(window.pending.is_empty());
    }

    #[test]
    fn five_seconds_without_ack_still_retransmits_and_the_sender_keeps_its_window() {
        let start = Instant::now();
        let rto = Duration::from_millis(15);
        let mut window = SendWindow::default();
        window.push(vec![1]).unwrap();
        assert!(!window.ack_timed_out(start + ACK_TIMEOUT));
        for tick in 0..=500 {
            let now = start + Duration::from_millis(tick * 10);
            if let Some(sequence) = window.reserve(now, rto) {
                assert_eq!(sequence, 1);
                window.sent(sequence, now);
            }
            assert!(!window.ack_timed_out(now));
        }
        // Keep retrying after exponential backoff reaches its cap.
        assert_eq!(window.reserve(start + Duration::from_secs(6), rto), Some(1));
        assert!(window.sent(1, start + Duration::from_secs(6)));
        window.acknowledge(
            Ack {
                stream: StreamId::ControlInput,
                through: 1,
                mask: 0,
            },
            start + Duration::from_secs(6),
        );
        for _ in 0..WINDOW {
            window.push(vec![2]).unwrap();
        }
        assert!(!window.has_capacity());
        assert!(!window.ack_timed_out(start + ACK_TIMEOUT));
    }

    #[test]
    fn new_ack_progress_extends_the_deadline_but_a_duplicate_does_not() {
        let start = Instant::now();
        let rto = Duration::from_millis(50);
        let mut window = SendWindow::default();
        for sequence in 1..=2 {
            window.push(vec![1]).unwrap();
            assert_eq!(window.reserve(start, rto), Some(sequence));
            window.sent(sequence, start);
        }
        assert!(!window.ack_timed_out(start + ACK_TIMEOUT - Duration::from_millis(1)));
        assert!(window.ack_timed_out(start + ACK_TIMEOUT));
        let ack = Ack {
            stream: StreamId::ControlInput,
            through: 0,
            mask: 2,
        };
        let progress = start + Duration::from_secs(10);
        window.acknowledge(ack, progress);
        window.acknowledge(ack, start + Duration::from_secs(11));
        assert!(!window.ack_timed_out(progress + ACK_TIMEOUT - Duration::from_millis(1)));
        assert!(window.ack_timed_out(progress + ACK_TIMEOUT));
    }
}
