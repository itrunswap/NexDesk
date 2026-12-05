#![forbid(unsafe_code)]

mod metrics;
mod store;

use std::{
    collections::{HashMap, VecDeque},
    env, io,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    body::Body,
    extract::{
        ConnectInfo, DefaultBodyLimit, Path as PathParam, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode, Uri, header},
    middleware::from_fn_with_state,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use futures_util::{SinkExt, StreamExt};
use nexdesk_core::{DeviceId, PAIRING_HEADER, SCOPED_PAIRING_VERSION};
use nexdesk_directory::{
    BODY_LIMIT, DevicePresence, FromHost, IceConfiguration, IceServer, OpenRequest,
    PROTOCOL_VERSION, PairStep, RoutedRequest, SOCKET_LIMIT, ServerOrigin, SessionRoute, ToHost,
    registration_message, token_bytes, valid_ice_url,
};
use ring::{
    digest, hmac,
    rand::{SecureRandom, SystemRandom},
    signature,
};
use serde_json::{Value, json};
use tokio::{
    fs,
    io::AsyncReadExt,
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
};
use tokio_util::io::ReaderStream;

use store::{Enrollment, Registry};

const MAX_ONLINE: usize = 1024;
const MAX_ROUTES: usize = 512;
const MAX_DEVICE_ROUTES: usize = 8;
const MAX_SOURCE_ROUTES: usize = 4;
const MAX_SOURCE_DEVICE_ROUTES: usize = 2;
const MAX_SOURCE_REGISTRATIONS: usize = 4;
const MAX_LOOKUPS: usize = 512;
const MAX_SOURCE_LOOKUPS: usize = 24;
const MAX_SOURCE_DEVICE_LOOKUPS: usize = 6;
const ROUTE_START_LIFE: Duration = Duration::from_secs(12);
const ROUTE_LIFE: Duration = Duration::from_secs(90);
const WINDOW: Duration = Duration::from_secs(30);
const HEARTBEAT: Duration = Duration::from_secs(10);

struct Service {
    origin: ServerOrigin,
    registry: Arc<Registry>,
    enrollment: Option<[u8; 32]>,
    proxy: Option<IpAddr>,
    web: PathBuf,
    ice: IcePolicy,
    live: Mutex<Live>,
    serial: AtomicU64,
    pairing_slots: Arc<Semaphore>,
    metrics: metrics::Metrics,
}

#[derive(Default)]
struct Live {
    devices: HashMap<DeviceId, Device>,
    routes: HashMap<String, Route>,
    open_attempts: VecDeque<(IpAddr, Instant)>,
    opens: VecDeque<(IpAddr, DeviceId, Instant)>,
    presence_queries: VecDeque<(IpAddr, DeviceId, Instant)>,
    registrations: HashMap<IpAddr, usize>,
}

struct Device {
    lease: u64,
    send: mpsc::Sender<Dispatch>,
    scoped: bool,
}

struct Route {
    device: DeviceId,
    lease: u64,
    source: IpAddr,
    expires: Instant,
    state: RouteState,
    scoped: bool,
    host_ice: IceConfiguration,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum RouteState {
    New,
    Starting,
    AwaitingProof,
    Authenticating,
    Ready,
}

struct RouteTransition<'a> {
    live: &'a Mutex<Live>,
    id: &'a str,
}

impl Drop for RouteTransition<'_> {
    fn drop(&mut self) {
        if let Ok(mut live) = self.live.lock()
            && live.routes.get(self.id).is_some_and(|route| {
                matches!(
                    route.state,
                    RouteState::Starting | RouteState::Authenticating
                )
            })
        {
            live.routes.remove(self.id);
        }
    }
}

type Reply = (StatusCode, Value);

struct Dispatch {
    call: RoutedRequest,
    result: oneshot::Sender<Reply>,
}

struct IcePolicy {
    stun: Vec<String>,
    turn: Vec<String>,
    secret: Option<hmac::Key>,
    relay_only: bool,
}

