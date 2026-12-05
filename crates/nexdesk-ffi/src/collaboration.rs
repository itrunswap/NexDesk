use std::{
    collections::{BTreeMap, VecDeque},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use nexdesk_files::{FileError, RelativePath};
use nexdesk_media::{DesktopPipes, MediaStats, Quality, SoundStatus};
use nexdesk_session::{
    collaboration::{Capabilities, Reply, Request},
    pairing::HostIdentity,
};
use nexdesk_store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, watch},
    task::{JoinHandle, JoinSet},
};

use crate::{
    cursor::{Post, post_integer},
    desktop::{DesktopContext, viewer_context, write_json},
    file_transfer::{Control, Files, TransferSpec},
    json_snapshot::JsonSnapshot,
    rpc::{CallError, Rpc},
};

const REQUEST_LIMIT: usize = 12 * 1024;
const RESULT_LIMIT: usize = 64;
const REPLY_LIMIT: usize = 64 * 1024;

pub(crate) struct Context {
    started: Instant,
    quality_epoch: AtomicU64,
    quality_writer: tokio::sync::Mutex<()>,
    ids: AtomicU64,
    submit: mpsc::Sender<Command>,
    transport: watch::Sender<Option<Link>>,
    results: Mutex<BTreeMap<u64, Vec<u8>>>,
    info: Mutex<Info>,
    pub files: Files,
    pub volume: Arc<AtomicU8>,
    pub ended: AtomicBool,
    pub upgrade: AtomicBool,
}

#[derive(Clone)]
pub(crate) struct Link {
    pub capabilities: Capabilities,
    pub files: Option<Rpc>,
    remote: Rpc,
    identity: HostIdentity,
}

impl Link {
    /// Only queried when the viewer stops receiving pictures. Missing stats
    /// cannot establish that a static desktop is still reachable.
    pub async fn sender_frames(&self, id: u64) -> Option<u32> {
        let (Ok(Reply::Diagnostics { media, .. }), body) = self
            .remote
            .call::<_, Result<Reply, nexdesk_session::collaboration::Problem>>(
                id,
                Vec::new(),
                &Request::Diagnostics,
                Duration::from_millis(900),
            )
            .await
            .ok()?
        else {
            return None;
        };
        (body.is_empty() && media.frame_size.is_some() && media.video_codec.is_some())
            .then_some(media.video_frames)
    }
}

#[derive(Default, Serialize)]
struct Info {
    recovery: VecDeque<RecoveryEvent>,
    #[serde(skip)]
    restore_quality: Option<Quality>,
    capabilities: Option<Capabilities>,
    quality: Option<Quality>,
    media: Option<MediaStats>,
    frames_per_second: Option<f64>,
    kilobits_per_second: Option<f64>,
    sound: SoundStatus,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RecoveryStage {
    FirstFrame,
    MediaStalled,
    IceInterrupted,
    MediaResumed,
    SourceIdle,
    ChannelClosed,
    TrackEnded,
    PeerFailed,
    Timeout,
    Reconnecting,
}

#[derive(Serialize)]
struct RecoveryEvent {
    at_ms: u64,
    stage: RecoveryStage,
}

#[derive(Default, Serialize)]
pub(crate) struct DesktopMetrics {
    route: Option<&'static str>,
    rtt_ms: Option<f64>,
    decode_fps: Option<f64>,
    receive_kbps: Option<f64>,
    video_codec: Option<String>,
    decode_ms: Option<f64>,
    fec_recovered_shards: Option<u64>,
    chroma_444: bool,
    chroma_444_available: bool,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    Remote {
        request: Request,
        #[serde(default)]
        remember: bool,
    },
    LocalRoot {
        path: String,
    },
    List {
        remote: bool,
        path: RelativePath,
        after: Option<String>,
    },
    Transfer {
        transfer: TransferSpec,
    },
    UploadPath {
        path: String,
    },
    Task {
        task: u64,
        control: Control,
    },
    Retry {
        task: u64,
    },
    Volume {
        level: u8,
    },
    RequestControl,
}

pub(crate) struct Command {
    id: u64,
    operation: Operation,
    notify: Option<(i64, Post)>,
}

impl Context {
    pub fn record_recovery(&self, stage: RecoveryStage) {
        if let Ok(mut info) = self.info.lock() {
            if info.recovery.len() >= 32 {
                info.recovery.pop_front();
            }
            info.recovery.push_back(RecoveryEvent {
                at_ms: self.started.elapsed().as_millis() as u64,
                stage,
            });
        }
    }

