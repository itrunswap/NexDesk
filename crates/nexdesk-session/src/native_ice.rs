//! ICE only nominates a UDP path. NMP authenticates and encrypts its contents.
use std::{
    cmp::Reverse,
    collections::HashSet,
    io::ErrorKind,
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};

use nexdesk_media::{Codec, IceOptions, IcePathStats, NativeLink};
use nexdesk_transport::{Datagram, Endpoint, EndpointConfig, packet::MTU};
pub use nexdesk_transport::{NativeDiagnostic, NativeDiagnostics, Role};
use tokio::{
    net::UdpSocket,
    sync::{Notify, mpsc, watch},
};
use webrtc_ice::{
    agent::{
        Agent,
        agent_config::{AgentConfig, IpFilterFn},
    },
    candidate::{Candidate, CandidateType, candidate_base::unmarshal_candidate},
    mdns::MulticastDnsMode,
    network_type::NetworkType,
    state::ConnectionState,
    url::{ProtoType, SchemeType, Url},
    util::local_interfaces,
};
use webrtc_util::{Conn, vnet::net::Net};

use crate::{
    native_ice_diagnostics::{GatherMonitor, agent_error, conn_error},
    pairing::NativeSessionKey,
    transport::{NativeCandidates, NativeFallbackReason},
};

const LAN_GATHER_TIMEOUT: Duration = Duration::from_secs(3);
const LAN_CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const ROUTED_GATHER_TIMEOUT: Duration = Duration::from_secs(4);
const ROUTED_CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const CHECK_INTERVAL: Duration = Duration::from_millis(25);
const DIRECT_CHECK_WINDOW: Duration = Duration::from_millis(300);
const RELAY_NOMINATION_WAIT: Duration = Duration::from_millis(1000);
const FORWARD_ERROR_BUDGET: Duration = Duration::from_secs(12);
const FORWARD_ERROR_DELAY: Duration = Duration::from_millis(50);
const ROUTED_HOST_LIMIT: usize = 3;
const NETWORKS: [NetworkType; 2] = [NetworkType::Udp4, NetworkType::Udp6];

type UdpCandidate = Arc<dyn Candidate + Send + Sync>;

pub struct PendingNative {
    lease: IceLease,
    pub candidates: NativeCandidates,
    loopback: bool,
    lan: bool,
    relay_only: bool,
}

struct IceLease {
    agent: Arc<Agent>,
    diagnostics: NativeDiagnostics,
    runtime: tokio::runtime::Handle,
    closing: bool,
}

impl IceLease {
    fn start_close(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        if std::mem::replace(&mut self.closing, true) {
            return None;
        }
        let agent = self.agent.clone();
        let diagnostics = self.diagnostics.clone();
        Some(self.runtime.spawn(async move {
            if let Err(error) = agent.close().await {
                diagnostics.note("ice_close", agent_error(&error));
            }
        }))
    }

    async fn close(mut self) {
        if let Some(closing) = self.start_close() {
            // The task keeps releasing TURN allocations if this future is cancelled.
            let _ = closing.await;
        }
    }
}

impl Drop for IceLease {
    fn drop(&mut self) {
        drop(self.start_close());
    }
}

#[derive(Default)]
struct ForwardFailures {
    since: Option<Instant>,
    count: u32,
}

impl ForwardFailures {
    fn record(&mut self, now: Instant) -> bool {
        self.count = self.count.saturating_add(1);
        let since = *self.since.get_or_insert(now);
        // A burst of failed sends can arrive in milliseconds during video.
        self.count >= 3 && now - since >= FORWARD_ERROR_BUDGET
    }
}

fn ice_receive_closed(error: &webrtc_util::Error) -> bool {
    use webrtc_util::Error;
    match error {
        Error::ErrBufferClosed | Error::ErrUseClosedNetworkConn | Error::ErrAlreadyClosed => true,
        Error::Io(cause) => match cause.0.kind() {
            ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => true,
            // AgentConn wraps its closed state and buffer EOF in io::Error::other.
            ErrorKind::Other => matches!(
                cause.0.to_string().as_str(),
                "Conn is closed" | "buffer: closed"
            ),
            _ => false,
        },
        _ => false,
    }
}

impl PendingNative {
    pub async fn gather(options: IceOptions, loopback: bool) -> Result<Self, NativeFallbackReason> {
        Self::gather_with_diagnostics(options, loopback, NativeDiagnostics::default()).await
    }

    pub async fn gather_with_diagnostics(
        options: IceOptions,
        loopback: bool,
        diagnostics: NativeDiagnostics,
    ) -> Result<Self, NativeFallbackReason> {
        Self::gather_on(options, loopback, Arc::new(Net::new(None)), diagnostics).await
    }

