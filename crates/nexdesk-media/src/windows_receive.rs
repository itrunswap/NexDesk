use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use nexdesk_transport::{VideoCodec, VideoFrame};
use tokio::{
    runtime::Handle,
    sync::{Notify, mpsc, oneshot},
    time::timeout,
};

use crate::{
    Codec, ControlPipe, DecodeOutput, DesktopPipes, FrameSize, MediaError, MediaStats, NativeLink,
    PixelFrame, VideoColorSpace, WindowsCodec, WindowsDecoder,
    native_transport::{NATIVE_ACTIVATE, NATIVE_FALLBACK_H264},
    still::StillReceiver,
};

const FIRST_PICTURE: Duration = Duration::from_secs(4);
const MAX_PENDING_PICTURES: usize = 32;

pub struct NativeView {
    pub(super) link: NativeLink,
    pub(super) pipes: Option<DesktopPipes>,
    first: Option<PixelFrame>,
    pictures: Arc<Pictures>,
    still: Option<StillReceiver>,
    scene: Option<(u32, FrameSize)>,
    exact: bool,
    _stop: oneshot::Sender<()>,
}

impl Drop for NativeView {
    fn drop(&mut self) {
        self.link.endpoint.disconnect();
    }
}

#[derive(Default)]
struct Pictures {
    state: Mutex<Decoded>,
    changed: Notify,
}

#[derive(Default)]
struct Decoded {
    latest: Option<(PixelFrame, Option<u32>)>,
    size: Option<FrameSize>,
    color: Option<&'static str>,
    decoded: u32,
    bytes: u64,
    decode_us: u32,
    hardware: bool,
    chroma_444: bool,
    failed_444: bool,
    codec: Option<Codec>,
    ended: bool,
}

impl Pictures {
    fn publish_decoded(
        &self,
        pending: &mut VecDeque<AccessUnitMetadata>,
        timestamp_us: i64,
        frame: PixelFrame,
        decode_us: u32,
        codec: Codec,
    ) -> Result<bool, MediaError> {
        let Some(metadata) = retire_picture(pending, timestamp_us) else {
            return Ok(false);
        };
        if (frame.width, frame.height) != (metadata.coded.width, metadata.coded.height)
            || frame.video_color_space() != metadata.color_space
            || frame.windows_texture_444().is_some() != metadata.chroma_444
        {
            return Ok(false);
        }
        let hardware = metadata.chroma_444 || frame.windows_texture().is_some();
        let frame = frame.visible_extent(metadata.visible);
        let mut state = self.state.lock().map_err(|_| MediaError::NativeTransport)?;
        state.hardware = hardware;
        state.chroma_444 = metadata.chroma_444;
        state.codec = Some(codec);
        state.size = Some(metadata.visible);
        state.color = Some(frame.color_conversion());
        state.decode_us = decode_us;
        state.decoded = state.decoded.saturating_add(1);
        state.bytes = state.bytes.saturating_add(metadata.encoded_bytes);
        state.latest = Some((frame, metadata.scene));
        self.changed.notify_one();
        Ok(true)
    }
}

impl NativeView {
    pub(super) async fn start(
        link: NativeLink,
        extended: bool,
        shell: bool,
        still_rgb: bool,
    ) -> Result<Self, MediaError> {
        let pipes = DesktopPipes::native(&link.endpoint, extended, shell)?;
        let still = (extended && still_rgb)
            .then(|| ControlPipe::native_still(&link.endpoint))
            .transpose()?
            .map(|pipe| StillReceiver::start(pipe, true));
        let pictures = Arc::new(Pictures::default());
        let (stop, stopped) = oneshot::channel();
        let runtime = Handle::current();
        let worker = pictures.clone();
        let endpoint = link.endpoint.clone();
        let negotiated = link.codec;
        let bt709_full = link.bt709_full;
        let chroma_444 = link.chroma_444;
        let control = pipes
            .control
            .native_sender()
            .ok_or(MediaError::NativeTransport)?;
        std::thread::Builder::new()
            .name("nexdesk-mf-decode".into())
            .spawn(move || {
                runtime.block_on(decode_video(
                    endpoint, stopped, &worker, negotiated, bt709_full, chroma_444, control,
                ));
                if let Ok(mut state) = worker.state.lock() {
                    state.ended = true;
                }
                worker.changed.notify_one();
            })
            .map_err(MediaError::CaptureWorker)?;
        let mut view = Self {
            link,
            pipes: Some(pipes),
            first: None,
            pictures,
            still,
            scene: None,
            exact: false,
            _stop: stop,
        };
        let first = timeout(FIRST_PICTURE, view.next_frame())
            .await
            .map_err(|_| MediaError::VideoTimeout)??
            .ok_or(MediaError::VideoTimeout)?;
        if !view
            .pipes
            .as_ref()
            .is_some_and(|pipes| pipes.control.send(NATIVE_ACTIVATE))
        {
            return Err(MediaError::NativeTransport);
        }
        view.first = Some(first);
        Ok(view)
    }

