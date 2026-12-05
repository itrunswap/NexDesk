#![cfg(target_os = "windows")]

use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, SocketAddr},
    process::{Child, ChildStdin, Command, Stdio},
    time::Duration,
};

use nexdesk_media::{CaptureKind, ControlPipe, FrameSize, Preset, Quality, TransportEngine};
use nexdesk_session::{
    DesktopRequest,
    collaboration::{Capabilities, Problem, Reply, Request, decode, encode},
    connect_desktop,
    control::{Action, ControlMessage},
    pairing::AccessCode,
    transport::NativeFallbackReason,
};
use serde_json::{Value, json};

struct Fixture {
    child: Child,
    input: ChildStdin,
    events: tokio::sync::mpsc::UnboundedReceiver<Value>,
    _root: tempfile::TempDir,
}

impl Fixture {
    fn start(codec: &str, capture: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_twinsill-agent"))
            .args([
                "host",
                "--listen",
                "127.0.0.1:0",
                "--volatile",
                "--codec",
                codec,
            ])
            .args(capture)
            .env("NEXDESK_DATA_DIR", root.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (sender, events) = tokio::sync::mpsc::unbounded_channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Ok(event) = serde_json::from_str(&line)
                    && sender.send(event).is_err()
                {
                    break;
                }
            }
        });
        Self {
            child,
            input,
            events,
            _root: root,
        }
    }

    async fn event(&mut self, name: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(22), async {
            while let Some(event) = self.events.recv().await {
                if event["event"] == name {
                    return event;
                }
            }
            panic!("fixture ended before {name}");
        })
        .await
        .unwrap()
    }

    fn send(&mut self, command: Value) {
        writeln!(self.input, "{command}").unwrap();
        self.input.flush().unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn verify_idle_sender(pipe: &mut ControlPipe, size: FrameSize, codec: &str) {
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut previous_frames = None;
        for id in 1.. {
            let request = encode(id, &Request::Diagnostics, Vec::new()).unwrap();
            assert!(pipe.send(&request));
            let packet = pipe.recv().await.unwrap();
            let (reply_id, reply, body) = decode::<Result<Reply, Problem>>(&packet).unwrap();
            assert_eq!(reply_id, id);
            assert!(body.is_empty());
            let Ok(Reply::Diagnostics { media, .. }) = reply else {
                panic!("expected sender diagnostics, got {reply:?}");
            };
            assert_eq!(media.transport_engine, TransportEngine::NativeUdp);
            assert_eq!(media.video_codec.as_deref(), Some(codec));
            assert_eq!(media.frame_size, Some(size));
            assert!(media.video_frames > 0);
            if previous_frames == Some(media.video_frames) {
                return;
            }
            previous_frames = Some(media.video_frames);
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .expect("sender diagnostics should stay available while no new frames are encoded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn desktop_uses_native_by_default_and_preserves_webrtc_controller_compatibility() {
    let require_native = std::env::var_os("NEXDESK_REQUIRE_NATIVE_TEST").is_some();
    let mut cases = vec![(true, "h264"), (true, "hevc"), (true, "av1")];
    if cfg!(feature = "webrtc") {
        cases.extend([(false, "h264"), (true, "vp8")]);
    }
    for (allow_native, codec) in cases {
        let mut fixture = Fixture::start(codec, &[]);
        let ready = fixture.event("ready").await;
        let address =
            SocketAddr::from((Ipv4Addr::LOCALHOST, ready["port"].as_u64().unwrap() as u16));
        let code = AccessCode::parse(ready["code"].as_str().unwrap().as_bytes()).unwrap();
        let pin = ready["identity"].as_str().unwrap().parse().unwrap();
        let consent = async {
            let offer = fixture.event("request").await;
            assert_eq!(offer["request_input"], false);
            fixture.send(
                json!({"command": "decide", "request": offer["request"], "decision": "view"}),
            );
        };
        let connection = connect_desktop(
            address,
            code,
            Some(pin),
            DesktopRequest {
                input: false,
                resume: None,
                capabilities: Some(Capabilities::CLIPBOARD),
                controller: None,
                force_relay: false,
                system_cursor: false,
                allow_native,
                start_chroma_444: false,
                native_diagnostics: None,
            },
            |_| async { true },
            || {},
        );
        let (connected, ()) = tokio::join!(connection, consent);
        let mut session = connected.unwrap();
        assert_eq!(session.connection.webrtc_fallback, cfg!(feature = "webrtc"));
        let fallback = session.connection.native_fallback_reason;
        let view = &mut session.connection.view;
        if !allow_native || codec == "vp8" {
            assert_eq!(view.engine(), TransportEngine::WebRtc);
            assert_eq!(
                fallback,
                allow_native.then_some(NativeFallbackReason::RemoteUnsupported)
            );
        } else if require_native || !cfg!(feature = "webrtc") {
            assert_eq!(view.engine(), TransportEngine::NativeUdp);
        }
        let mut pipes = view.take_pipes().unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(8), pipes.control.wait_open())
                .await
                .unwrap()
        );
        assert!(
            pipes
                .control
                .send(&ControlMessage::Action(Action::heartbeat(true)).pack())
        );
        let packet = tokio::time::timeout(Duration::from_secs(5), pipes.control.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            ControlMessage::unpack(&packet),
            Some(ControlMessage::State(_))
        ));
        let frame = tokio::time::timeout(Duration::from_secs(12), view.next_frame())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(frame.width > 0 && frame.height > 0);
        let stats = view.stats().await.unwrap();
        assert_eq!(stats.transport_engine, view.engine());
        if view.engine() == TransportEngine::NativeUdp {
            assert!(fallback.is_none());
            let mime = stats.video_codec.as_deref().unwrap();
            assert!(
                mime == "video/H264"
                    || (codec, mime) == ("hevc", "video/H265")
                    || (codec, mime) == ("av1", "video/AV1")
            );
            println!("Native session requested {codec}, received {mime}");
            assert!(stats.decode_ms.is_some());
            assert!(stats.ice.is_some_and(|path| !path.relayed));
            assert!(
                pipes
                    .control
                    .send(&ControlMessage::Action(Action::heartbeat(false)).pack())
            );
            verify_idle_sender(
                pipes.collaboration.as_mut().unwrap(),
                FrameSize {
                    width: frame.width,
                    height: frame.height,
                },
                mime,
            )
            .await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn true_color_can_switch_without_reconnecting() {
    let required = std::env::var_os("NEXDESK_REQUIRE_TRUE_COLOR_TEST").is_some();
    if !nexdesk_media::native_decode_capabilities().await.1 {
        assert!(!required, "NVDEC 4:4:4 is required for this run");
        return;
    }
    let Some(screen) = nexdesk_media::capture_sources(CaptureKind::Screen)
        .ok()
        .and_then(|screens| screens.into_iter().next())
    else {
        assert!(!required, "An interactive Windows display is required");
        return;
    };
    let mut fixture = Fixture::start("hevc", &["--screen", &screen.id.to_string()]);
    let ready = fixture.event("ready").await;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, ready["port"].as_u64().unwrap() as u16));
    let code = AccessCode::parse(ready["code"].as_str().unwrap().as_bytes()).unwrap();
    let pin = ready["identity"].as_str().unwrap().parse().unwrap();
    let consent = async {
        let offer = fixture.event("request").await;
        fixture.send(json!({"command": "decide", "request": offer["request"], "decision": "view"}));
    };
    let connection = connect_desktop(
        address,
        code,
        Some(pin),
        DesktopRequest {
            input: false,
            resume: None,
            capabilities: Some(Capabilities::CLIPBOARD),
            controller: None,
            force_relay: false,
            system_cursor: false,
            allow_native: true,
            start_chroma_444: false,
            native_diagnostics: None,
        },
        |_| async { true },
        || {},
    );
    let (connected, ()) = tokio::join!(connection, consent);
    let mut session = connected.unwrap();
    let view = &mut session.connection.view;
    let stats = view.stats().await.unwrap();
    if !stats.chroma_444_available {
        assert!(!required, "The host did not offer NVENC 4:4:4");
        return;
    }
    assert_eq!(view.engine(), TransportEngine::NativeUdp);
    assert!(!stats.chroma_444);
    assert!(
        view.next_frame()
            .await
            .unwrap()
            .unwrap()
            .windows_texture_444()
            .is_none()
    );
    let mut pipes = view.take_pipes().unwrap();
    let channel = pipes.collaboration.as_mut().unwrap();
    assert!(
        pipes
            .control
            .send(&ControlMessage::Action(Action::heartbeat(true)).pack())
    );
    for (id, active) in [(1, true), (2, false), (3, true)] {
        let quality = Quality {
            chroma_444: Some(active),
            ..Quality::new(Preset::Auto, 60)
        };
        assert!(channel.send(&encode(id, &Request::Quality { quality }, Vec::new()).unwrap()));
        let reply = tokio::time::timeout(Duration::from_secs(5), channel.recv())
            .await
            .unwrap()
            .unwrap();
        let (reply_id, reply, body) = decode::<Result<Reply, Problem>>(&reply).unwrap();
        assert_eq!(reply_id, id);
        assert!(body.is_empty());
        assert!(
            matches!(reply, Ok(Reply::Quality { quality }) if quality.chroma_444 == Some(active))
        );
        tokio::time::timeout(Duration::from_secs(6), async {
            loop {
                let frame = view.next_frame().await.unwrap().unwrap();
                let stats = view.stats().await.unwrap();
                if frame.windows_texture_444().is_some() == active && stats.chroma_444 == active {
                    if active {
                        assert_eq!(stats.encoded_format.as_deref(), Some("HEVC 4:4:4"));
                        assert_eq!(stats.codec_implementation.as_deref(), Some("NVIDIA NVDEC"));
                    }
                    break;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("did not reach true color {active}"));
    }
}
