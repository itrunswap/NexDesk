use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use nexdesk_media::{ControlPipe, HostPeer};
use nexdesk_platform::Clipboard;
use nexdesk_session::collaboration::{
    Capabilities, Problem, Reply, Request, decode, encode, valid_text,
};

use crate::{
    desktop_session::RemoteDesktop,
    resolution::{Resolution, ResolutionWorker},
};

pub(crate) struct Collaboration {
    pipe: ControlPipe,
    pending_reply: Option<(Vec<u8>, Instant)>,
    capabilities: Capabilities,
    resolution: ResolutionWorker,
    clipboard: Arc<Mutex<Option<Clipboard>>>,
}

impl Collaboration {
    pub fn new(pipe: ControlPipe, capabilities: Capabilities) -> Self {
        Self {
            pipe,
            pending_reply: None,
            capabilities,
            resolution: ResolutionWorker::default(),
            clipboard: Arc::new(Mutex::new(None)),
        }
    }

    pub async fn recv(own: &mut Option<Self>) -> Option<(u64, Request)> {
        let collaboration = own.as_mut()?;
        if collaboration.pending_reply.is_some() {
            return std::future::pending().await;
        }
        let packet = collaboration.pipe.recv().await?;
        let (id, request, data) = decode(&packet)?;
        data.is_empty().then_some((id, request))
    }

    pub async fn tick(&mut self, peer: &HostPeer, desktop: &mut RemoteDesktop) {
        // Retry without blocking input, revocation, or the display rollback timer.
        if let Some((packet, deadline)) = &self.pending_reply
            && (Instant::now() >= *deadline || self.pipe.is_closed() || self.pipe.send(packet))
        {
            self.pending_reply = None;
        }
        if self.resolution.tick().await {
            desktop.begin_mode_change();
            desktop.refresh_capture(peer);
        }
    }

    pub async fn restore_display(&mut self) {
        self.resolution.restore().await;
    }

    pub async fn respond(
        &mut self,
        id: u64,
        request: Request,
        peer: &HostPeer,
        desktop: &mut RemoteDesktop,
    ) -> bool {
        let response = self.process(request, peer, desktop).await;
        let Some(packet) = encode(id, &response, Vec::new()).or_else(|| {
            encode(
                id,
                &Result::<Reply, Problem>::Err(Problem::Invalid),
                Vec::new(),
            )
        }) else {
            return false;
        };
        if self.pipe.send(&packet) {
            return true;
        }
        if self.pipe.is_closed() {
            return false;
        }
        self.pending_reply = Some((packet, Instant::now() + Duration::from_secs(5)));
        true
    }

    async fn process(
        &mut self,
        request: Request,
        peer: &HostPeer,
        desktop: &mut RemoteDesktop,
    ) -> Result<Reply, Problem> {
        match request {
            Request::Quality { quality } => {
                if !quality.valid() {
                    return Err(Problem::Invalid);
                }
                let refresh_rate = if quality.fps == 0 || quality.fps > 60 {
                    desktop.refresh_rate().await
                } else {
                    None
                };
                let quality = peer
                    .set_quality_for_display(quality, refresh_rate)
                    .map_err(|_| Problem::Unavailable)?;
                Ok(Reply::Quality { quality })
            }
            Request::Diagnostics => {
                let media = tokio::time::timeout(Duration::from_millis(350), peer.stats())
                    .await
                    .map_err(|_| Problem::Unavailable)?
                    .map_err(|_| Problem::Unavailable)?;
                Ok(Reply::Diagnostics {
                    media: Box::new(media),
                    audio: peer.sound(),
                })
            }
            Request::ClipboardRead => self.clipboard(None).await,
            Request::ClipboardWrite { text } => self.clipboard(Some(text)).await,
            Request::Text { generation, text } => {
                self.require(Capabilities::TEXT)?;
                if !valid_text(&text) {
                    return Err(Problem::Invalid);
                }
                desktop
                    .text(generation, text)
                    .await
                    .map_err(|_| Problem::Unavailable)?;
                Ok(Reply::Ok)
            }
            Request::Modes { display } => {
                self.require(Capabilities::DISPLAY)?;
                let monitor = desktop.monitor(display).await.ok_or(Problem::Unavailable)?;
                tokio::task::spawn_blocking(move || Resolution::modes(monitor))
                    .await
                    .map_err(|_| Problem::Unavailable)?
            }
            Request::Apply { display, mode } => {
                self.require(Capabilities::DISPLAY)?;
                let monitor = desktop.monitor(display).await.ok_or(Problem::Unavailable)?;
                desktop.begin_mode_change();
                let result = self
                    .resolution
                    .run(move |resolution| resolution.apply(monitor, mode))
                    .await?;
                if result.is_ok() {
                    desktop.refresh_capture(peer);
                }
                result
            }
            Request::Confirm { token } => {
                self.require(Capabilities::DISPLAY)?;
                let mode = self
                    .resolution
                    .run(move |resolution| resolution.pending(token))
                    .await?
                    .ok_or(Problem::Expired)?;
                if !desktop.mode_visible(peer, mode) {
                    return Err(Problem::Busy);
                }
                self.resolution
                    .run(move |resolution| resolution.confirm(token))
                    .await?
            }
            Request::Rollback { token } => {
                self.require(Capabilities::DISPLAY)?;
                desktop.begin_mode_change();
                let result = self
                    .resolution
                    .run(move |resolution| resolution.rollback(token))
                    .await?;
                if result.is_ok() {
                    desktop.refresh_capture(peer);
                }
                result
            }
        }
    }

    fn require(&self, capability: Capabilities) -> Result<(), Problem> {
        if self.capabilities.includes(capability) {
            Ok(())
        } else {
            Err(Problem::Denied)
        }
    }

    async fn clipboard(&self, text: Option<String>) -> Result<Reply, Problem> {
        self.require(Capabilities::CLIPBOARD)?;
        if text.as_deref().is_some_and(|text| !valid_text(text)) {
            return Err(Problem::Invalid);
        }
        let clipboard = self.clipboard.clone();
        tokio::task::spawn_blocking(move || {
            let mut active = clipboard.lock().map_err(|_| Problem::Unavailable)?;
            if active.is_none() {
                *active = Some(Clipboard::open().map_err(|_| Problem::Unavailable)?);
            }
            let clipboard = active.as_mut().ok_or(Problem::Unavailable)?;
            if let Some(text) = text {
                clipboard.write(text).map_err(|_| Problem::Unavailable)?;
                Ok(Reply::Ok)
            } else {
                let text = clipboard.read().map_err(|_| Problem::Unavailable)?;
                if !valid_text(&text) {
                    return Err(Problem::Invalid);
                }
                Ok(Reply::Clipboard { text })
            }
        })
        .await
        .map_err(|_| Problem::Unavailable)?
    }
}
