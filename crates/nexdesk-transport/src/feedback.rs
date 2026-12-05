//! Binary TLVs in ControlFeedback. Each has a one-byte kind and u16 length.

use crate::{
    Error,
    congestion::ReceiverReport,
    packet::{MAX_PAYLOAD, Wire},
    reliable::{Ack, StreamId},
    video::MAX_DATA_SHARDS,
};

const ACK: u8 = 1;
const NACK: u8 = 2;
const KEYFRAME: u8 = 3;
const REPORT: u8 = 4;
const VIDEO_DROPS: u8 = 5;
const MAX_BITMAP: usize = (MAX_DATA_SHARDS as usize).div_ceil(8);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Nack {
    pub(crate) frame_id: u32,
    pub(crate) data_shards: u16,
    missing: [u8; MAX_BITMAP],
}

impl Nack {
    pub(crate) fn new(frame_id: u32, data_shards: u16, indices: impl Iterator<Item = u16>) -> Self {
        let mut nack = Self {
            frame_id,
            data_shards,
            missing: [0; MAX_BITMAP],
        };
        for index in indices {
            nack.missing[usize::from(index) / 8] |= 1 << (index % 8);
        }
        nack
    }

    pub(crate) fn indices(&self) -> impl Iterator<Item = u16> + '_ {
        (0..self.data_shards).filter(|&i| self.missing[usize::from(i) / 8] & (1 << (i % 8)) != 0)
    }
}

#[derive(Default)]
pub(crate) struct Feedback {
    pub(crate) acks: [Option<Ack>; StreamId::ALL.len()],
    pub(crate) nacks: Vec<Nack>,
    pub(crate) keyframe: bool,
    pub(crate) report: Option<ReceiverReport>,
}

