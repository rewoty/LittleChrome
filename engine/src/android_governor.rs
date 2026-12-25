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
/// Bit 2 (`4`): Soft GeckoView `TRIM_MEMORY_RUNNING_LOW` (`heap-minimize`) + `mallopt(M_PURGE)`
/// WITHOUT wiping disk image caches (keeps page assets fast while converging RAM well below 150 MB).
pub const ACTION_GECKO_HEAP_MINIMIZE: i32 = 4;

/// Lifecycle event passed from Android via `nativeGovernorNotifyLifecycle(event)`.
pub const LIFECYCLE_FOREGROUND_RETURN: i32 = 0;
pub const LIFECYCLE_BACKGROUND: i32 = 1;

/// Number of governor polling ticks after returning to foreground during which
/// `ACTION_GECKO_HEAP_MINIMIZE` and `ACTION_DEEP_CLEAN` are suppressed (~5-8s grace window).
pub const FOREGROUND_RETURN_GRACE_TICKS: u64 = 2;

const HISTORY_CAPACITY: usize = 8;

/// Cooldown between light native heap reclaims (2 ticks = ~6-8s).
pub const RECLAIM_COOLDOWN_TICKS: u64 = 2;
/// Faster native heap reclaim during cold-start burst (first 5 ticks).
pub const STARTUP_BURST_TICKS: u64 = 5;
/// Cooldown between soft Gecko heap-minimize cycles (3 ticks = ~9-12s).
pub const HEAP_MINIMIZE_COOLDOWN_TICKS: u64 = 3;
/// Calmer cooldown between soft heap-minimize cycles while audio/media is playing (~18-36s).
pub const AUDIBLE_HEAP_MINIMIZE_COOLDOWN_TICKS: u64 = 6;
/// Initial cooldown between deep cleans (5 ticks = ~15-20s).
pub const DEEP_CLEAN_INITIAL_COOLDOWN_TICKS: u64 = 5;
/// Maximum backed-off deep-clean cooldown when thrashing/rebounding (12 ticks = ~36-48s).
pub const DEEP_CLEAN_MAX_COOLDOWN_TICKS: u64 = 12;
/// Minimum ticks since last deep clean before a severe spike can bypass cooldown.
pub const DEEP_CLEAN_SPIKE_BYPASS_MIN_TICKS: u64 = 3;
/// Sudden PrivateDirty/effective growth (MB) that bypasses deep-clean cooldown.
pub const DEEP_CLEAN_SPIKE_BYPASS_MB: u32 = 40;

/// Soft Gecko heap-minimize threshold (steady-state compaction without thrashing active tabs).
pub const HEAP_MINIMIZE_EFF_THRESHOLD_MB: u32 = 82;
pub const HEAP_MINIMIZE_PSS_THRESHOLD_MB: u32 = 112;
/// Tighter startup burst heap-minimize threshold to tame cold-start transient bloat early.
pub const STARTUP_HEAP_MINIMIZE_EFF_MB: u32 = 72;
pub const STARTUP_HEAP_MINIMIZE_PSS_MB: u32 = 98;
/// Gentler heap-minimize threshold when audio/media is actively playing (prevents stutter).
pub const AUDIBLE_HEAP_MINIMIZE_EFF_MB: u32 = 98;
pub const AUDIBLE_HEAP_MINIMIZE_PSS_MB: u32 = 134;

/// Slow-drift anti-expansion guard: triggers soft reclaim only on genuine upward drift
/// above an elevated floor (never on a flat steady plateau below `HEAP_MINIMIZE_EFF_THRESHOLD_MB`).
pub const SLOW_DRIFT_EXCESS_MB: u32 = 12;
pub const SLOW_DRIFT_FLOOR_EFF_MB: u32 = 92;
pub const AUDIBLE_SLOW_DRIFT_FLOOR_EFF_MB: u32 = 104;