    pub(super) async fn next_frame(&mut self) -> Result<Option<PixelFrame>, MediaError> {
        if let Some(first) = self.first.take() {
            return Ok(Some(first));
        }
        loop {
            let wake = self.pictures.changed.notified();
            let decoded = {
                let mut state = self
                    .pictures
                    .state
                    .lock()
                    .map_err(|_| MediaError::NativeTransport)?;
                if state.latest.is_none() && state.ended {
                    return Ok(None);
                }
                state.latest.take()
            };
            if let Some((frame, id)) = decoded {
                let size = FrameSize {
                    width: frame.width,
                    height: frame.height,
                };
                self.scene = id.map(|id| (id, size));
                self.exact = false;
                if let Some(still) = &self.still {
                    still.set_scene(self.scene);
                    if let Some(exact) = still.matching(id, size) {
                        self.exact = true;
                        return Ok(Some(PixelFrame::exact(exact)));
                    }
                }
                return Ok(Some(frame));
            }
            if let Some(still) = &mut self.still {
                tokio::select! {
                    biased;
                    _ = wake => {}
                    changed = still.latest.changed() => {
                        if changed.is_err() { self.still = None; }
                        else if let Some((id, size)) = self.scene
                            && let Some(frame) = still.matching(Some(id), size) {
                            self.exact = true;
                            return Ok(Some(PixelFrame::exact(frame)));
                        }
                    }
                }
            } else {
                wake.await;
            }
        }
    }

    pub(super) fn stats(&self) -> MediaStats {
        let mut stats = self.link.media_stats(false);
        stats.still_rgb = Some(self.still.is_some());
        stats.still_scene = self.scene.map(|(id, _)| id);
        if let Ok(decoded) = self.pictures.state.lock() {
            stats.video_frames = decoded.decoded;
            stats.video_bytes = decoded.bytes;
            stats.frame_size = decoded.size;
            stats.video_codec = decoded.codec.map(|codec| codec.mime().into());
            stats.negotiated_codec = decoded.codec;
            stats.chroma_444_available &= !decoded.failed_444;
            stats.chroma_444 = decoded.chroma_444;
            if decoded.chroma_444 {
                stats.still_rgb = Some(false);
            }
            stats.encoded_format = match decoded.codec {
                Some(Codec::Hevc) if decoded.chroma_444 => Some("HEVC 4:4:4".into()),
                Some(Codec::Hevc) => Some("HEVC Main 4:2:0".into()),
                Some(Codec::Av1) => Some("AV1 Main 4:2:0".into()),
                _ => None,
            };
            stats.color_conversion = (if self.exact {
                Some(crate::pixels::EXACT_COLOR)
            } else {
                decoded.color
            })
            .map(str::to_owned);
            stats.decode_ms =
                (decoded.decode_us != 0).then(|| f64::from(decoded.decode_us) / 1000.0);
            stats.average_codec_ms = stats.decode_ms;
            if decoded.decoded > 0 {
                stats.codec_implementation = Some(
                    if decoded.chroma_444 {
                        "NVIDIA NVDEC"
                    } else if decoded.hardware {
                        "Media Foundation D3D11VA"
                    } else {
                        "Media Foundation Software"
                    }
                    .into(),
                );
                stats.power_efficient = Some(decoded.hardware);
            }
        }
        stats
    }
}

#[derive(Clone, Copy)]
struct AccessUnitMetadata {
    coded: FrameSize,
    visible: FrameSize,
    timestamp_us: i64,
    scene: Option<u32>,
    encoded_bytes: u64,
    color_space: VideoColorSpace,
    chroma_444: bool,
}

fn retire_picture(
    pending: &mut VecDeque<AccessUnitMetadata>,
    timestamp_us: i64,
) -> Option<AccessUnitMetadata> {
    let index = pending
        .iter()
        .position(|metadata| metadata.timestamp_us == timestamp_us)?;
    // Outputs retire in presentation order, including pictures skipped due to
    // display backpressure. Newer accepted inputs still belong to the decoder.
    pending.drain(..=index).next_back()
}

struct AccessUnit<'a> {
    metadata: AccessUnitMetadata,
    payload: &'a [u8],
}

