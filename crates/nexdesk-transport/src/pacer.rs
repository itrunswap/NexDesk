use std::time::{Duration, Instant};

use crate::packet::MTU;

const CREDIT_WINDOW: Duration = Duration::from_millis(16);
const MAX_BURST_BYTES: usize = 12 * MTU;

/// Video credits are byte-based and shared by originals, parity and repairs.
/// The small bucket absorbs timer jitter without storing a frame's worth of
/// credit during idle. Control traffic never consumes these credits.
pub(crate) struct VideoPacer {
    updated: Instant,
    bytes_per_second: f64,
    credits: f64,
    active: bool,
}

impl VideoPacer {
    pub(crate) fn new(now: Instant, target_bps: u32) -> Self {
        Self {
            updated: now,
            bytes_per_second: Self::rate(target_bps),
            credits: MTU as f64,
            active: false,
        }
    }

    fn rate(target_bps: u32) -> f64 {
        wire_rate_bps(target_bps.max(1)) as f64 / 8.0
    }

    fn limit(rate: f64) -> f64 {
        // Retain one coarse Windows timer tick of earned credit plus the
        // remainder from a previous send. Bound idle and high-rate bursts.
        (MTU as f64 + rate * CREDIT_WINDOW.as_secs_f64()).min(MAX_BURST_BYTES as f64)
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.duration_since(self.updated).as_secs_f64();
        let limit = if self.active {
            Self::limit(self.bytes_per_second)
        } else {
            MTU as f64
        };
        self.credits = (self.credits + elapsed * self.bytes_per_second).min(limit);
        self.updated = now;
    }

    pub(crate) fn idle(&mut self) {
        self.active = false;
    }

    pub(crate) fn ready_at(&mut self, now: Instant, target_bps: u32, bytes: usize) -> Instant {
        self.refill(now);
        self.active = true;
        self.bytes_per_second = Self::rate(target_bps);
        self.credits = self.credits.min(Self::limit(self.bytes_per_second));
        let missing = (bytes as f64 - self.credits).max(0.0);
        let nanoseconds = (missing * 1_000_000_000.0 / self.bytes_per_second).ceil() as u64;
        now + Duration::from_nanos(nanoseconds)
    }

    pub(crate) fn sent(&mut self, now: Instant, bytes: usize) {
        self.refill(now);
        self.credits = (self.credits - bytes as f64).max(0.0);
    }
}

pub(crate) fn wire_rate_bps(target_bps: u32) -> u64 {
    u64::from(target_bps) * 5 / 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coarse_timer_wakes_keep_the_full_five_mbps_budget() {
        let start = Instant::now();
        let target_bps = 4_000_000;
        let tick = Duration::from_micros(15_625);
        let mut pacer = VideoPacer::new(start, target_bps);
        assert_eq!(pacer.ready_at(start, target_bps, MTU), start);
        pacer.sent(start, MTU);

        let mut sent = 0;
        for wake in 1..=64 {
            let now = start + tick * wake;
            while pacer.ready_at(now, target_bps, MTU) == now {
                pacer.sent(now, MTU);
                sent += MTU as u64;
            }
        }
        let budget = wire_rate_bps(target_bps) / 8;
        assert_eq!(sent, budget / MTU as u64 * MTU as u64);
        assert_eq!(pacer.credits, (budget - sent) as f64);
    }

    #[test]
    fn paces_at_125_percent_and_applies_rate_changes_to_the_next_send() {
        let now = Instant::now();
        let mut pacer = VideoPacer::new(now, 4_000_000);
        assert_eq!(pacer.ready_at(now, 4_000_000, 1250), now);
        pacer.sent(now, 1250);
        let due = pacer.ready_at(now, 4_000_000, 1250);
        assert_eq!(due - now, Duration::from_micros(1952));
        assert_eq!(
            pacer.ready_at(now, 2_000_000, 1250) - now,
            Duration::from_micros(3904)
        );
    }

    #[test]
    fn active_credit_is_capped_and_idle_credit_is_one_datagram() {
        let start = Instant::now();
        let target_bps = 80_000_000;
        let mut pacer = VideoPacer::new(start, target_bps);
        assert_eq!(pacer.ready_at(start, target_bps, MTU), start);
        let late = start + Duration::from_secs(1);

        for _ in 0..12 {
            assert_eq!(pacer.ready_at(late, target_bps, MTU), late);
            pacer.sent(late, MTU);
        }
        assert!(pacer.ready_at(late, target_bps, MTU) > late);

        pacer.idle();
        let idle = late + Duration::from_secs(1);
        assert_eq!(pacer.ready_at(idle, target_bps, MTU), idle);
        pacer.sent(idle, MTU);
        assert!(pacer.ready_at(idle, target_bps, MTU) > idle);
    }
}