/// Absolute effective RAM (PrivateDirty or PSS fallback) threshold for deep clean (single tab).
pub const DEEP_CLEAN_EFF_THRESHOLD_MB: u32 = 120;
/// Absolute PSS threshold for deep clean (single tab).
pub const DEEP_CLEAN_PSS_THRESHOLD_MB: u32 = 160;
/// Elevated deep-clean thresholds when audio/media is actively playing (avoid glitching audio).
pub const AUDIBLE_DEEP_CLEAN_EFF_MB: u32 = 145;
pub const AUDIBLE_DEEP_CLEAN_PSS_MB: u32 = 195;
pub const AUDIBLE_DEEP_CLEAN_MULTI_TAB_EFF_MB: u32 = 115;
/// Effective RAM threshold when >1 tabs are awake (triggers background tab hibernation).
pub const DEEP_CLEAN_MULTI_TAB_EFF_MB: u32 = 90;
/// PSS threshold when >1 tabs are awake.
pub const DEEP_CLEAN_MULTI_TAB_PSS_MB: u32 = 124;

/// Rapid growth over rolling window that triggers deep clean when above elevated floor.
pub const DEEP_CLEAN_SPIKE_EFF_MB: u32 = 30;
pub const DEEP_CLEAN_SPIKE_PSS_MB: u32 = 40;
pub const DEEP_CLEAN_SPIKE_FLOOR_EFF_MB: u32 = 96;
pub const DEEP_CLEAN_SPIKE_FLOOR_PSS_MB: u32 = 132;

/// Thresholds for zero-jank light native heap reclaim (`ACTION_RECLAIM_NATIVE_HEAP`).
pub const RECLAIM_EFF_THRESHOLD_MB: u32 = 55;
pub const RECLAIM_PSS_THRESHOLD_MB: u32 = 76;
pub const RECLAIM_SPIKE_EFF_MB: u32 = 12;
pub const RECLAIM_SPIKE_PSS_MB: u32 = 18;
pub const RECLAIM_TREND_FLOOR_EFF_MB: u32 = 52;

