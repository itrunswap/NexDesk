#![forbid(unsafe_code)]

#[cfg(feature = "native")]
mod lan;
pub mod pairing;

#[cfg(feature = "native")]
pub use lan::{
    ConnectedDesktop, ConnectedViewer, DesktopAnswer, DesktopOffer, DesktopRequest, SessionError,
    connect, connect_desktop, connect_routed, connect_via_directory, ice_options,
};
#[cfg(feature = "native")]
pub mod collaboration;
pub mod control;
#[cfg(feature = "native")]
pub mod controller;
#[cfg(feature = "native")]
pub mod discovery;
pub mod envelope;
#[cfg(feature = "native")]
pub mod pointer;
#[cfg(feature = "native")]
pub mod terminal;