impl IcePolicy {
    fn read() -> Result<Self, io::Error> {
        fn urls(name: &str, kinds: &[&str]) -> Result<Vec<String>, io::Error> {
            let raw = env::var(name).unwrap_or_default();
            let values: Vec<String> = raw
                .split(|character: char| character.is_whitespace() || character == ',')
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect();
            if values.len() > 4
                || values.iter().any(|value| {
                    !valid_ice_url(value)
                        || !value
                            .split_once(':')
                            .is_some_and(|(kind, _)| kinds.contains(&kind))
                })
            {
                return Err(io::Error::other(format!("invalid {name} URLs")));
            }
            Ok(values)
        }
        let stun = urls("NEXDESK_STUN_URLS", &["stun", "stuns"])?;
        let turn = urls("NEXDESK_TURN_URLS", &["turn", "turns"])?;
        let secret = env::var("NEXDESK_TURN_SECRET")
            .ok()
            .filter(|secret| !secret.is_empty());
        let relay_only = env::var("NEXDESK_ICE_RELAY_ONLY").as_deref() == Ok("1");
        if !turn.is_empty() && secret.as_ref().is_none_or(|secret| secret.len() < 16)
            || relay_only && turn.is_empty()
        {
            return Err(io::Error::other(
                "TURN URLs require a secret and relay-only mode requires TURN",
            ));
        }
        Ok(Self {
            stun,
            turn,
            relay_only,
            secret: secret.map(|secret| {
                hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret.as_bytes())
            }),
        })
    }

    fn configuration(&self, authenticated: bool) -> Result<IceConfiguration, StatusCode> {
        let mut servers = Vec::new();
        if !self.stun.is_empty() {
            servers.push(IceServer {
                urls: self.stun.clone(),
                username: String::new(),
                credential: String::new(),
            });
        }
        if let Some(secret) = self
            .secret
            .as_ref()
            .filter(|_| authenticated && !self.turn.is_empty())
        {
            let expiry = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                .as_secs()
                + 3600;
            let username = format!("{expiry}:{}", random::<12>()?);
            let credential = STANDARD.encode(hmac::sign(secret, username.as_bytes()).as_ref());
            servers.push(IceServer {
                urls: self.turn.clone(),
                username,
                credential,
            });
        }
        Ok(IceConfiguration {
            servers,
            relay_only: authenticated && self.relay_only,
        })
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.as_slice() == ["--version"] {
        println!("Twinsill directory {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if let [command, db, device] = args.as_slice()
        && command == "revoke"
    {
        if !Registry::open(Path::new(db))?.revoke(&device.parse()?)? {
            return Err(io::Error::other("device does not exist").into());
        }
        println!("Device revoked");
        return Ok(());
    }
    if let [command, db, destination] = args.as_slice()
        && command == "backup"
    {
        if !Path::new(db).is_file() {
            return Err(io::Error::other("source registry does not exist").into());
        }
        Registry::open(Path::new(db))?.backup(Path::new(destination))?;
        println!("Registry backup completed");
        return Ok(());
    }
    if !args.is_empty() {
        return Err(io::Error::other(
            "Usage: twinsill-signaling [revoke DATABASE DEVICE_ID | backup DATABASE OUTPUT]",
        )
        .into());
    }
    let listen: SocketAddr = env::var("NEXDESK_SIGNAL_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:54000".into())
        .parse()?;
    let listener = tokio::net::TcpListener::bind(listen).await?;
    let address = listener.local_addr()?;
    let origin: ServerOrigin = env::var("NEXDESK_SIGNAL_ORIGIN")
        .unwrap_or_else(|_| format!("http://{address}"))
        .parse()?;
    let database = env::var_os("NEXDESK_SIGNAL_DB")
        .map_or_else(|| PathBuf::from("nexdesk-directory.sqlite3"), PathBuf::from);
    let web = env::var_os("NEXDESK_WEB_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            env::current_exe()
                .ok()
                .and_then(|path| Some(path.parent()?.join("web")))
                .filter(|path| path.is_dir())
                .unwrap_or_else(|| PathBuf::from("apps/web/dist"))
        });
    let enrollment = env::var("NEXDESK_ENROLLMENT_KEY")
        .ok()
        .filter(|key| !key.is_empty())
        .map(|key| sha256(key.as_bytes()));
    let service = Arc::new(Service {
        origin,
        registry: Arc::new(Registry::open(&database)?),
        enrollment,
        proxy: env::var("NEXDESK_TRUSTED_PROXY")
            .ok()
            .filter(|value| !value.is_empty())
            .map(|value| value.parse::<IpAddr>().map(|ip| ip.to_canonical()))
            .transpose()?,
        web,
        ice: IcePolicy::read()?,
        live: Mutex::new(Live::default()),
        serial: AtomicU64::new(1),
        pairing_slots: Arc::new(Semaphore::new(64)),
        metrics: metrics::Metrics::default(),
    });
    let metrics_address = metrics::start(service.clone()).await?;
    let app = Router::new()
        .route(
            "/healthz",
            get(|| async { Json(json!({"ok":true,"protocol":PROTOCOL_VERSION})) }),
        )
        .route("/api/v1/host", get(upgrade_host))
        .route("/api/v1/devices/{device}/presence", get(presence))
        .route(
            "/api/v1/devices/{device}/session",
            post(open_route).layer(from_fn_with_state(service.clone(), metrics::open)),
        )
        .route(
            "/api/v1/sessions/{route}/{step}",
            post(transfer).layer(from_fn_with_state(service.clone(), metrics::handshake)),
        )
        .fallback(static_file)
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .with_state(service);
    println!("{}", json!({"event":"ready","listen":address}));
    if let Some(address) = metrics_address {
        println!("{}", json!({"event":"metrics_ready","listen":address}));
    }
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}

async fn upgrade_host(
    State(service): State<Arc<Service>>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    // This endpoint authenticates a native host, independently of browser requests.
    if headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let slot = client_address(&service, source, &headers)
        .and_then(|source| RegistrationSlot::acquire(&service, source));
    let slot = match slot {
        Ok(slot) => slot,
        Err(status) => return status.into_response(),
    };
    let scoped = supports_scoped_pairing(&headers);
    ws.max_message_size(SOCKET_LIMIT)
        .max_frame_size(SOCKET_LIMIT)
        .on_upgrade(move |socket| host_socket(service, socket, slot, scoped))
}

async fn send(socket: &mut WebSocket, message: ToHost) -> Option<()> {
    tokio::time::timeout(Duration::from_secs(5), socket.send(host_message(message)?))
        .await
        .ok()?
        .ok()
}

fn host_message(message: ToHost) -> Option<Message> {
    let json = serde_json::to_string(&message).ok()?;
    (json.len() <= SOCKET_LIMIT).then(|| Message::Text(json.into()))
}

async fn register(service: &Arc<Service>, socket: &mut WebSocket) -> Option<DeviceId> {
    let nonce = random::<32>().ok()?;
    send(
        socket,
        ToHost::Challenge {
            nonce: nonce.clone(),
        },
    )
    .await?;
    let Message::Text(message) = tokio::time::timeout(Duration::from_secs(10), socket.recv())
        .await
        .ok()??
        .ok()?
    else {
        return None;
    };
    let FromHost::Register(proof) = serde_json::from_str(&message).ok()? else {
        return None;
    };
    if proof.version != PROTOCOL_VERSION || token_bytes::<32>(&proof.identity).is_none() {
        return None;
    }
    let key = token_bytes::<32>(&proof.key)?;
    let signed = token_bytes::<64>(&proof.signature)?;
    signature::UnparsedPublicKey::new(&signature::ED25519, key)
        .verify(
            &registration_message(&service.origin, &nonce, &proof.key, &proof.identity),
            &signed,
        )
        .ok()?;
    let can_enroll = service.enrollment.is_none_or(|expected| {
        proof.enrollment.as_ref().is_some_and(|actual| {
            let key = hmac::Key::new(hmac::HMAC_SHA256, &expected);
            let supplied = hmac::Key::new(hmac::HMAC_SHA256, &sha256(actual.as_bytes()));
            hmac::verify(
                &key,
                b"nexdesk enrollment",
                hmac::sign(&supplied, b"nexdesk enrollment").as_ref(),
            )
            .is_ok()
        })
    });
    let registry = service.registry.clone();
    match tokio::task::spawn_blocking(move || {
        registry.register(&proof.key, &proof.identity, can_enroll)
    })
    .await
    .ok()?
    .ok()?
    {
        Enrollment::Registered(device) => Some(device),
        Enrollment::Denied => {
            send(socket, ToHost::Revoked).await;
            None
        }
    }
}

struct RegistrationSlot {
    service: Arc<Service>,
    source: IpAddr,
    _global: OwnedSemaphorePermit,
}

impl RegistrationSlot {
    fn acquire(service: &Arc<Service>, source: IpAddr) -> Result<Self, StatusCode> {
        let permit = service
            .pairing_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
        let mut live = service
            .live
            .lock()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let pending = live.registrations.entry(source).or_default();
        if *pending >= MAX_SOURCE_REGISTRATIONS {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        *pending += 1;
        Ok(Self {
            service: service.clone(),
            source,
            _global: permit,
        })
    }
}

impl Drop for RegistrationSlot {
    fn drop(&mut self) {
        if let Ok(mut live) = self.service.live.lock()
            && let Some(pending) = live.registrations.get_mut(&self.source)
        {
            *pending -= 1;
            if *pending == 0 {
                live.registrations.remove(&self.source);
            }
        }
    }
}

async fn host_socket(
    service: Arc<Service>,
    mut socket: WebSocket,
    slot: RegistrationSlot,
    scoped: bool,
) {
    let Some(device) = register(&service, &mut socket).await else {
        return;
    };
    drop(slot);
    let lease = service.serial.fetch_add(1, Relaxed);
    let (send_queue, mut queue) = mpsc::channel::<Dispatch>(16);
    if let Ok(mut live) = service.live.lock() {
        if live.devices.len() >= MAX_ONLINE && !live.devices.contains_key(&device) {
            return;
        }
        live.devices.insert(
            device.clone(),
            Device {
                lease,
                send: send_queue,
                scoped,
            },
        );
    } else {
        return;
    }
    let _lease = HostLease {
        service: &service,
        device: &device,
        lease,
    };
    if send(
        &mut socket,
        ToHost::Registered {
            device: device.to_string(),
        },
    )
    .await
    .is_none()
    {
        return;
    }
    let (mut sink, mut source) = socket.split();
    let (outgoing, mut messages) = mpsc::channel(16);
    let writer = async {
        let mut heartbeat = tokio::time::interval(HEARTBEAT);
        loop {
            let message = tokio::select! {
                biased;
                _ = heartbeat.tick() => {
                    let registry = service.registry.clone();
                    let id = device.clone();
                    if !matches!(tokio::task::spawn_blocking(move || registry.allowed(&id)).await, Ok(Ok(true))) {
                        if let Some(message) = host_message(ToHost::Revoked) {
                            let _ = tokio::time::timeout(Duration::from_secs(5), sink.send(message)).await;
                        }
                        break;
                    }
                    Message::Ping(Default::default())
                }
                message = messages.recv() => {
                    let Some(message) = message else { break };
                    message
                }
            };
            if !matches!(
                tokio::time::timeout(Duration::from_secs(5), sink.send(message)).await,
                Ok(Ok(()))
            ) {
                break;
            }
        }
    };
    tokio::pin!(writer);
    let mut activity = tokio::time::Instant::now();
    let mut pending = HashMap::<u64, oneshot::Sender<Reply>>::new();
    loop {
        tokio::select! {
            _ = &mut writer => break,
            _ = tokio::time::sleep_until(activity + HEARTBEAT * 4) => break,
            queued = queue.recv() => {
                let Some(dispatch) = queued else { break };
                pending.retain(|_, send| !send.is_closed());
                if pending.len() >= 16 {
                    let _ = dispatch.result.send((StatusCode::SERVICE_UNAVAILABLE, Value::Null));
                    continue;
                }
                if dispatch.result.is_closed() { continue }
                let call = dispatch.call.call;
                if host_message(ToHost::Request(dispatch.call))
                    .is_some_and(|message| outgoing.try_send(message).is_ok())
                {
                    pending.insert(call, dispatch.result);
                } else {
                    let _ = dispatch.result.send((StatusCode::SERVICE_UNAVAILABLE, Value::Null));
                }
            }
            message = source.next() => {
                let Some(Ok(message)) = message else { break };
                activity = tokio::time::Instant::now();
                match message {
                    Message::Text(text) => {
                        let Ok(FromHost::Reply { call, status, body }) = serde_json::from_str(&text) else { break };
                        let Ok(status) = StatusCode::from_u16(status) else { break };
                        if let Some(result) = pending.remove(&call) {
                            let _ = result.send((status, body));
                        }
                    }
                    Message::Ping(_) | Message::Pong(_) => {}
                    _ => break,
                }
            }
        }
    }
}

struct HostLease<'a> {
    service: &'a Service,
    device: &'a DeviceId,
    lease: u64,
}

impl Drop for HostLease<'_> {
    fn drop(&mut self) {
        if let Ok(mut live) = self.service.live.lock() {
            if live
                .devices
                .get(self.device)
                .is_some_and(|entry| entry.lease == self.lease)
            {
                live.devices.remove(self.device);
            }
            live.routes.retain(|_, route| route.lease != self.lease);
        }
    }
}

