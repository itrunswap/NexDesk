use std::{collections::BTreeMap, time::Duration};

use nexdesk_media::ControlPipe;
use nexdesk_session::envelope::{encode, unpack};
use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout, timeout_at},
};

#[derive(Clone, Copy, Debug)]
pub(crate) enum CallError {
    Lost,
    Invalid,
    Timeout,
}

type RawReply = Result<(Vec<u8>, Vec<u8>), CallError>;

struct Call {
    id: u64,
    packet: Vec<u8>,
    response: oneshot::Sender<RawReply>,
    deadline: Instant,
}

#[derive(Clone)]
pub(crate) struct Rpc(mpsc::Sender<Call>);

impl Rpc {
    pub fn new(pipe: ControlPipe) -> (Self, JoinHandle<()>) {
        Self::worker(pipe, 12)
    }

    pub fn ordered(pipe: ControlPipe) -> (Self, JoinHandle<()>) {
        Self::worker(pipe, 1)
    }

    fn worker(mut pipe: ControlPipe, window: usize) -> (Self, JoinHandle<()>) {
        let (send, mut calls) = mpsc::channel::<Call>(12);
        let worker = tokio::spawn(async move {
            if !timeout(Duration::from_secs(5), pipe.wait_open())
                .await
                .unwrap_or(false)
            {
                return;
            }
            let mut pending = BTreeMap::<u64, Call>::new();
            let mut outbound: Option<Call> = None;
            loop {
                if pipe.is_closed() {
                    break;
                }
                let now = Instant::now();
                // Each caller owns its deadline, so an expired reply can be
                // discarded without stalling the other request IDs.
                pending.retain(|_, call| call.deadline > now && !call.response.is_closed());
                if let Some(call) = outbound.take()
                    && call.deadline > now
                    && !call.response.is_closed()
                {
                    if pipe.send(&call.packet) {
                        pending.insert(call.id, call);
                    } else {
                        outbound = Some(call);
                    }
                }
                let retry = outbound
                    .as_ref()
                    .map(|call| call.deadline.min(now + Duration::from_millis(5)));
                let wake = pending
                    .values()
                    .map(|call| call.deadline)
                    .min()
                    .into_iter()
                    .chain(retry)
                    .min();
                let ordered_wait = window == 1 && !pending.is_empty();
                let can_submit = outbound.is_none() && pending.len() < window;
                tokio::select! {
                    packet = pipe.recv() => {
                        let Some(packet) = packet else { break };
                        if let Some((id, message, data)) = unpack(&packet)
                            && let Some(call) = pending.remove(&id)
                        {
                            let _ = call.response.send(Ok((message, data)));
                        }
                    }
                    call = calls.recv(), if can_submit => {
                        let Some(call) = call else { break };
                        outbound = Some(call);
                    }
                    _ = async {
                        if let Some(call) = pending.values_mut().next() {
                            call.response.closed().await;
                        }
                    }, if ordered_wait => {}
                    _ = async { sleep_until(wake.unwrap()).await }, if wake.is_some() => {}
                }
            }
        });
        (Self(send), worker)
    }

    pub async fn call<In: Serialize, Out: DeserializeOwned>(
        &self,
        id: u64,
        data: Vec<u8>,
        request: &In,
        deadline: Duration,
    ) -> Result<(Out, Vec<u8>), CallError> {
        let (send, receive) = oneshot::channel();
        let packet = encode(id, request, data).ok_or(CallError::Invalid)?;
        let deadline = Instant::now() + deadline;
        timeout_at(
            deadline,
            self.0.send(Call {
                id,
                packet,
                response: send,
                deadline,
            }),
        )
        .await
        .map_err(|_| CallError::Timeout)?
        .map_err(|_| CallError::Lost)?;
        let (message, binary) = timeout_at(deadline, receive)
            .await
            .map_err(|_| CallError::Timeout)?
            .map_err(|_| {
                if Instant::now() >= deadline {
                    CallError::Timeout
                } else {
                    CallError::Lost
                }
            })??;
        let reply = serde_json::from_slice(&message).map_err(|_| CallError::Invalid)?;
        Ok((reply, binary))
    }

    pub fn closed(&self) -> bool {
        self.0.is_closed()
    }
}

#[cfg(all(test, feature = "webrtc"))]
mod tests {
    use nexdesk_media::{
        CaptureTarget, Codec, ControllerOffer, DesktopMediaSettings, HostMedia, MediaConfig,
    };

    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "needs an isolated local ICE connection"]
    async fn a_late_reply_does_not_interrupt_the_next_request()
    -> Result<(), Box<dyn std::error::Error>> {
        let media = HostMedia::new(MediaConfig {
            capture: CaptureTarget::Pattern,
            codec: Codec::H264,
            fps: 15,
            audio_probe: false,
            #[cfg(target_os = "windows")]
            prefer_mf_h264: false,
        })?;
        let offer = ControllerOffer::desktop().await?;
        let (_host, answer, pipes) = media
            .answer_desktop(
                offer.sdp(),
                DesktopMediaSettings {
                    capture: CaptureTarget::Pattern,
                    extended: false,
                    audio: false,
                    encoding: None,
                    start_paused: false,
                },
            )
            .await?;
        let mut view = offer.apply_answer(&answer).await?;
        let control = view.take_control().expect("controller channel");
        let mut receiver = pipes.control;
        assert!(timeout(Duration::from_secs(5), receiver.wait_open()).await?);
        assert!(timeout(Duration::from_secs(5), control.wait_open()).await?);
        let (rpc, _worker) = Rpc::new(control);

        let (expired, first) = tokio::join!(
            rpc.call::<_, bool>(1, Vec::new(), &true, Duration::from_millis(200)),
            timeout(Duration::from_secs(2), receiver.recv()),
        );
        assert!(matches!(expired, Err(CallError::Timeout)));
        assert_eq!(unpack(&first?.unwrap()).unwrap().0, 1);

        let reply = async {
            let next = timeout(Duration::from_secs(2), receiver.recv())
                .await?
                .unwrap();
            assert_eq!(unpack(&next).unwrap().0, 2);
            let late = encode(1, &false, Vec::new()).unwrap();
            let current = encode(2, &true, Vec::new()).unwrap();
            assert!(timeout(Duration::from_secs(2), receiver.send_wait(&late)).await?);
            assert!(timeout(Duration::from_secs(2), receiver.send_wait(&current)).await?);
            Ok::<_, tokio::time::error::Elapsed>(())
        };
        let (current, replied) = tokio::join!(
            rpc.call::<_, bool>(2, Vec::new(), &true, Duration::from_secs(3)),
            reply,
        );
        replied?;
        assert!(matches!(current, Ok((true, _))));
        Ok(())
    }
}