impl<'a> AccessUnit<'a> {
    fn parse(frame: &'a VideoFrame) -> Option<Self> {
        if !frame.flags.has_metadata {
            return None;
        }
        let (info, payload) = frame.data.split_first_chunk::<20>()?;
        let coded = FrameSize {
            width: u16::from_be_bytes([info[0], info[1]]).into(),
            height: u16::from_be_bytes([info[2], info[3]]).into(),
        };
        let visible = FrameSize {
            width: u16::from_be_bytes([info[4], info[5]]).into(),
            height: u16::from_be_bytes([info[6], info[7]]).into(),
        };
        let timestamp_us = i64::from_be_bytes(info[8..16].try_into().ok()?);
        let scene = u32::from_be_bytes(info[16..].try_into().ok()?);
        if payload.is_empty()
            || !(0..=i64::MAX / 10).contains(&timestamp_us)
            || !crate::capture::valid_size(coded.width, coded.height)
            || ((coded.width | coded.height) & 1) != 0
            || !crate::capture::valid_size(visible.width, visible.height)
            || (visible != coded && crate::desktop_capture::coded_size(visible) != coded)
            || (frame.flags.chroma_444 && frame.codec != VideoCodec::Hevc)
        {
            return None;
        }
        Some(Self {
            metadata: AccessUnitMetadata {
                coded,
                visible,
                timestamp_us,
                scene: (scene != 0).then_some(scene),
                encoded_bytes: payload.len() as u64,
                chroma_444: frame.flags.chroma_444,
                color_space: if frame.flags.bt709_full {
                    VideoColorSpace::Bt709Full
                } else {
                    VideoColorSpace::Bt601Studio
                },
            },
            payload,
        })
    }
}

