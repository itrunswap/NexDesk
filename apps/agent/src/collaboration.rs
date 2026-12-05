use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::{FutureExt, StreamExt, future::BoxFuture, stream::FuturesUnordered};
use nexdesk_media::{CaptureTarget, ControlPipe, HostPeer};
use nexdesk_platform::{Clipboard, DisplayMode, InputLease, NativeInput};
use nexdesk_session::collaboration::{
    Capabilities, Problem, Reply, Request, decode, encode, valid_text,
};
use tokio::sync::watch;

use crate::{
    desktop_session::{Choice, MonitorLookup, RemoteDesktop},
    resolution::{Resolution, ResolutionWorker},
};

const MAX_JOBS: usize = 12;
const MAX_REPLIES: usize = 16;

#[derive(Clone)]
pub(crate) struct SessionAlive {
    stopped: Arc<AtomicBool>,
    revoked: watch::Receiver<u64>,
    shutdown: watch::Receiver<bool>,
    closed: Option<watch::Receiver<bool>>,
}

impl SessionAlive {
    pub fn new(
        revoked: watch::Receiver<u64>,
        shutdown: watch::Receiver<bool>,
        closed: Option<watch::Receiver<bool>>,
    ) -> Self {
        Self {
            stopped: Arc::new(AtomicBool::new(false)),
            revoked,
            shutdown,
            closed,
        }
    }

    fn check(&self) -> Result<(), Problem> {
        if self.stopped.load(Ordering::Acquire)
            || self.revoked.has_changed().unwrap_or(true)
            || self.shutdown.has_changed().unwrap_or(true)
            || self
                .closed
                .as_ref()
                .is_some_and(|closed| closed.has_changed().unwrap_or(true))
        {
            Err(Problem::Disconnected)
        } else {
            Ok(())
        }
    }
}

pub(crate) struct Collaboration {
    pipe: Option<ControlPipe>,
    pending: VecDeque<(Vec<u8>, Instant)>,
    capabilities: Capabilities,
    resolution: Arc<ResolutionWorker>,
    clipboard: Arc<Mutex<Option<Clipboard>>>,
    jobs: FuturesUnordered<BoxFuture<'static, Completed>>,
    display_busy: bool,
    quality_busy: bool,
    clipboard_busy: bool,
    alive: SessionAlive,
}

pub(crate) enum Event {
    Request(u64, Request),
    Complete(Completed),
    Closed,
}

pub(crate) struct Completed {
    id: Option<u64>,
    reply: Result<Reply, Problem>,
    update: Update,
}

