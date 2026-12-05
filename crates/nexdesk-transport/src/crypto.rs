//! Per-session AEAD and a receive-only sliding replay window.

use ring::{aead, hkdf};
use zeroize::Zeroizing;

use crate::{
    Error,
    packet::{HEADER_LEN, Header, MAX_PAYLOAD, MTU, PacketType, TAG_LEN, TIMESTAMP_LEN, Wire},
};

pub type MasterKey = Zeroizing<[u8; 32]>;
const REKEY_AT: u64 = u64::MAX - 1024;
pub(crate) const REPLAY_WINDOW: usize = 2048;

#[derive(Clone, Copy)]
pub enum Role {
    Host,
    Controller,
}

/// Directional material is neither clonable nor printable. Keep the persistent
/// key in zeroizing storage. ring creates the short-lived ChaCha state in seal/open.
struct DirectionKey(Zeroizing<[u8; 36]>);

struct MaterialLength;

impl hkdf::KeyType for MaterialLength {
    fn len(&self) -> usize {
        36
    }
}

impl DirectionKey {
    fn derive(prk: &hkdf::Prk, label: &[u8], session_id: [u8; 4]) -> Result<Self, Error> {
        let info = [label, &session_id];
        let mut bytes = Zeroizing::new([0; 36]);
        prk.expand(&info, MaterialLength)
            .and_then(|output| output.fill(&mut *bytes))
            .map_err(|_| Error::Configuration)?;
        Ok(Self(bytes))
    }

    fn key(&self) -> Result<aead::LessSafeKey, Error> {
        aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &self.0[..32])
            .map(aead::LessSafeKey::new)
            .map_err(|_| Error::Configuration)
    }

    fn nonce(&self, sequence: u64) -> aead::Nonce {
        let mut nonce = [0; 12];
        nonce[..4].copy_from_slice(&self.0[32..]);
        nonce[4..].copy_from_slice(&sequence.to_be_bytes());
        aead::Nonce::assume_unique_for_key(nonce)
    }
}

/// Neither clone nor recreate live session state. Rekey through the authenticated
/// caller with fresh exporter material when the sending sequence is exhausted.
pub struct SessionCrypto {
    tx: DirectionKey,
    rx: DirectionKey,
    id: u32,
    next: u64,
    seen: ReplayWindow,
}

impl SessionCrypto {
    pub fn new(master: MasterKey, session_id: u32, role: Role) -> Result<Self, Error> {
        let id = session_id.to_be_bytes();
        let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, b"nexdesk/nmp/v1");
        let prk = salt.extract(&*master);
        let host = DirectionKey::derive(&prk, b"host-to-controller", id)?;
        let controller = DirectionKey::derive(&prk, b"controller-to-host", id)?;
        let (tx, rx) = match role {
            Role::Host => (host, controller),
            Role::Controller => (controller, host),
        };
        Ok(Self {
            tx,
            rx,
            id: session_id,
            next: 1,
            seen: ReplayWindow::default(),
        })
    }

    pub fn seal(
        &mut self,
        kind: PacketType,
        flags: u16,
        send_ts_us: u32,
        payload: &[u8],
        out: &mut [u8; MTU],
    ) -> Result<usize, Error> {
        if payload.len() > MAX_PAYLOAD {
            return Err(Error::Payload);
        }
        if self.next >= REKEY_AT {
            return Err(Error::KeyExhausted);
        }
        let sequence = self.next;
        self.next += 1;
        let header = Header {
            kind,
            flags,
            session_id: self.id,
            sequence,
        };
        let length = HEADER_LEN + TIMESTAMP_LEN + payload.len();
        let (aad, body) = out[..length].split_at_mut(HEADER_LEN);
        aad.copy_from_slice(&header.encode());
        body[..TIMESTAMP_LEN].copy_from_slice(&send_ts_us.to_be_bytes());
        body[TIMESTAMP_LEN..].copy_from_slice(payload);
        let tag = self
            .tx
            .key()?
            .seal_in_place_separate_tag(self.tx.nonce(sequence), aead::Aad::from(&*aad), body)
            .map_err(|_| Error::Authentication)?;
        out[length..length + TAG_LEN].copy_from_slice(tag.as_ref());
        Ok(length + TAG_LEN)
    }

    /// Opens a single datagram in place. Failed packets cannot advance replay
    /// state, and no peer-controlled allocation occurs before authentication.
    pub fn open<'a>(&mut self, datagram: &'a mut [u8]) -> Result<OpenedPacket<'a>, Error> {
        let header = Header::decode(datagram)?;
        if header.session_id != self.id || header.sequence >= REKEY_AT {
            return Err(Error::InvalidPacket);
        }
        if !self.seen.accepts(header.sequence) {
            return Err(Error::Replay);
        }
        let (aad, body) = datagram.split_at_mut(HEADER_LEN);
        let plaintext = self
            .rx
            .key()?
            .open_in_place(self.rx.nonce(header.sequence), aead::Aad::from(&*aad), body)
            .map_err(|_| Error::Authentication)?;
        let mut wire = Wire::new(plaintext);
        let send_ts_us = wire.u32()?;
        self.seen.insert(header.sequence);
        Ok(OpenedPacket {
            header,
            send_ts_us,
            payload: wire.rest(),
        })
    }
}

pub struct OpenedPacket<'a> {
    pub header: Header,
    pub send_ts_us: u32,
    pub payload: &'a [u8],
}

#[derive(Default)]
struct ReplayWindow {
    max_seq: u64,
    seen: [u64; REPLAY_WINDOW / u64::BITS as usize],
}

