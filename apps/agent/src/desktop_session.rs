use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use axum::{
    Extension, Json,
    extract::{ConnectInfo, OriginalUri, State},
    http::{HeaderMap, StatusCode, header},
};
use nexdesk_directory::{IceConfiguration, RemoteIdentity};
use nexdesk_media::{
    CaptureKind, CaptureRegion, CaptureTarget, ControlPipe, DesktopMediaSettings, DesktopPipes,
    HostPeer, IceOptions, PeerConnectionState, capture_sources,
};
use nexdesk_platform::{
    AudioCapture, Input, InputError, InputLease, Monitor, NativeInput, Region, screen_region,
};
use nexdesk_session::{
    DesktopAnswer, DesktopOffer,
    collaboration::Capabilities,
    control::{
        Action, ActionKind, ControlMessage, DesktopState, Display, EndReason, Grant, INPUT_SILENCE,
        LEGACY_DESKTOP_DIMENSION, MAX_DESKTOP_DIMENSION, RECOVERY_GRACE,
    },
    ice_options,
    native_ice::PendingNative,
    pairing::{LoginConfirmation, NativeSessionKey, ProtectedAnswer, ProtectedOffer},
    transport::{
        NATIVE_DESCRIPTION, NativeCandidates, NativeFallbackReason, TransportCapabilities,
    },
};
use tokio::sync::{OwnedSemaphorePermit, watch};
use zeroize::Zeroizing;

use crate::{
    collaboration::{Collaboration, SessionAlive},
    desktop_host::{DesktopHost, Incoming},
    file_service::FileService,
    server::{Host, LoginRoute},
};

const CONNECT_TIME: Duration = Duration::from_secs(12);

pub(crate) async fn finish(
    State(host): State<Arc<Host>>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    OriginalUri(uri): OriginalUri,
    Extension(closed): Extension<watch::Receiver<bool>>,
    headers: HeaderMap,
    Json(request): Json<LoginConfirmation>,
) -> Result<Json<ProtectedAnswer>, StatusCode> {
    if headers.contains_key(header::ORIGIN) {
        return Err(StatusCode::FORBIDDEN);
    }
    finish_session(
        host,
        source.ip().to_canonical(),
        OfferRequest::Pair(request),
        uri.path() == "/m3/pair/finish",
        None,
        closed,
    )
    .await
    .map(Json)
}

pub(crate) struct DirectorySession {
    pub remote: RemoteIdentity,
    pub flow: String,
    pub ice: IceConfiguration,
}

pub(crate) enum OfferRequest {
    Pair(LoginConfirmation),
    Authenticated(ProtectedOffer),
}

struct NativeAnswer {
    local: PendingNative,
    remote: NativeCandidates,
    key: NativeSessionKey,
}