    async fn gather_on(
        options: IceOptions,
        loopback: bool,
        net: Arc<Net>,
        diagnostics: NativeDiagnostics,
    ) -> Result<Self, NativeFallbackReason> {
        use NativeFallbackReason::{LocalGatherFailed, LocalGatherTimeout};
        let lan = matches!(options, IceOptions::Lan);
        let mut invalid_url = None;
        let (mut urls, relay_only): (Vec<_>, _) = match options {
            IceOptions::Lan => (Vec::new(), false),
            IceOptions::Routed {
                servers,
                relay_only,
            } => (
                servers
                    .iter()
                    .flat_map(|server| server.urls.iter().map(move |url| (server, url)))
                    .filter_map(|(server, url)| {
                        let mut url = match Url::parse_url(url) {
                            Ok(url) => url,
                            Err(error) => {
                                invalid_url = Some(agent_error(&error));
                                return None;
                            }
                        };
                        match (url.scheme, url.proto) {
                            (SchemeType::Stun, ProtoType::Udp) if !relay_only => Some(url),
                            (SchemeType::Turn, ProtoType::Udp) => {
                                url.username.clone_from(&server.username);
                                url.password.clone_from(&server.password);
                                Some(url)
                            }
                            _ => None,
                        }
                    })
                    .collect(),
                relay_only,
            ),
        };
        urls.sort_by_key(|url| url.scheme != SchemeType::Turn);
        urls.truncate(12);
        if relay_only && urls.is_empty() {
            diagnostics.fail(
                "local_gather_failed",
                invalid_url
                    .as_deref()
                    .unwrap_or("relay-only ICE has no UDP TURN URL"),
            );
            return Err(LocalGatherFailed);
        }
        if relay_only
            && urls
                .iter()
                .all(|url| url.username.is_empty() || url.password.is_empty())
        {
            diagnostics.fail("local_gather_failed", "UDP TURN credentials missing");
            return Err(LocalGatherFailed);
        }
        let warnings = GatherMonitor::start(&urls, &diagnostics);
        let ip_filter = if !lan && !relay_only {
            Some(routed_host_filter(&net, loopback).await)
        } else {
            None
        };
        let agent = Agent::new(AgentConfig {
            urls,
            candidate_types: if relay_only {
                vec![CandidateType::Relay]
            } else {
                vec![
                    CandidateType::Host,
                    CandidateType::ServerReflexive,
                    CandidateType::Relay,
                ]
            },
            network_types: NETWORKS.to_vec(),
            net: Some(net),
            ip_filter: Arc::new(ip_filter),
            multicast_dns_mode: MulticastDnsMode::Disabled,
            include_loopback: loopback,
            check_interval: CHECK_INTERVAL,
            keepalive_interval: Some(Duration::from_secs(2)),
            disconnected_timeout: Some(Duration::from_secs(10)),
            failed_timeout: Some(Duration::from_secs(25)),
            // Keep the default WAN retry window (~1.6 s) at the shorter tick.
            max_binding_requests: (!lan).then_some(63),
            // A relay can succeed on its first check while a reflexive route
            // still needs both peers to punch a hole.
            prflx_acceptance_min_wait: (!lan).then_some(Duration::from_millis(250)),
            srflx_acceptance_min_wait: (!lan).then_some(Duration::from_millis(250)),
            relay_acceptance_min_wait: (!lan).then_some(RELAY_NOMINATION_WAIT),
            ..Default::default()
        })
        .await
        .map_err(|error| {
            diagnostics.fail(
                "local_gather_failed",
                format!("Agent::new: {}", agent_error(&error)),
            );
            LocalGatherFailed
        })?;
        let lease = IceLease {
            agent: Arc::new(agent),
            diagnostics: diagnostics.clone(),
            runtime: tokio::runtime::Handle::current(),
            closing: false,
        };
        let state_diagnostics = diagnostics.clone();
        lease
            .agent
            .on_connection_state_change(Box::new(move |state| {
                match state {
                    ConnectionState::Disconnected => {
                        state_diagnostics.note("ice_disconnected", "ICE consent interrupted")
                    }
                    ConnectionState::Failed => {
                        state_diagnostics.fail("ice_failed", "ICE candidate pair failed")
                    }
                    _ => {}
                }
                Box::pin(async {})
            }));
        let done = Arc::new(Notify::new());
        let gathered = done.clone();
        lease.agent.on_candidate(Box::new(move |candidate| {
            if candidate.is_none() {
                gathered.notify_one();
            }
            Box::pin(async {})
        }));
        if let Err(error) = lease.agent.gather_candidates() {
            diagnostics.fail(
                "local_gather_failed",
                format!("Agent::gather_candidates: {}", agent_error(&error)),
            );
            lease.close().await;
            return Err(LocalGatherFailed);
        }
        let timeout = if lan {
            LAN_GATHER_TIMEOUT
        } else {
            ROUTED_GATHER_TIMEOUT
        };
        let timed_out = tokio::time::timeout(timeout, done.notified())
            .await
            .is_err();
        let local = match lease.agent.get_local_candidates().await {
            Ok(local) => local,
            Err(error) => {
                diagnostics.fail(
                    "local_gather_failed",
                    format!("Agent::get_local_candidates: {}", agent_error(&error)),
                );
                lease.close().await;
                return Err(LocalGatherFailed);
            }
        };
        let candidates = select_candidates(local, lan, loopback);
        if candidates.is_empty() {
            let (reason, detail) = if timed_out {
                (
                    LocalGatherTimeout,
                    "ICE candidate collection deadline elapsed",
                )
            } else {
                (
                    LocalGatherFailed,
                    "ICE gathering completed without usable UDP candidates",
                )
            };
            diagnostics.fail(
                reason.code(),
                warnings.latest().as_deref().unwrap_or(detail),
            );
            lease.close().await;
            return Err(reason);
        }
        let (username_fragment, password) = lease.agent.get_local_user_credentials().await;
        Ok(Self {
            lease,
            loopback,
            lan,
            relay_only,
            candidates: NativeCandidates {
                codecs: vec!["h264".into()],
                bt709_full: cfg!(target_os = "windows"),
                chroma_444: false,
                disable_444_on_start: false,
                frame_drop_feedback: true,
                username_fragment,
                password,
                candidates: candidates
                    .iter()
                    .map(|candidate| candidate.marshal())
                    .collect(),
            },
        })
    }

    pub fn set_codecs(&mut self, codecs: impl IntoIterator<Item = Codec>) {
        self.candidates.codecs = codecs
            .into_iter()
            .filter_map(|codec| codec.native_name().map(str::to_owned))
            .collect();
    }

    pub fn diagnostics(&self) -> &NativeDiagnostics {
        &self.lease.diagnostics
    }

    pub async fn close(self) {
        self.lease.close().await;
    }

    pub async fn connect(
        self,
        remote: NativeCandidates,
        key: NativeSessionKey,
        role: Role,
    ) -> Result<NativeLink, NativeFallbackReason> {
        let diagnostics = self.diagnostics().clone();
        let codec = match role {
            Role::Host => self.candidates.select_codec(&remote),
            Role::Controller => remote.select_codec(&self.candidates),
        };
        let Some(codec) = codec else {
            let reason = NativeFallbackReason::NoCommonCodec;
            diagnostics.fail(reason.code(), reason.to_string());
            self.close().await;
            return Err(reason);
        };
        let bt709_full = self.candidates.full_range_with(&remote);
        let frame_drop_feedback = self.candidates.frame_drop_feedback && remote.frame_drop_feedback;
        let chroma_444 = self.candidates.chroma_444_with(&remote);
        let start_chroma_444 = chroma_444
            && !match role {
                Role::Host => remote.disable_444_on_start,
                Role::Controller => self.candidates.disable_444_on_start,
            };
        let (conn, path) = match self.select_path(remote, role).await {
            Ok(selected) => selected,
            Err(reason) => {
                diagnostics.fail_if_empty(reason.code(), reason.to_string());
                self.close().await;
                return Err(reason);
            }
        };
        let (deliver, incoming) = mpsc::channel(512);
        let (outgoing, transmit) = mpsc::channel(64);
        let endpoint = match Endpoint::connect_fixed_datagrams(
            incoming,
            outgoing,
            key.master,
            key.session_id,
            role,
            EndpointConfig {
                initial_mbps: if path.relayed { 12 } else { 20 },
                relayed: path.relayed,
                frame_drop_feedback,
                ..EndpointConfig::default()
            },
            diagnostics.clone(),
        ) {
            Ok(endpoint) => Arc::new(endpoint),
            Err(error) => {
                let reason = NativeFallbackReason::NativeStartupFailed;
                diagnostics.fail(reason.code(), error.to_string());
                self.close().await;
                return Err(reason);
            }
        };
        diagnostics.note(
            "ice_selected",
            if path.relayed {
                "UDP relay"
            } else {
                "direct UDP"
            },
        );
        let (ice_exited, ice_closed) = watch::channel(());
        tokio::spawn(async move {
            forward_datagrams(&*conn, deliver, transmit, self.lease.diagnostics.clone()).await;
            self.lease.close().await;
            drop(ice_exited);
        });
        Ok(NativeLink {
            endpoint,
            path,
            codec,
            bt709_full,
            chroma_444,
            start_chroma_444,
            diagnostics,
            ice_closed,
        })
    }

