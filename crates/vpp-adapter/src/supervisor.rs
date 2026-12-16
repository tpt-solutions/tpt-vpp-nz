// SPDX-License-Identifier: MIT OR Apache-2.0
//! Restart policy for adapter processes: exponential backoff with deterministic
//! jitter, and a cap on restarts per hour. The jitter comes from the caller's
//! seed, not a random source, so schedules can be replayed in tests.

use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartPolicy {
    pub base: Duration,
    pub max: Duration,
    pub max_restarts_per_hour: u32,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            base: Duration::from_secs(5),
            max: Duration::from_secs(300),
            max_restarts_per_hour: 10,
        }
    }
}

/// Delay before restart number `attempt` (0-based). The result lies in
/// `[0.8, 1.0] * min(base * 2^attempt, max)`.
pub fn restart_delay(policy: &RestartPolicy, attempt: u32, seed: u64) -> Duration {
    let base_ms = u64::try_from(policy.base.as_millis()).unwrap_or(u64::MAX);
    let max_ms = u64::try_from(policy.max.as_millis()).unwrap_or(u64::MAX);
    let exp = base_ms.saturating_mul(1u64 << attempt.min(32));
    let capped = exp.min(max_ms);
    // splitmix64 of (seed, attempt) gives a stable jitter fraction in [0, 1).
    let mut z = seed ^ u64::from(attempt).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let fraction = (z >> 11) as f64 / (1u64 << 53) as f64;
    let jittered = capped as f64 * (0.8 + 0.2 * fraction);
    Duration::from_millis(jittered.round() as u64)
}

/// True when the adapter has already restarted too often this hour and should
/// be left stopped for an operator to inspect.
pub fn should_give_up(policy: &RestartPolicy, restarts_in_last_hour: u32) -> bool {
    restarts_in_last_hour >= policy.max_restarts_per_hour
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_grow_then_cap_and_stay_in_the_jitter_band() {
        let p = RestartPolicy::default();
        for attempt in 0..40 {
            let d = restart_delay(&p, attempt, 42);
            let nominal = (5_000u64.saturating_mul(1u64 << attempt.min(32))).min(300_000) as f64;
            let ms = d.as_millis() as f64;
            assert!(
                ms >= 0.8 * nominal - 1.0 && ms <= nominal + 1.0,
                "attempt {attempt}: {ms} vs {nominal}"
            );
            assert!(d <= p.max);
        }
    }

    #[test]
    fn same_seed_gives_same_schedule() {
        let p = RestartPolicy::default();
        assert_eq!(restart_delay(&p, 3, 7), restart_delay(&p, 3, 7));
        assert_ne!(restart_delay(&p, 3, 7), restart_delay(&p, 3, 8));
    }

    #[test]
    fn gives_up_at_the_hourly_cap() {
        let p = RestartPolicy::default();
        assert!(!should_give_up(&p, 9));
        assert!(should_give_up(&p, 10));
    }
}
