#![forbid(unsafe_code)]

#[cfg(feature = "native")]
mod lan;
pub mod pairing;

#[cfg(feature = "native")]
pub use lan::{
    ConnectedDesktop, ConnectedViewer, DesktopAnswer, DesktopConnection, DesktopOffer,
    DesktopRequest, SessionError, connect, connect_desktop, connect_routed, connect_via_directory,
    ice_options,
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
pub mod native_ice;
#[cfg(feature = "native")]
mod native_ice_diagnostics;
#[cfg(feature = "native")]
pub use native_ice_diagnostics::NativeIceLog;
#[cfg(feature = "native")]
pub mod pointer;
pub mod terminal;
pub mod transport;