    async fn select_path(
        &self,
        mut remote: NativeCandidates,
        role: Role,
    ) -> Result<(Arc<dyn Conn + Send + Sync>, IcePathStats), NativeFallbackReason> {
        use NativeFallbackReason::{IceFailed, IceTimeout, NoRemoteCandidates};
        let diagnostics = self.diagnostics();
        let mut candidates = select_candidates(
            remote.candidates.iter().filter_map(|line| {
                unmarshal_candidate(line)
                    .ok()
                    .map(|candidate| Arc::new(candidate) as UdpCandidate)
            }),
            self.lan,
            self.loopback,
        );
        if candidates.is_empty() {
            return Err(NoRemoteCandidates);
        }
        let split = if !self.lan && !self.relay_only {
            candidates.sort_by_key(|candidate| match candidate.candidate_type() {
                CandidateType::ServerReflexive => 0,
                CandidateType::Host => 1,
                _ => 2,
            });
            let direct = candidates
                .partition_point(|candidate| candidate.candidate_type() != CandidateType::Relay);
            if direct == 0 {
                candidates.len()
            } else {
                direct
            }
        } else {
            candidates.len()
        };
        let (initial, relays) = candidates.split_at(split);
        let agent = &self.lease.agent;
        add_remote_candidates(agent, initial, diagnostics)?;
        let (_cancel, cancel) = mpsc::channel(1);
        let username = std::mem::take(&mut remote.username_fragment);
        let password = std::mem::take(&mut remote.password);
        let timeout = if self.lan {
            LAN_CONNECT_TIMEOUT
        } else {
            ROUTED_CONNECT_TIMEOUT
        };
        let conn: Arc<dyn Conn + Send + Sync> = tokio::time::timeout(timeout, async {
            let connect = async {
                let result: Result<Arc<dyn Conn + Send + Sync>, _> = match role {
                    Role::Controller => agent.dial(cancel, username, password).await.map(|conn| conn as _),
                    Role::Host => agent.accept(cancel, username, password).await.map(|conn| conn as _),
                };
                let conn: Arc<dyn Conn + Send + Sync> = result.map_err(|error| {
                    diagnostics.fail(IceFailed.code(), agent_error(&error));
                    IceFailed
                })?;
                Ok::<_, NativeFallbackReason>(conn)
            };
            tokio::pin!(connect);
            if !relays.is_empty() {
                tokio::select! {
                    result = &mut connect => return result,
                    _ = tokio::time::sleep(DIRECT_CHECK_WINDOW) => add_remote_candidates(agent, relays, diagnostics)?,
                }
            }
            connect.await
        })
        .await
        .map_err(|_| IceTimeout)??;
        let pair = agent.get_selected_candidate_pair().ok_or(IceFailed)?;
        let local_relay = pair.local.candidate_type() == CandidateType::Relay;
        let relayed = local_relay || pair.remote.candidate_type() == CandidateType::Relay;
        let path = IcePathStats {
            protocol: "udp".into(),
            relay_protocol: local_relay.then(|| "udp".into()),
            local_relay: Some(local_relay),
            local_scope: address_scope(pair.local.addr().ip()),
            remote_scope: address_scope(pair.remote.addr().ip()),
            relayed,
            rtt_ms: 0.0,
        };
        if let Ok(locals) = agent.get_local_candidates().await {
            let selected = pair.local.id();
            let diagnostics = diagnostics.clone();
            tokio::spawn(async move {
                for candidate in locals {
                    if candidate.candidate_type() == CandidateType::Relay
                        && candidate.id() != selected
                        && let Err(error) = candidate.close().await
                        && !matches!(error, webrtc_ice::Error::ErrClosed)
                    {
                        diagnostics.note("ice_unused_relay_close", agent_error(&error));
                    }
                }
            });
        }
        Ok((conn, path))
    }
}

async fn forward_datagrams(
    conn: &(dyn Conn + Send + Sync),
    deliver: mpsc::Sender<Datagram>,
    mut transmit: mpsc::Receiver<Datagram>,
    diagnostics: NativeDiagnostics,
) {
    tokio::select! {
        _ = deliver.closed() => {}
        _ = async {
            // AgentConn::recv requires room for a complete datagram.
            let mut buffer = vec![0u8; 65_536];
            let mut failures = ForwardFailures::default();
            loop {
                let error = match conn.recv(&mut buffer).await {
                    Ok(size) => {
                        failures = ForwardFailures::default();
                        // An empty UDP datagram is not EOF.
                        if (1..=MTU).contains(&size) {
                            match deliver.try_reserve() {
                                Ok(slot) => {
                                    if let Some(packet) = Datagram::copy_from_slice(&buffer[..size]) {
                                        slot.send(packet);
                                    }
                                }
                                Err(mpsc::error::TrySendError::Closed(_)) => break,
                                Err(mpsc::error::TrySendError::Full(_)) => {}
                            }
                        }
                        continue;
                    }
                    Err(error) => error,
                };
                if ice_receive_closed(&error) {
                    diagnostics.fail("ice_receive_closed", conn_error(&error));
                    break;
                }
                if forwarding_error(&mut failures, &diagnostics, "ice_receive", conn_error(&error)).await {
                    break;
                }
            }
        } => {}
        _ = async {
            let mut failures = ForwardFailures::default();
            while let Some(packet) = transmit.recv().await {
                let packet = packet.as_ref();
                let error = match conn.send(packet).await {
                    // TURN returns the full Send Indication or ChannelData wire
                    // length. Direct UDP returns the payload length.
                    Ok(sent) if sent >= packet.len() => {
                        failures = ForwardFailures::default();
                        continue;
                    }
                    Ok(sent) => format!("sent {sent} of {} datagram bytes", packet.len()),
                    Err(error) if ice_receive_closed(&error) => {
                        diagnostics.fail("ice_send_closed", conn_error(&error));
                        break;
                    }
                    Err(error) => conn_error(&error),
                };
                if forwarding_error(&mut failures, &diagnostics, "ice_send", error).await {
                    break;
                }
            }
        } => {}
    }
    diagnostics.note("ice_bridge_stopped", "ICE forwarding ended");
}

