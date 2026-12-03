//! Bounded, on-link discovery of NexDesk LAN receivers. Discovery conveys no identity or grant.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    time::Duration,
};

use nexdesk_platform::network::{PrivateSubnet, private_ipv4_subnets};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;
use tokio::{
    net::UdpSocket,
    task::{JoinSet, spawn_blocking},
    time::{Instant, sleep_until, timeout_at},
};

pub const DISCOVERY_PORT: u16 = 53981;
const HEADER: &[u8; 5] = b"NXDL\x01";
const WIRE_SIZE: usize = 36;
const PROBE: u8 = 1;
const OFFER: u8 = 2;
const MAX_INTERFACES: usize = 8;
const MAX_DEVICES: usize = 32;
const MAX_PACKETS_PER_SCAN: usize = 96;
const SCAN_TIME: Duration = Duration::from_millis(750);
const REPLY_BUDGET: u16 = 32;

type Packet = [u8; WIRE_SIZE];
type Nonce = [u8; 16];

#[derive(Clone, Copy)]
pub struct Advertisement {
    tag: [u8; 4],
    system: System,
    version: [u16; 3],
}

impl Advertisement {
    pub fn new(version: &str) -> io::Result<Self> {
        let mut tag = [0; 4];
        random(&mut tag)?;
        let system = match std::env::consts::OS {
            "windows" => System::Windows,
            "macos" => System::MacOs,
            "linux" => System::Linux,
            _ => return Err(io::Error::other("unknown desktop platform")),
        };
        let version = version.split(['-', '+']).next().unwrap_or_default();
        let mut components = version.split('.');
        let version = std::array::from_fn(|_| {
            components
                .next()
                .and_then(|part| part.parse().ok())
                .unwrap_or_default()
        });
        Ok(Self {
            tag,
            system,
            version,
        })
    }

    pub fn label(self) -> String {
        format!("NexDesk-{:08X}", u32::from_be_bytes(self.tag))
    }

    fn reply(self, nonce: Nonce, port: u16) -> Packet {
        let mut packet = packet(OFFER, nonce);
        packet[22..26].copy_from_slice(&self.tag);
        packet[26..28].copy_from_slice(&port.to_be_bytes());
        packet[28] = self.system as u8;
        for (part, value) in packet[29..35].chunks_exact_mut(2).zip(self.version) {
            part.copy_from_slice(&value.to_be_bytes());
        }
        packet
    }
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum System {
    Windows = 1,
    MacOs = 2,
    Linux = 3,
}

impl System {
    fn parse(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Windows),
            2 => Some(Self::MacOs),
            3 => Some(Self::Linux),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::MacOs => "macos",
            Self::Linux => "linux",
        }
    }
}

#[derive(Serialize)]
pub struct DiscoveredDevice {
    pub address: Ipv4Addr,
    pub port: u16,
    pub label: String,
    pub os: &'static str,
    pub version: String,
}

#[derive(Serialize)]
#[serde(tag = "status", content = "devices", rename_all = "snake_case")]
pub enum ScanResult {
    Ready(Vec<DiscoveredDevice>),
    NoInterface,
    Unavailable,
    Disabled,
}

fn random(bytes: &mut [u8]) -> io::Result<()> {
    SystemRandom::new()
        .fill(bytes)
        .map_err(|_| io::Error::other("discovery randomness unavailable"))
}

fn packet(kind: u8, nonce: Nonce) -> Packet {
    let mut packet = [0; WIRE_SIZE];
    packet[..5].copy_from_slice(HEADER);
    packet[5] = kind;
    packet[6..22].copy_from_slice(&nonce);
    packet
}

fn read_probe(bytes: &[u8]) -> Option<Nonce> {
    if bytes.len() != WIRE_SIZE
        || &bytes[..5] != HEADER
        || bytes[5] != PROBE
        || bytes[22..].iter().any(|byte| *byte != 0)
    {
        return None;
    }
    bytes[6..22].try_into().ok()
}

