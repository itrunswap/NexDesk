use nexdesk_platform::{AUDIO_RATE, AUDIO_SAMPLES};
use nexdesk_transport::packet::MAX_PAYLOAD;
use opus::{Application, Bitrate, Channels, Decoder, Encoder};

pub(crate) struct OpusEncoder(Encoder);

impl OpusEncoder {
    pub(crate) fn new() -> Option<Self> {
        let mut encoder = Encoder::new(AUDIO_RATE, Channels::Stereo, Application::LowDelay).ok()?;
        encoder.set_bitrate(Bitrate::Bits(96_000)).ok()?;
        Some(Self(encoder))
    }

    pub(crate) fn encode(
        &mut self,
        pcm: &[i16; AUDIO_SAMPLES * 2],
        bytes: &mut [u8; MAX_PAYLOAD],
    ) -> Option<usize> {
        self.0.encode(pcm, bytes).ok().filter(|size| *size > 0)
    }
}

pub(crate) struct OpusDecoder(Decoder);

impl OpusDecoder {
    pub(crate) fn new() -> Option<Self> {
        Decoder::new(AUDIO_RATE, Channels::Stereo).ok().map(Self)
    }

    pub(crate) fn decode(
        &mut self,
        bytes: &[u8],
        pcm: &mut [i16; AUDIO_SAMPLES * 2],
    ) -> Option<usize> {
        (1..=MAX_PAYLOAD)
            .contains(&bytes.len())
            .then(|| self.0.decode(bytes, pcm, false).ok())
            .flatten()
            .filter(|samples| *samples <= AUDIO_SAMPLES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_opus_round_trips_a_twenty_millisecond_stereo_packet() {
        let mut encoder = OpusEncoder::new().unwrap();
        let mut decoder = OpusDecoder::new().unwrap();
        let pcm = std::array::from_fn(|i| ((i % 120) as i16 - 60) * 65);
        let mut packet = [0; MAX_PAYLOAD];
        let size = encoder.encode(&pcm, &mut packet).unwrap();
        let mut decoded = [0; AUDIO_SAMPLES * 2];
        assert_eq!(decoder.decode(&packet[..size], &mut decoded), Some(960));
        assert!(decoded.iter().any(|value| value.unsigned_abs() > 128));
        assert_eq!(decoder.decode(&[], &mut decoded), None);
    }
}