    pub fn desktop_metrics(&self) -> DesktopMetrics {
        let Ok(info) = self.info.lock() else {
            return DesktopMetrics::default();
        };
        let ice = info.media.as_ref().and_then(|media| media.ice.as_ref());
        DesktopMetrics {
            route: ice.map(|path| if path.relayed { "relay" } else { "direct" }),
            rtt_ms: ice
                .map(|path| path.rtt_ms)
                .filter(|rtt| rtt.is_finite() && *rtt >= 0.0),
            decode_fps: info
                .frames_per_second
                .filter(|fps| fps.is_finite() && *fps >= 0.0),
            receive_kbps: info
                .kilobits_per_second
                .filter(|kbps| kbps.is_finite() && *kbps >= 0.0),
            video_codec: info
                .media
                .as_ref()
                .and_then(|media| media.video_codec.clone()),
            decode_ms: info.media.as_ref().and_then(|media| media.decode_ms),
            fec_recovered_shards: info
                .media
                .as_ref()
                .and_then(|media| media.fec_recovered_shards),
            chroma_444: info.media.as_ref().is_some_and(|media| media.chroma_444),
            chroma_444_available: info
                .media
                .as_ref()
                .is_some_and(|media| media.chroma_444_available),
        }
    }

    pub fn new() -> (Arc<Self>, mpsc::Receiver<Command>) {
        let (submit, commands) = mpsc::channel(24);
        (
            Arc::new(Self {
                started: Instant::now(),
                quality_epoch: AtomicU64::new(0),
                quality_writer: tokio::sync::Mutex::new(()),
                ids: AtomicU64::new(1),
                submit,
                transport: watch::channel(None).0,
                results: Mutex::new(BTreeMap::new()),
                info: Mutex::new(Info::default()),
                files: Files::default(),
                volume: Arc::new(AtomicU8::new(0)),
                ended: AtomicBool::new(false),
                upgrade: AtomicBool::new(false),
            }),
            commands,
        )
    }

    pub fn next(&self) -> u64 {
        self.ids.fetch_add(1, Relaxed)
    }

    pub fn link(&self) -> Option<Link> {
        self.transport.borrow().clone()
    }

    pub fn watch_link(&self) -> watch::Receiver<Option<Link>> {
        self.transport.subscribe()
    }

    pub fn start(self: &Arc<Self>, mut commands: mpsc::Receiver<Command>) -> CommandLoop {
        let context = self.clone();
        let task = tokio::spawn(async move {
            let mut remote = JoinSet::new();
            let (local, mut queued) = mpsc::channel::<Command>(12);
            let files = async {
                while let Some(Command {
                    id,
                    operation,
                    notify,
                }) = queued.recv().await
                {
                    context.complete(id, notify, context.operation(operation).await);
                }
            };
            tokio::pin!(files);
            loop {
                tokio::select! {
                    _ = &mut files => break,
                    _ = remote.join_next(), if !remote.is_empty() => {}
                    command = commands.recv() => {
                        let Some(Command { id, operation, notify }) = command else { break };
                        match operation {
                            Operation::Remote { request, remember } => {
                                if remote.len() >= 12 {
                                    context.complete(id, notify, json!({"error":"busy"}));
                                    continue;
                                }
                                let Some(link) = context.link() else {
                                    context.complete(id, notify, json!({"error":"disconnected"}));
                                    continue;
                                };
                                let epoch = if matches!(request, Request::Quality { .. }) {
                                    context.quality_epoch.fetch_add(1, Relaxed) + 1
                                } else { 0 };
                                let context = context.clone();
                                remote.spawn(async move {
                                    let reply = context.remote(id, link, request, remember, epoch).await;
                                    context.complete(id, notify, reply);
                                });
                            }
                            Operation::Volume { .. } | Operation::Task { .. }
                                | Operation::RequestControl => {
                                context.complete(id, notify, context.operation(operation).await);
                            }
                            _ => {
                                if local.try_send(Command { id, operation, notify }).is_err() {
                                    context.complete(id, notify, json!({"error":"busy"}));
                                }
                            }
                        }
                    }
                }
            }
        });
        CommandLoop {
            context: self.clone(),
            task,
        }
    }