fn read_offer(bytes: &[u8], nonce: &Nonce, address: Ipv4Addr) -> Option<DiscoveredDevice> {
    if bytes.len() != WIRE_SIZE
        || &bytes[..5] != HEADER
        || bytes[5] != OFFER
        || &bytes[6..22] != nonce
        || bytes[35] != 0
    {
        return None;
    }
    let port = u16::from_be_bytes(bytes[26..28].try_into().ok()?);
    if port == 0 {
        return None;
    }
    let advertisement = Advertisement {
        tag: bytes[22..26].try_into().ok()?,
        system: System::parse(bytes[28])?,
        version: std::array::from_fn(|part| {
            let start = 29 + part * 2;
            u16::from_be_bytes([bytes[start], bytes[start + 1]])
        }),
    };
    let [major, minor, patch] = advertisement.version;
    Some(DiscoveredDevice {
        address,
        port,
        label: advertisement.label(),
        os: advertisement.system.name(),
        version: format!("{major}.{minor}.{patch}"),
    })
}

async fn subnets() -> io::Result<Vec<PrivateSubnet>> {
    spawn_blocking(private_ipv4_subnets)
        .await
        .map_err(io::Error::other)?
}

/// Answer a fixed-size probe only for sources on the actual listener's private subnet.
/// The caller cancels this future when the LAN listener or discovery setting changes.
pub async fn advertise(endpoint: SocketAddrV4, metadata: Advertisement) -> io::Result<()> {
    let mut subnet = subnets()
        .await?
        .into_iter()
        .find(|net| net.address() == *endpoint.ip())
        .ok_or(io::ErrorKind::AddrNotAvailable)?;
    let requests = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT)).await?;
    let replies = UdpSocket::bind((*endpoint.ip(), 0)).await?;
    replies.set_ttl(1)?;
    let mut refresh_at = Instant::now() + Duration::from_secs(15);
    let mut window = Instant::now();
    let mut budget = REPLY_BUDGET;
    let mut bytes = [0; WIRE_SIZE + 1];

    loop {
        let received = tokio::select! {
            biased;
            _ = sleep_until(refresh_at) => {
                subnet = subnets().await?.into_iter()
                    .find(|net| net.address() == *endpoint.ip())
                    .ok_or(io::ErrorKind::AddrNotAvailable)?;
                refresh_at = Instant::now() + Duration::from_secs(15);
                continue;
            }
            packet = requests.recv_from(&mut bytes) => packet,
        };
        let (size, source) = match received {
            Ok(packet) => packet,
            Err(error) if ignored_datagram(&error) => continue,
            Err(error) => return Err(error),
        };
        let SocketAddr::V4(source) = source else {
            continue;
        };
        if !subnet.contains(*source.ip()) || source.port() == 0 {
            continue;
        }
        let Some(nonce) = read_probe(&bytes[..size]) else {
            continue;
        };
        if window.elapsed() >= Duration::from_secs(1) {
            window = Instant::now();
            budget = REPLY_BUDGET;
        }
        if budget == 0 {
            continue;
        }
        budget -= 1;
        let reply = metadata.reply(nonce, endpoint.port());
        // A failed unicast reply must not affect the TCP listener or other discoverers.
        let _ = replies.send_to(&reply, source).await;
    }
}

pub async fn discover() -> ScanResult {
    let Ok(networks) = subnets().await else {
        return ScanResult::Unavailable;
    };
    if networks.is_empty() {
        return ScanResult::NoInterface;
    }
    let local: BTreeSet<_> = networks.iter().map(|subnet| subnet.address()).collect();
    let mut jobs = JoinSet::new();
    for network in networks.into_iter().take(MAX_INTERFACES) {
        jobs.spawn(probe(network));
    }
    let mut reachable = false;
    let mut devices = BTreeMap::new();
    while let Some(result) = jobs.join_next().await {
        let Ok(Ok(offers)) = result else { continue };
        reachable = true;
        for (endpoint, device) in offers {
            if devices.len() >= MAX_DEVICES {
                break;
            }
            if !local.contains(endpoint.ip()) {
                devices.entry(endpoint).or_insert(device);
            }
        }
    }
    if reachable {
        ScanResult::Ready(devices.into_values().collect())
    } else {
        ScanResult::Unavailable
    }
}

