//! Stateful cross-platform Rust Memory Governor for LittleChrome Android (`liblittlechrome_core.so`).
//!
//! Tracks rolling PSS / PrivateDirty trends in a fixed-size stack ring buffer (zero heap allocations),
//! detects memory spikes and sustained leaks, applies thrash-backoff protection, and returns a
//! compact action bitmask to Kotlin via JNI `nativeGovernorTick(pssMb, privateDirtyMb, activeTabs)`:
//! - `0` (`ACTION_NONE`): no action needed.
//! - `1` (`ACTION_RECLAIM_NATIVE_HEAP`): purge freed native allocator pages via `mallopt`.
//! - `2` (`ACTION_DEEP_CLEAN`): hibernate background tabs + clear GeckoView caches + reclaim native heap.

/// No memory reclaim action required on this tick.
pub const ACTION_NONE: i32 = 0;
/// Bit 0 (`1`): Reclaim freed native heap pages via bionic/Scudo `mallopt`.
pub const ACTION_RECLAIM_NATIVE_HEAP: i32 = 1;
/// Bit 1 (`2`): Hibernate background tabs + clear GeckoView caches + reclaim native heap.
pub const ACTION_DEEP_CLEAN: i32 = 2;

const HISTORY_CAPACITY: usize = 8;

/// Cooldown between light native heap reclaims (4 ticks = ~16s at 4s polling).
pub const RECLAIM_COOLDOWN_TICKS: u64 = 4;
/// Initial cooldown between deep cleans (15 ticks = ~60s at 4s polling).
pub const DEEP_CLEAN_INITIAL_COOLDOWN_TICKS: u64 = 15;
/// Maximum backed-off deep-clean cooldown when thrashing/rebounding (60 ticks = ~4 min).
pub const DEEP_CLEAN_MAX_COOLDOWN_TICKS: u64 = 60;
/// Minimum ticks since last deep clean before a severe spike can bypass cooldown.
pub const DEEP_CLEAN_SPIKE_BYPASS_MIN_TICKS: u64 = 5;
/// Sudden PrivateDirty/effective growth (MB) that bypasses deep-clean cooldown.
pub const DEEP_CLEAN_SPIKE_BYPASS_MB: u32 = 75;

/// Absolute effective RAM (PrivateDirty or PSS fallback) threshold for deep clean (single tab).
pub const DEEP_CLEAN_EFF_THRESHOLD_MB: u32 = 220;
/// Absolute PSS threshold for deep clean (single tab).
pub const DEEP_CLEAN_PSS_THRESHOLD_MB: u32 = 300;
/// Effective RAM threshold when >1 tabs are awake (triggers background tab hibernation).
pub const DEEP_CLEAN_MULTI_TAB_EFF_MB: u32 = 165;
/// PSS threshold when >1 tabs are awake.
pub const DEEP_CLEAN_MULTI_TAB_PSS_MB: u32 = 230;

/// Rapid growth over rolling window that triggers deep clean when above elevated floor.
pub const DEEP_CLEAN_SPIKE_EFF_MB: u32 = 50;
pub const DEEP_CLEAN_SPIKE_PSS_MB: u32 = 70;
pub const DEEP_CLEAN_SPIKE_FLOOR_EFF_MB: u32 = 150;
pub const DEEP_CLEAN_SPIKE_FLOOR_PSS_MB: u32 = 210;

/// Thresholds for zero-jank light native heap reclaim (`ACTION_RECLAIM_NATIVE_HEAP`).
pub const RECLAIM_EFF_THRESHOLD_MB: u32 = 110;
pub const RECLAIM_PSS_THRESHOLD_MB: u32 = 160;
pub const RECLAIM_SPIKE_EFF_MB: u32 = 18;
pub const RECLAIM_SPIKE_PSS_MB: u32 = 25;
pub const RECLAIM_TREND_FLOOR_EFF_MB: u32 = 80;

#[derive(Debug, Clone, Copy, Default)]
struct MemSample {
    pss_mb: u32,
    eff_mb: u32,
}