    fn complete(&self, id: u64, notify: Option<(i64, Post)>, reply: Value) {
        let bytes = serde_json::to_vec(&reply)
            .ok()
            .filter(|reply| reply.len() <= REPLY_LIMIT)
            .unwrap_or_else(|| br#"{"error":"limit"}"#.to_vec());
        if let Ok(mut completed) = self.results.lock() {
            if completed.len() >= RESULT_LIMIT {
                completed.pop_first();
            }
            completed.insert(id, bytes);
        }
        if let Some((port, post)) = notify {
            post_integer(port, post, 1);
        }
    }

    pub fn attach(
        self: &Arc<Self>,
        mut pipes: DesktopPipes,
        capabilities: Option<Capabilities>,
        identity: HostIdentity,
    ) -> (nexdesk_media::ControlPipe, Option<Attachment>) {
        let attachment =
            capabilities
                .zip(pipes.collaboration.take())
                .map(|(capabilities, pipe)| {
                    let (remote, mut tasks) = {
                        let (client, task) = Rpc::new(pipe);
                        (client, vec![task])
                    };
                    let files = pipes.files.take().map(|pipe| {
                        let (client, worker) = Rpc::ordered(pipe);
                        tasks.push(worker);
                        client
                    });
                    let previous = self.info.lock().ok().and_then(|info| info.restore_quality);
                    if let Some(quality) = previous {
                        let client = remote.clone();
                        let context = self.clone();
                        let epoch = self.quality_epoch.load(Relaxed);
                        tasks.push(tokio::spawn(async move {
                            for delay in [0, 500, 1500] {
                                if delay > 0 {
                                    tokio::time::sleep(Duration::from_millis(delay)).await;
                                }
                                let result = context
                                    .send_quality(&client, context.next(), epoch, quality)
                                    .await;
                                if !matches!(
                                    result.get("error").and_then(Value::as_str),
                                    Some("busy" | "timeout" | "unavailable")
                                ) {
                                    break;
                                }
                            }
                        }));
                    }
                    self.transport.send_replace(Some(Link {
                        capabilities,
                        files,
                        remote,
                        identity,
                    }));
                    if let Ok(mut info) = self.info.lock() {
                        info.capabilities = Some(capabilities);
                    }
                    Attachment {
                        context: self.clone(),
                        tasks,
                        previous: None,
                    }
                });
        (pipes.control, attachment)
    }

    async fn operation(self: &Arc<Self>, operation: Operation) -> Value {
        let reply = match operation {
            Operation::Remote { .. } => return json!({"error":"invalid"}),
            Operation::Volume { level } if level <= 100 => {
                self.volume.store(level, Relaxed);
                Ok(Value::Null)
            }
            Operation::Volume { .. } => Err(FileError::Invalid),
            Operation::LocalRoot { path } => self.files.set_root(path).await.map(|_| Value::Null),
            Operation::List {
                remote,
                path,
                after,
            } => self
                .files
                .list(self, remote, path, after)
                .await
                .map(|page| json!(page)),
            Operation::Transfer { transfer } => self
                .files
                .start(self.clone(), transfer)
                .map(|task| json!({"task":task})),
            Operation::UploadPath { path } => self
                .files
                .upload_path(self.clone(), path)
                .await
                .map(|task| json!({"task":task})),
            Operation::Task { task, control } => {
                self.files.control(task, control).map(|_| Value::Null)
            }
            Operation::Retry { task } => self
                .files
                .retry(self.clone(), task)
                .map(|task| json!({"task":task})),
            Operation::RequestControl => {
                if self.link().is_none() || self.files.busy() {
                    return json!({"error":"busy"});
                }
                self.upgrade.store(true, Relaxed);
                Ok(Value::Null)
            }
        };
        match reply {
            Ok(value) => json!({"ok":value}),
            Err(error) => json!({"error":error}),
        }
    }

    async fn remote(
        &self,
        id: u64,
        link: Link,
        request: Request,
        remember: bool,
        epoch: u64,
    ) -> Value {
        if let Request::Quality { quality } = request {
            return self.send_quality(&link.remote, id, epoch, quality).await;
        }
        let deadline = if matches!(request, Request::Diagnostics) {
            Duration::from_millis(1200)
        } else {
            Duration::from_secs(8)
        };
        let response = link
            .remote
            .call::<_, Result<Reply, nexdesk_session::collaboration::Problem>>(
                id,
                Vec::new(),
                &request,
                deadline,
            )
            .await;
        match response {
            Ok((Ok(reply), body)) if body.is_empty() => {
                match &reply {
                    Reply::Confirmed { display, mode } if remember => {
                        let (display, mode) = (display.clone(), *mode);
                        let result = tokio::task::spawn_blocking(move || {
                            Store::open()?.confirm_display_mode(link.identity, &display, mode)
                        })
                        .await;
                        if !matches!(result, Ok(Ok(()))) {
                            return json!({"ok":reply, "warning":"storage"});
                        }
                    }
                    Reply::Modes {
                        display, choices, ..
                    } => {
                        let display = display.clone();
                        let remembered = tokio::task::spawn_blocking(move || {
                            Store::open()
                                .ok()?
                                .display_mode(link.identity, &display)
                                .ok()
                                .flatten()
                        })
                        .await
                        .ok()
                        .flatten()
                        .filter(|mode| choices.contains(mode));
                        return json!({"ok":reply, "remembered":remembered});
                    }
                    _ => {}
                }
                json!({"ok":reply})
            }
            Ok((Err(error), body)) if body.is_empty() => json!({"error":error}),
            Err(CallError::Lost) => json!({"error":"disconnected"}),
            Err(CallError::Timeout) => json!({"error":"timeout"}),
            _ => json!({"error":"invalid"}),
        }
    }

    async fn send_quality(&self, remote: &Rpc, id: u64, epoch: u64, requested: Quality) -> Value {
        let _writer = self.quality_writer.lock().await;
        if self.quality_epoch.load(Relaxed) != epoch {
            return json!({"error":"changed"});
        }
        let response = remote
            .call::<_, Result<Reply, nexdesk_session::collaboration::Problem>>(
                id,
                Vec::new(),
                &Request::Quality { quality: requested },
                Duration::from_secs(8),
            )
            .await;
        match response {
            Ok((Ok(Reply::Quality { quality }), body)) if body.is_empty() => {
                if let Ok(mut info) = self.info.lock() {
                    if self.quality_epoch.load(Relaxed) != epoch {
                        return json!({"error":"changed"});
                    }
                    info.quality = Some(quality);
                    info.restore_quality = Some(requested);
                }
                json!({"ok": Reply::Quality { quality }})
            }
            Ok((Err(problem), body)) if body.is_empty() => json!({"error": problem}),
            Err(CallError::Lost) => json!({"error":"disconnected"}),
            Err(CallError::Timeout) => json!({"error":"timeout"}),
            _ => json!({"error":"invalid"}),
        }
    }
}

pub(crate) struct CommandLoop {
    context: Arc<Context>,
    task: JoinHandle<()>,
}

impl Drop for CommandLoop {
    fn drop(&mut self) {
        self.context.ended.store(true, Relaxed);
        self.context.files.cancel_all();
        self.task.abort();
    }
}

pub(crate) struct Attachment {
    context: Arc<Context>,
    tasks: Vec<JoinHandle<()>>,
    previous: Option<(Instant, u32, u64)>,
}

impl Attachment {
    pub fn reset_rates(&mut self) {
        self.previous = None;
        if let Ok(mut info) = self.context.info.lock() {
            info.frames_per_second = None;
            info.kilobits_per_second = None;
        }
    }

