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
/// Bit 1 (`2`): Hibernate background tabs + Gecko heap-minimize + reclaim native heap.
pub const ACTION_DEEP_CLEAN: i32 = 2;
/// Bit 2 (`4`): Soft GeckoView `TRIM_MEMORY_COMPLETE` (`heap-minimize`) + `mallopt(M_PURGE)`
/// WITHOUT wiping disk image caches (keeps page assets fast while converging RAM toward ~50-60 MB).
pub const ACTION_GECKO_HEAP_MINIMIZE: i32 = 4;

const HISTORY_CAPACITY: usize = 8;

/// Cooldown between light native heap reclaims (2 ticks = ~6s at 3s polling).
pub const RECLAIM_COOLDOWN_TICKS: u64 = 2;
/// Faster native heap reclaim during cold-start burst (first 5 ticks).
pub const STARTUP_BURST_TICKS: u64 = 5;
/// Cooldown between soft Gecko heap-minimize cycles (3 ticks = ~9s at 3s polling).
pub const HEAP_MINIMIZE_COOLDOWN_TICKS: u64 = 3;
/// Calmer cooldown between soft heap-minimize cycles while audio/media is playing (~18-36s).
pub const AUDIBLE_HEAP_MINIMIZE_COOLDOWN_TICKS: u64 = 6;
/// Initial cooldown between deep cleans (5 ticks = ~15s at 3s polling).
pub const DEEP_CLEAN_INITIAL_COOLDOWN_TICKS: u64 = 5;
/// Maximum backed-off deep-clean cooldown when thrashing/rebounding (12 ticks = ~36s).
pub const DEEP_CLEAN_MAX_COOLDOWN_TICKS: u64 = 12;
/// Minimum ticks since last deep clean before a severe spike can bypass cooldown.
pub const DEEP_CLEAN_SPIKE_BYPASS_MIN_TICKS: u64 = 3;
/// Sudden PrivateDirty/effective growth (MB) that bypasses deep-clean cooldown.
pub const DEEP_CLEAN_SPIKE_BYPASS_MB: u32 = 40;

/// Soft Gecko heap-minimize threshold (actively pushes active tabs down toward ~50-60 MB).
pub const HEAP_MINIMIZE_EFF_THRESHOLD_MB: u32 = 65;
pub const HEAP_MINIMIZE_PSS_THRESHOLD_MB: u32 = 95;
/// Tighter startup burst heap-minimize threshold to crush cold-start transient bloat early.
pub const STARTUP_HEAP_MINIMIZE_EFF_MB: u32 = 58;
pub const STARTUP_HEAP_MINIMIZE_PSS_MB: u32 = 85;
/// Gentler heap-minimize threshold when audio/media is actively playing (prevents stutter).
pub const AUDIBLE_HEAP_MINIMIZE_EFF_MB: u32 = 80;
pub const AUDIBLE_HEAP_MINIMIZE_PSS_MB: u32 = 115;

/// Slow-drift anti-expansion guard: triggers soft reclaim if RAM creeps +18 MB above settled floor.
pub const SLOW_DRIFT_EXCESS_MB: u32 = 18;
pub const SLOW_DRIFT_FLOOR_EFF_MB: u32 = 62;
pub const AUDIBLE_SLOW_DRIFT_FLOOR_EFF_MB: u32 = 78;

/// Absolute effective RAM (PrivateDirty or PSS fallback) threshold for deep clean (single tab).
pub const DEEP_CLEAN_EFF_THRESHOLD_MB: u32 = 95;
/// Absolute PSS threshold for deep clean (single tab).
pub const DEEP_CLEAN_PSS_THRESHOLD_MB: u32 = 130;
/// Elevated deep-clean thresholds when audio/media is actively playing (avoid glitching audio).
pub const AUDIBLE_DEEP_CLEAN_EFF_MB: u32 = 135;
pub const AUDIBLE_DEEP_CLEAN_PSS_MB: u32 = 185;
pub const AUDIBLE_DEEP_CLEAN_MULTI_TAB_EFF_MB: u32 = 95;
/// Effective RAM threshold when >1 tabs are awake (triggers background tab hibernation).
pub const DEEP_CLEAN_MULTI_TAB_EFF_MB: u32 = 75;
/// PSS threshold when >1 tabs are awake.
pub const DEEP_CLEAN_MULTI_TAB_PSS_MB: u32 = 105;

