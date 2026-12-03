use std::time::Duration;

use nexdesk_media::ControlPipe;
use nexdesk_session::envelope::{encode, unpack};
use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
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
    pub fn new(mut pipe: ControlPipe) -> (Self, JoinHandle<()>) {
        let (send, mut calls) = mpsc::channel::<Call>(12);
        let worker = tokio::spawn(async move {
            if !timeout(Duration::from_secs(5), pipe.wait_open())
                .await
                .unwrap_or(false)
            {
                return;
            }
            loop {
                let Some(call) = (tokio::select! {
                    reply = pipe.recv() => {
                        if reply.is_some() { continue; }
                        None
                    },
                    call = calls.recv() => call,
                }) else {
                    return;
                };
                if call.response.is_closed() {
                    continue;
                }
                if call.deadline <= Instant::now() {
                    let _ = call.response.send(Err(CallError::Timeout));
                    continue;
                }
                let exchange = async {
                    if !pipe.send_wait(&call.packet).await {
                        return Err(CallError::Lost);
                    }
                    while let Some(reply) = pipe.recv().await {
                        if let Some((id, message, data)) = unpack(&reply)
                            && id == call.id
                        {
                            return Ok((message, data));
                        }
                    }
                    Err(CallError::Lost)
                };
                let reply = timeout_at(call.deadline, exchange)
                    .await
                    .unwrap_or(Err(CallError::Timeout));
                let _ = call.response.send(reply);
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
            .map_err(|_| CallError::Lost)??;
        let reply = serde_json::from_slice(&message).map_err(|_| CallError::Invalid)?;
        Ok((reply, binary))
    }

    pub fn closed(&self) -> bool {
        self.0.is_closed()
    }
}

#[cfg(test)]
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