enum Update {
    None,
    Quality,
    Clipboard,
    Display(Option<(Choice, &'static str)>),
    Text(InputLease<NativeInput>),
}

enum DisplayWork {
    Apply(MonitorLookup, DisplayMode, CaptureTarget),
    Confirm(u64, bool),
    Rollback(u64, CaptureTarget),
    Expire(CaptureTarget),
    Select(CaptureTarget),
}

impl Collaboration {
    pub fn new(pipe: Option<ControlPipe>, capabilities: Capabilities, alive: SessionAlive) -> Self {
        Self {
            pipe,
            pending: VecDeque::new(),
            capabilities,
            resolution: Arc::default(),
            clipboard: Arc::new(Mutex::new(None)),
            jobs: FuturesUnordered::new(),
            display_busy: false,
            quality_busy: false,
            clipboard_busy: false,
            alive,
        }
    }

    pub async fn next(&mut self) -> Event {
        tokio::select! {
            Some(job) = self.jobs.next(), if !self.jobs.is_empty() => Event::Complete(job),
            packet = async { self.pipe.as_mut()?.recv().await },
                if self.pipe.is_some() && self.pending.len() < MAX_REPLIES => {
                match packet.as_deref().and_then(decode::<Request>) {
                    Some((id, request, data)) if data.is_empty() => Event::Request(id, request),
                    _ => Event::Closed,
                }
            }
            else => std::future::pending().await,
        }
    }

    pub fn tick(&mut self, peer: &Arc<HostPeer>, desktop: &mut RemoteDesktop) {
        self.flush();
        if !self.display_busy && self.resolution.expired() && self.alive.check().is_ok() {
            self.display(
                None,
                DisplayWork::Expire(desktop.target()),
                None,
                peer,
                desktop,
            );
        }
    }

    pub fn display_busy(&self) -> bool {
        self.display_busy
    }

    pub fn select(
        &mut self,
        choice: Choice,
        notice: &'static str,
        peer: &Arc<HostPeer>,
        desktop: &mut RemoteDesktop,
    ) {
        if !self.display_busy && self.alive.check().is_ok() {
            self.display(
                None,
                DisplayWork::Select(choice.target()),
                Some((choice, notice)),
                peer,
                desktop,
            );
        }
    }

    pub fn handle(&mut self, event: Event, peer: &Arc<HostPeer>, desktop: &mut RemoteDesktop) {
        if self.alive.check().is_err() {
            return;
        }
        match event {
            Event::Request(id, request) => {
                if let Err(problem) = self.dispatch(id, request, peer, desktop) {
                    self.reply(id, Err(problem));
                }
            }
            Event::Complete(Completed { id, reply, update }) => {
                match update {
                    Update::None => {}
                    Update::Quality => self.quality_busy = false,
                    Update::Clipboard => self.clipboard_busy = false,
                    Update::Display(selected) => {
                        self.display_busy = false;
                        desktop.end_mode_change(selected, reply.is_ok());
                    }
                    Update::Text(input) => desktop.return_text_input(input),
                }
                if let Some(id) = id {
                    self.reply(id, reply);
                }
            }
            Event::Closed => {
                self.pipe = None;
                self.pending.clear();
            }
        }
    }

    pub fn cancel(&mut self) {
        self.alive.stopped.store(true, Ordering::Release);
        self.jobs.clear();
    }

    pub async fn restore(&mut self) {
        self.resolution.restore().await;
    }

    fn dispatch(
        &mut self,
        id: u64,
        request: Request,
        peer: &Arc<HostPeer>,
        desktop: &mut RemoteDesktop,
    ) -> Result<(), Problem> {
        if self.jobs.len() >= MAX_JOBS {
            return Err(Problem::Busy);
        }
        match request {
            Request::Quality { quality } => {
                if !quality.valid() {
                    return Err(Problem::Invalid);
                }
                if self.quality_busy {
                    return Err(Problem::Busy);
                }
                self.quality_busy = true;
                let target = desktop.refresh_source();
                let alive = self.alive.clone();
                let peer = peer.clone();
                self.job(
                    id,
                    Update::Quality,
                    blocking(move || {
                        let rate = (quality.fps == 0 || quality.fps > 60)
                            .then(|| target.refresh_rate())
                            .flatten();
                        alive.check()?;
                        let quality = peer
                            .set_quality_for_display(quality, rate)
                            .map_err(|_| Problem::Unavailable)?;
                        Ok(Reply::Quality { quality })
                    }),
                );
            }
            Request::Diagnostics => {
                let peer = peer.clone();
                self.job(id, Update::None, async move {
                    let media = tokio::time::timeout(Duration::from_millis(350), peer.stats())
                        .await
                        .map_err(|_| Problem::Unavailable)?
                        .map_err(|_| Problem::Unavailable)?;
                    Ok(Reply::Diagnostics {
                        media: Box::new(media),
                        audio: peer.sound(),
                    })
                });
            }
            Request::ClipboardRead => self.clipboard(id, None)?,
            Request::ClipboardWrite { text } => self.clipboard(id, Some(text))?,
            Request::Text { generation, text } => {
                self.require(Capabilities::TEXT)?;
                if !valid_text(&text) {
                    return Err(Problem::Invalid);
                }
                let mut input = desktop
                    .take_text_input(generation)
                    .ok_or(Problem::Unavailable)?;
                let alive = self.alive.clone();
                self.jobs.push(
                    async move {
                        let work = tokio::task::spawn_blocking(move || {
                            let reply = alive.check().and_then(|()| {
                                input
                                    .insert_text(&text)
                                    .map(|()| Reply::Ok)
                                    .map_err(|_| Problem::Unavailable)
                            });
                            (input, reply)
                        })
                        .await;
                        let (update, reply) = match work {
                            Ok((input, reply)) => (Update::Text(input), reply),
                            Err(_) => (Update::None, Err(Problem::Unavailable)),
                        };
                        Completed {
                            id: Some(id),
                            reply,
                            update,
                        }
                    }
                    .boxed(),
                );
            }
            Request::Modes { display } => {
                self.require(Capabilities::DISPLAY)?;
                if self.display_busy {
                    return Err(Problem::Busy);
                }
                let display = desktop
                    .lookup_monitor(display)
                    .ok_or(Problem::Unavailable)?;
                self.job(
                    id,
                    Update::None,
                    blocking(move || {
                        Resolution::modes(display.locate().ok_or(Problem::Unavailable)?)
                    }),
                );
            }
            Request::Apply { display, mode } => {
                self.require_display()?;
                let display = desktop
                    .lookup_monitor(display)
                    .ok_or(Problem::Unavailable)?;
                self.display(
                    Some(id),
                    DisplayWork::Apply(display, mode, desktop.target()),
                    None,
                    peer,
                    desktop,
                );
            }
            Request::Confirm { token } => {
                self.require_display()?;
                self.display(
                    Some(id),
                    DisplayWork::Confirm(token, desktop.has_picture()),
                    None,
                    peer,
                    desktop,
                );
            }
            Request::Rollback { token } => {
                self.require_display()?;
                self.display(
                    Some(id),
                    DisplayWork::Rollback(token, desktop.target()),
                    None,
                    peer,
                    desktop,
                );
            }
        }
        Ok(())
    }

    fn job(
        &mut self,
        id: u64,
        update: Update,
        task: impl Future<Output = Result<Reply, Problem>> + Send + 'static,
    ) {
        self.jobs.push(
            async move {
                Completed {
                    id: Some(id),
                    reply: task.await,
                    update,
                }
            }
            .boxed(),
        );
    }

    fn display(
        &mut self,
        id: Option<u64>,
        work: DisplayWork,
        selected: Option<(Choice, &'static str)>,
        peer: &Arc<HostPeer>,
        desktop: &mut RemoteDesktop,
    ) {
        self.display_busy = true;
        if !matches!(work, DisplayWork::Confirm(..)) {
            desktop.begin_mode_change();
        }
        let peer = peer.clone();
        let worker = self.resolution.clone();
        let alive = self.alive.clone();
        self.jobs.push(
            async move {
                let reply = worker
                    .run(move |resolution| work.run(resolution, &peer, &alive))
                    .await
                    .and_then(|reply| reply);
                Completed {
                    id,
                    reply,
                    update: Update::Display(selected),
                }
            }
            .boxed(),
        );
    }

    fn flush(&mut self) {
        let Some(pipe) = &self.pipe else { return };
        while let Some((packet, deadline)) = self.pending.front() {
            if Instant::now() < *deadline && !pipe.is_closed() && !pipe.send(packet) {
                break;
            }
            self.pending.pop_front();
        }
    }

    fn reply(&mut self, id: u64, reply: Result<Reply, Problem>) {
        let Some(pipe) = &self.pipe else { return };
        let Some(packet) = encode(id, &reply, Vec::new()).or_else(|| {
            encode(
                id,
                &Result::<Reply, Problem>::Err(Problem::Invalid),
                Vec::new(),
            )
        }) else {
            return;
        };
        if pipe.is_closed() || self.pending.is_empty() && pipe.send(&packet) {
            return;
        }
        self.pending
            .push_back((packet, Instant::now() + Duration::from_secs(5)));
    }

    fn require_display(&self) -> Result<(), Problem> {
        self.require(Capabilities::DISPLAY)?;
        if self.display_busy {
            Err(Problem::Busy)
        } else {
            Ok(())
        }
    }

    fn require(&self, capability: Capabilities) -> Result<(), Problem> {
        if self.capabilities.includes(capability) {
            Ok(())
        } else {
            Err(Problem::Denied)
        }
    }

    fn clipboard(&mut self, id: u64, text: Option<String>) -> Result<(), Problem> {
        self.require(Capabilities::CLIPBOARD)?;
        if text.as_deref().is_some_and(|text| !valid_text(text)) {
            return Err(Problem::Invalid);
        }
        if self.clipboard_busy {
            return Err(Problem::Busy);
        }
        self.clipboard_busy = true;
        let active = self.clipboard.clone();
        let alive = self.alive.clone();
        self.job(
            id,
            Update::Clipboard,
            blocking(move || {
                let mut active = active.lock().map_err(|_| Problem::Unavailable)?;
                alive.check()?;
                if active.is_none() {
                    *active = Some(Clipboard::open().map_err(|_| Problem::Unavailable)?);
                }
                let clipboard = active.as_mut().ok_or(Problem::Unavailable)?;
                if let Some(text) = text {
                    alive.check()?;
                    clipboard.write(text).map_err(|_| Problem::Unavailable)?;
                    Ok(Reply::Ok)
                } else {
                    let text = clipboard.read().map_err(|_| Problem::Unavailable)?;
                    if !valid_text(&text) {
                        return Err(Problem::Invalid);
                    }
                    Ok(Reply::Clipboard { text })
                }
            }),
        );
        Ok(())
    }
}

impl DisplayWork {
    fn run(
        self,
        resolution: &mut Resolution,
        peer: &HostPeer,
        alive: &SessionAlive,
    ) -> Result<Reply, Problem> {
        alive.check()?;
        let (reply, switch) = match self {
            Self::Apply(display, mode, target) => {
                let monitor = display.locate().ok_or(Problem::Unavailable)?;
                alive.check()?;
                (resolution.apply(monitor, mode)?, Some(target))
            }
            Self::Confirm(token, visible) => {
                let mode = resolution.pending(token).ok_or(Problem::Expired)?;
                if !visible
                    || !peer.status().source_size().is_some_and(|source| {
                        source.width.abs_diff(mode.width) <= 1
                            && source.height.abs_diff(mode.height) <= 1
                    })
                {
                    return Err(Problem::Busy);
                }
                (resolution.confirm(token)?, None)
            }
            Self::Rollback(token, target) => (resolution.rollback(token)?, Some(target)),
            Self::Expire(target) => (Reply::Ok, resolution.tick().then_some(target)),
            Self::Select(target) => {
                resolution.restore();
                (Reply::Ok, Some(target))
            }
        };
        if let Some(target) = switch {
            alive.check()?;
            peer.switch_source(target)
                .map_err(|_| Problem::Unavailable)?;
        }
        Ok(reply)
    }
}

impl Drop for Collaboration {
    fn drop(&mut self) {
        self.cancel();
    }
}

async fn blocking(
    operation: impl FnOnce() -> Result<Reply, Problem> + Send + 'static,
) -> Result<Reply, Problem> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| Problem::Unavailable)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_slow_job_does_not_delay_another_reply() {
        let (revoke, revoked) = watch::channel(0);
        let (_shutdown, shutdown) = watch::channel(false);
        let alive = SessionAlive::new(revoked, shutdown, None);
        let mut collaboration = Collaboration::new(None, Capabilities::default(), alive.clone());
        collaboration.job(1, Update::None, std::future::pending());
        collaboration.job(2, Update::None, async { Ok(Reply::Ok) });
        let ready = tokio::time::timeout(Duration::from_secs(1), collaboration.next()).await;
        assert!(matches!(
            ready,
            Ok(Event::Complete(Completed { id: Some(2), .. }))
        ));
        revoke.send(1).unwrap();
        assert!(matches!(alive.check(), Err(Problem::Disconnected)));
        collaboration.cancel();
        assert!(collaboration.jobs.is_empty());
    }
}
