use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, AtomicU64, Ordering::Relaxed},
};
use std::time::Duration;

#[cfg(feature = "webrtc")]
use libwebrtc::{
    audio_frame::AudioFrame,
    audio_source::native::NativeAudioSource,
    audio_stream::native::{NativeAudioStream, NativeAudioStreamOptions},
    audio_track::RtcAudioTrack,
};
#[cfg(feature = "webrtc")]
use nexdesk_platform::AUDIO_RATE;
use nexdesk_platform::{AUDIO_CHANNELS, AUDIO_SAMPLES, AudioCapture, AudioOutput, AudioStatus};
#[cfg(target_os = "windows")]
use nexdesk_transport::{Endpoint, packet::MAX_PAYLOAD};
use serde::Serialize;
#[cfg(feature = "webrtc")]
use tokio::sync::mpsc;
use tokio::{task::JoinHandle, time::MissedTickBehavior};
#[cfg(feature = "webrtc")]
use tokio_stream::StreamExt;

#[cfg(feature = "webrtc")]
pub(crate) async fn send(source: NativeAudioSource, capture: Arc<Mutex<AudioCapture>>) {
    let mut clock = tokio::time::interval(Duration::from_millis(10));
    clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut frame = AudioFrame::new(AUDIO_RATE, AUDIO_CHANNELS, AUDIO_RATE / 100);
    loop {
        clock.tick().await;
        let borrowed = capture.lock().ok().and_then(|device| device.next());
        let output = frame.data.to_mut();
        if let Some(samples) = borrowed {
            output.copy_from_slice(&samples);
        } else {
            output.fill(0);
        }
        if source.capture_frame(&frame).await.is_err() {
            return;
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) async fn send_native(endpoint: Arc<Endpoint>, capture: Arc<Mutex<AudioCapture>>) {
    let Some(mut encoder) = crate::opus::OpusEncoder::new() else {
        return;
    };
    let mut clock = tokio::time::interval(Duration::from_millis(10));
    clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut pcm = [0; AUDIO_SAMPLES * 2];
    let mut packet = [0; MAX_PAYLOAD];
    loop {
        for half in pcm.chunks_exact_mut(AUDIO_SAMPLES) {
            clock.tick().await;
            if let Some(samples) = capture.lock().ok().and_then(|device| device.next()) {
                half.copy_from_slice(&samples);
            } else {
                half.fill(0);
            }
        }
        if endpoint.is_closed() {
            return;
        }
        if let Some(size) = encoder.encode(&pcm, &mut packet) {
            let _ = endpoint.send_audio(packet[..size].to_vec());
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct SoundStatus {
    pub decoded: u64,
    pub non_silent: u64,
    pub output: AudioStatus,
}

#[derive(Default)]
struct Counters {
    decoded: AtomicU64,
    non_silent: AtomicU64,
    output: Mutex<AudioStatus>,
}

pub struct ReceivedSound {
    counters: Arc<Counters>,
    task: JoinHandle<()>,
}

impl ReceivedSound {
    #[cfg(feature = "webrtc")]
    pub(crate) fn start(track: mpsc::Receiver<RtcAudioTrack>, gain: Arc<AtomicU8>) -> Self {
        let counters = Arc::new(Counters::default());
        let task = tokio::spawn(receive(track, gain, counters.clone()));
        Self { counters, task }
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn start_native(endpoint: Arc<Endpoint>, gain: Arc<AtomicU8>) -> Self {
        let counters = Arc::new(Counters::default());
        let task = tokio::spawn(receive_native(endpoint, gain, counters.clone()));
        Self { counters, task }
    }

    pub fn status(&self) -> SoundStatus {
        SoundStatus {
            decoded: self.counters.decoded.load(Relaxed),
            non_silent: self.counters.non_silent.load(Relaxed),
            output: self
                .counters
                .output
                .lock()
                .map(|status| *status)
                .unwrap_or_default(),
        }
    }
}

impl Drop for ReceivedSound {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(feature = "webrtc")]
async fn receive(
    mut track: mpsc::Receiver<RtcAudioTrack>,
    gain: Arc<AtomicU8>,
    counters: Arc<Counters>,
) {
    let Some(track) = track.recv().await else {
        return;
    };
    let mut stream = NativeAudioStream::with_options(
        track,
        AUDIO_RATE as i32,
        AUDIO_CHANNELS as i32,
        NativeAudioStreamOptions {
            queue_size_frames: Some(6),
        },
    );
    let mut output = None;
    while let Some(frame) = stream.next().await {
        play(&mut output, &frame.data, gain.load(Relaxed), &counters);
    }
}

#[cfg(target_os = "windows")]
async fn receive_native(endpoint: Arc<Endpoint>, gain: Arc<AtomicU8>, counters: Arc<Counters>) {
    let Some(mut decoder) = crate::opus::OpusDecoder::new() else {
        return;
    };
    let mut output = None;
    let mut pcm = [0; AUDIO_SAMPLES * 2];
    while let Some(packet) = endpoint.recv_audio().await {
        if let Some(samples) = decoder.decode(&packet, &mut pcm) {
            play(
                &mut output,
                &pcm[..samples * AUDIO_CHANNELS as usize],
                gain.load(Relaxed),
                &counters,
            );
        }
    }
}

fn play(output: &mut Option<AudioOutput>, samples: &[i16], volume: u8, counters: &Counters) {
    counters.decoded.fetch_add(1, Relaxed);
    if samples.iter().any(|&value| value.unsigned_abs() > 24) {
        counters.non_silent.fetch_add(1, Relaxed);
    }
    if volume > 0 && output.is_none() {
        *output = AudioOutput::start(volume).ok();
    }
    if let Some(output) = output {
        output.volume(volume);
        if volume > 0 {
            for period in samples.chunks_exact(AUDIO_SAMPLES) {
                output.submit(period);
            }
        }
        if let Ok(mut status) = counters.output.lock() {
            *status = output.status();
        }
    }
}