async fn decode_video(
    endpoint: Arc<nexdesk_transport::Endpoint>,
    mut stopped: oneshot::Receiver<()>,
    pictures: &Pictures,
    negotiated: Codec,
    bt709_full: bool,
    chroma_444: bool,
    control: mpsc::Sender<Vec<u8>>,
) {
    let mut decoder: Option<(FrameSize, Codec, VideoColorSpace, bool, WindowsDecoder)> = None;
    // Allow one new submission while an output may still match the oldest entry.
    let mut pending = VecDeque::with_capacity(MAX_PENDING_PICTURES + 1);
    let mut last_id: Option<u32> = None;
    let mut needs_idr = true;
    let mut selected = negotiated;
    let mut waiting_for_picture = None;
    let mut allow_444 = chroma_444;
    while let Some(packet) = tokio::select! {
        biased;
        _ = &mut stopped => None,
        packet = endpoint.recv_video() => packet,
    } {
        let Some(AccessUnit { metadata, payload }) = AccessUnit::parse(&packet) else {
            continue;
        };
        if packet.flags.bt709_full && !bt709_full {
            continue;
        }
        if metadata.chroma_444 && !allow_444 {
            continue;
        }
        let key = packet.flags.key_frame;
        let (codec, format) = match packet.codec {
            VideoCodec::H264 => (Codec::H264, WindowsCodec::H264),
            VideoCodec::Hevc => (Codec::Hevc, WindowsCodec::Hevc),
            VideoCodec::Av1 => (Codec::Av1, WindowsCodec::Av1),
        };
        if !metadata.chroma_444 && codec != selected {
            if codec != Codec::H264 || !key {
                continue;
            }
            selected = Codec::H264;
            waiting_for_picture = None;
        }
        let advanced = codec != Codec::H264;
        let changed_format = decoder
            .as_ref()
            .is_none_or(|(size, current, color, chroma, _)| {
                *size != metadata.coded
                    || *current != codec
                    || *color != metadata.color_space
                    || *chroma != metadata.chroma_444
            });
        let gap = last_id.is_some_and(|last| last.wrapping_add(1) != packet.frame_id);
        if !key && (needs_idr || changed_format || gap) {
            needs_idr = true;
            endpoint.request_keyframe();
            continue;
        }
        if changed_format {
            drop(decoder.take());
            pending.clear();
            match WindowsDecoder::open_native(
                format,
                metadata.coded,
                metadata.color_space,
                metadata.chroma_444,
            ) {
                Ok(next) if !advanced || next.hardware() => {
                    decoder = Some((
                        metadata.coded,
                        codec,
                        metadata.color_space,
                        metadata.chroma_444,
                        next,
                    ))
                }
                _ if advanced => {
                    if control.try_send(NATIVE_FALLBACK_H264.to_vec()).is_ok() {
                        selected = Codec::H264;
                        if metadata.chroma_444 {
                            allow_444 = false;
                            if let Ok(mut state) = pictures.state.lock() {
                                state.failed_444 = true;
                            }
                        }
                    }
                    continue;
                }
                _ => return,
            }
        }
        let Some((_, _, _, _, active)) = &mut decoder else {
            break;
        };
        let mut consumed = false;
        let mut unusable = false;
        for _ in 0..3 {
            let decoded = active.push(payload, metadata.timestamp_us, key);
            if advanced && !active.hardware() {
                unusable = true;
                break;
            }
            match decoded {
                Ok(DecodeOutput::Frame {
                    frame,
                    timestamp_us,
                    decode_us,
                    consumed: accepted,
                }) => {
                    consumed = accepted;
                    if accepted {
                        pending.push_back(metadata);
                    }
                    let Ok(published) = pictures.publish_decoded(
                        &mut pending,
                        timestamp_us,
                        frame,
                        decode_us,
                        codec,
                    ) else {
                        return;
                    };
                    if published {
                        waiting_for_picture = None;
                    }
                    if consumed {
                        break;
                    }
                }
                Ok(DecodeOutput::MoreInput) => {
                    consumed = true;
                    pending.push_back(metadata);
                    if advanced
                        && waiting_for_picture
                            .get_or_insert_with(std::time::Instant::now)
                            .elapsed()
                            >= Duration::from_millis(750)
                    {
                        unusable = true;
                    }
                    break;
                }
                Ok(DecodeOutput::SurfaceBusy { timestamp_us }) => {
                    consumed = true;
                    pending.push_back(metadata);
                    retire_picture(&mut pending, timestamp_us);
                    // Hardware is decoding. An occupied renderer must not
                    // trigger the stalled decoder or codec fallback path.
                    waiting_for_picture = None;
                    break;
                }
                Ok(DecodeOutput::NeedsKeyFrame) => break,
                Err(_) => {
                    unusable = true;
                    break;
                }
            }
        }
        if advanced && unusable {
            if control.try_send(NATIVE_FALLBACK_H264.to_vec()).is_ok() {
                selected = Codec::H264;
                if metadata.chroma_444 {
                    allow_444 = false;
                    if let Ok(mut state) = pictures.state.lock() {
                        state.failed_444 = true;
                    }
                }
            }
            decoder = None;
            pending.clear();
            needs_idr = true;
            continue;
        }
        needs_idr = !consumed;
        if consumed {
            if pending.len() > MAX_PENDING_PICTURES {
                pending.pop_front();
            }
            last_id = Some(packet.frame_id);
        } else {
            // A failed MFT and a broken prediction chain both require a fresh IDR.
            decoder = None;
            pending.clear();
            endpoint.request_keyframe();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_and_busy_outputs_retire_the_matching_access_units() {
        let coded = FrameSize {
            width: 8,
            height: 8,
        };
        let previous = AccessUnitMetadata {
            coded,
            visible: FrameSize {
                width: 7,
                height: 6,
            },
            timestamp_us: 100,
            scene: Some(12),
            encoded_bytes: 123,
            color_space: VideoColorSpace::Bt601Studio,
            chroma_444: false,
        };
        let current = AccessUnitMetadata {
            visible: FrameSize {
                width: 8,
                height: 7,
            },
            timestamp_us: 200,
            scene: Some(13),
            encoded_bytes: 456,
            color_space: VideoColorSpace::Bt709Full,
            ..previous
        };
        let stale = AccessUnitMetadata {
            timestamp_us: 50,
            ..previous
        };
        let busy = AccessUnitMetadata {
            timestamp_us: 150,
            ..previous
        };
        let mut pending = VecDeque::from([stale, previous, busy, current]);
        let pictures = Pictures::default();
        let frame = PixelFrame::exact(crate::still::ExactFrame {
            id: 12,
            size: coded,
            rgba: Arc::new(vec![0; (coded.width * coded.height * 4) as usize]),
        });

        assert!(
            pictures
                .publish_decoded(&mut pending, previous.timestamp_us, frame, 400, Codec::H264)
                .unwrap()
        );
        let state = pictures.state.lock().unwrap();
        let (frame, scene) = state.latest.as_ref().expect("delayed frame is published");
        assert_eq!((frame.width, frame.height), (7, 6));
        assert_eq!(*scene, previous.scene);
        assert_eq!(state.size, Some(previous.visible));
        assert_eq!(state.decoded, 1);
        assert_eq!(state.bytes, previous.encoded_bytes);
        assert_eq!(
            retire_picture(&mut pending, busy.timestamp_us)
                .unwrap()
                .timestamp_us,
            busy.timestamp_us
        );
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].timestamp_us, current.timestamp_us);
    }
}
