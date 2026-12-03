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
    CaptureKind, CaptureRegion, CaptureTarget, ControlPipe, DesktopMediaSettings, HostPeer,
    PeerConnectionState, capture_sources,
};
use nexdesk_platform::{
    AudioCapture, DisplayMode, Input, InputError, InputLease, Monitor, NativeInput, Region,
    screen_region,
};
use nexdesk_session::{
    DesktopAnswer, DesktopOffer,
    collaboration::Capabilities,
    control::{
        Action, ActionKind, ControlMessage, DesktopState, Display, EndReason, Grant, INPUT_SILENCE,
        LEGACY_DESKTOP_DIMENSION, MAX_DESKTOP_DIMENSION, RECOVERY_GRACE,
    },
    ice_options,
    pairing::{LoginConfirmation, ProtectedAnswer, ProtectedOffer},
};
use tokio::sync::{OwnedSemaphorePermit, watch};
use zeroize::Zeroizing;

use crate::{
    collaboration::Collaboration,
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
    let media_settings = DesktopMediaSettings {
        capture: target,
        extended,
        audio: access.capabilities.includes(Capabilities::AUDIO),
        encoding: desktop.encoding(),
    };
    let shell = access.capabilities.includes(Capabilities::SHELL);
    let negotiate = async {
        if let Some(session) = &directory {
            host.media
                .answer_routed(
                    &offer.sdp,
                    media_settings,
                    ice_options(session.ice.clone()),
                    shell,
                )
                .await
        } else {
            host.media.answer_desktop(&offer.sdp, media_settings).await
        }
    };
    let (peer, sdp, pipes) = tokio::select! {
        biased;
        _ = revoked.changed() => return Err(StatusCode::FORBIDDEN),
        _ = shutdown.changed() => return Err(StatusCode::SERVICE_UNAVAILABLE),
        _ = closed.wait_for(|value| *value) => return Err(StatusCode::FORBIDDEN),
        result = tokio::time::timeout(Duration::from_secs(8), negotiate) => result
            .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?.map_err(|_| StatusCode::BAD_REQUEST)?,
    };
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
    let (files_stop, file_ended) = watch::channel(false);
    let shell_task = pipes
        .shell
        .map(|pipe| tokio::spawn(crate::shell::serve(pipe, file_ended.clone())));
    let file_task = pipes
        .files
        .map(|pipe| tokio::spawn(service.run(pipe, file_ended)));
    tokio::spawn(run(DesktopSession {
        owner: desktop,
        id,
        peer,
        channel: pipes.control,
        pointer: pipes.pointer,
        collaboration: pipes
            .collaboration
            .map(|pipe| Collaboration::new(pipe, capabilities)),
        files_stop,
        file_task,
        shell_task,
        input,
        target,
        can_switch_displays: !host.fixed_display && grant == Grant::Control,
        dimension_limit,
        directory: remote.is_some(),
        revoked,
        shutdown,
        // Once the ICE/DTLS session exists, a directory reconnect is independent of it.
        // The LAN listener and explicit revocations still own their session lifetimes.
        closed: remote.is_none().then_some(closed),
        _slot: slot,
    }));
    Ok(ProtectedAnswer { answer })
}

