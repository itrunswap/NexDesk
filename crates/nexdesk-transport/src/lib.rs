#![forbid(unsafe_code)]

//! NMP v1 carries opaque media and control records over a single authenticated
//! UDP path. The caller supplies a fresh 32-byte exporter and the session ID
//! after peer authentication. It owns authorization, path discovery and codec
//! negotiation. Reusing an exporter/session-ID pair would reuse AEAD nonces.

mod congestion;
pub mod crypto;
mod datagrams;
mod diagnostics;
mod endpoint;
mod fec;
mod feedback;
mod mux;
mod pacer;
pub mod packet;
mod reliable;
mod video;

pub use congestion::{CongestionState, InputLatency, TransportStats};
pub use crypto::{MasterKey, Role};
pub use datagrams::Datagram;
pub use diagnostics::{NativeDiagnostic, NativeDiagnostics};
pub use endpoint::{
    Endpoint, EndpointConfig, MAX_INPUT_PAYLOAD, ReliableReceiver, ReliableSender, ReliableStream,
};
pub use reliable::{MAX_STREAM_PAYLOAD, StreamId};
pub use video::{MAX_FRAME_BYTES, SHARD_PAYLOAD, VideoCodec, VideoFlags, VideoFrame};

/// A command or path failure. Rejected network packets are dropped by the
/// endpoint, without replies or changes to its receive state.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid transport configuration")]
    Configuration,
    #[error("invalid NMP packet")]
    InvalidPacket,
    #[error("NMP packet failed authentication")]
    Authentication,
    #[error("packet was already received or is older than the replay window")]
    Replay,
    #[error("transport key must be renegotiated")]
    KeyExhausted,
    #[error("payload exceeds the channel limit or is empty")]
    Payload,
    #[error("transport queue is full")]
    QueueFull,
    #[error("reliable stream is already open")]
    StreamOpen,
    #[error("reliable delivery exhausted its retry budget")]
    ReliableTimeout,
    #[error("UDP transport is closed")]
    Closed,
    #[error("Reed-Solomon operation failed")]
    Fec(#[from] reed_solomon_simd::Error),
    #[error("UDP I/O failed")]
    Io(#[from] std::io::Error),
}