/// Named threshold aliases for tight RAM compaction (`MODERATE` 55 MB, `HIGH` 82 MB, `CRITICAL` 120 MB).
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
    foreground_grace_ticks: u64,
    is_backgrounded: bool,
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
            foreground_grace_ticks: 0,
            is_backgrounded: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn on_foreground_return(&mut self) {
        self.is_backgrounded = false;
        self.foreground_grace_ticks = FOREGROUND_RETURN_GRACE_TICKS;
        self.ring_len = 0;
        self.ring_pos = 0;
        self.consecutive_rising_ticks = 0;
        self.settled_floor_eff_mb = None;
        self.pending_rebound_check = false;
        self.last_deep_clean_eff_mb = None;
    }

    pub fn on_background(&mut self) {
        self.is_backgrounded = true;
        self.foreground_grace_ticks = 0;
        self.ring_len = 0;
        self.ring_pos = 0;
        self.consecutive_rising_ticks = 0;
        self.settled_floor_eff_mb = None;
        self.pending_rebound_check = false;
        self.last_deep_clean_eff_mb = None;
    }

    pub fn notify_lifecycle(&mut self, event: i32) {
        match event {
            LIFECYCLE_FOREGROUND_RETURN => self.on_foreground_return(),
            LIFECYCLE_BACKGROUND => self.on_background(),
            _ => {}
        }
    }

    pub fn is_backgrounded(&self) -> bool {
        self.is_backgrounded
    }

    pub fn foreground_grace_ticks_remaining(&self) -> u64 {
        self.foreground_grace_ticks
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

    fn window_stats(&self) -> Option<(u32, u32, u32, u32, MemSample)> {
        if self.ring_len == 0 {
            return None;
        }
        let mut min_eff = u32::MAX;
        let mut max_eff = 0u32;
        let mut min_pss = u32::MAX;
        let mut sum_eff = 0u64;
        for i in 0..self.ring_len {
            let s = self.ring[i];
            if s.eff_mb < min_eff {
                min_eff = s.eff_mb;
            }
            if s.eff_mb > max_eff {
                max_eff = s.eff_mb;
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
        Some((min_eff, max_eff, min_pss, avg_eff, self.ring[prev_idx]))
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
        let in_foreground_grace = if self.foreground_grace_ticks > 0 {
            self.foreground_grace_ticks -= 1;
            true
        } else {
            false
        };
        let in_startup_burst = now_tick <= STARTUP_BURST_TICKS && !has_audible_media;

        let prev_stats = self.window_stats();
        let (spike_eff, spike_pss, avg_eff, min_recent_eff, plateau_stable) = match prev_stats {
            Some((min_eff, max_eff, min_pss, avg_eff, prev_sample)) => {
                if eff_mb > prev_sample.eff_mb.saturating_add(2) {
                    self.consecutive_rising_ticks = self.consecutive_rising_ticks.saturating_add(1);
                } else if eff_mb.saturating_add(2) < prev_sample.eff_mb {
                    self.consecutive_rising_ticks = 0;
                } else {
                    self.consecutive_rising_ticks = self.consecutive_rising_ticks.saturating_sub(1);
                }
                let is_flat_plateau = self.ring_len >= 4
                    && max_eff.saturating_sub(min_eff) <= 2
                    && eff_mb.abs_diff(min_eff) <= 2;
                (
                    eff_mb.saturating_sub(min_eff),
                    pss_mb.saturating_sub(min_pss),
                    avg_eff,
                    min_eff,
                    is_flat_plateau,
                )
            }
            None => (0, 0, eff_mb, eff_mb, false),
        };

        // Track settled low-water floor outside foreground-restore grace; re-baseline when memory
        // stabilizes flat at a higher plateau so a prior Home/minimized floor never causes loops.
        if !in_foreground_grace {
            if plateau_stable {
                self.settled_floor_eff_mb = Some(min_recent_eff.min(eff_mb));
            } else {
                self.settled_floor_eff_mb = Some(match self.settled_floor_eff_mb {
                    Some(prev_floor) => prev_floor.min(eff_mb),
                    None => eff_mb,
                });
            }
        }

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
            && eff_mb >= 90
            && eff_mb > avg_eff.saturating_add(12);

        let slow_drift_floor = if has_audible_media {
            AUDIBLE_SLOW_DRIFT_FLOOR_EFF_MB
        } else {
            SLOW_DRIFT_FLOOR_EFF_MB
        };
        let slow_drift_reexpansion = !plateau_stable
            && self.consecutive_rising_ticks >= 2
            && eff_mb > min_recent_eff
            && self.settled_floor_eff_mb.map_or(false, |floor| {
                eff_mb >= slow_drift_floor
                    && eff_mb >= floor.saturating_add(SLOW_DRIFT_EXCESS_MB)
            });

        let action = if !in_foreground_grace
            && ((deep_cooldown_ready && (severe_pressure || severe_spike || sustained_leak))
                || deep_spike_bypass)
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
            if !in_foreground_grace && heap_min_ready && need_heap_min {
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

        if !in_foreground_grace {
            self.push_sample(MemSample { pss_mb, eff_mb });
        }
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
            assert_eq!(gov.tick(62, 48, 1), ACTION_NONE);
        }
        for _ in 0..5 {
            assert_eq!(gov.tick(70, 52, 1), ACTION_NONE);
        }
        assert_eq!(gov.tick(0, 0, 1), ACTION_NONE);
    }

    #[test]
    fn test_moderate_memory_triggers_reclaim_with_cooldown() {
        let mut gov = AndroidMemoryGovernor::new();
        // Advance past startup burst (5 ticks) so steady RECLAIM_COOLDOWN_TICKS=2 applies
        for _ in 0..STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(60, 48, 1), ACTION_NONE);
        }
        assert_eq!(gov.tick(80, 60, 1), ACTION_RECLAIM_NATIVE_HEAP);
        // Next tick is inside cooldown (RECLAIM_COOLDOWN_TICKS = 2)
        assert_eq!(gov.tick(80, 60, 1), ACTION_NONE);
        // 2nd tick after reclaim fires again
        assert_eq!(gov.tick(80, 60, 1), ACTION_RECLAIM_NATIVE_HEAP);
    }

    #[test]
    fn test_multi_tab_pressure_triggers_deep_clean() {
        let mut gov = AndroidMemoryGovernor::new();
        // Single tab at 95 MB PrivateDirty -> soft Gecko heap-minimize (keeps images fast!)
        assert_eq!(gov.tick(125, 95, 1), ACTION_GECKO_HEAP_MINIMIZE);
        // Multiple active tabs at 95 MB PrivateDirty -> hibernate bg tabs + heap-minimize
        assert_eq!(gov.tick(125, 95, 3), ACTION_DEEP_CLEAN);
        // Immediately after deep clean, cooldown blocks repeat deep clean
        assert_eq!(gov.tick(125, 95, 3), ACTION_NONE);
    }

    #[test]
    fn test_spike_detection_and_thrash_backoff() {
        let mut gov = AndroidMemoryGovernor::new();
        // Advance past startup burst so steady cooldowns apply cleanly
        for _ in 0..STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(65, 50, 1), ACTION_NONE);
        }
        assert_eq!(gov.tick(68, 52, 1), ACTION_NONE);
        // Sudden +48 MB PrivateDirty spike above spike floor -> deep clean!
        assert_eq!(gov.tick(136, 100, 1), ACTION_DEEP_CLEAN);
        assert_eq!(
            gov.current_deep_clean_cooldown_ticks(),
            DEEP_CLEAN_INITIAL_COOLDOWN_TICKS
        );

        // Memory refuses to drop (rebounds >= 92%) over next 3 ticks -> thrash backoff doubles cooldown
        assert_eq!(gov.tick(130, 96, 1), ACTION_NONE);
        assert_eq!(gov.tick(130, 96, 1), ACTION_RECLAIM_NATIVE_HEAP);
        assert_eq!(gov.tick(130, 96, 1), ACTION_GECKO_HEAP_MINIMIZE);
        assert_eq!(
            gov.current_deep_clean_cooldown_ticks(),
            DEEP_CLEAN_INITIAL_COOLDOWN_TICKS * 2
        );

        // Huge +45 MB fresh spike >= 3 ticks after deep clean bypasses backed-off cooldown
        assert_eq!(gov.tick(190, 145, 1), ACTION_DEEP_CLEAN);
    }

    #[test]
    fn test_sustained_leak_trend_triggers_deep_clean() {
        let mut gov = AndroidMemoryGovernor::new();
        for _ in 0..STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(65, 50, 1), ACTION_NONE);
        }
        // Steadily climbing memory from calm baseline (stays below absolute 120 MB / spike 96 MB floors)
        assert_eq!(gov.tick(76, 58, 1), ACTION_RECLAIM_NATIVE_HEAP);
        assert_eq!(gov.tick(92, 68, 1), ACTION_NONE);
        assert_eq!(gov.tick(106, 77, 1), ACTION_RECLAIM_NATIVE_HEAP);
        // 4th consecutive rising tick with eff >= 90 and well above rolling avg -> deep clean!
        assert_eq!(gov.tick(126, 94, 1), ACTION_DEEP_CLEAN);
    }

    #[test]
    fn test_audible_media_avoids_disruptive_deep_clean_until_severe_oom() {
        let mut gov = AndroidMemoryGovernor::new();
        // Normal active Spotify/music at 115 MB eff should NOT fire disruptive DEEP_CLEAN!
        assert_eq!(gov.tick_with_context(150, 115, 1, true), ACTION_GECKO_HEAP_MINIMIZE);
        // Next ticks stay on gentle native reclaim / none during 6-tick audible cooldown
        assert_eq!(gov.tick_with_context(150, 115, 1, true), ACTION_NONE);
        assert_eq!(gov.tick_with_context(150, 115, 1, true), ACTION_RECLAIM_NATIVE_HEAP);
        // True severe OOM (>= 145 MB eff) still triggers deep clean cleanly
        assert_eq!(gov.tick_with_context(200, 150, 1, true), ACTION_DEEP_CLEAN);
    }

    #[test]
    fn test_slow_drift_anti_expansion_triggers_heap_minimize() {
        let mut gov = AndroidMemoryGovernor::new();
        // Establish a settled calm baseline of 54 MB after startup burst
        for _ in 0..=STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(72, 54, 1), ACTION_NONE);
        }
        // Flat jump to 78 MB must NOT trigger heap-minimize; genuine upward creep toward 82+ MB does.
        assert_eq!(gov.tick(98, 78, 1), ACTION_RECLAIM_NATIVE_HEAP);
        assert_eq!(gov.tick(106, 84, 1), ACTION_GECKO_HEAP_MINIMIZE);
    }

    #[test]
    fn test_startup_burst_reclaims_faster() {
        let mut gov = AndroidMemoryGovernor::new();
        // Tick 1 inside startup burst: 74 MB eff (< steady 82 MB) already triggers soft heap-minimize
        assert_eq!(gov.tick(100, 74, 1), ACTION_GECKO_HEAP_MINIMIZE);
        // Tick 2: 1-tick startup burst reclaim cooldown allows immediate native heap reclaim
        assert_eq!(gov.tick(82, 60, 1), ACTION_RECLAIM_NATIVE_HEAP);
    }

    #[test]
    fn test_foreground_return_grace_suppresses_heap_min_and_deep_clean() {
        let mut gov = AndroidMemoryGovernor::new();
        // Advance past startup burst and fire a deep clean so cooldowns/floor are populated
        for _ in 0..STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(65, 50, 1), ACTION_NONE);
        }
        assert_eq!(gov.tick(170, 126, 1), ACTION_DEEP_CLEAN);
        // Advance past deep-clean cooldown
        for _ in 0..DEEP_CLEAN_INITIAL_COOLDOWN_TICKS {
            let _ = gov.tick(70, 52, 1);
        }

        // Background and return to foreground -> arms 2-tick grace window
        gov.notify_lifecycle(LIFECYCLE_BACKGROUND);
        assert!(gov.is_backgrounded());
        gov.notify_lifecycle(LIFECYCLE_FOREGROUND_RETURN);
        assert!(!gov.is_backgrounded());
        assert_eq!(
            gov.foreground_grace_ticks_remaining(),
            FOREGROUND_RETURN_GRACE_TICKS
        );

        // Grace tick 1: even at 130 MB eff (above both HEAP_MINIMIZE=82 and DEEP_CLEAN=120),
        // disruptive heap-minimize and deep-clean are suppressed; only light native reclaim fires.
        let a1 = gov.tick(170, 130, 2);
        assert_eq!(a1, ACTION_RECLAIM_NATIVE_HEAP);
        assert_eq!(gov.foreground_grace_ticks_remaining(), 1);

        // Grace tick 2: still suppressed (inside reclaim cooldown -> ACTION_NONE).
        let a2 = gov.tick(165, 125, 2);
        assert_eq!(a2, ACTION_NONE);
        assert_eq!(gov.foreground_grace_ticks_remaining(), 0);

        // Tick 3 (grace expired): if RAM remains elevated above threshold, normal governor resumes.
        let a3 = gov.tick(165, 125, 2);
        assert_eq!(a3, ACTION_DEEP_CLEAN);
    }

    #[test]
    fn test_foreground_return_grace_with_settled_tab_returns_calm() {
        let mut gov = AndroidMemoryGovernor::new();
        for _ in 0..STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(70, 52, 1), ACTION_NONE);
        }
        gov.on_background();
        assert!(gov.is_backgrounded());
        assert_eq!(gov.foreground_grace_ticks_remaining(), 0);

        gov.on_foreground_return();
        assert!(!gov.is_backgrounded());
        assert_eq!(gov.foreground_grace_ticks_remaining(), 2);

        // Tab restores briefly to 90 MB, then settles to 70 MB by tick 3: zero HEAP_MINIMIZE / DEEP_CLEAN thrash!
        assert_eq!(gov.tick(118, 90, 1), ACTION_RECLAIM_NATIVE_HEAP);
        assert_eq!(gov.tick(104, 78, 1), ACTION_NONE);
        assert_eq!(gov.tick(94, 70, 1), ACTION_RECLAIM_NATIVE_HEAP);

        // Unknown lifecycle events are safely ignored
        gov.notify_lifecycle(99);
        assert!(!gov.is_backgrounded());
        assert_eq!(gov.foreground_grace_ticks_remaining(), 0);
    }

    #[test]
    fn test_steady_state_search_tab_no_heap_minimize_thrash() {
        let mut gov = AndroidMemoryGovernor::new();
        for _ in 0..STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(70, 52, 1), ACTION_NONE);
        }
        // Steady 68-74 MB search / Google Account tab must never spam HEAP_MINIMIZE or DEEP_CLEAN.
        for _ in 0..12 {
            let action = gov.tick(96, 72, 1);
            assert!(
                action == ACTION_NONE || action == ACTION_RECLAIM_NATIVE_HEAP,
                "unexpected disruptive action {action} on calm 72 MB steady tab"
            );
        }
    }

    #[test]
    fn test_r1_10x_minimize_restore_cycles_no_false_deep_clean_spike() {
        let mut gov = AndroidMemoryGovernor::new();
        for _ in 0..STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(70, 52, 1), ACTION_NONE);
        }

        let mut deep_cleans = 0;
        for cycle in 0..10 {
            // App minimizes and RAM dips to 48 MB
            let _ = gov.tick(64, 48, 1);
            gov.on_background();

            // User returns to foreground -> arms 2-tick grace and resets pre-restore spike window
            gov.on_foreground_return();
            let a1 = gov.tick(64, 48, 1);
            let a2 = gov.tick(120, 92, 1);
            let a3 = gov.tick(124, 96, 1);

            assert_ne!(a1, ACTION_GECKO_HEAP_MINIMIZE, "cycle {cycle} t=1 heap_min");
            assert_ne!(a2, ACTION_GECKO_HEAP_MINIMIZE, "cycle {cycle} t=2 heap_min");
            for (step, act) in [(1, a1), (2, a2), (3, a3)] {
                if (act & ACTION_DEEP_CLEAN) != 0 {
                    deep_cleans += 1;
                }
                assert_ne!(
                    act, ACTION_DEEP_CLEAN,
                    "false ACTION_DEEP_CLEAN at cycle {cycle} t={step}"
                );
            }
        }
        assert_eq!(deep_cleans, 0);
    }

    #[test]
    fn test_r1_home_to_flat_78mb_account_tab_no_infinite_heap_minimize_loop() {
        let mut gov = AndroidMemoryGovernor::new();
        // Start on Home at 45 MB eff -> latches 45 MB floor initially
        for _ in 0..STARTUP_BURST_TICKS {
            assert_eq!(gov.tick(62, 45, 1), ACTION_NONE);
        }

        // Navigate to a steady Google Account tab sitting flat at 78 MB eff / 102 MB PSS (< 82 MB)
        let mut actions = Vec::new();
        for _ in 0..12 {
            actions.push(gov.tick(102, 78, 1));
        }

        assert!(
            actions
                .iter()
                .all(|&a| a == ACTION_NONE || a == ACTION_RECLAIM_NATIVE_HEAP),
            "expected calm steady actions without HEAP_MINIMIZE/DEEP_CLEAN loop, got {actions:?}"
        );
        assert!(
            !actions.contains(&ACTION_GECKO_HEAP_MINIMIZE),
            "unexpected ACTION_GECKO_HEAP_MINIMIZE loop on flat 78 MB tab: {actions:?}"
        );
        assert!(
            !actions.contains(&ACTION_DEEP_CLEAN),
            "unexpected ACTION_DEEP_CLEAN on flat 78 MB tab: {actions:?}"
        );
    }
}