/// Rapid growth over rolling window that triggers deep clean when above elevated floor.
pub const DEEP_CLEAN_SPIKE_EFF_MB: u32 = 28;
pub const DEEP_CLEAN_SPIKE_PSS_MB: u32 = 38;
pub const DEEP_CLEAN_SPIKE_FLOOR_EFF_MB: u32 = 75;
pub const DEEP_CLEAN_SPIKE_FLOOR_PSS_MB: u32 = 105;

/// Thresholds for zero-jank light native heap reclaim (`ACTION_RECLAIM_NATIVE_HEAP`).
pub const RECLAIM_EFF_THRESHOLD_MB: u32 = 48;
pub const RECLAIM_PSS_THRESHOLD_MB: u32 = 72;
pub const RECLAIM_SPIKE_EFF_MB: u32 = 12;
pub const RECLAIM_SPIKE_PSS_MB: u32 = 18;
pub const RECLAIM_TREND_FLOOR_EFF_MB: u32 = 46;

/// Named threshold aliases for tight RAM compaction (`MODERATE` 48 MB, `HIGH` 65 MB, `CRITICAL` 95 MB).
pub const MODERATE_PSS_MB: u32 = RECLAIM_EFF_THRESHOLD_MB;
pub const HIGH_PSS_MB: u32 = HEAP_MINIMIZE_EFF_THRESHOLD_MB;
pub const CRITICAL_PSS_MB: u32 = DEEP_CLEAN_EFF_THRESHOLD_MB;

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
    last_heap_min_tick: Option<u64>,
    last_deep_clean_tick: Option<u64>,
    deep_clean_cooldown_ticks: u64,
    last_deep_clean_eff_mb: Option<u32>,
    pending_rebound_check: bool,
    consecutive_rising_ticks: u32,
    settled_floor_eff_mb: Option<u32>,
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
            last_heap_min_tick: None,
            last_deep_clean_tick: None,
            deep_clean_cooldown_ticks: DEEP_CLEAN_INITIAL_COOLDOWN_TICKS,
            last_deep_clean_eff_mb: None,
            pending_rebound_check: false,
            consecutive_rising_ticks: 0,
            settled_floor_eff_mb: None,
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
    /// - `4` (`ACTION_GECKO_HEAP_MINIMIZE`: soft heap-minimize + native reclaim)
    pub fn tick(&mut self, pss_mb: u32, private_dirty_mb: u32, active_tabs: u32) -> i32 {
        self.tick_with_context(pss_mb, private_dirty_mb, active_tabs, false)
    }

    /// Context-aware memory tick supporting audio/media-safe gentle compaction,
    /// cold-start burst convergence, and long-horizon slow-drift anti-expansion.
    pub fn tick_with_context(
        &mut self,
        pss_mb: u32,
        private_dirty_mb: u32,
        active_tabs: u32,
        has_audible_media: bool,
    ) -> i32 {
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
        let in_startup_burst = now_tick <= STARTUP_BURST_TICKS && !has_audible_media;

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

        // Track settled low-water floor so slow +1 MB/tick drift cannot silently re-expand RAM.
        self.settled_floor_eff_mb = Some(match self.settled_floor_eff_mb {
            Some(prev_floor) => prev_floor.min(eff_mb),
            None => eff_mb,
        });

        // Thrash protection: back off only on genuine severe rebound (>= 92% of pre-clean eff_mb).
        if self.pending_rebound_check {
            if let (Some(clean_tick), Some(clean_eff)) =
                (self.last_deep_clean_tick, self.last_deep_clean_eff_mb)
            {
                let since = now_tick.saturating_sub(clean_tick);
                if since >= 3 {
                    let rebound_limit = (clean_eff as u64 * 92 / 100) as u32;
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
        let since_heap_min = self
            .last_heap_min_tick
            .map(|t| now_tick.saturating_sub(t));
        let since_reclaim = self.last_reclaim_tick.map(|t| now_tick.saturating_sub(t));

        let deep_cooldown_ready =
            since_deep.map_or(true, |s| s >= self.deep_clean_cooldown_ticks);
        let deep_spike_bypass = !has_audible_media
            && since_deep.map_or(false, |s| s >= DEEP_CLEAN_SPIKE_BYPASS_MIN_TICKS)
            && self.last_deep_clean_eff_mb.map_or(false, |prev| {
                eff_mb >= prev.saturating_add(DEEP_CLEAN_SPIKE_BYPASS_MB)
            });

        let severe_pressure = if has_audible_media {
            eff_mb >= AUDIBLE_DEEP_CLEAN_EFF_MB
                || pss_mb >= AUDIBLE_DEEP_CLEAN_PSS_MB
                || (active_tabs > 1 && eff_mb >= AUDIBLE_DEEP_CLEAN_MULTI_TAB_EFF_MB)
        } else {
            eff_mb >= DEEP_CLEAN_EFF_THRESHOLD_MB
                || pss_mb >= DEEP_CLEAN_PSS_THRESHOLD_MB
                || (active_tabs > 1
                    && (eff_mb >= DEEP_CLEAN_MULTI_TAB_EFF_MB
                        || pss_mb >= DEEP_CLEAN_MULTI_TAB_PSS_MB))
        };
        let severe_spike = !has_audible_media
            && (spike_eff >= DEEP_CLEAN_SPIKE_EFF_MB || spike_pss >= DEEP_CLEAN_SPIKE_PSS_MB)
            && (eff_mb >= DEEP_CLEAN_SPIKE_FLOOR_EFF_MB
                || pss_mb >= DEEP_CLEAN_SPIKE_FLOOR_PSS_MB);
        let sustained_leak = !has_audible_media
            && self.consecutive_rising_ticks >= 4
            && eff_mb >= 75
            && eff_mb > avg_eff.saturating_add(10);

        let slow_drift_floor = if has_audible_media {
            AUDIBLE_SLOW_DRIFT_FLOOR_EFF_MB
        } else {
            SLOW_DRIFT_FLOOR_EFF_MB
        };
        let slow_drift_reexpansion = self.settled_floor_eff_mb.map_or(false, |floor| {
            eff_mb >= slow_drift_floor
                && eff_mb >= floor.saturating_add(SLOW_DRIFT_EXCESS_MB)
        });

        let action = if (deep_cooldown_ready && (severe_pressure || severe_spike || sustained_leak))
            || deep_spike_bypass
        {
            self.last_deep_clean_tick = Some(now_tick);
            self.last_heap_min_tick = Some(now_tick);
            self.last_reclaim_tick = Some(now_tick);
            self.last_deep_clean_eff_mb = Some(eff_mb);
            self.pending_rebound_check = true;
            self.consecutive_rising_ticks = 0;
            ACTION_DEEP_CLEAN
        } else {
            let heap_min_cd = if has_audible_media {
                AUDIBLE_HEAP_MINIMIZE_COOLDOWN_TICKS
            } else if in_startup_burst {
                HEAP_MINIMIZE_COOLDOWN_TICKS.saturating_sub(1).max(2)
            } else {
                HEAP_MINIMIZE_COOLDOWN_TICKS
            };
            let heap_min_ready = since_heap_min.map_or(true, |s| s >= heap_min_cd);
            let (heap_eff_thresh, heap_pss_thresh) = if has_audible_media {
                (AUDIBLE_HEAP_MINIMIZE_EFF_MB, AUDIBLE_HEAP_MINIMIZE_PSS_MB)
            } else if in_startup_burst {
                (STARTUP_HEAP_MINIMIZE_EFF_MB, STARTUP_HEAP_MINIMIZE_PSS_MB)
            } else {
                (HEAP_MINIMIZE_EFF_THRESHOLD_MB, HEAP_MINIMIZE_PSS_THRESHOLD_MB)
            };
            let need_heap_min = eff_mb >= heap_eff_thresh
                || pss_mb >= heap_pss_thresh
                || slow_drift_reexpansion;
            if heap_min_ready && need_heap_min {
                self.last_heap_min_tick = Some(now_tick);
                self.last_reclaim_tick = Some(now_tick);
                ACTION_GECKO_HEAP_MINIMIZE
            } else {
                let reclaim_cd = if in_startup_burst && since_deep.is_none() {
                    1
                } else {
                    RECLAIM_COOLDOWN_TICKS
                };
                let reclaim_ready = since_reclaim.map_or(true, |s| s >= reclaim_cd);
                let need_reclaim = eff_mb >= RECLAIM_EFF_THRESHOLD_MB
                    || pss_mb >= RECLAIM_PSS_THRESHOLD_MB
                    || spike_eff >= RECLAIM_SPIKE_EFF_MB
                    || spike_pss >= RECLAIM_SPIKE_PSS_MB
                    || (self.consecutive_rising_ticks >= 2
                        && eff_mb >= RECLAIM_TREND_FLOOR_EFF_MB);
                if reclaim_ready && need_reclaim {
                    self.last_reclaim_tick = Some(now_tick);
                    ACTION_RECLAIM_NATIVE_HEAP
                } else {
                    ACTION_NONE
                }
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
            assert_eq!(gov.tick(45, 42, 1), ACTION_NONE);
        }
        for _ in 0..5 {
            assert_eq!(gov.tick(60, 44, 1), ACTION_NONE);
        }
        assert_eq!(gov.tick(0, 0, 1), ACTION_NONE);
    }

    #[test]
    fn test_moderate_memory_triggers_reclaim_with_cooldown() {
        let mut gov = AndroidMemoryGovernor::new();
        // Advance past startup burst (5 ticks) so steady RECLAIM_COOLDOWN_TICKS=2 applies
        for _ in 0..STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(45, 42, 1), ACTION_NONE);
        }
        assert_eq!(gov.tick(70, 54, 1), ACTION_RECLAIM_NATIVE_HEAP);
        // Next tick is inside cooldown (RECLAIM_COOLDOWN_TICKS = 2)
        assert_eq!(gov.tick(70, 54, 1), ACTION_NONE);
        // 2nd tick after reclaim fires again
        assert_eq!(gov.tick(70, 54, 1), ACTION_RECLAIM_NATIVE_HEAP);
    }

    #[test]
    fn test_multi_tab_pressure_triggers_deep_clean() {
        let mut gov = AndroidMemoryGovernor::new();
        // Single tab at 78 MB PrivateDirty -> soft Gecko heap-minimize (keeps images fast!)
        assert_eq!(gov.tick(98, 78, 1), ACTION_GECKO_HEAP_MINIMIZE);
        // Multiple active tabs at 78 MB PrivateDirty -> hibernate bg tabs + heap-minimize
        assert_eq!(gov.tick(98, 78, 3), ACTION_DEEP_CLEAN);
        // Immediately after deep clean, cooldown blocks repeat deep clean
        assert_eq!(gov.tick(98, 78, 3), ACTION_NONE);
    }

    #[test]
    fn test_spike_detection_and_thrash_backoff() {
        let mut gov = AndroidMemoryGovernor::new();
        // Advance past startup burst so steady cooldowns apply cleanly
        for _ in 0..STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(60, 42, 1), ACTION_NONE);
        }
        assert_eq!(gov.tick(62, 44, 1), ACTION_NONE);
        // Sudden +36 MB PrivateDirty spike -> deep clean!
        assert_eq!(gov.tick(110, 80, 1), ACTION_DEEP_CLEAN);
        assert_eq!(
            gov.current_deep_clean_cooldown_ticks(),
            DEEP_CLEAN_INITIAL_COOLDOWN_TICKS
        );

        // Memory refuses to drop (rebounds >= 92%) over next 3 ticks -> thrash backoff doubles cooldown
        assert_eq!(gov.tick(110, 78, 1), ACTION_NONE);
        assert_eq!(gov.tick(110, 78, 1), ACTION_RECLAIM_NATIVE_HEAP);
        assert_eq!(gov.tick(110, 78, 1), ACTION_GECKO_HEAP_MINIMIZE);
        assert_eq!(
            gov.current_deep_clean_cooldown_ticks(),
            DEEP_CLEAN_INITIAL_COOLDOWN_TICKS * 2
        );

        // Huge +45 MB fresh spike >= 3 ticks after deep clean bypasses backed-off cooldown
        assert_eq!(gov.tick(165, 125, 1), ACTION_DEEP_CLEAN);
    }

    #[test]
    fn test_sustained_leak_trend_triggers_deep_clean() {
        let mut gov = AndroidMemoryGovernor::new();
        for _ in 0..STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(55, 42, 1), ACTION_NONE);
        }
        // Steadily climbing memory from calm baseline
        assert_eq!(gov.tick(64, 52, 1), ACTION_RECLAIM_NATIVE_HEAP);
        assert_eq!(gov.tick(72, 60, 1), ACTION_NONE);
        assert_eq!(gov.tick(82, 68, 1), ACTION_GECKO_HEAP_MINIMIZE);
        // 4th consecutive rising tick with eff >= 75 and well above rolling avg -> deep clean!
        assert_eq!(gov.tick(92, 76, 1), ACTION_DEEP_CLEAN);
    }

    #[test]
    fn test_audible_media_avoids_disruptive_deep_clean_until_severe_oom() {
        let mut gov = AndroidMemoryGovernor::new();
        // Normal active Spotify/music at 105 MB eff should NOT fire disruptive DEEP_CLEAN!
        assert_eq!(gov.tick_with_context(135, 105, 1, true), ACTION_GECKO_HEAP_MINIMIZE);
        // Next ticks stay on gentle native reclaim / none during 6-tick audible cooldown
        assert_eq!(gov.tick_with_context(135, 105, 1, true), ACTION_NONE);
        assert_eq!(gov.tick_with_context(135, 105, 1, true), ACTION_RECLAIM_NATIVE_HEAP);
        // True severe OOM (>= 135 MB eff) still triggers deep clean cleanly
        assert_eq!(gov.tick_with_context(190, 140, 1, true), ACTION_DEEP_CLEAN);
    }

    #[test]
    fn test_slow_drift_anti_expansion_triggers_heap_minimize() {
        let mut gov = AndroidMemoryGovernor::new();
        // Establish a settled calm baseline of 44 MB after startup burst
        for _ in 0..=STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(55, 44, 1), ACTION_NONE);
        }
        // Slow +1 MB/tick drift up to 62 MB (+18 MB over floor, invisible to >+2 MB trend!)
        // triggers ACTION_GECKO_HEAP_MINIMIZE even below normal 65 MB threshold!
        assert_eq!(gov.tick(75, 62, 1), ACTION_GECKO_HEAP_MINIMIZE);
    }

    #[test]
    fn test_startup_burst_reclaims_faster() {
        let mut gov = AndroidMemoryGovernor::new();
        // Tick 1 inside startup burst: 60 MB eff (< steady 65 MB) already triggers soft heap-minimize
        assert_eq!(gov.tick(80, 60, 1), ACTION_GECKO_HEAP_MINIMIZE);
        // Tick 2: 1-tick startup burst reclaim cooldown allows immediate native heap reclaim
        assert_eq!(gov.tick(72, 54, 1), ACTION_RECLAIM_NATIVE_HEAP);
    }
}