    pub fn update_sample(&mut self, now: Instant, sample: Option<MediaStats>, sound: SoundStatus) {
        if let Ok(mut info) = self.context.info.lock() {
            info.sound = sound;
            if let Some(stats) = sample {
                if let Some((then, frames, bytes)) = self.previous {
                    let elapsed = now.duration_since(then).as_secs_f64();
                    info.frames_per_second =
                        Some(f64::from(stats.video_frames.saturating_sub(frames)) / elapsed);
                    info.kilobits_per_second =
                        Some(stats.video_bytes.saturating_sub(bytes) as f64 * 0.008 / elapsed);
                }
                self.previous = Some((now, stats.video_frames, stats.video_bytes));
                info.media = Some(stats);
            }
        }
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.context.transport.send_replace(None);
        self.context.quality_epoch.fetch_add(1, Relaxed);
        for task in &self.tasks {
            task.abort();
        }
        if let Ok(mut info) = self.context.info.lock() {
            *info = Info {
                recovery: std::mem::take(&mut info.recovery),
                restore_quality: info.restore_quality,
                ..Info::default()
            };
        }
    }
}

/// # Safety
/// The caller provides `length` readable bytes for the whole call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m3_request(id: u64, input: *const u8, length: usize) -> u64 {
    // SAFETY: This wrapper passes through the caller-owned input buffer.
    unsafe { submit(id, input, length, None) }
}

/// # Safety
/// The caller supplies a readable input buffer and the process-lifetime
/// Dart_PostCObject entry point. The VM safely rejects a closed port.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m3_request_notify(
    id: u64,
    input: *const u8,
    length: usize,
    port: i64,
    post: Option<Post>,
) -> u64 {
    if port <= 0 {
        return 0;
    }
    let Some(post) = post else { return 0 };
    // SAFETY: The input stays valid for this call and post is a VM entry point.
    unsafe { submit(id, input, length, Some((port, post))) }
}