async fn open_route(
    State(service): State<Arc<Service>>,
    PathParam(device): PathParam<String>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<OpenRequest>,
) -> Result<Json<SessionRoute>, StatusCode> {
    check_origin(&service, &headers)?;
    if request.version != PROTOCOL_VERSION {
        return Err(StatusCode::BAD_REQUEST);
    }
    let device: DeviceId = device.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    let source = client_address(&service, source, &headers)?;
    let now = Instant::now();
    let mut live = service
        .live
        .lock()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    admit_open_attempt(&mut live.open_attempts, source, now)?;
    live.routes.retain(|_, route| route.expires > now);
    if live.routes.len() >= MAX_ROUTES {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    let host = live.devices.get(&device).ok_or(StatusCode::NOT_FOUND)?;
    let lease = host.lease;
    let scoped = host.scoped && supports_scoped_pairing(&headers);
    if !scoped && service.ice.relay_only {
        return Err(StatusCode::UPGRADE_REQUIRED);
    }
    let target_routes = live.routes.values().filter(|route| route.device == device);
    let source_routes = live.routes.values().filter(|route| route.source == source);
    if target_routes.count() >= MAX_DEVICE_ROUTES
        || source_routes.clone().count() >= MAX_SOURCE_ROUTES
        || source_routes.filter(|route| route.device == device).count() >= MAX_SOURCE_DEVICE_ROUTES
    {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    admit_target_open(&mut live.opens, source, &device, now)?;
    let id = random::<32>()?;
    let ice = service.ice.configuration(false)?;
    live.routes.insert(
        id.clone(),
        Route {
            device,
            lease,
            source,
            expires: now + ROUTE_START_LIFE,
            state: RouteState::New,
            scoped,
            host_ice: ice.clone(),
        },
    );
    Ok(Json(SessionRoute {
        id,
        ice,
        pairing: scoped.then_some(SCOPED_PAIRING_VERSION),
    }))
}

fn supports_scoped_pairing(headers: &HeaderMap) -> bool {
    headers
        .get(PAIRING_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|version| version.parse::<u8>().ok())
        == Some(SCOPED_PAIRING_VERSION)
}

async fn presence(
    State(service): State<Arc<Service>>,
    PathParam(device): PathParam<String>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, StatusCode> {
    check_origin(&service, &headers)?;
    let device: DeviceId = device.parse().map_err(|_| StatusCode::BAD_REQUEST)?;
    let source = client_address(&service, source, &headers)?;
    let mut live = service
        .live
        .lock()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    admit_lookup(&mut live.presence_queries, source, &device, Instant::now())?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(DevicePresence {
            online: live.devices.contains_key(&device),
        }),
    ))
}

fn admit_open_attempt(
    attempts: &mut VecDeque<(IpAddr, Instant)>,
    source: IpAddr,
    now: Instant,
) -> Result<(), StatusCode> {
    attempts.retain(|(_, at)| now.saturating_duration_since(*at) < WINDOW);
    if attempts.len() >= MAX_LOOKUPS
        || attempts.iter().filter(|(ip, _)| *ip == source).count() >= MAX_SOURCE_LOOKUPS
    {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    attempts.push_back((source, now));
    Ok(())
}

fn admit_target_open(
    requests: &mut VecDeque<(IpAddr, DeviceId, Instant)>,
    source: IpAddr,
    device: &DeviceId,
    now: Instant,
) -> Result<(), StatusCode> {
    requests.retain(|(_, _, at)| now.saturating_duration_since(*at) < WINDOW);
    if requests
        .iter()
        .filter(|(ip, target, _)| *ip == source && target == device)
        .count()
        >= MAX_SOURCE_DEVICE_LOOKUPS
    {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    requests.push_back((source, device.clone(), now));
    Ok(())
}

fn admit_lookup(
    requests: &mut VecDeque<(IpAddr, DeviceId, Instant)>,
    source: IpAddr,
    device: &DeviceId,
    now: Instant,
) -> Result<(), StatusCode> {
    requests.retain(|(_, _, at)| now.saturating_duration_since(*at) < WINDOW);
    if requests.len() >= MAX_LOOKUPS
        || requests.iter().filter(|(ip, _, _)| *ip == source).count() >= MAX_SOURCE_LOOKUPS
        || requests
            .iter()
            .filter(|(_, target, _)| target == device)
            .count()
            >= 12
        || requests
            .iter()
            .filter(|(ip, target, _)| *ip == source && target == device)
            .count()
            >= MAX_SOURCE_DEVICE_LOOKUPS
    {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    requests.push_back((source, device.clone(), now));
    Ok(())
}

async fn transfer(
    State(service): State<Arc<Service>>,
    PathParam((id, step)): PathParam<(String, String)>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let source = match client_address(&service, source, &headers) {
        Ok(source) => source,
        Err(status) => return status.into_response(),
    };
    let result = forward(&service, id, step, source, headers, body).await;
    match result {
        Ok((status, value)) => {
            (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
        }
        Err(status) => status.into_response(),
    }
}

async fn forward(
    service: &Arc<Service>,
    id: String,
    step: String,
    source: IpAddr,
    headers: HeaderMap,
    body: Value,
) -> Result<Reply, StatusCode> {
    check_origin(service, &headers)?;
    if token_bytes::<32>(&id).is_none() || !body.is_object() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let expected = match step.as_str() {
        "start" => RouteState::New,
        "authenticate" => RouteState::AwaitingProof,
        "finish" => RouteState::Ready,
        _ => return Err(StatusCode::NOT_FOUND),
    };
    let (send_queue, ice, step, _transition) = {
        let mut live = service
            .live
            .lock()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let entry = live.routes.get_mut(&id).ok_or(StatusCode::GONE)?;
        if entry.source != source || entry.expires <= Instant::now() {
            return Err(StatusCode::GONE);
        }
        if entry.state != expected {
            return Err(StatusCode::CONFLICT);
        }
        let step = match (expected, entry.scoped) {
            (RouteState::New, true) => PairStep::StartScoped,
            (RouteState::New, false) => PairStep::Start,
            (RouteState::AwaitingProof, true) => PairStep::Authenticate,
            (RouteState::Ready, true) => PairStep::FinishScoped,
            (RouteState::Ready, false) => PairStep::Finish,
            _ => return Err(StatusCode::CONFLICT),
        };
        let (device, lease, ice) = (entry.device.clone(), entry.lease, entry.host_ice.clone());
        let queue = live
            .devices
            .get(&device)
            .filter(|device| device.lease == lease)
            .ok_or(StatusCode::NOT_FOUND)?
            .send
            .clone();
        let transition = if expected != RouteState::Ready {
            let entry = live.routes.get_mut(&id).ok_or(StatusCode::GONE)?;
            entry.state = if expected == RouteState::New {
                RouteState::Starting
            } else {
                RouteState::Authenticating
            };
            entry.expires = Instant::now() + Duration::from_secs(10);
            Some(RouteTransition {
                live: &service.live,
                id: &id,
            })
        } else {
            live.routes.remove(&id);
            None
        };
        (queue, ice, step, transition)
    };
    let (result, reply) = oneshot::channel();
    let call = RoutedRequest {
        call: service.serial.fetch_add(1, Relaxed),
        flow: id.clone(),
        source,
        step,
        ice,
        body,
    };
    let response = if send_queue.try_send(Dispatch { call, result }).is_err() {
        Err(StatusCode::SERVICE_UNAVAILABLE)
    } else {
        tokio::time::timeout(
            Duration::from_secs(if expected == RouteState::Ready { 42 } else { 8 }),
            reply,
        )
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)
        .and_then(|result| result.map_err(|_| StatusCode::NOT_FOUND))
    };
    if expected != RouteState::Ready && matches!(&response, Ok((status, _)) if status.is_success())
    {
        let mut live = service
            .live
            .lock()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let entry = live.routes.get_mut(&id).ok_or(StatusCode::GONE)?;
        let authenticated_ice = if expected == RouteState::AwaitingProof {
            let client = service.ice.configuration(true)?;
            entry.host_ice = service.ice.configuration(true)?;
            Some(serde_json::to_value(client).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?)
        } else {
            None
        };
        entry.state = if matches!(step, PairStep::StartScoped) {
            RouteState::AwaitingProof
        } else {
            RouteState::Ready
        };
        entry.expires = Instant::now() + ROUTE_LIFE;
        if let Some(ice) = authenticated_ice {
            return Ok((StatusCode::OK, ice));
        }
    }
    response
}

fn check_origin(service: &Service, headers: &HeaderMap) -> Result<(), StatusCode> {
    if headers
        .get(header::ORIGIN)
        .is_some_and(|value| value.to_str().ok() != Some(service.origin.as_str()))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

fn client_address(
    service: &Service,
    source: SocketAddr,
    headers: &HeaderMap,
) -> Result<IpAddr, StatusCode> {
    let ip = source.ip().to_canonical();
    if service.proxy != Some(ip) {
        return Ok(ip);
    }
    headers
        .get("x-nexdesk-source")
        .and_then(|address| address.to_str().ok())
        .and_then(|address| address.parse::<IpAddr>().ok())
        .map(|ip| ip.to_canonical())
        .ok_or(StatusCode::BAD_REQUEST)
}

async fn static_file(State(service): State<Arc<Service>>, uri: Uri) -> Response {
    let path = match uri.path() {
        "/" => "index.html",
        path => path.trim_start_matches('/'),
    };
    if path.is_empty()
        || path.len() > 180
        || path.split('/').any(|piece| {
            piece.is_empty()
                || piece.starts_with('.')
                || !piece
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
        })
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mime = match path.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let Ok((file, length)) = open_asset(&service.web, path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let stream = Body::from_stream(ReaderStream::new(file.take(length)));
    let mut response = ([
        (header::CONTENT_TYPE, mime),
        (header::CACHE_CONTROL, "no-cache"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; media-src 'self' blob:; img-src 'self' blob:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"),
    ], stream).into_response();
    if let Ok(length) = length.to_string().parse() {
        response
            .headers_mut()
            .insert(header::CONTENT_LENGTH, length);
    }
    response
}

async fn open_asset(root: &Path, path: &str) -> io::Result<(fs::File, u64)> {
    let root = fs::canonicalize(root).await?;
    let target = fs::canonicalize(root.join(path)).await?;
    if !target.starts_with(&root) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let metadata = fs::metadata(&target).await?;
    if !metadata.is_file() || metadata.len() > 16 * 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((fs::File::open(target).await?, metadata.len()))
}

fn random<const SIZE: usize>() -> Result<String, StatusCode> {
    let mut bytes = [0; SIZE];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut hash = [0; 32];
    hash.copy_from_slice(digest::digest(&digest::SHA256, bytes).as_ref());
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn asset_reads_are_bounded_by_the_canonical_web_root() {
        let directory = tempfile::tempdir().unwrap();
        let web = directory.path().join("web");
        fs::create_dir(&web).await.unwrap();
        let data = vec![23; 200_000];
        fs::write(web.join("app.wasm"), &data).await.unwrap();
        fs::write(directory.path().join("outside.js"), "outside")
            .await
            .unwrap();
        let (file, length) = open_asset(&web, "app.wasm").await.unwrap();
        let stream = Body::from_stream(ReaderStream::new(file.take(length)));
        assert_eq!(
            axum::body::to_bytes(stream, data.len()).await.unwrap(),
            data
        );
        assert_eq!(
            open_asset(&web, "../outside.js").await.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied,
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(directory.path().join("outside.js"), web.join("alias.js"))
                .unwrap();
            assert_eq!(
                open_asset(&web, "alias.js").await.unwrap_err().kind(),
                io::ErrorKind::PermissionDenied,
            );
        }
    }

    fn fixture() -> Arc<Service> {
        Arc::new(Service {
            origin: "http://127.0.0.1:54000".parse().unwrap(),
            registry: Arc::new(Registry::open(Path::new(":memory:")).unwrap()),
            enrollment: None,
            proxy: None,
            web: PathBuf::new(),
            ice: IcePolicy {
                stun: vec![],
                turn: vec!["turn:relay.example.test:3478".into()],
                secret: Some(hmac::Key::new(
                    hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
                    &[1; 32],
                )),
                relay_only: false,
            },
            live: Mutex::new(Live::default()),
            serial: AtomicU64::new(1),
            pairing_slots: Arc::new(Semaphore::new(4)),
            metrics: metrics::Metrics::default(),
        })
    }

    async fn open_test_route(
        service: Arc<Service>,
        source: SocketAddr,
        scoped: bool,
    ) -> Result<SessionRoute, StatusCode> {
        let mut headers = HeaderMap::new();
        if scoped {
            headers.insert(
                PAIRING_HEADER,
                SCOPED_PAIRING_VERSION.to_string().parse().unwrap(),
            );
        }
        open_route(
            State(service),
            PathParam("123456789".into()),
            ConnectInfo(source),
            headers,
            Json(OpenRequest {
                version: PROTOCOL_VERSION,
            }),
        )
        .await
        .map(|response| response.0)
    }

    fn install_fake_host(service: &Service) -> mpsc::Receiver<Dispatch> {
        let (send, receive) = mpsc::channel(4);
        service.live.lock().unwrap().devices.insert(
            "123456789".parse().unwrap(),
            Device {
                lease: 1,
                send,
                scoped: true,
            },
        );
        receive
    }

    #[tokio::test]
    async fn offline_lookups_are_charged_before_device_resolution() {
        let service = fixture();
        let source = "192.0.2.1:42000".parse().unwrap();
        for _ in 0..MAX_SOURCE_LOOKUPS {
            assert!(matches!(
                open_test_route(service.clone(), source, false).await,
                Err(StatusCode::NOT_FOUND)
            ));
        }
        assert!(matches!(
            open_test_route(service.clone(), source, false).await,
            Err(StatusCode::TOO_MANY_REQUESTS)
        ));
        assert!(service.live.lock().unwrap().opens.is_empty());
    }

    #[tokio::test]
    async fn a_cancelled_start_releases_the_route() {
        let service = fixture();
        let mut host = install_fake_host(&service);
        let source: SocketAddr = "192.0.2.1:42000".parse().unwrap();
        let route = open_test_route(service.clone(), source, true)
            .await
            .unwrap();
        let mut start = Box::pin(forward(
            &service,
            route.id.clone(),
            "start".into(),
            source.ip(),
            HeaderMap::new(),
            json!({}),
        ));
        let dispatch = tokio::select! {
            _ = &mut start => panic!("start should wait for the host"),
            dispatch = host.recv() => dispatch.unwrap(),
        };
        assert!(matches!(dispatch.call.step, PairStep::StartScoped));
        drop(start);
        assert!(!service.live.lock().unwrap().routes.contains_key(&route.id));
        assert!(dispatch.result.is_closed());
    }

    #[tokio::test]
    async fn turn_credentials_follow_host_authentication() {
        let service = fixture();
        let mut host = install_fake_host(&service);
        let source: SocketAddr = "192.0.2.1:42000".parse().unwrap();
        let route = open_test_route(service.clone(), source, true)
            .await
            .unwrap();
        assert!(route.ice.servers.is_empty());
        async fn step(
            service: &Arc<Service>,
            host: &mut mpsc::Receiver<Dispatch>,
            route: &SessionRoute,
            source: SocketAddr,
            name: &str,
            status: StatusCode,
        ) -> Reply {
            let client = forward(
                service,
                route.id.clone(),
                name.into(),
                source.ip(),
                HeaderMap::new(),
                json!({}),
            );
            let reply = async {
                let dispatch = host.recv().await.unwrap();
                assert!(dispatch.call.ice.servers.is_empty());
                assert!(dispatch.result.send((status, Value::Null)).is_ok());
            };
            let (result, ()) = tokio::join!(client, reply);
            result.unwrap()
        }
        step(&service, &mut host, &route, source, "start", StatusCode::OK).await;
        assert!(matches!(
            forward(
                &service,
                route.id.clone(),
                "finish".into(),
                source.ip(),
                HeaderMap::new(),
                json!({})
            )
            .await,
            Err(StatusCode::CONFLICT)
        ));
        let (status, body) = step(
            &service,
            &mut host,
            &route,
            source,
            "authenticate",
            StatusCode::UNAUTHORIZED,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(body.is_null());
        assert!(!service.live.lock().unwrap().routes.contains_key(&route.id));

        let route = open_test_route(service.clone(), source, true)
            .await
            .unwrap();
        step(&service, &mut host, &route, source, "start", StatusCode::OK).await;
        let (status, body) = step(
            &service,
            &mut host,
            &route,
            source,
            "authenticate",
            StatusCode::OK,
        )
        .await;
        let ice: IceConfiguration = serde_json::from_value(body).unwrap();
        assert_eq!(status, StatusCode::OK);
        assert!(!ice.servers[0].credential.is_empty());
        assert!(
            !service.live.lock().unwrap().routes[&route.id]
                .host_ice
                .servers[0]
                .credential
                .is_empty()
        );

        let legacy = open_test_route(service, source, false).await.unwrap();
        assert!(legacy.pairing.is_none());
        assert!(legacy.ice.servers.is_empty());
    }

    #[test]
    fn a_directory_lookup_budget_reserves_capacity_for_other_sources() {
        let mut requests = VecDeque::new();
        let device = "123456789".parse().unwrap();
        let first = IpAddr::from([192, 0, 2, 1]);
        let second = IpAddr::from([192, 0, 2, 2]);
        let now = Instant::now();
        for _ in 0..MAX_SOURCE_DEVICE_LOOKUPS {
            assert_eq!(admit_lookup(&mut requests, first, &device, now), Ok(()));
        }
        assert_eq!(
            admit_lookup(&mut requests, first, &device, now),
            Err(StatusCode::TOO_MANY_REQUESTS)
        );
        assert_eq!(admit_lookup(&mut requests, second, &device, now), Ok(()));
        assert_eq!(
            admit_lookup(&mut requests, first, &device, now + WINDOW),
            Ok(())
        );
    }

    #[test]
    fn target_open_budget_is_scoped_to_the_originating_address() {
        let mut requests = VecDeque::new();
        let device = "123456789".parse().unwrap();
        let now = Instant::now();
        for index in 1..=3 {
            let source = IpAddr::from([192, 0, 2, index]);
            for _ in 0..MAX_SOURCE_DEVICE_LOOKUPS {
                assert_eq!(
                    admit_target_open(&mut requests, source, &device, now),
                    Ok(())
                );
            }
            assert_eq!(
                admit_target_open(&mut requests, source, &device, now),
                Err(StatusCode::TOO_MANY_REQUESTS)
            );
        }
    }
}
