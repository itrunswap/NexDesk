mod support;

use std::time::Duration;

use nexdesk_transport::{
    Endpoint, EndpointConfig, Error, MasterKey, Role, StreamId, VideoCodec,
    crypto::SessionCrypto,
    packet::{MTU, PacketType},
};
use rand::{RngCore, rngs::OsRng};
use support::{Bottleneck, CASES, Model, Pair, frame, run};
use tokio::{net::UdpSocket, time};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn weak_network_delivers_video_and_prioritizes_input_with_bulk_traffic() {
    for (index, model) in CASES.into_iter().enumerate() {
        let run = time::timeout(Duration::from_secs(10), run(model, index as u64 + 123, 96))
            .await
            .unwrap();
        eprintln!("{}", run.line());
        assert!(run.frames_delivered >= run.frames_sent * 9 / 10);
        assert!(run.input_delivered >= run.input_sent * 6 / 10);
        assert!(run.file_bytes > 0);
        assert!(run.tx.input_queue_latency.percentile_upper_us(50).unwrap() < 2000);
        assert!(run.tx.input_queue_latency.percentile_upper_us(95).unwrap() < 2000);
        if model.loss == 0 {
            assert_eq!(run.network_dropped, 0);
        } else {
            assert!(run.network_dropped > 0);
            assert!(run.rx.video_frames_recovered > 0);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn precise_nack_repairs_an_erased_shard_and_other_channels_still_deliver() {
    let pair = Pair::new(
        Model {
            erase_first_video: true,
            ..CASES[0]
        },
        91,
    )
    .await;
    time::sleep(Duration::from_millis(70)).await;
    let clicks = pair.controller.open_stream(StreamId::ControlInput).unwrap();
    let mut events = pair.host.open_stream(StreamId::ControlInput).unwrap();
    assert!(pair.host.open_stream(StreamId::ControlInput).is_err());
    clicks.send(vec![2, 1]).await.unwrap();
    pair.host.send_audio(vec![1, 3]).unwrap();
    pair.host
        .send_video(frame(30, 8 * 1024, false))
        .await
        .unwrap();
    let (control, audio, repaired) = time::timeout(Duration::from_secs(1), async {
        tokio::join!(
            events.recv(),
            pair.controller.recv_audio(),
            pair.controller.recv_video()
        )
    })
    .await
    .unwrap();
    assert_eq!(control.unwrap(), [2, 1]);
    assert_eq!(audio.unwrap(), [1, 3]);
    assert_eq!(repaired.unwrap().data, vec![30; 8192]);
    let mut sender = pair.host.subscribe_stats();
    let mut receiver = pair.controller.subscribe_stats();
    let (sender, receiver) = time::timeout(Duration::from_secs(1), async {
        tokio::join!(
            sender.wait_for(|stats| stats.video_retransmits != 0),
            receiver.wait_for(|stats| stats.video_nacks_sent != 0),
        )
    })
    .await
    .unwrap();
    assert_eq!(sender.unwrap().video_retransmits, 1);
    assert_eq!(receiver.unwrap().video_nacks_sent, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn five_mbps_turn_keeps_every_frame_and_prioritizes_input() {
    const FRAMES: u32 = 120;
    let model = Model {
        label: "5 Mbps TURN",
        bottleneck: Some(Bottleneck {
            bps: 5_000_000,
            buffer: Duration::from_millis(15),
        }),
        ..CASES[0]
    };
    let pair = Pair::with_config(
        model,
        59,
        EndpointConfig {
            initial_mbps: 4,
            max_mbps: 4,
            relayed: true,
            frame_drop_feedback: true,
            ..EndpointConfig::default()
        },
    )
    .await;
    let send = async {
        let mut clock = time::interval(Duration::from_micros(16_667));
        clock.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
        for index in 1..=FRAMES {
            clock.tick().await;
            let key = index % 30 == 1;
            pair.host
                .send_video(frame(index, if key { 9_000 } else { 6_500 }, key))
                .await
                .unwrap();
            time::sleep(Duration::from_millis(3)).await;
            pair.host.send_input(index.to_be_bytes().to_vec()).unwrap();
        }
    };
    let receive = async {
        for index in 1..=FRAMES {
            let frame = pair.controller.recv_video().await.unwrap();
            assert_eq!(frame.frame_id, index);
        }
    };
    time::timeout(Duration::from_secs(8), async {
        tokio::join!(send, receive);
    })
    .await
    .expect("the five Mbps relay must deliver every video frame");
    time::sleep(Duration::from_millis(100)).await;
    let host = pair.host.stats();
    let client = pair.controller.stats();
    assert_eq!(client.video_frames_dropped, 0);
    assert_eq!(pair.network_counts().1, 0);
    assert_eq!(host.input_queue_latency.samples(), u64::from(FRAMES));
    let p50 = host.input_queue_latency.percentile_upper_us(50).unwrap();
    let p95 = host.input_queue_latency.percentile_upper_us(95).unwrap();
    let max = host.input_queue_latency.percentile_upper_us(100).unwrap();
    println!(
        "5 Mbps/60 fps: {FRAMES}/{FRAMES} frames; P0 queue P50/P95/max {p50}/{p95}/{max} us; max frame send span {} us",
        host.video_send_span_max_us
    );
    assert!(p95 < 1_000);
}

async fn three_mbps_relay(erase_first_video: bool) -> Pair {
    // A 2 Mbps encoder target paces at 2.5 Mbps, leaving room for TURN
    // headers and control traffic on the 3 Mbps bottleneck.
    Pair::with_config(
        Model {
            // Absorb a coarse timer wake without turning this rate-limited
            // path into a packet-loss test under parallel execution.
            bottleneck: Some(Bottleneck {
                bps: 3_000_000,
                buffer: Duration::from_millis(30),
            }),
            erase_first_video,
            ..CASES[0]
        },
        79,
        EndpointConfig {
            initial_mbps: 2,
            max_mbps: 2,
            relayed: true,
            frame_drop_feedback: true,
            ..EndpointConfig::default()
        },
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_mbps_turn_delivers_slow_paced_delta_frames_without_backing_off() {
    const FRAMES: u32 = 8;
    let pair = three_mbps_relay(false).await;
    let produce = async {
        for id in 1..=FRAMES {
            let size = 40_000 + (id as usize % 3) * 5_000;
            pair.host.send_video(frame(id, size, false)).await.unwrap();
        }
    };
    let receive = async {
        let mut sender = pair.host.subscribe_stats();
        for id in 1..=FRAMES {
            let frame = loop {
                tokio::select! {
                    frame = pair.controller.recv_video() => break frame.unwrap(),
                    changed = sender.changed() => {
                        changed.unwrap();
                        let sample = sender.borrow_and_update();
                        assert_eq!(
                            sample.target_bps, 2_000_000,
                            "packet loss={} per mille, queue gradient={} ms, proxy drops={}",
                            sample.loss_rate_permille, sample.owd_gradient_ms, pair.network_counts().1,
                        );
                    }
                }
            };
            assert_eq!(frame.frame_id, id);
            assert_eq!(frame.data.len(), 40_000 + (id as usize % 3) * 5_000);
        }
    };
    let transferred = time::timeout(Duration::from_secs(4), async {
        tokio::join!(produce, receive);
    })
    .await;
    let host = pair.host.stats();
    let receiver = pair.controller.stats();
    println!(
        "3 Mbps relay: {}/{FRAMES} frames, {} frame drops, {} packet drops, {} bps target, {} us max send span",
        receiver.video_frames_received,
        receiver.video_frames_dropped,
        pair.network_counts().1,
        host.target_bps,
        host.video_send_span_max_us,
    );
    transferred.expect("the receiver must keep assembling each paced delta frame");
    assert_eq!(host.target_bps, 2_000_000);
    assert!(host.video_send_span_max_us > 100_000);
    assert_eq!(receiver.video_frames_dropped, 0);
    assert_eq!(pair.network_counts().1, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn late_nack_repairs_a_large_paced_delta_frame() {
    let pair = three_mbps_relay(true).await;
    let mut receiver = pair.controller.subscribe_stats();
    time::timeout(
        Duration::from_secs(1),
        receiver.wait_for(|stats| stats.srtt_us != 0),
    )
    .await
    .unwrap()
    .unwrap();

    pair.host.send_video(frame(1, 45_000, false)).await.unwrap();
    let received = time::timeout(Duration::from_secs(1), pair.controller.recv_video())
        .await
        .expect("a paced frame must still be repairable after 80 ms")
        .unwrap();
    assert_eq!(received.data, vec![1; 45_000]);
    assert_eq!(pair.network_counts().1, 1);
    let mut sender = pair.host.subscribe_stats();
    let sample = time::timeout(
        Duration::from_secs(1),
        sender.wait_for(|stats| stats.video_retransmits != 0),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(sample.video_retransmits, 1);
    assert!(sample.video_send_span_max_us > 100_000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_large_paced_keyframe_survives_while_new_frames_arrive() {
    let pair = Pair::with_config(
        Model {
            bottleneck: Some(Bottleneck {
                bps: 5_000_000,
                buffer: Duration::from_millis(30),
            }),
            ..CASES[0]
        },
        83,
        EndpointConfig {
            initial_mbps: 3,
            max_mbps: 3,
            relayed: true,
            frame_drop_feedback: true,
            ..EndpointConfig::default()
        },
    )
    .await;
    let true_color_frame = |id, size, key| {
        let mut video = frame(id, size, key);
        video.codec = VideoCodec::Hevc;
        video.flags.bt709_full = true;
        video.flags.chroma_444 = true;
        video
    };
    // A 300 KB keyframe takes over 500 ms even at the full pacing rate.
    const LARGE_KEY: usize = 300_000;
    let started = time::Instant::now();
    pair.host
        .send_video(true_color_frame(1, LARGE_KEY, true))
        .await
        .unwrap();
    let produce = async {
        for id in 2..=10 {
            time::sleep(Duration::from_millis(16)).await;
            pair.host
                .send_video(true_color_frame(id, 2_048, id == 5))
                .await
                .unwrap();
        }
    };
    let receive = async {
        let mut seen = None;
        while seen != Some(5) {
            let key = pair.controller.recv_video().await.unwrap();
            if seen.is_none() {
                assert_eq!(key.frame_id, 1);
                assert_eq!(key.data, vec![1; LARGE_KEY]);
                assert!(key.flags.key_frame && key.flags.chroma_444);
                let elapsed = started.elapsed();
                assert!(elapsed > Duration::from_millis(500));
                eprintln!("300 KB HEVC 4:4:4 keyframe delivered in {elapsed:?}");
            }
            seen = Some(key.frame_id);
        }
    };
    time::timeout(Duration::from_secs(2), async {
        tokio::join!(produce, receive);
    })
    .await
    .expect("the first keyframe and its queued replacement must complete");
    assert_eq!(pair.network_counts().1, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rate_decreases_on_a_growing_udp_queue_then_recovers() {
    let model = Model {
        label: "UDP queue ramp",
        ramp: true,
        ..CASES[0]
    };
    let run = time::timeout(Duration::from_secs(9), run(model, 18, 170))
        .await
        .unwrap();
    eprintln!("{}", run.line());
    assert!(run.overuse, "{}", run.line());
    // The first probe may run before the delayed reports arrive. Require an
    // actual decrease during overuse even if it starts above the initial rate.
    let backoff = run
        .backoff_target_bps
        .unwrap_or_else(|| panic!("{}", run.line()));
    assert!((1_000_000..=30_000_000).contains(&run.min_target_bps));
    assert!(run.last_target_bps > backoff);
    assert!(run.last_target_bps <= 30_000_000);
}

#[tokio::test]
async fn invalid_datagrams_leave_the_udp_endpoint_usable_and_close_releases_streams() {
    let source = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    source.connect(socket.local_addr().unwrap()).await.unwrap();
    let mut master = MasterKey::new([0; 32]);
    OsRng.fill_bytes(&mut *master);
    let id = OsRng.next_u32();
    let endpoint = Endpoint::connect(
        socket,
        source.local_addr().unwrap(),
        master.clone(),
        id,
        Role::Controller,
        EndpointConfig::default(),
    )
    .await
    .unwrap();
    let relay = endpoint.open_stream(StreamId::ControlInput).unwrap();
    let mut sender = SessionCrypto::new(master, id, Role::Host).unwrap();
    let payload = [0, 0, 0, 0, 0, 0, 0, 1, 99];
    let mut packet = [0; MTU];
    let length = sender
        .seal(PacketType::InputUnreliable, 0, 0, &payload, &mut packet)
        .unwrap();
    let mut forged = packet;
    forged[8..16].copy_from_slice(&1024u64.to_be_bytes());
    source.send(&[0; MTU + 128]).await.unwrap();
    source.send(&forged[..length]).await.unwrap();
    source.send(&packet[..length]).await.unwrap();
    assert_eq!(
        time::timeout(Duration::from_secs(1), endpoint.recv_input())
            .await
            .unwrap()
            .unwrap(),
        [99],
    );
    source.send(&packet[..length]).await.unwrap();
    assert!(
        time::timeout(Duration::from_millis(70), endpoint.recv_input())
            .await
            .is_err()
    );
    let mut stats = endpoint.subscribe_stats();
    let stats = time::timeout(
        Duration::from_secs(1),
        stats.wait_for(|sample| sample.packets_received != 0),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(stats.packets_received, 1);
    drop(stats);
    endpoint.close().await.unwrap();
    assert!(matches!(relay.send(vec![1]).await, Err(Error::Closed)));
}