pub(crate) async fn finish_session(
    host: Arc<Host>,
    ip: IpAddr,
    request: OfferRequest,
    extended: bool,
    directory: Option<DirectorySession>,
    mut closed: watch::Receiver<bool>,
) -> Result<ProtectedAnswer, StatusCode> {
    let desktop = host.desktop.clone().ok_or(StatusCode::NOT_FOUND)?;
    let slot = desktop.reserve()?;
    let mut revoked = desktop.revocation(directory.is_some());
    let epoch = *revoked.borrow();
    let target = desktop.capture();
    let mut shutdown = host.shutdown.clone();
    if *shutdown.borrow() || *closed.borrow() || closed.has_changed().is_err() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let route = directory.as_ref().map_or_else(
        || LoginRoute::desktop(extended),
        |session| LoginRoute::Directory(session.flow.clone()),
    );
    let (login, request) = match request {
        OfferRequest::Pair(request) => {
            let (proof, offer) = request.split();
            let pending = host.take_challenge(ip, &route, &proof.id)?;
            (
                pending
                    .authenticate(proof)
                    .map_err(|_| StatusCode::UNAUTHORIZED)?,
                offer,
            )
        }
        OfferRequest::Authenticated(offer) => {
            (host.take_authenticated(ip, &route, &offer.id)?, offer)
        }
    };
    let dimension_limit = if login.scoped() {
        MAX_DESKTOP_DIMENSION
    } else {
        LEGACY_DESKTOP_DIMENSION
    };
    let native_key = login.native_session_key();
    let challenge = request.id.clone();
    let (clear, key, binding) = login
        .open_bound(request)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let clear = Zeroizing::new(clear);
    let mut offer: DesktopOffer =
        serde_json::from_str(&clear).map_err(|_| StatusCode::BAD_REQUEST)?;
    let controller = offer
        .controller_proof
        .take()
        .zip(binding.as_ref())
        .map(|(proof, binding)| proof.verify(binding, &challenge, &offer))
        .transpose()
        .map_err(|_| StatusCode::UNAUTHORIZED)?
        .flatten();
    let remote = directory.as_ref().map(|session| &session.remote);
    if offer.capabilities.is_some() != extended || offer.remote.as_ref() != remote {
        return Err(StatusCode::BAD_REQUEST);
    }
    let wants_input = offer.request_input && desktop.allows_control() && is_screen(target);
    let (input, supports_modes, audio_supported) = tokio::task::spawn_blocking(move || {
        let input = wants_input.then(|| NativeInput::open().ok()).flatten();
        (
            input,
            monitor_for_capture(target).is_some(),
            AudioCapture::supported(),
        )
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let share = desktop.share();
    let mut available = Capabilities::CLIPBOARD;
    if audio_supported {
        available = available.with(Capabilities::AUDIO);
    }
    if share.is_some() {
        available = available
            .with(Capabilities::FILE_READ)
            .with(Capabilities::FILE_WRITE);
    }
    if supports_modes {
        available = available.with(Capabilities::DISPLAY);
    }
    if input.is_some() && cfg!(any(windows, target_os = "macos")) {
        available = available.with(Capabilities::TEXT);
    }
    if remote.is_some() && host.allow_shell.load(Ordering::Acquire) {
        available = available.with(Capabilities::SHELL);
    }
    let requested = offer
        .capabilities
        .unwrap_or_default()
        .intersection(available);
    let (id, access) = tokio::select! {
        biased;
        _ = revoked.changed() => return Err(StatusCode::FORBIDDEN),
        _ = shutdown.changed() => return Err(StatusCode::SERVICE_UNAVAILABLE),
        _ = closed.wait_for(|value| *value) => return Err(StatusCode::FORBIDDEN),
        result = desktop.authorize(Incoming {
            ip, request_input: offer.request_input, can_input: input.is_some(),
            capabilities: requested, remote: remote.cloned(), controller,
        }, offer.resume.as_deref()) => result?,
    };
    let mut media_settings = DesktopMediaSettings {
        capture: target,
        extended,
        audio: access.capabilities.includes(Capabilities::AUDIO),
        encoding: desktop.encoding(),
        start_paused: false,
    };
    let shell = access.capabilities.includes(Capabilities::SHELL);
    let ice = directory
        .as_ref()
        .map_or(IceOptions::Lan, |session| ice_options(session.ice.clone()));
    let extension = TransportCapabilities::from_sdp(&offer.sdp);
    let native_request = native_key.and_then(|key| {
        if !host.media.supports_native(&media_settings) {
            return None;
        }
        let extension = extension.as_ref()?;
        Some((extension.native_candidates()?.clone(), key))
    });
    let can_web_rtc = cfg!(feature = "webrtc")
        && extension
            .as_ref()
            .is_none_or(TransportCapabilities::web_rtc);
    if !can_web_rtc && native_request.is_none() {
        return Err(StatusCode::NOT_FOUND);
    }
    // Keep the fallback capture unopened while the native engine probes the screen.
    media_settings.start_paused = native_request.is_some();
    let prepare_native = async {
        let Some((remote, key)) = native_request else {
            return Ok(None);
        };
        let loopback = directory.as_ref().map_or_else(
            || ip.is_loopback(),
            |session| session.remote.origin.starts_with("http://"),
        );
        let (local, codecs, chroma_444) = tokio::join!(
            PendingNative::gather(ice.clone(), loopback),
            host.media
                .native_encode_codecs(&media_settings, &remote.codecs),
            host.media
                .native_encode_444(&media_settings, remote.chroma_444 && remote.bt709_full),
        );
        let mut local = local?;
        local.set_codecs(codecs);
        local.candidates.chroma_444 = chroma_444;
        Ok::<_, NativeFallbackReason>(Some(NativeAnswer { local, remote, key }))
    };
    let negotiate = async {
        #[cfg(feature = "webrtc")]
        if can_web_rtc && directory.is_some() {
            host.media
                .answer_routed(&offer.sdp, media_settings, ice.clone(), shell)
                .await
                .map(Some)
        } else if can_web_rtc {
            host.media
                .answer_desktop(&offer.sdp, media_settings)
                .await
                .map(Some)
        } else {
            Ok(None)
        }
        #[cfg(not(feature = "webrtc"))]
        Ok::<Option<(HostPeer, String, DesktopPipes)>, nexdesk_media::MediaError>(None)
    };
    let (rtc, native) = tokio::select! {
        biased;
        _ = revoked.changed() => return Err(StatusCode::FORBIDDEN),
        _ = shutdown.changed() => return Err(StatusCode::SERVICE_UNAVAILABLE),
        _ = closed.wait_for(|value| *value) => return Err(StatusCode::FORBIDDEN),
        result = tokio::time::timeout(Duration::from_secs(8), async {
            tokio::join!(negotiate, prepare_native)
        }) => result.map_err(|_| StatusCode::GATEWAY_TIMEOUT)?,
    };
    let rtc = rtc.ok().flatten();
    let (rtc, mut sdp) = if let Some((peer, sdp, pipes)) = rtc {
        (Some((peer, pipes)), sdp)
    } else {
        let mut sdp = NATIVE_DESCRIPTION.to_owned();
        nexdesk_media::advertise_native_media(&mut sdp, false, extended);
        (None, sdp)
    };
    let native = match native {
        Ok(Some(native)) => {
            if TransportCapabilities::native_with_fallback(
                native.local.candidates.clone(),
                rtc.is_some(),
            )
            .advertise(&mut sdp)
            .is_some()
            {
                Some(native)
            } else {
                native.local.diagnostics().fail(
                    "native_startup_failed",
                    "native ICE description exceeded the SDP extension limit",
                );
                native.local.close().await;
                None
            }
        }
        Ok(None) => None,
        Err(_) => {
            if rtc.is_some() {
                let _ = TransportCapabilities::web_rtc_after_native_gather_failure()
                    .advertise(&mut sdp);
            }
            None
        }
    };
    if rtc.is_none() && native.is_none() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let grant = access.input;
    let capabilities = access.capabilities;
    let service = FileService {
        scope: share.zip(access.files.clone()),
        capabilities,
        revoked: revoked.clone(),
        shutdown: shutdown.clone(),
    };
    let resume = desktop.begin(id, ip, access, epoch)?;
    let answer = Zeroizing::new(
        serde_json::to_string(&DesktopAnswer {
            sdp,
            grant,
            resume: resume.to_string(),
            capabilities: extended.then_some(capabilities),
            remote: remote.cloned(),
        })
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    );
    let answer = key
        .seal(&answer)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let input = (grant == Grant::Control).then_some(input).flatten();
    let directory = remote.is_some();
    tokio::spawn(async move {
        let mut disconnected = (!directory).then(|| closed.clone());
        let selected = tokio::select! {
            biased;
            _ = revoked.changed() => None,
            _ = shutdown.changed() => None,
            _ = receiver_closed(&mut disconnected), if !directory => None,
            selected = select_engine(rtc, native, &host, media_settings, &offer.sdp, shell) => selected,
        };
        let Some((peer, pipes)) = selected else {
            desktop.end(id, false, directory);
            return;
        };
        let (files_stop, file_ended) = watch::channel(false);
        let shell_task = pipes
            .shell
            .map(|pipe| tokio::spawn(crate::shell::serve(pipe, file_ended.clone())));
        let file_task = pipes
            .files
            .map(|pipe| tokio::spawn(service.run(pipe, file_ended)));
        run(DesktopSession {
            owner: desktop,
            id,
            peer,
            channel: pipes.control,
            pointer: pipes.pointer,
            collaboration: pipes.collaboration,
            capabilities,
            files_stop,
            file_task,
            shell_task,
            input,
            target,
            can_switch_displays: !host.fixed_display && grant == Grant::Control,
            dimension_limit,
            directory,
            revoked,
            shutdown,
            closed: (!directory).then_some(closed),
            _slot: slot,
        })
        .await;
    });
    Ok(ProtectedAnswer { answer })
}

async fn select_engine(
    rtc: Option<(HostPeer, DesktopPipes)>,
    native: Option<NativeAnswer>,
    host: &Host,
    settings: DesktopMediaSettings,
    offer: &str,
    shell: bool,
) -> Option<(HostPeer, DesktopPipes)> {
    let Some(native) = native else {
        let rtc = rtc?;
        if settings.start_paused {
            rtc.0.set_video_visible(true);
        }
        return Some(rtc);
    };
    #[cfg(not(target_os = "windows"))]
    {
        // The currently available native decoder and standalone encoder are Windows-only.
        native.local.close().await;
        let _ = (native.remote, native.key);
        let _ = (host, settings, offer, shell);
        let rtc = rtc?;
        rtc.0.set_video_visible(true);
        Some(rtc)
    }
    #[cfg(target_os = "windows")]
    {
        use nexdesk_media::NATIVE_ACTIVATE;
        use nexdesk_session::native_ice::Role;
        let diagnostics = native.local.diagnostics().clone();
        let mut pending_link = None;
        let native = async {
            let link = native
                .local
                .connect(native.remote, native.key, Role::Host)
                .await
                .ok()?;
            pending_link = Some(link.clone());
            let Ok((peer, mut pipes)) = host
                .media
                .native_desktop(link, settings, offer, shell)
                .await
            else {
                diagnostics.fail_if_empty("native_startup_failed", "host media could not start");
                return None;
            };
            // The control marker arrives after a decodable native frame. A
            // controller that falls back never sends it, so input binds once.
            loop {
                let Some(commit) = pipes.control.recv().await else {
                    diagnostics.fail_if_empty(
                        "host_activation_closed",
                        "control stream closed while awaiting native activation",
                    );
                    return None;
                };
                if commit == NATIVE_ACTIVATE {
                    return Some((peer, pipes));
                }
                if !peer.accept_native_codec_fallback(&commit) {
                    diagnostics.fail_if_empty(
                        "host_activation_closed",
                        "unexpected record while awaiting native activation",
                    );
                    return None;
                }
            }
        };
        let fallback = async {
            if let Some((_, pipes)) = &rtc
                && pipes.control.wait_open().await
            {
                return;
            }
            std::future::pending::<()>().await;
        };
        let selected = tokio::time::timeout(Duration::from_secs(14), async {
            tokio::pin!(fallback);
            tokio::select! {
                biased;
                selected = native => {
                    if selected.is_some() || rtc.is_none() { return selected; }
                    fallback.await;
                }
                _ = &mut fallback => {}
            }
            None
        })
        .await;
        if matches!(selected, Ok(Some(_))) {
            // The native path owns the session. Closing the unused Peer also
            // releases its libwebrtc TURN allocations.
            drop(rtc);
            return selected.ok().flatten();
        }
        if let Some(link) = pending_link {
            link.close().await;
        }
        if selected.is_err() {
            diagnostics.fail_if_empty(
                "host_activation_timeout",
                "no engine committed before the host deadline",
            );
            return None;
        }
        let rtc = rtc?;
        diagnostics.fail_if_empty(
            "host_webrtc_fallback",
            "controller opened the WebRTC control stream",
        );
        if !rtc.1.control.is_open() {
            return None;
        }
        rtc.0.set_video_visible(true);
        Some(rtc)
    }
}

struct DesktopSession {
    owner: Arc<DesktopHost>,
    id: u64,
    peer: HostPeer,
    channel: ControlPipe,
    pointer: Option<ControlPipe>,
    collaboration: Option<ControlPipe>,
    capabilities: Capabilities,
    files_stop: watch::Sender<bool>,
    file_task: Option<tokio::task::JoinHandle<()>>,
    shell_task: Option<tokio::task::JoinHandle<()>>,
    input: Option<NativeInput>,
    target: CaptureTarget,
    can_switch_displays: bool,
    dimension_limit: u32,
    directory: bool,
    revoked: watch::Receiver<u64>,
    shutdown: watch::Receiver<bool>,
    closed: Option<watch::Receiver<bool>>,
    _slot: OwnedSemaphorePermit,
}

enum SessionMessage {
    Collaboration(crate::collaboration::Event),
    Control(bool, Option<Vec<u8>>),
}

async fn run(session: DesktopSession) {
    let DesktopSession {
        owner,
        id,
        peer,
        mut channel,
        mut pointer,
        collaboration,
        capabilities,
        files_stop,
        file_task,
        shell_task,
        input,
        target,
        can_switch_displays,
        dimension_limit,
        directory,
        mut revoked,
        mut shutdown,
        mut closed,
        _slot,
    } = session;
    let peer = Arc::new(peer);
    let mut collaboration = Collaboration::new(
        collaboration,
        capabilities,
        SessionAlive::new(revoked.clone(), shutdown.clone(), closed.clone()),
    );
    let mut cursor = peer.cursor.as_deref().cloned();
    let mut desktop = RemoteDesktop::new(target, input, can_switch_displays, dimension_limit);
    desktop.state.cursor_kind = cursor.as_ref().map(|c| *c.borrow() as u32);
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut contact = ControlContact::new(Instant::now());
    let mut pointer_order = nexdesk_session::pointer::PointerReceiver::default();
    let mut last_sent = None;
    let native = peer.native_link();
    let mut software_fallback = false;
    let fixture = owner.fixture_interruption();
    tokio::pin!(fixture);
    let (reason, resumable, cause) = loop {
        tokio::select! {
            biased;
            _ = shutdown.changed() => break (EndReason::Revoked, false, "agent shutdown"),
            _ = revoked.changed() => break (EndReason::Revoked, false, "permission revoked"),
            _ = receiver_closed(&mut closed), if closed.is_some() => break (EndReason::Revoked, false, "host listener closed"),
            _ = &mut fixture => break (EndReason::Closed, true, "test interruption"),
            _ = tick.tick() => {
                let now = Instant::now();
                let link = peer.connection_state();
                if let Some(native) = native && !software_fallback && peer.status().mf_software_fallback {
                    software_fallback = true;
                    native.diagnostics.fail_if_empty("mf_software_fallback", "host reported Media Foundation encoder fallback");
                }
                if channel.is_closed() {
                    break (EndReason::Closed, true, "host control stream closed");
                }
                if matches!(link, PeerConnectionState::Failed | PeerConnectionState::Closed) {
                    break (EndReason::Closed, true, "host media connection failed");
                }
                if contact.expired(now) { break (EndReason::Closed, contact.last.is_some(), "controller heartbeat expired"); }
                if contact.interrupted(now, link) { desktop.suspend_input(); }
                collaboration.tick(&peer, &mut desktop);
                match desktop.update(&peer, collaboration.display_busy()) {
                    Ok(Some(choice)) => collaboration.select(choice, "display_changed", &peer, &mut desktop),
                    Ok(None) => {}
                    Err(()) => break (EndReason::CaptureUnavailable, false, "desktop capture unavailable"),
                }
                if last_sent.as_ref() != Some(&desktop.state)
                    && channel.send(&ControlMessage::State(desktop.state.clone()).pack())
                {
                    last_sent = Some(desktop.state.clone());
                }
            }
            changed = async { cursor.as_mut()?.changed().await.ok() }, if cursor.is_some() => {
                if changed.is_none() { cursor = None; }
                desktop.state.cursor_kind = cursor.as_mut().map(|c| *c.borrow_and_update() as u32);
                if channel.is_open() && last_sent.as_ref() != Some(&desktop.state)
                    && channel.send(&ControlMessage::State(desktop.state.clone()).pack()) {
                    last_sent = Some(desktop.state.clone());
                }
            }
            message = async {
                let input = async {
                    tokio::select! {
                        biased;
                        packet = channel.recv() => SessionMessage::Control(false, packet),
                        packet = async { pointer.as_mut()?.recv().await }, if pointer.is_some() => SessionMessage::Control(true, packet),
                    }
                };
                tokio::select! {
                    event = collaboration.next() => SessionMessage::Collaboration(event),
                    packet = input => packet,
                }
            } => {
                if revoked.has_changed().unwrap_or(true)
                    || shutdown.has_changed().unwrap_or(true)
                    || closed.as_ref().is_some_and(|closed| closed.has_changed().unwrap_or(true)) {
                    break (EndReason::Revoked, false, "permission revoked during session message");
                }
                let (motion, packet) = match message {
                    SessionMessage::Collaboration(event) => {
                        collaboration.handle(event, &peer, &mut desktop);
                        continue;
                    }
                    SessionMessage::Control(motion, Some(packet)) => (motion, packet),
                    SessionMessage::Control(true, None) => { pointer = None; continue; }
                    SessionMessage::Control(false, None) => break (EndReason::Closed, true, "host control stream reached EOF"),
                };
                if !motion && peer.accept_native_codec_fallback(&packet) { continue; }
                let Some(ControlMessage::Action(action)) = ControlMessage::unpack(&packet) else {
                    if motion { continue; }
                    break (EndReason::Protocol, false, "invalid control message");
                };
                let action = if motion {
                    let Some(action) = pointer_order.motion(action) else { continue };
                    action
                } else { action };
                if action.kind() == ActionKind::Close { break (EndReason::Closed, false, "controller requested close"); }
                let now = Instant::now();
                let link = peer.connection_state();
                if contact.expired(now) { break (EndReason::Closed, contact.last.is_some(), "controller heartbeat expired"); }
                if contact.interrupted(now, link) { desktop.suspend_input(); }
                if desktop.input_suspended {
                    // The new generation rejects input already buffered by SCTP. A
                    // heartbeat is enough to resume even for older viewer versions.
                    if action.kind() != ActionKind::Heartbeat || link != PeerConnectionState::Connected {
                        continue;
                    }
                    desktop.input_suspended = false;
                }
                if motion {
                    if contact.last.is_none() || link != PeerConnectionState::Connected { continue; }
                } else {
                    contact.last = Some(now);
                }
                let waiting = if motion { None } else { pointer_order.after_ordered(&action) };
                if action.kind() == ActionKind::Select {
                    if let Some(choice) = desktop.selection(&action) {
                        collaboration.select(choice, "", &peer, &mut desktop);
                    }
                } else {
                    desktop.action(&peer, action);
                }
                if let Some(movement) = waiting { desktop.action(&peer, movement); }
            }
        }
    };
    if let Some(native) = native {
        native.diagnostics.note(
            "host_end",
            format!("{reason:?}; {cause}; resumable={resumable}; mf_software_fallback={software_fallback}"),
        );
    }
    desktop.release();
    collaboration.cancel();
    let _ = files_stop.send(true);
    if let Some(file_task) = file_task {
        file_task.abort();
    }
    if !resumable && channel.send(&ControlMessage::End(reason as i32).pack()) {
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    if let Some(native) = native {
        native.close().await;
    }
    if let Some(shell_task) = shell_task {
        let _ = tokio::time::timeout(Duration::from_secs(2), shell_task).await;
    }
    collaboration.restore().await;
    peer.stop_capture();
    owner.end(id, resumable, directory);
}

struct ControlContact {
    start: Instant,
    last: Option<Instant>,
}

impl ControlContact {
    fn new(start: Instant) -> Self {
        Self { start, last: None }
    }

    fn expired(&self, now: Instant) -> bool {
        match self.last {
            Some(last) => now.duration_since(last) >= RECOVERY_GRACE,
            None => now.duration_since(self.start) >= CONNECT_TIME,
        }
    }

    fn interrupted(&self, now: Instant, link: PeerConnectionState) -> bool {
        link == PeerConnectionState::Disconnected
            || self
                .last
                .is_some_and(|last| now.duration_since(last) >= INPUT_SILENCE)
    }
}

async fn receiver_closed(closed: &mut Option<watch::Receiver<bool>>) {
    if let Some(closed) = closed {
        let _ = closed.wait_for(|value| *value).await;
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Choice {
    display: Display,
    source_id: u64,
    platform_id: i64,
}

impl Choice {
    pub(crate) fn target(&self) -> CaptureTarget {
        CaptureTarget::Source {
            kind: CaptureKind::Screen,
            id: self.source_id,
        }
    }
}

pub(crate) struct RemoteDesktop {
    target: CaptureTarget,
    can_switch_displays: bool,
    dimension_limit: u32,
    choices: Vec<Choice>,
    enumeration: tokio::task::JoinSet<Result<Vec<Choice>, nexdesk_media::MediaError>>,
    selected_since: Instant,
    next_refresh: Instant,
    state: DesktopState,
    input: Option<InputLease<NativeInput>>,
    input_suspended: bool,
    changing_display: bool,
    region: Option<Region>,
}

impl RemoteDesktop {
    fn new(
        target: CaptureTarget,
        input: Option<NativeInput>,
        can_switch_displays: bool,
        dimension_limit: u32,
    ) -> Self {
        let now = Instant::now();
        Self {
            target,
            can_switch_displays,
            dimension_limit,
            choices: Vec::new(),
            enumeration: tokio::task::JoinSet::new(),
            selected_since: now,
            next_refresh: now,
            state: DesktopState {
                generation: 1,
                os: std::env::consts::OS.into(),
                app_version: option_env!("NEXDESK_VERSION")
                    .unwrap_or(env!("CARGO_PKG_VERSION"))
                    .into(),
                ..DesktopState::default()
            },
            input: input.map(InputLease::new),
            input_suspended: false,
            changing_display: false,
            region: None,
        }
    }

    fn update(&mut self, peer: &HostPeer, display_busy: bool) -> Result<Option<Choice>, ()> {
        if self.changing_display {
            return Ok(None);
        }
        if !display_busy && is_screen(self.target) {
            if let Some(Ok(Ok(choices))) = self.enumeration.try_join_next()
                && let Some(target) = self.refresh_displays(choices)?
            {
                return Ok(Some(target));
            }
            if self.enumeration.is_empty() && Instant::now() >= self.next_refresh {
                self.next_refresh = Instant::now() + Duration::from_secs(2);
                self.enumeration.spawn_blocking(display_choices);
            }
        }
        let status = peer.status();
        self.state.capture_zero_copy = status.zero_copy;
        self.state.h264_profile_idc = status.h264_profile_idc;
        self.state.hardware_encoding = if status.mf_software_fallback || status.mf_native_software {
            Some(false)
        } else {
            (status.hardware_encoded > 0).then_some(true)
        };
        peer.refresh_quality(status);
        if status.unavailable {
            return Err(());
        }
        if status.submitted == 0 {
            if status.paused {
                self.selected_since = Instant::now();
            } else if self.selected_since.elapsed() > CONNECT_TIME {
                return Err(());
            }
        }
        if let Some(capture) = status.region {
            self.apply_region(capture);
        }
        Ok(None)
    }

    fn refresh_displays(&mut self, mut choices: Vec<Choice>) -> Result<Option<Choice>, ()> {
        let CaptureTarget::Source { id, .. } = self.target else {
            return Err(());
        };
        let selected = choices
            .iter()
            .find(|choice| {
                if self.state.selected.is_empty() {
                    choice.source_id == id
                } else {
                    choice.display.id == self.state.selected
                }
            })
            .ok_or(())?;
        self.state.selected.clone_from(&selected.display.id);
        let next = (selected.source_id != id).then(|| selected.clone());
        if !self.can_switch_displays {
            choices.retain(|choice| choice.display.id == self.state.selected);
        }
        self.state.displays = choices
            .iter()
            .map(|choice| choice.display.clone())
            .collect();
        self.choices = choices;
        Ok(next)
    }

    pub(crate) fn end_mode_change(&mut self, selected: Option<(Choice, &str)>, success: bool) {
        self.changing_display = false;
        if let Some((choice, notice)) = selected {
            if success {
                self.target = choice.target();
                self.state.selected = choice.display.id;
                self.state.notice = notice.into();
            } else {
                self.state.notice = "capture_unavailable".into();
                self.next_refresh = Instant::now();
            }
        }
    }

    fn selection(&self, action: &Action) -> Option<Choice> {
        if !self.can_switch_displays
            || action.generation != self.state.generation
            || action.display == self.state.selected
        {
            return None;
        }
        self.choices
            .iter()
            .find(|choice| choice.display.id == action.display)
            .cloned()
    }

    pub(crate) fn lookup_monitor(&self, display: String) -> Option<MonitorLookup> {
        let choice = self
            .choices
            .iter()
            .find(|choice| choice.display.id == self.state.selected)?;
        Some(MonitorLookup {
            source: choice.source_id,
            platform: choice.platform_id,
            selected: self.state.selected == display,
            display,
        })
    }

    pub(crate) fn refresh_source(&self) -> RefreshSource {
        RefreshSource {
            display: self.lookup_monitor(self.state.selected.clone()),
            capture: self.target,
        }
    }

    pub(crate) fn take_text_input(&mut self, generation: u64) -> Option<InputLease<NativeInput>> {
        if !self.state.can_input || generation != self.state.generation {
            return None;
        }
        self.release();
        self.input.take()
    }

    pub(crate) fn return_text_input(&mut self, input: InputLease<NativeInput>) {
        self.input = Some(input);
    }

    pub(crate) fn begin_mode_change(&mut self) {
        self.changing_display = true;
        self.release();
        self.state.generation += 1;
        self.state.can_input = false;
        self.state.width = 0;
        self.state.height = 0;
        self.region = None;
        self.selected_since = Instant::now();
    }

    pub(crate) fn target(&self) -> CaptureTarget {
        self.target
    }

    pub(crate) fn has_picture(&self) -> bool {
        self.state.width > 0
    }

    fn apply_region(&mut self, capture: CaptureRegion) {
        let bounds = Region {
            left: capture.left,
            top: capture.top,
            width: capture.width,
            height: capture.height,
        };
        let choice = self
            .choices
            .iter()
            .find(|choice| choice.display.id == self.state.selected);
        let region =
            choice.and_then(|choice| screen_region(choice.source_id, choice.platform_id, bounds));
        self.update_input_region(capture, region);
    }

    fn update_input_region(&mut self, capture: CaptureRegion, region: Option<Region>) {
        // Both hardware and software frames now cover the same source rectangle.
        if self.region != region && self.region.is_some() {
            self.release();
            self.state.generation += 1;
        }
        self.region = region;
        self.state.width = capture.width.saturating_add(1).min(self.dimension_limit) & !1;
        self.state.height = capture.height.saturating_add(1).min(self.dimension_limit) & !1;
        self.state.can_input = !self.input_suspended
            && region.is_some()
            && self.input.is_some()
            && self.selected_since.elapsed() >= Duration::from_millis(300);
    }

    fn suspend_input(&mut self) {
        if !self.input_suspended {
            self.release();
            self.state.generation += 1;
            self.state.can_input = false;
            self.input_suspended = true;
        }
    }

    fn release(&mut self) {
        if let Some(input) = &mut self.input {
            input.release();
        }
    }

    fn action(&mut self, peer: &HostPeer, action: Action) {
        if action.kind() == ActionKind::Release {
            self.release();
            return;
        }
        if action.kind() == ActionKind::Heartbeat {
            if let Some(visible) = action.video_visible {
                peer.set_video_visible(visible);
            }
            return;
        }
        if action.generation != self.state.generation {
            return;
        }
        if self.input_suspended || !self.state.can_input {
            return;
        }
        let (Some(input), Some(region)) = (&mut self.input, self.region) else {
            return;
        };
        if matches!(
            action.kind(),
            ActionKind::Move | ActionKind::Button | ActionKind::Wheel | ActionKind::Key
        ) {
            peer.note_interaction();
        }
        if let Err(InputError::Rejected | InputError::Unavailable) =
            apply_action(input, region, action)
        {
            input.release();
            self.input = None;
            self.state.can_input = false;
            self.state.notice = "input_unavailable".into();
        }
    }
}

pub(crate) struct MonitorLookup {
    source: u64,
    platform: i64,
    selected: bool,
    display: String,
}

impl MonitorLookup {
    pub(crate) fn locate(self) -> Option<Monitor> {
        let monitor = Monitor::locate(self.source, self.platform)?;
        (self.selected || monitor.key() == self.display).then_some(monitor)
    }
}

pub(crate) struct RefreshSource {
    display: Option<MonitorLookup>,
    capture: CaptureTarget,
}

impl RefreshSource {
    pub(crate) fn refresh_rate(self) -> Option<u16> {
        // Initial quality negotiation can precede the first display inventory.
        let monitor = match self.display {
            Some(display) => display.locate(),
            None => monitor_for_capture(self.capture),
        }?;
        let millihertz = monitor.current().ok()?.refresh_millihz;
        u16::try_from((millihertz + 500) / 1000)
            .ok()
            .filter(|fps| *fps >= 10)
    }
}

fn apply_action<T: nexdesk_platform::Injector>(
    input: &mut InputLease<T>,
    region: Region,
    action: Action,
) -> Result<(), InputError> {
    match action.kind() {
        ActionKind::Move | ActionKind::Button => {
            let (x, y) = region.point(action.x as u16, action.y as u16);
            input.send(Input::Move { x, y })?;
            if action.kind() == ActionKind::Button {
                input.send(Input::Button {
                    button: action.code as u8,
                    down: action.down,
                })?;
            }
        }
        ActionKind::Key => input.send(Input::Key {
            usage: action.code,
            down: action.down,
        })?,
        ActionKind::Wheel => {
            if let Some(xy) = action.pointer.and_then(|p| p.wheel_position) {
                let (x, y) = region.point((xy >> 16) as u16, xy as u16);
                input.send(Input::Move { x, y })?;
            }
            input.send(Input::Wheel {
                horizontal: action.x,
                vertical: action.y,
            })?;
        }
        _ => {}
    }
    Ok(())
}

fn is_screen(target: CaptureTarget) -> bool {
    matches!(
        target,
        CaptureTarget::Source {
            kind: CaptureKind::Screen,
            ..
        }
    )
}

fn monitor_for_capture(target: CaptureTarget) -> Option<Monitor> {
    let CaptureTarget::Source {
        kind: CaptureKind::Screen,
        id,
    } = target
    else {
        return None;
    };
    #[cfg(target_os = "windows")]
    {
        Monitor::locate(id, -1)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let source = capture_sources(CaptureKind::Screen)
            .ok()?
            .into_iter()
            .find(|source| source.id == id)?;
        Monitor::locate(source.id, source.display_id)
    }
}

fn display_choices() -> Result<Vec<Choice>, nexdesk_media::MediaError> {
    Ok(capture_sources(CaptureKind::Screen)?
        .into_iter()
        .take(32)
        .enumerate()
        .map(|(index, source)| {
            let platform_id = source.display_id;
            let id = if let Some(monitor) = Monitor::locate(source.id, platform_id) {
                monitor.key().to_owned()
            } else if platform_id > 0 {
                format!("display-{platform_id}")
            } else {
                format!("screen-{}", source.id)
            };
            let label = if source.title.is_empty() {
                format!("Display {}", index + 1)
            } else {
                source.title.chars().take(25).collect()
            };
            Choice {
                display: Display { id, label },
                source_id: source.id,
                platform_id,
            }
        })
        .collect())
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn initial_quality_reads_screen_refresh_before_display_inventory() {
        let Some((source, mode)) = capture_sources(CaptureKind::Screen)
            .ok()
            .into_iter()
            .flatten()
            .find_map(|source| {
                let mode = Monitor::locate(source.id, source.display_id)?
                    .current()
                    .ok()?;
                Some((source, mode))
            })
        else {
            // Headless Windows runners have no display mode to query.
            return;
        };
        let desktop = RemoteDesktop::new(
            CaptureTarget::Source {
                kind: CaptureKind::Screen,
                id: source.id,
            },
            None,
            false,
            4096,
        );
        assert!(desktop.state.selected.is_empty() && desktop.choices.is_empty());
        assert_eq!(
            desktop.refresh_source().refresh_rate(),
            u16::try_from((mode.refresh_millihz + 500) / 1000).ok()
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn full_resolution_video_keeps_authorized_input_and_view_only_separate() {
        let capture = CaptureRegion {
            left: -1920,
            top: 0,
            width: 1920,
            height: 1080,
        };
        let region = Region {
            left: -1920,
            top: 0,
            width: 1920,
            height: 1080,
        };
        for (input, allowed) in [(Some(NativeInput::open().unwrap()), true), (None, false)] {
            let mut session = RemoteDesktop::new(CaptureTarget::Pattern, input, false, 4096);
            session.selected_since = Instant::now() - Duration::from_secs(1);
            session.update_input_region(capture, Some(region));
            assert_eq!(session.state.can_input, allowed);
            assert_eq!((session.state.width, session.state.height), (1920, 1080));
            session.update_input_region(capture, None);
            assert!(!session.state.can_input);
        }
    }

    #[test]
    fn releases_input_before_the_authenticated_session_expires() {
        let start = Instant::now();
        let mut contact = ControlContact::new(start);
        assert!(contact.expired(start + CONNECT_TIME));
        contact.last = Some(start);
        assert!(!contact.interrupted(
            start + Duration::from_secs(2),
            PeerConnectionState::Connected
        ));
        assert!(contact.interrupted(start, PeerConnectionState::Disconnected));
        assert!(contact.interrupted(start + INPUT_SILENCE, PeerConnectionState::Connected));
        assert!(!contact.expired(start + Duration::from_secs(6)));
        assert!(contact.expired(start + RECOVERY_GRACE));

        let mut desktop = RemoteDesktop::new(CaptureTarget::Pattern, None, false, 4096);
        desktop.state.can_input = true;
        let generation = desktop.state.generation;
        desktop.suspend_input();
        desktop.suspend_input();
        assert!(!desktop.state.can_input);
        assert_eq!(desktop.state.generation, generation + 1);
    }
}
