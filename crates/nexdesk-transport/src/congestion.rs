use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use crate::{
    crypto::REPLAY_WINDOW, fec::loss_ratio, pacer::wire_rate_bps, packet::MTU, video::SHARD_PAYLOAD,
};

pub(crate) const REPORT_INTERVAL: Duration = Duration::from_millis(50);
const REORDER_GRACE: Duration = Duration::from_millis(35);
const LOSS_WINDOW: usize = REPLAY_WINDOW;
const MIN_BPS: u32 = 1_000_000;
const MAX_BPS: u32 = 80_000_000;
const IDLE_BACKOFF_FLOOR: u32 = 4_000_000;
const BACKOFF_WINDOWS: u8 = 4;
const PROBE_INTERVAL: Duration = Duration::from_millis(500);
const QUEUE_WINDOW: Duration = Duration::from_millis(500);
const QUEUE_BACKOFF_WINDOWS: u8 = 2;
const QUEUE_RTT_INCREASE: Duration = Duration::from_millis(20);
const RTT_SAMPLE_TTL: Duration = Duration::from_secs(1);
const RTT_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const RTT_REFRESH_STEP: Duration = Duration::from_millis(5);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CongestionState {
    #[default]
    Normal,
    Overuse,
    Recover,
}

/// Bounded histogram of the time from accepting input to its first UDP send.
#[derive(Clone, Copy, Debug, Default)]
pub struct InputLatency {
    buckets: [u64; 18],
}

const INPUT_US: [u32; 18] = [
    50,
    100,
    200,
    300,
    500,
    750,
    1000,
    1250,
    1500,
    1750,
    1999,
    2500,
    3000,
    5000,
    10000,
    20000,
    50000,
    u32::MAX,
];

impl InputLatency {
    pub fn samples(self) -> u64 {
        self.buckets.iter().sum()
    }

    /// Upper bound of the bucket containing the requested percentile.
    pub fn percentile_upper_us(self, percentile: u8) -> Option<u32> {
        if self.samples() == 0 || !(1..=100).contains(&percentile) {
            return None;
        }
        let rank = (u128::from(self.samples()) * u128::from(percentile)).div_ceil(100);
        self.buckets
            .iter()
            .zip(INPUT_US)
            .scan(0u128, |total, (&count, upper)| {
                *total += u128::from(count);
                Some((*total, upper))
            })
            .find(|&(total, _)| total >= rank)
            .map(|(_, upper)| upper)
    }