unsafe fn submit(id: u64, input: *const u8, length: usize, notify: Option<(i64, Post)>) -> u64 {
    crate::ffi_guard(0, || {
        if input.is_null() || !(1..=REQUEST_LIMIT).contains(&length) {
            return 0;
        }
        let Some(context) = viewer_context(id) else {
            return 0;
        };
        // SAFETY: The caller retains its buffer for the bounded parse.
        let Ok(operation) =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(input, length) })
        else {
            return 0;
        };
        let serial = context.next();
        if context
            .submit
            .try_send(Command {
                id: serial,
                operation,
                notify,
            })
            .is_err()
        {
            return 0;
        }
        serial
    })
}

/// # Safety
/// The caller supplies a writable output buffer with the stated capacity.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m3_poll(
    id: u64,
    request: u64,
    output: *mut u8,
    capacity: usize,
) -> usize {
    crate::ffi_guard(0, || {
        // SAFETY: The caller provides the buffer for the duration of this poll.
        unsafe { poll_reply(id, request, output, capacity, false) }
    })
}

/// Like `nexdesk_m3_poll`, with the result length returned when the buffer is too small.
///
/// # Safety
/// A non-null output must be writable for the stated capacity.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m3_poll_sized(
    id: u64,
    request: u64,
    output: *mut u8,
    capacity: usize,
) -> usize {
    crate::ffi_guard(0, || {
        // SAFETY: The caller provides the buffer for the duration of this poll.
        unsafe { poll_reply(id, request, output, capacity, true) }
    })
}

unsafe fn poll_reply(id: u64, request: u64, output: *mut u8, capacity: usize, hint: bool) -> usize {
    let Some(context) = viewer_context(id) else {
        return 0;
    };
    let Ok(mut replies) = context.results.lock() else {
        return 0;
    };
    let Some(bytes) = replies.get(&request) else {
        return 0;
    };
    let size = bytes.len();
    if output.is_null() || capacity < size {
        return if hint { size } else { 0 };
    }
    // SAFETY: The caller owns a disjoint output buffer of at least size bytes.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), output, size) };
    replies.remove(&request);
    size
}