impl ReplayWindow {
    fn accepts(&self, seq: u64) -> bool {
        if seq == 0 {
            return false;
        }
        let offset = self.max_seq.saturating_sub(seq);
        offset < REPLAY_WINDOW as u64
            && (seq > self.max_seq || self.seen[offset as usize / 64] & (1 << (offset % 64)) == 0)
    }

    fn insert(&mut self, seq: u64) {
        if seq > self.max_seq {
            let shift = seq - self.max_seq;
            let old = std::mem::take(&mut self.seen);
            if shift < REPLAY_WINDOW as u64 {
                let words = shift as usize / 64;
                let bits = shift % 64;
                for (index, word) in self.seen.iter_mut().enumerate().skip(words) {
                    let i = index - words;
                    *word = old[i] << bits;
                    if i > 0 && bits != 0 {
                        *word |= old[i - 1] >> (64 - bits);
                    }
                }
            }
            self.max_seq = seq;
        }
        let offset = self.max_seq - seq;
        self.seen[offset as usize / 64] |= 1 << (offset % 64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(id: u32, role: Role) -> SessionCrypto {
        SessionCrypto::new(Zeroizing::new([9; 32]), id, role).unwrap()
    }

    fn datagram(state: &mut SessionCrypto, sequence: u64, data: &[u8]) -> Vec<u8> {
        state.next = sequence;
        let mut out = [0; MTU];
        let length = state
            .seal(PacketType::InputUnreliable, 0, 123, data, &mut out)
            .unwrap();
        out[..length].to_vec()
    }

    #[test]
    fn directions_and_sessions_are_separated_and_payload_is_authenticated() {
        let (mut host, mut peer) = (state(77, Role::Host), state(77, Role::Controller));
        let plain = b"synthetic input";
        let packet = datagram(&mut host, 1, plain);
        let reverse = datagram(&mut peer, 1, plain);
        assert_ne!(packet, reverse);
        assert!(!packet.windows(plain.len()).any(|slice| slice == plain));
        for index in [0, 1, 2, 4, 15, HEADER_LEN, packet.len() - 1] {
            let mut damaged = packet.clone();
            damaged[index] ^= 1;
            assert!(peer.open(&mut damaged).is_err());
        }
        assert!(host.open(&mut packet.clone()).is_err());
        assert!(
            state(78, Role::Controller)
                .open(&mut packet.clone())
                .is_err()
        );
        let mut datagram = packet;
        let received = peer.open(&mut datagram).unwrap();
        assert_eq!(received.payload, plain);
        assert_eq!(received.send_ts_us, 123);
        assert_eq!(host.open(&mut reverse.clone()).unwrap().payload, plain);
    }

    #[test]
    fn forged_jump_cannot_move_window_and_old_or_duplicate_packets_are_dropped() {
        let (mut host, mut peer) = (state(0, Role::Host), state(0, Role::Controller));
        let first = datagram(&mut host, 1, b"");
        let mut forged = first.clone();
        forged[8..16].copy_from_slice(&1_000_000u64.to_be_bytes());
        assert!(matches!(peer.open(&mut forged), Err(Error::Authentication)));
        assert!(peer.open(&mut first.clone()).is_ok());
        assert!(matches!(peer.open(&mut first.clone()), Err(Error::Replay)));
        assert!(peer.open(&mut datagram(&mut host, 192, b"")).is_ok());
        assert!(matches!(peer.open(&mut first.clone()), Err(Error::Replay)));
        assert!(peer.open(&mut datagram(&mut host, 257, b"")).is_ok());
        assert!(peer.open(&mut datagram(&mut host, 2, b"")).is_ok());
        assert!(matches!(peer.open(&mut first.clone()), Err(Error::Replay)));
        assert!(
            peer.open(&mut datagram(&mut host, REKEY_AT - 1, b""))
                .is_ok()
        );
        assert!(
            peer.open(&mut datagram(&mut host, REKEY_AT - 256, b""))
                .is_ok()
        );
        assert!(matches!(
            peer.open(&mut datagram(&mut host, 0, b"")),
            Err(Error::Replay)
        ));

        host.next = REKEY_AT;
        assert!(matches!(
            host.seal(PacketType::HandshakePing, 0, 0, &[], &mut [0; MTU]),
            Err(Error::KeyExhausted)
        ));
    }

    #[test]
    fn authentic_packets_at_the_replay_window_boundary() {
        let (mut host, mut peer) = (state(77, Role::Host), state(77, Role::Controller));
        let high = REPLAY_WINDOW as u64 + 2;
        assert!(peer.open(&mut datagram(&mut host, high, b"")).is_ok());
        let mut oldest = datagram(&mut host, 3, b"edge");
        assert_eq!(peer.open(&mut oldest.clone()).unwrap().payload, b"edge");
        assert!(matches!(peer.open(&mut oldest), Err(Error::Replay)));
        assert!(matches!(
            peer.open(&mut datagram(&mut host, 2, b"outside")),
            Err(Error::Replay)
        ));
        assert!(peer.open(&mut datagram(&mut host, high + 65, b"")).is_ok());
        assert!(matches!(
            peer.open(&mut datagram(&mut host, high, b"")),
            Err(Error::Replay)
        ));
    }

    #[test]
    fn full_mtu_does_not_allow_one_extra_plaintext_byte() {
        let mut host = state(10, Role::Host);
        assert_eq!(datagram(&mut host, 1, &[4; MAX_PAYLOAD]).len(), MTU);
        assert!(matches!(
            host.seal(
                PacketType::AudioFrame,
                0,
                0,
                &[0; MAX_PAYLOAD + 1],
                &mut [0; MTU]
            ),
            Err(Error::Payload)
        ));
        assert_eq!(host.next, 2);
    }
}