    pub(crate) fn record(&mut self, duration: Duration) {
        let micros = duration.as_micros().min(u128::from(u32::MAX)) as u32;
        let bucket = INPUT_US.partition_point(|&upper| upper < micros);
        self.buckets[bucket] += 1;
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TransportStats {
    pub packets_sent: u64,
    pub packets_received: u64,
    pub audio_packets_sent: u64,
    pub audio_packets_received: u64,
    pub video_frames_received: u64,
    pub video_frames_dropped: u64,
    pub video_frames_recovered: u64,
    pub fec_recovered_shards: u64,
    pub video_nacks_sent: u64,
    pub video_retransmits: u64,
    pub video_send_span_max_us: u32,
    pub video_send_budget_misses: u64,
    pub keyframe_requests_received: u64,
    pub keyframe_requests_sent: u64,
    pub reliable_retransmits: u64,
    pub input_redundant_packets: u64,
    pub min_rtt_us: u32,
    pub srtt_us: u32,
    /// Loss and throughput measured by the other endpoint.
    pub loss_rate_permille: u16,
    pub local_loss_rate_permille: u16,
    pub rx_bps: u32,
    pub owd_gradient_ms: i16,
    pub target_bps: u32,
    pub congestion: CongestionState,
    pub input_queue_latency: InputLatency,
}

impl TransportStats {
    /// When repair traffic is expected, leave part of the pacer's wire rate
    /// available for parity, shard rounding and retransmissions.
    pub fn encoder_bitrate_bps(&self, fps: u32) -> u32 {
        if self.target_bps <= MIN_BPS || self.loss_rate_permille == 0 {
            return self.target_bps;
        }
        let wire = wire_rate_bps(self.target_bps);
        let repairs = wire / 10;
        let padding = 2 * MTU as u64 * 8 * u64::from(fps.clamp(1, 240));
        let payload = wire.saturating_sub(repairs + padding) * 2_000
            / (2_000 + u64::from(loss_ratio(self.loss_rate_permille)))
            * SHARD_PAYLOAD as u64
            / MTU as u64;
        payload.clamp(u64::from(MIN_BPS), u64::from(self.target_bps)) as u32
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReceiverReport {
    pub(crate) min_rtt_us: u32,
    pub(crate) srtt_us: u32,
    pub(crate) owd_gradient_ms: i16,
    pub(crate) loss_rate_permille: u16,
    pub(crate) rx_bps: u32,
    pub(crate) fec_recovered: u32,
    pub(crate) frames_dropped: Option<u32>,
}

pub(crate) struct Controller {
    state: CongestionState,
    target: u32,
    cap: u32,
    gradient_windows: u8,
    loss_windows: u8,
    frame_loss_windows: u8,
    fec_windows: u8,
    relayed: bool,
    min_rtt: Option<Duration>,
    rtt_window_min: Option<Duration>,
    rtt_window_started: Instant,
    queue_windows: u8,
    queue_window_started: Option<Instant>,
    last_window: Option<Instant>,
    last_increase: Instant,
    window_report: ReceiverReport,
    latest: ReceiverReport,
}

impl Controller {
    pub(crate) fn set_cap(&mut self, cap: u32) {
        self.cap = cap.clamp(MIN_BPS, MAX_BPS);
        self.target = self.target.min(self.cap);
    }

    pub(crate) fn new(now: Instant, initial: u32, cap: u32) -> Self {
        let cap = cap.clamp(MIN_BPS, MAX_BPS);
        Self {
            state: CongestionState::Normal,
            target: initial.clamp(MIN_BPS, cap),
            cap,
            gradient_windows: 0,
            loss_windows: 0,
            frame_loss_windows: 0,
            fec_windows: 0,
            relayed: false,
            min_rtt: None,
            rtt_window_min: None,
            rtt_window_started: now,
            queue_windows: 0,
            queue_window_started: None,
            last_window: None,
            last_increase: now,
            window_report: ReceiverReport::default(),
            latest: ReceiverReport::default(),
        }
    }

    pub(crate) fn with_relay(mut self, relayed: bool) -> Self {
        self.relayed = relayed;
        self
    }

    pub(crate) fn report(
        &mut self,
        sample: ReceiverReport,
        now: Instant,
        video_active: bool,
        rtt: Option<Duration>,
    ) {
        self.latest = sample;
        // Reports may arrive once per video frame. Count time windows instead
        // of treating repeated copies of the same measurement as fresh samples.
        let elapsed = self.last_window.map_or(REPORT_INTERVAL, |last| now - last);
        if elapsed < REPORT_INTERVAL {
            return;
        }
        if elapsed >= REPORT_INTERVAL * 2 {
            self.gradient_windows = 0;
            self.loss_windows = 0;
            self.frame_loss_windows = 0;
            self.fec_windows = 0;
        }
        self.last_window = Some(now);
        let previous = std::mem::replace(&mut self.window_report, sample);
        let dropped = sample.frames_dropped.map_or(0, |total| {
            total.saturating_sub(previous.frames_dropped.unwrap_or_default())
        });
        let recovered = sample.fec_recovered.saturating_sub(previous.fec_recovered);
        let received_bits = f64::from(sample.rx_bps) * elapsed.as_secs_f64();
        let fec_busy =
            recovered >= 3 && f64::from(recovered) * (MTU * 8) as f64 >= received_bits * 0.08;
        let network_pressure =
            sample.loss_rate_permille > 0 || recovered > 0 || sample.owd_gradient_ms > 5;
        let lossy = sample.loss_rate_permille > 50;
        if video_active && sample.owd_gradient_ms > 8 {
            self.gradient_windows = self.gradient_windows.saturating_add(1);
        } else {
            self.gradient_windows = 0;
        }
        if video_active && lossy {
            self.loss_windows = self.loss_windows.saturating_add(1);
        } else {
            self.loss_windows = 0;
        }
        self.frame_loss_windows = if video_active && network_pressure && dropped > 0 {
            self.frame_loss_windows.saturating_add(1)
        } else {
            0
        };
        self.fec_windows = if video_active && fec_busy {
            self.fec_windows.saturating_add(1)
        } else {
            0
        };
        let standing_queue = if self.relayed
            && let Some(rtt) = rtt
        {
            let baseline = self.update_min_rtt(rtt, now);
            video_active
                && sample.rx_bps >= MIN_BPS
                && rtt.saturating_sub(baseline) >= QUEUE_RTT_INCREASE
        } else {
            false
        };
        if !standing_queue || elapsed > QUEUE_WINDOW {
            self.queue_windows = 0;
            self.queue_window_started = None;
        }
        if standing_queue {
            // Feedback arrives every 50 ms. Require two full 500 ms windows
            // before treating a stationary RTT increase as congestion.
            let started = self.queue_window_started.get_or_insert(now);
            if now - *started >= QUEUE_WINDOW {
                *started = now;
                self.queue_windows = self.queue_windows.saturating_add(1);
            }
        }
        let severe_queue = self.queue_windows >= QUEUE_BACKOFF_WINDOWS;
        let severe_network = self.relayed
            && video_active
            && ((network_pressure && dropped >= 2)
                || self.frame_loss_windows >= 2
                || self.fec_windows >= 2
                || sample.loss_rate_permille >= 120 && self.loss_windows >= 2);
        let severe = severe_network || severe_queue;
        if self.gradient_windows >= BACKOFF_WINDOWS || lossy || severe {
            if video_active {
                let target = u64::from(self.target);
                let received = u64::from(sample.rx_bps);
                let backed_off = if severe && received >= u64::from(MIN_BPS) {
                    // Receiver throughput is on-wire. Reserve room for parity,
                    // encryption and short bursts in the encoder's media rate.
                    let usable_percent = if severe_network { 80 } else { 85 };
                    let usable = received * usable_percent / 100;
                    usable.min(target * 85 / 100)
                } else if received * 2 < target {
                    // Low throughput just after idle is an application-limited
                    // sample. Use the previous target until sustained loss.
                    let floor = if self.loss_windows >= BACKOFF_WINDOWS {
                        MIN_BPS
                    } else {
                        IDLE_BACKOFF_FLOOR
                    };
                    (target * 85 / 100).max(u64::from(floor))
                } else {
                    (received * 85 / 100).max(target * 75 / 100)
                };
                self.target = backed_off.clamp(u64::from(MIN_BPS), target) as u32;
            }
            self.state = CongestionState::Overuse;
            self.last_increase = now;
            // Give the lower target time to drain the queue before cutting again.
            self.queue_windows = 0;
            self.queue_window_started = standing_queue.then_some(now);
            return;
        }
        if !standing_queue && sample.owd_gradient_ms <= 2 && sample.loss_rate_permille < 10 {
            if self.state == CongestionState::Overuse {
                self.state = CongestionState::Recover;
                self.last_increase = now;
            }
            if now - self.last_increase >= PROBE_INTERVAL {
                if video_active
                    && (!self.relayed
                        || (dropped == 0 && !fec_busy && sample.rx_bps >= self.target / 2))
                {
                    let step = if self.relayed && self.target < 8_000_000 {
                        // Probe in smaller steps when audio, FEC and file traffic
                        // share a low-bandwidth relay queue.
                        (self.target / 10).min(500_000)
                    } else {
                        (self.target / 5).max(1_000_000)
                    };
                    self.target = (self.target + step).min(self.cap);
                }
                self.last_increase = now;
                self.state = CongestionState::Normal;
            }
        }
    }

    fn update_min_rtt(&mut self, rtt: Duration, now: Instant) -> Duration {
        let mut baseline = self.min_rtt.unwrap_or(rtt).min(rtt);
        if now - self.rtt_window_started >= RTT_REFRESH_INTERVAL {
            if let Some(recent_min) = self.rtt_window_min.take() {
                // Age toward the recent minimum in small steps so a loaded
                // sample cannot instantly replace a previously clear path.
                baseline = (baseline + RTT_REFRESH_STEP).min(recent_min).min(rtt);
            }
            self.rtt_window_started = now;
        }
        self.min_rtt = Some(baseline);
        self.rtt_window_min = Some(self.rtt_window_min.map_or(rtt, |min| min.min(rtt)));
        baseline
    }

    pub(crate) fn allow_bulk(&self) -> bool {
        self.state != CongestionState::Overuse && self.latest.owd_gradient_ms <= 0
    }

    pub(crate) fn write_stats(&self, stats: &mut TransportStats) {
        stats.loss_rate_permille = self.latest.loss_rate_permille;
        stats.rx_bps = self.latest.rx_bps;
        stats.owd_gradient_ms = self.latest.owd_gradient_ms;
        stats.target_bps = self.target;
        stats.congestion = self.state;
    }
}

#[derive(Default)]
pub(crate) struct Rtt {
    min_us: u32,
    smoothed_us: u32,
    deviation_us: u32,
    latest: Option<(Instant, u32)>,
}

impl Rtt {
    pub(crate) fn update(&mut self, sample: Duration, now: Instant) {
        let sample = sample.as_micros().clamp(1, 10_000_000) as u32;
        self.latest = Some((now, sample));
        if self.smoothed_us == 0 {
            self.min_us = sample;
            self.smoothed_us = sample;
            self.deviation_us = sample / 2;
            return;
        }
        self.min_us = self.min_us.min(sample);
        let delta = self.smoothed_us.abs_diff(sample);
        self.deviation_us = (self.deviation_us * 3 + delta) / 4;
        self.smoothed_us = (self.smoothed_us * 7 + sample) / 8;
    }

    pub(crate) fn current(&self, now: Instant) -> Option<Duration> {
        let (measured, sample) = self.latest?;
        (now - measured < RTT_SAMPLE_TTL).then(|| Duration::from_micros(u64::from(sample)))
    }

    pub(crate) fn smoothed(&self) -> Option<Duration> {
        (self.smoothed_us != 0).then(|| Duration::from_micros(u64::from(self.smoothed_us)))
    }

    pub(crate) fn rto(&self, input: bool) -> Duration {
        let floor = if input { 15_000 } else { 50_000 };
        let micros = if self.smoothed_us == 0 {
            floor
        } else {
            (self.smoothed_us + 4 * self.deviation_us).clamp(floor, 250_000)
        };
        Duration::from_micros(u64::from(micros))
    }
}

struct Loss {
    seen: [bool; LOSS_WINDOW],
    highest: u64,
    settled: u64,
    expected: u64,
    lost: u64,
    watermarks: VecDeque<(Instant, u64)>,
}

impl Default for Loss {
    fn default() -> Self {
        Self {
            seen: [false; LOSS_WINDOW],
            highest: 0,
            settled: 0,
            expected: 0,
            lost: 0,
            watermarks: VecDeque::with_capacity(16),
        }
    }
}

impl Loss {
    fn observe(&mut self, sequence: u64, now: Instant) {
        if sequence <= self.settled {
            return;
        }
        if sequence > self.highest {
            self.settle(sequence.saturating_sub(LOSS_WINDOW as u64));
            self.highest = sequence;
            if let Some((start, end)) = self.watermarks.back_mut()
                && now - *start < Duration::from_millis(5)
            {
                *end = sequence;
            } else {
                self.watermarks.push_back((now, sequence));
            }
        }
        self.seen[(sequence % LOSS_WINDOW as u64) as usize] = true;
        self.advance(now);
    }

    fn settle(&mut self, until: u64) {
        if until <= self.settled {
            return;
        }
        let seen = (self.settled + 1..=until.min(self.highest))
            .filter(|seq| {
                let index = (seq % LOSS_WINDOW as u64) as usize;
                std::mem::take(&mut self.seen[index])
            })
            .count() as u64;
        let expected = until - self.settled;
        self.settled = until;
        self.expected = self.expected.saturating_add(expected);
        self.lost = self.lost.saturating_add(expected - seen);
    }

    fn advance(&mut self, now: Instant) {
        while let Some(&(at, end)) = self.watermarks.front() {
            if now - at < REORDER_GRACE + Duration::from_millis(5) && self.watermarks.len() < 16 {
                break;
            }
            self.watermarks.pop_front();
            self.settle(end);
        }
    }
}

pub(crate) struct Measurements {
    start: Instant,
    bytes: usize,
    loss: Loss,
    recent_loss: VecDeque<(u64, u64)>,
    owd_origin: Option<u32>,
    window_min_us: Option<i32>,
    previous_min_us: Option<i32>,
    latest: ReceiverReport,
}

impl Measurements {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            start: now,
            bytes: 0,
            loss: Loss::default(),
            recent_loss: VecDeque::with_capacity(4),
            owd_origin: None,
            window_min_us: None,
            previous_min_us: None,
            latest: ReceiverReport::default(),
        }
    }

    pub(crate) fn observe(
        &mut self,
        sequence: u64,
        length: usize,
        send_us: u32,
        arrival_us: u32,
        now: Instant,
    ) {
        self.bytes += length;
        self.loss.observe(sequence, now);
        let offset = arrival_us.wrapping_sub(send_us);
        let sample = offset.wrapping_sub(*self.owd_origin.get_or_insert(offset)) as i32;
        self.window_min_us = Some(self.window_min_us.map_or(sample, |min| min.min(sample)));
    }

    pub(crate) fn report(&mut self, now: Instant, rtt: &Rtt, fec_recovered: u64) -> ReceiverReport {
        let elapsed = now - self.start;
        if elapsed >= REPORT_INTERVAL {
            self.loss.advance(now);
            if self.recent_loss.len() == 4 {
                self.recent_loss.pop_front();
            }
            self.recent_loss.push_back((
                std::mem::take(&mut self.loss.expected),
                std::mem::take(&mut self.loss.lost),
            ));
            let (expected, lost) = self
                .recent_loss
                .iter()
                .fold((0u128, 0u128), |(e, l), &(a, b)| {
                    (e + u128::from(a), l + u128::from(b))
                });
            self.latest.loss_rate_permille = (lost * 1000 / expected.max(1)) as u16;
            let bps = (std::mem::take(&mut self.bytes) as u128 * 8_000_000) / elapsed.as_micros();
            self.latest.rx_bps = bps.min(u128::from(u32::MAX)) as u32;
            self.latest.owd_gradient_ms = match self.window_min_us.take() {
                Some(min) => self.previous_min_us.replace(min).map_or(0, |previous| {
                    ((i64::from(min) - i64::from(previous)) / 1000)
                        .clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
                }),
                None => 0,
            };
            self.start = now;
        }
        self.latest.min_rtt_us = rtt.min_us;
        self.latest.srtt_us = rtt.smoothed_us;
        self.latest.fec_recovered = fec_recovered.min(u64::from(u32::MAX)) as u32;
        self.latest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_gradient_backs_off_then_recovers_under_limit() {
        let now = Instant::now();
        let mut gcc = Controller::new(now, 10_000_000, 12_000_000);
        let slow = ReceiverReport {
            owd_gradient_ms: 9,
            rx_bps: 4_000_000,
            ..ReceiverReport::default()
        };
        for milliseconds in [0, 9, 20, 50, 59] {
            gcc.report(slow, now + Duration::from_millis(milliseconds), true, None);
            assert_eq!(gcc.target, 10_000_000);
        }
        gcc.report(slow, now + Duration::from_millis(100), true, None);
        assert_eq!(gcc.target, 10_000_000);
        gcc.report(slow, now + Duration::from_millis(150), true, None);
        assert_eq!(gcc.state, CongestionState::Overuse);
        assert_eq!(gcc.target, 8_500_000);
        assert!(!gcc.allow_bulk());
        let clean = ReceiverReport::default();
        gcc.report(clean, now + Duration::from_millis(200), true, None);
        assert_eq!(gcc.state, CongestionState::Recover);
        gcc.report(clean, now + Duration::from_millis(650), true, None);
        assert_eq!(gcc.target, 8_500_000);
        gcc.report(clean, now + Duration::from_millis(700), true, None);
        assert_eq!(gcc.target, 10_200_000);
        gcc.report(clean, now + Duration::from_millis(1200), true, None);
        assert_eq!(gcc.target, 12_000_000);
        gcc.report(
            ReceiverReport {
                loss_rate_permille: 51,
                ..clean
            },
            now + Duration::from_secs(21),
            true,
            None,
        );
        assert_eq!(gcc.target, 10_200_000);
    }

    #[test]
    fn a_scroll_burst_after_idle_preserves_the_estimated_capacity() {
        let now = Instant::now();
        let mut gcc = Controller::new(now, 16_000_000, 20_000_000);
        let idle = ReceiverReport {
            rx_bps: 1_000_000,
            ..ReceiverReport::default()
        };
        for index in 0..10 {
            gcc.report(idle, now + REPORT_INTERVAL * index, false, None);
        }
        let burst = ReceiverReport {
            owd_gradient_ms: 10,
            ..idle
        };
        for index in 10..13 {
            gcc.report(burst, now + REPORT_INTERVAL * index, true, None);
            assert_eq!(gcc.target, 16_000_000);
        }
        gcc.report(idle, now + REPORT_INTERVAL * 13, true, None);
        assert_ne!(gcc.state, CongestionState::Overuse);
        assert!(gcc.target >= 16_000_000);
    }

    #[test]
    fn only_sustained_loss_can_pass_the_application_limited_floor() {
        let now = Instant::now();
        let mut gcc = Controller::new(now, 4_500_000, 10_000_000);
        let loss = ReceiverReport {
            rx_bps: 1_000_000,
            loss_rate_permille: 90,
            ..ReceiverReport::default()
        };
        for index in 0..3 {
            gcc.report(loss, now + REPORT_INTERVAL * index, true, None);
            assert_eq!(gcc.target, 4_000_000);
        }
        gcc.report(loss, now + REPORT_INTERVAL * 3, true, None);
        assert_eq!(gcc.target, 3_400_000);
        gcc.set_cap(2_000_000);
        gcc.report(loss, now + REPORT_INTERVAL * 4, true, None);
        assert_eq!(gcc.target, 1_500_000);
    }

    #[test]
    fn frame_drops_and_fec_pressure_fit_a_five_mbps_relay() {
        let now = Instant::now();
        for (frames, shards) in [(1u32, 0u32), (0, 4)] {
            let mut gcc = Controller::new(now, 24_000_000, 30_000_000).with_relay(true);
            let report = |window| ReceiverReport {
                rx_bps: 4_900_000,
                owd_gradient_ms: if frames > 0 { 6 } else { 0 },
                fec_recovered: shards * window,
                frames_dropped: Some(frames * window),
                ..ReceiverReport::default()
            };
            gcc.report(report(1), now, true, None);
            assert_eq!(gcc.target, 24_000_000);
            gcc.report(report(1), now + Duration::from_millis(16), true, None);
            assert_eq!(gcc.target, 24_000_000);
            gcc.report(report(2), now + REPORT_INTERVAL, true, None);
            assert_eq!(gcc.target, 3_920_000);
            assert!(!gcc.allow_bulk());
        }
    }

    #[test]
    fn frame_drops_without_network_pressure_do_not_cut_the_relay_rate() {
        let now = Instant::now();
        let mut gcc = Controller::new(now, 4_000_000, 5_000_000).with_relay(true);
        for window in 1..=4 {
            gcc.report(
                ReceiverReport {
                    rx_bps: 1_875_000,
                    owd_gradient_ms: 5,
                    frames_dropped: Some(window * 2),
                    ..Default::default()
                },
                now + REPORT_INTERVAL * window,
                true,
                None,
            );
            assert_eq!(gcc.target, 4_000_000);
            assert_ne!(gcc.state, CongestionState::Overuse);
        }
    }

    #[test]
    fn standing_queue_fits_a_lossless_five_mbps_relay() {
        let now = Instant::now();
        let mut gcc = Controller::new(now, 9_700_000, 48_000_000).with_relay(true);
        let report = ReceiverReport {
            rx_bps: 4_900_000,
            ..Default::default()
        };
        let baseline = Some(Duration::from_millis(27));
        let queued = Some(Duration::from_millis(65));
        gcc.report(report, now, false, baseline);

        let onset = now + PROBE_INTERVAL;
        for tick in 0..20 {
            gcc.report(report, onset + REPORT_INTERVAL * tick, true, queued);
            assert_eq!(gcc.target, 9_700_000, "50 ms feedback window {tick}");
        }
        let backoff = onset + QUEUE_WINDOW * 2;
        gcc.report(report, backoff, true, queued);
        assert_eq!(gcc.target, 4_165_000);
        assert_eq!(gcc.state, CongestionState::Overuse);
        assert!(!gcc.allow_bulk());

        for tick in 1..=12 {
            gcc.report(report, backoff + REPORT_INTERVAL * tick, true, queued);
            assert_eq!(gcc.target, 4_165_000);
        }
        let drained = backoff + REPORT_INTERVAL * 13;
        gcc.report(report, drained, true, baseline);
        assert_eq!(gcc.state, CongestionState::Recover);
        gcc.report(report, drained + PROBE_INTERVAL, true, baseline);
        assert_eq!(gcc.target, 4_581_500);
    }

    #[test]
    fn relay_only_counts_continuous_queue_windows_with_video_and_throughput() {
        let now = Instant::now();
        let baseline = Some(Duration::from_millis(27));
        let queued = Some(Duration::from_millis(65));
        let report = ReceiverReport {
            rx_bps: 4_900_000,
            ..Default::default()
        };
        let quiet = ReceiverReport {
            rx_bps: MIN_BPS - 1,
            ..report
        };
        for (sample, streaming, rtt) in [
            (report, false, queued),
            (quiet, true, queued),
            (report, true, None),
            (report, true, baseline),
        ] {
            let mut gcc = Controller::new(now, 9_700_000, 9_700_000).with_relay(true);
            gcc.report(report, now, false, baseline);
            gcc.report(report, now + QUEUE_WINDOW, true, queued);
            gcc.report(report, now + QUEUE_WINDOW * 2, true, queued);
            gcc.report(
                sample,
                now + QUEUE_WINDOW * 2 + REPORT_INTERVAL,
                streaming,
                rtt,
            );
            assert_eq!(gcc.queue_windows, 0);
            gcc.report(report, now + QUEUE_WINDOW * 3, true, queued);
            assert_eq!(gcc.target, 9_700_000);
        }
    }

    #[test]
    fn relay_rtt_baseline_ages_gradually_and_accepts_new_lows_immediately() {
        let now = Instant::now();
        let mut gcc = Controller::new(now, 9_700_000, 48_000_000).with_relay(true);
        for (second, rtt, expected) in [
            (0, 27, 27),
            (30, 70, 27),
            (55, 65, 27),
            (60, 90, 32),
            (75, 23, 23),
        ] {
            gcc.report(
                ReceiverReport::default(),
                now + Duration::from_secs(second),
                false,
                Some(Duration::from_millis(rtt)),
            );
            assert_eq!(gcc.min_rtt, Some(Duration::from_millis(expected)));
        }
    }

    #[test]
    fn direct_paths_continue_to_probe_with_high_rtt() {
        let now = Instant::now();
        let mut gcc = Controller::new(now, 9_700_000, 48_000_000);
        let report = ReceiverReport {
            rx_bps: 4_900_000,
            ..Default::default()
        };
        gcc.report(report, now, false, Some(Duration::from_millis(27)));
        gcc.report(
            report,
            now + PROBE_INTERVAL,
            true,
            Some(Duration::from_millis(65)),
        );
        assert_eq!(gcc.target, 11_640_000);
        assert_eq!(gcc.min_rtt, None);
    }

    #[test]
    fn current_rtt_expires_without_new_pong_samples() {
        let now = Instant::now();
        let mut rtt = Rtt::default();
        assert_eq!(rtt.current(now), None);
        rtt.update(Duration::from_millis(27), now);
        let newer = now + Duration::from_millis(250);
        rtt.update(Duration::from_millis(65), newer);
        assert_eq!(rtt.current(newer), Some(Duration::from_millis(65)));
        assert_eq!(rtt.current(newer + RTT_SAMPLE_TTL), None);
        assert!(rtt.smoothed().is_some());
    }

    #[test]
    fn a_clean_relay_probes_with_half_target_utilization() {
        let now = Instant::now();
        let mut gcc = Controller::new(now, 1_500_000, 4_000_000).with_relay(true);
        gcc.state = CongestionState::Overuse;
        let mut clean = ReceiverReport {
            rx_bps: 750_000,
            frames_dropped: Some(0),
            ..Default::default()
        };
        gcc.report(clean, now, true, None);
        assert_eq!(gcc.state, CongestionState::Recover);
        gcc.report(clean, now + PROBE_INTERVAL, true, None);
        assert_eq!(gcc.target, 1_650_000);
        for probe in 2..=10 {
            clean.rx_bps = gcc.target / 2;
            gcc.report(clean, now + PROBE_INTERVAL * probe, true, None);
        }
        assert!((3_500_000..=4_000_000).contains(&gcc.target));
    }

    #[test]
    fn encoder_rate_reserves_wire_capacity_for_fec_and_repairs() {
        let mut stats = TransportStats {
            target_bps: 4_000_000,
            ..Default::default()
        };
        assert_eq!(stats.encoder_bitrate_bps(60), 4_000_000);
        stats.loss_rate_permille = 50;
        let budget = u64::from(stats.encoder_bitrate_bps(60));
        assert!((2_000_000..3_000_000).contains(&budget));
        assert!(u64::from(stats.encoder_bitrate_bps(144)) < budget);
    }

    #[test]
    fn feedback_left_in_flight_after_video_stops_does_not_crush_target() {
        let now = Instant::now();
        let mut gcc = Controller::new(now, 16_000_000, 30_000_000);
        let idle_loss = ReceiverReport {
            rx_bps: 16_000,
            loss_rate_permille: 90,
            ..Default::default()
        };
        gcc.report(idle_loss, now, false, None);
        assert_eq!(gcc.target, 16_000_000);
        assert!(!gcc.allow_bulk());
        gcc.report(
            ReceiverReport::default(),
            now + REPORT_INTERVAL,
            false,
            None,
        );
        assert!(gcc.allow_bulk());
    }

    #[test]
    fn reordered_packets_fill_gaps_before_report_and_wrap_is_safe() {
        let begin = Instant::now();
        let mut incoming = Measurements::new(begin);
        for (seq, us) in [(1, u32::MAX - 1), (3, 10), (2, 2), (5, 15)] {
            incoming.observe(seq, 100, us, us.wrapping_add(200), begin);
        }
        let report = incoming.report(begin + REPORT_INTERVAL, &Rtt::default(), 0);
        assert_eq!(report.loss_rate_permille, 200);
        assert_eq!(report.rx_bps, 64_000);
        assert_eq!(report.owd_gradient_ms, 0);
        let mut loss = Loss::default();
        loss.observe(u64::MAX - 1025, begin);
        loss.advance(begin + REPORT_INTERVAL);
        assert_eq!(loss.expected, u64::MAX - 1025);
        assert_eq!(loss.lost, loss.expected - 1);
    }

    #[test]
    fn loss_counts_the_gap_only_after_it_leaves_the_reorder_window() {
        let begin = Instant::now();
        let mut loss = Loss::default();
        let highest = LOSS_WINDOW as u64 + 1;
        for sequence in 3..=highest {
            loss.observe(sequence, begin);
        }
        assert_eq!(loss.settled, 1);
        loss.observe(1, begin + Duration::from_millis(34));
        loss.observe(2, begin + Duration::from_millis(34));
        loss.advance(begin + REPORT_INTERVAL);
        assert_eq!((loss.expected, loss.lost), (highest, 1));
    }
}