async fn forwarding_error(
    failures: &mut ForwardFailures,
    diagnostics: &NativeDiagnostics,
    code: &'static str,
    error: String,
) -> bool {
    if failures.record(Instant::now()) {
        diagnostics.fail(
            code,
            format!("{} consecutive failures; {error}", failures.count),
        );
        return true;
    }
    if failures.count == 1 {
        diagnostics.note(code, error);
    }
    tokio::time::sleep(FORWARD_ERROR_DELAY).await;
    false
}

fn add_remote_candidates(
    agent: &Agent,
    candidates: &[UdpCandidate],
    diagnostics: &NativeDiagnostics,
) -> Result<(), NativeFallbackReason> {
    for candidate in candidates {
        agent.add_remote_candidate(candidate).map_err(|error| {
            diagnostics.fail(
                "ice_failed",
                format!("Agent::add_remote_candidate: {}", agent_error(&error)),
            );
            NativeFallbackReason::IceFailed
        })?;
    }
    Ok(())
}

fn select_candidates(
    candidates: impl IntoIterator<Item = UdpCandidate>,
    lan: bool,
    loopback: bool,
) -> Vec<UdpCandidate> {
    let mut candidates: Vec<_> = candidates
        .into_iter()
        .filter_map(|candidate| {
            let kind = match candidate.candidate_type() {
                CandidateType::Relay => 0,
                CandidateType::ServerReflexive => 1,
                CandidateType::Host => 2,
                _ => return None,
            };
            let address = candidate.addr();
            (candidate.network_type().is_udp()
                && candidate.component() == 1
                && address.port() != 0
                && !address.ip().is_unspecified()
                && !address.ip().is_multicast()
                && (loopback || !address.ip().is_loopback()))
            .then_some((kind, candidate))
        })
        .collect();
    candidates.sort_by_key(|(kind, candidate)| {
        (
            if lan { 0 } else { *kind },
            !candidate.addr().ip().is_loopback(),
            Reverse(candidate.priority()),
        )
    });
    let mut counts = [0; 3];
    let limits = [4, 4, if lan { 8 } else { ROUTED_HOST_LIMIT }];
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter_map(|(kind, candidate)| {
            if counts[kind] == limits[kind] || !seen.insert((kind, candidate.addr())) {
                return None;
            }
            counts[kind] += 1;
            Some(candidate)
        })
        .collect()
}

async fn routed_host_filter(net: &Arc<Net>, loopback: bool) -> IpFilterFn {
    async fn routed_ip(bind: SocketAddr, destination: SocketAddr) -> Option<IpAddr> {
        let socket = UdpSocket::bind(bind).await.ok()?;
        // UDP connect asks the OS for a source address without sending a packet.
        socket.connect(destination).await.ok()?;
        Some(socket.local_addr().ok()?.ip())
    }

    let (v4, v6) = if net.is_virtual() {
        (None, None)
    } else {
        tokio::join!(
            routed_ip(
                SocketAddr::from(([0; 4], 0)),
                SocketAddr::from(([192, 0, 2, 1], 9))
            ),
            routed_ip(
                SocketAddr::from(([0; 8], 0)),
                SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1], 9))
            ),
        )
    };
    let mut ips: Vec<_> = local_interfaces(net, &None, &None, &NETWORKS, loopback)
        .await
        .into_iter()
        .filter(|ip| match ip {
            IpAddr::V4(address) => !address.is_link_local(),
            IpAddr::V6(address) => !address.is_unicast_link_local(),
        })
        .collect();
    ips.sort_by_key(|ip| {
        (
            !ip.is_loopback(),
            Some(*ip) != v4 && Some(*ip) != v6,
            ip.is_ipv6(),
            *ip,
        )
    });
    ips.truncate(ROUTED_HOST_LIMIT);
    Box::new(move |ip| ips.contains(&ip))
}

