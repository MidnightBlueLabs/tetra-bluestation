//! Sampling of base station resource usage for `SystemState` telemetry.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tetra_core::TdmaTime;

use crate::protocols::netcom::convert::ToWire;
use crate::protocols::netcom::telemetry::SystemState;

/// Milliseconds since the Unix epoch, or zero if the clock is set before it.
pub fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Builds `SystemState` samples. Lives outside the stack thread.
pub struct SystemStateSampler {
    started: Instant,
    interval: Duration,
}

impl SystemStateSampler {
    pub fn new(interval: Duration) -> Self {
        Self {
            started: Instant::now(),
            interval,
        }
    }

    /// `tdma_time` is the base station's downlink time; None on nodes without a radio stack.
    /// A base station fills in the subscriber provisioning version itself.
    pub fn sample(&mut self, tdma_time: Option<TdmaTime>) -> SystemState {
        // TODO: CPU and memory figures are placeholders until we pick a source (/proc or sysinfo).
        SystemState {
            ts_unix_ms: unix_time_ms(),
            tdma_time: tdma_time.to_wire(),
            interval_ms: self.interval.as_millis() as u64,
            uptime_s: self.started.elapsed().as_secs(),
            proc_cpu_pct: 0.0,
            sys_cpu_pct: 0.0,
            load_avg: [0.0; 3],
            proc_rss_bytes: 0,
            mem_total_bytes: 0,
            mem_available_bytes: 0,
            subscriber_provisioning: None,
        }
    }
}

/// Paces `SystemState` samples: due once per interval, without bursting after a stall.
pub struct SystemStateTimer {
    sampler: SystemStateSampler,
    interval: Duration,
    next_due: Instant,
}

impl SystemStateTimer {
    /// The first sample is due one interval from now.
    pub fn new(interval: Duration) -> Self {
        Self::with_first_due(interval, Instant::now() + interval)
    }

    pub fn with_first_due(interval: Duration, first_due: Instant) -> Self {
        Self {
            sampler: SystemStateSampler::new(interval),
            interval,
            next_due: first_due,
        }
    }

    /// Time left until the next sample is due, zero if overdue.
    pub fn time_until_due(&self, now: Instant) -> Duration {
        self.next_due.saturating_duration_since(now)
    }

    /// Returns true if a sample is due, and schedules the next one.
    pub fn poll_due(&mut self, now: Instant) -> bool {
        if now < self.next_due {
            return false;
        }
        self.next_due += self.interval;
        if self.next_due <= now {
            // Fell behind; resume the cadence from now instead of bursting.
            self.next_due = now + self.interval;
        }
        true
    }

    pub fn sample(&mut self, tdma_time: Option<TdmaTime>) -> SystemState {
        self.sampler.sample(tdma_time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_timer_is_due_once_per_interval_without_bursting() {
        let interval = Duration::from_secs(5);
        let start = Instant::now();
        let mut timer = SystemStateTimer::with_first_due(interval, start);

        assert!(timer.poll_due(start));
        assert!(!timer.poll_due(start), "next one is an interval away");
        assert_eq!(timer.time_until_due(start), interval);

        // After a long stall only one sample is due, then the cadence restarts.
        let late = start + interval * 10;
        assert!(timer.poll_due(late));
        assert!(!timer.poll_due(late));
        assert_eq!(timer.time_until_due(late), interval);
    }
}