/// # Safety
/// The caller supplies a writable output buffer with the stated capacity.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m3_info(id: u64, output: *mut u8, capacity: usize) -> usize {
    crate::ffi_guard(0, || {
        let Some(fields) = info_snapshot(id) else {
            return 0;
        };
        // SAFETY: The caller exclusively owns the output buffer for the serialization.
        unsafe { write_json(&fields, output, capacity) }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn nexdesk_m3_info_snapshot(id: u64) -> *mut JsonSnapshot {
    crate::ffi_guard(ptr::null_mut(), || {
        info_snapshot(id).map_or(ptr::null_mut(), |value| JsonSnapshot::new(&value))
    })
}

fn info_snapshot(id: u64) -> Option<Value> {
    let context = viewer_context(id)?;
    let frame_size = crate::preview::nexdesk_m1_frame_size(id);
    let viewer = crate::preview::lookup(id);
    let (transport_engine, native_fallback_reason, native_diagnostic) = viewer
        .as_ref()
        .and_then(|viewer| viewer.desktop.as_ref())
        .map_or((None, None, None), DesktopContext::transport_status);
    let mut session = json!(&*context.info.lock().ok()?);
    let (render_backend, render_ms) = viewer.map_or((None, None), |viewer| viewer.render_metrics());
    if let Some(media) = session.get_mut("media").and_then(Value::as_object_mut)
        && let Some(ms) = render_ms
    {
        media.insert("render_ms".into(), json!(ms));
    }
    Some(json!({
        "session": session,
        "transport_engine": transport_engine,
        "native_fallback_reason": native_fallback_reason,
        "native_diagnostic": native_diagnostic,
        "render_backend": render_backend,
        "decoded_frame": {"width": frame_size >> 32, "height": frame_size as u32},
        "tasks": context.files.snapshot(),
        "local_root": context.files.root_label(),
        "volume": context.volume.load(Relaxed),
    }))
}

/// The toolbar needs only the negotiated capabilities and local playback volume.
#[unsafe(no_mangle)]
pub extern "C" fn nexdesk_m3_toolbar_state(id: u64) -> u64 {
    crate::ffi_guard(0, || {
        let Some(context) = viewer_context(id) else {
            return 0;
        };
        let Ok(info) = context.info.lock() else {
            return 0;
        };
        let grant = info
            .capabilities
            .map_or(0, |capabilities| u64::from(capabilities.bits()) + 1);
        (grant << 8) | u64::from(context.volume.load(Relaxed))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_events_are_bounded_and_new_transports_require_a_fresh_quality_ack() {
        let (context, _commands) = Context::new();
        for _ in 0..40 {
            context.record_recovery(RecoveryStage::MediaStalled);
        }
        let quality = Quality::new(nexdesk_media::Preset::Clear, 30);
        {
            let mut info = context.info.lock().unwrap();
            info.quality = Some(quality);
            info.restore_quality = Some(quality);
        }
        drop(Attachment {
            context: context.clone(),
            tasks: Vec::new(),
            previous: None,
        });
        let info = context.info.lock().unwrap();
        assert_eq!(info.recovery.len(), 32);
        assert!(info.quality.is_none());
        assert_eq!(info.restore_quality, Some(quality));
    }

    #[test]
    fn resumed_rates_use_only_visible_samples() {
        let (context, _commands) = Context::new();
        let mut attachment = Attachment {
            context: context.clone(),
            tasks: Vec::new(),
            previous: None,
        };
        let start = Instant::now();
        let sample = |attachment: &mut Attachment, seconds, frames| {
            attachment.update_sample(
                start + Duration::from_secs(seconds),
                Some(MediaStats {
                    video_frames: frames,
                    video_bytes: u64::from(frames) * 1000,
                    ..MediaStats::default()
                }),
                SoundStatus::default(),
            );
        };
        sample(&mut attachment, 0, 0);
        sample(&mut attachment, 2, 60);
        assert_eq!(context.desktop_metrics().decode_fps, Some(30.0));
        attachment.reset_rates();
        sample(&mut attachment, 302, 61);
        assert_eq!(context.desktop_metrics().decode_fps, None);
        sample(&mut attachment, 304, 181);
        assert_eq!(context.desktop_metrics().decode_fps, Some(60.0));
        assert_eq!(
            context.info.lock().unwrap().kilobits_per_second,
            Some(480.0)
        );
    }
}