/// Stateful, zero-allocation memory governor for Android GeckoView + Compose runtime.
#[derive(Debug, Clone)]
pub struct AndroidMemoryGovernor {
    ring: [MemSample; HISTORY_CAPACITY],
    ring_len: usize,
    ring_pos: usize,
    tick_count: u64,
    last_reclaim_tick: Option<u64>,
    last_deep_clean_tick: Option<u64>,
    deep_clean_cooldown_ticks: u64,
    last_deep_clean_eff_mb: Option<u32>,
    pending_rebound_check: bool,
    consecutive_rising_ticks: u32,
}

impl Default for AndroidMemoryGovernor {
    fn default() -> Self {
        Self::new()
    }
}

impl AndroidMemoryGovernor {
    pub const fn new() -> Self {
        Self {
            ring: [MemSample {
                pss_mb: 0,
                eff_mb: 0,
            }; HISTORY_CAPACITY],
            ring_len: 0,
            ring_pos: 0,
            tick_count: 0,
            last_reclaim_tick: None,
            last_deep_clean_tick: None,
            deep_clean_cooldown_ticks: DEEP_CLEAN_INITIAL_COOLDOWN_TICKS,
            last_deep_clean_eff_mb: None,
            pending_rebound_check: false,
            consecutive_rising_ticks: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn current_deep_clean_cooldown_ticks(&self) -> u64 {
        self.deep_clean_cooldown_ticks
    }

    fn push_sample(&mut self, sample: MemSample) {
        self.ring[self.ring_pos] = sample;
        self.ring_pos = (self.ring_pos + 1) % HISTORY_CAPACITY;
        if self.ring_len < HISTORY_CAPACITY {
            self.ring_len += 1;
        }
    }

    fn window_stats(&self) -> Option<(u32, u32, u32, MemSample)> {
        if self.ring_len == 0 {
            return None;
        }
        let mut min_eff = u32::MAX;
        let mut min_pss = u32::MAX;
        let mut sum_eff = 0u64;
        for i in 0..self.ring_len {
            let s = self.ring[i];
            if s.eff_mb < min_eff {
                min_eff = s.eff_mb;
            }
            if s.pss_mb < min_pss {
                min_pss = s.pss_mb;
            }
            sum_eff += s.eff_mb as u64;
        }
        let prev_idx = if self.ring_pos == 0 {
            HISTORY_CAPACITY - 1
        } else {
            self.ring_pos - 1
        };
        let avg_eff = (sum_eff / self.ring_len as u64) as u32;
        Some((min_eff, min_pss, avg_eff, self.ring[prev_idx]))
    }

    /// Evaluates one periodic memory tick and returns the action bitmask:
    /// - `0` (`ACTION_NONE`)
    /// - `1` (`ACTION_RECLAIM_NATIVE_HEAP`)
    /// - `2` (`ACTION_DEEP_CLEAN`: hibernate bg tabs + clear cache + reclaim)
    pub fn tick(&mut self, pss_mb: u32, private_dirty_mb: u32, active_tabs: u32) -> i32 {
        if pss_mb == 0 && private_dirty_mb == 0 {
            return ACTION_NONE;
        }

        let eff_mb = if private_dirty_mb > 0 {
            private_dirty_mb
        } else {
            pss_mb
        };

        self.tick_count = self.tick_count.saturating_add(1);
        let now_tick = self.tick_count;

        let prev_stats = self.window_stats();
        let (spike_eff, spike_pss, avg_eff) = match prev_stats {
            Some((min_eff, min_pss, avg_eff, prev_sample)) => {
                if eff_mb > prev_sample.eff_mb.saturating_add(2) {
                    self.consecutive_rising_ticks = self.consecutive_rising_ticks.saturating_add(1);
                } else if eff_mb.saturating_add(2) < prev_sample.eff_mb {
                    self.consecutive_rising_ticks = 0;
                } else {
                    self.consecutive_rising_ticks = self.consecutive_rising_ticks.saturating_sub(1);
                }
                (
                    eff_mb.saturating_sub(min_eff),
                    pss_mb.saturating_sub(min_pss),
                    avg_eff,
                )
            }
            None => (0, 0, eff_mb),
        };

        // Thrash protection: if memory rebounded > 88% shortly after a deep clean, back off cooldown.
        if self.pending_rebound_check {
            if let (Some(clean_tick), Some(clean_eff)) =
                (self.last_deep_clean_tick, self.last_deep_clean_eff_mb)
            {
                let since = now_tick.saturating_sub(clean_tick);
                if since >= 3 {
                    let rebound_limit = (clean_eff as u64 * 88 / 100) as u32;
                    if eff_mb >= rebound_limit {
                        self.deep_clean_cooldown_ticks = self
                            .deep_clean_cooldown_ticks
                            .saturating_mul(2)
                            .min(DEEP_CLEAN_MAX_COOLDOWN_TICKS);
                    } else {
                        self.deep_clean_cooldown_ticks = DEEP_CLEAN_INITIAL_COOLDOWN_TICKS;
                    }
                    self.pending_rebound_check = false;
                }
            } else {
                self.pending_rebound_check = false;
            }
        }

        let since_deep = self
            .last_deep_clean_tick
            .map(|t| now_tick.saturating_sub(t));
        let since_reclaim = self.last_reclaim_tick.map(|t| now_tick.saturating_sub(t));

        let deep_cooldown_ready =
            since_deep.map_or(true, |s| s >= self.deep_clean_cooldown_ticks);
        let deep_spike_bypass = since_deep
            .map_or(false, |s| s >= DEEP_CLEAN_SPIKE_BYPASS_MIN_TICKS)
            && self.last_deep_clean_eff_mb.map_or(false, |prev| {
                eff_mb >= prev.saturating_add(DEEP_CLEAN_SPIKE_BYPASS_MB)
            });

        let severe_pressure = eff_mb >= DEEP_CLEAN_EFF_THRESHOLD_MB
            || pss_mb >= DEEP_CLEAN_PSS_THRESHOLD_MB
            || (active_tabs > 1
                && (eff_mb >= DEEP_CLEAN_MULTI_TAB_EFF_MB
                    || pss_mb >= DEEP_CLEAN_MULTI_TAB_PSS_MB));
        let severe_spike = (spike_eff >= DEEP_CLEAN_SPIKE_EFF_MB
            || spike_pss >= DEEP_CLEAN_SPIKE_PSS_MB)
            && (eff_mb >= DEEP_CLEAN_SPIKE_FLOOR_EFF_MB
                || pss_mb >= DEEP_CLEAN_SPIKE_FLOOR_PSS_MB);
        let sustained_leak = self.consecutive_rising_ticks >= 4
            && eff_mb >= 160
            && eff_mb > avg_eff.saturating_add(15);

        let action = if (deep_cooldown_ready && (severe_pressure || severe_spike || sustained_leak))
            || deep_spike_bypass
        {
            self.last_deep_clean_tick = Some(now_tick);
            self.last_reclaim_tick = Some(now_tick);
            self.last_deep_clean_eff_mb = Some(eff_mb);
            self.pending_rebound_check = true;
            self.consecutive_rising_ticks = 0;
            ACTION_DEEP_CLEAN
        } else {
            let reclaim_ready = since_reclaim.map_or(true, |s| s >= RECLAIM_COOLDOWN_TICKS);
            let need_reclaim = eff_mb >= RECLAIM_EFF_THRESHOLD_MB
                || pss_mb >= RECLAIM_PSS_THRESHOLD_MB
                || spike_eff >= RECLAIM_SPIKE_EFF_MB
                || spike_pss >= RECLAIM_SPIKE_PSS_MB
                || (self.consecutive_rising_ticks >= 2 && eff_mb >= RECLAIM_TREND_FLOOR_EFF_MB);
            if reclaim_ready && need_reclaim {
                self.last_reclaim_tick = Some(now_tick);
                ACTION_RECLAIM_NATIVE_HEAP
            } else {
                ACTION_NONE
            }
        };

        self.push_sample(MemSample { pss_mb, eff_mb });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_calm_low_memory_returns_none() {
        let mut gov = AndroidMemoryGovernor::new();
        for _ in 0..10 {
            assert_eq!(gov.tick(95, 65, 1), ACTION_NONE);
        }
        assert_eq!(gov.tick(0, 0, 1), ACTION_NONE);
    }

    #[test]
    fn test_moderate_memory_triggers_reclaim_with_cooldown() {
        let mut gov = AndroidMemoryGovernor::new();
        assert_eq!(gov.tick(170, 120, 1), ACTION_RECLAIM_NATIVE_HEAP);
        // Next 3 ticks are inside cooldown (RECLAIM_COOLDOWN_TICKS = 4)
        assert_eq!(gov.tick(170, 120, 1), ACTION_NONE);
        assert_eq!(gov.tick(170, 120, 1), ACTION_NONE);
        assert_eq!(gov.tick(170, 120, 1), ACTION_NONE);
        // 4th tick after reclaim fires again
        assert_eq!(gov.tick(170, 120, 1), ACTION_RECLAIM_NATIVE_HEAP);
    }

    #[test]
    fn test_multi_tab_pressure_triggers_deep_clean() {
        let mut gov = AndroidMemoryGovernor::new();
        // Single tab at 170 MB PrivateDirty -> light reclaim only
        assert_eq!(gov.tick(210, 170, 1), ACTION_RECLAIM_NATIVE_HEAP);
        // Multiple active tabs at 170 MB PrivateDirty -> hibernate bg tabs + clear cache + reclaim
        assert_eq!(gov.tick(210, 170, 3), ACTION_DEEP_CLEAN);
        // Immediately after deep clean, cooldown blocks repeat deep clean
        assert_eq!(gov.tick(210, 170, 3), ACTION_NONE);
    }

    #[test]
    fn test_spike_detection_and_thrash_backoff() {
        let mut gov = AndroidMemoryGovernor::new();
        // Stable baseline
        assert_eq!(gov.tick(110, 80, 1), ACTION_NONE);
        assert_eq!(gov.tick(112, 82, 1), ACTION_NONE);
        // Sudden +75 MB PrivateDirty spike -> deep clean!
        assert_eq!(gov.tick(220, 157, 1), ACTION_DEEP_CLEAN);
        assert_eq!(
            gov.current_deep_clean_cooldown_ticks(),
            DEEP_CLEAN_INITIAL_COOLDOWN_TICKS
        );

        // Memory refuses to drop (rebounds >= 88%) over next 3 ticks -> thrash backoff doubles cooldown
        assert_eq!(gov.tick(220, 155, 1), ACTION_NONE);
        assert_eq!(gov.tick(220, 155, 1), ACTION_NONE);
        assert_eq!(gov.tick(220, 155, 1), ACTION_NONE);
        assert_eq!(
            gov.current_deep_clean_cooldown_ticks(),
            DEEP_CLEAN_INITIAL_COOLDOWN_TICKS * 2
        );

        // Huge +80 MB fresh spike >= 5 ticks after deep clean bypasses backed-off cooldown
        assert_eq!(gov.tick(220, 155, 1), ACTION_RECLAIM_NATIVE_HEAP);
        assert_eq!(gov.tick(320, 240, 1), ACTION_DEEP_CLEAN);
    }

    #[test]
    fn test_sustained_leak_trend_triggers_deep_clean() {
        let mut gov = AndroidMemoryGovernor::new();
        // Steadily climbing memory (+15 MB per tick)
        assert_eq!(gov.tick(120, 90, 1), ACTION_NONE);
        assert_eq!(gov.tick(135, 105, 1), ACTION_NONE);
        // Reclaim fires on moderate spike/threshold first
        assert_eq!(gov.tick(155, 125, 1), ACTION_RECLAIM_NATIVE_HEAP);
        assert_eq!(gov.tick(175, 145, 1), ACTION_NONE);
        // 4th consecutive rising tick with eff >= 160 and well above rolling avg -> deep clean!
        assert_eq!(gov.tick(200, 168, 1), ACTION_DEEP_CLEAN);
    }
}
