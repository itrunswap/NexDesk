//! Lossless desktop pixels for a stable scene. The video itself identifies the
//! scene order and visible geometry. A complete new still can also overtake
//! a delayed video frame without letting the older picture repaint the screen.
use std::{
    io::{Read, Write},
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use flate2::{Compression, bufread::ZlibDecoder, write::ZlibEncoder};
#[cfg(feature = "webrtc")]
use libwebrtc::peer_connection::PeerConnection;
use tokio::{sync::watch, task::JoinHandle};

use crate::{ControlPipe, FrameSize, capture::valid_size, channel};

const ATTRIBUTE: &str = "a=x-nexdesk-still:rgb-v1";
#[cfg(feature = "webrtc")]
const LARGE_ATTRIBUTE: &str = "a=x-nexdesk-still:max-2m";
const SETTLE: Duration = Duration::from_millis(100);
const BURST_GAP: Duration = Duration::from_millis(420);
const LEGACY_MAX_COMPRESSED: usize = 1024 * 1024;
const MAX_COMPRESSED: usize = 2 * LEGACY_MAX_COMPRESSED;
const DIRECT_BYTES_PER_SECOND: u32 = 2_000_000;
const RELAY_BYTES_PER_SECOND: u32 = 500_000;
const CHUNK: usize = 8 * 1024;
const HEADER: usize = 16;

pub(crate) fn advertised(sdp: &str) -> bool {
    channel::advertised(sdp, ATTRIBUTE)
}

pub(crate) fn advertise(sdp: &mut String) {
    channel::advertise(sdp, ATTRIBUTE);
}

#[cfg(feature = "webrtc")]
pub(crate) fn large_frames(sdp: &str) -> bool {
    advertised(sdp) && channel::advertised(sdp, LARGE_ATTRIBUTE)
}

#[cfg(feature = "webrtc")]
pub(crate) fn advertise_large(sdp: &mut String) {
    channel::advertise(sdp, LARGE_ATTRIBUTE);
}

fn compressed_limit(large_frames: bool) -> usize {
    if large_frames {
        MAX_COMPRESSED
    } else {
        LEGACY_MAX_COMPRESSED
    }
}

struct Snapshot {
    id: u32,
    size: FrameSize,
    bgra: Arc<Vec<u8>>,
    bytes_per_second: u32,
}

pub(crate) struct StillSource {
    latest: watch::Sender<Option<Arc<Snapshot>>>,
    next: AtomicU32,
    sent: Arc<AtomicU64>,
    displayed: Arc<AtomicU32>,
}

impl StillSource {
    #[cfg(feature = "webrtc")]
    pub(crate) fn start(
        pipe: ControlPipe,
        peer: PeerConnection,
        routed: bool,
        large_frames: bool,
    ) -> (Self, Worker) {
        Self::start_on(pipe, LinkEstimate::WebRtc(peer), routed, large_frames)
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn start_native(pipe: ControlPipe, link: crate::NativeLink) -> (Self, Worker) {
        let relayed = link.path.relayed;
        Self::start_on(pipe, LinkEstimate::Native(link), relayed, true)
    }

    fn start_on(
        pipe: ControlPipe,
        peer: LinkEstimate,
        routed: bool,
        large_frames: bool,
    ) -> (Self, Worker) {
        let (latest, receiver) = watch::channel(None);
        let sent = Arc::new(AtomicU64::new(0));
        let displayed = Arc::new(AtomicU32::new(0));
        let worker = Worker(tokio::spawn(send_snapshots(
            pipe,
            receiver,
            peer,
            LinkBudget::new(routed),
            compressed_limit(large_frames),
            sent.clone(),
            displayed.clone(),
        )));
        (
            Self {
                latest,
                next: AtomicU32::new(1),
                sent,
                displayed,
            },
            worker,
        )
    }

    pub(crate) fn clear(&self) {
        let mut cancelled = None;
        self.latest.send_if_modified(|slot| {
            self.displayed.store(0, Relaxed);
            cancelled = slot.take();
            cancelled.is_some()
        });
    }

    fn next_id(&self) -> u32 {
        loop {
            let id = self.next.fetch_add(1, Relaxed);
            if id != 0 {
                return id;
            }
        }
    }

    pub(crate) fn stats(&self) -> (Option<u32>, u64) {
        (
            self.latest.borrow().as_ref().map(|s| s.id),
            self.sent.load(Relaxed),
        )
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn begin_surface_scene(&self) -> u32 {
        self.clear();
        self.next_id()
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn publish_surface(
        &self,
        id: u32,
        size: FrameSize,
        bgra: Vec<u8>,
        budget: impl Fn() -> u32,
    ) {
        if !valid_size(size.width, size.height)
            || bgra.len() != (size.width * size.height * 4) as usize
        {
            return;
        }
        self.latest.send_if_modified(|slot| {
            let bytes_per_second = budget();
            if bytes_per_second == 0 || slot.is_some() {
                return false;
            }
            *slot = Some(Arc::new(Snapshot {
                id,
                size,
                bgra: Arc::new(bgra),
                bytes_per_second,
            }));
            true
        });
    }
}

pub(crate) struct Worker(JoinHandle<()>);

impl Drop for Worker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Tag a candidate on its first video frame, including when an encoder later
/// suppresses duplicates. Publish its pixels only after confirming stability.
#[derive(Default)]
pub(crate) struct StillDetector {
    candidate: Arc<Vec<u8>>,
    scene: Option<(u32, FrameSize, Instant)>,
    last_copy: Option<Instant>,
    refreshed: Option<(u32, Instant, Instant)>,
    probe: Option<(FrameSize, u64)>,
    last_change: Option<Instant>,
    defer_until: Option<Instant>,
}

impl StillDetector {
    pub(crate) fn observe(
        &mut self,
        source: &StillSource,
        pixels: &[u8],
        stride: usize,
        size: FrameSize,
        budget: impl Fn() -> u32,
        now: Instant,
    ) -> Option<u32> {
        let Some((row, pixels)) = visible_bgra(pixels, stride, size) else {
            self.reset(source);
            return None;
        };
        if budget() == 0 {
            self.reset(source);
            return Some(source.next_id());
        }
        // During scrolling or rapid page changes the interactive encoder gets
        // the whole frame budget. Sparse probes may defer a correction, but
        // only a complete RGB comparison can ever certify it.
        let height = size.height as usize;
        let mut fingerprint = 0u64;
        for y in 0..8 {
            for x in 0..8 {
                let i = (y * height / 8) * stride + (x * size.width as usize / 8) * 4;
                let sample = u32::from_le_bytes([pixels[i], pixels[i + 1], pixels[i + 2], 0]);
                fingerprint = fingerprint.rotate_left(9).wrapping_add(u64::from(sample));
            }
        }
        let probe = (size, fingerprint);
        let moved = self.probe.replace(probe).is_some_and(|old| old != probe);
        if moved {
            self.changed(now);
        }
        if self.defer_until.is_some_and(|end| now < end) {
            if self.scene.take().is_some() {
                source.clear();
            }
            return Some(source.next_id());
        }
        if let Some((id, old_size, since)) = self.scene
            && old_size == size
            && self
                .candidate
                .chunks_exact(row)
                .zip(pixels.chunks(stride))
                .all(|(old, new)| same_rgb(old, &new[..row]))
        {
            if now.duration_since(since) >= SETTLE && source.latest.borrow().is_none() {
                source.latest.send_if_modified(|slot| {
                    // Check under the same watch lock used to retract snapshots
                    // when a quality change disables this path.
                    let bytes_per_second = budget();
                    if bytes_per_second == 0 || slot.is_some() {
                        return false;
                    }
                    *slot = Some(Arc::new(Snapshot {
                        id,
                        size,
                        bgra: self.candidate.clone(),
                        bytes_per_second,
                    }));
                    true
                });
            }
            return Some(id);
        }
        source.clear();
        if !moved && self.scene.is_some() {
            self.changed(now);
        }
        // During animation invalidate stale detail on the very first changed
        // pixel, but take at most ~12 new full-screen reference copies per second.
        let id = source.next_id();
        if self
            .last_copy
            .is_some_and(|since| now.duration_since(since) < Duration::from_millis(80))
        {
            self.scene = None;
            return Some(id);
        }
        if Arc::get_mut(&mut self.candidate).is_none() {
            self.candidate = Arc::default();
        }
        let candidate = Arc::get_mut(&mut self.candidate).expect("exclusive candidate");
        candidate.clear();
        candidate.reserve(row * height);
        if stride == row {
            candidate.extend_from_slice(pixels);
        } else {
            for line in pixels.chunks(stride) {
                candidate.extend_from_slice(&line[..row]);
            }
        }
        self.scene = Some((id, size, now));
        self.last_copy = Some(now);
        self.refreshed = Some((id, now, now));
        Some(id)
    }

    fn reset(&mut self, source: &StillSource) {
        if !self.candidate.is_empty() {
            source.clear();
            self.candidate = Arc::default();
        }
        self.scene = None;
        self.refreshed = None;
        self.last_copy = None;
        self.probe = None;
        self.last_change = None;
        self.defer_until = None;
    }

    fn changed(&mut self, now: Instant) {
        if self
            .last_change
            .replace(now)
            .is_some_and(|last| now.duration_since(last) < BURST_GAP)
        {
            self.defer_until = Some(now + SETTLE);
        }
    }

    /// Continue polling the capturer at interactive cadence. After the tagged
    /// reference has settled, convert and submit only a heartbeat on repeats.
    pub(crate) fn needs_video(
        &mut self,
        source: &StillSource,
        id: Option<u32>,
        now: Instant,
    ) -> bool {
        let Some(id) = id else {
            // A negotiated detector only omits the marker for an invalid capture.
            return false;
        };
        let (scene, first, last) = self.refreshed.get_or_insert((id, now, now));
        if *scene != id {
            *scene = id;
            *first = now;
            *last = now;
            return true;
        }
        if source.displayed.load(Relaxed) != id
            || now.duration_since(*first) < Duration::from_millis(700)
            || now.duration_since(*last) >= Duration::from_millis(200)
        {
            *last = now;
            return true;
        }
        false
    }
}

fn visible_bgra(pixels: &[u8], stride: usize, size: FrameSize) -> Option<(usize, &[u8])> {
    if !valid_size(size.width, size.height) {
        return None;
    }
    let row = size.width as usize * 4;
    if stride < row {
        return None;
    }
    // The last visible row does not need trailing stride padding.
    let length = (size.height as usize - 1)
        .checked_mul(stride)?
        .checked_add(row)?;
    Some((row, pixels.get(..length)?))
}

fn same_rgb(a: &[u8], b: &[u8]) -> bool {
    a == b
        || a.chunks_exact(4)
            .zip(b.chunks_exact(4))
            .all(|(a, b)| a[..3] == b[..3])
}

fn compress(snapshot: &Snapshot, limit: usize, current: impl Fn() -> bool) -> Option<Vec<u8>> {
    // Clearing a page or switching to a blank canvas is common. Represent a
    // uniform screen by one color even on a narrow link, at any resolution.
    let color = snapshot.bgra.get(..3)?;
    let mut uniform = true;
    for chunk in snapshot.bgra.chunks(4 * 4096) {
        if !current() {
            return None;
        }
        if !chunk.chunks_exact(4).all(|p| &p[..3] == color) {
            uniform = false;
            break;
        }
    }
    if uniform {
        return current().then(|| vec![1, color[0], color[1], color[2]]);
    }
    // Even a noisy wallpaper must not cause an unbounded compression buffer.
    // Repeated glyphs and flat rows benefit from a longer DEFLATE match search.
    // The wire format is identical for old receivers. Work stays on one blocking worker.
    let mut output = ZlibEncoder::new(vec![0], Compression::new(5));
    let mut bgr = [0; 3 * 4096];
    for chunk in snapshot.bgra.chunks(4 * 4096) {
        if !current() {
            return None;
        }
        for (in_pixel, out_pixel) in chunk.chunks_exact(4).zip(bgr.chunks_exact_mut(3)) {
            out_pixel.copy_from_slice(&in_pixel[..3]);
        }
        output.write_all(&bgr[..chunk.len() / 4 * 3]).ok()?;
        if output.get_ref().len() > limit {
            return None;
        }
    }
    if !current() {
        return None;
    }
    let packed = output.finish().ok()?;
    (packed.len() <= limit).then_some(packed)
}

struct LinkBudget {
    measured_at: Option<Instant>,
    bytes_per_second: u32,
    routed: bool,
}

enum LinkEstimate {
    #[cfg(feature = "webrtc")]
    WebRtc(PeerConnection),
    #[cfg(target_os = "windows")]
    Native(crate::NativeLink),
    #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
    #[allow(dead_code)]
    Unavailable,
}

impl LinkBudget {
    fn new(routed: bool) -> Self {
        Self {
            measured_at: None,
            bytes_per_second: 0,
            routed,
        }
    }

    fn rate(bps: f64, relayed: bool) -> u32 {
        if !bps.is_finite() || bps <= 0.0 {
            return 0;
        }
        let cap = if relayed {
            RELAY_BYTES_PER_SECOND
        } else {
            DIRECT_BYTES_PER_SECOND
        };
        // Bits / 8 = bytes. Allow at most one quarter of the selected pair's estimate.
        (bps / 32.0).min(f64::from(cap)) as u32
    }

    async fn update(&mut self, peer: &LinkEstimate) {
        if self.measured_at.is_some_and(|last| {
            last.elapsed()
                < if self.bytes_per_second == 0 {
                    Duration::from_millis(100)
                } else {
                    Duration::from_secs(1)
                }
        }) {
            return;
        }
        self.measured_at = Some(Instant::now());
        self.bytes_per_second = 0;
        match peer {
            #[cfg(feature = "webrtc")]
            LinkEstimate::WebRtc(peer) => {
                let Ok(Ok(stats)) =
                    tokio::time::timeout(Duration::from_millis(100), peer.get_stats()).await
                else {
                    return;
                };
                if let Some(pair) = crate::peer::selected_pair(&stats) {
                    let relayed = crate::peer::selected_relay(&stats).unwrap_or(self.routed);
                    self.bytes_per_second = Self::rate(pair.available_outgoing_bitrate, relayed);
                }
            }
            #[cfg(target_os = "windows")]
            LinkEstimate::Native(link) => {
                let stats = link.endpoint.stats();
                if stats.congestion != nexdesk_transport::CongestionState::Overuse {
                    self.bytes_per_second = Self::rate(f64::from(stats.target_bps), self.routed);
                }
            }
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            LinkEstimate::Unavailable => {}
        }
    }
}

async fn send_snapshots(
    mut pipe: ControlPipe,
    mut receiver: watch::Receiver<Option<Arc<Snapshot>>>,
    peer: LinkEstimate,
    mut link: LinkBudget,
    compressed_limit: usize,
    sent_bytes: Arc<AtomicU64>,
    displayed: Arc<AtomicU32>,
) {
    if !pipe.wait_open().await {
        return;
    }
    loop {
        tokio::select! {
            changed = receiver.changed() => if changed.is_err() { break; },
            ack = pipe.recv() => {
                let Some(ack) = ack else { break; };
                if let Ok(bytes) = <[u8; 4]>::try_from(ack.as_slice()) {
                    let id = u32::from_be_bytes(bytes);
                    let active = receiver.borrow();
                    if active.as_ref().is_some_and(|s| s.id == id) {
                        displayed.store(id, Relaxed);
                    }
                }
                continue;
            }
        }
        let Some(snapshot) = receiver.borrow_and_update().clone() else {
            continue;
        };
        let work = snapshot.clone();
        let latest = receiver.clone();
        let Ok(Some(bytes)) = tokio::task::spawn_blocking(move || {
            compress(&work, compressed_limit, || {
                matches!(latest.has_changed(), Ok(false))
            })
        })
        .await
        else {
            continue;
        };
        // Cancellation takes priority even while a stats request, pacing delay
        // or data channel send is pending. Compression checks the same watch
        // version between chunks on the blocking thread.
        tokio::select! {
            biased;
            changed = receiver.changed() => {
                if changed.is_err() { break; }
                receiver.mark_changed();
            }
            sent = send_snapshot(&pipe, &peer, &mut link, &snapshot, &bytes, &sent_bytes) => {
                if !sent { break; }
            }
        }
    }
}

async fn send_snapshot(
    pipe: &ControlPipe,
    peer: &LinkEstimate,
    link: &mut LinkBudget,
    snapshot: &Snapshot,
    bytes: &[u8],
    sent_bytes: &AtomicU64,
) -> bool {
    for (i, chunk) in bytes.chunks(CHUNK).enumerate() {
        let rate = loop {
            link.update(peer).await;
            let rate = snapshot.bytes_per_second.min(link.bytes_per_second);
            if rate >= 16_000 {
                break rate;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let mut packet = Vec::with_capacity(HEADER + chunk.len());
        packet.extend_from_slice(&snapshot.id.to_be_bytes());
        packet.extend_from_slice(&(snapshot.size.width as u16).to_be_bytes());
        packet.extend_from_slice(&(snapshot.size.height as u16).to_be_bytes());
        packet.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        packet.extend_from_slice(&((i * CHUNK) as u32).to_be_bytes());
        packet.extend_from_slice(chunk);
        if !pipe.send_wait(&packet).await {
            return false;
        }
        sent_bytes.fetch_add(chunk.len() as u64, Relaxed);
        tokio::time::sleep(Duration::from_secs_f64(
            chunk.len() as f64 / f64::from(rate),
        ))
        .await;
    }
    true
}

struct Assembly {
    id: u32,
    size: FrameSize,
    length: usize,
    bytes: Vec<u8>,
}

impl Assembly {
    fn push(slot: &mut Option<Self>, packet: &[u8], limit: usize) -> Option<Self> {
        if !(HEADER + 1..=HEADER + CHUNK).contains(&packet.len()) {
            *slot = None;
            return None;
        }
        let id = u32::from_be_bytes(packet[..4].try_into().ok()?);
        let size = FrameSize {
            width: u16::from_be_bytes(packet[4..6].try_into().ok()?).into(),
            height: u16::from_be_bytes(packet[6..8].try_into().ok()?).into(),
        };
        let length = u32::from_be_bytes(packet[8..12].try_into().ok()?) as usize;
        let offset = u32::from_be_bytes(packet[12..16].try_into().ok()?) as usize;
        let data = &packet[HEADER..];
        if id == 0
            || !valid_size(size.width, size.height)
            || !(1..=limit).contains(&length)
            || offset > length
            || data.len() != CHUNK.min(length - offset)
        {
            *slot = None;
            return None;
        }
        if offset == 0 {
            *slot = Some(Self {
                id,
                size,
                length,
                bytes: Vec::with_capacity(length),
            });
        }
        let assembly = slot.as_mut()?;
        if assembly.id != id
            || assembly.size != size
            || assembly.length != length
            || assembly.bytes.len() != offset
        {
            *slot = None;
            return None;
        }
        assembly.bytes.extend_from_slice(data);
        if assembly.bytes.len() == length {
            slot.take()
        } else {
            None
        }
    }

    fn decode(self) -> Option<ExactFrame> {
        let length = (self.size.width * self.size.height * 4) as usize;
        let (mode, data) = self.bytes.split_first()?;
        let rgba = match (*mode, data) {
            (1, [b, g, r]) => {
                let mut rgba = vec![0; length];
                for pixel in rgba.chunks_exact_mut(4) {
                    pixel.copy_from_slice(&[*r, *g, *b, 255]);
                }
                rgba
            }
            (0, packed) => {
                let mut rgba = vec![0; length];
                let mut decoder = ZlibDecoder::new(packed);
                decoder.read_exact(&mut rgba[..length / 4 * 3]).ok()?;
                if decoder.read(&mut [0]).ok()? != 0 || decoder.total_in() as usize != packed.len()
                {
                    return None;
                }
                for i in (0..length / 4).rev() {
                    let src = i * 3;
                    let pixel = [rgba[src + 2], rgba[src + 1], rgba[src], 255];
                    rgba[i * 4..i * 4 + 4].copy_from_slice(&pixel);
                }
                rgba
            }
            _ => return None,
        };
        Some(ExactFrame {
            id: self.id,
            size: self.size,
            rgba: rgba.into(),
        })
    }
}

#[derive(Clone)]
pub(crate) struct ExactFrame {
    pub(crate) id: u32,
    pub(crate) size: FrameSize,
    pub(crate) rgba: Arc<Vec<u8>>,
}

/// Require dimensions witnessed on authenticated video. Limit lookahead to
/// roughly a minute at 240 FPS; serial arithmetic also handles the u32 wrap.
pub(crate) fn may_present(current: Option<(u32, FrameSize)>, id: u32, size: FrameSize) -> bool {
    current.is_some_and(|(previous, extent)| {
        extent == size && id != 0 && id.wrapping_sub(previous) <= 16_384
    })
}

pub(crate) fn older(id: u32, floor: u32) -> bool {
    id.wrapping_sub(floor) > i32::MAX as u32
}

pub(crate) struct StillReceiver {
    pub(crate) latest: watch::Receiver<Option<ExactFrame>>,
    scene: watch::Sender<Option<(u32, FrameSize)>>,
    _worker: Worker,
}

impl StillReceiver {
    pub(crate) fn start(mut pipe: ControlPipe, large_frames: bool) -> Self {
        let limit = compressed_limit(large_frames);
        let (send, latest) = watch::channel(None);
        let (scene, mut displayed) = watch::channel(None);
        let worker = tokio::spawn(async move {
            let mut assembly = None;
            let mut pending = None;
            loop {
                tokio::select! {
                    changed = displayed.changed() => {
                        if changed.is_err() { break; }
                        let active = *displayed.borrow_and_update();
                        send.send_if_modified(|value: &mut Option<ExactFrame>| {
                            if value.as_ref().is_some_and(|frame| !may_present(active, frame.id, frame.size)) {
                                *value = None;
                                true
                            } else { false }
                        });
                        if let Some(frame) = send.borrow().as_ref()
                            && active == Some((frame.id, frame.size)) {
                            pipe.send(&frame.id.to_be_bytes());
                        }
                    }
                    packet = pipe.recv() => {
                        let Some(packet) = packet else { break; };
                        if let Some(done) = Assembly::push(&mut assembly, &packet, limit) { pending = Some(done); }
                    }
                }
                // A full, self-contained RGB image can advance within a known
                // video extent. Partial data and unknown geometry never display.
                let active = *displayed.borrow();
                if pending.as_ref().is_some_and(|s| {
                    may_present(active, s.id, s.size)
                        && send
                            .borrow()
                            .as_ref()
                            .is_none_or(|old| old.id != s.id && !older(s.id, old.id))
                }) && let Some(done) = pending.take()
                    && let Ok(Some(frame)) =
                        tokio::task::spawn_blocking(move || done.decode()).await
                    && may_present(*displayed.borrow(), frame.id, frame.size)
                {
                    let id = frame.id;
                    let confirmed = *displayed.borrow() == Some((id, frame.size));
                    send.send_replace(Some(frame));
                    // Only idle the expensive video conversion once the peer
                    // has received both the matching RTP image and its detail.
                    if confirmed {
                        pipe.send(&id.to_be_bytes());
                    }
                }
            }
        });
        Self {
            latest,
            scene,
            _worker: Worker(worker),
        }
    }

    pub(crate) fn set_scene(&self, scene: Option<(u32, FrameSize)>) {
        self.scene.send_if_modified(|old| {
            if *old == scene {
                false
            } else {
                *old = scene;
                true
            }
        });
    }

    pub(crate) fn matching(&self, id: Option<u32>, size: FrameSize) -> Option<ExactFrame> {
        self.latest
            .borrow()
            .as_ref()
            .filter(|frame| Some(frame.id) == id && frame.size == size)
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> StillSource {
        StillSource {
            latest: watch::channel(None).0,
            next: AtomicU32::new(1),
            sent: Arc::default(),
            displayed: Arc::default(),
        }
    }

    #[test]
    fn only_the_matching_stable_scene_gets_opaque_rgb() {
        let source = source();
        let mut detector = StillDetector::default();
        let now = Instant::now();
        let size = FrameSize {
            width: 2,
            height: 2,
        };
        let mut pixels = [7; 24];
        pixels[0..4].copy_from_slice(&[1, 2, 3, 0]);
        let first = detector
            .observe(&source, &pixels, 12, size, || 80_000, now)
            .unwrap();
        assert!(source.latest.borrow().is_none());
        pixels[3] = 99;
        pixels[8] = 95; // row padding
        assert_eq!(
            detector.observe(&source, &pixels, 12, size, || 80_000, now + SETTLE),
            Some(first)
        );
        let shot = source.latest.borrow().clone().unwrap();
        let bytes = compress(&shot, MAX_COMPRESSED, || true).unwrap();
        let decoded = Assembly {
            id: first,
            size,
            length: bytes.len(),
            bytes,
        }
        .decode()
        .unwrap();
        assert_eq!(&decoded.rgba[..4], &[3, 2, 1, 255]);
        assert_eq!(decoded.rgba.len(), 16);
        assert!(decoded.rgba.chunks_exact(4).all(|p| p[3] == 255));
        pixels[16] += 1; // one displayed pixel on the last row
        let changed = detector.observe(&source, &pixels, 12, size, || 80_000, now + SETTLE * 2);
        assert_ne!(changed, Some(first));
        assert!(source.latest.borrow().is_none());
        assert!(detector.needs_video(&source, changed, now + SETTLE * 2));
        assert_ne!(
            detector.observe(&source, &pixels, 12, size, || 0, now + SETTLE * 3),
            changed
        );
        assert!(source.latest.borrow().is_none());
    }

    #[test]
    fn invalid_capture_layout_is_ignored_before_sampling_or_allocating() {
        let source = source();
        let mut detector = StillDetector::default();
        let now = Instant::now();
        let size = FrameSize {
            width: 2,
            height: 2,
        };
        let pixels = [5; 20];
        for (extent, stride, bytes) in [
            (FrameSize { width: 0, ..size }, 8, &pixels[..]),
            (FrameSize { height: 0, ..size }, 8, &pixels[..]),
            (
                FrameSize {
                    width: u32::MAX,
                    ..size
                },
                8,
                &pixels[..],
            ),
            (size, 7, &pixels[..]),
            (size, 8, &pixels[..0]),
            (size, 12, &pixels[..19]),
            (size, usize::MAX, &pixels[..]),
            (FrameSize { height: 3, ..size }, usize::MAX, &pixels[..]),
        ] {
            for budget in [0, 80_000] {
                assert_eq!(
                    detector.observe(&source, bytes, stride, extent, || budget, now),
                    None
                );
            }
        }
        assert!(!detector.needs_video(&source, None, now));
        assert!(source.latest.borrow().is_none());
        assert_eq!(
            detector.observe(&source, &pixels, 12, size, || 80_000, now),
            Some(1)
        );
    }

    #[test]
    fn invalid_capture_retracts_the_published_still_and_restarts_settling() {
        let source = source();
        let mut detector = StillDetector::default();
        let start = Instant::now();
        let size = FrameSize {
            width: 2,
            height: 2,
        };
        let pixels = [5; 16];
        let before = detector
            .observe(&source, &pixels, 8, size, || 80_000, start)
            .unwrap();
        let now = start + SETTLE;
        detector.observe(&source, &pixels, 8, size, || 80_000, now);
        assert_eq!(source.stats().0, Some(before));
        source.displayed.store(before, Relaxed);

        assert_eq!(
            detector.observe(&source, &pixels[..15], 8, size, || 80_000, now),
            None
        );
        assert!(source.latest.borrow().is_none());
        assert_eq!(source.displayed.load(Relaxed), 0);
        let after = detector
            .observe(&source, &pixels, 8, size, || 80_000, now)
            .unwrap();
        assert_ne!(after, before);
        assert!(detector.needs_video(&source, Some(after), now));
        assert!(source.latest.borrow().is_none());
        detector.observe(&source, &pixels, 8, size, || 80_000, now + SETTLE);
        assert_eq!(source.stats().0, Some(after));
    }

    #[test]
    fn last_visible_row_is_copied_and_compared_without_trailing_padding() {
        let source = source();
        let mut detector = StillDetector::default();
        let start = Instant::now();
        let size = FrameSize {
            width: 16,
            height: 16,
        };
        let row = 64;
        let stride = 72;
        let mut pixels = vec![7; 15 * stride + row];
        let last_pixel = pixels.len() - 4;
        let id = detector
            .observe(&source, &pixels, stride, size, || 80_000, start)
            .unwrap();
        assert_eq!(
            detector.observe(&source, &pixels, stride, size, || 80_000, start + SETTLE),
            Some(id)
        );
        assert_eq!(
            source.latest.borrow().as_ref().unwrap().bgra.len(),
            row * 16
        );

        pixels[last_pixel] = 42;
        let changed = detector
            .observe(
                &source,
                &pixels,
                stride,
                size,
                || 80_000,
                start + SETTLE * 2,
            )
            .unwrap();
        assert_ne!(changed, id);
        assert!(source.latest.borrow().is_none());
        assert_eq!(
            detector.observe(
                &source,
                &pixels,
                stride,
                size,
                || 80_000,
                start + SETTLE * 3
            ),
            Some(changed)
        );
        let latest = source.latest.borrow();
        assert_eq!(
            &latest.as_ref().unwrap().bgra[row * 16 - 4..],
            &[42, 7, 7, 7]
        );
    }

    #[test]
    fn late_frames_wrong_geometry_and_unseen_streams_cannot_overtake() {
        let hd = FrameSize {
            width: 1920,
            height: 1080,
        };
        let seen = Some((150, hd));
        assert!(may_present(seen, 151, hd));
        assert!(!may_present(seen, 149, hd));
        assert!(older(150, 151));
        assert!(!may_present(None, 151, hd));
        assert!(!may_present(
            seen,
            151,
            FrameSize {
                width: 960,
                height: 540
            }
        ));
        assert!(!may_present(seen, 65_535, hd));
        assert!(may_present(Some((u32::MAX, hd)), 1, hd));
        assert!(older(u32::MAX, 1));
    }

    #[test]
    fn interrupted_or_oversize_snapshot_cannot_publish() {
        fn packet(id: u32, len: usize, offset: usize, data: &[u8]) -> Vec<u8> {
            let mut p = id.to_be_bytes().to_vec();
            p.extend_from_slice(&[0, 8, 0, 8]);
            p.extend_from_slice(&(len as u32).to_be_bytes());
            p.extend_from_slice(&(offset as u32).to_be_bytes());
            p.extend_from_slice(data);
            p
        }
        let mut slot = None;
        let first = packet(1, CHUNK + 1, 0, &vec![9; CHUNK]);
        assert!(Assembly::push(&mut slot, &first, MAX_COMPRESSED).is_none() && slot.is_some());
        assert!(
            Assembly::push(
                &mut slot,
                &packet(2, CHUNK + 1, CHUNK, &[9]),
                MAX_COMPRESSED
            )
            .is_none()
        );
        assert!(slot.is_none());
        assert!(
            Assembly::push(
                &mut slot,
                &packet(1, MAX_COMPRESSED + 1, 0, &vec![9; CHUNK]),
                MAX_COMPRESSED
            )
            .is_none()
        );
        let shot = Snapshot {
            id: 9,
            size: FrameSize {
                width: 8,
                height: 8,
            },
            bgra: Arc::new(vec![125; 8 * 8 * 4]),
            bytes_per_second: 500_000,
        };
        assert_eq!(
            compress(&shot, MAX_COMPRESSED, || true).unwrap(),
            [1, 125, 125, 125]
        );
        let mut mixed = (*shot.bgra).clone();
        mixed[12] = 40;
        let packed = compress(
            &Snapshot {
                bgra: Arc::new(mixed),
                ..shot
            },
            MAX_COMPRESSED,
            || true,
        )
        .unwrap();
        assert_eq!(packed[0], 0);
        let mut corrupt = packed.clone();
        corrupt.extend_from_slice(&[0, 0]);
        let invalid = Assembly::push(
            &mut slot,
            &packet(9, corrupt.len(), 0, &corrupt),
            MAX_COMPRESSED,
        )
        .unwrap();
        assert!(invalid.decode().is_none());
        let mut lying = Assembly::push(
            &mut slot,
            &packet(9, packed.len(), 0, &packed),
            MAX_COMPRESSED,
        )
        .unwrap();
        lying.size.height = 6;
        assert!(lying.decode().is_none());
        let valid = Assembly::push(
            &mut slot,
            &packet(9, packed.len(), 0, &packed),
            MAX_COMPRESSED,
        )
        .unwrap();
        assert_eq!(valid.decode().unwrap().id, 9);
    }

    #[test]
    fn compatibility_is_negotiated_only_at_session_level() {
        let mut sdp = "v=0\r\nm=video 9 RTP/SAVPF 96\r\n".to_owned();
        assert!(!advertised(&sdp));
        assert!(!advertised(&format!("{sdp}{ATTRIBUTE}\r\n")));
        advertise(&mut sdp);
        assert!(advertised(&sdp));
        #[cfg(feature = "webrtc")]
        {
            assert!(!large_frames(&sdp)); // Original RGB-v1 receiver accepts 1 MiB.
            assert!(!large_frames(&format!("{sdp}{LARGE_ATTRIBUTE}\r\n")));
            advertise_large(&mut sdp);
            assert!(large_frames(&sdp));
        }
    }

    #[test]
    fn detail_is_paced_by_actual_pair_available_bandwidth_and_user_limit() {
        assert_eq!(LinkBudget::rate(128_000_000., false), 2_000_000);
        assert_eq!(LinkBudget::rate(128_000_000., true), 500_000);
        for relayed in [true, false] {
            assert_eq!(LinkBudget::rate(3_200_000., relayed), 100_000);
            for rate in [0., -1., f64::NAN, f64::INFINITY] {
                assert_eq!(LinkBudget::rate(rate, relayed), 0);
            }
        }
        let settings = crate::capture::CaptureSettings::new(60);
        let mut quality = crate::Quality::new(crate::Preset::Auto, 60);
        assert_eq!(settings.still_bytes_per_second(), 2_000_000);
        quality.max_mbps = Some(12);
        settings.set(quality);
        assert_eq!(settings.still_bytes_per_second(), 375_000);
        quality.preset = crate::Preset::Smooth;
        settings.set(quality);
        assert_eq!(settings.still_bytes_per_second(), 0);
    }

    #[test]
    fn fast_refresh_retracts_and_cancels_still_work_until_disabled() {
        let settings = crate::capture::CaptureSettings::new(60);
        assert!(settings.still.set(source()).is_ok());
        let still = settings.still.get().unwrap();
        let budget = || settings.still_bytes_per_second();
        let mut detector = StillDetector::default();
        let pixels = [80; 16];
        let size = FrameSize {
            width: 2,
            height: 2,
        };
        let start = Instant::now();
        let old = detector.observe(still, &pixels, 8, size, budget, start);
        detector.observe(still, &pixels, 8, size, budget, start + SETTLE);
        let observed = still.latest.subscribe();
        let snapshot = observed.borrow().clone().unwrap();
        let mut quality = crate::Quality::new(crate::Preset::Auto, 60);
        quality.low_latency = true;
        settings.set(quality);
        assert_eq!(budget(), 0);
        assert!(still.latest.borrow().is_none());
        assert!(
            compress(&snapshot, MAX_COMPRESSED, || {
                matches!(observed.has_changed(), Ok(false))
            })
            .is_none()
        );
        let next = detector.observe(still, &pixels, 8, size, budget, start + SETTLE * 2);
        assert!(next.is_some() && next != old);
        assert!(detector.candidate.is_empty());

        quality.low_latency = false;
        settings.set(quality);
        let resumed = detector.observe(still, &pixels, 8, size, budget, start + SETTLE * 3);
        detector.observe(still, &pixels, 8, size, budget, start + SETTLE * 4);
        assert_eq!(still.stats().0, resumed);
    }

    #[test]
    fn interaction_retracts_pending_detail_and_extends_the_quiet_period() {
        let settings = crate::capture::CaptureSettings::new(60);
        assert!(settings.still.set(source()).is_ok());
        let still = settings.still.get().unwrap();
        let mut detector = StillDetector::default();
        let pixels = [80; 16];
        let size = FrameSize {
            width: 2,
            height: 2,
        };
        let start = Instant::now();
        let observe = |detector: &mut StillDetector, now| {
            detector.observe(
                still,
                &pixels,
                8,
                size,
                || settings.still_bytes_per_second_at(now),
                now,
            )
        };
        observe(&mut detector, start);
        let settled = start + SETTLE;
        let old = observe(&mut detector, settled).unwrap();
        still.displayed.store(old, Relaxed);
        let observed = still.latest.subscribe();
        let snapshot = observed.borrow().clone().unwrap();

        let pressed = settled + Duration::from_millis(1);
        settings.note_interaction(pressed);
        assert_eq!(still.stats().0, None);
        assert_eq!(still.displayed.load(Relaxed), 0);
        assert_eq!(settings.still_bytes_per_second_at(pressed), 0);
        assert!(
            compress(&snapshot, MAX_COMPRESSED, || {
                matches!(observed.has_changed(), Ok(false))
            })
            .is_none()
        );
        assert_ne!(observe(&mut detector, pressed), Some(old));
        let revision = settings.revision.load(Relaxed);
        let moved = pressed + Duration::from_millis(200);
        settings.note_interaction(moved);
        assert_eq!(settings.revision.load(Relaxed), revision);
        let resumed = moved + Duration::from_millis(350);
        assert_eq!(
            settings.still_bytes_per_second_at(resumed - Duration::from_nanos(1)),
            0
        );
        assert_eq!(settings.still_bytes_per_second_at(resumed), 2_000_000);
        let new = observe(&mut detector, resumed);
        observe(&mut detector, resumed + SETTLE);
        assert_eq!(still.stats().0, new);
        assert_ne!(new, Some(old));
    }

    #[test]
    fn only_new_receivers_get_lossless_snapshots_over_one_mib() {
        let size = FrameSize {
            width: 864,
            height: 512,
        };
        let mut seed = 41u32;
        let bgra: Vec<_> = (0..size.width * size.height * 4)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        let shot = Snapshot {
            id: 3,
            size,
            bgra: Arc::new(bgra),
            bytes_per_second: DIRECT_BYTES_PER_SECOND,
        };
        assert!(compress(&shot, LEGACY_MAX_COMPRESSED, || true).is_none());
        let bytes = compress(&shot, MAX_COMPRESSED, || true).unwrap();
        assert!((LEGACY_MAX_COMPRESSED + 1..=MAX_COMPRESSED).contains(&bytes.len()));
        let mut slot = None;
        let mut decoded = None;
        for (i, chunk) in bytes.chunks(CHUNK).enumerate() {
            let mut packet = shot.id.to_be_bytes().to_vec();
            packet.extend_from_slice(&(size.width as u16).to_be_bytes());
            packet.extend_from_slice(&(size.height as u16).to_be_bytes());
            packet.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            packet.extend_from_slice(&((i * CHUNK) as u32).to_be_bytes());
            packet.extend_from_slice(chunk);
            if i == 0 {
                assert!(Assembly::push(&mut slot, &packet, compressed_limit(false)).is_none());
                assert!(
                    slot.is_none(),
                    "an unnegotiated 2 MiB frame must not allocate"
                );
            }
            decoded = Assembly::push(&mut slot, &packet, compressed_limit(true));
        }
        let frame = decoded.unwrap().decode().unwrap();
        assert!(
            frame
                .rgba
                .chunks_exact(4)
                .zip(shot.bgra.chunks_exact(4))
                .all(|(a, b)| a == [b[2], b[1], b[0], 255])
        );
    }

    #[test]
    fn continuous_scroll_leaves_the_link_to_video_then_restores_detail() {
        let source = source();
        let mut detector = StillDetector::default();
        let size = FrameSize {
            width: 24,
            height: 16,
        };
        let mut pixels = vec![0u8; 24 * 16 * 4];
        let start = Instant::now();
        for i in 0..12 {
            pixels.fill(i);
            let now = start + Duration::from_millis(140 * u64::from(i));
            detector.observe(&source, &pixels, 96, size, || 80_000, now);
            assert!(source.latest.borrow().is_none());
        }
        let quiet = start + Duration::from_secs(3);
        detector.observe(&source, &pixels, 96, size, || 80_000, quiet);
        let id = detector.observe(&source, &pixels, 96, size, || 80_000, quiet + SETTLE);
        assert_eq!(source.stats().0, id);
    }
}