impl Feedback {
    pub(crate) fn encode(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            self.acks.iter().flatten().count() * 16
                + self
                    .nacks
                    .iter()
                    .map(|n| 9 + usize::from(n.data_shards).div_ceil(8))
                    .sum::<usize>()
                + usize::from(self.keyframe) * 3
                + usize::from(self.report.is_some()) * 30,
        );
        for ack in self.acks.into_iter().flatten() {
            out.extend_from_slice(&[ACK, 0, 13, ack.stream as u8]);
            out.extend_from_slice(&ack.through.to_be_bytes());
            out.extend_from_slice(&ack.mask.to_be_bytes());
        }
        for nack in self.nacks {
            let bytes = usize::from(nack.data_shards).div_ceil(8);
            out.push(NACK);
            out.extend_from_slice(&((6 + bytes) as u16).to_be_bytes());
            out.extend_from_slice(&nack.frame_id.to_be_bytes());
            out.extend_from_slice(&nack.data_shards.to_be_bytes());
            out.extend_from_slice(&nack.missing[..bytes]);
        }
        if self.keyframe {
            out.extend_from_slice(&[KEYFRAME, 0, 0]);
        }
        if let Some(report) = self.report {
            out.extend_from_slice(&[REPORT, 0, 20]);
            out.extend_from_slice(&report.min_rtt_us.to_be_bytes());
            out.extend_from_slice(&report.srtt_us.to_be_bytes());
            out.extend_from_slice(&report.owd_gradient_ms.to_be_bytes());
            out.extend_from_slice(&report.loss_rate_permille.to_be_bytes());
            out.extend_from_slice(&report.rx_bps.to_be_bytes());
            out.extend_from_slice(&report.fec_recovered.to_be_bytes());
            if let Some(dropped) = report.frames_dropped {
                out.extend_from_slice(&[VIDEO_DROPS, 0, 4]);
                out.extend_from_slice(&dropped.to_be_bytes());
            }
        }
        debug_assert!(out.len() <= MAX_PAYLOAD);
        out
    }

    pub(crate) fn decode(mut bytes: &[u8]) -> Result<Self, Error> {
        if bytes.is_empty() || bytes.len() > MAX_PAYLOAD {
            return Err(Error::InvalidPacket);
        }
        let mut feedback = Self::default();
        while !bytes.is_empty() {
            let mut wire = Wire::new(bytes);
            let kind = wire.byte()?;
            let length = usize::from(wire.u16()?);
            let mut record = Wire::new(wire.take(length)?);
            bytes = wire.rest();
            match kind {
                ACK => {
                    let stream = StreamId::decode(record.byte()?)?;
                    let ack = Ack {
                        stream,
                        through: record.u32()?,
                        mask: record.u64()?,
                    };
                    if feedback.acks[stream as usize].replace(ack).is_some() {
                        return Err(Error::InvalidPacket);
                    }
                }
                NACK if feedback.nacks.len() < 3 => {
                    let frame_id = record.u32()?;
                    let data_shards = record.u16()?;
                    if !(1..=MAX_DATA_SHARDS).contains(&data_shards) {
                        return Err(Error::InvalidPacket);
                    }
                    let bits = record.take(usize::from(data_shards).div_ceil(8))?;
                    if bits.iter().all(|&bit| bit == 0)
                        || data_shards % 8 != 0 && bits[bits.len() - 1] >> (data_shards % 8) != 0
                        || feedback.nacks.iter().any(|n| n.frame_id == frame_id)
                    {
                        return Err(Error::InvalidPacket);
                    }
                    let mut missing = [0; MAX_BITMAP];
                    missing[..bits.len()].copy_from_slice(bits);
                    feedback.nacks.push(Nack {
                        frame_id,
                        data_shards,
                        missing,
                    });
                }
                KEYFRAME if !feedback.keyframe => feedback.keyframe = true,
                REPORT if feedback.report.is_none() => {
                    let report = ReceiverReport {
                        min_rtt_us: record.u32()?,
                        srtt_us: record.u32()?,
                        owd_gradient_ms: i16::from_be_bytes(record.array()?),
                        loss_rate_permille: record.u16()?,
                        rx_bps: record.u32()?,
                        fec_recovered: record.u32()?,
                        frames_dropped: None,
                    };
                    if report.loss_rate_permille > 1000 {
                        return Err(Error::InvalidPacket);
                    }
                    feedback.report = Some(report);
                }
                VIDEO_DROPS => {
                    let Some(report) = feedback.report.as_mut() else {
                        return Err(Error::InvalidPacket);
                    };
                    if report.frames_dropped.replace(record.u32()?).is_some() {
                        return Err(Error::InvalidPacket);
                    }
                }
                _ => return Err(Error::InvalidPacket),
            }
            if !record.rest().is_empty() {
                return Err(Error::InvalidPacket);
            }
        }
        Ok(feedback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combined_feedback_fits_mtu_and_rejects_invalid_tlvs() {
        let ack = Ack {
            stream: StreamId::Files,
            through: 0x1234_5678,
            mask: u64::MAX,
        };
        let nacks = (1..=3)
            .map(|id| Nack::new(id, MAX_DATA_SHARDS, [0, 17, 1799].into_iter()))
            .collect::<Vec<_>>();
        let report = ReceiverReport {
            owd_gradient_ms: -30,
            loss_rate_permille: 20,
            frames_dropped: Some(2),
            ..ReceiverReport::default()
        };
        let bytes = Feedback {
            acks: [None, None, Some(ack), None, None],
            nacks: nacks.clone(),
            report: Some(report),
            keyframe: true,
        }
        .encode();
        let decoded = Feedback::decode(&bytes).unwrap();
        assert_eq!(decoded.acks[2], Some(ack));
        assert_eq!(decoded.nacks, nacks);
        assert_eq!(decoded.report, Some(report));
        assert!(decoded.keyframe);
        assert!(Feedback::decode(&bytes[..bytes.len() - 1]).is_err());
        assert!(Feedback::decode(&[KEYFRAME, 0, 0, KEYFRAME, 0, 0]).is_err());
        assert!(Feedback::decode(&[NACK, 0, 7, 0, 0, 0, 0, 0, 1, 2]).is_err());
    }

    #[test]
    fn a_legacy_report_has_no_video_drop_extension() {
        let bytes = Feedback {
            report: Some(ReceiverReport::default()),
            ..Feedback::default()
        }
        .encode();
        assert_eq!(bytes.len(), 23);
        assert_eq!(
            Feedback::decode(&bytes)
                .unwrap()
                .report
                .unwrap()
                .frames_dropped,
            None
        );
    }
}