async fn probe(network: PrivateSubnet) -> io::Result<BTreeMap<SocketAddrV4, DiscoveredDevice>> {
    let socket = UdpSocket::bind((network.address(), 0)).await?;
    socket.set_broadcast(true)?;
    socket.set_ttl(1)?;
    let mut nonce = [0; 16];
    random(&mut nonce)?;
    socket
        .send_to(&packet(PROBE, nonce), (network.broadcast(), DISCOVERY_PORT))
        .await?;
    collect_offers(&socket, network, nonce, SCAN_TIME).await
}

async fn collect_offers(
    socket: &UdpSocket,
    network: PrivateSubnet,
    nonce: Nonce,
    limit: Duration,
) -> io::Result<BTreeMap<SocketAddrV4, DiscoveredDevice>> {
    let until = Instant::now() + limit;
    let mut devices = BTreeMap::new();
    let mut bytes = [0; WIRE_SIZE + 1];
    for _ in 0..MAX_PACKETS_PER_SCAN {
        let (size, source) = match timeout_at(until, socket.recv_from(&mut bytes)).await {
            Ok(Ok(packet)) => packet,
            Ok(Err(error)) if ignored_datagram(&error) => continue,
            Ok(Err(error)) => return Err(error),
            Err(_) => break,
        };
        let SocketAddr::V4(source) = source else {
            continue;
        };
        if network.contains(*source.ip())
            && let Some(device) = read_offer(&bytes[..size], &nonce, *source.ip())
        {
            devices
                .entry(SocketAddrV4::new(device.address, device.port))
                .or_insert(device);
            if devices.len() >= MAX_DEVICES {
                break;
            }
        }
    }
    Ok(devices)
}

fn ignored_datagram(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::ConnectionReset
        // Winsock reports a too-small UDP buffer as WSAEMSGSIZE.
        || cfg!(windows) && error.raw_os_error() == Some(10040)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: Nonce = [23; 16];
    const DEVICE: Advertisement = Advertisement {
        tag: [0x01, 0x23, 0x45, 0x67],
        system: System::MacOs,
        version: [0, 1, 13],
    };

    #[test]
    fn wire_contains_only_the_allowlisted_network_metadata() {
        let query = packet(PROBE, NONCE);
        let reply = DEVICE.reply(NONCE, 49374);
        assert_eq!(query.len(), reply.len());
        assert_eq!(read_probe(&query), Some(NONCE));
        // These are all the bytes that can leave the host. The address comes from UDP.
        let mut expected = b"NXDL\x01\x02".to_vec();
        expected.extend(NONCE);
        expected.extend([0x01, 0x23, 0x45, 0x67, 0xc0, 0xde, 2, 0, 0, 0, 1, 0, 13, 0]);
        assert_eq!(reply.as_slice(), expected.as_slice());
        let sender = Ipv4Addr::new(192, 168, 40, 7);
        let result = read_offer(&reply, &NONCE, sender).unwrap();
        assert_eq!(result.address, sender);
        assert_eq!(result.label, "NexDesk-01234567");
        assert_eq!(result.port, 49374);
        assert_eq!(result.os, "macos");
        assert_eq!(result.version, "0.1.13");
    }

    #[test]
    fn rejects_unmatched_malformed_and_extended_packets() {
        let sender = Ipv4Addr::new(10, 3, 1, 4);
        let reply = DEVICE.reply(NONCE, 53980);
        assert!(read_offer(&reply, &[24; 16], sender).is_none());
        assert!(read_offer(&reply[..WIRE_SIZE - 1], &NONCE, sender).is_none());
        let mut oversized = reply.to_vec();
        oversized.push(0);
        assert!(read_offer(&oversized, &NONCE, sender).is_none());
        for (index, bad) in [(4, 2), (5, PROBE), (28, 99), (35, 1)] {
            let mut corrupt = reply;
            corrupt[index] = bad;
            assert!(read_offer(&corrupt, &NONCE, sender).is_none());
        }
        assert!(read_offer(&DEVICE.reply(NONCE, 0), &NONCE, sender).is_none());
        assert!(read_probe(&reply).is_none());
        let mut query = packet(PROBE, NONCE);
        query[22] = 8;
        assert!(read_probe(&query).is_none());
    }
}