struct DesktopSession {
    owner: Arc<DesktopHost>,
    id: u64,
    peer: HostPeer,
    channel: ControlPipe,
    pointer: Option<ControlPipe>,
    collaboration: Option<Collaboration>,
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

async fn run(session: DesktopSession) {
    let DesktopSession {
        owner,
        id,
        peer,
        mut channel,
        mut pointer,
        mut collaboration,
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
    let mut cursor = peer.cursor.as_deref().cloned();
    let mut desktop = RemoteDesktop::new(target, input, can_switch_displays, dimension_limit);
    desktop.state.cursor_kind = cursor.as_ref().map(|c| *c.borrow() as u32);
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut contact = ControlContact::new(Instant::now());
    let mut pointer_order = nexdesk_session::pointer::PointerReceiver::default();
    let mut last_sent = None;
    let fixture = owner.fixture_interruption();
    tokio::pin!(fixture);
    let (reason, resumable) = loop {
        tokio::select! {
            biased;
            _ = shutdown.changed() => break (EndReason::Revoked, false),
            _ = revoked.changed() => break (EndReason::Revoked, false),
            _ = receiver_closed(&mut closed), if closed.is_some() => break (EndReason::Revoked, false),
            _ = &mut fixture => break (EndReason::Closed, true),
            _ = tick.tick() => {
                let now = Instant::now();
                let link = peer.connection_state();
                if channel.is_closed() || matches!(link, PeerConnectionState::Failed | PeerConnectionState::Closed) {
                    break (EndReason::Closed, true);
                }
                if contact.expired(now) { break (EndReason::Closed, contact.last.is_some()); }
                if contact.interrupted(now, link) { desktop.suspend_input(); }
                if let Some(collaboration) = &mut collaboration { collaboration.tick(&peer, &mut desktop).await; }
                let result = desktop.update(&peer);
                if result.is_err() { break (EndReason::CaptureUnavailable, false); }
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
            message = Collaboration::recv(&mut collaboration), if collaboration.is_some() => {
                if revoked.has_changed().unwrap_or(true)
                    || shutdown.has_changed().unwrap_or(true)
                    || closed.as_ref().is_some_and(|closed| closed.has_changed().unwrap_or(true)) {
                    break (EndReason::Revoked, false);
                }
                if let Some((id, request)) = message {
                    let keep = if let Some(collaboration) = &mut collaboration {
                        collaboration.respond(id, request, &peer, &mut desktop).await
                    } else { false };
                    if !keep { collaboration = None; }
                } else {
                    collaboration = None;
                }
            }
            (motion, packet) = async {
                tokio::select! {
                    biased;
                    packet = channel.recv() => (false, packet),
                    packet = async { pointer.as_mut()?.recv().await }, if pointer.is_some() => (true, packet),
                }
            } => {
                let Some(packet) = packet else {
                    if motion { pointer = None; continue; }
                    break (EndReason::Closed, true);
                };
                if revoked.has_changed().unwrap_or(true)
                    || shutdown.has_changed().unwrap_or(true)
                    || closed.as_ref().is_some_and(|closed| closed.has_changed().unwrap_or(true)) {
                    break (EndReason::Revoked, false);
                }
                let Some(ControlMessage::Action(action)) = ControlMessage::unpack(&packet) else {
                    if motion { continue; }
                    break (EndReason::Protocol, false);
                };
                let action = if motion {
                    let Some(action) = pointer_order.motion(action) else { continue };
                    action
                } else { action };
                if action.kind() == ActionKind::Close { break (EndReason::Closed, false); }
                let now = Instant::now();
                let link = peer.connection_state();
                if contact.expired(now) { break (EndReason::Closed, contact.last.is_some()); }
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
                if action.kind() == ActionKind::Select
                    && desktop.can_switch_displays
                    && action.generation == desktop.state.generation
                    && desktop.state.selected != action.display
                    && desktop.choices.iter().any(|choice| choice.display.id == action.display)
                    && let Some(collaboration) = &mut collaboration
                {
                    collaboration.restore_display().await;
                }
                let waiting = if motion { None } else { pointer_order.after_ordered(&action) };
                desktop.action(&peer, action);
                if let Some(movement) = waiting { desktop.action(&peer, movement); }
            }
        }
    };
    desktop.release();
    let _ = files_stop.send(true);
    if let Some(file_task) = file_task {
        file_task.abort();
    }
    if let Some(shell_task) = shell_task {
        let _ = tokio::time::timeout(Duration::from_secs(2), shell_task).await;
    }
    if let Some(mut collaboration) = collaboration {
        collaboration.restore_display().await;
    }
    peer.stop_capture();
    if !resumable && channel.send(&ControlMessage::End(reason as i32).pack()) {
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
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
struct Choice {
    display: Display,
    source_id: u64,
    platform_id: i64,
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
            region: None,
        }
    }

    fn update(&mut self, peer: &HostPeer) -> Result<(), ()> {
        if is_screen(self.target) {
            if let Some(Ok(Ok(choices))) = self.enumeration.try_join_next() {
                self.refresh_displays(peer, choices)?;
            }
            if self.enumeration.is_empty() && Instant::now() >= self.next_refresh {
                self.next_refresh = Instant::now() + Duration::from_secs(2);
                self.enumeration.spawn_blocking(display_choices);
            }
        }
        let status = peer.status();
        self.state.capture_zero_copy = status.zero_copy;
        self.state.h264_profile_idc = status.h264_profile_idc;
        self.state.hardware_encoding = if status.mf_software_fallback {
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
        Ok(())
    }

    fn refresh_displays(&mut self, peer: &HostPeer, mut choices: Vec<Choice>) -> Result<(), ()> {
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
        if selected.source_id != id {
            self.select(peer, selected, "display_changed");
            if self.state.notice == "capture_unavailable" {
                return Err(());
            }
        }
        if !self.can_switch_displays {
            choices.retain(|choice| choice.display.id == self.state.selected);
        }
        self.state.displays = choices
            .iter()
            .map(|choice| choice.display.clone())
            .collect();
        self.choices = choices;
        Ok(())
    }

    fn select(&mut self, peer: &HostPeer, choice: &Choice, notice: &str) {
        self.release();
        let target = CaptureTarget::Source {
            kind: CaptureKind::Screen,
            id: choice.source_id,
        };
        if peer.switch_source(target).is_err() {
            self.state.notice = "capture_unavailable".into();
            return;
        }
        self.target = target;
        self.selected_since = Instant::now();
        self.region = None;
        self.state.generation += 1;
        self.state.width = 0;
        self.state.height = 0;
        self.state.can_input = false;
        self.state.selected.clone_from(&choice.display.id);
        self.state.notice = notice.into();
    }

    pub(crate) async fn monitor(&mut self, display: String) -> Option<Monitor> {
        let choice = self
            .choices
            .iter()
            .find(|choice| choice.display.id == self.state.selected)?;
        let (source, platform, selected) = (
            choice.source_id,
            choice.platform_id,
            self.state.selected == display,
        );
        tokio::task::spawn_blocking(move || {
            let monitor = Monitor::locate(source, platform)?;
            (monitor.key() == display || selected).then_some(monitor)
        })
        .await
        .ok()
        .flatten()
    }

    pub(crate) async fn refresh_rate(&mut self) -> Option<u16> {
        let monitor = self.monitor(self.state.selected.clone()).await?;
        tokio::task::spawn_blocking(move || {
            let millihertz = monitor.current().ok()?.refresh_millihz;
            u16::try_from((millihertz + 500) / 1000)
                .ok()
                .filter(|fps| *fps >= 10)
        })
        .await
        .ok()
        .flatten()
    }

    pub(crate) async fn text(&mut self, generation: u64, text: String) -> Result<(), InputError> {
        if !self.state.can_input || generation != self.state.generation {
            return Err(InputError::Unavailable);
        }
        let mut input = self.input.take().ok_or(InputError::Unavailable)?;
        let (input, result) = tokio::task::spawn_blocking(move || {
            let result = input.insert_text(&text);
            (input, result)
        })
        .await
        .map_err(|_| InputError::Unavailable)?;
        self.input = Some(input);
        result
    }

    pub(crate) fn begin_mode_change(&mut self) {
        self.release();
        self.state.generation += 1;
        self.state.can_input = false;
        self.state.width = 0;
        self.state.height = 0;
        self.region = None;
        self.selected_since = Instant::now();
    }

    pub(crate) fn refresh_capture(&mut self, peer: &HostPeer) {
        let _ = peer.switch_source(self.target);
    }

    pub(crate) fn mode_visible(&self, peer: &HostPeer, mode: DisplayMode) -> bool {
        self.state.width > 0
            && peer.status().source_size().is_some_and(|source| {
                source.width.abs_diff(mode.width) <= 1 && source.height.abs_diff(mode.height) <= 1
            })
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
        if action.kind() == ActionKind::Select {
            if self.can_switch_displays
                && action.display != self.state.selected
                && let Some(choice) = self
                    .choices
                    .iter()
                    .find(|choice| choice.display.id == action.display)
                    .cloned()
            {
                self.select(peer, &choice, "");
            }
            return;
        }
        if !self.state.can_input {
            return;
        }
        let (Some(input), Some(region)) = (&mut self.input, self.region) else {
            return;
        };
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
    let source = capture_sources(CaptureKind::Screen)
        .ok()?
        .into_iter()
        .find(|source| source.id == id)?;
    Monitor::locate(source.id, source.display_id)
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