fn address_scope(address: IpAddr) -> String {
    if address.is_loopback() {
        return "loopback".into();
    }
    match address {
        IpAddr::V4(address) if address.is_private() || address.is_link_local() => "private",
        IpAddr::V6(address) if address.is_unique_local() || address.is_unicast_link_local() => {
            "private"
        }
        _ => "public",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    };

    use nexdesk_media::IceServer;
    use nexdesk_transport::StreamId;
    use stun::{
        attributes::ATTR_XOR_PEER_ADDRESS,
        error_code::{CODE_FORBIDDEN, CODE_STALE_NONCE, ErrorCodeAttribute},
        message::{
            CLASS_ERROR_RESPONSE, CLASS_REQUEST, Getter, METHOD_CREATE_PERMISSION, Message,
            MessageType,
        },
    };
    use tokio::sync::Mutex;
    use turn::{
        auth::StaticAuthHandler,
        client::{Client, ClientConfig},
        proto::peeraddr::PeerAddress,
        relay::relay_static::RelayAddressGeneratorStatic,
        server::{
            Server,
            config::{ConnConfig, ServerConfig},
        },
    };
    use webrtc_util::vnet::{
        net::NetConfig,
        router::{Router, RouterConfig},
    };

    use super::*;
    use crate::pairing::{AccessCode, ClientPairing, HostPairing, PairingScope};

    #[test]
    fn forwarding_error_bursts_allow_recovery_and_only_terminate_after_the_budget() {
        let start = Instant::now();
        let mut failures = ForwardFailures::default();
        for tenth in 0..=50 {
            assert!(!failures.record(start + Duration::from_millis(tenth * 100)));
        }
        // A successful datagram ends the failure streak.
        failures = ForwardFailures::default();
        let next = start + Duration::from_secs(6);
        assert!(!failures.record(next));
        assert!(!failures.record(next + FORWARD_ERROR_BUDGET - Duration::from_millis(1)));
        assert!(failures.record(next + FORWARD_ERROR_BUDGET));
        assert!(ice_receive_closed(
            &std::io::Error::from(ErrorKind::UnexpectedEof).into()
        ));
        assert!(ice_receive_closed(
            &std::io::Error::other("Conn is closed").into()
        ));
        assert!(!ice_receive_closed(
            &std::io::Error::from(ErrorKind::TimedOut).into()
        ));
    }

    fn exporters() -> (NativeSessionKey, NativeSessionKey) {
        let code = AccessCode::parse(b"N5x8M2").unwrap();
        let host = HostPairing::enroll(&code).unwrap();
        let (client, request) = ClientPairing::start_in(code, PairingScope::Directory).unwrap();
        let (pending, challenge) = host.start_in(request, PairingScope::Directory).unwrap();
        let controller = client
            .authenticate(challenge, Some(host.identity()))
            .unwrap();
        let client_key = controller.native_session_key().unwrap();
        let (sealed, _) = controller.seal("fixture").unwrap();
        let host_key = pending
            .authenticate(sealed.split().0)
            .unwrap()
            .native_session_key()
            .unwrap();
        assert_eq!(host_key.session_id, client_key.session_id);
        assert!(host_key.master.as_ref() == client_key.master.as_ref());
        (host_key, client_key)
    }

    async fn link(path: IceOptions, relayed: bool) {
        let (host, client) = tokio::join!(
            PendingNative::gather(path.clone(), true),
            PendingNative::gather(path, true),
        );
        let (host, client) = (host.unwrap(), client.unwrap());
        let host_offer = host.candidates.clone();
        let client_offer = client.candidates.clone();
        let (host_key, client_key) = exporters();
        let (host, client) = tokio::join!(
            host.connect(client_offer, host_key, Role::Host),
            client.connect(host_offer, client_key, Role::Controller),
        );
        let (host, client) = (host.unwrap(), client.unwrap());
        assert_eq!(host.path.relayed, relayed);
        assert_eq!(client.path.relayed, relayed);
        let expected_bps = if relayed { 12_000_000 } else { 20_000_000 };
        assert_eq!(host.endpoint.stats().target_bps, expected_bps);
        assert_eq!(client.endpoint.stats().target_bps, expected_bps);
        let mut received = host.endpoint.open_stream(StreamId::ControlInput).unwrap();
        let send = client.endpoint.open_stream(StreamId::ControlInput).unwrap();
        send.send(b"authenticated control record".to_vec())
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), received.recv())
                .await
                .unwrap()
                .as_deref(),
            Some(b"authenticated control record".as_slice()),
        );
        host.endpoint.send_audio(vec![1, 2, 3]).unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), client.endpoint.recv_audio())
                .await
                .unwrap(),
            Some(vec![1, 2, 3]),
        );
        tokio::time::timeout(Duration::from_secs(3), async {
            while host.endpoint.stats().audio_packets_sent != 1
                || client.endpoint.stats().audio_packets_received != 1
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        tokio::join!(host.close(), client.close());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn opts_into_an_authenticated_direct_nmp_path() {
        link(IceOptions::Lan, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn routes_authenticated_nmp_through_udp_turn() {
        let (server, options) = turn_fixture(
            Arc::new(Net::new(None)),
            SocketAddr::from(([127, 0, 0, 1], 0)),
            true,
        )
        .await;
        link(options, true).await;
        server.close().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn relay_gather_captures_turn_rejection() {
        crate::NativeIceLog::install_if_unset();
        crate::NativeIceLog::install_if_unset();
        let (server, mut options) = turn_fixture(
            Arc::new(Net::new(None)),
            SocketAddr::from(([127, 0, 0, 1], 0)),
            true,
        )
        .await;
        if let IceOptions::Routed { servers, .. } = &mut options {
            servers[0].password = "incorrect-fixture-password".into();
        }
        let diagnostics = NativeDiagnostics::default();
        assert!(matches!(
            PendingNative::gather_with_diagnostics(options, true, diagnostics.clone()).await,
            Err(NativeFallbackReason::LocalGatherFailed)
        ));
        let last = diagnostics.latest().unwrap();
        assert_eq!(last.code, "local_gather_failed");
        assert_eq!(last.detail, "Allocate error response (401 Unauthorized)");
        server.close().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn turn_bridge_sustains_bidirectional_video_rate() {
        const SECONDS: u64 = 22;
        const PACKET: usize = MTU;
        const TICK: Duration = Duration::from_millis(20);

        async fn transmit_rate(sender: mpsc::Sender<Datagram>, mbps: usize) {
            let mut clock = tokio::time::interval(TICK);
            let ticks_per_second = 50;
            let datagrams = mbps * 1_000_000 / (8 * ticks_per_second * PACKET);
            for _ in 0..SECONDS * ticks_per_second as u64 {
                clock.tick().await;
                for _ in 0..datagrams {
                    let packet = Datagram::copy_from_slice(&[0x42; PACKET]).unwrap();
                    if sender.send(packet).await.is_err() {
                        return;
                    }
                }
            }
            // Keep the bridge alive while both sides finish receiving.
            sender.closed().await;
        }

        async fn received_mbps(mut recv: mpsc::Receiver<Datagram>) -> f64 {
            let mut bytes = 0;
            let window = Duration::from_secs(SECONDS);
            let result = tokio::time::timeout(window, async {
                while let Some(packet) = recv.recv().await {
                    bytes += packet.as_ref().len();
                }
            })
            .await;
            assert!(
                result.is_err(),
                "TURN bridge exited during bidirectional load"
            );
            bytes as f64 * 8.0 / (window.as_secs_f64() * 1_000_000.0)
        }

        let (server, options) = turn_fixture(
            Arc::new(Net::new(None)),
            SocketAddr::from(([127, 0, 0, 1], 0)),
            true,
        )
        .await;
        let (host, client) = tokio::join!(
            PendingNative::gather(options.clone(), true),
            PendingNative::gather(options, true),
        );
        let (host, client) = (host.unwrap(), client.unwrap());
        let (host_path, client_path) = tokio::join!(
            host.select_path(client.candidates.clone(), Role::Host),
            client.select_path(host.candidates.clone(), Role::Controller),
        );
        let (host_conn, host_path) = host_path.unwrap();
        let (client_conn, client_path) = client_path.unwrap();
        assert!(host_path.relayed && client_path.relayed);
        let (host_rx, to_host) = mpsc::channel(512);
        let (client_rx, to_client) = mpsc::channel(512);
        let (host_tx, from_host) = mpsc::channel(64);
        let (client_tx, from_client) = mpsc::channel(64);
        let host_diagnostics = host.diagnostics().clone();
        let client_diagnostics = client.diagnostics().clone();
        let bridges = tokio::spawn(async move {
            tokio::join!(
                forward_datagrams(&*host_conn, host_rx, from_host, host_diagnostics),
                forward_datagrams(&*client_conn, client_rx, from_client, client_diagnostics),
            );
        });
        let traffic = tokio::spawn(async move {
            tokio::join!(transmit_rate(host_tx, 20), transmit_rate(client_tx, 12));
        });
        let (host_mbps, client_mbps) =
            tokio::join!(received_mbps(to_host), received_mbps(to_client));
        traffic.abort();
        tokio::time::timeout(Duration::from_secs(2), bridges)
            .await
            .unwrap()
            .unwrap();
        assert!(host.diagnostics().latest().is_none());
        assert!(client.diagnostics().latest().is_none());
        assert_eq!(server.get_allocations_info(None).await.unwrap().len(), 2);
        println!("TURN bridge over {SECONDS}s: {client_mbps:.2}/{host_mbps:.2} Mbps");
        assert!(host_mbps >= 10.0 && client_mbps >= 17.0);
        tokio::join!(host.close(), client.close());
        server.close().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn routed_native_uses_turn_with_many_unreachable_host_candidates() {
        let turn_address = SocketAddr::from(([203, 0, 113, 1], 3478));
        let blackout = Arc::new(AtomicBool::new(false));
        let virtual_net = |static_ips| {
            Arc::new(Net::new(Some(NetConfig {
                static_ips,
                ..Default::default()
            })))
        };
        let turn_net = virtual_net(vec![turn_address.ip().to_string()]);
        let host_ips: Vec<_> = (10..18).map(|id| format!("192.0.2.{id}")).collect();
        let client_ips: Vec<_> = (20..28).map(|id| format!("198.51.100.{id}")).collect();
        let host_net = virtual_net(host_ips.clone());
        let client_net = virtual_net(client_ips.clone());
        let router = Arc::new(Mutex::new(
            Router::new(RouterConfig {
                cidr: "0.0.0.0/0".into(),
                ..Default::default()
            })
            .unwrap(),
        ));
        for net in [&turn_net, &host_net, &client_net] {
            let nic = net.get_nic().unwrap();
            router.lock().await.add_net(nic.clone()).await.unwrap();
            nic.lock().await.set_router(router.clone()).await.unwrap();
        }
        {
            let mut router = router.lock().await;
            let blackout = blackout.clone();
            // Permit only traffic to the TURN listener and between allocations.
            // Direct and peer-reflexive host routes cannot work on this WAN.
            router
                .add_chunk_filter(Box::new(move |chunk| {
                    let source = chunk.source_addr();
                    let destination = chunk.destination_addr();
                    !blackout.load(Relaxed)
                        && (source == turn_address
                            || destination == turn_address
                            || source.ip() == turn_address.ip()
                                && destination.ip() == turn_address.ip())
                }))
                .await;
            router.start().await.unwrap();
        }
        let (server, options) = turn_fixture(turn_net, turn_address, false).await;
        let abandoned = PendingNative::gather_on(
            options.clone(),
            false,
            host_net.clone(),
            NativeDiagnostics::default(),
        )
        .await
        .unwrap();
        assert_eq!(server.get_allocations_info(None).await.unwrap().len(), 1);
        abandoned.close().await;
        wait_for_allocations(&server, 0).await;
        let (host, client) = tokio::join!(
            PendingNative::gather_on(
                options.clone(),
                false,
                host_net,
                NativeDiagnostics::default()
            ),
            PendingNative::gather_on(options, false, client_net, NativeDiagnostics::default()),
        );
        let (host, client) = (host.unwrap(), client.unwrap());
        let agents = [host.lease.agent.clone(), client.lease.agent.clone()];
        for agent in &agents {
            let local = agent.get_local_candidates().await.unwrap();
            assert_eq!(
                local
                    .iter()
                    .filter(|candidate| candidate.candidate_type() == CandidateType::Host)
                    .count(),
                ROUTED_HOST_LIMIT
            );
        }
        let host_offer =
            offer_with_unreachable_hosts(host.candidates.clone(), &host_ips[ROUTED_HOST_LIMIT..]);
        let client_offer = offer_with_unreachable_hosts(
            client.candidates.clone(),
            &client_ips[ROUTED_HOST_LIMIT..],
        );
        let (host_key, client_key) = exporters();
        let start = tokio::time::Instant::now();
        let (host, client) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(
                host.connect(client_offer, host_key, Role::Host),
                client.connect(host_offer, client_key, Role::Controller),
            )
        })
        .await
        .expect("TURN must connect before the fallback deadline");
        let (host, client) = (host.unwrap(), client.unwrap());
        println!(
            "Mixed-candidate Native UDP TURN connected in {} ms",
            start.elapsed().as_millis()
        );
        assert!(host.path.relayed && client.path.relayed);
        assert_eq!(host.path.relay_protocol.as_deref(), Some("udp"));
        assert_eq!(client.path.relay_protocol.as_deref(), Some("udp"));
        for agent in &agents {
            assert_eq!(
                agent
                    .get_remote_candidates_stats()
                    .await
                    .iter()
                    .filter(|candidate| candidate.candidate_type == CandidateType::Host)
                    .count(),
                ROUTED_HOST_LIMIT
            );
        }
        let mut receive = host.endpoint.open_stream(StreamId::ControlInput).unwrap();
        let send = client.endpoint.open_stream(StreamId::ControlInput).unwrap();
        send.send(vec![42]).await.unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), receive.recv())
                .await
                .unwrap(),
            Some(vec![42])
        );
        let mut diagnostics = client
            .endpoint
            .open_stream(StreamId::Collaboration)
            .unwrap();
        let reply = host.endpoint.open_stream(StreamId::Collaboration).unwrap();
        blackout.store(true, Relaxed);
        send.send(vec![43]).await.unwrap();
        reply.send(vec![44]).await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(!host.endpoint.is_closed() && !client.endpoint.is_closed());
        blackout.store(false, Relaxed);
        let messages = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(receive.recv(), diagnostics.recv())
        })
        .await
        .expect("both reliable streams must recover on the original UDP TURN path");
        assert_eq!(messages, (Some(vec![43]), Some(vec![44])));
        assert!(host.endpoint.stats().reliable_retransmits > 0);
        assert!(client.endpoint.stats().reliable_retransmits > 0);
        assert_eq!(server.get_allocations_info(None).await.unwrap().len(), 2);
        tokio::join!(host.close(), client.close());
        wait_for_allocations(&server, 0).await;
        server.close().await.unwrap();
        router.lock().await.stop().await.unwrap();
    }

    fn offer_with_unreachable_hosts(
        mut offer: NativeCandidates,
        addresses: &[String],
    ) -> NativeCandidates {
        // Simulate a peer that still advertises all its interfaces ahead of TURN.
        offer.candidates.splice(
            0..0,
            addresses
                .iter()
                .enumerate()
                .map(|(index, ip)| format!("{index} 1 udp 2130706431 {ip} 9000 typ host")),
        );
        offer
    }

    async fn wait_for_allocations(server: &Server, wanted: usize) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while server.get_allocations_info(None).await.unwrap().len() != wanted {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("TURN must release allocations before the server stops");
    }

    // turn::Server passes its shared listener to each Allocation. Its
    // Allocation::close calls close on that listener as well as the relay
    // socket. Session teardown must leave the test server available.
    struct SharedTurnListener {
        socket: Arc<dyn Conn + Send + Sync>,
        audit: Option<Arc<PermissionAudit>>,
    }

    struct PermissionAudit {
        blocked: IpAddr,
        ignore_probe: AtomicBool,
        healthy_requests: AtomicUsize,
        blocked_requests: std::sync::Mutex<std::collections::HashSet<[u8; 12]>>,
        poisoned_batches: AtomicUsize,
        stale_nonces: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl Conn for SharedTurnListener {
        async fn connect(&self, addr: SocketAddr) -> Result<(), webrtc_util::Error> {
            self.socket.connect(addr).await
        }

        async fn recv(&self, buf: &mut [u8]) -> Result<usize, webrtc_util::Error> {
            self.socket.recv(buf).await
        }

        async fn recv_from(
            &self,
            buf: &mut [u8],
        ) -> Result<(usize, SocketAddr), webrtc_util::Error> {
            loop {
                let (size, from) = self.socket.recv_from(buf).await?;
                let Some(audit) = &self.audit else {
                    return Ok((size, from));
                };
                let mut message = Message::new();
                if message.unmarshal_binary(&buf[..size]).is_err()
                    || message.typ != MessageType::new(METHOD_CREATE_PERMISSION, CLASS_REQUEST)
                {
                    return Ok((size, from));
                }
                let mut peers = message
                    .attributes
                    .0
                    .iter()
                    .filter(|attr| attr.typ == ATTR_XOR_PEER_ADDRESS)
                    .filter_map(|attr| {
                        let mut copy = Message::new();
                        copy.transaction_id = message.transaction_id;
                        copy.add(ATTR_XOR_PEER_ADDRESS, &attr.value);
                        let mut peer = PeerAddress::default();
                        peer.get_from(&copy).ok()?;
                        Some(peer.ip)
                    });
                let denied = peers.clone().any(|ip| ip == audit.blocked);
                if !denied {
                    audit.healthy_requests.fetch_add(1, Relaxed);
                    return Ok((size, from));
                }
                // The TURN transaction can retransmit after ICE abandons its
                // await. Only a new transaction indicates a new renewal.
                audit
                    .blocked_requests
                    .lock()
                    .unwrap()
                    .insert(message.transaction_id.0);
                if peers.any(|ip| ip != audit.blocked) {
                    audit.poisoned_batches.fetch_add(1, Relaxed);
                }
                if !audit.ignore_probe.load(Relaxed) {
                    let mut reply = Message::new();
                    reply
                        .build(&[
                            Box::new(message.transaction_id),
                            Box::new(MessageType::new(
                                METHOD_CREATE_PERMISSION,
                                CLASS_ERROR_RESPONSE,
                            )),
                            Box::new(ErrorCodeAttribute {
                                code: CODE_FORBIDDEN,
                                reason: vec![],
                            }),
                        ])
                        .unwrap();
                    self.socket.send_to(&reply.raw, from).await?;
                }
            }
        }

        async fn send(&self, buf: &[u8]) -> Result<usize, webrtc_util::Error> {
            self.socket.send(buf).await
        }

        async fn send_to(&self, buf: &[u8], addr: SocketAddr) -> Result<usize, webrtc_util::Error> {
            if let Some(audit) = &self.audit {
                let mut message = Message::new();
                let mut error = ErrorCodeAttribute::default();
                if message.unmarshal_binary(buf).is_ok()
                    && message.typ.class == CLASS_ERROR_RESPONSE
                    && error.get_from(&message).is_ok()
                    && error.code == CODE_STALE_NONCE
                {
                    audit.stale_nonces.fetch_add(1, Relaxed);
                }
            }
            self.socket.send_to(buf, addr).await
        }

        fn local_addr(&self) -> Result<SocketAddr, webrtc_util::Error> {
            self.socket.local_addr()
        }

        fn remote_addr(&self) -> Option<SocketAddr> {
            self.socket.remote_addr()
        }

        async fn close(&self) -> Result<(), webrtc_util::Error> {
            Ok(())
        }

        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }
    }

    async fn turn_fixture(
        net: Arc<Net>,
        address: SocketAddr,
        relay_only: bool,
    ) -> (Server, IceOptions) {
        turn_fixture_with_audit(net, address, relay_only, None).await
    }

    async fn turn_fixture_with_audit(
        net: Arc<Net>,
        address: SocketAddr,
        relay_only: bool,
        audit: Option<Arc<PermissionAudit>>,
    ) -> (Server, IceOptions) {
        let conn = net.bind(address).await.unwrap();
        let address = conn.local_addr().unwrap();
        let realm = "nexdesk.test";
        let username = "relay-fixture";
        let password = "ephemeral-turn-test";
        let server = Server::new(ServerConfig {
            conn_configs: vec![ConnConfig {
                conn: Arc::new(SharedTurnListener {
                    socket: conn,
                    audit,
                }),
                relay_addr_generator: Box::new(RelayAddressGeneratorStatic {
                    relay_address: address.ip(),
                    address: address.ip().to_string(),
                    net,
                }),
            }],
            realm: realm.into(),
            auth_handler: Arc::new(
                StaticAuthHandler::new(BTreeMap::from([(username.into(), password.into())]))
                    .unwrap(),
            ),
            channel_bind_timeout: Duration::from_secs(30),
            alloc_close_notify: None,
        })
        .await
        .unwrap();
        (
            server,
            IceOptions::Routed {
                servers: vec![IceServer {
                    urls: vec![format!("turn:{address}?transport=udp")],
                    username: username.into(),
                    password: password.into(),
                }],
                relay_only,
            },
        )
    }

    #[tokio::test(start_paused = true)]
    async fn turn_permission_survives_cancelled_ice_probe_and_nonce_rotation() {
        let turn_address: SocketAddr = "203.0.113.5:3478".parse().unwrap();
        let peer_address: SocketAddr = "198.51.100.5:5400".parse().unwrap();
        let client_address: SocketAddr = "192.0.2.5:0".parse().unwrap();
        let blocked: SocketAddr = "192.0.2.250:5400".parse().unwrap();
        let network = |address: SocketAddr| {
            Arc::new(Net::new(Some(NetConfig {
                static_ips: vec![address.ip().to_string()],
                ..NetConfig::default()
            })))
        };
        let server_net = network(turn_address);
        let peer_net = network(peer_address);
        let client_net = network(client_address);
        let router = Arc::new(Mutex::new(
            Router::new(RouterConfig {
                cidr: "0.0.0.0/0".into(),
                ..RouterConfig::default()
            })
            .unwrap(),
        ));
        for net in [&server_net, &peer_net, &client_net] {
            let nic = net.get_nic().unwrap();
            router.lock().await.add_net(nic.clone()).await.unwrap();
            nic.lock().await.set_router(router.clone()).await.unwrap();
        }
        router.lock().await.start().await.unwrap();
        let audit = Arc::new(PermissionAudit {
            blocked: blocked.ip(),
            ignore_probe: AtomicBool::new(true),
            healthy_requests: AtomicUsize::new(0),
            blocked_requests: Default::default(),
            poisoned_batches: AtomicUsize::new(0),
            stale_nonces: AtomicUsize::new(0),
        });
        let (server, options) =
            turn_fixture_with_audit(server_net, turn_address, true, Some(audit.clone())).await;
        let IceOptions::Routed { mut servers, .. } = options else {
            unreachable!()
        };
        let credentials = servers.pop().unwrap();
        let client = Client::new(ClientConfig {
            stun_serv_addr: String::new(),
            turn_serv_addr: turn_address.to_string(),
            username: credentials.username,
            password: credentials.password,
            realm: String::new(),
            software: String::new(),
            rto_in_ms: 200,
            conn: client_net.bind(client_address).await.unwrap(),
            vnet: Some(client_net.clone()),
        })
        .await
        .unwrap();
        client.listen().await.unwrap();
        let relay = client.allocate().await.unwrap();
        let relay_address = relay.local_addr().unwrap();
        let peer = peer_net.bind(peer_address).await.unwrap();
        let mut buffer = [0; MTU];
        relay.send_to(b"open", peer_address).await.unwrap();
        tokio::time::timeout(Duration::from_secs(1), peer.recv_from(&mut buffer))
            .await
            .unwrap()
            .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(75), relay.send_to(b"probe", blocked))
                .await
                .is_err()
        );
        assert_eq!(audit.blocked_requests.lock().unwrap().len(), 1);
        audit.ignore_probe.store(false, Relaxed);

        // Keep the peer receive-only. CreatePermission must renew it even
        // after the initial ChannelBind and the original nonce expire.
        for cycle in 1..=32u8 {
            let previous = audit.healthy_requests.load(Relaxed);
            tokio::time::advance(Duration::from_secs(121)).await;
            tokio::time::timeout(Duration::from_secs(2), async {
                while audit.healthy_requests.load(Relaxed) <= previous {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("periodic refresh must still target the confirmed peer");
            peer.send_to(&[cycle], relay_address).await.unwrap();
            let (size, from) =
                tokio::time::timeout(Duration::from_secs(2), relay.recv_from(&mut buffer))
                    .await
                    .expect("peer permission expired")
                    .unwrap();
            assert_eq!(from, peer_address);
            assert_eq!(&buffer[..size], &[cycle]);
        }
        assert_eq!(audit.poisoned_batches.load(Relaxed), 0);
        assert_eq!(audit.blocked_requests.lock().unwrap().len(), 1);
        assert!(
            audit.stale_nonces.load(Relaxed) > 0,
            "test must exercise 438"
        );
        println!("TURN permission renewed across 32 cycles and a 438 nonce rotation");
        relay.close().await.unwrap();
        client.close().await.unwrap();
        server.close().await.unwrap();
        router.lock().await.stop().await.unwrap();
    }

    #[tokio::test]
    async fn wan_ice_prefers_a_working_direct_path_and_closes_unused_turn_allocations() {
        let turn_address: SocketAddr = "203.0.113.6:3478".parse().unwrap();
        let network = |address: &str| {
            Arc::new(Net::new(Some(NetConfig {
                static_ips: vec![address.to_owned()],
                ..NetConfig::default()
            })))
        };
        let (turn_net, first, second) = (
            network("203.0.113.6"),
            network("192.0.2.6"),
            network("198.51.100.6"),
        );
        let router = Arc::new(Mutex::new(
            Router::new(RouterConfig {
                cidr: "0.0.0.0/0".into(),
                ..RouterConfig::default()
            })
            .unwrap(),
        ));
        for net in [&turn_net, &first, &second] {
            let nic = net.get_nic().unwrap();
            router.lock().await.add_net(nic.clone()).await.unwrap();
            nic.lock().await.set_router(router.clone()).await.unwrap();
        }
        router.lock().await.start().await.unwrap();
        let (server, mut options) = turn_fixture(turn_net, turn_address, false).await;
        let IceOptions::Routed { servers, .. } = &mut options else {
            unreachable!()
        };
        servers[0].urls.push(format!("stun:{turn_address}"));
        let (host, client) = tokio::join!(
            PendingNative::gather_on(options.clone(), false, first, NativeDiagnostics::default()),
            PendingNative::gather_on(options, false, second, NativeDiagnostics::default()),
        );
        let (host, client) = (host.unwrap(), client.unwrap());
        let offer = |peer: &PendingNative| {
            let mut offer = peer.candidates.clone();
            offer.candidates.retain(|line| !line.contains(" typ host"));
            assert!(
                offer
                    .candidates
                    .iter()
                    .any(|line| line.contains(" typ srflx"))
            );
            assert!(
                offer
                    .candidates
                    .iter()
                    .any(|line| line.contains(" typ relay"))
            );
            offer
        };
        let (host_offer, client_offer) = (offer(&host), offer(&client));
        wait_for_allocations(&server, 2).await;
        let (host_key, client_key) = exporters();
        let (host, client) = tokio::join!(
            host.connect(client_offer, host_key, Role::Host),
            client.connect(host_offer, client_key, Role::Controller),
        );
        let (host, client) = (host.unwrap(), client.unwrap());
        assert!(!host.path.relayed && !client.path.relayed);
        wait_for_allocations(&server, 0).await;
        client.endpoint.send_input(vec![42]).unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), host.endpoint.recv_input())
                .await
                .unwrap(),
            Some(vec![42])
        );
        tokio::join!(host.close(), client.close());
        server.close().await.unwrap();
        router.lock().await.stop().await.unwrap();
    }
}
