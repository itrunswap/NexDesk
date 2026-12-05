use std::{
    io::{Error, ErrorKind, Result},
    sync::Arc,
};

use tokio::{net::UdpSocket, sync::mpsc};

use crate::packet::MTU;

/// One datagram stored inline in a bounded channel's reusable blocks.
pub struct Datagram {
    bytes: [u8; MTU],
    length: usize,
}

impl Datagram {
    pub fn copy_from_slice(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > MTU {
            return None;
        }
        let mut packet = Self {
            bytes: [0; MTU],
            length: bytes.len(),
        };
        packet.bytes[..packet.length].copy_from_slice(bytes);
        Some(packet)
    }
}

impl AsRef<[u8]> for Datagram {
    fn as_ref(&self) -> &[u8] {
        &self.bytes[..self.length]
    }
}

pub(crate) struct DatagramReader {
    socket: ReadSocket,
}

enum ReadSocket {
    Udp(Arc<UdpSocket>),
    Channel(ChannelReader<Vec<u8>>),
    Fixed(Box<ChannelReader<Datagram>>),
}

pub(crate) enum DatagramWriter {
    Udp(Arc<UdpSocket>),
    Channel(mpsc::Sender<Vec<u8>>),
    Fixed(mpsc::Sender<Datagram>),
}

struct ChannelReader<T> {
    incoming: mpsc::Receiver<T>,
    ready: Option<T>,
}

impl<T: AsRef<[u8]>> ChannelReader<T> {
    fn new(incoming: mpsc::Receiver<T>) -> Self {
        Self {
            incoming,
            ready: None,
        }
    }

    fn try_recv(&mut self, bytes: &mut [u8]) -> Result<usize> {
        let packet = match self.ready.take() {
            Some(packet) => packet,
            None => self.incoming.try_recv().map_err(|error| match error {
                mpsc::error::TryRecvError::Empty => ErrorKind::WouldBlock,
                mpsc::error::TryRecvError::Disconnected => ErrorKind::BrokenPipe,
            })?,
        };
        let packet = packet.as_ref();
        let size = bytes.len().min(packet.len());
        bytes[..size].copy_from_slice(&packet[..size]);
        Ok(size)
    }

    async fn readable(&mut self) -> Result<()> {
        if self.ready.is_none() {
            self.ready = Some(self.incoming.recv().await.ok_or(ErrorKind::BrokenPipe)?);
        }
        Ok(())
    }
}

impl DatagramReader {
    pub(crate) fn udp(socket: UdpSocket) -> (Self, DatagramWriter) {
        let socket = Arc::new(socket);
        (
            Self {
                socket: ReadSocket::Udp(socket.clone()),
            },
            DatagramWriter::Udp(socket),
        )
    }

    pub(crate) fn channels(
        incoming: mpsc::Receiver<Vec<u8>>,
        outgoing: mpsc::Sender<Vec<u8>>,
    ) -> (Self, DatagramWriter) {
        (
            Self {
                socket: ReadSocket::Channel(ChannelReader::new(incoming)),
            },
            DatagramWriter::Channel(outgoing),
        )
    }

    pub(crate) fn fixed_channels(
        incoming: mpsc::Receiver<Datagram>,
        outgoing: mpsc::Sender<Datagram>,
    ) -> (Self, DatagramWriter) {
        (
            Self {
                socket: ReadSocket::Fixed(Box::new(ChannelReader::new(incoming))),
            },
            DatagramWriter::Fixed(outgoing),
        )
    }

    pub(crate) fn try_recv(&mut self, bytes: &mut [u8]) -> Result<usize> {
        match &mut self.socket {
            ReadSocket::Udp(socket) => socket.try_recv(bytes),
            ReadSocket::Channel(channel) => channel.try_recv(bytes),
            ReadSocket::Fixed(channel) => channel.try_recv(bytes),
        }
    }

    pub(crate) async fn readable(&mut self) -> Result<()> {
        match &mut self.socket {
            ReadSocket::Udp(socket) => socket.readable().await,
            ReadSocket::Channel(channel) => channel.readable().await,
            ReadSocket::Fixed(channel) => channel.readable().await,
        }
    }
}

impl DatagramWriter {
    pub(crate) fn try_send(&self, datagram: &[u8]) -> Result<usize> {
        match self {
            Self::Udp(socket) => socket.try_send(datagram),
            Self::Channel(outgoing) => {
                reserve(outgoing)?.send(datagram.to_vec());
                Ok(datagram.len())
            }
            Self::Fixed(outgoing) => {
                let slot = reserve(outgoing)?;
                slot.send(Datagram::copy_from_slice(datagram).ok_or(ErrorKind::InvalidData)?);
                Ok(datagram.len())
            }
        }
    }

    pub(crate) async fn writable(&self) -> Result<()> {
        match self {
            Self::Udp(socket) => socket.writable().await,
            Self::Channel(outgoing) => wait_writable(outgoing).await,
            Self::Fixed(outgoing) => wait_writable(outgoing).await,
        }
    }
}

fn reserve<T>(outgoing: &mpsc::Sender<T>) -> Result<mpsc::Permit<'_, T>> {
    outgoing.try_reserve().map_err(|error| match error {
        mpsc::error::TrySendError::Full(_) => Error::from(ErrorKind::WouldBlock),
        mpsc::error::TrySendError::Closed(_) => Error::from(ErrorKind::BrokenPipe),
    })
}

async fn wait_writable<T>(outgoing: &mpsc::Sender<T>) -> Result<()> {
    outgoing
        .reserve()
        .await
        .map_err(|_| ErrorKind::BrokenPipe)?;
    Ok(())
}
