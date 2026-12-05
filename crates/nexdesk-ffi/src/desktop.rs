//! Desktop ABI. The native viewer owns the connection, credentials and input queue.

use std::{
    net::SocketAddr,
    ptr,
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};

use nexdesk_core::{DeviceId, LanEndpoint};
use nexdesk_directory::{DirectoryClient, ServerOrigin};
use nexdesk_media::{PeerConnectionState, TransportEngine};
use nexdesk_session::{
    ConnectedDesktop, DesktopRequest, SessionError,
    collaboration::Capabilities,
    connect_desktop, connect_via_directory,
    control::{
        Action, ActionKind, ControlMessage, DesktopState, EndReason, Grant, INPUT_SILENCE,
        RECOVERY_GRACE,
    },
    controller::ControllerIdentity,
    native_ice::{NativeDiagnostic, NativeDiagnostics},
    pairing::{ConnectionSecret, CredentialKind, HostIdentity, PairingError},
    transport::NativeFallbackReason,
};
use nexdesk_store::{
    DesktopPreferences, HostPreferences, SessionPreset, Store, StoreError, WorkspacePreferences,
    WorkspaceProxy, controller_key,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use zeroize::Zeroizing;

use crate::{
    collaboration::{Command, Context, DesktopMetrics, RecoveryStage},
    input_text,
    json_snapshot::JsonSnapshot,
    preview::{self, BUSY, HOST_CHANGED, MEDIA_FAILED, REJECTED, STOPPED, UNREACHABLE, Viewer},
};

const WAITING_CONSENT: u32 = 9;
const DECLINED: u32 = 10;
const RECONNECTING: u32 = 11;
const VERIFY_IDENTITY: u32 = 12;
const REVOKED: u32 = 13;
const CREDENTIALS: u32 = 14;
const UNSUPPORTED: u32 = 15;
const CAPTURE_FAILED: u32 = 16;
const DEVICE_OFFLINE: u32 = 17;
const DIRECTORY_UNAVAILABLE: u32 = 18;
const RELAY_UNAVAILABLE: u32 = 19;
const DEVICE_KEY_UNAVAILABLE: u32 = 20;
const SAVED_CREDENTIAL_UNAVAILABLE: u32 = 21;
const PROTOCOL_UPGRADE: u32 = 22;
const MAX_OUTPUT: usize = 64 * 1024;
const DEVICE_AUTHORIZATION: u32 = 8;
const AUTO_CONFIRM_IDENTITY: u32 = 16;
const SECURITY_PASSWORD: u32 = 32;
const RENDERS_SYSTEM_CURSOR: u32 = 64;

pub(crate) struct DesktopContext {
    actions: mpsc::Sender<QueuedAction>,
    trusted: watch::Sender<bool>,
    release: watch::Sender<u64>,
    video_visible: watch::Sender<bool>,
    info: Mutex<DesktopInfo>,
    pub(crate) cursor: Mutex<crate::cursor::CursorPorts>,
    collaboration: Option<Arc<Context>>,
}

impl DesktopContext {
    pub(crate) fn transport_status(
        &self,
    ) -> (
        Option<TransportEngine>,
        Option<NativeFallbackReason>,
        Option<NativeDiagnostic>,
    ) {
        self.info.lock().map_or((None, None, None), |info| {
            let diagnostic = info
                .native_attempt
                .as_ref()
                .and_then(NativeDiagnostics::latest)
                .or_else(|| info.previous_native_diagnostic.clone());
            (
                info.transport_engine,
                info.native_fallback_reason,
                diagnostic,
            )
        })
    }
}

#[derive(Default, Serialize)]
struct DesktopInfo {
    identity: Option<String>,
    desktop: DesktopState,
    media_interrupted: bool,
    storage_failed: bool,
    saved_credentials: Option<bool>,
    transport_engine: Option<TransportEngine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_fallback_reason: Option<NativeFallbackReason>,
    #[serde(skip)]
    native_attempt: Option<NativeDiagnostics>,
    #[serde(skip)]
    previous_native_diagnostic: Option<NativeDiagnostic>,
}

#[derive(Serialize)]
struct DesktopSnapshot<'a> {
    #[serde(flatten)]
    info: &'a DesktopInfo,
    #[serde(flatten)]
    metrics: DesktopMetrics,
    os: &'a str,
    app_version: &'a str,
    render_backend: Option<&'static str>,
    render_ms: Option<f64>,
}

struct ConnectOptions {
    target: Target,
    code: Option<ConnectionSecret>,
    remember: bool,
    control: bool,
    capabilities: Option<Capabilities>,
    device_authorization: bool,
    auto_confirm_identity: bool,
    renders_system_cursor: bool,
    force_relay: bool,
}

enum Target {
    Lan(SocketAddr),
    Directory(ServerOrigin, DeviceId),
}

impl Target {
    fn mode(&self) -> &'static str {
        match self {
            Self::Lan(_) => "lan",
            Self::Directory(_, _) => "id",
        }
    }

    fn pin(&self, store: &Store) -> Result<Option<HostIdentity>, StoreError> {
        match self {
            Self::Lan(address) => store.pin(*address),
            Self::Directory(origin, device) => store.directory_pin(origin, device),
        }
    }

    fn remembered(
        &self,
        store: &Store,
    ) -> Result<Option<(HostIdentity, ConnectionSecret)>, StoreError> {
        match self {
            Self::Lan(address) => store.remembered_secret(*address),
            Self::Directory(origin, device) => store.directory_secret(origin, device),
        }
    }

    fn connected(
        &self,
        store: &Store,
        identity: HostIdentity,
        code: Option<&ConnectionSecret>,
    ) -> Result<bool, StoreError> {
        match self {
            Self::Lan(address) => store.connected_secret(*address, identity, code),
            Self::Directory(origin, device) => {
                store.directory_connected_secret(origin, device, identity, code)
            }
        }
    }
}

struct QueuedAction {
    release_epoch: u64,
    action: Action,
}

impl QueuedAction {
    fn after_release(
        self,
        epoch: &mut watch::Receiver<u64>,
        send_release: impl FnOnce(),
    ) -> Option<Action> {
        let current = epoch.borrow_and_update();
        // A release can arrive between polling the priority branch and receiving this action.
        if current.has_changed() {
            send_release();
        }
        // Losing keyboard focus invalidates queued input. A monitor selection
        // carries its own capture generation and remains valid across releases.
        (self.release_epoch == *current || self.action.kind() == ActionKind::Select)
            .then_some(self.action)
    }
}

