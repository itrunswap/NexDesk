use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use reed_solomon_simd::{ReedSolomonDecoder, ReedSolomonEncoder};

use crate::{Error, video::SHARD_PAYLOAD};

#[derive(Default)]
pub(crate) struct FecPolicy {
    last_nonzero: u16,
    zero_since: Option<Instant>,
}

impl FecPolicy {
    pub(crate) fn observe(&mut self, loss_permille: u16, now: Instant) {
        if loss_permille > 0 {
            self.last_nonzero = loss_permille;
            self.zero_since = None;
        } else {
            self.zero_since.get_or_insert(now);
        }
    }

    pub(crate) fn shards(&self, data: u16, key: bool, low_latency_fec: bool, now: Instant) -> u16 {
        let zero_loss = if key {
            data.div_ceil(10).clamp(2, 32)
        } else {
            u16::from(low_latency_fec)
        };
        if self.last_nonzero == 0 {
            return zero_loss;
        }
        // Use a denominator of 2000 to retain the half-permille increments
        // of loss * 2.5 while keeping the ceiling computation exact.
        let ratio = loss_ratio(self.last_nonzero);
        let lossy = ((u32::from(data) * ratio).div_ceil(2000) as u16).clamp(1, data.min(64));
        let Some(since) = self.zero_since else {
            return lossy;
        };
        let t = (now - since)
            .saturating_sub(Duration::from_secs(3))
            .as_millis()
            .min(3000) as u32;
        ((u32::from(lossy) * (3000 - t) + u32::from(zero_loss) * t).div_ceil(3000)) as u16
    }
}

pub(crate) fn loss_ratio(loss_permille: u16) -> u32 {
    (u32::from(loss_permille) * 5 + 100).clamp(200, 600)
}

/// The worker reuses the SIMD scratch state. The bounded pool recycles on-wire
/// parity storage after a video frame leaves the resend cache.
#[derive(Default)]
pub(crate) struct Encoder {
    simd: Option<ReedSolomonEncoder>,
    spare: Arc<Mutex<Vec<Vec<u8>>>>,
}

pub(crate) struct Parity {
    data: Vec<u8>,
    spare: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Parity {
    pub(crate) fn shard(&self, index: usize) -> &[u8] {
        &self.data[index * SHARD_PAYLOAD..(index + 1) * SHARD_PAYLOAD]
    }
}

impl Drop for Parity {
    fn drop(&mut self) {
        if self.data.capacity() > 0
            && let Ok(mut spare) = self.spare.lock()
            && spare.len() < 4
        {
            self.data.clear();
            spare.push(std::mem::take(&mut self.data));
        }
    }
}

impl Encoder {
    pub(crate) fn empty_parity(&self) -> Parity {
        Parity {
            data: Vec::new(),
            spare: self.spare.clone(),
        }
    }

    pub(crate) fn encode(&mut self, frame: &[u8], recovery: usize) -> Result<Parity, Error> {
        let mut parity = self.empty_parity();
        if recovery == 0 {
            return Ok(parity);
        }
        let original = frame.len().div_ceil(SHARD_PAYLOAD);
        if let Ok(mut spare) = self.spare.lock() {
            parity.data = spare.pop().unwrap_or_default();
        }
        let encoder = if let Some(inner) = &mut self.simd {
            inner.reset(original, recovery, SHARD_PAYLOAD)?;
            inner
        } else {
            self.simd
                .insert(ReedSolomonEncoder::new(original, recovery, SHARD_PAYLOAD)?)
        };
        for data in frame.chunks(SHARD_PAYLOAD) {
            if data.len() == SHARD_PAYLOAD {
                encoder.add_original_shard(data)?;
            } else {
                let mut padded = [0; SHARD_PAYLOAD];
                padded[..data.len()].copy_from_slice(data);
                encoder.add_original_shard(padded)?;
            }
        }
        let result = encoder.encode()?;
        parity.data.reserve(recovery * SHARD_PAYLOAD);
        for block in result.recovery_iter() {
            parity.data.extend_from_slice(block);
        }
        Ok(parity)
    }
}

#[derive(Default)]
pub(crate) struct Decoder(Option<ReedSolomonDecoder>);

impl Decoder {
    pub(crate) fn recover(
        &mut self,
        data: &mut [u8],
        parity: &[u8],
        original_present: &[bool],
        parity_present: &[bool],
    ) -> Result<usize, Error> {
        let missing = original_present.iter().filter(|&&present| !present).count();
        if missing == 0 {
            return Ok(0);
        }
        let (original, recovery) = (original_present.len(), parity_present.len());
        let decoder = if let Some(inner) = &mut self.0 {
            inner.reset(original, recovery, SHARD_PAYLOAD)?;
            inner
        } else {
            self.0
                .insert(ReedSolomonDecoder::new(original, recovery, SHARD_PAYLOAD)?)
        };
        for (index, (&present, block)) in original_present
            .iter()
            .zip(data.chunks_exact(SHARD_PAYLOAD))
            .enumerate()
        {
            if present {
                decoder.add_original_shard(index, block)?;
            }
        }
        for (index, (&present, block)) in parity_present
            .iter()
            .zip(parity.chunks_exact(SHARD_PAYLOAD))
            .enumerate()
        {
            if present {
                decoder.add_recovery_shard(index, block)?;
            }
        }
        for (index, block) in decoder.decode()?.restored_original_iter() {
            data[index * SHARD_PAYLOAD..(index + 1) * SHARD_PAYLOAD].copy_from_slice(block);
        }
        Ok(missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::{
        EncodedFrame, Reassembler, VIDEO_PAYLOAD, VideoCodec, VideoFlags, VideoFrame,
    };
    use rand::{Rng, SeedableRng, rngs::StdRng, seq::SliceRandom};

    #[test]
    fn zero_loss_and_lossy_parity_follow_limits_and_hold_before_decay() {
        let now = Instant::now();
        let mut policy = FecPolicy::default();
        assert_eq!(policy.shards(1, true, false, now), 2);
        assert_eq!(policy.shards(1800, true, false, now), 32);
        assert_eq!(policy.shards(100, false, true, now), 1);
        assert_eq!(policy.shards(100, false, false, now), 0);
        for (loss, n) in [(1, 10), (20, 10), (50, 18), (80, 25), (110, 30)] {
            policy.observe(loss, now);
            assert_eq!(policy.shards(100, false, false, now), n);
        }
        assert_eq!(policy.shards(1800, false, false, now), 64);
        policy.observe(0, now);
        assert_eq!(
            policy.shards(100, false, false, now + Duration::from_secs(3)),
            30
        );
        assert_eq!(
            policy.shards(100, false, false, now + Duration::from_millis(4500)),
            15
        );
        assert_eq!(
            policy.shards(100, false, false, now + Duration::from_secs(6)),
            0
        );
    }

    #[test]
    fn randomly_erased_data_and_parity_recover_for_one_to_512_kib() {
        let mut rng = StdRng::seed_from_u64(0x4e4d50);
        let mut encoder = Encoder::default();
        let mut decoder = Decoder::default();
        let now = Instant::now();
        for (index, size) in [
            1024usize,
            1160,
            1025,
            6145,
            32 * 1024,
            128 * 1024,
            512 * 1024,
        ]
        .into_iter()
        .enumerate()
        {
            let k = size.div_ceil(SHARD_PAYLOAD);
            let m = k.div_ceil(5).clamp(2, 64);
            let original: Vec<u8> = (0..size).map(|_| rng.r#gen()).collect();
            for loss in (1..=m.min(8)).chain((m > 8).then_some(m)) {
                let frame = VideoFrame {
                    frame_id: index as u32 + 1,
                    codec: VideoCodec::H264,
                    flags: VideoFlags {
                        key_frame: true,
                        has_metadata: false,
                        bt709_full: false,
                        chroma_444: false,
                    },
                    data: original.clone(),
                };
                let parity = encoder.encode(&frame.data, m).unwrap();
                let frame = EncodedFrame::new(frame, m as u16, parity);
                let mut shards = (0..frame.shards()).collect::<Vec<_>>();
                shards.shuffle(&mut rng);
                // Lose at least one original. The rest of the erasures are random
                // across both original and recovery shards.
                shards.remove(shards.iter().position(|&i| i < k as u16).unwrap());
                shards.truncate(shards.len() - (loss - 1));
                let expected_restored =
                    k - shards.iter().take(k).filter(|&&i| i < k as u16).count();
                let mut receiver = Reassembler::default();
                let mut result = None;
                for (at, shard) in shards.into_iter().enumerate() {
                    let mut payload = [0; VIDEO_PAYLOAD];
                    let kind = frame.write_shard(shard, &mut payload);
                    let decoded = receiver.accept(kind, &payload, now).unwrap();
                    if at == k - 1 {
                        result = decoded;
                    } else {
                        assert!(decoded.is_none());
                    }
                }
                let (frame, restored) = result.unwrap().finish(&mut decoder).unwrap();
                assert_eq!(frame.data, original);
                assert_eq!(restored, expected_restored);
                assert!(restored > 0 && restored <= m);
                let (nacks, key) = receiver.feedback(
                    now + Duration::from_millis(120),
                    Some(Duration::from_millis(10)),
                );
                assert!(nacks.is_empty() && !key);
            }
        }
    }
}