struct Commands {
    actions: mpsc::Receiver<QueuedAction>,
    trusted: watch::Receiver<bool>,
    release: watch::Receiver<u64>,
    video_visible: watch::Receiver<bool>,
    cancel: oneshot::Receiver<()>,
    collaboration: Option<mpsc::Receiver<Command>>,
}

/// # Safety
/// Text buffers must be valid for their lengths throughout this call, as in M1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m2_connect(
    address: *const u8,
    address_len: usize,
    port: u16,
    code: *const u8,
    code_len: usize,
    flags: u32,
) -> u64 {
    crate::ffi_guard(0, || {
        // SAFETY: Both buffers are borrowed only during argument validation.
        let (Ok(address), Ok(code)) = (unsafe { input_text(address, address_len) }, unsafe {
            input_text(code, code_len)
        }) else {
            return 0;
        };
        connect_viewer(address, port, code, flags, None)
    })
}

/// # Safety
/// Text buffers must be valid for their lengths throughout this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m3_connect(
    address: *const u8,
    address_len: usize,
    port: u16,
    code: *const u8,
    code_len: usize,
    flags: u32,
    capabilities: u32,
) -> u64 {
    crate::ffi_guard(0, || {
        // SAFETY: Both buffers are borrowed for this call only.
        let (Ok(address), Ok(code)) = (unsafe { input_text(address, address_len) }, unsafe {
            input_text(code, code_len)
        }) else {
            return 0;
        };
        let Some(capabilities) = Capabilities::from_bits(capabilities) else {
            return 0;
        };
        connect_viewer(address, port, code, flags, Some(capabilities))
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectoryConnect<'a> {
    origin: &'a str,
    device: &'a str,
    code: &'a str,
    flags: u32,
    capabilities: u32,
    #[serde(default)]
    force_relay: bool,
}

/// # Safety
/// `request` must borrow `length` readable bytes for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m4_connect(request: *const u8, length: usize) -> u64 {
    crate::ffi_guard(0, || {
        if request.is_null() || !(1..=2048).contains(&length) {
            return 0;
        }
        // SAFETY: The caller provides the immutable request for the duration of this call.
        let Ok(options) = serde_json::from_slice::<DirectoryConnect>(unsafe {
            std::slice::from_raw_parts(request, length)
        }) else {
            return 0;
        };
        let (Ok(origin), Ok(device), Some(capabilities)) = (
            options.origin.parse(),
            options.device.parse(),
            Capabilities::from_bits(options.capabilities),
        ) else {
            return 0;
        };
        start_viewer(
            Target::Directory(origin, device),
            options.code,
            options.flags,
            Some(capabilities),
            options.force_relay,
        )
    })
}

fn connect_viewer(
    address: &str,
    port: u16,
    code: &str,
    flags: u32,
    capabilities: Option<Capabilities>,
) -> u64 {
    let Ok(address) = LanEndpoint::parse(address, &port.to_string()) else {
        return 0;
    };
    start_viewer(
        Target::Lan(address.socket_addr()),
        code,
        flags,
        capabilities,
        false,
    )
}

fn start_viewer(
    target: Target,
    code: &str,
    flags: u32,
    capabilities: Option<Capabilities>,
    force_relay: bool,
) -> u64 {
    if flags & !(15 | AUTO_CONFIRM_IDENTITY | SECURITY_PASSWORD | RENDERS_SYSTEM_CURSOR) != 0
        || flags & DEVICE_AUTHORIZATION != 0 && capabilities.is_none()
    {
        return 0;
    }
    let manual = if code.is_empty() && flags & 4 != 0 {
        None
    } else {
        let kind = if flags & SECURITY_PASSWORD == 0 {
            CredentialKind::Temporary
        } else {
            CredentialKind::Security
        };
        let Ok(code) = ConnectionSecret::parse(code.as_bytes(), kind) else {
            return 0;
        };
        Some(code)
    };
    nexdesk_session::NativeIceLog::install_if_unset();
    let options = ConnectOptions {
        target,
        code: manual,
        remember: flags & 2 != 0,
        control: flags & 1 != 0,
        capabilities,
        device_authorization: flags & DEVICE_AUTHORIZATION != 0,
        auto_confirm_identity: flags & AUTO_CONFIRM_IDENTITY != 0,
        renders_system_cursor: flags & RENDERS_SYSTEM_CURSOR != 0,
        force_relay,
    };
    let (actions, receive_actions) = mpsc::channel(96);
    let (trusted, trust) = watch::channel(false);
    let (release, release_requests) = watch::channel(0);
    let (video_visible, visibility) = watch::channel(true);
    let (cancel, canceled) = oneshot::channel();
    let (collaboration, operations) = match capabilities {
        Some(_) => {
            let (context, commands) = Context::new();
            (Some(context), Some(commands))
        }
        None => (None, None),
    };
    let state = DesktopContext {
        actions,
        trusted,
        release,
        video_visible,
        info: Mutex::new(DesktopInfo::default()),
        cursor: Mutex::default(),
        collaboration,
    };
    let Some((id, viewer)) = Viewer::create(Some(state), cancel) else {
        return 0;
    };
    let commands = Commands {
        actions: receive_actions,
        trusted: trust,
        release: release_requests,
        video_visible: visibility,
        cancel: canceled,
        collaboration: operations,
    };
    if thread::Builder::new()
        .name("nexdesk-desktop-viewer".into())
        .spawn(move || {
            let mode = options.target.mode();
            let status = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_or(MEDIA_FAILED, |runtime| {
                    runtime.block_on(run(&viewer, options, commands))
                });
            let outcome = match status {
                CREDENTIALS | SAVED_CREDENTIAL_UNAVAILABLE => "credentials",
                UNREACHABLE => "unreachable",
                DEVICE_OFFLINE => "device_offline",
                DIRECTORY_UNAVAILABLE => "directory_unavailable",
                RELAY_UNAVAILABLE => "relay_unavailable",
                PROTOCOL_UPGRADE => "protocol_upgrade",
                DEVICE_KEY_UNAVAILABLE => "device_authorization_unavailable",
                HOST_CHANGED => "identity",
                BUSY => "busy",
                DECLINED | REJECTED => "declined",
                REVOKED => "revoked",
                STOPPED => "ended",
                _ => "transport",
            };
            let _ = Store::open().and_then(|store| store.record_session("outgoing", mode, outcome));
            viewer.set_status(status);
            viewer.clear();
        })
        .is_err()
    {
        preview::nexdesk_m1_disconnect(id);
        return 0;
    }
    id
}

pub(crate) fn viewer_context(id: u64) -> Option<Arc<Context>> {
    preview::lookup(id)?.desktop.as_ref()?.collaboration.clone()
}

#[unsafe(no_mangle)]
pub extern "C" fn nexdesk_m2_trust(id: u64) -> bool {
    crate::ffi_guard(false, || {
        if preview::nexdesk_m1_status(id) != VERIFY_IDENTITY {
            return false;
        }
        preview::lookup(id)
            .and_then(|viewer| {
                viewer
                    .desktop
                    .as_ref()
                    .map(|desktop| desktop.trusted.send(true).is_ok())
            })
            .unwrap_or(false)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn nexdesk_m2_video_visible(id: u64, visible: bool) -> bool {
    crate::ffi_guard(false, || {
        let Some(viewer) = preview::lookup(id) else {
            return false;
        };
        let Some(desktop) = &viewer.desktop else {
            return false;
        };
        desktop.video_visible.send_if_modified(|current| {
            let changed = *current != visible;
            *current = visible;
            changed
        });
        true
    })
}

/// # Safety
/// `display` must contain `length` readable UTF-8 bytes, or be null with length zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m2_action(
    id: u64,
    kind: i32,
    generation: u64,
    x: i32,
    y: i32,
    code: u32,
    down: bool,
    display: *const u8,
    length: usize,
) -> bool {
    crate::ffi_guard(false, || {
        let Some(viewer) = preview::lookup(id) else {
            return false;
        };
        let Some(desktop) = &viewer.desktop else {
            return false;
        };
        if kind == ActionKind::Release as i32 {
            desktop
                .release
                .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
            return true;
        }
        // SAFETY: No borrowed pointer survives the current call.
        let Ok(display) = (unsafe { input_text(display, length) }) else {
            return false;
        };
        let action = Action {
            kind,
            generation,
            x,
            y,
            code,
            down,
            display: display.to_owned(),
            video_visible: None,
            pointer: None,
        };
        if !action.valid()
            || !matches!(
                action.kind(),
                ActionKind::Select
                    | ActionKind::Move
                    | ActionKind::Button
                    | ActionKind::Wheel
                    | ActionKind::Key
            )
        {
            return false;
        }
        let release_epoch = *desktop.release.borrow();
        if desktop
            .actions
            .try_send(QueuedAction {
                release_epoch,
                action,
            })
            .is_ok()
        {
            return true;
        }
        desktop
            .release
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        false
    })
}

/// # Safety
/// `output` must provide `capacity` writable bytes for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m2_info(id: u64, output: *mut u8, capacity: usize) -> usize {
    crate::ffi_guard(0, || {
        // SAFETY: The output belongs to the caller and is never retained.
        desktop_snapshot(id, |snapshot| unsafe {
            write_json(snapshot, output, capacity)
        })
        .unwrap_or(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn nexdesk_m2_info_snapshot(id: u64) -> *mut JsonSnapshot {
    crate::ffi_guard(std::ptr::null_mut(), || {
        desktop_snapshot(id, |value| JsonSnapshot::new(value)).unwrap_or(std::ptr::null_mut())
    })
}

fn desktop_snapshot<T>(id: u64, read: impl FnOnce(&DesktopSnapshot<'_>) -> T) -> Option<T> {
    let viewer = preview::lookup(id)?;
    let desktop = viewer.desktop.as_ref()?;
    let metrics = desktop
        .collaboration
        .as_ref()
        .map_or_else(DesktopMetrics::default, |context| context.desktop_metrics());
    let info = desktop.info.lock().ok()?;
    let (render_backend, render_ms) = viewer.render_metrics();
    Some(read(&DesktopSnapshot {
        info: &info,
        metrics,
        os: &info.desktop.os,
        app_version: &info.desktop.app_version,
        render_backend,
        render_ms,
    }))
}

async fn run(viewer: &Viewer, options: ConnectOptions, mut commands: Commands) -> u32 {
    let Some(context) = &viewer.desktop else {
        return MEDIA_FAILED;
    };
    let _collaboration = context
        .collaboration
        .as_ref()
        .zip(commands.collaboration.take())
        .map(|(context, commands)| context.start(commands));
    let stored = Store::open();
    let controller = if options.device_authorization {
        match controller_key() {
            Ok(key) => Some(key),
            Err(_) => return DEVICE_KEY_UNAVAILABLE,
        }
    } else {
        None
    };
    let saved_identity = stored.as_ref().ok().map(|store| options.target.pin(store));
    let confirm_first = options.auto_confirm_identity && matches!(saved_identity, Some(Ok(None)));
    let pin = saved_identity.and_then(Result::ok).flatten();
    let (code, mut pin) = if let Some(code) = options.code {
        (code, pin)
    } else {
        let (pin, code) = match stored.as_ref() {
            Ok(store) => match options.target.remembered(store) {
                Ok(Some(saved)) => saved,
                Ok(None) => return CREDENTIALS,
                Err(_) => return SAVED_CREDENTIAL_UNAVAILABLE,
            },
            Err(_) => return SAVED_CREDENTIAL_UNAVAILABLE,
        };
        (code, Some(pin))
    };
    let mut resume = None;
    let mut retries = ReconnectBudget::default();
    let mut noted = false;
    let mut control = options.control;
    let mut capabilities = options.capabilities;
    let mut native_reconnect = NativeReconnect::default();
    let start_chroma_444 = stored
        .as_ref()
        .ok()
        .and_then(|store| {
            let prefs = store.workspace_preferences().ok()?;
            let remembered = prefs
                .remember_presets
                .then_some(pin)
                .flatten()
                .and_then(|identity| {
                    store
                        .session_preset(options.target.mode(), &identity.to_string())
                        .ok()
                        .flatten()
                })
                .and_then(|preset| preset.quality);
            Some(remembered.map_or_else(
                || {
                    prefs.chroma_444.unwrap_or_else(|| match prefs.quality {
                        Some(preset) => preset != 1,
                        None => store
                            .desktop_preferences()
                            .map_or(true, |settings| settings.quality != "smooth"),
                    })
                },
                |quality| quality.wants_chroma_444(),
            ))
        })
        .unwrap_or(true);
    loop {
        let next_code = code.clone();
        let renewing = resume.is_some();
        let allow_native = native_reconnect.allowed();
        let diagnostics = NativeDiagnostics::default();
        if let Ok(mut info) = context.info.lock()
            && let Some(previous) = info.native_attempt.replace(diagnostics.clone())
            && let Some(previous) = previous.latest()
        {
            info.previous_native_diagnostic = Some(previous);
        }
        let trusted = &mut commands.trusted;
        let connection = async {
            let request = DesktopRequest {
                input: control,
                resume: resume
                    .as_ref()
                    .map(|token: &zeroize::Zeroizing<String>| token.as_str()),
                capabilities,
                controller: controller.as_ref(),
                force_relay: options.force_relay,
                system_cursor: options.renders_system_cursor,
                allow_native,
                start_chroma_444,
                native_diagnostics: Some(&diagnostics),
            };
            let confirm = move |identity: HostIdentity| async move {
                if let Ok(mut info) = context.info.lock() {
                    info.identity = Some(identity.to_string());
                }
                if pin.is_some() || confirm_first {
                    return true;
                }
                viewer.set_status(VERIFY_IDENTITY);
                tokio::time::timeout(
                    Duration::from_secs(17),
                    trusted.wait_for(|trusted| *trusted),
                )
                .await
                .is_ok_and(|result| result.is_ok())
            };
            let waiting = || {
                if !renewing {
                    viewer.set_status(WAITING_CONSENT);
                }
            };
            match &options.target {
                Target::Lan(address) => {
                    connect_desktop(*address, next_code, pin, request, confirm, waiting).await
                }
                Target::Directory(origin, device) => {
                    let proxy = tokio::task::spawn_blocking(|| Store::open()?.directory_proxy())
                        .await
                        .map_err(|_| SessionError::DirectoryUnavailable)?
                        .map_err(|_| SessionError::DirectoryUnavailable)?;
                    let directory = DirectoryClient::with_proxy(origin.clone(), proxy.as_ref())
                        .map_err(|_| SessionError::DirectoryUnavailable)?;
                    connect_via_directory(
                        directory,
                        device.clone(),
                        next_code,
                        pin,
                        request,
                        confirm,
                        waiting,
                    )
                    .await
                }
            }
        };
        let connected = tokio::select! {
            biased;
            _ = &mut commands.cancel => return STOPPED,
            result = connection => result,
        };
        let retry_failure = match connected {
            Ok(mut session) => {
                let established = Instant::now();
                let identity = session.connection.identity;
                let engine = session.connection.view.engine();
                let webrtc_fallback = session.connection.webrtc_fallback;
                let fallback = session.connection.native_fallback_reason;
                if webrtc_fallback && let Some(reason) = fallback {
                    native_reconnect.early_failure(reason);
                    diagnostics.fail_if_empty(reason.code(), reason.to_string());
                    diagnostics.note("webrtc_fallback", reason.code());
                }
                if session.capabilities.is_none() {
                    capabilities = None;
                }
                pin = Some(identity);
                resume = Some(session.resume.clone());
                if let Ok(mut info) = context.info.lock() {
                    info.desktop = DesktopState::default();
                    info.transport_engine = Some(engine);
                    info.native_fallback_reason =
                        fallback.or_else(|| native_reconnect.fallback_reason());
                    if let Ok(mut cursor) = context.cursor.lock() {
                        cursor.update(None);
                    }
                }
                while commands.actions.try_recv().is_ok() {}
                let native = (engine == TransportEngine::NativeUdp).then_some(&diagnostics);
                let outcome = drive(
                    viewer,
                    context,
                    &mut session,
                    &mut commands,
                    native,
                    |now| {
                        retries.frame(now);
                        if noted {
                            return;
                        }
                        noted = true;
                        let saved = stored.as_ref().ok().and_then(|store| {
                            let _ = store.record_session(
                                "outgoing",
                                options.target.mode(),
                                "connected",
                            );
                            options
                                .target
                                .connected(store, identity, options.remember.then_some(&code))
                                .ok()
                        });
                        if let Ok(mut info) = context.info.lock() {
                            info.saved_credentials = saved;
                            info.storage_failed = saved.is_none();
                        }
                    },
                )
                .await;
                if let Outcome::Lost(reason, _) = &outcome
                    && let Some(native) = native
                {
                    native.fail_if_empty("controller_link_lost", format!("{reason:?}"));
                }
                session.connection.view.close_native().await;
                if let Ok(mut info) = context.info.lock() {
                    info.desktop = DesktopState::default();
                    if let Ok(mut cursor) = context.cursor.lock() {
                        cursor.update(None);
                    }
                    info.media_interrupted = false;
                }
                viewer.clear();
                match outcome {
                    Outcome::Done(status) => return status,
                    Outcome::Upgrade => {
                        resume = None;
                        control = true;
                        retries = ReconnectBudget::default();
                        native_reconnect = NativeReconnect::default();
                    }
                    Outcome::Lost(reason, last_activity) => {
                        if engine == TransportEngine::NativeUdp {
                            // Recovery grace is time spent waiting, not proof that
                            // the young Native session ever became stable.
                            native_reconnect.lost(last_activity - established, webrtc_fallback);
                        }
                        if let Some(feature) = &context.collaboration {
                            feature.record_recovery(reason);
                        }
                    }
                }
                UNREACHABLE
            }
            Err(
                error @ (SessionError::Busy
                | SessionError::Unreachable
                | SessionError::DeviceOffline
                | SessionError::DirectoryUnavailable
                | SessionError::RelayUnavailable
                | SessionError::Media(_)),
            ) if renewing => status(error),
            Err(error) => return status(error),
        };
        let Some(delay) = retries.next_delay() else {
            return retry_failure;
        };
        if let Some(feature) = &context.collaboration {
            feature.record_recovery(RecoveryStage::Reconnecting);
        }
        viewer.set_status(RECONNECTING);
        tokio::select! { _ = &mut commands.cancel => return STOPPED, _ = tokio::time::sleep(delay) => {} }
    }
}

enum Outcome {
    Done(u32),
    Upgrade,
    Lost(RecoveryStage, Instant),
}

enum InteractiveUpdate {
    Input(Option<QueuedAction>),
    Frame(Result<Option<nexdesk_media::PixelFrame>, nexdesk_media::MediaError>),
}

struct VideoLiveness {
    picture: Instant,
    evidence: Instant,
    last_probe: Option<Instant>,
    sender: Option<(Instant, u32)>,
}

impl VideoLiveness {
    fn new(now: Instant) -> Self {
        Self {
            picture: now,
            evidence: now,
            last_probe: None,
            sender: None,
        }
    }

    fn probe_due(&self, now: Instant) -> bool {
        now.duration_since(self.picture) >= Duration::from_millis(750)
            && self
                .last_probe
                .is_none_or(|sent| now.duration_since(sent) >= Duration::from_millis(1500))
    }

    fn observe_sender(&mut self, sampled: Instant, frames: u32) -> bool {
        if sampled < self.picture {
            return false;
        }
        let previous = self.sender.replace((sampled, frames));
        let idle = previous.is_some_and(|(then, count)| {
            count == frames && sampled.duration_since(then) <= INPUT_SILENCE
        });
        if idle {
            self.evidence = sampled;
        }
        idle
    }
}

#[derive(Default)]
struct NativeReconnect {
    early_failures: u8,
    last_failure: Option<NativeFallbackReason>,
}

impl NativeReconnect {
    fn allowed(&self) -> bool {
        self.early_failures < 2
    }

    fn fallback_reason(&self) -> Option<NativeFallbackReason> {
        self.last_failure.filter(|_| !self.allowed())
    }

    fn early_failure(&mut self, reason: NativeFallbackReason) {
        if matches!(
            reason,
            NativeFallbackReason::RemoteUnsupported | NativeFallbackReason::NoCommonCodec
        ) {
            // The peer never attempted Native UDP with us.
            *self = Self::default();
            return;
        }
        self.early_failures = self.early_failures.saturating_add(1);
        self.last_failure = Some(reason);
    }

    fn lost(&mut self, uptime: Duration, webrtc_fallback: bool) {
        if uptime >= Duration::from_secs(10) {
            *self = Self::default();
        } else if webrtc_fallback {
            self.early_failure(NativeFallbackReason::NativeLinkLost);
        }
    }
}

#[derive(Default)]
struct ReconnectBudget {
    attempts: usize,
    frames: Option<(Instant, Instant)>,
}

impl ReconnectBudget {
    fn next_delay(&mut self) -> Option<Duration> {
        self.frames = None;
        let delay = *[650, 1500, 3200, 4600].get(self.attempts)?;
        self.attempts += 1;
        Some(Duration::from_millis(delay))
    }

    fn frame(&mut self, now: Instant) {
        if self.attempts == 0 {
            return;
        }
        let (first, previous) = self.frames.get_or_insert((now, now));
        if now.duration_since(*previous) >= INPUT_SILENCE {
            *first = now;
        }
        *previous = now;
        if now.duration_since(*first) >= Duration::from_secs(5) {
            *self = Self::default();
        }
    }
}

async fn drive(
    viewer: &Viewer,
    context: &DesktopContext,
    session: &mut ConnectedDesktop,
    commands: &mut Commands,
    diagnostics: Option<&NativeDiagnostics>,
    mut on_frame: impl FnMut(Instant),
) -> Outcome {
    let view = &mut session.connection.view;
    let Some(mut pipes) = view.take_pipes() else {
        return Outcome::Done(MEDIA_FAILED);
    };
    let pointer = pipes.pointer.take();
    let mut input = nexdesk_session::pointer::PointerSender::default();
    let feature = context.collaboration.as_ref();
    let (mut channel, mut attachment) = match feature {
        Some(context) => context.attach(pipes, session.capabilities, session.connection.identity),
        None => (pipes.control, None),
    };
    let sound = feature
        .filter(|_| {
            session
                .capabilities
                .is_some_and(|grant| grant.includes(Capabilities::AUDIO))
        })
        .and_then(|context| view.listen_sound(context.volume.clone()));
    let mut timer = tokio::time::interval(Duration::from_millis(750));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_activity = Instant::now();
    let mut video = VideoLiveness::new(last_activity);
    let mut sender_probes = tokio::task::JoinSet::new();
    let mut ice_interrupted = None;
    let mut stalled = false;
    let mut stats_tick = tokio::time::interval(Duration::from_secs(2));
    stats_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut stats_jobs = tokio::task::JoinSet::new();
    let record = |stage| {
        if let Some(feature) = feature {
            feature.record_recovery(stage);
        }
    };
    let mut rendered = false;
    let mut video_visible = *commands.video_visible.borrow_and_update();
    let mut state = DesktopState::default();
    let mut release_pending = false;
    loop {
        tokio::select! {
            biased;
            _ = &mut commands.cancel => {
                if channel.send(&ControlMessage::Action(Action::simple(ActionKind::Close)).pack()) {
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
                return Outcome::Done(STOPPED);
            }
            _ = commands.release.changed() => {
                release_pending = !input.send(Action::simple(ActionKind::Release), &channel, pointer.as_ref());
            }
            _ = commands.video_visible.changed() => {
                video_visible = *commands.video_visible.borrow_and_update();
                video = VideoLiveness::new(Instant::now());
                sender_probes = tokio::task::JoinSet::new();
                stats_jobs = tokio::task::JoinSet::new();
                stats_tick.reset_immediately();
                if let Some(attachment) = &mut attachment {
                    attachment.reset_rates();
                }
                if rendered && channel.is_open() {
                    let _ = channel.send(&ControlMessage::Action(Action::heartbeat(video_visible)).pack());
                }
            }
            message = channel.recv() => {
                let Some(message) = message else {
                    return Outcome::Lost(RecoveryStage::ChannelClosed, last_activity);
                };
                match ControlMessage::unpack(&message) {
                    Some(ControlMessage::State(mut next)) => {
                        last_activity = Instant::now();
                        if let Ok(mut cursor) = context.cursor.lock() { cursor.update(next.cursor_kind); }
                        next.can_input &= session.grant == Grant::Control;
                        if let Ok(mut info) = context.info.lock() { info.desktop = next.clone(); }
                        state = next;
                    }
                    Some(ControlMessage::End(reason)) => {
                        let reason = EndReason::try_from(reason);
                        if let (Ok(reason), Some(native)) = (&reason, diagnostics) {
                            let detail = format!("{reason:?}");
                            if *reason == EndReason::Closed {
                                native.note("remote_end", detail);
                            } else {
                                native.fail_if_empty("remote_end", detail);
                            }
                        }
                        return Outcome::Done(match reason {
                            Ok(EndReason::Revoked) => REVOKED,
                            Ok(EndReason::CaptureUnavailable) => CAPTURE_FAILED,
                            Ok(EndReason::Closed) => STOPPED,
                            _ => MEDIA_FAILED,
                        });
                    }
                    _ => return Outcome::Done(MEDIA_FAILED),
                }
            }
            _ = timer.tick() => {
                if let Some(context) = feature
                    && context.upgrade.swap(false, Relaxed) && session.grant == Grant::View
                {
                    let _ = channel.send(&ControlMessage::Action(Action::simple(ActionKind::Close)).pack());
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    return Outcome::Upgrade;
                }
                let link = view.connection_state();
                if matches!(link, PeerConnectionState::Failed | PeerConnectionState::Closed) {
                    return Outcome::Lost(RecoveryStage::PeerFailed, last_activity);
                }
                let disconnected = link == PeerConnectionState::Disconnected;
                if disconnected {
                    ice_interrupted.get_or_insert_with(Instant::now);
                } else {
                    ice_interrupted = None;
                }
                let expects_frame = video_visible || !rendered;
                let now = Instant::now();
                if video_visible && rendered && !disconnected && sender_probes.is_empty()
                    && video.probe_due(now) && let Some(feature) = feature && let Some(link) = feature.link() {
                    video.last_probe = Some(now);
                    let id = feature.next();
                    sender_probes.spawn(async move { (now, link.sender_frames(id).await) });
                }
                if ice_interrupted.is_some_and(|since| since.elapsed() >= RECOVERY_GRACE)
                    || (expects_frame && video.evidence.elapsed() >= RECOVERY_GRACE) {
                    return Outcome::Lost(RecoveryStage::Timeout, last_activity);
                }
                if !stalled && (disconnected || (expects_frame && video.evidence.elapsed() >= INPUT_SILENCE)) {
                    stalled = true;
                    if let Ok(mut info) = context.info.lock() { info.media_interrupted = true; }
                    record(if disconnected { RecoveryStage::IceInterrupted } else { RecoveryStage::MediaStalled });
                    release_pending = true;
                }
                if channel.is_open() {
                    if release_pending {
                        release_pending = !input.send(Action::simple(ActionKind::Release), &channel, pointer.as_ref());
                    }
                    let heartbeat = Action::heartbeat(video_visible || !rendered);
                    // Retry on the next tick when SCTP is busy. The peer and frame
                    // watchdogs still detect actual transport loss.
                    let _ = channel.send(&ControlMessage::Action(heartbeat).pack());
                }
            }
            Some(Ok((sampled, Some(frames)))) = sender_probes.join_next(), if !sender_probes.is_empty() => {
                last_activity = last_activity.max(sampled);
                if video.observe_sender(sampled, frames) && stalled && view.connection_state() == PeerConnectionState::Connected {
                    stalled = false;
                    if let Ok(mut info) = context.info.lock() { info.media_interrupted = false; }
                    record(RecoveryStage::SourceIdle);
                }
            }
            _ = stats_tick.tick(), if video_visible && attachment.is_some() && stats_jobs.is_empty() => {
                let sample = view.stats();
                stats_jobs.spawn(async move {
                    tokio::time::timeout(Duration::from_millis(180), sample).await.ok().and_then(Result::ok)
                });
            }
            Some(Ok(sample)) = stats_jobs.join_next(), if !stats_jobs.is_empty() => {
                if let Some(attachment) = &mut attachment {
                    let status = sound.as_ref().map(nexdesk_media::ReceivedSound::status).unwrap_or_default();
                    attachment.update_sample(Instant::now(), sample, status);
                }
            }
            update = async {
                // Poll input and video fairly after servicing high-priority lifecycle events.
                tokio::select! {
                    queued = commands.actions.recv() => InteractiveUpdate::Input(queued),
                    frame = view.next_frame(), if video_visible || !rendered => InteractiveUpdate::Frame(frame),
                }
            } => match update {
                InteractiveUpdate::Frame(Ok(Some(frame))) => {
                    let now = Instant::now();
                    last_activity = now;
                    video = VideoLiveness::new(now);
                    if !viewer.publish(frame) { return Outcome::Done(MEDIA_FAILED); }
                    if !rendered { rendered = true; record(RecoveryStage::FirstFrame); }
                    if stalled && view.connection_state() == PeerConnectionState::Connected {
                        stalled = false;
                        if let Ok(mut info) = context.info.lock() { info.media_interrupted = false; }
                        record(RecoveryStage::MediaResumed);
                    }
                    on_frame(now);
                }
                InteractiveUpdate::Frame(Ok(None)) => return Outcome::Lost(RecoveryStage::TrackEnded, last_activity),
                InteractiveUpdate::Frame(Err(_)) => return Outcome::Done(MEDIA_FAILED),
                InteractiveUpdate::Input(None) => return Outcome::Done(STOPPED),
                InteractiveUpdate::Input(Some(queued)) => {
                    let action = queued.after_release(&mut commands.release, || {
                        release_pending = !input.send(Action::simple(ActionKind::Release), &channel, pointer.as_ref());
                    });
                    if video_visible && !stalled && video.evidence.elapsed() < INPUT_SILENCE
                        && let Some(action) = action && action.generation == state.generation
                        && (action.kind() == ActionKind::Select || (state.can_input && !release_pending))
                        && !input.send(action, &channel, pointer.as_ref()) {
                        release_pending = true;
                    }
                }
            }
        }
    }
}

fn status(error: SessionError) -> u32 {
    match error {
        SessionError::Pairing(PairingError::IdentityChanged) => HOST_CHANGED,
        SessionError::Rejected | SessionError::Pairing(_) => REJECTED,
        SessionError::Declined => DECLINED,
        SessionError::Unconfirmed => STOPPED,
        SessionError::ResumeExpired => REVOKED,
        SessionError::Unreachable => UNREACHABLE,
        SessionError::DeviceOffline => DEVICE_OFFLINE,
        SessionError::DirectoryUnavailable => DIRECTORY_UNAVAILABLE,
        SessionError::RelayUnavailable => RELAY_UNAVAILABLE,
        SessionError::ProtocolUpgrade => PROTOCOL_UPGRADE,
        SessionError::Busy => BUSY,
        SessionError::Unsupported => UNSUPPORTED,
        _ => MEDIA_FAILED,
    }
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum LocalOperation {
    DirectoryHealth {
        origin: String,
    },
    DirectoryPresence {
        origin: String,
        device: String,
    },
    DiscoverLan,
    Recent,
    DirectoryRecent,
    RecentGroup {
        origin: Option<String>,
        target: String,
        name: String,
    },
    DirectoryRename {
        origin: String,
        device: String,
        label: String,
    },
    DirectoryForget {
        origin: String,
        device: String,
        remove_recent: bool,
    },
    Rename {
        endpoint: String,
        label: String,
    },
    Forget {
        endpoint: String,
        remove_recent: bool,
    },
    HostPreferences,
    SaveHostPreferences {
        settings: HostPreferences,
    },
    DesktopPreferences,
    SaveDesktopPreferences {
        settings: DesktopPreferences,
    },
    WorkspacePreferences,
    SaveWorkspacePreferences {
        settings: WorkspacePreferences,
        #[serde(default)]
        proxy_password: Option<String>,
    },
    SetWorkspaceProxyPassword {
        proxy: WorkspaceProxy,
        password: String,
    },
    SessionPreset {
        mode: String,
        identity: String,
    },
    SaveSessionPreset {
        mode: String,
        identity: String,
        preset: SessionPreset,
    },
    ClearSessionPresets,
    TrustedDevices,
    RevokeTrustedDevice {
        scope: String,
        identity: String,
    },
    SessionHistory,
    ClearSessionHistory,
}

/// # Safety
/// `request` and `output` are valid, nonoverlapping readable and writable buffers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m2_local(
    request: *const u8,
    length: usize,
    output: *mut u8,
    capacity: usize,
) -> usize {
    crate::ffi_guard(0, || {
        // SAFETY: The caller supplies a stable readable input for this call.
        let Some(operation) = (unsafe { parse_local(request, length) }) else {
            return 0;
        };
        let result = match local_operation(operation) {
            Ok(value) => json!({"ok":value}),
            Err(_) => json!({"error":"storage_unavailable"}),
        };
        // SAFETY: `output` remains caller-owned and cannot alias `request`.
        unsafe { write_json(&result, output, capacity) }
    })
}

/// # Safety
/// A non-null request must provide the stated readable length for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m2_local_snapshot(
    request: *const u8,
    length: usize,
) -> *mut JsonSnapshot {
    crate::ffi_guard(std::ptr::null_mut(), || {
        // SAFETY: The input remains caller-owned and is parsed during this call.
        let result = match unsafe { parse_local(request, length) } {
            Some(operation) => match local_operation(operation) {
                Ok(value) => json!({"ok": value}),
                Err(error) => json!({"error": store_error_code(&error)}),
            },
            None => json!({"error": "invalid_request"}),
        };
        JsonSnapshot::new(&result)
    })
}

unsafe fn parse_local(request: *const u8, length: usize) -> Option<LocalOperation> {
    if request.is_null() || !(1..=12 * 1024).contains(&length) {
        return None;
    }
    // SAFETY: The caller supplies a bounded readable buffer.
    serde_json::from_slice(unsafe { std::slice::from_raw_parts(request, length) }).ok()
}

fn store_error_code(error: &StoreError) -> &'static str {
    match error {
        StoreError::DataDirectory => "data_directory_unavailable",
        StoreError::Database(_) => "database_unavailable",
        StoreError::Credentials(_) => "credentials_unavailable",
        StoreError::CredentialLock(_) => "credential_lock_unavailable",
        StoreError::Invalid => "invalid_settings",
        StoreError::Pairing(_) => "invalid_pairing",
        StoreError::Controller(_) => "invalid_controller",
    }
}

fn local_operation(operation: LocalOperation) -> Result<Value, StoreError> {
    if matches!(operation, LocalOperation::DiscoverLan) {
        use nexdesk_session::discovery::{ScanResult, discover};
        if Store::open()?.desktop_preferences()?.lan_discovery_disabled {
            return Ok(json!(ScanResult::Disabled));
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| StoreError::Invalid)?;
        return Ok(json!(runtime.block_on(discover())));
    }
    if let LocalOperation::DirectoryHealth { origin } = operation {
        let origin = origin.parse().map_err(|_| StoreError::Invalid)?;
        let Ok(proxy) = Store::open()?.directory_proxy() else {
            return Ok(json!("proxy"));
        };
        let Ok(client) = DirectoryClient::with_proxy(origin, proxy.as_ref()) else {
            return Ok(json!("proxy"));
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| StoreError::Invalid)?;
        return Ok(json!(runtime.block_on(client.health())));
    }
    if let LocalOperation::DirectoryPresence { origin, device } = operation {
        let origin = origin.parse().map_err(|_| StoreError::Invalid)?;
        let device = device.parse().map_err(|_| StoreError::Invalid)?;
        let Ok(proxy) = Store::open()?.directory_proxy() else {
            return Ok(json!({"online":null}));
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| StoreError::Invalid)?;
        return match runtime.block_on(async {
            DirectoryClient::with_proxy(origin, proxy.as_ref())?
                .presence(&device)
                .await
        }) {
            Ok(presence) => Ok(json!(presence)),
            Err(_) => Ok(json!({"online":null})),
        };
    }
    let store = Store::open()?;
    let address = |endpoint: String| {
        endpoint
            .parse::<SocketAddr>()
            .map_err(|_| StoreError::Invalid)
    };
    match operation {
        LocalOperation::DirectoryPresence { .. }
        | LocalOperation::DirectoryHealth { .. }
        | LocalOperation::DiscoverLan => {
            unreachable!("handled before database access")
        }
        LocalOperation::Recent => Ok(json!(store.recent()?)),
        LocalOperation::DirectoryRecent => Ok(json!(store.directory_recent()?)),
        LocalOperation::RecentGroup {
            origin,
            target,
            name,
        } => {
            if let Some(origin) = origin {
                let origin = origin
                    .parse::<ServerOrigin>()
                    .map_err(|_| StoreError::Invalid)?;
                let device = target
                    .parse::<DeviceId>()
                    .map_err(|_| StoreError::Invalid)?;
                store.set_recent_group(origin.as_str(), &device.to_string(), &name)?;
            } else {
                store.set_recent_group("", &address(target)?.to_string(), &name)?;
            }
            Ok(Value::Null)
        }
        LocalOperation::DirectoryRename {
            origin,
            device,
            label,
        } => {
            store.directory_rename(
                &origin.parse().map_err(|_| StoreError::Invalid)?,
                &device.parse().map_err(|_| StoreError::Invalid)?,
                &label,
            )?;
            Ok(Value::Null)
        }
        LocalOperation::DirectoryForget {
            origin,
            device,
            remove_recent,
        } => {
            store.directory_forget(
                &origin.parse().map_err(|_| StoreError::Invalid)?,
                &device.parse().map_err(|_| StoreError::Invalid)?,
                remove_recent,
            )?;
            Ok(Value::Null)
        }
        LocalOperation::Rename { endpoint, label } => {
            store.rename(address(endpoint)?, &label)?;
            Ok(Value::Null)
        }
        LocalOperation::Forget {
            endpoint,
            remove_recent,
        } => {
            store.forget(address(endpoint)?, remove_recent)?;
            Ok(Value::Null)
        }
        LocalOperation::HostPreferences => Ok(json!(store.host_preferences()?)),
        LocalOperation::DesktopPreferences => Ok(json!(store.desktop_preferences()?)),
        LocalOperation::SaveDesktopPreferences { settings } => {
            Ok(json!(store.save_desktop_preferences(settings)?))
        }
        LocalOperation::WorkspacePreferences => Ok(json!(store.workspace_preferences()?)),
        LocalOperation::SaveWorkspacePreferences {
            settings,
            proxy_password,
        } => {
            let password = proxy_password.map(Zeroizing::new);
            Ok(json!(store.save_workspace_with_proxy(
                settings,
                password.as_ref().map(|value| value.as_str())
            )?))
        }
        LocalOperation::SetWorkspaceProxyPassword { proxy, password } => {
            let password = Zeroizing::new(password);
            store.set_workspace_proxy_password(proxy, &password)?;
            Ok(Value::Null)
        }
        LocalOperation::SessionPreset { mode, identity } => {
            Ok(json!(store.session_preset(&mode, &identity)?))
        }
        LocalOperation::SaveSessionPreset {
            mode,
            identity,
            preset,
        } => {
            store.save_session_preset(&mode, &identity, preset)?;
            Ok(Value::Null)
        }
        LocalOperation::ClearSessionPresets => {
            store.clear_session_presets()?;
            Ok(Value::Null)
        }
        LocalOperation::TrustedDevices => Ok(json!(store.trusted_devices()?)),
        LocalOperation::RevokeTrustedDevice { scope, identity } => {
            store.revoke_controller(&scope, &ControllerIdentity::parse(&identity)?)?;
            Ok(Value::Null)
        }
        LocalOperation::SessionHistory => Ok(json!(store.session_history()?)),
        LocalOperation::ClearSessionHistory => {
            store.clear_session_history()?;
            Ok(json!({}))
        }
        LocalOperation::SaveHostPreferences { settings } => {
            LanEndpoint::parse(&settings.address, &settings.port.to_string())
                .map_err(|_| StoreError::Invalid)?;
            if settings.source.len() > 128
                || settings.share_root.len() > 2048
                || (!settings.share_root.is_empty()
                    && !std::path::Path::new(&settings.share_root).is_absolute())
            {
                return Err(StoreError::Invalid);
            }
            store.save_host_preferences(&settings)?;
            Ok(Value::Null)
        }
    }
}

pub(crate) unsafe fn write_json(value: &impl Serialize, output: *mut u8, capacity: usize) -> usize {
    if output.is_null() || capacity > MAX_OUTPUT {
        return 0;
    }
    let Ok(bytes) = serde_json::to_vec(value) else {
        return 0;
    };
    if bytes.len() > capacity {
        return 0;
    }
    // SAFETY: Maximum length was checked against diagnosed caller capacity; the Rust allocation is distinct.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), output, bytes.len()) };
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_static_sender_can_prove_liveness_but_a_missing_picture_cannot() {
        let start = Instant::now();
        let at = |second| start + Duration::from_secs(second);
        let mut watch = VideoLiveness::new(start);
        assert!(!watch.probe_due(start));
        for second in (2..=22).step_by(2) {
            assert_eq!(watch.observe_sender(at(second), 35), second != 2);
        }
        assert_eq!(watch.evidence, at(22));
        assert!(!watch.observe_sender(at(24), 42));
        assert!(!watch.observe_sender(at(28), 42));
        for second in 30..=40 {
            assert!(!watch.observe_sender(at(second), 50 + second as u32));
        }
        assert!(at(40).duration_since(watch.evidence) >= RECOVERY_GRACE);
        let mut renewed = VideoLiveness::new(at(45));
        assert!(!renewed.observe_sender(at(44), 51));
        assert!(renewed.sender.is_none());
    }

    #[test]
    fn stable_video_renews_the_retry_budget_for_independent_outages() {
        let mut budget = ReconnectBudget::default();
        let start = Instant::now();
        for cycle in 0..6 {
            assert_eq!(budget.next_delay(), Some(Duration::from_millis(650)));
            for second in 0..=5 {
                budget.frame(start + Duration::from_secs(cycle * 20 + second));
            }
        }
    }

    #[test]
    fn isolated_frames_with_long_gaps_cannot_enable_unlimited_retries() {
        let mut budget = ReconnectBudget::default();
        let start = Instant::now();
        for (n, ms) in [650, 1500, 3200, 4600].into_iter().enumerate() {
            assert_eq!(budget.next_delay(), Some(Duration::from_millis(ms)));
            let now = start + Duration::from_secs(30 * n as u64);
            for second in [0, 1, 8, 9] {
                budget.frame(now + Duration::from_secs(second));
            }
        }
        assert_eq!(budget.next_delay(), None);
    }

    #[test]
    fn stable_native_session_resets_early_failures_and_reconnects_with_native() {
        let mut policy = NativeReconnect::default();
        policy.early_failure(NativeFallbackReason::IceTimeout);
        policy.lost(Duration::from_secs(35), true);
        policy.lost(Duration::from_secs(3), true);
        assert!(policy.allowed());
        assert_eq!(policy.fallback_reason(), None);
    }

    #[test]
    fn native_reconnect_uses_fallback_after_two_consecutive_early_failures() {
        let mut policy = NativeReconnect::default();
        policy.lost(Duration::from_secs(3), true);
        assert!(policy.allowed());
        policy.early_failure(NativeFallbackReason::FirstFrameTimeout);
        assert!(!policy.allowed());
        assert_eq!(
            policy.fallback_reason(),
            Some(NativeFallbackReason::FirstFrameTimeout)
        );
    }

    #[test]
    fn native_only_and_legacy_sessions_do_not_exhaust_the_native_reconnect_budget() {
        let mut policy = NativeReconnect::default();
        for _ in 0..3 {
            policy.lost(Duration::from_secs(3), false);
            assert!(policy.allowed());
        }
        for _ in 0..3 {
            policy.early_failure(NativeFallbackReason::RemoteUnsupported);
            assert!(policy.allowed());
        }
    }

    #[test]
    fn release_discards_earlier_input_and_preserves_display_selection() {
        let (sender, mut epoch) = watch::channel(0);
        let queued = |kind| QueuedAction {
            release_epoch: *sender.borrow(),
            action: Action::simple(kind),
        };
        let key = queued(ActionKind::Key);
        sender.send_replace(1);
        let selection = queued(ActionKind::Select);
        let mut releases = 0;
        assert!(key.after_release(&mut epoch, || releases += 1).is_none());
        assert_eq!(
            selection
                .after_release(&mut epoch, || releases += 1)
                .map(|action| action.kind()),
            Some(ActionKind::Select)
        );
        assert_eq!(releases, 1);

        let selection = queued(ActionKind::Select);
        sender.send_replace(2);
        // Rebuilding the input surface can issue a second release after selecting.
        assert!(
            selection
                .after_release(&mut epoch, || releases += 1)
                .is_some()
        );
        assert!(
            queued(ActionKind::Key)
                .after_release(&mut epoch, || releases += 1)
                .is_some()
        );
        assert_eq!(releases, 2);
    }
}
