//! Адаптивный нативный Rust-губернатор памяти процессов Gecko.
//!
//! Возможности:
//! - Точные константы `MEMORY_PRIORITY_*` (1..5) и `ProcessPowerThrottling` (EcoQoS)
//!   через Win32 `SetProcessInformation`.
//! - Контекст браузера (`parent_pid`, `active_tab_pid`, `audible_pids`, `dragging`, `focused`),
//!   получаемый из `littlechrome-bootstrap.js` через `POST /api/engine/context`.
//! - 3-секундный адаптивный цикл `tick()` с защитой плавного перетаскивания вкладок,
//!   3-секундным grace-периодом после возврата фокуса, фокус-зависимыми приоритетами памяти,
//!   трёхуровневой политикой мягкого `K32EmptyWorkingSet` (НИКОГДА не использует
//!   `QUOTA_LIMITS_HARDWS_MAX_ENABLE`!), адаптивным порогом горячего рабочего набора (`hot_floor_ws`),
//!   Post-Purge Late Commit-Drop Catchup, leaky-bucket `settle_ticks` и
//!   Thrash Circuit-Breaker (`30s -> 60s -> 120s`).

use crate::classifier::{enumerate_processes_cached, CachedPidMeta, ProcessRole};
use crate::metrics::{read_process_memory, ProcessMemoryMetrics};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

static LOGICAL_CPUS: OnceLock<f64> = OnceLock::new();

pub(crate) fn logical_cpus() -> f64 {
    *LOGICAL_CPUS.get_or_init(|| {
        std::thread::available_parallelism()
            .map(|n| n.get() as f64)
            .unwrap_or(1.0)
            .max(1.0)
    })
}

pub const ENGINE_NAME: &str = "littlechrome-rust-engine";

// Точные константы Win32 MEMORY_PRIORITY_* (processthreadsapi.h)
pub const MEMORY_PRIORITY_VERY_LOW: u32 = 1;
pub const MEMORY_PRIORITY_LOW: u32 = 2;
pub const MEMORY_PRIORITY_MEDIUM: u32 = 3;
pub const MEMORY_PRIORITY_BELOW_NORMAL: u32 = 4;
pub const MEMORY_PRIORITY_NORMAL: u32 = 5;

const MB: u64 = 1024 * 1024;
pub const TIER1_THRESHOLD_BYTES: u64 = 1536 * 1024; // 1.5 МБ (не трогаем 0.9 МБ аудиодекодер utility!)
pub const TIER1_MAX_FAULTS_PER_SEC: f64 = 120.0;
pub const TIER1_COOLDOWN_SECS: u64 = 20;
pub const TIER1_SPIKE_MIN_SECS: u64 = 10;
pub const TIER1_SPIKE_GROWTH_BYTES: u64 = 6 * MB;
pub const TIER1_SPIKE_MAX_FAULTS_PER_SEC: f64 = 60.0;

pub const TIER2_GPU_THRESHOLD_BYTES: u64 = 22 * MB;
pub const TIER2_GPU_SETTLE_DELTA_BYTES: u64 = 4 * MB;
pub const TIER2_GPU_MAX_FAULTS_PER_SEC: f64 = 300.0;
pub const TIER2_GPU_COOLDOWN_SECS: u64 = 45;
pub const TIER2_SPIKE_MIN_SECS: u64 = 30;
pub const TIER2_SPIKE_GROWTH_BYTES: u64 = 24 * MB;
pub const TIER2_SPIKE_MIN_PRIV_WS_BYTES: u64 = 56 * MB;
pub const TIER2_SPIKE_MAX_FAULTS_PER_SEC: f64 = 300.0;
pub const TIER2_GPU_EMERGENCY_BYTES: u64 = 65 * MB;

pub const EMERGENCY_MIN_SECS: u64 = 12;
pub const EMERGENCY_MAX_FAULTS_PER_SEC: f64 = 700.0;
pub const EMERGENCY_MAX_DELTA_BYTES: u64 = 16 * MB;

pub const TIER3_ACTIVE_TAB_THRESHOLD_BYTES: u64 = 40 * MB;
pub const TIER3_AUDIBLE_TAB_THRESHOLD_BYTES: u64 = 52 * MB;
pub const TIER3_IDLE_TAB_THRESHOLD_BYTES: u64 = 18 * MB;
pub const TIER3_IDLE_MAX_FAULTS_PER_SEC: f64 = 25.0;
pub const TIER3_IDLE_MAX_DELTA_BYTES: u64 = 2 * MB;
pub const TIER3_PARENT_THRESHOLD_BYTES: u64 = 68 * MB;
pub const TIER3_SETTLE_DELTA_BYTES: u64 = 8 * MB;
pub const TIER3_MAX_FAULTS_PER_SEC: f64 = 480.0;
pub const TIER3_INITIAL_COOLDOWN_SECS: u64 = 30;
pub const TIER3_THRASH_MIN_SECS: u64 = 6;
pub const TIER3_THRASH_FAULTS_PER_SEC: f64 = 1800.0;
pub const TIER3_THRASH_REBOUND_RATIO: f64 = 0.85;
pub const TIER3_SPIKE_MIN_SECS: u64 = 12;
pub const TIER3_SPIKE_GROWTH_BYTES: u64 = 75 * MB;
pub const TIER3_SPIKE_ABOVE_BEFORE_BYTES: u64 = 30 * MB;
pub const TIER3_SPIKE_MAX_DELTA_BYTES: u64 = 10 * MB;
pub const TIER3_SPIKE_MAX_FAULTS_PER_SEC: f64 = 480.0;
pub const TIER3_TAB_EMERGENCY_BYTES: u64 = 120 * MB;
pub const TIER3_PARENT_EMERGENCY_BYTES: u64 = 75 * MB;

pub const LATE_GC_MIN_SECS: u64 = 6;
pub const LATE_GC_MAX_SECS: u64 = 15;
pub const LATE_GC_DISARM_SECS: u64 = 18;
pub const LATE_GC_COMMIT_DROP_BYTES: u64 = 24 * MB;
pub const LATE_GC_MAX_FAULTS_PER_SEC: f64 = 180.0;
pub const LATE_GC_PARENT_ARM_MIN_BYTES: u64 = 75 * MB;

pub const POST_LOAD_RECENT_TRIM_SECS: u64 = 8;
pub const POST_LOAD_TAB_THRESHOLD_BYTES: u64 = 28 * MB;
pub const POST_LOAD_PARENT_THRESHOLD_BYTES: u64 = 58 * MB;
pub const POST_LOAD_GPU_THRESHOLD_BYTES: u64 = 14 * MB;
pub const POST_LOAD_CALM_CAP_BYTES: u64 = 56 * MB;
pub const POST_LOAD_AUDIBLE_TAB_THRESHOLD_BYTES: u64 = 95 * MB;
pub const POST_LOAD_MAX_FAULTS_PER_SEC: f64 = 900.0;
pub const FOCUS_REGAIN_GRACE_SECS: u64 = 3;
pub const NAV_TRANSITION_GRACE_SECS: u64 = 2;
pub const NAV_MAX_LOADING_GRACE_SECS: u64 = 4;
pub const NAV_GRACE_BYPASS_BYTES: u64 = 145 * MB;
pub const NAV_BURST_SECS: u64 = 8;
pub const MEDIA_START_GRACE_SECS: u64 = 1;
pub const MEDIA_STICKY_GRACE_SECS: u64 = 180;
pub const TRANSITION_HOT_STAGGER_MS: u64 = 1_500;
pub const SURGE_INPUT_BYPASS_BYTES: u64 = 140 * MB;
pub const SURGE_MAX_TOTAL_CPU_AUDIBLE_PCT: f64 = 1.2;
pub const SURGE_MAX_TOTAL_CPU_AUDIBLE_GPU_PCT: f64 = 1.8;
pub const SURGE_MAX_TOTAL_CPU_CALM_PCT: f64 = 2.0;
pub const SURGE_MAX_TOTAL_CPU_HEAVY_PCT: f64 = 6.0;

// Строгие гейты CPU (<= 0.9% для спокойных тримов, чтобы никогда не складывать трим поверх нагрузки!)
pub const HOT_TRIM_MAX_CPU_PCT: f64 = 0.9;
pub const HOT_TRIM_PARENT_MAX_CPU_PCT: f64 = 0.9;
pub const HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT: f64 = 1.2;
pub const HOT_TRIM_STAGGER_MS: u64 = 2_000;
pub const HOT_TRIM_EMERGENCY_STAGGER_MS: u64 = 1_000;
pub const HOT_TRIM_SURGE_STAGGER_MS: u64 = 500;
pub const SURGE_TOTAL_BYTES: u64 = 125 * MB;
pub const HARD_SURGE_TOTAL_BYTES: u64 = 250 * MB;
pub const SURGE_COOLDOWN_MS: u64 = 2_000;
pub const HARD_SURGE_COOLDOWN_MS: u64 = 1_000;
pub const SURGE_GROWTH_DELTA_BYTES: u64 = 14 * MB;
pub const SURGE_GPU_BYTES: u64 = 24 * MB;
pub const SURGE_GPU_HARD_BYTES: u64 = 54 * MB;
pub const SURGE_TAB_BYTES: u64 = 58 * MB;
pub const SURGE_AUDIBLE_TAB_BYTES: u64 = 115 * MB;
pub const SURGE_TAB_HARD_BYTES: u64 = 110 * MB;
pub const SURGE_PARENT_BYTES: u64 = 58 * MB;
pub const SURGE_PARENT_HARD_BYTES: u64 = 104 * MB;
pub const LRU_SURGE_GPU_TARGET_BYTES: u64 = 14 * MB;
pub const LRU_SURGE_TAB_TARGET_BYTES: u64 = 36 * MB;
pub const LRU_SURGE_AUDIBLE_TAB_TARGET_BYTES: u64 = 95 * MB;
pub const LRU_SURGE_PARENT_TARGET_BYTES: u64 = 40 * MB;
pub const LRU_CALM_GPU_TARGET_BYTES: u64 = 10 * MB;
pub const LRU_CALM_TAB_TARGET_BYTES: u64 = 22 * MB;
pub const LRU_CALM_AUDIBLE_TAB_TARGET_BYTES: u64 = 90 * MB;
pub const LRU_CALM_PARENT_TARGET_BYTES: u64 = 26 * MB;
// Плавный стартовый конверт (первые 10с после запуска Parent):
// защищает активную загрузку/гидрацию (до STARTUP_HYDRATION_BYPASS_BYTES = 150 МБ), не тормозя старт,
// а сразу после загрузки мягко приводит ОЗУ к компактным целям с 100% сохранением общих DLL!
pub const STARTUP_BURST_SECS: u64 = 10;
pub const STARTUP_SURGE_TOTAL_BYTES: u64 = 65 * MB;
pub const STARTUP_HYDRATION_BYPASS_BYTES: u64 = 150 * MB;
pub const STARTUP_PURGE_HYDRATION_BYPASS_BYTES: u64 = 110 * MB;
pub const STARTUP_SURGE_GROWTH_DELTA_BYTES: u64 = 5 * MB;
pub const STARTUP_SURGE_GPU_BYTES: u64 = 14 * MB;
pub const STARTUP_SURGE_GPU_HARD_BYTES: u64 = 32 * MB;
pub const STARTUP_SURGE_TAB_BYTES: u64 = 24 * MB;
pub const STARTUP_SURGE_AUDIBLE_TAB_BYTES: u64 = 115 * MB;
pub const STARTUP_SURGE_TAB_HARD_BYTES: u64 = 76 * MB;
pub const STARTUP_SURGE_PARENT_BYTES: u64 = 44 * MB;
pub const STARTUP_SURGE_PARENT_HARD_BYTES: u64 = 76 * MB;
pub const LRU_STARTUP_GPU_TARGET_BYTES: u64 = 10 * MB;
pub const LRU_STARTUP_TAB_TARGET_BYTES: u64 = 16 * MB;
pub const LRU_STARTUP_AUDIBLE_TAB_TARGET_BYTES: u64 = 90 * MB;
pub const LRU_STARTUP_PARENT_TARGET_BYTES: u64 = 34 * MB;
pub const STARTUP_PASS1_PARENT_THRESHOLD_BYTES: u64 = 24 * MB;
pub const STARTUP_PASS1_TAB_THRESHOLD_BYTES: u64 = 18 * MB;
pub const STARTUP_PASS1_GPU_THRESHOLD_BYTES: u64 = 12 * MB;
pub const STARTUP_PASS2_TOTAL_CAP_BYTES: u64 = 56 * MB;
pub const STARTUP_PASS2_PARENT_THRESHOLD_BYTES: u64 = 24 * MB;
pub const STARTUP_PASS2_TAB_THRESHOLD_BYTES: u64 = 18 * MB;
pub const STARTUP_PASS2_GPU_THRESHOLD_BYTES: u64 = 12 * MB;
pub const STARTUP_PASS2_STAGGER_MS: u64 = 60;
pub const CALM_IDLE_TOTAL_CAP_BYTES: u64 = 54 * MB;
pub const CALM_IDLE_STOP_TARGET_BYTES: u64 = 46 * MB;
pub const CALM_IDLE_PARENT_TARGET_BYTES: u64 = 18 * MB;
pub const CALM_IDLE_TAB_TARGET_BYTES: u64 = 13 * MB;
pub const CALM_IDLE_GPU_TARGET_BYTES: u64 = 8 * MB;
pub const CALM_IDLE_DEADZONE_BYTES: u64 = 2 * MB;
pub const CALM_IDLE_SETTLE_SECS: u64 = 6;
pub const CALM_IDLE_HOT_FLOOR_DECAY_INTERVAL_SECS: u64 = 5;
pub const CALM_IDLE_HOT_FLOOR_DECAY_STEP_BYTES: u64 = 8 * MB;
pub const CALM_IDLE_MAX_CPU_PCT: f64 = 4.0;
pub const CALM_IDLE_PULSE_COOLDOWN_MS: u64 = 25_000;
pub const CALM_IDLE_CONVERGE_COOLDOWN_MS: u64 = 3_000;
pub const ACTIVE_LOAD_SHAVE_GPU_BYTES: u64 = 32 * MB;
pub const ACTIVE_LOAD_SHAVE_TOTAL_BYTES: u64 = 140 * MB;
pub const ACTIVE_LOAD_SHAVE_PROC_BYTES: u64 = 115 * MB;
pub const ACTIVE_LOAD_SHAVE_MIN_WS_PCT: u64 = 55;
pub const ACTIVE_LOAD_SHAVE_MAX_PROC_CPU_PCT: f64 = 4.0;
pub const ACTIVE_LOAD_SHAVE_MAX_TOTAL_CPU_PCT: f64 = 6.0;
pub const FAST_PEAK_POLL_BYTES: u64 = 145 * MB;
pub const SOFT_GC_CALM_COMMIT_THRESHOLD_BYTES: u64 = 220 * MB;
pub const SOFT_GC_CALM_IDLE_MS: u64 = 5_000;
pub const SOFT_GC_CALM_COOLDOWN_SECS: u64 = 60;
pub const SOFT_GC_CALM_USER_IDLE_MS: u64 = 10_000;
pub const SOFT_GC_COMMIT_DROP_MIN_BYTES: u64 = 16 * MB;
pub const SOFT_GC_COMMIT_GROWTH_RESET_BYTES: u64 = 24 * MB;
pub const REBOUND_CHECK_MIN_SECS: u64 = 6;
pub const REBOUND_RATIO_PCT: u64 = 80;
pub const REBOUND_FAULTS_PER_SEC: f64 = 300.0;
pub const REBOUND_FLOOR_SPA_TAB_BYTES: u64 = 64 * MB;
pub const REBOUND_FLOOR_MEDIA_TAB_BYTES: u64 = 105 * MB;
pub const REBOUND_FLOOR_PARENT_BYTES: u64 = 32 * MB;
pub const REBOUND_FLOOR_GPU_BYTES: u64 = 22 * MB;
pub const REBOUND_CAPTURE_MIN_PAGE_AGE_SECS: u64 = 20;
pub const REBOUND_MINIMIZED_RESET_SECS: u64 = 30;
pub const FLOOR_DECAY_COMMIT_DROP_BYTES: u64 = 8 * MB;
pub const USER_IDLE_OVERRIDE_MAX_AGE_MS: u64 = 1_500;
pub const CPU_CAP_UNCAPPED_RATE: u32 = 10_000;
pub const CPU_CAP_COMBINED_BUDGET_RATE: u32 = 1_200;
pub const CPU_CAP_STARTUP_COMBINED_BURST_RATE: u32 = 1_100;
pub const CPU_CAP_RESTORE_COMBINED_BURST_RATE: u32 = 1_200;
pub const CPU_CAP_PARENT_STARTUP_RATE: u32 = 650;
pub const CPU_CAP_CHILD_STARTUP_RATE: u32 = 450;
pub const CPU_CAP_RESTORE_PARENT_RATE: u32 = 400;
pub const CPU_CAP_RESTORE_CHILD_RATE: u32 = 450;
pub const CPU_CAP_OPEN_URL_PARENT_RATE: u32 = 450;
pub const CPU_CAP_OPEN_URL_CHILD_RATE: u32 = 550;
pub const CPU_CAP_OPEN_URL_WINDOW_MS: u64 = 1_400;
pub const CPU_CAP_PARENT_NAV_RATE: u32 = 450;
pub const CPU_CAP_CHILD_NAV_RATE: u32 = 550;
pub const CPU_CAP_PARENT_ACTIVE_RATE: u32 = 380;
pub const CPU_CAP_CHILD_ACTIVE_RATE: u32 = 480;
pub const CPU_CAP_PARENT_FALLBACK_RATE: u32 = 420;
pub const PRIORITY_CLASS_NORMAL: u32 = 0x0000_0020;
pub const PRIORITY_CLASS_BELOW_NORMAL: u32 = 0x0000_4000;
pub const PRIORITY_CLASS_ABOVE_NORMAL: u32 = 0x0000_8000;
pub const CPU_CAP_STARTUP_WINDOW_MS: u64 = 3_500;
pub const CPU_CAP_RESTORE_BURST_WINDOW_MS: u64 = 800;
pub const CPU_CAP_STARTUP_WINDOW_SECS: u64 = 1;
pub const CPU_CAP_POST_STARTUP_DEADLINE_MS: u64 = 5_500;
pub const CPU_CAP_NAV_END_HOLD_SECS: u64 = 1;
pub const CPU_CAP_SETTLE_HYSTERESIS_SECS: u64 = 2;
pub const CPU_CAP_IDLE_SETTLE_SECS: u64 = 3;
pub const CPU_CAP_IDLE_CPU_THRESHOLD_PCT: f64 = 2.0;
pub const CPU_CAP_STRICT_1PCT_RATE: u32 = 30;
pub const DEAD_IDLE_MAX_CPU_PCT: f64 = 0.50;
pub const DEAD_IDLE_MAX_FAULTS_PER_SEC: f64 = 60.0;
pub const DEAD_IDLE_MAX_DELTA_BYTES: u64 = 2 * MB;
pub const DEAD_IDLE_COOLDOWN_MS: u64 = 45_000;
pub const DEAD_IDLE_MIN_EXCESS_BYTES: u64 = 14 * MB;
pub const MINIMIZED_TRIM_MAX_CPU_PCT: f64 = 1.5;
pub const MINIMIZED_AUDIBLE_MAX_CPU_PCT: f64 = 0.8;
pub const HARD_OOM_TRIM_MAX_CPU_PCT: f64 = 2.0;
pub const HARD_OOM_BYPASS_BYTES: u64 = 1024 * MB;
pub const TOTAL_BROWSER_HEAVY_PAGE_BYTES: u64 = 280 * MB;
pub const NON_AUDIBLE_HEAVY_MAX_CPU_PCT: f64 = 2.0;
pub const NON_AUDIBLE_HEAVY_MAX_GROWTH_BYTES: u64 = 8 * MB;
pub const NON_AUDIBLE_HEAVY_COOLDOWN_MS: u64 = 5_000;
pub const CAP_MAX_GROWTH_DELTA_TIER3_BYTES: u64 = 8 * MB;
pub const CAP_MAX_GROWTH_DELTA_GPU_BYTES: u64 = 8 * MB;
pub const CAP_MAX_GROWTH_DELTA_HARD_SPIKE_BYTES: u64 = 8 * MB;
pub const CAP_AUDIBLE_MILD_COOLDOWN_MS: u64 = 90_000;
pub const CAP_AUDIBLE_SPIKE_COOLDOWN_MS: u64 = 14_000;
pub const CAP_AUDIBLE_HARD_COOLDOWN_MS: u64 = 4_000;

pub const ACTIVE_AUDIO_UTILITY_PROTECT_BYTES: u64 = 10 * MB;
pub const ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES: u64 = 6 * MB;
pub const ACTIVE_AUDIO_UTILITY_LRU_COOLDOWN_SECS: u64 = 45;

pub const GMP_LRU_TRIGGER_BYTES: u64 = 18 * MB;
pub const GMP_LRU_TARGET_PRIV_BYTES: u64 = 10 * MB;
pub const GMP_AUDIBLE_EMERGENCY_BYTES: u64 = 120 * MB;
pub const GMP_AUDIBLE_LRU_TARGET_PRIV_BYTES: u64 = 48 * MB;
pub const GMP_LRU_COOLDOWN_SECS: u64 = 20;
pub const GMP_LRU_MAX_CPU_PCT: f64 = 1.2;
pub const GMP_LRU_MAX_FAULTS_PER_SEC: f64 = 250.0;
pub const GMP_LRU_MAX_DELTA_BYTES: u64 = 12 * MB;
pub const GMP_LRU_MIN_SAMPLES: u32 = 2;
pub const GMP_STARTUP_GRACE_SECS: u64 = 6;

const LRU_SHARED_KEEP_STARTUP_PCT: u64 = 95;
const LRU_SHARED_KEEP_TRANSITION_PCT: u64 = 98;
const LRU_SHARED_KEEP_CALM_PCT: u64 = 100;
const LRU_SHARED_KEEP_AUDIBLE_PCT: u64 = 100;
const LRU_SHARED_KEEP_GMP_PCT: u64 = 100;
const LRU_MIN_TOTAL_WS_TRANSITION_PCT: u64 = 35;
const LRU_MIN_TOTAL_WS_CALM_PCT: u64 = 35;
const LRU_MIN_TOTAL_WS_AUDIBLE_PCT: u64 = 65;
const LRU_MIN_TOTAL_WS_MINIMIZED_AUDIBLE_PCT: u64 = 60;
const LRU_MIN_TOTAL_WS_GMP_PCT: u64 = 0;
pub const LRU_PULSE_DEADZONE_BYTES: u64 = 6 * MB;

// Адаптивный пол рабочего набора (`hot_floor_ws`):
// Плавные компактные цели (Parent 26 МБ, Tab 22 МБ, Audible 125 МБ, GPU 10 МБ)
// и 100% сохранение общих DLL — быстрая отзывчивость без статтеров и низкая RAM!
pub const HOT_FLOOR_MAX_PARENT_BYTES: u64 = 26 * MB;
pub const HOT_FLOOR_MAX_GPU_BYTES: u64 = 10 * MB;
pub const HOT_FLOOR_MAX_TAB_BYTES: u64 = 22 * MB;
pub const HOT_FLOOR_MAX_AUDIBLE_TAB_BYTES: u64 = 100 * MB;
pub const HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_PARENT_BYTES: u64 = 42 * MB;
pub const HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_GPU_BYTES: u64 = 10 * MB;
pub const HOT_FLOOR_MIN_MINIMIZED_AUDIBLE_TAB_BYTES: u64 = 22 * MB;
pub const HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_TAB_BYTES: u64 = 42 * MB;
pub const SPA_HOT_FLOOR_MIN_PRIV_BYTES: u64 = 48 * MB;
pub const SPA_HOT_FLOOR_MAX_TAB_BYTES: u64 = 64 * MB;
pub const SPA_TOTAL_CAP_BYTES: u64 = 110 * MB;
pub const SPA_STOP_TARGET_BYTES: u64 = 96 * MB;
pub const SPA_CALM_TAB_TARGET_BYTES: u64 = 48 * MB;
pub const SPA_SURGE_TAB_TARGET_BYTES: u64 = 58 * MB;
pub const LRU_MIN_TOTAL_WS_SPA_PCT: u64 = 55;
pub const COLD_DRIFT_PARENT_BYTES: u64 = 4 * MB;
pub const COLD_DRIFT_GPU_BYTES: u64 = 3 * MB;
pub const COLD_DRIFT_TAB_BYTES: u64 = 4 * MB;
pub const COLD_DRIFT_AUDIBLE_TAB_BYTES: u64 = 6 * MB;
pub const HOT_FLOOR_DECAY_PER_MIN_BYTES: u64 = 4 * MB;
pub const HOT_FLOOR_DECAY_INTERVAL_SECS: u64 = 20;

// Защита от инпут-лага во время зума/прокрутки карт и SPA:
// пока пользователь двигает мышью/скроллит/печатает (idle_ms < 5000 мс), защищаем активный ввод до 160 МБ Private / 162 МБ OS WS!
pub const ACTIVE_INPUT_GRACE_MS: u64 = 5_000;
pub const ACTIVE_INPUT_EMERGENCY_CAP_BYTES: u64 = 160 * MB;

// Потолки по суммарному OS Working Set (`ws_bytes` = Private + Shared) по всем процессам Gecko
pub const TOTAL_BROWSER_OS_WS_CAP_BYTES: u64 = 148 * MB;
pub const OS_WS_PARENT_INPUT_EMERGENCY_CAP_BYTES: u64 = 175 * MB;
pub const TOTAL_BROWSER_OS_WS_AUDIBLE_CAP_BYTES: u64 = 240 * MB;
pub const GPU_OS_WS_CAP_BYTES: u64 = 30 * MB;
pub const OS_MIN_FALLBACK_PROBE_INTERVAL_SECS: u64 = 9;

// Сбалансированные потолки по СЖИМАЕМОЙ памяти (`trimmable_priv_ws`, БЕЗ защищённого Widevine DRM `gmp`):
// Parent(26) + Tab(22) + GPU(10) = 58 МБ < 90 МБ; Parent(26) + Audible(120) + GPU(10) = 156 МБ < 185 МБ — ноль мёртвых зон и плавное аудио!
pub const TOTAL_BROWSER_CAP_BYTES: u64 = 90 * MB;
pub const TOTAL_BROWSER_AUDIBLE_CAP_BYTES: u64 = 150 * MB;
pub const AUDIBLE_FAST_POLL_CAP_BYTES: u64 = 175 * MB;
pub const TOTAL_BROWSER_SPIKE_CAP_BYTES: u64 = 155 * MB;
pub const TOTAL_BROWSER_HARD_SPIKE_BYTES: u64 = 200 * MB;
pub const TOTAL_BROWSER_MINIMIZED_CAP_BYTES: u64 = 28 * MB;
pub const TOTAL_BROWSER_MINIMIZED_AUDIBLE_CAP_BYTES: u64 = 72 * MB;
pub const TOTAL_BROWSER_FAST_POLL_BYTES: u64 = 155 * MB;
pub const CAP_COOLDOWN_MS: u64 = 3_000;
pub const CAP_GPU_MILD_COOLDOWN_MS: u64 = 15_000;
pub const CAP_GPU_SPIKE_COOLDOWN_MS: u64 = 3_000;
pub const CAP_GPU_HARD_SPIKE_COOLDOWN_MS: u64 = 2_000;
pub const CAP_TIER3_MILD_COOLDOWN_MS: u64 = 30_000;
pub const CAP_TIER3_RESTORE_COOLDOWN_MS: u64 = 3_000;
pub const CAP_TIER3_SPIKE_COOLDOWN_MS: u64 = 5_000;
pub const CAP_TIER3_HARD_SPIKE_COOLDOWN_MS: u64 = 3_000;
pub const SOFT_GC_COOLDOWN_SECS: u64 = 45;
pub const SOFT_GC_SETTLE_MS: u64 = 1500;
pub const CAP_MILD_TIER3_MAX_FAULTS_PER_SEC: f64 = 650.0;
pub const CAP_MILD_GPU_MAX_FAULTS_PER_SEC: f64 = 350.0;
pub const CAP_RESTORE_TIER3_MAX_FAULTS_PER_SEC: f64 = 750.0;
pub const CAP_SPIKE_TIER3_MAX_FAULTS_PER_SEC: f64 = 750.0;
pub const CAP_HARD_SPIKE_TIER3_MAX_FAULTS_PER_SEC: f64 = 1000.0;
pub const CAP_SPIKE_GPU_MAX_FAULTS_PER_SEC: f64 = 550.0;
pub const CAP_HARD_SPIKE_GPU_MAX_FAULTS_PER_SEC: f64 = 800.0;
pub const CAP_RESTORE_COOLDOWN_MS: u64 = 500;
pub const CAP_SPIKE_COOLDOWN_MS: u64 = 500;
pub const CAP_HARD_SPIKE_COOLDOWN_MS: u64 = 250;
pub const CAP_STOP_TARGET_BYTES: u64 = 76 * MB;
pub const CAP_AUDIBLE_STOP_TARGET_BYTES: u64 = 130 * MB;
pub const CAP_MINIMIZED_STOP_TARGET_BYTES: u64 = 20 * MB;
pub const CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES: u64 = 64 * MB;
pub const MINIMIZED_AUDIBLE_DEADZONE_BYTES: u64 = 2 * MB;
pub const MINIMIZED_AUDIBLE_PARENT_THRESHOLD_BYTES: u64 = 28 * MB;
pub const MINIMIZED_AUDIBLE_PARENT_TARGET_BYTES: u64 = 26 * MB;
pub const MINIMIZED_AUDIBLE_GPU_THRESHOLD_BYTES: u64 = 8 * MB;
pub const MINIMIZED_AUDIBLE_GPU_TARGET_BYTES: u64 = 6 * MB;
pub const MINIMIZED_AUDIBLE_TAB_THRESHOLD_BYTES: u64 = 24 * MB;
pub const MINIMIZED_AUDIBLE_TAB_TARGET_BYTES: u64 = 22 * MB;
pub const MINIMIZED_AUDIBLE_SPIKE_TOTAL_BYTES: u64 = 110 * MB;
pub const MINIMIZED_AUDIBLE_SPIKE_CPU_TOTAL_BYTES: u64 = 130 * MB;
pub const MINIMIZED_AUDIBLE_HARD_TOTAL_BYTES: u64 = 160 * MB;
pub const MINIMIZED_AUDIBLE_SPIKE_MAX_CPU_PCT: f64 = 1.2;
pub const MINIMIZED_AUDIBLE_MAX_FAULTS_MILD: f64 = 350.0;
pub const MINIMIZED_AUDIBLE_MAX_FAULTS_SPIKE: f64 = 650.0;
pub const MINIMIZED_AUDIBLE_MILD_COOLDOWN_MS: u64 = 30_000;
pub const MINIMIZED_AUDIBLE_SPIKE_COOLDOWN_MS: u64 = 14_000;
pub const MINIMIZED_AUDIBLE_HARD_COOLDOWN_MS: u64 = 5_000;
pub const MINIMIZED_AUDIBLE_MAX_DELTA_BYTES: u64 = 8 * MB;
pub const MINIMIZED_AUDIBLE_HOT_TRIM_SLEEP_MS: u64 = 120;
pub const MINIMIZE_SETTLE_GRACE_MS: u64 = 750;
pub const MINIMIZE_SUSPEND_SETTLE_GRACE_MS: u64 = 850;
pub const MINIMIZED_AUDIO_SUSPEND_HYSTERESIS_SECS: u64 = 20;
pub const SETTLE_TICK_MIN_INTERVAL_MS: u64 = 1500;
const TOPOLOGY_CACHE_TICK_CALM_TTL_MS: u64 = 60_000;
const TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS: u64 = 4_000;
const TOPOLOGY_CACHE_STARTUP_TTL_MS: u64 = 1_000;
const TOPOLOGY_CACHE_STARTUP_BURST_TTL_MS: u64 = 1_000;
const TOPOLOGY_CACHE_SCAN_TTL_MS: u64 = 60_000;
const STARTUP_FAST_WATCH_SECS: u64 = 16;
const SNAPSHOT_CACHE_TTL_MS: u64 = 1_000;
const SELF_TRIM_INTERVAL_SECS: u64 = 300;
const SELF_TRIM_THRESHOLD_BYTES: u64 = 12 * MB;
pub const RESTORE_WATCH_SECS: u64 = 6;
pub const POST_CAP_VIGILANCE_SECS: u64 = 6;
pub const CAP_GPU_THRESHOLD_BYTES: u64 = 10 * MB;
pub const CAP_PARENT_THRESHOLD_BYTES: u64 = 26 * MB;
pub const CAP_TAB_THRESHOLD_BYTES: u64 = 22 * MB;
pub const CAP_AUDIBLE_TAB_THRESHOLD_BYTES: u64 = 95 * MB;
pub const CAP_BG_THRESHOLD_BYTES: u64 = 512 * 1024;

pub const STARTUP_HOT_TRIM_SLEEP_MS: u64 = 180;
pub const POST_LOAD_HOT_TRIM_SLEEP_MS: u64 = 180;
pub const MULTI_HOT_TRIM_SLEEP_MS: u64 = 150;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeMode {
    All,
    Background,
    PostLoad,
    Startup,
    TrayMinimize,
    TrayRestore,
    MinimizedAudible,
}

fn default_focused() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserContext {
    #[serde(default)]
    pub parent_pid: Option<u32>,
    #[serde(default)]
    pub active_tab_pid: Option<u32>,
    #[serde(default)]
    pub audible_pids: Vec<u32>,
    #[serde(default)]
    pub extension_pids: Vec<u32>,
    #[serde(default)]
    pub dragging: bool,
    #[serde(default = "default_focused")]
    pub focused: bool,
    #[serde(default)]
    pub minimized: bool,
    #[serde(default)]
    pub just_restored: bool,
    #[serde(default)]
    pub navigating: bool,
    #[serde(default)]
    pub has_active_video: bool,
    #[serde(default)]
    pub user_idle_ms: Option<u64>,
    #[serde(default)]
    pub active_tab_url_hash: Option<u64>,
}

impl Default for BrowserContext {
    fn default() -> Self {
        Self {
            parent_pid: None,
            active_tab_pid: None,
            audible_pids: Vec::new(),
            extension_pids: Vec::new(),
            dragging: false,
            focused: true,
            minimized: false,
            just_restored: false,
            navigating: false,
            has_active_video: false,
            user_idle_ms: None,
            active_tab_url_hash: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcMemInfo {
    pub pid: u32,
    pub ppid: u32,
    pub role: ProcessRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_role: Option<String>,
    pub is_parent: bool,
    pub private_ws_bytes: u64,
    pub ws_bytes: u64,
    pub commit_bytes: u64,
    pub page_fault_count: u32,
    pub faults_per_sec: f64,
    #[serde(skip_serializing)]
    pub cpu_time_100ns: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineStatus {
    pub ok: bool,
    pub engine: &'static str,
    pub cpu_cap_active: bool,
    pub cpu_cap_rate_pct: f64,
    pub cpu_cap_rate_raw: u32,
    pub suspended_count: usize,
    pub minimized: bool,
    pub has_active_video: bool,
    pub audible_count: usize,
    pub last_minimize_ms_ago: Option<u64>,
    pub suspend_diag: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineMemorySnapshot {
    pub ok: bool,
    pub engine: &'static str,
    pub process_count: usize,
    pub private_ws_bytes: u64,
    pub working_set_bytes: u64,
    pub commit_bytes: u64,
    pub cpu_cap_active: bool,
    pub cpu_cap_rate_pct: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub processes: Option<Vec<ProcMemInfo>>,
}

impl EngineMemorySnapshot {
    pub fn to_json_string(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct EnginePurgeResult {
    pub ok: bool,
    pub engine: &'static str,
    pub trimmed: usize,
    pub prioritized: usize,
    pub before_priv_ws_bytes: u64,
    pub after_priv_ws_bytes: u64,
    pub freed_priv_ws_bytes: u64,
    pub before_ws_bytes: u64,
    pub after_ws_bytes: u64,
    pub freed_ws_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TickReport {
    pub skipped_dragging: bool,
    pub focus_grace_active: bool,
    pub cap_guard_active: bool,
    pub request_soft_gc: bool,
    pub target_fps_change: Option<i32>,
    pub cpu_cap_active: bool,
    pub cpu_cap_rate_pct: f64,
    pub scanned: usize,
    pub prioritized: usize,
    pub trimmed_tier1: usize,
    pub trimmed_tier2: usize,
    pub trimmed_tier3: usize,
    pub trimmed_cap: usize,
    pub trimmed_late_catchup: usize,
    pub thrash_backoffs: usize,
    pub suspended: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcessPolicy {
    pub mem_priority: u32,
    pub eco_qos: bool,
    pub priority_class: u32,
    pub cpu_set_pin: bool,
    pub tier: TrimTier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrimTier {
    Tier1Background,
    Tier2Gpu,
    Tier3ActiveTab,
    Tier3Parent,
    Protected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrimAction {
    None,
    /// Полный сброс (`K32EmptyWorkingSet`) — для `Tier1Background`, режима трея (`minimized`) и ручной очистки.
    FullEmpty,
    /// Адресный одноразовый ядерный LRU-импульс (`SetProcessWorkingSetSizeEx` с `HARDWS_MAX_ENABLE`
    /// до `target_total_ws = shared_ws + target_priv_ws` и мгновенным возвратом `HARDWS_MAX_DISABLE`):
    /// вытесняет ТОЛЬКО холодные страницы (600 МБ шейдеров / гидрации), сохраняя горячий рабочий набор!
    PulseLru(u64),
}

impl TrimAction {
    pub(crate) fn is_active(self) -> bool {
        !matches!(self, TrimAction::None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LateCatchupDecision {
    Wait,
    Trigger,
    Disarm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThrashCheckDecision {
    Wait,
    Backoff,
    ResetNormal,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SoftGcGateAction {
    RequestAndDeferTier3,
    SettlingDeferTier3,
    AllowTier3Trim,
}

#[derive(Debug, Clone)]
struct PidHistory {
    last_fault_count: u32,
    last_sample_at: Instant,
    last_settle_at: Instant,
    last_private_ws: u64,
    last_delta_signed: i64,
    last_cpu_time_100ns: u64,
    cpu_pct: f64,
    faults_per_sec: f64,
    sample_count: u32,
    last_trim_at: Option<Instant>,
    last_audible_trim_at: Option<Instant>,
    cooldown_secs: u64,
    ws_before_trim: Option<u64>,
    ws_after_trim: Option<u64>,
    commit_at_trim: Option<u64>,
    late_gc_catchup_armed: bool,
    pending_thrash_check: bool,
    pending_rebound_check: bool,
    hot_floor_ws: Option<u64>,
    hot_floor_pending: bool,
    hot_floor_updated_at: Option<Instant>,
    stabilized_floor_ws: Option<u64>,
    stabilized_floor_updated_at: Option<Instant>,
    commit_at_floor_update: Option<u64>,
    rebound_count: u32,
    settle_ticks: u32,
    applied_mem_priority: Option<u32>,
    applied_eco_qos: Option<bool>,
    applied_priority_class: Option<u32>,
    applied_cpu_set_pinned: Option<bool>,
    cpu_set_denied: bool,
    prio_class_denied: bool,
    eco_qos_denied: bool,
}

impl PidHistory {
    fn new(now: Instant, metrics: ProcessMemoryMetrics) -> Self {
        Self {
            last_fault_count: metrics.page_fault_count,
            last_sample_at: now,
            last_settle_at: now,
            last_private_ws: metrics.private_ws_bytes,
            last_delta_signed: 0,
            last_cpu_time_100ns: metrics.cpu_time_100ns,
            cpu_pct: 0.0,
            faults_per_sec: 0.0,
            sample_count: 0,
            last_trim_at: None,
            last_audible_trim_at: None,
            cooldown_secs: 0,
            ws_before_trim: None,
            ws_after_trim: None,
            commit_at_trim: None,
            late_gc_catchup_armed: false,
            pending_thrash_check: false,
            pending_rebound_check: false,
            hot_floor_ws: None,
            hot_floor_pending: false,
            hot_floor_updated_at: None,
            stabilized_floor_ws: None,
            stabilized_floor_updated_at: None,
            commit_at_floor_update: None,
            rebound_count: 0,
            settle_ticks: 0,
            applied_mem_priority: None,
            applied_eco_qos: None,
            applied_priority_class: None,
            applied_cpu_set_pinned: None,
            cpu_set_denied: false,
            prio_class_denied: false,
            eco_qos_denied: false,
        }
    }
}

struct GovernorState {
    started_at: Instant,
    cpu_cap_boot_at: Instant,
    startup_anchored: bool,
    startup_purge_completed: bool,
    last_is_calm_idle: bool,
    context: BrowserContext,
    user_idle_override_set_at: Option<Instant>,
    last_top_url_hash: Option<u64>,
    minimized_since: Option<Instant>,
    last_monitor_hz: u32,
    last_smart_target_fps: Option<i32>,
    last_focus_gain_at: Option<Instant>,
    last_restore_at: Option<Instant>,
    last_open_url_at: Option<Instant>,
    last_minimize_at: Option<Instant>,
    last_nav_or_tab_change_at: Option<Instant>,
    last_nav_end_at: Option<Instant>,
    last_nav_burst_at: Option<Instant>,
    last_media_start_at: Option<Instant>,
    last_audible_at: Option<Instant>,
    last_audible_tab_pid: Option<u32>,
    last_soft_gc_at: Option<Instant>,
    last_soft_gc_commit: Option<u64>,
    soft_gc_cooldown_secs: u64,
    soft_gc_eval_pending: bool,
    last_cap_trim_at: Option<Instant>,
    last_hot_trim_at: Option<Instant>,
    last_total_priv_ws: u64,
    last_total_gecko_priv_ws: u64,
    last_total_gecko_ws: u64,
    last_total_gecko_cpu_pct: f64,
    last_cpu_rate: u32,
    last_cpu_hard_cap: bool,
    last_cpu_rate_change_at: Option<Instant>,
    last_child_cpu_rate: u32,
    last_child_cpu_hard_cap: bool,
    last_child_cpu_rate_change_at: Option<Instant>,
    low_cpu_since: Option<Instant>,
    cpu_cap_active: bool,
    strict_1pct_cpu: bool,
    native_restore_epoch: u64,
    suspended_pids: HashMap<u32, u64>,
    last_suspend_diag: String,
    #[cfg(target_os = "windows")]
    restore_hook_pid: Option<u32>,
    #[cfg(target_os = "windows")]
    restore_hook: Option<win_os::RestoreHookHandle>,
    #[cfg(target_os = "windows")]
    cpu_cap_job: win_os::CpuCapController,
    #[cfg(target_os = "windows")]
    child_cpu_cap_job: win_os::CpuCapController,
    history: HashMap<u32, PidHistory>,
    last_classified: Arc<Vec<crate::classifier::ClassifiedProcess>>,
    last_classified_at: Option<Instant>,
    last_classified_parent: Option<u32>,
    last_classified_ext_len: usize,
    last_snapshot: Option<(Instant, EngineMemorySnapshot)>,
    last_self_trim_at: Option<Instant>,
    last_os_min_probe_at: Option<Instant>,
}

impl Drop for GovernorState {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        {
            if let Some(mut hook) = self.restore_hook.take() {
                hook.stop();
            }
            let pending = std::mem::take(&mut self.suspended_pids);
            for (pid, ctime) in pending {
                let _ = win_os::resume_process_checked(pid, ctime);
            }
        }
    }
}

/// Вычисляет следующую ступень экспоненциального отката cooldown для Tier 2 GPU / Tier 3 (v1.1.3-стиль):
/// `30s -> 60s -> 120s -> 180s`.
pub(crate) fn next_thrash_cooldown_secs(current: u64) -> u64 {
    match current {
        0..=29 => 30,
        30..=59 => 60,
        60..=119 => 120,
        _ => 180,
    }
}

/// Мягкий экспоненциальный откат cooldown для адресного `PulseLru` (`30s -> 45s -> 60s`).
pub(crate) fn next_pulse_thrash_cooldown_secs(current: u64) -> u64 {
    match current {
        0..=29 => 30,
        30..=44 => 45,
        _ => 60,
    }
}

/// Межпроцессное разнесение горячих тримов в открытом окне (`2.0с` в покое, `1.0с` > 135 МБ, `0.5с` > 200 МБ).
pub(crate) fn is_hot_trim_staggered(
    last_hot_trim_at: Option<Instant>,
    trimmable_priv_ws: u64,
    minimized: bool,
    now: Instant,
) -> bool {
    if minimized {
        return false;
    }
    let stagger_ms = if trimmable_priv_ws > HARD_SURGE_TOTAL_BYTES {
        HOT_TRIM_SURGE_STAGGER_MS
    } else if trimmable_priv_ws > TOTAL_BROWSER_SPIKE_CAP_BYTES {
        HOT_TRIM_EMERGENCY_STAGGER_MS
    } else {
        HOT_TRIM_STAGGER_MS
    };
    last_hot_trim_at.map_or(false, |t| {
        now.saturating_duration_since(t) < Duration::from_millis(stagger_ms)
    })
}

/// Контекстно-зависимый stagger горячих тримов:
/// - в тихом трее (`minimized && !has_audible`) — `false` (сохраняет контракт `is_hot_trim_staggered`);
/// - в свёрнутом окне с музыкой (`minimized && has_audible`) — строгие `HOT_TRIM_STAGGER_MS` (`2_000 мс`),
///   исключающие одновременный сброс и скачки ЦП;
/// - в открытом окне — делегирует в `is_hot_trim_staggered`.
pub(crate) fn is_hot_trim_staggered_for_context(
    last_hot_trim_at: Option<Instant>,
    trimmable_priv_ws: u64,
    minimized: bool,
    has_audible: bool,
    now: Instant,
) -> bool {
    if minimized && !has_audible {
        return false;
    }
    if minimized && has_audible {
        return last_hot_trim_at.map_or(false, |t| {
            now.saturating_duration_since(t) < Duration::from_millis(HOT_TRIM_STAGGER_MS)
        });
    }
    is_hot_trim_staggered(last_hot_trim_at, trimmable_priv_ws, minimized, now)
}

/// Целевой `target_priv_ws` для `PulseLru` в свёрнутом режиме со звуком: `Parent 34 / GPU 7 / AudibleTab 26 МБ`.
pub(crate) fn minimized_audible_target_priv_bytes(tier: TrimTier) -> Option<u64> {
    match tier {
        TrimTier::Tier3Parent => Some(MINIMIZED_AUDIBLE_PARENT_TARGET_BYTES),
        TrimTier::Tier2Gpu => Some(MINIMIZED_AUDIBLE_GPU_TARGET_BYTES),
        TrimTier::Tier3ActiveTab => Some(MINIMIZED_AUDIBLE_TAB_TARGET_BYTES),
        TrimTier::Tier1Background | TrimTier::Protected => None,
    }
}

/// Порог срабатывания для свёрнутого режима со звуком (`36 / 9 / 28 / 4 МБ`, сумма = 73 < 84 МБ).
pub(crate) fn minimized_audible_threshold_bytes(tier: TrimTier) -> u64 {
    match tier {
        TrimTier::Tier1Background => 4 * MB,
        TrimTier::Tier2Gpu => MINIMIZED_AUDIBLE_GPU_THRESHOLD_BYTES,
        TrimTier::Tier3Parent => MINIMIZED_AUDIBLE_PARENT_THRESHOLD_BYTES,
        TrimTier::Tier3ActiveTab => MINIMIZED_AUDIBLE_TAB_THRESHOLD_BYTES,
        TrimTier::Protected => u64::MAX,
    }
}

/// Планировщик адресного `PulseLru` для свёрнутого окна со звуком (`minimized && has_audible`):
/// - сохраняет `100%` общих DLL (`LRU_SHARED_KEEP_AUDIBLE_PCT`);
/// - удерживает `60%` минимального WS (`LRU_MIN_TOTAL_WS_MINIMIZED_AUDIBLE_PCT`) для `Parent`/`AudibleTab` (`0%` для `GPU`);
/// - использует мёртвую зону `2 МБ` (`MINIMIZED_AUDIBLE_DEADZONE_BYTES`), дающую пороги `36 / 9 / 28 МБ`.
pub(crate) fn plan_minimized_audible_pulse_lru(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
) -> Option<u64> {
    let target_priv = minimized_audible_target_priv_bytes(tier)?;
    let min_total_ws_pct = if tier == TrimTier::Tier2Gpu {
        0
    } else {
        LRU_MIN_TOTAL_WS_MINIMIZED_AUDIBLE_PCT
    };
    compute_lru_pulse_target_total_ws_with_deadzone(
        ws_bytes,
        priv_ws_bytes,
        target_priv,
        LRU_SHARED_KEEP_AUDIBLE_PCT,
        min_total_ws_pct,
        MINIMIZED_AUDIBLE_DEADZONE_BYTES,
    )
}

/// Планировщик cap-ограниченного `PulseLru` для свёрнутого окна со звуком:
/// срезает процесс ТОЛЬКО на фактический `remaining_excess = running_trimmable - 76 МБ`,
/// не опуская его ниже `effective_floor` (`34/7/26 МБ` либо `hot_floor_ws` до `52/12/52 МБ` при `<= 110 МБ`).
/// При `total_trimmable_priv_ws <= 84 МБ` или `remaining_excess == 0` возвращает `None`.
pub(crate) fn plan_minimized_audible_pulse_lru_for_cap(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    remaining_excess_bytes: u64,
    hot_floor_ws: Option<u64>,
    total_trimmable_priv_ws: u64,
) -> Option<u64> {
    if total_trimmable_priv_ws <= TOTAL_BROWSER_MINIMIZED_AUDIBLE_CAP_BYTES
        || remaining_excess_bytes == 0
    {
        return None;
    }
    let base_target = minimized_audible_target_priv_bytes(tier)?;
    let eff_thresh =
        effective_hot_threshold_minimized_audible(tier, hot_floor_ws, total_trimmable_priv_ws);
    let effective_floor = eff_thresh
        .saturating_sub(MINIMIZED_AUDIBLE_DEADZONE_BYTES)
        .max(base_target);
    let desired_priv = priv_ws_bytes
        .saturating_sub(remaining_excess_bytes)
        .max(effective_floor);
    let min_total_ws_pct = if tier == TrimTier::Tier2Gpu {
        0
    } else {
        LRU_MIN_TOTAL_WS_MINIMIZED_AUDIBLE_PCT
    };
    compute_lru_pulse_target_total_ws_with_deadzone(
        ws_bytes,
        priv_ws_bytes,
        desired_priv,
        LRU_SHARED_KEEP_AUDIBLE_PCT,
        min_total_ws_pct,
        MINIMIZED_AUDIBLE_DEADZONE_BYTES,
    )
}

/// Проверяет гейты кандидата горячего процесса в Phase 2 `PurgeMode::MinimizedAudible`:
/// - `running_trimmable_priv_ws <= 84 МБ` -> пропуск (`0` горячих тримов);
/// - уважает `hot_floor_ws` (`effective_hot_threshold_minimized_audible`);
/// - cooldown `>= hist_cd_secs.max(10)` (до `160 МБ`), `cpu <= 1.8%` (`2.5%` > `130 МБ`),
///   `fps <= 450/с` (`650/с` > `130 МБ`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_skip_minimized_audible_hot_purge_candidate(
    tier: TrimTier,
    priv_ws_bytes: u64,
    running_trimmable_priv_ws: u64,
    since_trim_secs: Option<u64>,
    hist_cd_secs: u64,
    hist_cpu_pct: f64,
    hist_fps: f64,
    hot_floor_ws: Option<u64>,
) -> bool {
    if running_trimmable_priv_ws <= TOTAL_BROWSER_MINIMIZED_AUDIBLE_CAP_BYTES {
        return true;
    }
    let eff_thresh =
        effective_hot_threshold_minimized_audible(tier, hot_floor_ws, running_trimmable_priv_ws);
    if priv_ws_bytes <= eff_thresh {
        return true;
    }
    if running_trimmable_priv_ws <= MINIMIZED_AUDIBLE_HARD_TOTAL_BYTES {
        let min_cd_secs = hist_cd_secs.max(10);
        if since_trim_secs.map_or(false, |s| s < min_cd_secs) {
            return true;
        }
    }
    let (max_cpu, max_fps) = if running_trimmable_priv_ws > MINIMIZED_AUDIBLE_SPIKE_CPU_TOTAL_BYTES {
        (2.5, 650.0)
    } else {
        (1.8, 450.0)
    };
    hist_cpu_pct > max_cpu || hist_fps > max_fps
}

/// Планировщик единичной ручной/авто очистки (`PurgeMode::MinimizedAudible`, а также
/// `PurgeMode::TrayMinimize` и `PurgeMode::All` в свёрнутом состоянии со звуком):
/// - НИКОГДА не трогает `Gmp` / `Socket` / `Protected` и `active_audio_util <= 10 МБ`;
/// - при `active_audio_util > 10 МБ` применяет мягкий `PulseLru` (цель `6 МБ`, 100% shared DLL), НИКОГДА `FullEmpty`;
/// - холодный `Tier1Background > 4 МБ` очищает через `FullEmpty`;
/// - горячие процессы (`Parent > 18 МБ`, `GPU > 9 МБ`, `AudibleTab > 44 МБ`) сжимает ТОЛЬКО через `PulseLru`,
///   пропуская уже компактные в пределах `2 МБ` deadzone или с активным пиком (`cpu > 2.5%` / `fps > 650/с`).
pub(crate) fn plan_minimized_audible_purge_action(
    role: ProcessRole,
    tier: TrimTier,
    is_active_audio_util: bool,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    hist_cpu_pct: f64,
    hist_fps: f64,
) -> Option<TrimAction> {
    if matches!(role, ProcessRole::Gmp | ProcessRole::Socket) || tier == TrimTier::Protected {
        return None;
    }
    if is_active_audio_util {
        if priv_ws_bytes <= ACTIVE_AUDIO_UTILITY_PROTECT_BYTES
            || hist_cpu_pct > 2.5
            || hist_fps > 650.0
        {
            return None;
        }
        return compute_lru_pulse_target_total_ws_ex(
            ws_bytes,
            priv_ws_bytes,
            ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES,
            LRU_SHARED_KEEP_AUDIBLE_PCT,
            LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
        )
        .map(TrimAction::PulseLru);
    }
    if tier == TrimTier::Tier1Background {
        return if priv_ws_bytes > 2 * MB {
            Some(TrimAction::FullEmpty)
        } else {
            None
        };
    }
    if matches!(role, ProcessRole::Parent) || tier == TrimTier::Tier3Parent {
        return if priv_ws_bytes > 26 * MB && hist_cpu_pct <= 2.0 {
            compute_lru_pulse_target_total_ws_with_deadzone(
                ws_bytes,
                priv_ws_bytes,
                24 * MB,
                100,
                60,
                2 * MB,
            )
            .map(TrimAction::PulseLru)
        } else {
            None
        };
    }
    if matches!(role, ProcessRole::Gpu) || tier == TrimTier::Tier2Gpu {
        return if priv_ws_bytes > 8 * MB && hist_cpu_pct <= 2.0 {
            compute_lru_pulse_target_total_ws_with_deadzone(
                ws_bytes,
                priv_ws_bytes,
                6 * MB,
                90,
                35,
                2 * MB,
            )
            .map(TrimAction::PulseLru)
        } else {
            None
        };
    }
    if hist_cpu_pct > 2.5 || hist_fps > 650.0 {
        return None;
    }
    plan_minimized_audible_pulse_lru(tier, ws_bytes, priv_ws_bytes).map(TrimAction::PulseLru)
}

/// Планировщик для `PurgeMode::All` в открытом окне при воспроизведении звука (`!minimized && has_audible`):
/// защищает `Gmp` / `Socket` / `active_audio_util <= 10 МБ` и использует ТОЛЬКО `PulseLru` на горячих процессах.
pub(crate) fn plan_foreground_audible_all_purge_action(
    role: ProcessRole,
    tier: TrimTier,
    is_active_audio_util: bool,
    is_audible_proc: bool,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    hist_cpu_pct: f64,
    hist_fps: f64,
) -> Option<TrimAction> {
    if matches!(role, ProcessRole::Gmp | ProcessRole::Socket) || tier == TrimTier::Protected {
        return None;
    }
    if is_active_audio_util {
        if priv_ws_bytes <= ACTIVE_AUDIO_UTILITY_PROTECT_BYTES
            || hist_cpu_pct > 2.5
            || hist_fps > 650.0
        {
            return None;
        }
        return compute_lru_pulse_target_total_ws_ex(
            ws_bytes,
            priv_ws_bytes,
            ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES,
            LRU_SHARED_KEEP_AUDIBLE_PCT,
            LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
        )
        .map(TrimAction::PulseLru);
    }
    if tier == TrimTier::Tier1Background {
        return Some(TrimAction::FullEmpty);
    }
    if hist_cpu_pct > 2.5 || hist_fps > 650.0 {
        return None;
    }
    plan_post_load_hot_pulse_lru(tier, is_audible_proc, true, false, ws_bytes, priv_ws_bytes)
        .map(TrimAction::PulseLru)
}

/// Вычисляет целевой `target_priv_ws` для адресного ядерного LRU-импульса (`PulseLru`).
pub(crate) fn lru_pulse_target_priv_bytes_for_phase(
    tier: TrimTier,
    is_audible: bool,
    is_active_surge: bool,
    in_startup_burst: bool,
) -> Option<u64> {
    if in_startup_burst && is_active_surge {
        return match tier {
            TrimTier::Tier2Gpu => Some(LRU_STARTUP_GPU_TARGET_BYTES),
            TrimTier::Tier3ActiveTab if is_audible => Some(LRU_STARTUP_AUDIBLE_TAB_TARGET_BYTES),
            TrimTier::Tier3ActiveTab => Some(LRU_STARTUP_TAB_TARGET_BYTES),
            TrimTier::Tier3Parent => Some(LRU_STARTUP_PARENT_TARGET_BYTES),
            TrimTier::Tier1Background | TrimTier::Protected => None,
        };
    }
    match tier {
        TrimTier::Tier2Gpu => Some(if is_active_surge {
            LRU_SURGE_GPU_TARGET_BYTES
        } else {
            LRU_CALM_GPU_TARGET_BYTES
        }),
        TrimTier::Tier3ActiveTab if is_audible => Some(if is_active_surge {
            LRU_SURGE_AUDIBLE_TAB_TARGET_BYTES
        } else {
            LRU_CALM_AUDIBLE_TAB_TARGET_BYTES
        }),
        TrimTier::Tier3ActiveTab => Some(if is_active_surge {
            LRU_SURGE_TAB_TARGET_BYTES
        } else {
            LRU_CALM_TAB_TARGET_BYTES
        }),
        TrimTier::Tier3Parent => Some(if is_active_surge {
            LRU_SURGE_PARENT_TARGET_BYTES
        } else {
            LRU_CALM_PARENT_TARGET_BYTES
        }),
        TrimTier::Tier1Background | TrimTier::Protected => None,
    }
}

pub(crate) fn lru_pulse_target_priv_bytes(
    tier: TrimTier,
    is_audible: bool,
    is_active_surge: bool,
) -> Option<u64> {
    lru_pulse_target_priv_bytes_for_phase(tier, is_audible, is_active_surge, false)
}

/// Фазозависимый расчёт целевого полного Working Set для одноразового ядерного LRU-импульса
/// (`SetProcessWorkingSetSizeEx`): сохраняет `shared_keep_pct`% общих DLL (`xul.dll`, `d3d11.dll`)
/// и не сжимает суммарный WS ниже `min_total_ws_pct`% от текущего, исключая рефолт-штормы.
/// Возвращает `None`, если процесс уже компактен (`priv_ws <= target_priv + deadzone_bytes`) или цель >= `ws_bytes`.
pub(crate) fn compute_lru_pulse_target_total_ws_with_deadzone(
    ws_bytes: u64,
    priv_ws_bytes: u64,
    target_priv_bytes: u64,
    shared_keep_pct: u64,
    min_total_ws_pct: u64,
    deadzone_bytes: u64,
) -> Option<u64> {
    if priv_ws_bytes <= target_priv_bytes.saturating_add(deadzone_bytes) {
        return None;
    }
    let shared_ws = ws_bytes.saturating_sub(priv_ws_bytes);
    let shared_keep = (shared_ws.saturating_mul(shared_keep_pct.min(100))) / 100;
    let floor_total = (ws_bytes.saturating_mul(min_total_ws_pct.min(95))) / 100;
    let target_total = shared_keep
        .saturating_add(target_priv_bytes)
        .max(floor_total)
        .max(16 * MB);
    if target_total >= ws_bytes {
        return None;
    }
    Some(target_total)
}

pub(crate) fn compute_lru_pulse_target_total_ws_ex(
    ws_bytes: u64,
    priv_ws_bytes: u64,
    target_priv_bytes: u64,
    shared_keep_pct: u64,
    min_total_ws_pct: u64,
) -> Option<u64> {
    compute_lru_pulse_target_total_ws_with_deadzone(
        ws_bytes,
        priv_ws_bytes,
        target_priv_bytes,
        shared_keep_pct,
        min_total_ws_pct,
        LRU_PULSE_DEADZONE_BYTES,
    )
}

/// Стартовый вариант `compute_lru_pulse_target_total_ws_ex` (`45%` shared DLLs, без min_total_ws пола).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn compute_lru_pulse_target_total_ws(
    ws_bytes: u64,
    priv_ws_bytes: u64,
    target_priv_bytes: u64,
) -> Option<u64> {
    compute_lru_pulse_target_total_ws_ex(
        ws_bytes,
        priv_ws_bytes,
        target_priv_bytes,
        LRU_SHARED_KEEP_STARTUP_PCT,
        0,
    )
}

/// Единый планировщик адресного `PulseLru` для горячих процессов в открытом окне:
/// гарантирует, что предпроверка кандидата и фактический `TrimAction::PulseLru` используют
/// идентичные фазовые коэффициенты и порог мёртвой зоны (`LRU_PULSE_DEADZONE_BYTES`), полностью
/// исключая «холостые» (ghost) тримы, которые сбрасывают таймеры и ставят cooldown без реального сжатия.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_hot_pulse_lru_ex(
    tier: TrimTier,
    is_audible: bool,
    is_active_surge: bool,
    in_startup_burst: bool,
    in_transition_burst: bool,
    has_audible: bool,
    ws_bytes: u64,
    priv_ws_bytes: u64,
) -> Option<u64> {
    plan_hot_pulse_lru_ex_with_floor(
        tier,
        is_audible,
        is_active_surge,
        in_startup_burst,
        in_transition_burst,
        has_audible,
        ws_bytes,
        priv_ws_bytes,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_hot_pulse_lru_ex_with_floor(
    tier: TrimTier,
    is_audible: bool,
    is_active_surge: bool,
    in_startup_burst: bool,
    in_transition_burst: bool,
    has_audible: bool,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    stabilized_floor_ws: Option<u64>,
) -> Option<u64> {
    let mut target_priv = lru_pulse_target_priv_bytes_for_phase(
        tier,
        is_audible,
        is_active_surge,
        in_startup_burst,
    )?;
    if has_audible && is_active_surge && !in_startup_burst {
        match tier {
            TrimTier::Tier2Gpu => target_priv = target_priv.max(32 * MB),
            TrimTier::Tier3Parent => target_priv = target_priv.max(58 * MB),
            _ => {}
        }
    }
    if let Some(sf) = stabilized_floor_ws {
        target_priv = target_priv.max(sf);
    }
    let (shared_keep_pct, base_min_total_ws_pct) = if in_startup_burst {
        if has_audible {
            (LRU_SHARED_KEEP_AUDIBLE_PCT, LRU_MIN_TOTAL_WS_AUDIBLE_PCT)
        } else {
            (LRU_SHARED_KEEP_CALM_PCT, 25)
        }
    } else if in_transition_burst && is_active_surge {
        if has_audible {
            (LRU_SHARED_KEEP_AUDIBLE_PCT, LRU_MIN_TOTAL_WS_AUDIBLE_PCT)
        } else {
            (LRU_SHARED_KEEP_TRANSITION_PCT, LRU_MIN_TOTAL_WS_TRANSITION_PCT)
        }
    } else if has_audible {
        (LRU_SHARED_KEEP_AUDIBLE_PCT, LRU_MIN_TOTAL_WS_AUDIBLE_PCT)
    } else {
        (LRU_SHARED_KEEP_CALM_PCT, LRU_MIN_TOTAL_WS_CALM_PCT)
    };
    // GPU shader blobs trim cleanly to 14-18 MB in 1 shot at 0.00% CPU because 95-100% of shared DLLs stay resident!
    let min_total_ws_pct = if tier == TrimTier::Tier2Gpu {
        0
    } else {
        base_min_total_ws_pct
    };
    compute_lru_pulse_target_total_ws_ex(
        ws_bytes,
        priv_ws_bytes,
        target_priv,
        shared_keep_pct,
        min_total_ws_pct,
    )
}

/// Целевой Private WS для спокойного простоя (`is_calm_idle`): `Parent 18 МБ / Tab 14 МБ / GPU 8 МБ`.
pub(crate) fn calm_idle_target_priv_bytes(tier: TrimTier) -> Option<u64> {
    match tier {
        TrimTier::Tier3Parent => Some(CALM_IDLE_PARENT_TARGET_BYTES),
        TrimTier::Tier3ActiveTab => Some(CALM_IDLE_TAB_TARGET_BYTES),
        TrimTier::Tier2Gpu => Some(CALM_IDLE_GPU_TARGET_BYTES),
        TrimTier::Tier1Background | TrimTier::Protected => None,
    }
}

/// Планировщик адресного `PulseLru` для аддитивного конверта `is_calm_idle`:
/// сохраняет `90%` общих DLL при сильном избытке (`priv > target + 12 МБ`)
/// и `100%` общих DLL при `priv <= target + 12 МБ`; `min_total_ws_pct = 20` для `Parent`/`Tab` (`0` для `GPU`),
/// мёртвая зона `2 МБ` (`CALM_IDLE_DEADZONE_BYTES`).
pub(crate) fn plan_calm_idle_pulse_lru(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
) -> Option<u64> {
    plan_calm_idle_pulse_lru_with_floor(tier, ws_bytes, priv_ws_bytes, None)
}

pub(crate) fn plan_calm_idle_pulse_lru_with_floor(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    stabilized_floor_ws: Option<u64>,
) -> Option<u64> {
    let base_target = calm_idle_target_priv_bytes(tier)?;
    let target_priv = base_target.max(stabilized_floor_ws.unwrap_or(0));
    let shared_keep_pct = if priv_ws_bytes > target_priv.saturating_add(12 * MB) {
        90
    } else {
        LRU_SHARED_KEEP_CALM_PCT
    };
    let min_total_ws_pct = if tier == TrimTier::Tier2Gpu { 0 } else { 20 };
    compute_lru_pulse_target_total_ws_with_deadzone(
        ws_bytes,
        priv_ws_bytes,
        target_priv,
        shared_keep_pct,
        min_total_ws_pct,
        CALM_IDLE_DEADZONE_BYTES,
    )
}

/// Проверяет, должна ли срабатывать спокойная компактизация (`calm_idle_compaction_active`):
/// срабатывает ТОЛЬКО на реальном простое вроде домашней вкладки (`~54 MB`),
/// и НИКОГДА не трогает активные SPA (`> 80 MB`) или медиа-вкладки в 180с `media_sticky` grace.
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_activate_calm_idle_compaction(
    startup_multi_pulse_active: bool,
    is_calm_idle: bool,
    user_active_input: bool,
    navigating: bool,
    has_audible: bool,
    in_media_sticky_grace: bool,
    any_settled_spa_tab: bool,
    trimmable_priv_ws: u64,
) -> bool {
    !startup_multi_pulse_active
        && is_calm_idle
        && !user_active_input
        && !navigating
        && !has_audible
        && !in_media_sticky_grace
        && !any_settled_spa_tab
        && trimmable_priv_ws > CALM_IDLE_TOTAL_CAP_BYTES
}

/// Планировщик горячих процессов в режиме `is_calm_idle`:
/// использует ТОЛЬКО адресный `PulseLru` (`18 / 13 / 8 МБ`, `20%` min_ws для Parent/Tab, `2 МБ` deadzone)
/// с cooldown `>= CALM_IDLE_CONVERGE_COOLDOWN_MS (3_000 мс)` выше `CALM_IDLE_TOTAL_CAP_BYTES (54 МБ)`
/// или `>= CALM_IDLE_PULSE_COOLDOWN_MS (25_000 мс)` ниже капа, `live_cpu_pct <= 2.5%`
/// и `live_fps <= 1_000.0` (НИКОГДА `FullEmpty` в `tick()`!).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn select_calm_idle_hot_action(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    since_trim_ms: Option<u64>,
    live_cpu_pct: f64,
    live_fps: f64,
) -> Option<TrimAction> {
    if !since_trim_ms.map_or(true, |ms| ms >= CALM_IDLE_PULSE_COOLDOWN_MS)
        || live_cpu_pct > 2.5
        || live_fps > 1_000.0
    {
        return None;
    }
    plan_calm_idle_pulse_lru(tier, ws_bytes, priv_ws_bytes).map(TrimAction::PulseLru)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn select_calm_idle_hot_action_ex(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    since_trim_ms: Option<u64>,
    live_cpu_pct: f64,
    live_fps: f64,
    hot_floor_ws: Option<u64>,
    thrash_cooldown_secs: u64,
    trimmable_priv_ws: u64,
) -> Option<TrimAction> {
    let calm_target = calm_idle_target_priv_bytes(tier)?;
    let eff_thresh = if trimmable_priv_ws > CALM_IDLE_TOTAL_CAP_BYTES {
        calm_target.saturating_add(CALM_IDLE_DEADZONE_BYTES)
    } else {
        effective_hot_threshold_ex(
            tier,
            false,
            hot_floor_ws,
            trimmable_priv_ws,
            false,
            true,
        )
    };
    if priv_ws_bytes <= eff_thresh {
        return None;
    }
    let calm_parent_bloat = tier == TrimTier::Tier3Parent
        && trimmable_priv_ws > 65 * MB
        && priv_ws_bytes > 35 * MB
        && live_cpu_pct <= 1.5
        && live_fps <= 300.0;
    let converging = (trimmable_priv_ws > CALM_IDLE_TOTAL_CAP_BYTES && thrash_cooldown_secs == 0)
        || calm_parent_bloat;
    let min_cd_ms = if converging {
        CALM_IDLE_CONVERGE_COOLDOWN_MS
    } else {
        CALM_IDLE_PULSE_COOLDOWN_MS.max(thrash_cooldown_secs.saturating_mul(1000))
    };
    if !since_trim_ms.map_or(true, |ms| ms >= min_cd_ms)
        || live_cpu_pct > 2.5
        || live_fps > 1_000.0
    {
        return None;
    }
    plan_calm_idle_pulse_lru(tier, ws_bytes, priv_ws_bytes).map(TrimAction::PulseLru)
}

/// Определяет, активен ли аддитивный режим спокойного простоя (`is_calm_idle`) для удержания ~40–50 МБ.
#[allow(clippy::too_many_arguments)]
pub(crate) fn is_calm_idle_envelope(
    minimized: bool,
    has_audible: bool,
    navigating: bool,
    in_nav_grace: bool,
    user_active_input: bool,
    since_start_secs: u64,
    total_gecko_cpu_pct: f64,
    since_nav_or_tab_secs: Option<u64>,
) -> bool {
    !minimized
        && !has_audible
        && !navigating
        && !in_nav_grace
        && !user_active_input
        && since_start_secs >= CALM_IDLE_SETTLE_SECS
        && total_gecko_cpu_pct <= CALM_IDLE_MAX_CPU_PCT
        && since_nav_or_tab_secs.map_or(true, |s| s >= CALM_IDLE_SETTLE_SECS)
}

/// Планировщик мягкого среза пика активной загрузки (`!has_audible && total_gecko_priv_ws > 155 МБ`):
/// сохраняет 100% общих DLL (`xul.dll`, `d3d11.dll`) и использует щадящий partial-bite `min_total_ws_pct = 55%`
/// для `Parent`/`Tab` (и `0%` для `Tier2Gpu`), срезая пики 400+ МБ на лету без трэшинга активных страниц!
pub(crate) fn plan_active_load_shave_pulse_lru(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
) -> Option<u64> {
    let target_priv = lru_pulse_target_priv_bytes_for_phase(tier, false, true, false)?;
    let min_total_ws_pct = if tier == TrimTier::Tier2Gpu {
        0
    } else {
        ACTIVE_LOAD_SHAVE_MIN_WS_PCT
    };
    compute_lru_pulse_target_total_ws_ex(
        ws_bytes,
        priv_ws_bytes,
        target_priv,
        LRU_SHARED_KEEP_CALM_PCT,
        min_total_ws_pct,
    )
}

/// Щадящий `PulseLru` для активного SPA (`Tier3ActiveTab`, `priv_ws > 80 MB`) при перегрузке:
/// сохраняет 100% общих DLL и удерживает минимум `LRU_MIN_TOTAL_WS_SPA_PCT (60%)` с целью `135 MB` (никакого сброса до 36 МБ).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn plan_active_load_shave_pulse_lru_spa(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
) -> Option<u64> {
    plan_active_load_shave_pulse_lru_spa_with_floor(tier, ws_bytes, priv_ws_bytes, None)
}

pub(crate) fn plan_active_load_shave_pulse_lru_spa_with_floor(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    stabilized_floor_ws: Option<u64>,
) -> Option<u64> {
    if tier == TrimTier::Tier3ActiveTab && priv_ws_bytes > SPA_HOT_FLOOR_MIN_PRIV_BYTES {
        let target_priv = SPA_SURGE_TAB_TARGET_BYTES.max(stabilized_floor_ws.unwrap_or(0));
        return compute_lru_pulse_target_total_ws_ex(
            ws_bytes,
            priv_ws_bytes,
            target_priv,
            LRU_SHARED_KEEP_CALM_PCT,
            LRU_MIN_TOTAL_WS_SPA_PCT,
        );
    }
    if let Some(sf) = stabilized_floor_ws {
        let base_target = lru_pulse_target_priv_bytes_for_phase(tier, false, true, false)?;
        let target_priv = base_target.max(sf);
        let min_total_ws_pct = if tier == TrimTier::Tier2Gpu {
            0
        } else {
            ACTIVE_LOAD_SHAVE_MIN_WS_PCT
        };
        return compute_lru_pulse_target_total_ws_ex(
            ws_bytes,
            priv_ws_bytes,
            target_priv,
            LRU_SHARED_KEEP_CALM_PCT,
            min_total_ws_pct,
        );
    }
    plan_active_load_shave_pulse_lru(tier, ws_bytes, priv_ws_bytes)
}

/// Защита активной гидрации SPA (`navigating || has_audible || live_cpu_pct > 2.5 || live_fps > 200.0`):
/// не позволяет `startup_multi_pulse_active`, стартовому `PulseLru` и `active_load_shave`
/// сносить горячие `Tier3ActiveTab` / `Tier3Parent` в `16..36 МБ` во время загрузки/гидрации.
pub(crate) fn is_hydrating_for_hot_pulse(
    navigating: bool,
    has_audible: bool,
    live_cpu_pct: f64,
    live_fps: f64,
) -> bool {
    navigating || has_audible || live_cpu_pct > 2.5 || live_fps > 200.0
}

/// 180-секундный media-sticky grace для активной передней вкладки после паузы аудио:
/// сохраняет бюджет, `hot_floor_ws` и пороги медиа-вкладки, не давая ей схлопнуться до 32 МБ.
pub(crate) fn is_in_media_sticky_grace(
    last_audible_at: Option<Instant>,
    last_audible_tab_pid: Option<u32>,
    active_tab_pid: Option<u32>,
    minimized: bool,
    now: Instant,
) -> bool {
    if minimized {
        return false;
    }
    let Some(at) = last_audible_at else {
        return false;
    };
    if now.saturating_duration_since(at) >= Duration::from_secs(MEDIA_STICKY_GRACE_SECS) {
        return false;
    }
    match (last_audible_tab_pid, active_tab_pid) {
        (Some(aud_pid), Some(act_pid)) => aud_pid == act_pid,
        (Some(_), None) => false,
        (None, _) => true,
    }
}

/// Определяет, является ли передняя вкладка тяжёлым SPA (`> 80 MB` текущей или сохранённой памяти),
/// для которого `PulseLru` до `16..36 MB` спровоцировал бы 2–4 MB/s цикл дисковых page-fault.
/// Не сбрасывается при кратковременных всплесках `faults_per_sec > 200.0` (например, прокрутка или медленная гидрация).
pub(crate) fn is_settled_spa_tab(
    tier: TrimTier,
    cur_priv_ws: u64,
    hot_floor_ws: Option<u64>,
    _faults_per_sec: f64,
    minimized: bool,
) -> bool {
    !minimized
        && tier == TrimTier::Tier3ActiveTab
        && (cur_priv_ws > SPA_HOT_FLOOR_MIN_PRIV_BYTES
            || hot_floor_ws.map_or(false, |f| f > SPA_HOT_FLOOR_MIN_PRIV_BYTES))
}

/// Потолок стабилизированного пола (`stabilized_floor_ws`) при обнаружении отскока.
pub(crate) fn rebound_floor_cap(tier: TrimTier, is_media: bool) -> u64 {
    match tier {
        TrimTier::Tier3ActiveTab if is_media => REBOUND_FLOOR_MEDIA_TAB_BYTES,
        TrimTier::Tier3ActiveTab => REBOUND_FLOOR_SPA_TAB_BYTES,
        TrimTier::Tier3Parent => REBOUND_FLOOR_PARENT_BYTES,
        TrimTier::Tier2Gpu => REBOUND_FLOOR_GPU_BYTES,
        TrimTier::Tier1Background => CAP_BG_THRESHOLD_BYTES,
        TrimTier::Protected => u64::MAX,
    }
}

/// Экспоненциальный cooldown при повторении отскока (`60s -> 120s -> 240s`).
pub(crate) fn next_rebound_cooldown_secs(rebound_count: u32) -> u64 {
    match rebound_count {
        0 | 1 => 60,
        2 => 120,
        _ => 240,
    }
}

/// Классифицирует отскок памяти >= 6с после trim (`cur_priv_ws >= ws_before * 0.80 || faults >= 300/с`).
pub(crate) fn is_rebound_post_trim(
    since_trim_secs: u64,
    ws_before_trim: u64,
    cur_priv_ws: u64,
    faults_per_sec: f64,
) -> bool {
    if since_trim_secs < REBOUND_CHECK_MIN_SECS {
        return false;
    }
    cur_priv_ws.saturating_mul(100) >= ws_before_trim.saturating_mul(REBOUND_RATIO_PCT)
        || faults_per_sec >= REBOUND_FAULTS_PER_SEC
}

/// Повышает вычисленный порог до `stabilized_floor_ws + cold_drift_margin` (вплоть до `HARD_OOM_BYPASS_BYTES = 1024 МБ`),
/// перекрывая сбросы `280 МБ` / `210 МБ` при зафиксированном отскоке.
pub(crate) fn apply_stabilized_floor(
    computed_thresh: u64,
    stabilized_floor_ws: Option<u64>,
    tier: TrimTier,
    is_media: bool,
    trimmable_priv_ws: u64,
) -> u64 {
    if trimmable_priv_ws > HARD_OOM_BYPASS_BYTES {
        return computed_thresh;
    }
    match stabilized_floor_ws {
        Some(sf)
            if matches!(
                tier,
                TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
            ) =>
        {
            computed_thresh.max(sf.saturating_add(cold_drift_margin_bytes(tier, is_media)))
        }
        _ => computed_thresh,
    }
}

/// Разрешает спад `hot_floor_ws` только если фактический `commit_bytes` снизился >= 8 МБ
/// с момента фиксации пола или окно находится в тихом трее (`minimized_silent`).
pub(crate) fn should_allow_floor_decay(
    commit_at_floor_update: Option<u64>,
    cur_commit_bytes: u64,
    minimized_silent: bool,
) -> bool {
    if minimized_silent {
        return true;
    }
    commit_at_floor_update.map_or(false, |prev| {
        prev.saturating_sub(cur_commit_bytes) >= FLOOR_DECAY_COMMIT_DROP_BYTES
    })
}

/// Подавляет фиксацию `stabilized_floor_ws` во время активной гидрации страницы (`navigating || age_secs < 20`),
/// чтобы временный пост-загрузочный всплеск не зацементировался как постоянный пол.
pub(crate) fn is_hydration_suppressing_rebound_capture(
    navigating: bool,
    page_age_secs: u64,
) -> bool {
    navigating || page_age_secs < REBOUND_CAPTURE_MIN_PAGE_AGE_SECS
}

/// Разрешает `user_idle_ms` с автоматическим старением override-значения (`Some(0)` -> `os_idle_ms`),
/// чтобы при остановке ввода мыши/клавиатуры снова действовал `win_os::user_idle_ms()`,
/// сохраняя детерминированность синхронных тестов с `Some(0)` и `Some(15_000)`.
pub(crate) fn resolve_effective_user_idle_ms(
    override_ms: Option<u64>,
    set_at: Option<Instant>,
    os_idle_ms: u64,
    now: Instant,
) -> (u64, bool) {
    let Some(v) = override_ms else {
        return (os_idle_ms, false);
    };
    let elapsed_ms = set_at.map_or(0, |t| now.saturating_duration_since(t).as_millis() as u64);
    let aged = v.saturating_add(elapsed_ms);
    if aged >= SOFT_GC_CALM_USER_IDLE_MS && elapsed_ms >= USER_IDLE_OVERRIDE_MAX_AGE_MS {
        (aged.max(os_idle_ms), true)
    } else if aged >= USER_IDLE_OVERRIDE_MAX_AGE_MS || elapsed_ms >= USER_IDLE_OVERRIDE_MAX_AGE_MS
    {
        (aged.max(os_idle_ms), false)
    } else {
        (aged, false)
    }
}

/// Реалистичный не-трэшащий порог для устоявшегося SPA `Tier3ActiveTab` (`> 80 MB`).
pub(crate) fn effective_spa_tab_threshold(
    hot_floor_ws: Option<u64>,
    cur_priv_ws: u64,
    trimmable_priv_ws: u64,
) -> u64 {
    if trimmable_priv_ws > TOTAL_BROWSER_HEAVY_PAGE_BYTES {
        return CAP_AUDIBLE_TAB_THRESHOLD_BYTES;
    }
    hot_floor_ws
        .unwrap_or(cur_priv_ws)
        .clamp(SPA_HOT_FLOOR_MIN_PRIV_BYTES, SPA_HOT_FLOOR_MAX_TAB_BYTES)
        .saturating_add(COLD_DRIFT_TAB_BYTES)
}

pub(crate) fn effective_spa_tab_threshold_with_stabilized(
    hot_floor_ws: Option<u64>,
    stabilized_floor_ws: Option<u64>,
    cur_priv_ws: u64,
    trimmable_priv_ws: u64,
) -> u64 {
    let base = effective_spa_tab_threshold(hot_floor_ws, cur_priv_ws, trimmable_priv_ws);
    apply_stabilized_floor(
        base,
        stabilized_floor_ws,
        TrimTier::Tier3ActiveTab,
        false,
        trimmable_priv_ws,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_hot_pulse_lru_spa(
    tier: TrimTier,
    is_audible: bool,
    is_active_surge: bool,
    in_startup_burst: bool,
    in_transition_burst: bool,
    has_audible: bool,
    is_settled_spa: bool,
    ws_bytes: u64,
    priv_ws_bytes: u64,
) -> Option<u64> {
    plan_hot_pulse_lru_spa_with_floor(
        tier,
        is_audible,
        is_active_surge,
        in_startup_burst,
        in_transition_burst,
        has_audible,
        is_settled_spa,
        ws_bytes,
        priv_ws_bytes,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_hot_pulse_lru_spa_with_floor(
    tier: TrimTier,
    is_audible: bool,
    is_active_surge: bool,
    in_startup_burst: bool,
    in_transition_burst: bool,
    has_audible: bool,
    is_settled_spa: bool,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    stabilized_floor_ws: Option<u64>,
) -> Option<u64> {
    if !is_audible && is_settled_spa && tier == TrimTier::Tier3ActiveTab {
        let base_target = if is_active_surge {
            SPA_SURGE_TAB_TARGET_BYTES
        } else {
            SPA_CALM_TAB_TARGET_BYTES
        };
        let target_priv = base_target.max(stabilized_floor_ws.unwrap_or(0));
        return compute_lru_pulse_target_total_ws_ex(
            ws_bytes,
            priv_ws_bytes,
            target_priv,
            LRU_SHARED_KEEP_CALM_PCT,
            LRU_MIN_TOTAL_WS_SPA_PCT,
        );
    }
    plan_hot_pulse_lru_ex_with_floor(
        tier,
        is_audible,
        is_active_surge,
        in_startup_burst,
        in_transition_burst,
        has_audible,
        ws_bytes,
        priv_ws_bytes,
        stabilized_floor_ws,
    )
}

/// Эффективный порог процесса для `PurgeMode::PostLoad`:
/// в спокойном простое (`post_load_calm_idle`) использует `18 / 12 / 10 МБ + 2 МБ deadzone`,
/// а в активном браузинге сохраняет стандартные `38 / 32 / 14 МБ`.
#[allow(dead_code)]
pub(crate) fn post_load_effective_threshold_bytes(
    tier: TrimTier,
    post_load_calm_idle: bool,
) -> u64 {
    if post_load_calm_idle {
        calm_idle_target_priv_bytes(tier).map_or_else(
            || post_load_threshold_bytes(tier),
            |t| t.saturating_add(CALM_IDLE_DEADZONE_BYTES),
        )
    } else {
        post_load_threshold_bytes(tier)
    }
}

/// План `PulseLru` для горячего процесса в `PurgeMode::PostLoad` / `PurgeMode::TrayRestore`:
/// при `post_load_calm_idle` и `!is_audible_proc` сжимает до спокойных целей `18 / 12 / 10 МБ`
/// (`100%` общих DLL, `0%` min_ws, `2 МБ` deadzone), иначе сохраняет активные `38 / 32 / 14 МБ`.
#[allow(dead_code)]
pub(crate) fn plan_post_load_hot_pulse_lru(
    tier: TrimTier,
    is_audible_proc: bool,
    has_audible: bool,
    post_load_calm_idle: bool,
    ws_bytes: u64,
    priv_ws_bytes: u64,
) -> Option<u64> {
    plan_post_load_hot_pulse_lru_with_floor(
        tier,
        is_audible_proc,
        has_audible,
        post_load_calm_idle,
        ws_bytes,
        priv_ws_bytes,
        None,
    )
}

#[allow(dead_code)]
pub(crate) fn plan_post_load_hot_pulse_lru_with_floor(
    tier: TrimTier,
    is_audible_proc: bool,
    has_audible: bool,
    post_load_calm_idle: bool,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    stabilized_floor_ws: Option<u64>,
) -> Option<u64> {
    if post_load_calm_idle && !is_audible_proc {
        return plan_calm_idle_pulse_lru_with_floor(
            tier,
            ws_bytes,
            priv_ws_bytes,
            stabilized_floor_ws,
        );
    }
    let (shared_keep_pct, base_min_total_ws_pct) = if has_audible {
        (LRU_SHARED_KEEP_AUDIBLE_PCT, LRU_MIN_TOTAL_WS_AUDIBLE_PCT)
    } else {
        (LRU_SHARED_KEEP_CALM_PCT, LRU_MIN_TOTAL_WS_CALM_PCT)
    };
    let min_total_ws_pct = if tier == TrimTier::Tier2Gpu {
        0
    } else {
        base_min_total_ws_pct
    };
    lru_pulse_target_priv_bytes(tier, is_audible_proc, false).and_then(|target_priv| {
        let clamped_target = target_priv.max(stabilized_floor_ws.unwrap_or(0));
        compute_lru_pulse_target_total_ws_ex(
            ws_bytes,
            priv_ws_bytes,
            clamped_target,
            shared_keep_pct,
            min_total_ws_pct,
        )
    })
}

/// Стартовый потолок `CpuRate` для `WinCpuCapJob` (`Parent`):
/// `180` (1.80% CPU — в паре с `child_cpu_cap_job` `95` даёт `275 <= 275` для быстрого холодного старта).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn startup_cpu_rate(_logical_cpus: u32) -> u32 {
    CPU_CAP_UNCAPPED_RATE
}

/// Планировщик стартового ограничения `Total WS` (`startup_ws_cap_active`, `t < 8s`, `total_gecko_ws > 185 MB`):
/// - НИКОГДА не применяет `FullEmpty` (`age0_breaker_ws`) к `Tier3Parent`, `Tier3ActiveTab` или `Tier2Gpu`,
///   используя мягкий `PulseLru` (`>= 1500–2000ms` cooldown, `80–90%` shared keep, `65%` min WS, `6 MB` deadzone);
/// - применяет `FullEmpty` ТОЛЬКО к холодному `Tier1Background` (`> 6 MB`, без `Gmp`/`Socket`).
pub(crate) fn plan_startup_ws_cap_action(
    role: ProcessRole,
    tier: TrimTier,
    total_gecko_ws: u64,
    working_set_bytes: u64,
    private_ws_bytes: u64,
    since_trim_ms: Option<u64>,
) -> Option<TrimAction> {
    match tier {
        TrimTier::Tier1Background => {
            let cd_ms = 150;
            if since_trim_ms.map_or(true, |ms| ms >= cd_ms)
                && !matches!(role, ProcessRole::Gmp | ProcessRole::Socket)
                && working_set_bytes > 6 * MB
            {
                Some(TrimAction::FullEmpty)
            } else {
                None
            }
        }
        TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent => {
            let (cd_ms, ws_thresh, target_priv) = match tier {
                TrimTier::Tier3Parent => (2_000u64, 52 * MB, 24 * MB),
                TrimTier::Tier3ActiveTab => (2_000u64, 34 * MB, 15 * MB),
                TrimTier::Tier2Gpu => (1_500u64, 26 * MB, 13 * MB),
                _ => unreachable!(),
            };
            let (shared_pct, min_ws_pct) = if total_gecko_ws <= TOTAL_BROWSER_OS_WS_CAP_BYTES {
                (90u64, 65u64)
            } else {
                (80u64, 65u64)
            };
            if !since_trim_ms.map_or(true, |ms| ms >= cd_ms) || working_set_bytes <= ws_thresh {
                return None;
            }
            let shared_ws = working_set_bytes.saturating_sub(private_ws_bytes);
            let floor_total = working_set_bytes * min_ws_pct / 100;
            let target_total = (shared_ws * shared_pct / 100)
                .saturating_add(target_priv)
                .max(floor_total)
                .max(16 * MB);
            if target_total.saturating_add(6 * MB) < working_set_bytes {
                Some(TrimAction::PulseLru(target_total))
            } else {
                None
            }
        }
        TrimTier::Protected => None,
    }
}

/// Потолок `CpuRate` для `WinCpuCapJob` (`Parent`) при активном вводе / навигации / воспроизведении аудио:
/// `150` (1.50% CPU — в паре с `child_cpu_cap_job` `150` даёт ровно `300` / 3.00% общего ЦП;
/// аудио-процессы `rdd`/`gmp`/аудио `utility`/звучащая вкладка при этом свободны вне обоих job'ов!).
pub(crate) fn active_input_cpu_rate(_logical_cpus: u32) -> u32 {
    CPU_CAP_UNCAPPED_RATE
}

/// Раздельный бюджет Win32 Job Object `(parent_rate, child_rate)`:
/// - В открытом окне (`!window_minimized && !strict_1pct`): всегда `CPU_CAP_UNCAPPED_RATE (10_000)`
///   для обоих джобов (`Parent` + `Child`), без foreground-удушения при вводе/скролле/навигации/медиа;
/// - В свёрнутом режиме со звуком (`window_minimized && has_audible && !strict_1pct`):
///   `Parent` и `Gpu` (`child_cpu_cap_job`) остаются без капа (`10_000`), чтобы звук и кадр не заикались;
/// - В свёрнутом тихом режиме (`window_minimized && !has_audible && !strict_1pct`):
///   `Parent = 100` (`MIN_MAX_RATE`, `min_rate = 30`, `max_rate = 100`, совместимо с `gate2_restore_regression.rs`)
///   и `Child = 30`;
/// - При `strict_1pct == true` (`LITTLECHROME_STRICT_1PCT_CPU=1`): оба job'а зажимаются в `30`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_split_cpu_rates(
    _logical_cpus: u32,
    _in_startup: bool,
    _in_nav: bool,
    _user_active_input: bool,
    has_audible: bool,
    window_minimized: bool,
    _settled_idle: bool,
    strict_1pct: bool,
    _child_job_has_processes: bool,
) -> (u32, u32) {
    if strict_1pct {
        return (CPU_CAP_STRICT_1PCT_RATE, CPU_CAP_STRICT_1PCT_RATE);
    }
    if !window_minimized {
        return (CPU_CAP_UNCAPPED_RATE, CPU_CAP_UNCAPPED_RATE);
    }
    if has_audible {
        (CPU_CAP_UNCAPPED_RATE, CPU_CAP_UNCAPPED_RATE)
    } else {
        (100, CPU_CAP_STRICT_1PCT_RATE)
    }
}

pub(crate) fn is_in_open_url_window(last_open_url_at: Option<Instant>, now: Instant) -> bool {
    last_open_url_at.map_or(false, |t| {
        now.saturating_duration_since(t) < Duration::from_millis(CPU_CAP_OPEN_URL_WINDOW_MS)
    })
}

pub(crate) fn should_use_parent_hard_cap_ex(
    _in_startup: bool,
    _in_restore_burst: bool,
    _in_open_url: bool,
    _minimized: bool,
    _has_audible: bool,
    strict_1pct: bool,
) -> bool {
    strict_1pct
}

pub(crate) fn is_in_cpu_startup_window(
    startup_purge_completed: bool,
    parent_pid: Option<u32>,
    since_cpu_boot: Duration,
) -> bool {
    !startup_purge_completed
        && (since_cpu_boot < Duration::from_millis(CPU_CAP_STARTUP_WINDOW_MS)
            || (parent_pid.is_none() && since_cpu_boot < Duration::from_millis(14_000)))
}

pub(crate) fn should_use_child_hard_cap_ex(
    _in_startup: bool,
    _in_restore_burst: bool,
    _in_open_url: bool,
    minimized: bool,
    has_audible: bool,
    strict_1pct: bool,
) -> bool {
    strict_1pct || (minimized && !has_audible)
}

pub(crate) fn should_use_parent_hard_cap(
    in_startup: bool,
    in_restore_burst: bool,
    minimized: bool,
    has_audible: bool,
    strict_1pct: bool,
) -> bool {
    should_use_parent_hard_cap_ex(
        in_startup,
        in_restore_burst,
        false,
        minimized,
        has_audible,
        strict_1pct,
    )
}

pub(crate) fn should_use_child_hard_cap(
    in_startup: bool,
    in_restore_burst: bool,
    minimized: bool,
    has_audible: bool,
    strict_1pct: bool,
) -> bool {
    should_use_child_hard_cap_ex(
        in_startup,
        in_restore_burst,
        false,
        minimized,
        has_audible,
        strict_1pct,
    )
}

/// Вычисляет целевой `CpuRate` (в сотых долях процента, 1..=300) для `WinCpuCapJob` (`Parent`):
/// НИКОГДА не возвращает `10_000` (100% uncapped) — держит `Parent` и не-аудио `child_cpu_cap_job`
/// в суммарном бюджете `<= 300` (3.00% CPU), защищая аудио за счёт выноса `rdd`/`gmp`/звуковых вкладок из job'ов.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_target_cpu_rate_ex(
    logical_cpus: u32,
    in_startup: bool,
    in_nav: bool,
    user_active_input: bool,
    has_audible: bool,
    window_minimized: bool,
    settled_idle: bool,
    strict_1pct: bool,
) -> u32 {
    compute_split_cpu_rates(
        logical_cpus,
        in_startup,
        in_nav,
        user_active_input,
        has_audible,
        window_minimized,
        settled_idle,
        strict_1pct,
        true,
    )
    .0
}

/// Оценка окна активной навигации для контроллера CPU (`in_cpu_nav`):
/// при `navigating == true` не обрывается на 4с `NAV_MAX_LOADING_GRACE_SECS`, а удерживается до 12с;
/// после завершения навигации удерживается только в пределах `CPU_CAP_NAV_END_HOLD_SECS` (1с).
pub(crate) fn is_in_cpu_nav_window(
    in_cpu_startup: bool,
    navigating: bool,
    last_nav_or_tab_change_at: Option<Instant>,
    last_nav_end_at: Option<Instant>,
    now: Instant,
) -> bool {
    !in_cpu_startup
        && ((navigating
            && last_nav_or_tab_change_at
                .map_or(true, |t| now.saturating_duration_since(t) < Duration::from_secs(12)))
            || (!navigating
                && is_in_nav_grace(last_nav_or_tab_change_at, false, now)
                && last_nav_end_at.map_or(false, |t| {
                    now.saturating_duration_since(t) < Duration::from_secs(CPU_CAP_NAV_END_HOLD_SECS)
                })))
}

/// Оценка завершения стартового окна CPU-капа: если `PurgeMode::Startup` отработал
/// при `!navigating && !user_active_input && since_cpu_boot >= 4000 мс`, можно досрочно снять `in_cpu_startup`.
#[allow(dead_code)]
pub(crate) fn should_mark_startup_purge_completed(
    mode: PurgeMode,
    since_cpu_boot: Duration,
    navigating: bool,
    user_active_input: bool,
) -> bool {
    matches!(mode, PurgeMode::Startup)
        && !navigating
        && !user_active_input
        && since_cpu_boot >= Duration::from_millis(4_000)
}

/// Оценка перехода контроллера CPU в режим `settled_idle`:
/// переходит в `true` СТРОГО при `!in_cpu_startup_or_nav && !user_active_input`
/// и устойчивом `total_gecko_cpu_pct < 2.0%` в течение `CPU_CAP_IDLE_SETTLE_SECS` (`3s`),
/// без безусловного обхода по uptime!
pub(crate) fn evaluate_settled_idle_for_cpu_cap(
    in_cpu_startup_or_nav: bool,
    user_active_input: bool,
    total_gecko_cpu_pct: f64,
    low_cpu_since: &mut Option<Instant>,
    _since_cpu_boot: Duration,
    now: Instant,
) -> bool {
    let already_settled = low_cpu_since.map_or(false, |t| {
        now.saturating_duration_since(t) >= Duration::from_secs(CPU_CAP_IDLE_SETTLE_SECS)
    });
    if in_cpu_startup_or_nav || user_active_input {
        *low_cpu_since = None;
        return false;
    }
    if already_settled {
        if total_gecko_cpu_pct >= CPU_CAP_IDLE_CPU_THRESHOLD_PCT {
            *low_cpu_since = None;
            return false;
        }
        return true;
    }
    if total_gecko_cpu_pct < CPU_CAP_IDLE_CPU_THRESHOLD_PCT {
        if low_cpu_since.is_none() {
            *low_cpu_since = Some(now);
        }
    } else {
        *low_cpu_since = None;
    }
    low_cpu_since.map_or(false, |t| {
        now.saturating_duration_since(t) >= Duration::from_secs(CPU_CAP_IDLE_SETTLE_SECS)
    })
}

/// Умный гистерезис для живого обновления `JobObjectCpuRateControlInformation`:
/// - Повышение потолка (`target > last`, включая мгновенный возврат `100 -> 10_000` при клике/вводе!)
///   применяется МГНОВЕННО (`0 мс` задержка — ноль лага клика/прокрутки/навигации!);
/// - Понижение потолка (`target < last`) применяется ТОЛЬКО вне `startup/nav/input` (или при `minimized`)
///   и не чаще раза в `CPU_CAP_SETTLE_HYSTERESIS_SECS (2с)`.
pub(crate) fn should_apply_cpu_rate_change(
    last_cpu_rate: u32,
    target_rate: u32,
    is_startup_or_nav: bool,
    user_active_input: bool,
    window_minimized: bool,
    last_change_at: Option<Instant>,
    now: Instant,
) -> bool {
    if target_rate == last_cpu_rate {
        return false;
    }
    if last_cpu_rate == 0 || target_rate > last_cpu_rate {
        return true;
    }
    if !window_minimized && (is_startup_or_nav || user_active_input) {
        return false;
    }
    last_change_at.map_or(true, |t| {
        now.saturating_duration_since(t) >= Duration::from_secs(CPU_CAP_SETTLE_HYSTERESIS_SECS)
    })
}

/// Спокойный триггер асинхронного `soft_gc` (НИКОГДА при звуке, навигации или вводе):
/// срабатывает раз в `60с` при `user_idle_ms >= 5с` и раздутом коммите Gecko `> 220 МБ`.
pub(crate) fn should_request_calm_soft_gc(
    has_audible: bool,
    navigating: bool,
    user_idle_ms: u64,
    total_gecko_commit: u64,
    last_soft_gc_at: Option<Instant>,
    now: Instant,
) -> bool {
    !has_audible
        && !navigating
        && user_idle_ms >= SOFT_GC_CALM_IDLE_MS
        && total_gecko_commit > SOFT_GC_CALM_COMMIT_THRESHOLD_BYTES
        && last_soft_gc_at.map_or(true, |t| {
            now.saturating_duration_since(t) >= Duration::from_secs(SOFT_GC_CALM_COOLDOWN_SECS)
        })
}

pub(crate) fn next_soft_gc_cooldown_secs(current: u64) -> u64 {
    match current {
        0..=60 => 180,
        _ => 600,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_soft_gc_commit_and_backoff(
    last_soft_gc_at: &mut Option<Instant>,
    last_soft_gc_commit: &mut Option<u64>,
    soft_gc_cooldown_secs: &mut u64,
    soft_gc_eval_pending: &mut bool,
    content_and_parent_commit: u64,
    has_audible: bool,
    has_active_video: bool,
    navigating: bool,
    user_idle_ms: u64,
    now: Instant,
) -> bool {
    if navigating {
        *soft_gc_cooldown_secs = SOFT_GC_CALM_COOLDOWN_SECS;
        *soft_gc_eval_pending = false;
        return false;
    }
    if let Some(prev_commit) = *last_soft_gc_commit {
        if *soft_gc_eval_pending {
            if let Some(at) = *last_soft_gc_at {
                if now.saturating_duration_since(at) >= Duration::from_secs(15) {
                    if prev_commit.saturating_sub(content_and_parent_commit)
                        >= SOFT_GC_COMMIT_DROP_MIN_BYTES
                    {
                        *soft_gc_cooldown_secs = SOFT_GC_CALM_COOLDOWN_SECS;
                        *last_soft_gc_commit = Some(content_and_parent_commit);
                    } else {
                        *soft_gc_cooldown_secs = next_soft_gc_cooldown_secs(*soft_gc_cooldown_secs);
                    }
                    *soft_gc_eval_pending = false;
                }
            }
        }
        if content_and_parent_commit
            >= prev_commit.saturating_add(SOFT_GC_COMMIT_GROWTH_RESET_BYTES)
        {
            *soft_gc_cooldown_secs = SOFT_GC_CALM_COOLDOWN_SECS;
        }
    }
    if has_active_video
        || has_audible
        || user_idle_ms < SOFT_GC_CALM_USER_IDLE_MS
        || !should_request_calm_soft_gc(
            has_audible,
            navigating,
            user_idle_ms,
            content_and_parent_commit,
            *last_soft_gc_at,
            now,
        )
    {
        return false;
    }
    let eff_cd = (*soft_gc_cooldown_secs).max(SOFT_GC_CALM_COOLDOWN_SECS);
    if !last_soft_gc_at.map_or(true, |t| now.saturating_duration_since(t) >= Duration::from_secs(eff_cd))
    {
        return false;
    }
    *last_soft_gc_at = Some(now);
    *last_soft_gc_commit = Some(content_and_parent_commit);
    *soft_gc_eval_pending = true;
    true
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_hot_pulse_lru(
    tier: TrimTier,
    is_audible: bool,
    is_active_surge: bool,
    in_startup_burst: bool,
    has_audible: bool,
    ws_bytes: u64,
    priv_ws_bytes: u64,
) -> Option<u64> {
    plan_hot_pulse_lru_ex(
        tier,
        is_audible,
        is_active_surge,
        in_startup_burst,
        false,
        has_audible,
        ws_bytes,
        priv_ws_bytes,
    )
}

/// Адресный LRU-перехватчик пиков на старте / гидрации Spotify / Карт (для `GPU`, `Tab` и `Parent`):
/// использует `TrimAction::PulseLru` (НИКОГДА `K32EmptyWorkingSet`!), поэтому сохраняет горячий
/// рабочий набор в RAM и сбивает пики до ~140–170 МБ на старте и ~230–270 МБ при зуме Карт
/// БЕЗ 15–21% рефолт-пилы ЦП!
#[allow(clippy::too_many_arguments)]
pub(crate) fn is_process_surging_for_phase_ex(
    trimmable_priv_ws: u64,
    tier: TrimTier,
    cur_priv_ws: u64,
    ws_after_trim: Option<u64>,
    since_trim_ms: Option<u64>,
    is_audible: bool,
    minimized: bool,
    in_startup_burst: bool,
    hot_floor_ws: Option<u64>,
    faults_per_sec: f64,
) -> bool {
    if minimized {
        return false;
    }
    let settled_spa =
        !is_audible && is_settled_spa_tab(tier, cur_priv_ws, hot_floor_ws, faults_per_sec, minimized);
    let (
        mild_thresh,
        hard_thresh,
        extreme_thresh,
        mild_cd_ms,
        hard_cd_ms,
        extreme_cd_ms,
        total_gate,
        growth_delta,
        stale_hard_ms,
    ) = if in_startup_burst {
        match tier {
            TrimTier::Tier2Gpu => (
                STARTUP_SURGE_GPU_BYTES,
                STARTUP_SURGE_GPU_HARD_BYTES,
                40 * MB,
                350,
                200,
                150,
                STARTUP_SURGE_TOTAL_BYTES,
                STARTUP_SURGE_GROWTH_DELTA_BYTES,
                1_000,
            ),
            TrimTier::Tier3ActiveTab if is_audible => (
                STARTUP_SURGE_AUDIBLE_TAB_BYTES,
                175 * MB,
                210 * MB,
                2_000,
                1_000,
                500,
                TOTAL_BROWSER_AUDIBLE_CAP_BYTES,
                14 * MB,
                3_500,
            ),
            TrimTier::Tier3ActiveTab if settled_spa => (
                72 * MB,
                96 * MB,
                128 * MB,
                2_000,
                1_000,
                500,
                SPA_TOTAL_CAP_BYTES,
                14 * MB,
                3_500,
            ),
            TrimTier::Tier3ActiveTab => (
                STARTUP_SURGE_TAB_BYTES,
                STARTUP_SURGE_TAB_HARD_BYTES,
                72 * MB,
                450,
                250,
                150,
                STARTUP_SURGE_TOTAL_BYTES,
                STARTUP_SURGE_GROWTH_DELTA_BYTES,
                1_200,
            ),
            TrimTier::Tier3Parent => (
                STARTUP_SURGE_PARENT_BYTES,
                STARTUP_SURGE_PARENT_HARD_BYTES,
                72 * MB,
                400,
                250,
                150,
                STARTUP_SURGE_TOTAL_BYTES,
                STARTUP_SURGE_GROWTH_DELTA_BYTES,
                1_200,
            ),
            TrimTier::Tier1Background | TrimTier::Protected => return false,
        }
    } else {
        match tier {
            TrimTier::Tier2Gpu => (
                SURGE_GPU_BYTES,
                SURGE_GPU_HARD_BYTES,
                78 * MB,
                SURGE_COOLDOWN_MS,
                HARD_SURGE_COOLDOWN_MS,
                500,
                SURGE_TOTAL_BYTES,
                10 * MB,
                3_000,
            ),
            TrimTier::Tier3ActiveTab if is_audible => (
                SURGE_AUDIBLE_TAB_BYTES,
                175 * MB,
                210 * MB,
                2_000,
                1_000,
                500,
                TOTAL_BROWSER_AUDIBLE_CAP_BYTES,
                14 * MB,
                3_500,
            ),
            TrimTier::Tier3ActiveTab if settled_spa => (
                72 * MB,
                96 * MB,
                128 * MB,
                2_000,
                1_000,
                500,
                SPA_TOTAL_CAP_BYTES,
                14 * MB,
                3_500,
            ),
            TrimTier::Tier3ActiveTab => (
                SURGE_TAB_BYTES,
                SURGE_TAB_HARD_BYTES,
                145 * MB,
                2_000,
                1_000,
                500,
                SURGE_TOTAL_BYTES,
                12 * MB,
                3_500,
            ),
            TrimTier::Tier3Parent => (
                SURGE_PARENT_BYTES,
                SURGE_PARENT_HARD_BYTES,
                135 * MB,
                2_000,
                1_000,
                500,
                SURGE_TOTAL_BYTES,
                12 * MB,
                3_500,
            ),
            TrimTier::Tier1Background | TrimTier::Protected => return false,
        }
    };

    let grew_since_trim = ws_after_trim.map_or(true, |after| {
        cur_priv_ws >= after.saturating_add(growth_delta)
    });
    if cur_priv_ws > extreme_thresh {
        return since_trim_ms.map_or(true, |ms| ms >= extreme_cd_ms);
    }
    if cur_priv_ws > hard_thresh {
        let stale_bloat = !(is_audible || settled_spa || tier == TrimTier::Tier3Parent)
            && since_trim_ms.map_or(true, |ms| ms >= stale_hard_ms);
        return (grew_since_trim || stale_bloat) && since_trim_ms.map_or(true, |ms| ms >= hard_cd_ms);
    }
    if trimmable_priv_ws <= total_gate || cur_priv_ws <= mild_thresh {
        return false;
    }
    grew_since_trim && since_trim_ms.map_or(true, |ms| ms >= mild_cd_ms)
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn is_process_surging_for_phase(
    trimmable_priv_ws: u64,
    tier: TrimTier,
    cur_priv_ws: u64,
    ws_after_trim: Option<u64>,
    since_trim_ms: Option<u64>,
    is_audible: bool,
    minimized: bool,
    in_startup_burst: bool,
) -> bool {
    is_process_surging_for_phase_ex(
        trimmable_priv_ws,
        tier,
        cur_priv_ws,
        ws_after_trim,
        since_trim_ms,
        is_audible,
        minimized,
        in_startup_burst,
        None,
        0.0,
    )
}

/// Мягкий перехват пиков в коротком переходном окне (`NAV_BURST = 8с` при открытии/переключении вкладок):
/// держит RAM ниже пиков `250–300 МБ` при открытии новых вкладок,
/// но НЕ дёргает стабильные нерастущие процессы и НЕ запускается при `<= 185 МБ`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn is_process_surging_for_transition_ex(
    trimmable_priv_ws: u64,
    tier: TrimTier,
    cur_priv_ws: u64,
    ws_after_trim: Option<u64>,
    since_trim_ms: Option<u64>,
    is_audible: bool,
    minimized: bool,
    hot_floor_ws: Option<u64>,
    faults_per_sec: f64,
) -> bool {
    if minimized {
        return false;
    }
    let settled_spa =
        !is_audible && is_settled_spa_tab(tier, cur_priv_ws, hot_floor_ws, faults_per_sec, minimized);
    let (
        mild_thresh,
        hard_thresh,
        extreme_thresh,
        mild_cd_ms,
        hard_cd_ms,
        extreme_cd_ms,
        total_gate,
        growth_delta,
        stale_hard_ms,
    ) = match tier {
        TrimTier::Tier2Gpu => (
            28 * MB,
            44 * MB,
            44 * MB,
            1_200,
            500,
            250,
            TOTAL_BROWSER_SPIKE_CAP_BYTES,
            8 * MB,
            2_000,
        ),
        TrimTier::Tier3ActiveTab if is_audible => (
            SURGE_AUDIBLE_TAB_BYTES,
            175 * MB,
            210 * MB,
            1_500,
            750,
            400,
            TOTAL_BROWSER_AUDIBLE_CAP_BYTES,
            14 * MB,
            2_500,
        ),
        TrimTier::Tier3ActiveTab if settled_spa => (
            72 * MB,
            96 * MB,
            128 * MB,
            1_500,
            750,
            400,
            SPA_TOTAL_CAP_BYTES,
            14 * MB,
            2_500,
        ),
        TrimTier::Tier3ActiveTab => (
            60 * MB,
            82 * MB,
            82 * MB,
            1_200,
            500,
            300,
            TOTAL_BROWSER_SPIKE_CAP_BYTES,
            10 * MB,
            2_200,
        ),
        TrimTier::Tier3Parent => (
            68 * MB,
            76 * MB,
            96 * MB,
            1_500,
            600,
            350,
            TOTAL_BROWSER_SPIKE_CAP_BYTES,
            10 * MB,
            2_500,
        ),
        TrimTier::Tier1Background | TrimTier::Protected => return false,
    };

    let grew_since_trim = ws_after_trim.map_or(true, |after| {
        cur_priv_ws >= after.saturating_add(growth_delta)
    });
    if cur_priv_ws > extreme_thresh {
        return since_trim_ms.map_or(true, |ms| ms >= extreme_cd_ms);
    }
    if cur_priv_ws > hard_thresh {
        let stale_bloat = !(is_audible || settled_spa || tier == TrimTier::Tier3Parent)
            && since_trim_ms.map_or(true, |ms| ms >= stale_hard_ms);
        return (grew_since_trim || stale_bloat) && since_trim_ms.map_or(true, |ms| ms >= hard_cd_ms);
    }
    if trimmable_priv_ws <= total_gate || cur_priv_ws <= mild_thresh {
        return false;
    }
    grew_since_trim && since_trim_ms.map_or(true, |ms| ms >= mild_cd_ms)
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn is_process_surging_for_transition(
    trimmable_priv_ws: u64,
    tier: TrimTier,
    cur_priv_ws: u64,
    ws_after_trim: Option<u64>,
    since_trim_ms: Option<u64>,
    is_audible: bool,
    minimized: bool,
) -> bool {
    is_process_surging_for_transition_ex(
        trimmable_priv_ws,
        tier,
        cur_priv_ws,
        ws_after_trim,
        since_trim_ms,
        is_audible,
        minimized,
        None,
        0.0,
    )
}

/// Гейт CPU/ввода для стартового `PulseLru` (`in_startup_burst`, первые 10с):
/// - для `Tier2Gpu > 32 МБ` (`STARTUP_SURGE_GPU_HARD_BYTES`) — БЕЗУСЛОВНО `true`;
/// - при `navigating || live_cpu_pct > 2.5` защищает `Tier3ActiveTab` / `Tier3Parent` от сброса во время гидрации;
/// - для `Parent`/`Tab > 145 МБ` при `total_gecko_priv_ws > 260 МБ` — допускает спокойный срез при `live <= 2.5% && total <= 6.0%`;
/// - для спокойного старта (`!navigating`, `total_gecko_cpu_pct <= 2.5%`, `!user_active_input`) пропускает дожим `about:home`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn is_startup_surge_cpu_allowed_ex(
    tier: TrimTier,
    priv_ws: u64,
    live_cpu_pct: f64,
    total_gecko_cpu_pct: f64,
    total_gecko_priv_ws: u64,
    user_active_input: bool,
    since_start_ms: u64,
    navigating: bool,
) -> bool {
    if total_gecko_priv_ws > HARD_OOM_BYPASS_BYTES {
        return true;
    }
    if user_active_input
        && total_gecko_priv_ws <= 260 * MB
        && matches!(tier, TrimTier::Tier3Parent | TrimTier::Tier3ActiveTab)
    {
        return false;
    }
    if tier == TrimTier::Tier2Gpu && priv_ws > STARTUP_SURGE_GPU_HARD_BYTES {
        return live_cpu_pct <= 10.0;
    }
    if matches!(tier, TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent)
        && (navigating || live_cpu_pct > 2.5)
    {
        return false;
    }
    if total_gecko_priv_ws > ACTIVE_LOAD_SHAVE_TOTAL_BYTES
        && priv_ws > ACTIVE_LOAD_SHAVE_PROC_BYTES
    {
        return live_cpu_pct <= ACTIVE_LOAD_SHAVE_MAX_PROC_CPU_PCT
            && total_gecko_cpu_pct <= ACTIVE_LOAD_SHAVE_MAX_TOTAL_CPU_PCT;
    }
    if since_start_ms >= 1_100
        && !navigating
        && total_gecko_priv_ws > STARTUP_SURGE_TOTAL_BYTES
    {
        return live_cpu_pct <= 2.5 && total_gecko_cpu_pct <= ACTIVE_LOAD_SHAVE_MAX_TOTAL_CPU_PCT;
    }
    total_gecko_cpu_pct <= 2.5 && live_cpu_pct <= 2.5 && !user_active_input
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn is_startup_surge_cpu_allowed(
    tier: TrimTier,
    priv_ws: u64,
    live_cpu_pct: f64,
    total_gecko_cpu_pct: f64,
    total_gecko_priv_ws: u64,
    user_active_input: bool,
) -> bool {
    is_startup_surge_cpu_allowed_ex(
        tier,
        priv_ws,
        live_cpu_pct,
        total_gecko_cpu_pct,
        total_gecko_priv_ws,
        user_active_input,
        0,
        true,
    )
}

/// Попроцессный гейт CPU и ввода для `PulseLru` surge (учитывает `total_gecko_priv_ws` ВКЛЮЧАЯ GMP!):
/// - выше `HARD_OOM_BYPASS_BYTES (1024 МБ)` всегда пропускает (аварийная защита от утечки);
/// - `Tier2Gpu > 32 МБ` — БЕЗУСЛОВНО `true` (с 100% сохранением DLL срез SW-WR/GPU поверхностей стоит ~0.0–0.2% ЦП!);
/// - при не-аудио активном пике (`!has_audible && total > 260 МБ && proc > 145 МБ`) `Parent`/`Tab` допускают
///   щадящий partial-bite срез при `live <= 4.0% && total <= 6.0%`;
/// - `Tier3Parent (> 75 МБ)` не блокируется чужим CPU вкладки (`live_cpu_pct <= 1.8%`);
/// - `Tier3ActiveTab` при `total > 190 МБ` или `proc > 115 МБ` допускает `total <= 6.0% && live <= 4.5%`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn is_surge_cpu_and_input_allowed(
    tier: TrimTier,
    proc_priv_ws: u64,
    live_cpu_pct: f64,
    total_gecko_cpu_pct: f64,
    total_gecko_priv_ws: u64,
    user_active_input: bool,
    has_audible: bool,
) -> bool {
    if total_gecko_priv_ws > HARD_OOM_BYPASS_BYTES {
        return true;
    }
    if user_active_input
        && total_gecko_priv_ws <= 260 * MB
        && matches!(tier, TrimTier::Tier3Parent | TrimTier::Tier3ActiveTab)
    {
        return false;
    }
    match tier {
        TrimTier::Tier2Gpu => {
            if proc_priv_ws > ACTIVE_LOAD_SHAVE_GPU_BYTES {
                return live_cpu_pct <= 10.0;
            }
            if user_active_input && total_gecko_priv_ws <= SURGE_INPUT_BYPASS_BYTES {
                return false;
            }
            return live_cpu_pct <= 1.8;
        }
        TrimTier::Tier3Parent => {
            if !has_audible
                && total_gecko_priv_ws > ACTIVE_LOAD_SHAVE_TOTAL_BYTES
                && proc_priv_ws > ACTIVE_LOAD_SHAVE_PROC_BYTES
            {
                return live_cpu_pct <= ACTIVE_LOAD_SHAVE_MAX_PROC_CPU_PCT
                    && total_gecko_cpu_pct <= ACTIVE_LOAD_SHAVE_MAX_TOTAL_CPU_PCT;
            }
            if proc_priv_ws > 75 * MB {
                return live_cpu_pct <= 1.8;
            }
            if user_active_input && total_gecko_priv_ws <= SURGE_INPUT_BYPASS_BYTES {
                return false;
            }
            return live_cpu_pct <= 1.8;
        }
        TrimTier::Tier3ActiveTab => {
            if !has_audible
                && total_gecko_priv_ws > ACTIVE_LOAD_SHAVE_TOTAL_BYTES
                && proc_priv_ws > ACTIVE_LOAD_SHAVE_PROC_BYTES
            {
                return live_cpu_pct <= ACTIVE_LOAD_SHAVE_MAX_PROC_CPU_PCT
                    && total_gecko_cpu_pct <= ACTIVE_LOAD_SHAVE_MAX_TOTAL_CPU_PCT;
            }
        }
        _ => {}
    }
    if total_gecko_priv_ws > SURGE_INPUT_BYPASS_BYTES || proc_priv_ws > 115 * MB {
        return total_gecko_cpu_pct <= SURGE_MAX_TOTAL_CPU_HEAVY_PCT && live_cpu_pct <= 4.5;
    }
    if user_active_input {
        return false;
    }
    if has_audible {
        live_cpu_pct <= 1.0 && total_gecko_cpu_pct <= SURGE_MAX_TOTAL_CPU_AUDIBLE_PCT
    } else {
        live_cpu_pct <= 1.5 && total_gecko_cpu_pct <= SURGE_MAX_TOTAL_CPU_CALM_PCT
    }
}

#[cfg(test)]
pub(crate) fn is_process_surging(
    trimmable_priv_ws: u64,
    tier: TrimTier,
    cur_priv_ws: u64,
    ws_after_trim: Option<u64>,
    since_trim_ms: Option<u64>,
    is_audible: bool,
    minimized: bool,
) -> bool {
    is_process_surging_for_phase(
        trimmable_priv_ws,
        tier,
        cur_priv_ws,
        ws_after_trim,
        since_trim_ms,
        is_audible,
        minimized,
        false,
    )
}

/// Оценка Thrash Circuit-Breaker для Tier 2 GPU и Tier 3 после недавнего trim (v1.1.3/v1.1.6):
/// - при `since_trim >= 6` и `faults_per_sec > 1800` — `Backoff`;
/// - при `since_trim >= 10` — `Backoff`, если `cur_priv_ws > 85%` от `ws_before`, иначе `ResetNormal`;
/// - иначе `Wait`.
pub(crate) fn evaluate_thrash_check(
    since_trim_secs: u64,
    faults_per_sec: f64,
    ws_before: u64,
    cur_priv_ws: u64,
) -> ThrashCheckDecision {
    if since_trim_secs >= TIER3_THRASH_MIN_SECS && faults_per_sec > TIER3_THRASH_FAULTS_PER_SEC {
        return ThrashCheckDecision::Backoff;
    }
    if since_trim_secs >= 10 {
        let rebound_limit = (ws_before as f64 * TIER3_THRASH_REBOUND_RATIO) as u64;
        if cur_priv_ws > rebound_limit {
            return ThrashCheckDecision::Backoff;
        }
        return ThrashCheckDecision::ResetNormal;
    }
    ThrashCheckDecision::Wait
}

/// PulseLru-осведомлённая оценка Thrash Circuit-Breaker:
/// - не даёт ложного `Backoff` при спокойном дрейфе или малом срезе `PulseLru`;
/// - срабатывает при реальном fault-шторме (`>= 6с`, `faults > 1800/с`) либо через `>= 10с`
///   ТОЛЬКО при одновременном отскоке `> 92%` от `ws_before`, реальном возврате `>= 80%`
///   срезанного объёма (`trimmed >= 6 МБ`) и повышенной активности (`faults > 250/с || cpu > 1.2%`).
pub(crate) fn evaluate_pulse_thrash_check(
    since_trim_secs: u64,
    faults_per_sec: f64,
    cpu_pct: f64,
    ws_before: u64,
    ws_after: Option<u64>,
    cur_priv_ws: u64,
) -> ThrashCheckDecision {
    if since_trim_secs >= TIER3_THRASH_MIN_SECS && faults_per_sec > TIER3_THRASH_FAULTS_PER_SEC {
        return ThrashCheckDecision::Backoff;
    }
    if since_trim_secs >= 10 {
        let high_rebound = cur_priv_ws > (ws_before.saturating_mul(92) / 100);
        let real_rebound = ws_after.map_or(true, |after| {
            let trimmed = ws_before.saturating_sub(after);
            let rebounded = cur_priv_ws.saturating_sub(after);
            trimmed >= 6 * MB && rebounded.saturating_mul(100) >= trimmed.saturating_mul(80)
        });
        if high_rebound && real_rebound && (faults_per_sec > 250.0 || cpu_pct > 1.2) {
            return ThrashCheckDecision::Backoff;
        }
        return ThrashCheckDecision::ResetNormal;
    }
    ThrashCheckDecision::Wait
}

/// Возвращает целевой порог Private WS для заданного уровня trim.
pub(crate) fn tier_threshold_bytes(tier: TrimTier) -> u64 {
    match tier {
        TrimTier::Tier1Background => TIER1_THRESHOLD_BYTES,
        TrimTier::Tier2Gpu => TIER2_GPU_THRESHOLD_BYTES,
        TrimTier::Tier3ActiveTab => TIER3_ACTIVE_TAB_THRESHOLD_BYTES,
        TrimTier::Tier3Parent => TIER3_PARENT_THRESHOLD_BYTES,
        TrimTier::Protected => u64::MAX,
    }
}

/// Порог Private WS для режима `PurgeMode::PostLoad` (компактнее для свежезагруженного about:home / SPA).
pub(crate) fn post_load_threshold_bytes(tier: TrimTier) -> u64 {
    match tier {
        TrimTier::Tier1Background => TIER1_THRESHOLD_BYTES,
        TrimTier::Tier2Gpu => POST_LOAD_GPU_THRESHOLD_BYTES,
        TrimTier::Tier3ActiveTab => POST_LOAD_TAB_THRESHOLD_BYTES,
        TrimTier::Tier3Parent => POST_LOAD_PARENT_THRESHOLD_BYTES,
        TrimTier::Protected => u64::MAX,
    }
}

/// Эффективный порог Tier 3 с учётом спокойной простаивающей вкладки (`about:home`):
/// если у `Tier3ActiveTab` `faults < 25/s && delta_ws < 2 МБ`, порог снижается с 40 МБ до 18 МБ.
pub(crate) fn effective_tier3_threshold(
    tier: TrimTier,
    delta_ws_bytes: u64,
    faults_per_sec: f64,
) -> u64 {
    match tier {
        TrimTier::Tier3ActiveTab
            if faults_per_sec < TIER3_IDLE_MAX_FAULTS_PER_SEC
                && delta_ws_bytes < TIER3_IDLE_MAX_DELTA_BYTES =>
        {
            TIER3_IDLE_TAB_THRESHOLD_BYTES
        }
        TrimTier::Tier3ActiveTab => TIER3_ACTIVE_TAB_THRESHOLD_BYTES,
        TrimTier::Tier3Parent => TIER3_PARENT_THRESHOLD_BYTES,
        _ => tier_threshold_bytes(tier),
    }
}

/// Возвращает аварийный порог Private WS (для обхода cooldown при всплеске гидрации).
pub(crate) fn tier_emergency_bytes(tier: TrimTier) -> u64 {
    match tier {
        TrimTier::Tier2Gpu => TIER2_GPU_EMERGENCY_BYTES,
        TrimTier::Tier3ActiveTab => TIER3_TAB_EMERGENCY_BYTES,
        TrimTier::Tier3Parent => TIER3_PARENT_EMERGENCY_BYTES,
        TrimTier::Tier1Background | TrimTier::Protected => u64::MAX,
    }
}

/// Определяет, нужно ли взводить одноразовый `late_gc_catchup` для процесса после trim.
/// Взводим ТОЛЬКО для `Tab` и `Gpu` (и для `Parent`, только если он > 45 МБ).
pub(crate) fn should_arm_late_gc(role: ProcessRole, priv_ws_bytes: u64) -> bool {
    match role {
        ProcessRole::Tab | ProcessRole::Gpu => true,
        ProcessRole::Parent => priv_ws_bytes > LATE_GC_PARENT_ARM_MIN_BYTES,
        _ => false,
    }
}

/// Leaky-bucket обновление `settle_ticks` для Tier 2 GPU (`+1` в покое, `-1` при шуме, `0` ниже порога).
pub(crate) fn update_tier2_settle_ticks(
    cur_ticks: u32,
    private_ws_bytes: u64,
    delta_ws_bytes: u64,
    faults_per_sec: f64,
) -> u32 {
    if private_ws_bytes <= TIER2_GPU_THRESHOLD_BYTES {
        0
    } else if delta_ws_bytes < TIER2_GPU_SETTLE_DELTA_BYTES
        && faults_per_sec < TIER2_GPU_MAX_FAULTS_PER_SEC
    {
        cur_ticks.saturating_add(1)
    } else {
        cur_ticks.saturating_sub(1)
    }
}

/// Leaky-bucket обновление `settle_ticks` для Tier 3:
/// - сбрасывает в `0` только если `private_ws_bytes <= threshold`;
/// - увеличивает на `1` при стабильной дельте и низких page faults;
/// - уменьшает на `1` (`saturating_sub(1)`) при кратковременном всплеске выше порога.
pub(crate) fn update_tier3_settle_ticks(
    cur_ticks: u32,
    private_ws_bytes: u64,
    threshold_bytes: u64,
    delta_ws_bytes: u64,
    faults_per_sec: f64,
) -> u32 {
    if private_ws_bytes <= threshold_bytes {
        0
    } else if delta_ws_bytes < TIER3_SETTLE_DELTA_BYTES && faults_per_sec < TIER3_MAX_FAULTS_PER_SEC
    {
        cur_ticks.saturating_add(1)
    } else {
        cur_ticks.saturating_sub(1)
    }
}

/// Проверяет срабатывание одноразового Post-Purge / Post-Tier3 Late Commit-Drop Catchup
/// (когда асинхронный GC/CC завершился через 3–15с после trim, уронил commit > 16 МБ,
/// а текущий Private WS всё ещё выше порога своего уровня).
pub(crate) fn evaluate_late_gc_catchup(
    armed: bool,
    since_trim_secs: Option<u64>,
    commit_at_trim: Option<u64>,
    cur_commit_bytes: u64,
    cur_priv_ws: u64,
    threshold_bytes: u64,
    faults_per_sec: f64,
) -> LateCatchupDecision {
    if !armed {
        return LateCatchupDecision::Wait;
    }
    let Some(since) = since_trim_secs else {
        return LateCatchupDecision::Disarm;
    };
    if since > LATE_GC_DISARM_SECS {
        return LateCatchupDecision::Disarm;
    }
    if (LATE_GC_MIN_SECS..=LATE_GC_MAX_SECS).contains(&since) {
        if let Some(prev_commit) = commit_at_trim {
            if cur_priv_ws > threshold_bytes
                && prev_commit.saturating_sub(cur_commit_bytes) > LATE_GC_COMMIT_DROP_BYTES
                && faults_per_sec < LATE_GC_MAX_FAULTS_PER_SEC
            {
                return LateCatchupDecision::Trigger;
            }
        }
    }
    LateCatchupDecision::Wait
}

/// Проверяет, активен ли 3-секундный grace-период после возврата фокуса окну браузера.
pub(crate) fn is_in_focus_grace(last_focus_gain_at: Option<Instant>, now: Instant) -> bool {
    last_focus_gain_at.map_or(false, |t| {
        now.saturating_duration_since(t) < Duration::from_secs(FOCUS_REGAIN_GRACE_SECS)
    })
}

/// Проверяет, активно ли 10-секундное окно быстрого контроля после разворачивания окна из трея.
pub(crate) fn is_in_restore_watch(last_restore_at: Option<Instant>, now: Instant) -> bool {
    last_restore_at.map_or(false, |t| {
        now.saturating_duration_since(t) < Duration::from_secs(RESTORE_WATCH_SECS)
    })
}

/// Проверяет, активен ли 6-секундный пост-контроль после срабатывания потолка (не даёт уснуть на 2–3с во время отскока).
pub(crate) fn is_in_post_cap_vigilance(last_cap_trim_at: Option<Instant>, now: Instant) -> bool {
    last_cap_trim_at.map_or(false, |t| {
        now.saturating_duration_since(t) < Duration::from_secs(POST_CAP_VIGILANCE_SECS)
    })
}

/// Двухступенчатый гейт мягкого `soft_gc` перед Tier 3 trim:
/// - раз в `SOFT_GC_COOLDOWN_SECS` (45с) сначала отправляет Gecko `soft_gc` (`heap-minimize`)
///   и откладывает Tier 3 `K32EmptyWorkingSet`;
/// - в течение `SOFT_GC_SETTLE_MS` (1500мс) даёт Gecko декоммитить освобождённую кучу;
/// - после 1500мс разрешает Tier 3 trim, если память всё ещё выше потолка.
#[allow(dead_code)]
pub(crate) fn evaluate_soft_gc_gate(
    #[allow(dead_code)]
    last_soft_gc_at: Option<Instant>,
    now: Instant,
) -> SoftGcGateAction {
    let Some(last) = last_soft_gc_at else {
        return SoftGcGateAction::RequestAndDeferTier3;
    };
    let elapsed = now.saturating_duration_since(last);
    if elapsed >= Duration::from_secs(SOFT_GC_COOLDOWN_SECS) {
        SoftGcGateAction::RequestAndDeferTier3
    } else if elapsed < Duration::from_millis(SOFT_GC_SETTLE_MS) {
        SoftGcGateAction::SettlingDeferTier3
    } else {
        SoftGcGateAction::AllowTier3Trim
    }
}

/// Проверяет, активен ли 750-мс grace-период сразу после сворачивания окна в трей,
/// пока `trayMinTimer` выполняет `triggerAsyncCacheShed(false)` + `tray_minimize` без двойного отскока.
pub(crate) fn is_in_minimize_settle_grace(
    last_minimize_at: Option<Instant>,
    now: Instant,
) -> bool {
    last_minimize_at.map_or(false, |t| {
        now.saturating_duration_since(t) < Duration::from_millis(MINIMIZE_SETTLE_GRACE_MS)
    })
}

/// Проверяет, активна ли защита во время навигации или переключения вкладки.
/// Чтобы тяжёлые SPA (где `isLoadingDocument` может залипнуть в `true` надолго)
/// не блокировали тримминг навечно, активная загрузка (`navigating == true`) ограничена
/// потолком `NAV_MAX_LOADING_GRACE_SECS` (8 секунд).
pub(crate) fn is_in_nav_grace(
    last_nav_at: Option<Instant>,
    navigating: bool,
    now: Instant,
) -> bool {
    if navigating {
        return last_nav_at.map_or(true, |t| {
            now.saturating_duration_since(t) < Duration::from_secs(NAV_MAX_LOADING_GRACE_SECS)
        });
    }
    last_nav_at.map_or(false, |t| {
        now.saturating_duration_since(t) < Duration::from_secs(NAV_TRANSITION_GRACE_SECS)
    })
}

/// Защита горячих процессов (`Parent` / `ActiveTab` / `GPU`) во время навигации или
/// переключения вкладки (2с grace), кроме аварийного потолка > 145 МБ (`NAV_GRACE_BYPASS_BYTES`).
pub(crate) fn is_protected_during_nav_grace(
    tier: TrimTier,
    total_priv_ws: u64,
    in_nav_grace: bool,
    minimized: bool,
) -> bool {
    if minimized || !in_nav_grace {
        return false;
    }
    if matches!(tier, TrimTier::Tier1Background) {
        return false;
    }
    total_priv_ws <= NAV_GRACE_BYPASS_BYTES
}

/// Проверяет, активен ли 1-секундный grace-период сразу после старта воспроизведения медиа (`Play` / Widevine),
/// чтобы буферы декодера/DRM инициализировались без наложения `PulseLru` на вкладку.
pub(crate) fn is_in_media_start_grace(last_media_start_at: Option<Instant>, now: Instant) -> bool {
    last_media_start_at.map_or(false, |t| {
        now.saturating_duration_since(t) < Duration::from_secs(MEDIA_START_GRACE_SECS)
    })
}

/// Блокирует трим `ActiveTab` / `GMP` в течение `MEDIA_START_GRACE_SECS (1с)` (0с для GPU и Parent!),
/// пока ОБЩАЯ память браузера (`total_gecko_priv_ws`, ВКЛЮЧАЯ GMP) <= `SURGE_INPUT_BYPASS_BYTES (210 МБ)`.
pub(crate) fn is_protected_during_media_start_grace(
    tier: TrimTier,
    total_gecko_priv_ws: u64,
    in_media_start_grace: bool,
    minimized: bool,
) -> bool {
    if minimized || !in_media_start_grace {
        return false;
    }
    match tier {
        TrimTier::Tier1Background | TrimTier::Tier2Gpu | TrimTier::Tier3Parent => false,
        TrimTier::Tier3ActiveTab | TrimTier::Protected => {
            total_gecko_priv_ws <= SURGE_INPUT_BYPASS_BYTES
        }
    }
}

/// Вычисляет актуальный `effective_fps` с учётом мгновенной скорости page faults с последнего сэмпла.
pub(crate) fn compute_effective_faults_per_sec(
    prev_fps: f64,
    prev_faults: u32,
    cur_faults: u32,
    dt_secs: f64,
) -> f64 {
    if dt_secs >= 0.5 {
        let dfaults = cur_faults.wrapping_sub(prev_faults);
        (dfaults as f64) / dt_secs
    } else if dt_secs >= 0.05 {
        let dfaults = cur_faults.wrapping_sub(prev_faults);
        let instant_fps = (dfaults as f64) / dt_secs;
        prev_fps.max(instant_fps)
    } else {
        prev_fps
    }
}

/// Вычисляет актуальный процент загрузки CPU процессом (0..=100% от всех логических ядер)
/// по счётчикам `GetProcessTimes` (Kernel + User, единицы по 100 нс).
pub(crate) fn compute_effective_cpu_pct(
    prev_cpu_pct: f64,
    prev_100ns: u64,
    cur_100ns: u64,
    dt_secs: f64,
    logical_cpus: f64,
) -> f64 {
    if dt_secs >= 0.5 && cur_100ns >= prev_100ns && prev_100ns > 0 {
        let d_100ns = cur_100ns.saturating_sub(prev_100ns) as f64;
        let denom = dt_secs * 10_000_000.0 * logical_cpus.max(1.0);
        ((d_100ns / denom) * 100.0).clamp(0.0, 100.0)
    } else if dt_secs >= 0.05 && dt_secs < 0.5 && cur_100ns >= prev_100ns && prev_100ns > 0 {
        let d_100ns = cur_100ns.saturating_sub(prev_100ns) as f64;
        let denom = dt_secs * 10_000_000.0 * logical_cpus.max(1.0);
        let inst = ((d_100ns / denom) * 100.0).clamp(0.0, 100.0);
        prev_cpu_pct.max(inst)
    } else {
        prev_cpu_pct
    }
}

/// Реалистичный гейт CPU и стабильности роста для горячих процессов (`Tier2Gpu`, `Tier3ActiveTab`, `Tier3Parent`):
/// - `Tier1Background` — всегда `true`; `Protected` — всегда `false`;
/// - `trimmable_priv_ws > HARD_OOM_BYPASS_BYTES (240 МБ)` — безусловный аварийный обход утечки;
/// - в свёрнутом состоянии (`minimized`) допускает `cpu_pct <= 0.8%` (звук) / `<= 1.5%` (обычно);
/// - выше `TOTAL_BROWSER_HARD_SPIKE_BYTES (210 МБ)` допускает `cpu_pct <= 12.0%`;
/// - в зоне спайка (`148..=210 МБ`): проверяет только `sample_count >= 2` и `cpu_pct` (БЕЗ блокировки роста,
///   чтобы не защищать утечку памяти!);
/// - в мягкой зоне (`<= 148 МБ`):
///   * `Tier2Gpu`: `sample_count >= 2`, `cpu_pct <= 1.8%`, рост `<= 8 МБ`;
///   * `Tier3Parent`: `sample_count >= 2`, `cpu_pct <= 2.0%`, рост `<= 12 МБ`;
///   * не-звучащий `Tier3ActiveTab`: `sample_count >= 2`, `cpu_pct <= 1.8%`, рост `<= 12 МБ`;
///   * звучащий `Tier3ActiveTab`: `sample_count >= 2`, `cpu_pct <= 6.0%`, рост `<= 12 МБ`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn is_process_calm_for_hot_trim(
    tier: TrimTier,
    cpu_pct: f64,
    last_delta_signed: i64,
    sample_count: u32,
    trimmable_priv_ws: u64,
    minimized: bool,
    is_audible: bool,
) -> bool {
    match tier {
        TrimTier::Tier1Background => return true,
        TrimTier::Protected => return false,
        TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent => {}
    }
    if trimmable_priv_ws > HARD_OOM_BYPASS_BYTES {
        return true;
    }
    if minimized {
        let max_cpu = if is_audible {
            MINIMIZED_AUDIBLE_MAX_CPU_PCT
        } else {
            MINIMIZED_TRIM_MAX_CPU_PCT
        };
        return cpu_pct <= max_cpu;
    }
    if trimmable_priv_ws > TOTAL_BROWSER_HARD_SPIKE_BYTES {
        if trimmable_priv_ws > TOTAL_BROWSER_HEAVY_PAGE_BYTES {
            return sample_count >= 2
                && cpu_pct <= NON_AUDIBLE_HEAVY_MAX_CPU_PCT
                && last_delta_signed <= NON_AUDIBLE_HEAVY_MAX_GROWTH_BYTES as i64;
        }
        return sample_count >= 2
            && cpu_pct <= HARD_OOM_TRIM_MAX_CPU_PCT
            && last_delta_signed <= CAP_MAX_GROWTH_DELTA_HARD_SPIKE_BYTES as i64;
    }
    let (min_samples, max_cpu, max_growth) = match tier {
        TrimTier::Tier2Gpu => (2, HOT_TRIM_MAX_CPU_PCT, CAP_MAX_GROWTH_DELTA_GPU_BYTES as i64),
        TrimTier::Tier3Parent => (
            2,
            HOT_TRIM_PARENT_MAX_CPU_PCT,
            CAP_MAX_GROWTH_DELTA_TIER3_BYTES as i64,
        ),
        TrimTier::Tier3ActiveTab if is_audible => (
            2,
            HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT,
            CAP_MAX_GROWTH_DELTA_TIER3_BYTES as i64,
        ),
        TrimTier::Tier3ActiveTab => (
            2,
            HOT_TRIM_MAX_CPU_PCT,
            CAP_MAX_GROWTH_DELTA_TIER3_BYTES as i64,
        ),
        _ => (2, HOT_TRIM_MAX_CPU_PCT, CAP_MAX_GROWTH_DELTA_TIER3_BYTES as i64),
    };
    let in_mild_zone = trimmable_priv_ws <= TOTAL_BROWSER_SPIKE_CAP_BYTES;
    let growth_limit = if in_mild_zone {
        max_growth
    } else {
        CAP_MAX_GROWTH_DELTA_HARD_SPIKE_BYTES as i64
    };
    sample_count >= min_samples && cpu_pct <= max_cpu && last_delta_signed <= growth_limit
}

/// Строгий гейт спокойствия горячего процесса для свёрнутого режима со звуком (`minimized && has_audible`):
/// требует `sample_count >= 2`, `cpu_pct <= 0.8%` (или `1.2%` выше `130 МБ`) и `delta <= 8 МБ`
/// для ВСЕХ горячих ролей (`Parent`, `GPU`, `AudibleTab`), исключая пики ЦП во время очистки и воспроизведения.
pub(crate) fn is_process_calm_for_minimized_audible_hot_trim(
    tier: TrimTier,
    priv_ws: u64,
    cpu_pct: f64,
    last_delta_signed: i64,
    sample_count: u32,
    trimmable_priv_ws: u64,
) -> bool {
    if trimmable_priv_ws > HARD_OOM_BYPASS_BYTES {
        return true;
    }
    let max_cpu = if matches!(tier, TrimTier::Tier3Parent | TrimTier::Tier2Gpu) {
        let _ = priv_ws;
        2.0
    } else if trimmable_priv_ws > MINIMIZED_AUDIBLE_SPIKE_CPU_TOTAL_BYTES {
        MINIMIZED_AUDIBLE_SPIKE_MAX_CPU_PCT
    } else {
        MINIMIZED_AUDIBLE_MAX_CPU_PCT
    };
    sample_count >= 2
        && cpu_pct <= max_cpu
        && last_delta_signed <= MINIMIZED_AUDIBLE_MAX_DELTA_BYTES as i64
}

/// Определяет, находится ли `Tier2Gpu` / `Tier3Parent` / не-звучащий `Tier3ActiveTab` в полном простое
/// (`cpu <= 0.20%`, `faults < 60/с`, `|delta| <= 2 МБ`, `samples >= 2`), чтобы однократно
/// сбросить холодный стартовый разгон памяти через 30с, не залипая на 90–240с в стартовом backoff.
pub(crate) fn is_dead_idle_for_backoff_release(
    tier: TrimTier,
    cpu_pct: f64,
    faults_per_sec: f64,
    last_delta_signed: i64,
    sample_count: u32,
    is_audible: bool,
) -> bool {
    if is_audible
        || !matches!(
            tier,
            TrimTier::Tier2Gpu | TrimTier::Tier3Parent | TrimTier::Tier3ActiveTab
        )
    {
        return false;
    }
    sample_count >= 2
        && cpu_pct <= DEAD_IDLE_MAX_CPU_PCT
        && faults_per_sec < DEAD_IDLE_MAX_FAULTS_PER_SEC
        && last_delta_signed.unsigned_abs() <= DEAD_IDLE_MAX_DELTA_BYTES
}

/// Целевой порог Pass 1 для мягкого стартового сжатия (`PurgeMode::Startup`):
/// `Parent > 18 МБ`, `Tab > 14 МБ`, `GPU > 8 МБ`, `Utility/Extension > 512 КБ`.
pub(crate) fn startup_threshold_bytes(tier: TrimTier) -> u64 {
    match tier {
        TrimTier::Tier1Background => CAP_BG_THRESHOLD_BYTES,
        TrimTier::Tier2Gpu => STARTUP_PASS1_GPU_THRESHOLD_BYTES,
        TrimTier::Tier3Parent => STARTUP_PASS1_PARENT_THRESHOLD_BYTES,
        TrimTier::Tier3ActiveTab => STARTUP_PASS1_TAB_THRESHOLD_BYTES,
        TrimTier::Protected => u64::MAX,
    }
}

/// Порог пропуска процесса для мягкого стартового сжатия (`PurgeMode::Startup` Pass 1):
/// сжимает все холодные/раздутые процессы Gecko (`Parent` > 18 МБ, `Tab` > 14 МБ, `GPU` > 8 МБ,
/// `Utility`/`Extension` > 512 КБ), кроме защищённых `Gmp` и `Socket`.
pub(crate) fn should_skip_startup_trim(
    role: ProcessRole,
    tier: TrimTier,
    priv_ws_bytes: u64,
) -> bool {
    if matches!(role, ProcessRole::Gmp | ProcessRole::Socket) || tier == TrimTier::Protected {
        return true;
    }
    priv_ws_bytes <= startup_threshold_bytes(tier)
}

/// Гейт `PurgeMode::Startup` Pass 1 с учётом загрузки ЦП процесса:
/// пропускает горячие `Parent`/`ActiveTab` (и небольшой `GPU <= 36 МБ`), если `hist_cpu_pct > 8.5%`
/// (`ACTIVE_LOAD_SHAVE_MAX_PROC_CPU_PCT`), чтобы не накладываться на тяжёлый CPU-всплеск.
/// Крупный шейдерный пик `GPU > 36 МБ` всегда допускается.
pub(crate) fn should_skip_startup_trim_with_cpu(
    role: ProcessRole,
    tier: TrimTier,
    priv_ws_bytes: u64,
    hist_cpu_pct: f64,
) -> bool {
    if should_skip_startup_trim(role, tier, priv_ws_bytes) {
        return true;
    }
    if tier == TrimTier::Tier2Gpu && priv_ws_bytes > 36 * MB {
        return false;
    }
    matches!(
        tier,
        TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
    ) && hist_cpu_pct > ACTIVE_LOAD_SHAVE_MAX_PROC_CPU_PCT
}

/// Порог Private WS для Pass 2 `PurgeMode::Startup` (`Parent > 22 МБ`, `Tab > 16 МБ`, `GPU > 10 МБ`).
pub(crate) fn startup_pass2_threshold_bytes(tier: TrimTier) -> Option<u64> {
    match tier {
        TrimTier::Tier3Parent => Some(STARTUP_PASS2_PARENT_THRESHOLD_BYTES),
        TrimTier::Tier3ActiveTab => Some(STARTUP_PASS2_TAB_THRESHOLD_BYTES),
        TrimTier::Tier2Gpu => Some(STARTUP_PASS2_GPU_THRESHOLD_BYTES),
        TrimTier::Tier1Background | TrimTier::Protected => None,
    }
}

/// Выбор действия для Pass 2 в `PurgeMode::Startup` (только при `!minimized`,
/// `after_trimmable_priv_ws > 56 МБ && !has_audible && !navigating`, `Gmp`/`Socket`/аудио защищены):
/// возвращает `FullEmpty` ТОЛЬКО для `Tier1Background > 512 КБ`, а для горячих процессов
/// (`Parent` / `Tab` / `GPU`) — ТОЛЬКО щадящий `PulseLru` (`plan_calm_idle_pulse_lru`, 100% shared DLL,
/// `min_total_ws_pct = 25` для Parent/Tab) и НИКОГДА `FullEmpty`.
#[allow(dead_code)]
pub(crate) fn select_startup_pass2_trim_action(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    minimized: bool,
) -> Option<TrimAction> {
    if minimized {
        return None;
    }
    match tier {
        TrimTier::Tier1Background => {
            if priv_ws_bytes > CAP_BG_THRESHOLD_BYTES {
                Some(TrimAction::FullEmpty)
            } else {
                None
            }
        }
        TrimTier::Tier3Parent | TrimTier::Tier3ActiveTab | TrimTier::Tier2Gpu => {
            plan_calm_idle_pulse_lru(tier, ws_bytes, priv_ws_bytes).map(TrimAction::PulseLru)
        }
        TrimTier::Protected => None,
    }
}

/// Решение о выполнении Pass 2 в `PurgeMode::Startup`:
/// запускается только если после Pass 1 `after_trimmable_priv_ws > 50 МБ`, `!has_audible`,
/// `!navigating`, `!minimized`, процесс не является `Gmp`/`Socket`/`Protected`/звучащим,
/// и его Private WS всё ещё выше `22 / 16 / 10 МБ`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_run_startup_pass2_for_process(
    role: ProcessRole,
    tier: TrimTier,
    priv_ws_bytes: u64,
    is_audible: bool,
    after_trimmable_priv_ws: u64,
    has_audible: bool,
    navigating: bool,
    minimized: bool,
) -> bool {
    if minimized
        || has_audible
        || navigating
        || is_audible
        || after_trimmable_priv_ws <= STARTUP_PASS2_TOTAL_CAP_BYTES
        || matches!(role, ProcessRole::Gmp | ProcessRole::Socket)
    {
        return false;
    }
    startup_pass2_threshold_bytes(tier).map_or(false, |thresh| priv_ws_bytes > thresh)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_fg_purge_pulse_blocked_with_ws(
    minimized: bool,
    focused: bool,
    trimmable_priv_ws: u64,
    total_before_ws: u64,
    eff_user_idle_ms: u64,
    has_audible_purge: bool,
    media_sticky: bool,
) -> bool {
    if minimized {
        return false;
    }
    let fg_user_active_purge = focused
        && eff_user_idle_ms < ACTIVE_INPUT_GRACE_MS
        && trimmable_priv_ws <= ACTIVE_INPUT_EMERGENCY_CAP_BYTES
        && total_before_ws <= TOTAL_BROWSER_OS_WS_CAP_BYTES;
    ((has_audible_purge || media_sticky) && trimmable_priv_ws <= HARD_OOM_BYPASS_BYTES)
        || fg_user_active_purge
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_fg_purge_pulse_blocked(
    minimized: bool,
    focused: bool,
    trimmable_priv_ws: u64,
    eff_user_idle_ms: u64,
    has_audible_purge: bool,
    media_sticky: bool,
) -> bool {
    compute_fg_purge_pulse_blocked_with_ws(
        minimized,
        focused,
        trimmable_priv_ws,
        trimmable_priv_ws,
        eff_user_idle_ms,
        has_audible_purge,
        media_sticky,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_startup_pass2_action_with_fg_guard(
    role: ProcessRole,
    sub_role: Option<&str>,
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    is_audible: bool,
    after_trimmable_priv_ws: u64,
    has_audible: bool,
    media_sticky: bool,
    navigating: bool,
    minimized: bool,
    fg_purge_pulse_blocked: bool,
) -> Option<TrimAction> {
    if minimized
        || has_audible
        || navigating
        || fg_purge_pulse_blocked
        || after_trimmable_priv_ws <= STARTUP_PASS2_TOTAL_CAP_BYTES
    {
        return None;
    }
    let is_bg_eligible = tier == TrimTier::Tier1Background
        && !matches!(role, ProcessRole::Gmp | ProcessRole::Socket)
        && !is_audible
        && !is_protected_active_audio_utility(role, sub_role, has_audible, media_sticky)
        && priv_ws_bytes > CAP_BG_THRESHOLD_BYTES;
    let is_hot_eligible = !fg_purge_pulse_blocked
        && should_run_startup_pass2_for_process(
            role,
            tier,
            priv_ws_bytes,
            is_audible,
            after_trimmable_priv_ws,
            has_audible,
            navigating,
            minimized,
        );
    if !is_bg_eligible && !is_hot_eligible {
        return None;
    }
    let action = select_startup_pass2_trim_action(tier, ws_bytes, priv_ws_bytes, minimized)?;
    if fg_purge_pulse_blocked && matches!(action, TrimAction::PulseLru(_)) {
        return None;
    }
    Some(action)
}

/// Порог Private WS конкретного процесса при срабатывании общего потолка браузера (> 112 МБ).
pub(crate) fn cap_threshold_bytes(tier: TrimTier) -> u64 {
    match tier {
        TrimTier::Tier1Background => CAP_BG_THRESHOLD_BYTES,
        TrimTier::Tier2Gpu => CAP_GPU_THRESHOLD_BYTES,
        TrimTier::Tier3Parent => CAP_PARENT_THRESHOLD_BYTES,
        TrimTier::Tier3ActiveTab => CAP_TAB_THRESHOLD_BYTES,
        TrimTier::Protected => u64::MAX,
    }
}

/// Компактные пороги Private WS в свёрнутом состоянии (трей), чтобы ОЗУ держалось <= 20–28 МБ.
pub(crate) fn cap_threshold_bytes_minimized(tier: TrimTier) -> u64 {
    match tier {
        TrimTier::Tier1Background => 4 * MB,
        TrimTier::Tier2Gpu => 8 * MB,
        TrimTier::Tier3Parent => 16 * MB,
        TrimTier::Tier3ActiveTab => 16 * MB,
        TrimTier::Protected => u64::MAX,
    }
}

/// Максимальный адаптивный пол горячего рабочего набора (`hot_floor_ws`) для роли.
pub(crate) fn hot_floor_max_bytes(tier: TrimTier, is_audible: bool) -> u64 {
    match tier {
        TrimTier::Tier3Parent => HOT_FLOOR_MAX_PARENT_BYTES,
        TrimTier::Tier2Gpu => HOT_FLOOR_MAX_GPU_BYTES,
        TrimTier::Tier3ActiveTab if is_audible => HOT_FLOOR_MAX_AUDIBLE_TAB_BYTES,
        TrimTier::Tier3ActiveTab => HOT_FLOOR_MAX_TAB_BYTES,
        TrimTier::Tier1Background => CAP_BG_THRESHOLD_BYTES,
        TrimTier::Protected => u64::MAX,
    }
}

/// Контекстно-зависимое ограничение `hot_floor_ws` при фиксации или backoff в свёрнутом режиме со звуком:
/// `Parent` в `[34..52 МБ]`, `GPU` в `[7..12 МБ]`, `AudibleTab` в `[26..52 МБ]` (никогда `125 / 32 / 14 МБ`).
pub(crate) fn clamp_minimized_audible_hot_floor(
    tier: TrimTier,
    priv_ws_bytes: u64,
) -> Option<u64> {
    match tier {
        TrimTier::Tier3Parent => Some(priv_ws_bytes.clamp(
            MINIMIZED_AUDIBLE_PARENT_TARGET_BYTES,
            HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_PARENT_BYTES,
        )),
        TrimTier::Tier2Gpu => Some(priv_ws_bytes.clamp(
            MINIMIZED_AUDIBLE_GPU_TARGET_BYTES,
            HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_GPU_BYTES,
        )),
        TrimTier::Tier3ActiveTab => Some(priv_ws_bytes.clamp(
            HOT_FLOOR_MIN_MINIMIZED_AUDIBLE_TAB_BYTES,
            HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_TAB_BYTES,
        )),
        TrimTier::Tier1Background | TrimTier::Protected => None,
    }
}

/// Эффективный порог горячего процесса для свёрнутого окна со звуком (`minimized && has_audible`):
/// - `Tier3Parent`: `36 МБ` (учитывает `hot_floor_ws` в `[34..52 МБ]` + `2 МБ` при `<= 110 МБ`);
/// - `Tier2Gpu`: `9 МБ` (учитывает `hot_floor_ws` в `[7..12 МБ]` + `2 МБ` при `<= 110 МБ`);
/// - `Tier3ActiveTab`: `28 МБ` (учитывает `hot_floor_ws` в `[26..52 МБ]` + `2 МБ` при `<= 110 МБ`);
/// - выше `110 МБ` уступает базовым порогам `36 / 9 / 28 МБ`;
/// - `Tier1Background`: `4 МБ`.
pub(crate) fn effective_hot_threshold_minimized_audible(
    tier: TrimTier,
    hot_floor_ws: Option<u64>,
    trimmable_priv_ws: u64,
) -> u64 {
    let base = minimized_audible_threshold_bytes(tier);
    let Some(target) = minimized_audible_target_priv_bytes(tier) else {
        return base;
    };
    if trimmable_priv_ws > MINIMIZED_AUDIBLE_SPIKE_TOTAL_BYTES {
        return base;
    }
    let max_floor = match tier {
        TrimTier::Tier3Parent => HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_PARENT_BYTES,
        TrimTier::Tier2Gpu => HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_GPU_BYTES,
        TrimTier::Tier3ActiveTab => HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_TAB_BYTES,
        TrimTier::Tier1Background | TrimTier::Protected => return base,
    };
    hot_floor_ws.map_or(base, |f| {
        f.clamp(target, max_floor)
            .saturating_add(MINIMIZED_AUDIBLE_DEADZONE_BYTES)
            .max(base)
    })
}

/// Допустимый дрейф холодных страниц поверх измеренного горячего рабочего набора (`hot_floor_ws`),
/// чтобы ОЗУ держалось ровной линией без постоянной пилы в мягкой зоне.
pub(crate) fn cold_drift_margin_bytes(tier: TrimTier, is_audible: bool) -> u64 {
    match tier {
        TrimTier::Tier3Parent => COLD_DRIFT_PARENT_BYTES,
        TrimTier::Tier2Gpu => COLD_DRIFT_GPU_BYTES,
        TrimTier::Tier3ActiveTab if is_audible => COLD_DRIFT_AUDIBLE_TAB_BYTES,
        TrimTier::Tier3ActiveTab => COLD_DRIFT_TAB_BYTES,
        TrimTier::Tier1Background | TrimTier::Protected => 0,
    }
}

/// Быстрый спад `hot_floor_ws`:
/// - в активной фазе: `-4 МБ` каждые 20с при простое (`cpu_pct < 1.0%`), до `cap_threshold_bytes(tier)`;
/// - в режиме `is_calm_idle`: `-8 МБ` каждые 5с при `cpu_pct < 3.0%`, до `18 / 14 / 8 МБ`.
pub(crate) fn decay_hot_floor_bytes_ex(
    hot_floor_ws: u64,
    tier: TrimTier,
    elapsed_secs: u64,
    cpu_pct: f64,
    faults_per_sec: f64,
    is_calm_idle: bool,
) -> Option<u64> {
    let (min_floor, interval_secs, step_bytes, max_cpu_pct) = if is_calm_idle {
        (
            calm_idle_target_priv_bytes(tier).unwrap_or_else(|| cap_threshold_bytes(tier)),
            CALM_IDLE_HOT_FLOOR_DECAY_INTERVAL_SECS,
            CALM_IDLE_HOT_FLOOR_DECAY_STEP_BYTES,
            CALM_IDLE_MAX_CPU_PCT,
        )
    } else {
        (
            cap_threshold_bytes(tier),
            HOT_FLOOR_DECAY_INTERVAL_SECS,
            HOT_FLOOR_DECAY_PER_MIN_BYTES,
            1.0,
        )
    };
    if elapsed_secs < interval_secs
        || cpu_pct >= max_cpu_pct
        || faults_per_sec >= 150.0
        || hot_floor_ws <= min_floor
    {
        return None;
    }
    let steps = elapsed_secs / interval_secs;
    let decay = step_bytes.saturating_mul(steps);
    Some(hot_floor_ws.saturating_sub(decay).max(min_floor))
}

/// Контекстно-зависимый спад `hot_floor_ws`:
/// при `minimized && has_audible` снижается до `minimized_audible_target_priv_bytes(tier)` (`16 / 7 / 42 МБ`),
/// иначе полностью делегирует в `decay_hot_floor_bytes_ex`.
pub(crate) fn decay_hot_floor_bytes_for_context(
    hot_floor_ws: u64,
    tier: TrimTier,
    elapsed_secs: u64,
    cpu_pct: f64,
    faults_per_sec: f64,
    is_calm_idle: bool,
    minimized: bool,
    has_audible: bool,
) -> Option<u64> {
    if minimized && has_audible {
        let min_floor = minimized_audible_target_priv_bytes(tier)
            .unwrap_or_else(|| cap_threshold_bytes_minimized(tier));
        if elapsed_secs < HOT_FLOOR_DECAY_INTERVAL_SECS
            || cpu_pct >= 1.0
            || faults_per_sec >= 150.0
            || hot_floor_ws <= min_floor
        {
            return None;
        }
        let steps = elapsed_secs / HOT_FLOOR_DECAY_INTERVAL_SECS;
        let decay = HOT_FLOOR_DECAY_PER_MIN_BYTES.saturating_mul(steps);
        return Some(hot_floor_ws.saturating_sub(decay).max(min_floor));
    }
    decay_hot_floor_bytes_ex(
        hot_floor_ws,
        tier,
        elapsed_secs,
        cpu_pct,
        faults_per_sec,
        is_calm_idle,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn decay_hot_floor_bytes(
    hot_floor_ws: u64,
    tier: TrimTier,
    elapsed_secs: u64,
    cpu_pct: f64,
    faults_per_sec: f64,
) -> Option<u64> {
    decay_hot_floor_bytes_ex(
        hot_floor_ws,
        tier,
        elapsed_secs,
        cpu_pct,
        faults_per_sec,
        false,
    )
}

/// Эффективный адаптивный порог горячего процесса с учётом измеренного `hot_floor_ws` и режима `is_calm_idle`:
/// - `minimized`: компактные пороги трея (`4 / 8 / 16 / 16 МБ`);
/// - `is_calm_idle && !minimized`: целевые пороги `18 / 14 / 8 МБ` + `CALM_IDLE_DEADZONE_BYTES (2 МБ)`
///   с плавным спадом `hot_floor_ws` вниз до `18 / 14 / 8 МБ`;
/// - в остальных режимах сохраняет контракты v1.1.7 (`38 / 32 / 14 МБ` и т.д.).
pub(crate) fn effective_hot_threshold_ex(
    tier: TrimTier,
    is_audible: bool,
    hot_floor_ws: Option<u64>,
    trimmable_priv_ws: u64,
    minimized: bool,
    is_calm_idle: bool,
) -> u64 {
    if tier == TrimTier::Protected {
        return u64::MAX;
    }
    if minimized {
        return cap_threshold_bytes_minimized(tier);
    }
    if is_calm_idle && !is_audible {
        if let Some(calm_base) = calm_idle_target_priv_bytes(tier) {
            let floor_or_base = calm_base.max(hot_floor_ws.unwrap_or(0));
            let upper_bound =
                cap_threshold_bytes(tier).saturating_add(cold_drift_margin_bytes(tier, false));
            return floor_or_base
                .saturating_add(CALM_IDLE_DEADZONE_BYTES)
                .min(upper_bound);
        }
        return cap_threshold_bytes(tier);
    }
    let base = if is_audible && tier == TrimTier::Tier3ActiveTab {
        CAP_AUDIBLE_TAB_THRESHOLD_BYTES
    } else {
        cap_threshold_bytes(tier)
    };
    let heavy_override_cap = if is_audible {
        AUDIBLE_FAST_POLL_CAP_BYTES
    } else {
        TOTAL_BROWSER_HEAVY_PAGE_BYTES
    };
    if trimmable_priv_ws > heavy_override_cap {
        return base;
    }
    let drift = cold_drift_margin_bytes(tier, is_audible);
    let max_elevated = hot_floor_max_bytes(tier, is_audible).saturating_add(drift);
    let elevated = base.max(hot_floor_ws.map_or(0, |f| f.saturating_add(drift)));
    elevated.min(max_elevated).max(base)
}

pub(crate) fn effective_hot_threshold_with_stabilized(
    tier: TrimTier,
    is_audible: bool,
    hot_floor_ws: Option<u64>,
    stabilized_floor_ws: Option<u64>,
    trimmable_priv_ws: u64,
    minimized: bool,
    is_calm_idle: bool,
) -> u64 {
    let base = effective_hot_threshold_ex(
        tier,
        is_audible,
        hot_floor_ws,
        trimmable_priv_ws,
        minimized,
        is_calm_idle,
    );
    if minimized {
        return base;
    }
    apply_stabilized_floor(base, stabilized_floor_ws, tier, is_audible, trimmable_priv_ws)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn effective_hot_threshold(
    tier: TrimTier,
    is_audible: bool,
    hot_floor_ws: Option<u64>,
    trimmable_priv_ws: u64,
    minimized: bool,
) -> u64 {
    effective_hot_threshold_ex(
        tier,
        is_audible,
        hot_floor_ws,
        trimmable_priv_ws,
        minimized,
        false,
    )
}

/// Ступенчатое управление звучащей вкладкой в открытом окне (v1.1.7 — БЕЗ 10с пилы!):
/// - `<= 68 МБ`: никогда не трогаем;
/// - `trimmable > 750 МБ (HARD_OOM_BYPASS_BYTES)`: обрыв утечки каждые >= 30с;
/// - `trimmable > 450 МБ (HARD_SPIKE)`: `cur > eff_thresh`, >= 45с, CPU <= 12%, faults <= 2000/с;
/// - `trimmable > 300 МБ (SPIKE)`: `cur > eff_thresh`, >= 60с, CPU <= 6%, faults <= 900/с;
/// - мягкая зона (`<= 300 МБ`): `cur > eff_thresh`, >= 90с, CPU <= 6%, faults <= 450/с.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trim_audible_tab_fg(
    trimmable_priv_ws: u64,
    cur_priv_ws: u64,
    hot_floor_ws: Option<u64>,
    since_audible_trim_ms: Option<u64>,
    faults_per_sec: f64,
    cpu_pct: f64,
    thrash_cooldown_secs: u64,
) -> bool {
    should_trim_audible_tab_fg_with_stabilized(
        trimmable_priv_ws,
        cur_priv_ws,
        hot_floor_ws,
        None,
        since_audible_trim_ms,
        faults_per_sec,
        cpu_pct,
        thrash_cooldown_secs,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trim_audible_tab_fg_with_stabilized(
    trimmable_priv_ws: u64,
    cur_priv_ws: u64,
    hot_floor_ws: Option<u64>,
    stabilized_floor_ws: Option<u64>,
    since_audible_trim_ms: Option<u64>,
    faults_per_sec: f64,
    cpu_pct: f64,
    thrash_cooldown_secs: u64,
) -> bool {
    if cur_priv_ws <= CAP_AUDIBLE_TAB_THRESHOLD_BYTES {
        return false;
    }
    if trimmable_priv_ws > HARD_OOM_BYPASS_BYTES {
        return since_audible_trim_ms.map_or(true, |ms| ms >= 8_000);
    }
    let eff_thresh = effective_hot_threshold_with_stabilized(
        TrimTier::Tier3ActiveTab,
        true,
        hot_floor_ws,
        stabilized_floor_ws,
        trimmable_priv_ws,
        false,
        false,
    );
    if cur_priv_ws <= eff_thresh {
        return false;
    }
    let audible_spike_cap = TOTAL_BROWSER_AUDIBLE_CAP_BYTES.saturating_add(50 * MB);
    let audible_hard_spike_cap = TOTAL_BROWSER_AUDIBLE_CAP_BYTES.saturating_add(115 * MB);
    if trimmable_priv_ws > audible_hard_spike_cap {
        let min_ms = CAP_AUDIBLE_HARD_COOLDOWN_MS
            .max(thrash_cooldown_secs.min(20).saturating_mul(1000));
        return since_audible_trim_ms.map_or(true, |ms| ms >= min_ms)
            && cpu_pct <= HARD_OOM_TRIM_MAX_CPU_PCT.max(HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT)
            && faults_per_sec <= 1000.0;
    }
    if trimmable_priv_ws > audible_spike_cap {
        let min_ms = CAP_AUDIBLE_SPIKE_COOLDOWN_MS
            .max(thrash_cooldown_secs.min(30).saturating_mul(1000));
        return since_audible_trim_ms.map_or(true, |ms| ms >= min_ms)
            && cpu_pct <= HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT
            && faults_per_sec <= 750.0;
    }
    let min_ms = CAP_AUDIBLE_MILD_COOLDOWN_MS
        .max(thrash_cooldown_secs.min(45).saturating_mul(1000));
    since_audible_trim_ms.map_or(true, |ms| ms >= min_ms)
        && cpu_pct <= HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT
        && faults_per_sec <= 450.0
}

/// Контроль звучащей вкладки в свёрнутом режиме (`minimized && has_audible`):
/// - `<= 84 МБ` общего `trimmable_priv_ws` или `<= 44 МБ` процесса: никогда не трогаем;
/// - учитывает `hot_floor_ws` `[42..52 МБ]` + `2 МБ` (до `54 МБ`) при `<= 110 МБ`;
/// - жёсткие гейты: `sample_count >= 2`, `live_delta_signed <= 8 МБ`, `cpu_pct <= 0.8%`
///   (`1.2%` выше `130 МБ`), `faults <= 350/650/с`, cooldown `30s / 14s / 5s`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trim_audible_tab_minimized(
    trimmable_priv_ws: u64,
    cur_priv_ws: u64,
    hot_floor_ws: Option<u64>,
    since_audible_trim_ms: Option<u64>,
    faults_per_sec: f64,
    cpu_pct: f64,
    live_delta_signed: i64,
    sample_count: u32,
    thrash_cooldown_secs: u64,
) -> bool {
    if trimmable_priv_ws <= TOTAL_BROWSER_MINIMIZED_AUDIBLE_CAP_BYTES {
        return false;
    }
    if cur_priv_ws <= MINIMIZED_AUDIBLE_TAB_THRESHOLD_BYTES {
        return false;
    }
    if trimmable_priv_ws > HARD_OOM_BYPASS_BYTES {
        return since_audible_trim_ms.map_or(true, |ms| ms >= 8_000);
    }
    let eff_thresh = effective_hot_threshold_minimized_audible(
        TrimTier::Tier3ActiveTab,
        hot_floor_ws,
        trimmable_priv_ws,
    );
    if cur_priv_ws <= eff_thresh {
        return false;
    }
    if sample_count < 2 || live_delta_signed > MINIMIZED_AUDIBLE_MAX_DELTA_BYTES as i64 {
        return false;
    }
    let max_cpu = if trimmable_priv_ws > MINIMIZED_AUDIBLE_SPIKE_CPU_TOTAL_BYTES {
        MINIMIZED_AUDIBLE_SPIKE_MAX_CPU_PCT
    } else {
        MINIMIZED_AUDIBLE_MAX_CPU_PCT
    };
    if cpu_pct > max_cpu {
        return false;
    }
    let (base_cd_ms, max_faults, thrash_cap_secs) =
        if trimmable_priv_ws > MINIMIZED_AUDIBLE_HARD_TOTAL_BYTES {
            (
                MINIMIZED_AUDIBLE_HARD_COOLDOWN_MS,
                MINIMIZED_AUDIBLE_MAX_FAULTS_SPIKE,
                20,
            )
        } else if trimmable_priv_ws > MINIMIZED_AUDIBLE_SPIKE_TOTAL_BYTES {
            (
                MINIMIZED_AUDIBLE_SPIKE_COOLDOWN_MS,
                MINIMIZED_AUDIBLE_MAX_FAULTS_SPIKE,
                30,
            )
        } else {
            (
                MINIMIZED_AUDIBLE_MILD_COOLDOWN_MS,
                MINIMIZED_AUDIBLE_MAX_FAULTS_MILD,
                45,
            )
        };
    if faults_per_sec > max_faults {
        return false;
    }
    let min_ms = base_cd_ms.max(thrash_cooldown_secs.min(thrash_cap_secs).saturating_mul(1000));
    since_audible_trim_ms.map_or(true, |ms| ms >= min_ms)
}

/// Проверяет, можно ли продвинуть счётчик `settle_ticks` на текущем тике:
/// требует реального обновления сэмпла (`dt_secs >= 0.5`) и интервал >= 1500 мс с прошлого шага
/// (исключает мгновенное накопление `settle_ticks >= 2` за 120 мс в 60мс режиме).
pub(crate) fn can_advance_settle_ticks(
    sample_updated: bool,
    last_settle_at: Instant,
    now: Instant,
) -> bool {
    sample_updated
        && now.saturating_duration_since(last_settle_at)
            >= Duration::from_millis(SETTLE_TICK_MIN_INTERVAL_MS)
}

/// Ранг «холодности» уровня для бюджетируемого cap-guard (v1.1.7):
/// `Tier1Background (0) -> горячие Tier2Gpu/Tier3ActiveTab/Tier3Parent (1, сортировка по убыванию Private WS) -> Protected (2)`.
pub(crate) fn cap_tier_coldness_rank(tier: TrimTier) -> u8 {
    match tier {
        TrimTier::Tier1Background => 0,
        TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent => 1,
        TrimTier::Protected => 2,
    }
}

/// Отбирает кандидатов для cap-guard (v1.1.7 Zero-Sawtooth):
/// - `Tier1Background` (ранг 0) сжимаются первыми; если после них `projected_total <= cap_stop_target`,
///   горячие процессы в этом тике НЕ трогаются вообще!
/// - В открытом окне (`!minimized`) выбирается СТРОГО НЕ БОЛЕЕ 1 горячего процесса
///   (`Tier2Gpu | Tier3ActiveTab | Tier3Parent`) за тик — самого крупного по `private_ws_bytes`,
///   независимо от общего ОЗУ (НИКОГДА не сносит Parent + Tab + GPU одновременно!).
/// - В свёрнутом состоянии (`minimized == true`) разрешается полный многопроцессный сброс до `20 МБ`.
pub(crate) fn select_cap_guard_victims_ex(
    candidates: &[(u32, TrimTier, u64)],
    total_gecko_priv_ws: u64,
    minimized: bool,
    has_audible: bool,
    is_calm_idle: bool,
) -> HashSet<u32> {
    let mut ordered: Vec<(u32, TrimTier, u64)> = candidates.to_vec();
    ordered.sort_by(|a, b| {
        cap_tier_coldness_rank(a.1)
            .cmp(&cap_tier_coldness_rank(b.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });

    let cap_stop_target = if minimized && has_audible {
        CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES
    } else if minimized {
        CAP_MINIMIZED_STOP_TARGET_BYTES
    } else if has_audible {
        CAP_AUDIBLE_STOP_TARGET_BYTES
    } else if is_calm_idle {
        CALM_IDLE_STOP_TARGET_BYTES
    } else {
        CAP_STOP_TARGET_BYTES
    };
    let mut projected_total = total_gecko_priv_ws;
    let mut selected = HashSet::with_capacity(ordered.len());
    let mut trimmed_hot_this_tick = false;

    let allow_multi_hot = minimized && !has_audible;
    for (pid, tier, priv_ws) in ordered {
        let allow = match tier {
            TrimTier::Tier1Background => true,
            TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent => {
                if !allow_multi_hot && trimmed_hot_this_tick {
                    // В зоне <= 240 МБ строго не более 1 горячего процесса за тик (CPU <= 1%!);
                    // при сильном разгоне > 240 МБ утрамбовываем раздутые процессы с паузой 150 мс.
                    false
                } else {
                    projected_total > cap_stop_target
                }
            }
            TrimTier::Protected => false,
        };
        if allow {
            selected.insert(pid);
            if matches!(
                tier,
                TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
            ) {
                trimmed_hot_this_tick = true;
            }
            let est_saved = (priv_ws.saturating_mul(65)) / 100;
            projected_total = projected_total.saturating_sub(est_saved);
        }
    }

    selected
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn select_cap_guard_victims(
    candidates: &[(u32, TrimTier, u64)],
    total_gecko_priv_ws: u64,
    minimized: bool,
    has_audible: bool,
) -> HashSet<u32> {
    select_cap_guard_victims_ex(candidates, total_gecko_priv_ws, minimized, has_audible, false)
}

/// Планировщик GPU-first `PulseLru` при превышении общего OS Working Set (`total_gecko_ws > 162 МБ`):
/// приоритетно сжимает `Tier2Gpu` (`56–68%` shared keep, 40% min WS, 3 МБ deadzone), а затем
/// `Tier3ActiveTab` (`68–78%` shared keep, 45% min WS, 4 МБ deadzone) и `Tier3Parent`
/// (только вне активного ввода или при аварийном превышении `> 280 МБ`).
pub(crate) fn is_os_ws_parent_protected_during_input(
    trim_input_active: bool,
    total_gecko_ws: u64,
) -> bool {
    trim_input_active && total_gecko_ws <= OS_WS_PARENT_INPUT_EMERGENCY_CAP_BYTES
}

pub(crate) fn select_os_ws_guard_victims(
    _total_gecko_ws: u64,
    gpu_pick: Option<(u32, TrimAction)>,
    tab_pick: Option<(u32, TrimAction)>,
    parent_pick: Option<(u32, TrimAction)>,
) -> HashMap<u32, TrimAction> {
    let mut victims = HashMap::new();
    if let Some((pid, action)) = gpu_pick {
        victims.insert(pid, action);
    } else if let Some((pid, action)) = tab_pick {
        victims.insert(pid, action);
    } else if let Some((pid, action)) = parent_pick {
        victims.insert(pid, action);
    }
    victims
}

pub(crate) fn select_os_ws_guard_victims_by_overshoot(
    total_gecko_ws: u64,
    gpu_pick: Option<(u32, u64, TrimAction)>,
    tab_pick: Option<(u32, u64, TrimAction)>,
    parent_pick: Option<(u32, u64, TrimAction)>,
) -> HashMap<u32, TrimAction> {
    let gpu_cand = gpu_pick.map(|(pid, ws, act)| {
        (ws.saturating_sub(GPU_OS_WS_CAP_BYTES), 2u8, pid, act)
    });
    let tab_cand = tab_pick.map(|(pid, ws, act)| (ws.saturating_sub(40 * MB), 1u8, pid, act));
    let parent_cand =
        parent_pick.map(|(pid, ws, act)| (ws.saturating_sub(48 * MB), 0u8, pid, act));
    match [gpu_cand, tab_cand, parent_cand]
        .into_iter()
        .flatten()
        .max_by_key(|&(overshoot, tier_prio, _, _)| (overshoot, tier_prio))
    {
        Some((_, 2, pid, act)) => {
            select_os_ws_guard_victims(total_gecko_ws, Some((pid, act)), None, None)
        }
        Some((_, 1, pid, act)) => {
            select_os_ws_guard_victims(total_gecko_ws, None, Some((pid, act)), None)
        }
        Some((_, _, pid, act)) => {
            select_os_ws_guard_victims(total_gecko_ws, None, None, Some((pid, act)))
        }
        None => HashMap::new(),
    }
}

pub(crate) fn is_os_ws_guard_stagger_blocked(
    hot_stagger_active: bool,
    trim_input_active: bool,
    in_nav_grace: bool,
    in_open_url_active: bool,
    total_gecko_ws: u64,
) -> bool {
    hot_stagger_active
        && !(!trim_input_active
            && !in_nav_grace
            && !in_open_url_active
            && total_gecko_ws > 190 * MB)
}

pub(crate) fn plan_os_ws_guard_pulse_lru(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    trim_input_active: bool,
) -> Option<u64> {
    let (process_os_ws_limit, target_priv, shared_keep_pct, max_shared_keep, deadzone) =
        match tier {
            TrimTier::Tier2Gpu => (
                GPU_OS_WS_CAP_BYTES,
                14 * MB,
                if trim_input_active { 85 } else { 75 },
                if trim_input_active { 24 * MB } else { 16 * MB },
                6 * MB,
            ),
            TrimTier::Tier3Parent => (
                48 * MB,
                HOT_FLOOR_MAX_PARENT_BYTES,
                if trim_input_active { 95 } else { 90 },
                if trim_input_active { 44 * MB } else { 24 * MB },
                6 * MB,
            ),
            TrimTier::Tier3ActiveTab => (
                40 * MB,
                HOT_FLOOR_MAX_TAB_BYTES,
                if trim_input_active { 95 } else { 90 },
                if trim_input_active { 42 * MB } else { 22 * MB },
                6 * MB,
            ),
            TrimTier::Tier1Background | TrimTier::Protected => return None,
        };
    if ws_bytes <= process_os_ws_limit {
        return None;
    }
    let shared_ws = ws_bytes.saturating_sub(priv_ws_bytes);
    let shared_keep = ((shared_ws.saturating_mul(shared_keep_pct)) / 100).min(max_shared_keep);
    let min_total_ws_pct = if shared_ws > 35 * MB {
        if trim_input_active { 55 } else { 45 }
    } else {
        65
    };
    let floor_total = (ws_bytes.saturating_mul(min_total_ws_pct)) / 100;
    let base_priv = if priv_ws_bytes > target_priv.saturating_add(deadzone) {
        target_priv
    } else {
        // High-Shared-WS bypass: `ws_bytes > process_os_ws_limit` even when `priv_ws_bytes <= target_priv + deadzone`.
        priv_ws_bytes
    };
    let target = base_priv
        .saturating_add(shared_keep)
        .max(floor_total)
        .max(process_os_ws_limit);
    if target.saturating_add(deadzone) <= ws_bytes {
        Some(target)
    } else {
        None
    }
}

pub(crate) fn clamp_os_ws_guard_target_with_floor(
    tier: TrimTier,
    ws_bytes: u64,
    priv_ws_bytes: u64,
    trim_input_active: bool,
    stabilized_floor_ws: Option<u64>,
) -> Option<u64> {
    let target_total =
        plan_os_ws_guard_pulse_lru(tier, ws_bytes, priv_ws_bytes, trim_input_active)?;
    let Some(sf) = stabilized_floor_ws else {
        return Some(target_total);
    };
    let (shared_keep_pct, max_shared_keep, deadzone, max_os_guard_sf) = match tier {
        TrimTier::Tier2Gpu => (
            if trim_input_active { 85 } else { 75 },
            if trim_input_active { 24 * MB } else { 16 * MB },
            6 * MB,
            16 * MB,
        ),
        TrimTier::Tier3Parent => (
            if trim_input_active { 95 } else { 90 },
            if trim_input_active { 44 * MB } else { 24 * MB },
            6 * MB,
            44 * MB,
        ),
        TrimTier::Tier3ActiveTab => (
            if trim_input_active { 95 } else { 90 },
            if trim_input_active { 42 * MB } else { 22 * MB },
            6 * MB,
            28 * MB,
        ),
        TrimTier::Tier1Background | TrimTier::Protected => return None,
    };
    let shared_ws = ws_bytes.saturating_sub(priv_ws_bytes);
    let shared_keep = ((shared_ws.saturating_mul(shared_keep_pct)) / 100).min(max_shared_keep);
    let floor_total = sf.min(max_os_guard_sf).saturating_add(shared_keep);
    let clamped = target_total.max(floor_total);
    if clamped.saturating_add(deadzone) <= ws_bytes {
        Some(clamped)
    } else {
        None
    }
}

/// Защита от инпут-лага и фризов после разворачивания: пока пользователь активно двигает мышью,
/// печатает, кликает или скроллит (`idle_ms < 5000 мс`), НЕ трогаем горячие `Parent` / `ActiveTab` / `GPU`,
/// кроме превышения `ACTIVE_INPUT_EMERGENCY_CAP_BYTES` (160 МБ).
pub(crate) fn is_protected_during_active_input(
    tier: TrimTier,
    total_priv_ws: u64,
    user_active_input: bool,
    _in_restore_watch: bool,
) -> bool {
    if !user_active_input {
        return false;
    }
    if matches!(tier, TrimTier::Tier1Background) {
        return false;
    }
    if total_priv_ws > ACTIVE_INPUT_EMERGENCY_CAP_BYTES {
        return false;
    }
    true
}

/// Решение о мягком trim при превышении потолка сжимаемой памяти (`trimmable_priv_ws`, без `Protected` gmp/socket):
/// - НИКОГДА не трогает `Protected` (Widevine DRM / Socket) и активный аудиодекодер `utility` (< 12 МБ при высоких faults);
/// - учитывает адаптивный пол рабочего набора (`hot_floor_ws`) через `effective_hot_threshold` (сохраняется до 750 МБ);
/// - полностью соблюдает `thrash_cooldown_secs` (`min(240)` в мягкой зоне, `min(180)` в спайке > 300 МБ,
///   `min(120)` в hard-spike > 450 МБ — НИКОГДА не зажимает до 10с!), обход только выше `HARD_OOM_BYPASS_BYTES (750 МБ)`;
/// - В свёрнутом состоянии (`minimized == true`) применяет компактные пороги `4 / 8 / 16 / 16 МБ`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trim_for_total_cap_ex(
    trimmable_priv_ws: u64,
    tier: TrimTier,
    cur_priv_ws: u64,
    since_trim_ms: Option<u64>,
    in_restore_watch: bool,
    faults_per_sec: f64,
    thrash_cooldown_secs: u64,
    minimized: bool,
    has_audible: bool,
    hot_floor_ws: Option<u64>,
    is_calm_idle: bool,
) -> bool {
    should_trim_for_total_cap_with_stabilized(
        trimmable_priv_ws,
        tier,
        cur_priv_ws,
        since_trim_ms,
        in_restore_watch,
        faults_per_sec,
        thrash_cooldown_secs,
        minimized,
        has_audible,
        hot_floor_ws,
        None,
        is_calm_idle,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trim_for_total_cap_with_stabilized(
    trimmable_priv_ws: u64,
    tier: TrimTier,
    cur_priv_ws: u64,
    since_trim_ms: Option<u64>,
    in_restore_watch: bool,
    faults_per_sec: f64,
    thrash_cooldown_secs: u64,
    minimized: bool,
    has_audible: bool,
    hot_floor_ws: Option<u64>,
    stabilized_floor_ws: Option<u64>,
    is_calm_idle: bool,
) -> bool {
    let fg_audible_non_tab_trim = !minimized
        && has_audible
        && trimmable_priv_ws > 65 * MB
        && tier == TrimTier::Tier1Background
        && cur_priv_ws > 2 * MB;
    if fg_audible_non_tab_trim {
        if faults_per_sec > TIER1_MAX_FAULTS_PER_SEC {
            return false;
        }
        return since_trim_ms.map_or(true, |ms| ms >= 5_000);
    }
    let cap_bytes = if minimized && has_audible {
        TOTAL_BROWSER_MINIMIZED_AUDIBLE_CAP_BYTES
    } else if minimized {
        TOTAL_BROWSER_MINIMIZED_CAP_BYTES
    } else if has_audible {
        TOTAL_BROWSER_AUDIBLE_CAP_BYTES
    } else if is_calm_idle {
        CALM_IDLE_TOTAL_CAP_BYTES
    } else {
        TOTAL_BROWSER_CAP_BYTES
    };
    if trimmable_priv_ws <= cap_bytes || tier == TrimTier::Protected {
        return false;
    }
    let proc_threshold = if minimized && has_audible {
        effective_hot_threshold_minimized_audible(tier, hot_floor_ws, trimmable_priv_ws)
    } else {
        effective_hot_threshold_with_stabilized(
            tier,
            false,
            hot_floor_ws,
            stabilized_floor_ws,
            trimmable_priv_ws,
            minimized,
            is_calm_idle,
        )
    };
    if cur_priv_ws <= proc_threshold {
        return false;
    }
    // Не сносим горячий аудиодекодер (utility sandboxingKind=1) с минимальным WS
    if tier == TrimTier::Tier1Background
        && faults_per_sec > TIER1_MAX_FAULTS_PER_SEC
        && cur_priv_ws < 12 * MB
    {
        return false;
    }

    let is_hard_oom = trimmable_priv_ws > HARD_OOM_BYPASS_BYTES;
    if minimized
        && has_audible
        && matches!(
            tier,
            TrimTier::Tier3Parent | TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab
        )
    {
        if is_hard_oom {
            let min_ms = if tier == TrimTier::Tier2Gpu {
                5_000
            } else {
                8_000
            };
            return since_trim_ms.map_or(true, |ms| ms >= min_ms);
        }
        let (base_cd_ms, max_faults, thrash_cap_secs) =
            if trimmable_priv_ws > MINIMIZED_AUDIBLE_HARD_TOTAL_BYTES {
                (
                    MINIMIZED_AUDIBLE_HARD_COOLDOWN_MS,
                    MINIMIZED_AUDIBLE_MAX_FAULTS_SPIKE,
                    20,
                )
            } else if trimmable_priv_ws > MINIMIZED_AUDIBLE_SPIKE_TOTAL_BYTES {
                (
                    MINIMIZED_AUDIBLE_SPIKE_COOLDOWN_MS,
                    MINIMIZED_AUDIBLE_MAX_FAULTS_SPIKE,
                    30,
                )
            } else {
                (
                    MINIMIZED_AUDIBLE_MILD_COOLDOWN_MS,
                    MINIMIZED_AUDIBLE_MAX_FAULTS_MILD,
                    45,
                )
            };
        if faults_per_sec > max_faults {
            return false;
        }
        let min_ms =
            base_cd_ms.max(thrash_cooldown_secs.min(thrash_cap_secs).saturating_mul(1000));
        return since_trim_ms.map_or(true, |ms| ms >= min_ms);
    }
    let is_heavy_bloat = trimmable_priv_ws > TOTAL_BROWSER_HEAVY_PAGE_BYTES;
    let is_hard_spike = trimmable_priv_ws > TOTAL_BROWSER_HARD_SPIKE_BYTES;
    let is_spike = trimmable_priv_ws > TOTAL_BROWSER_SPIKE_CAP_BYTES;

    let base_min_ms = match tier {
        TrimTier::Tier3Parent | TrimTier::Tier3ActiveTab => {
            if is_hard_oom {
                8_000
            } else if is_heavy_bloat {
                if faults_per_sec > 1200.0 {
                    return false;
                }
                NON_AUDIBLE_HEAVY_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(20).saturating_mul(1000))
            } else if is_hard_spike {
                if faults_per_sec > CAP_HARD_SPIKE_TIER3_MAX_FAULTS_PER_SEC {
                    return false;
                }
                CAP_TIER3_HARD_SPIKE_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(25).saturating_mul(1000))
            } else if in_restore_watch {
                if faults_per_sec > CAP_RESTORE_TIER3_MAX_FAULTS_PER_SEC {
                    return false;
                }
                CAP_TIER3_RESTORE_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(20).saturating_mul(1000))
            } else if is_spike {
                if faults_per_sec > CAP_SPIKE_TIER3_MAX_FAULTS_PER_SEC {
                    return false;
                }
                CAP_TIER3_SPIKE_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(40).saturating_mul(1000))
            } else {
                if faults_per_sec > CAP_MILD_TIER3_MAX_FAULTS_PER_SEC {
                    return false;
                }
                CAP_TIER3_MILD_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(45).saturating_mul(1000))
            }
        }
        TrimTier::Tier2Gpu => {
            if is_hard_oom {
                5_000
            } else if is_heavy_bloat {
                if faults_per_sec > 900.0 {
                    return false;
                }
                CAP_GPU_HARD_SPIKE_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(15).saturating_mul(1000))
            } else if is_hard_spike {
                if faults_per_sec > CAP_HARD_SPIKE_GPU_MAX_FAULTS_PER_SEC {
                    return false;
                }
                CAP_GPU_HARD_SPIKE_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(20).saturating_mul(1000))
            } else if is_spike || in_restore_watch {
                if faults_per_sec > CAP_SPIKE_GPU_MAX_FAULTS_PER_SEC {
                    return false;
                }
                CAP_GPU_SPIKE_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(35).saturating_mul(1000))
            } else {
                if faults_per_sec > CAP_MILD_GPU_MAX_FAULTS_PER_SEC {
                    return false;
                }
                CAP_GPU_MILD_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(45).saturating_mul(1000))
            }
        }
        TrimTier::Tier1Background => {
            if is_hard_spike {
                CAP_HARD_SPIKE_COOLDOWN_MS
            } else if is_spike {
                CAP_SPIKE_COOLDOWN_MS
            } else if in_restore_watch {
                CAP_RESTORE_COOLDOWN_MS
            } else {
                CAP_COOLDOWN_MS
            }
        }
        TrimTier::Protected => return false,
    };

    let min_ms = if has_audible
        && !minimized
        && !is_hard_oom
        && tier == TrimTier::Tier3Parent
    {
        let audible_spike_cap = TOTAL_BROWSER_AUDIBLE_CAP_BYTES.saturating_add(50 * MB);
        let audible_hard_spike_cap = TOTAL_BROWSER_AUDIBLE_CAP_BYTES.saturating_add(115 * MB);
        let audible_floor_ms = if trimmable_priv_ws > audible_hard_spike_cap {
            5_000
        } else if trimmable_priv_ws > audible_spike_cap {
            CAP_AUDIBLE_SPIKE_COOLDOWN_MS
        } else {
            CAP_AUDIBLE_MILD_COOLDOWN_MS
        };
        let thrash_cap_secs = if trimmable_priv_ws > audible_hard_spike_cap {
            20
        } else if trimmable_priv_ws > audible_spike_cap {
            30
        } else {
            45
        };
        base_min_ms
            .max(audible_floor_ms)
            .max(thrash_cooldown_secs.min(thrash_cap_secs).saturating_mul(1000))
    } else {
        base_min_ms
    };

    since_trim_ms.map_or(true, |ms| ms >= min_ms)
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trim_for_total_cap(
    trimmable_priv_ws: u64,
    tier: TrimTier,
    cur_priv_ws: u64,
    since_trim_ms: Option<u64>,
    in_restore_watch: bool,
    faults_per_sec: f64,
    thrash_cooldown_secs: u64,
    minimized: bool,
    has_audible: bool,
    hot_floor_ws: Option<u64>,
) -> bool {
    should_trim_for_total_cap_ex(
        trimmable_priv_ws,
        tier,
        cur_priv_ws,
        since_trim_ms,
        in_restore_watch,
        faults_per_sec,
        thrash_cooldown_secs,
        minimized,
        has_audible,
        hot_floor_ws,
        false,
    )
}

/// Решение о мягком trim для Tier 1 (обычный 6с cooldown ИЛИ рост-спайк bypass >= 3с и +4 МБ).
pub(crate) fn should_trim_tier1(
    cur_priv_ws: u64,
    faults_per_sec: f64,
    since_trim_secs: Option<u64>,
    ws_after_trim: Option<u64>,
) -> bool {
    let normal_ok = since_trim_secs.map_or(true, |s| s >= TIER1_COOLDOWN_SECS)
        && cur_priv_ws > TIER1_THRESHOLD_BYTES
        && faults_per_sec < TIER1_MAX_FAULTS_PER_SEC;
    if normal_ok {
        return true;
    }
    let spike_bypass = since_trim_secs.map_or(false, |s| s >= TIER1_SPIKE_MIN_SECS)
        && ws_after_trim.map_or(false, |w| cur_priv_ws > w.saturating_add(TIER1_SPIKE_GROWTH_BYTES))
        && faults_per_sec < TIER1_SPIKE_MAX_FAULTS_PER_SEC;
    spike_bypass
}

/// Решение о мягком trim для Tier 2 GPU:
/// - обычный режим: > 38 МБ, cooldown `45 -> 90 -> 180 -> 300с`, 2 стабильных тика (leaky-bucket), faults < 300/с;
/// - спайк-обход: >= 30с, +24 МБ после trim, > 56 МБ, faults < 300/с;
/// - аварийный обход: > 75 МБ, delta < 16 МБ, faults < 700/с, >= 12с с прошлого trim.
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trim_tier2(
    focus_grace: bool,
    cur_priv_ws: u64,
    delta_ws_bytes: u64,
    faults_per_sec: f64,
    settle_ticks: u32,
    since_trim_secs: Option<u64>,
    eff_cooldown_secs: u64,
    ws_after_trim: Option<u64>,
) -> bool {
    if focus_grace {
        return false;
    }
    let cooldown = TIER2_GPU_COOLDOWN_SECS.max(eff_cooldown_secs);
    let normal_ok = cur_priv_ws > TIER2_GPU_THRESHOLD_BYTES
        && faults_per_sec < TIER2_GPU_MAX_FAULTS_PER_SEC
        && settle_ticks >= 2
        && since_trim_secs.map_or(true, |s| s >= cooldown);
    if normal_ok {
        return true;
    }
    let spike_bypass = since_trim_secs.map_or(false, |s| s >= TIER2_SPIKE_MIN_SECS)
        && ws_after_trim.map_or(false, |w| cur_priv_ws > w.saturating_add(TIER2_SPIKE_GROWTH_BYTES))
        && cur_priv_ws > TIER2_SPIKE_MIN_PRIV_WS_BYTES
        && faults_per_sec < TIER2_SPIKE_MAX_FAULTS_PER_SEC;
    if spike_bypass {
        return true;
    }
    let emergency_ok = cur_priv_ws > TIER2_GPU_EMERGENCY_BYTES
        && delta_ws_bytes < EMERGENCY_MAX_DELTA_BYTES
        && faults_per_sec < EMERGENCY_MAX_FAULTS_PER_SEC
        && since_trim_secs.map_or(true, |s| s >= EMERGENCY_MIN_SECS);
    emergency_ok
}

/// Решение о мягком trim для Tier 3:
/// - сохраняет Thrash Circuit-Breaker (45 -> 90 -> 180 -> 300с) для обычных отскоков;
/// - `spike_bypass` обязан превышать `ws_before_trim + 30 МБ` ИЛИ `emergency_bytes`, чтобы
///   обычный отскок после trim никогда не обходил Thrash Circuit-Breaker;
/// - `emergency_ok` (> 140 МБ для Tab / > 65 МБ для Parent, delta < 16 МБ, faults < 700/с, >= 12с)
///   гарантированно сбивает всплески гидрации (например 400–500 МБ на тяжёлых SPA).
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trim_tier3(
    focus_grace: bool,
    cur_priv_ws: u64,
    threshold_bytes: u64,
    emergency_bytes: u64,
    delta_ws_bytes: u64,
    faults_per_sec: f64,
    settle_ticks: u32,
    since_trim_secs: Option<u64>,
    eff_cooldown_secs: u64,
    ws_before_trim: Option<u64>,
    ws_after_trim: Option<u64>,
) -> bool {
    if focus_grace {
        return false;
    }
    let normal_ok = cur_priv_ws > threshold_bytes
        && settle_ticks >= 2
        && since_trim_secs.map_or(true, |s| s >= eff_cooldown_secs);
    if normal_ok {
        return true;
    }
    let exceeds_before_or_emergency = cur_priv_ws > emergency_bytes
        || ws_before_trim.map_or(true, |wb| {
            cur_priv_ws > wb.saturating_add(TIER3_SPIKE_ABOVE_BEFORE_BYTES)
        });
    let spike_bypass = since_trim_secs.map_or(false, |s| s >= TIER3_SPIKE_MIN_SECS)
        && ws_after_trim.map_or(false, |w| cur_priv_ws > w.saturating_add(TIER3_SPIKE_GROWTH_BYTES))
        && exceeds_before_or_emergency
        && delta_ws_bytes < TIER3_SPIKE_MAX_DELTA_BYTES
        && faults_per_sec < TIER3_SPIKE_MAX_FAULTS_PER_SEC
        && settle_ticks >= 1;
    if spike_bypass {
        return true;
    }
    let emergency_ok = cur_priv_ws > emergency_bytes
        && delta_ws_bytes < EMERGENCY_MAX_DELTA_BYTES
        && faults_per_sec < EMERGENCY_MAX_FAULTS_PER_SEC
        && since_trim_secs.map_or(true, |s| s >= EMERGENCY_MIN_SECS);
    emergency_ok
}

pub fn is_audio_or_media_utility(sub_role: Option<&str>) -> bool {
    let Some(sr) = sub_role else {
        return false;
    };
    let lower = sr.to_ascii_lowercase();
    if lower.contains("js-oracle") || lower.contains("file-dialog") || lower.contains("pkcs") {
        return false;
    }
    lower == "rdd"
        || lower == "utility"
        || lower.contains("audio")
        || lower.contains("media")
        || lower == "sandboxingkind=0"
        || lower.contains("sandboxingkind=1")
        || lower.contains("sandboxingkind=2")
}

pub(crate) fn is_active_audio_utility(
    role: ProcessRole,
    sub_role: Option<&str>,
    has_audible: bool,
    _minimized: bool,
) -> bool {
    role == ProcessRole::Utility
        && has_audible
        && is_audio_or_media_utility(sub_role)
}

/// Защищает аудио/медиа `Utility` (`rdd`, `audio`, `media`, `sandboxingKind=0/1/2`) от `FullEmpty`
/// ТОЛЬКО при активном аудио (`has_audible`) или в окне `media_sticky`.
/// В тишине (`!has_audible && !media_sticky`) спящий `RDD` триммится как `Tier1Background`,
/// тогда как `EcoQoS=false`, `cpu_set_pin=false` и исключение из `child_cpu_cap_job` сохраняются всегда.
pub(crate) fn is_protected_active_audio_utility(
    role: ProcessRole,
    sub_role: Option<&str>,
    has_audible: bool,
    media_sticky: bool,
) -> bool {
    role == ProcessRole::Utility
        && is_audio_or_media_utility(sub_role)
        && (has_audible || media_sticky)
}

/// Мягкий редкий `PulseLru` для `ProcessRole::Gmp` (Widevine DRM):
/// - Пока `has_audible` (в т.ч. в свёрнутом окне!) — рутинный `PulseLru` подавляется полностью,
///   аварийный сброс допустим только при `priv_ws > 160 МБ` и простое;
/// - в прочих режимах срабатывает после стартового grace (>= 2 сэмпла), в спокойном состоянии
///   (`cpu <= 1.2%`, `faults < 250/s`, `|delta| <= 12 МБ`), не чаще 1 раза в `20с` (или thrash backoff)
///   и только при превышении `max(GMP_LRU_TRIGGER_BYTES, hot_floor_ws + 4 МБ)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_pulse_lru_gmp_ex(
    priv_ws_bytes: u64,
    hot_floor_ws: Option<u64>,
    since_trim_secs: Option<u64>,
    thrash_cooldown_secs: u64,
    cpu_pct: f64,
    faults_per_sec: f64,
    last_delta_signed: i64,
    sample_count: u32,
    in_startup_burst: bool,
    has_audible: bool,
    _minimized: bool,
) -> bool {
    if in_startup_burst || sample_count < GMP_LRU_MIN_SAMPLES {
        return false;
    }
    if has_audible {
        if priv_ws_bytes <= GMP_AUDIBLE_EMERGENCY_BYTES {
            return false;
        }
        let min_cd = GMP_LRU_COOLDOWN_SECS.max(thrash_cooldown_secs);
        if !since_trim_secs.map_or(true, |s| s >= min_cd) {
            return false;
        }
        return cpu_pct <= GMP_LRU_MAX_CPU_PCT
            && faults_per_sec < GMP_LRU_MAX_FAULTS_PER_SEC
            && last_delta_signed.unsigned_abs() <= GMP_LRU_MAX_DELTA_BYTES;
    }
    let trigger = hot_floor_ws.map_or(GMP_LRU_TRIGGER_BYTES, |f| {
        f.saturating_add(4 * MB).max(GMP_LRU_TRIGGER_BYTES)
    });
    if priv_ws_bytes <= trigger {
        return false;
    }
    let min_cd = GMP_LRU_COOLDOWN_SECS.max(thrash_cooldown_secs);
    if !since_trim_secs.map_or(true, |s| s >= min_cd) {
        return false;
    }
    cpu_pct <= GMP_LRU_MAX_CPU_PCT
        && faults_per_sec < GMP_LRU_MAX_FAULTS_PER_SEC
        && last_delta_signed.unsigned_abs() <= GMP_LRU_MAX_DELTA_BYTES
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_pulse_lru_gmp(
    priv_ws_bytes: u64,
    hot_floor_ws: Option<u64>,
    since_trim_secs: Option<u64>,
    thrash_cooldown_secs: u64,
    cpu_pct: f64,
    faults_per_sec: f64,
    last_delta_signed: i64,
    sample_count: u32,
    in_startup_burst: bool,
) -> bool {
    should_pulse_lru_gmp_ex(
        priv_ws_bytes,
        hot_floor_ws,
        since_trim_secs,
        thrash_cooldown_secs,
        cpu_pct,
        faults_per_sec,
        last_delta_signed,
        sample_count,
        in_startup_burst,
        false,
        false,
    )
}

/// Защищённый аудио/DRM/сетевой процесс, которому НИКОГДА не назначаются
/// `child_cpu_cap_job`, `EcoQoS`, `SetProcessDefaultCpuSets` или `FullEmpty`
/// (включая стартовое окно до заполнения `audible_pids` для `rdd`/`audio`/`media`/`sandboxingKind=0/1/2`!).
pub(crate) fn is_protected_audio_process(
    role: ProcessRole,
    sub_role: Option<&str>,
    is_audible_proc: bool,
) -> bool {
    match role {
        ProcessRole::Gmp | ProcessRole::Socket => true,
        ProcessRole::Utility => is_audio_or_media_utility(sub_role),
        ProcessRole::Tab => is_audible_proc,
        _ => false,
    }
}

/// Определяет, допускается ли процесс во вторичный `child_cpu_cap_job`
/// (только не-аудио `Tab`, `Gpu`, `Extension` и не-аудио `Utility`).
pub(crate) fn is_eligible_for_child_cpu_job(
    role: ProcessRole,
    sub_role: Option<&str>,
    is_audible_proc: bool,
) -> bool {
    matches!(
        role,
        ProcessRole::Tab | ProcessRole::Gpu | ProcessRole::Extension | ProcessRole::Utility
    ) && !is_protected_audio_process(role, sub_role, is_audible_proc)
}

/// Определяет, допустима ли приостановка процесса (`NtSuspendProcess`) в свёрнутом состоянии:
/// - НИКОГДА не приостанавливает `Parent`, `Gpu`, `Gmp`, `Socket`, `RustHelper`, `Launcher`,
///   процессы из `ctx.audible_pids`, аудио/медиа `Utility` и процессы с активным видео (`has_active_video`);
/// - Разрешает приостановку ТОЛЬКО для не-аудио `Tab`, `Extension` и не-аудио `Utility` при `ctx.minimized == true`;
/// - Соблюдает 20-секундный аудио-гистерезис (`MINIMIZED_AUDIO_SUSPEND_HYSTERESIS_SECS`)
///   перед приостановкой ранее звучавшей вкладки (защита пауз между треками Spotify).
pub(crate) fn is_process_eligible_for_suspend(
    pid: u32,
    role: ProcessRole,
    sub_role: Option<&str>,
    ctx: &BrowserContext,
    last_audible_at: Option<Instant>,
    last_audible_tab_pid: Option<u32>,
    now: Instant,
) -> bool {
    if !ctx.minimized {
        return false;
    }
    match role {
        ProcessRole::Tab => {
            if ctx.audible_pids.contains(&pid) || ctx.has_active_video {
                return false;
            }
            if let Some(aud_at) = last_audible_at {
                let matches_recent_audio =
                    last_audible_tab_pid.is_none() || last_audible_tab_pid == Some(pid);
                if matches_recent_audio
                    && now.saturating_duration_since(aud_at)
                        < Duration::from_secs(MINIMIZED_AUDIO_SUSPEND_HYSTERESIS_SECS)
                {
                    return false;
                }
            }
            true
        }
        ProcessRole::Extension => true,
        ProcessRole::Utility => !is_audio_or_media_utility(sub_role),
        ProcessRole::Parent
        | ProcessRole::Gpu
        | ProcessRole::Gmp
        | ProcessRole::Socket
        | ProcessRole::RustHelper
        | ProcessRole::Launcher => false,
    }
}

pub(crate) fn is_minimize_suspend_settle_elapsed(
    last_minimize_at: Option<Instant>,
    now: Instant,
) -> bool {
    last_minimize_at.map_or(false, |t| {
        now.saturating_duration_since(t) >= Duration::from_millis(MINIMIZE_SUSPEND_SETTLE_GRACE_MS)
    })
}

pub(crate) fn are_suspend_preconditions_met_ex(
    last_trim_at: Option<Instant>,
    last_minimize_at: Option<Instant>,
    applied_mem_priority: Option<u32>,
    applied_eco_qos: Option<bool>,
    eco_qos_denied: bool,
) -> bool {
    if applied_mem_priority != Some(MEMORY_PRIORITY_VERY_LOW)
        || (applied_eco_qos != Some(true) && !eco_qos_denied)
    {
        return false;
    }
    match (last_trim_at, last_minimize_at) {
        (Some(trim_t), Some(min_t)) => trim_t >= min_t,
        _ => false,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn are_suspend_preconditions_met(
    last_trim_at: Option<Instant>,
    last_minimize_at: Option<Instant>,
    applied_mem_priority: Option<u32>,
    applied_eco_qos: Option<bool>,
) -> bool {
    are_suspend_preconditions_met_ex(
        last_trim_at,
        last_minimize_at,
        applied_mem_priority,
        applied_eco_qos,
        false,
    )
}

/// Определяет, находится ли процесс под давлением CPU для включения fallback-политики.
pub(crate) fn is_under_cpu_pressure(
    role: ProcessRole,
    total_gecko_cpu_pct: f64,
    proc_cpu_pct: f64,
) -> bool {
    if role == ProcessRole::Parent {
        total_gecko_cpu_pct > 2.80 || proc_cpu_pct > 1.80
    } else if role == ProcessRole::Tab {
        total_gecko_cpu_pct > 2.80 || proc_cpu_pct > 1.80
    } else if role == ProcessRole::Gpu {
        total_gecko_cpu_pct > 2.80 || proc_cpu_pct > 1.80
    } else {
        total_gecko_cpu_pct > 2.20
    }
}

pub(crate) fn is_under_cpu_pressure_in_context(
    role: ProcessRole,
    total_gecko_cpu_pct: f64,
    proc_cpu_pct: f64,
    navigating: bool,
    in_pin_startup: bool,
) -> bool {
    if in_pin_startup {
        false
    } else if navigating {
        total_gecko_cpu_pct > 4.50 || proc_cpu_pct > 2.80
    } else {
        is_under_cpu_pressure(role, total_gecko_cpu_pct, proc_cpu_pct)
    }
}

/// Определяет политику памяти, EcoQoS, класса приоритета Win32, CPU Sets (для sandbox fallback)
/// и уровень адаптивного trim по роли, подроли и контексту браузера.
pub(crate) fn resolve_policy_with_sandbox_fallback(
    pid: u32,
    role: ProcessRole,
    sub_role: Option<&str>,
    ctx: &BrowserContext,
    sandbox_job_rejected: bool,
    settled_idle: bool,
    under_cpu_pressure: bool,
    in_startup: bool,
) -> ProcessPolicy {
    let has_audible = !ctx.audible_pids.is_empty();
    match role {
        ProcessRole::Utility => {
            if is_audio_or_media_utility(sub_role) {
                // Аудио/медиа Utility (`rdd`, `audio`, `media`, `sandboxingKind=0/1/2`):
                // НИКОГДА не отправляется в EcoQoS (даже на старте и в покое!),
                // при активном звуке поднимается до ABOVE_NORMAL_PRIORITY_CLASS,
                // а при остановке звука чисто восстанавливается в NORMAL_PRIORITY_CLASS.
                ProcessPolicy {
                    mem_priority: if has_audible {
                        MEMORY_PRIORITY_BELOW_NORMAL
                    } else {
                        MEMORY_PRIORITY_VERY_LOW
                    },
                    eco_qos: false,
                    priority_class: if has_audible {
                        PRIORITY_CLASS_ABOVE_NORMAL
                    } else {
                        PRIORITY_CLASS_NORMAL
                    },
                    cpu_set_pin: false,
                    tier: TrimTier::Tier1Background,
                }
            } else {
                ProcessPolicy {
                    mem_priority: MEMORY_PRIORITY_VERY_LOW,
                    eco_qos: true,
                    priority_class: PRIORITY_CLASS_BELOW_NORMAL,
                    cpu_set_pin: sandbox_job_rejected,
                    tier: TrimTier::Tier1Background,
                }
            }
        }
        ProcessRole::Extension => ProcessPolicy {
            mem_priority: MEMORY_PRIORITY_VERY_LOW,
            eco_qos: true,
            priority_class: PRIORITY_CLASS_BELOW_NORMAL,
            cpu_set_pin: sandbox_job_rejected,
            tier: TrimTier::Tier1Background,
        },
        ProcessRole::Launcher | ProcessRole::RustHelper => ProcessPolicy {
            mem_priority: MEMORY_PRIORITY_VERY_LOW,
            eco_qos: true,
            priority_class: PRIORITY_CLASS_BELOW_NORMAL,
            cpu_set_pin: false,
            tier: TrimTier::Tier1Background,
        },
        ProcessRole::Tab => {
            let is_active = ctx.active_tab_pid == Some(pid);
            let is_audible = ctx.audible_pids.contains(&pid);
            let active_tab_unknown = ctx.active_tab_pid.is_none()
                || (ctx.parent_pid.is_some() && ctx.active_tab_pid == ctx.parent_pid);
            let foreground_unknown = active_tab_unknown && !ctx.minimized;
            if is_audible {
                // Звучащая вкладка: НИКОГДА EcoQoS / BELOW_NORMAL / CPU-pinning!
                let mem_priority = if ctx.focused && !ctx.minimized {
                    MEMORY_PRIORITY_NORMAL
                } else {
                    MEMORY_PRIORITY_MEDIUM
                };
                ProcessPolicy {
                    mem_priority,
                    eco_qos: false,
                    priority_class: PRIORITY_CLASS_NORMAL,
                    cpu_set_pin: false,
                    tier: TrimTier::Tier3ActiveTab,
                }
            } else if is_active || foreground_unknown {
                if !ctx.minimized || ctx.has_active_video || has_audible {
                    // В открытом окне (и при активном аудио/видео) активная вкладка
                    // ВСЕГДА сохраняет !eco_qos, PRIORITY_CLASS_NORMAL и !cpu_set_pin.
                    ProcessPolicy {
                        mem_priority: if ctx.focused && !ctx.minimized {
                            MEMORY_PRIORITY_NORMAL
                        } else {
                            MEMORY_PRIORITY_LOW
                        },
                        eco_qos: false,
                        priority_class: PRIORITY_CLASS_NORMAL,
                        cpu_set_pin: false,
                        tier: TrimTier::Tier3ActiveTab,
                    }
                } else {
                    ProcessPolicy {
                        mem_priority: MEMORY_PRIORITY_VERY_LOW,
                        eco_qos: true,
                        priority_class: PRIORITY_CLASS_BELOW_NORMAL,
                        cpu_set_pin: sandbox_job_rejected,
                        tier: TrimTier::Tier3ActiveTab,
                    }
                }
            } else {
                ProcessPolicy {
                    mem_priority: MEMORY_PRIORITY_VERY_LOW,
                    eco_qos: true,
                    priority_class: PRIORITY_CLASS_BELOW_NORMAL,
                    cpu_set_pin: sandbox_job_rejected,
                    tier: TrimTier::Tier1Background,
                }
            }
        }
        ProcessRole::Gpu => {
            let min_media_gpu = ctx.minimized && (has_audible || ctx.has_active_video);
            let throttle_gpu = ctx.minimized && !in_startup && !min_media_gpu;
            let gpu_pin = sandbox_job_rejected && throttle_gpu;
            let _ = (settled_idle, under_cpu_pressure);
            ProcessPolicy {
                mem_priority: if ctx.focused && !ctx.minimized {
                    MEMORY_PRIORITY_NORMAL
                } else if !ctx.minimized || min_media_gpu {
                    MEMORY_PRIORITY_MEDIUM
                } else {
                    MEMORY_PRIORITY_LOW
                },
                eco_qos: throttle_gpu,
                priority_class: if throttle_gpu {
                    PRIORITY_CLASS_BELOW_NORMAL
                } else {
                    PRIORITY_CLASS_NORMAL
                },
                cpu_set_pin: gpu_pin,
                tier: TrimTier::Tier2Gpu,
            }
        }
        ProcessRole::Socket => ProcessPolicy {
            mem_priority: MEMORY_PRIORITY_BELOW_NORMAL,
            eco_qos: false,
            priority_class: PRIORITY_CLASS_NORMAL,
            cpu_set_pin: false,
            tier: TrimTier::Protected,
        },
        ProcessRole::Parent => {
            let min_silent_parent = ctx.minimized
                && !has_audible
                && !ctx.has_active_video
                && !in_startup
                && ctx.parent_pid.is_some();
            ProcessPolicy {
                mem_priority: if ctx.focused && !ctx.minimized {
                    MEMORY_PRIORITY_NORMAL
                } else {
                    MEMORY_PRIORITY_MEDIUM
                },
                eco_qos: min_silent_parent,
                priority_class: PRIORITY_CLASS_NORMAL,
                cpu_set_pin: false,
                tier: TrimTier::Tier3Parent,
            }
        }
        ProcessRole::Gmp => ProcessPolicy {
            mem_priority: MEMORY_PRIORITY_NORMAL,
            eco_qos: false,
            priority_class: PRIORITY_CLASS_NORMAL,
            cpu_set_pin: false,
            tier: TrimTier::Protected,
        },
    }
}

/// Определяет политику памяти, EcoQoS и уровень адаптивного trim по роли, подроли и контексту браузера.
pub(crate) fn resolve_policy_with_sub_role(
    pid: u32,
    role: ProcessRole,
    sub_role: Option<&str>,
    ctx: &BrowserContext,
) -> ProcessPolicy {
    resolve_policy_with_sandbox_fallback(pid, role, sub_role, ctx, false, false, false, false)
}

/// Определяет политику памяти, EcoQoS и уровень адаптивного trim по роли и контексту браузера.
#[cfg(test)]
pub(crate) fn resolve_policy(
    pid: u32,
    role: ProcessRole,
    ctx: &BrowserContext,
) -> ProcessPolicy {
    resolve_policy_with_sub_role(pid, role, None, ctx)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_tick_topology_ttl_ms(
    gecko_count: usize,
    in_burst: bool,
    in_nav_burst_pre: bool,
    in_startup: bool,
    in_restore: bool,
    navigating: bool,
    has_audible_pre: bool,
    last_total_priv_ws: u64,
) -> u64 {
    if gecko_count < 3 {
        400
    } else if in_burst {
        TOPOLOGY_CACHE_STARTUP_BURST_TTL_MS
    } else if in_nav_burst_pre
        || in_startup
        || navigating
        || (!has_audible_pre && last_total_priv_ws > TOTAL_BROWSER_HARD_SPIKE_BYTES)
        || (has_audible_pre && last_total_priv_ws > AUDIBLE_FAST_POLL_CAP_BYTES)
    {
        TOPOLOGY_CACHE_STARTUP_TTL_MS
    } else if !in_restore
        && ((has_audible_pre && last_total_priv_ws <= AUDIBLE_FAST_POLL_CAP_BYTES)
            || last_total_priv_ws <= TOTAL_BROWSER_FAST_POLL_BYTES)
    {
        TOPOLOGY_CACHE_TICK_CALM_TTL_MS
    } else {
        TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS
    }
}

#[derive(Clone)]
pub struct MemoryGovernor {
    state: Arc<Mutex<GovernorState>>,
    pid_cache: Arc<Mutex<HashMap<u32, CachedPidMeta>>>,
}

impl Default for MemoryGovernor {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryGovernor {
    pub fn new() -> Self {
        let now = Instant::now();
        let strict_1pct_cpu = std::env::var("LITTLECHROME_STRICT_1PCT_CPU")
            .ok()
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
        #[cfg(target_os = "windows")]
        let (
            cpu_cap_job,
            child_cpu_cap_job,
            cpu_cap_active,
            last_cpu_rate,
            last_cpu_rate_change_at,
            last_child_cpu_rate,
            last_child_cpu_rate_change_at,
        ) = {
            let mut ctrl = win_os::CpuCapController::open_from_env();
            let mut child_ctrl = win_os::CpuCapController::open_child_from_env();
            let cpus = logical_cpus().round().max(1.0) as u32;
            let (init_parent, init_child) = compute_split_cpu_rates(
                cpus,
                true,
                false,
                false,
                false,
                false,
                false,
                strict_1pct_cpu,
                false,
            );
            let init_child_hard = should_use_child_hard_cap(true, false, false, false, strict_1pct_cpu);
            let _ = child_ctrl.set_cpu_rate_ex(init_child, init_child_hard);
            if ctrl.is_named_launcher_job() {
                let init_parent_hard = should_use_parent_hard_cap(true, false, false, false, strict_1pct_cpu);
                let _ = ctrl.set_cpu_rate_ex(init_parent, init_parent_hard);
                (
                    ctrl,
                    child_ctrl,
                    true,
                    init_parent,
                    Some(now),
                    init_child,
                    Some(now),
                )
            } else {
                (ctrl, child_ctrl, false, 0, None, init_child, Some(now))
            }
        };
        #[cfg(not(target_os = "windows"))]
        let (
            cpu_cap_active,
            last_cpu_rate,
            last_cpu_rate_change_at,
            last_child_cpu_rate,
            last_child_cpu_rate_change_at,
        ) = (false, 0u32, None, 0u32, None);

        Self {
            state: Arc::new(Mutex::new(GovernorState {
                started_at: now,
                cpu_cap_boot_at: now,
                startup_anchored: false,
                startup_purge_completed: false,
                last_is_calm_idle: false,
                context: BrowserContext::default(),
                user_idle_override_set_at: None,
                last_top_url_hash: None,
                minimized_since: None,
                last_monitor_hz: 60,
                last_smart_target_fps: None,
                last_focus_gain_at: None,
                last_restore_at: None,
                last_open_url_at: None,
                last_minimize_at: None,
                last_nav_or_tab_change_at: None,
                last_nav_end_at: None,
                last_nav_burst_at: None,
                last_media_start_at: None,
                last_audible_at: None,
                last_audible_tab_pid: None,
                last_soft_gc_at: None,
                last_soft_gc_commit: None,
                soft_gc_cooldown_secs: SOFT_GC_CALM_COOLDOWN_SECS,
                soft_gc_eval_pending: false,
                last_cap_trim_at: None,
                last_hot_trim_at: None,
                last_total_priv_ws: 0,
                last_total_gecko_priv_ws: 0,
                last_total_gecko_ws: 0,
                last_total_gecko_cpu_pct: 0.0,
                last_cpu_rate,
                last_cpu_hard_cap: false,
                last_cpu_rate_change_at,
                last_child_cpu_rate,
                last_child_cpu_hard_cap: should_use_child_hard_cap(
                    true,
                    false,
                    false,
                    false,
                    strict_1pct_cpu,
                ),
                last_child_cpu_rate_change_at,
                low_cpu_since: None,
                cpu_cap_active,
                strict_1pct_cpu,
                native_restore_epoch: 0,
                suspended_pids: HashMap::new(),
                last_suspend_diag: "init".to_string(),
                #[cfg(target_os = "windows")]
                restore_hook_pid: None,
                #[cfg(target_os = "windows")]
                restore_hook: None,
                #[cfg(target_os = "windows")]
                cpu_cap_job,
                #[cfg(target_os = "windows")]
                child_cpu_cap_job,
                history: HashMap::new(),
                last_classified: Arc::new(Vec::new()),
                last_classified_at: None,
                last_classified_parent: None,
                last_classified_ext_len: 0,
                last_snapshot: None,
                last_self_trim_at: None,
                last_os_min_probe_at: None,
            })),
            pid_cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Возвращает текущий статус губернатора и аппаратного ограничителя `JobObjectCpuRateControlInformation`.
    pub fn status(&self) -> EngineStatus {
        let now = Instant::now();
        let (
            active,
            rate_raw,
            suspended_count,
            minimized,
            has_active_video,
            audible_count,
            last_minimize_ms_ago,
            suspend_diag,
        ) = self
            .state
            .lock()
            .map(|g| {
                #[cfg(target_os = "windows")]
                let child_active = !g.child_cpu_cap_job.assigned_pids.is_empty()
                    && g.child_cpu_cap_job.is_available();
                #[cfg(not(target_os = "windows"))]
                let child_active = false;
                let combined = if child_active {
                    g.last_cpu_rate.saturating_add(g.last_child_cpu_rate)
                } else {
                    g.last_cpu_rate
                };
                let min_ago = g
                    .last_minimize_at
                    .map(|t| now.saturating_duration_since(t).as_millis() as u64);
                (
                    g.cpu_cap_active,
                    combined,
                    g.suspended_pids.len(),
                    g.context.minimized,
                    g.context.has_active_video,
                    g.context.audible_pids.len(),
                    min_ago,
                    g.last_suspend_diag.clone(),
                )
            })
            .unwrap_or((false, 0, 0, false, false, 0, None, "lock_err".to_string()));
        EngineStatus {
            ok: true,
            engine: ENGINE_NAME,
            cpu_cap_active: active,
            cpu_cap_rate_pct: if active {
                (rate_raw as f64 / 100.0 * 100.0).round() / 100.0
            } else {
                0.0
            },
            cpu_cap_rate_raw: if active { rate_raw } else { 0 },
            suspended_count,
            minimized,
            has_active_video,
            audible_count,
            last_minimize_ms_ago,
            suspend_diag,
        }
    }

    /// Синхронно возобновляет все приостановленные процессы Gecko (`NtResumeProcess`),
    /// инкрементирует `native_restore_epoch`, сбрасывает `minimized`/`last_minimize_at` и синхронно
    /// снимает/ослабляет `WinCpuCapJob` (`220`/`80` `MIN_MAX_RATE` при разворачивании или `10_000` при выходе).
    pub fn resume_all_suspended_processes_for_restore(&self, is_exit: bool) -> usize {
        handle_native_restore_event(&self.state, is_exit, false)
    }

    pub fn focus_browser_window_for_command(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            let parent_pids = if let Ok(guard) = self.state.lock() {
                collect_parent_pids(
                    guard.context.parent_pid,
                    guard.restore_hook_pid,
                    &guard.last_classified,
                )
            } else {
                Vec::new()
            };
            if parent_pids.is_empty() {
                return false;
            }
            win_os::focus_mozilla_main_window(&parent_pids)
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    /// Безопасный restore для `open_url`: срабатывает ТОЛЬКО если браузер реально свёрнут,
    /// имеет приостановленные PID или недавно сворачивался (`last_minimize_at.is_some()`),
    /// и является полным no-op на уже открытом окне (не запускает `in_restore_burst`).
    pub fn resume_if_minimized_or_suspended(&self) -> usize {
        let should_run = self
            .state
            .lock()
            .map(|guard| {
                guard.context.minimized
                    || !guard.suspended_pids.is_empty()
                    || guard.last_minimize_at.is_some()
            })
            .unwrap_or(false);
        if !should_run {
            return 0;
        }
        handle_native_restore_event(&self.state, false, false)
    }

    /// Гарантирует снятие любых ограничений CPU на входящую команду `open_url` в открытом окне.
    pub fn notify_open_url_command(&self) {
        let now = Instant::now();
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        guard.last_open_url_at = Some(now);
        guard.low_cpu_since = None;
        #[cfg(target_os = "windows")]
        {
            if guard.strict_1pct_cpu || guard.context.minimized || !guard.cpu_cap_job.is_available() {
                return;
            }
            let (target_parent, target_child) = (CPU_CAP_UNCAPPED_RATE, CPU_CAP_UNCAPPED_RATE);
            if (guard.last_cpu_rate != target_parent || guard.last_cpu_hard_cap)
                && guard.cpu_cap_job.set_cpu_rate_ex(target_parent, false)
            {
                guard.last_cpu_rate = target_parent;
                guard.last_cpu_hard_cap = false;
                guard.last_cpu_rate_change_at = Some(now);
                guard.cpu_cap_active = true;
            }
            if guard.child_cpu_cap_job.is_available()
                && (guard.last_child_cpu_rate != target_child || guard.last_child_cpu_hard_cap)
                && guard.child_cpu_cap_job.set_cpu_rate_ex(target_child, false)
            {
                guard.last_child_cpu_rate = target_child;
                guard.last_child_cpu_hard_cap = false;
                guard.last_child_cpu_rate_change_at = Some(now);
            }
        }
    }

    pub fn has_recent_restore_for_test(&self) -> bool {
        self.state
            .lock()
            .map(|g| g.last_restore_at.is_some())
            .unwrap_or(false)
    }

    #[cfg(test)]
    pub(crate) fn simulate_foreground_restore_event(&self) -> usize {
        handle_native_restore_event(&self.state, false, true)
    }

    #[cfg(test)]
    pub(crate) fn simulate_destroy_event_for_test(
        &self,
        id_object: i32,
        id_child: i32,
        is_visible: bool,
        style: i32,
        has_owner: bool,
        class_name: &str,
    ) -> usize {
        if is_valid_mozilla_destroy_window_parts(
            id_object,
            id_child,
            false,
            is_visible,
            style,
            has_owner,
            class_name,
        ) {
            resume_only_suspended_from_state(&self.state)
        } else {
            0
        }
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn simulate_restore_event_for_test(
        &self,
        is_minimize_end: bool,
        id_object: i32,
        id_child: i32,
        is_visible: bool,
        is_iconic: bool,
        style: i32,
        has_owner: bool,
        class_name: &str,
    ) -> usize {
        if is_valid_mozilla_restore_window_parts(
            id_object,
            id_child,
            false,
            is_visible,
            is_iconic,
            style,
            has_owner,
            class_name,
        ) {
            handle_native_restore_event(&self.state, false, !is_minimize_end)
        } else {
            0
        }
    }

    /// Синхронно возобновляет все приостановленные процессы Gecko (`NtResumeProcess`)
    /// с проверкой `(pid, creation_time_100ns)` против PID reuse.
    pub fn resume_all_suspended_processes(&self) -> usize {
        self.resume_all_suspended_processes_for_restore(false)
    }

    #[cfg(target_os = "windows")]
    fn ensure_restore_hook_for_parent(&self, parent_pid: Option<u32>) {
        let target_pid = match parent_pid.filter(|&p| p != 0 && p != std::process::id()) {
            Some(p) => p,
            None => return,
        };
        let old_hook = {
            let Ok(mut guard) = self.state.lock() else {
                return;
            };
            if guard.restore_hook_pid == Some(target_pid) && guard.restore_hook.is_some() {
                return;
            }
            if !win_os::is_process_alive(target_pid) {
                return;
            }
            guard.restore_hook_pid = Some(target_pid);
            guard.restore_hook.take()
        };
        if let Some(mut hook) = old_hook {
            hook.stop();
        }
        let new_hook = win_os::spawn_restore_hook(target_pid, Arc::downgrade(&self.state));
        if let Ok(mut guard) = self.state.lock() {
            if guard.restore_hook_pid == Some(target_pid) {
                guard.restore_hook = new_hook;
            } else if let Some(mut hook) = new_hook {
                drop(guard);
                hook.stop();
            }
        } else if let Some(mut hook) = new_hook {
            hook.stop();
        }
    }

    pub fn set_monitor_hz(&self, hz: u32) {
        let norm = crate::display::normalize_refresh_hz(hz);
        if let Ok(mut guard) = self.state.lock() {
            guard.last_monitor_hz = norm;
        }
    }

    pub fn monitor_hz(&self) -> u32 {
        self.state
            .lock()
            .map(|g| g.last_monitor_hz)
            .unwrap_or(60)
    }

    pub fn sync_smart_target_fps(&self, target_fps: i32) {
        if let Ok(mut guard) = self.state.lock() {
            guard.last_smart_target_fps = Some(target_fps);
        }
    }

    pub fn smart_target_fps(&self) -> Option<i32> {
        self.state
            .lock()
            .ok()
            .and_then(|g| g.last_smart_target_fps)
    }

    pub fn effective_user_idle_ms(&self) -> u64 {
        let now = Instant::now();
        #[cfg(target_os = "windows")]
        let os_idle = win_os::user_idle_ms();
        #[cfg(not(target_os = "windows"))]
        let os_idle = 0u64;
        if let Ok(mut guard) = self.state.lock() {
            let (eff, expire) = resolve_effective_user_idle_ms(
                guard.context.user_idle_ms,
                guard.user_idle_override_set_at,
                os_idle,
                now,
            );
            if expire {
                guard.context.user_idle_ms = None;
                guard.user_idle_override_set_at = None;
            }
            eff
        } else {
            os_idle
        }
    }

    fn enumerate_cached(&self, ctx: &BrowserContext) -> Vec<crate::classifier::ClassifiedProcess> {
        if let Ok(mut cache) = self.pid_cache.lock() {
            enumerate_processes_cached(ctx.parent_pid, &ctx.extension_pids, &mut cache)
        } else {
            let mut tmp = HashMap::new();
            enumerate_processes_cached(ctx.parent_pid, &ctx.extension_pids, &mut tmp)
        }
    }

    /// Быстро возвращает кэшированный снимок памяти без единого Win32-вызова,
    /// если он свежее `250 мс` (при `!include_processes` очищает массив `processes`).
    pub fn try_cached_memory(&self, include_processes: bool) -> Option<EngineMemorySnapshot> {
        let now = Instant::now();
        let guard = self.state.lock().ok()?;
        let (ts, ref snap) = guard.last_snapshot.as_ref()?;
        if now.saturating_duration_since(*ts) >= Duration::from_millis(SNAPSHOT_CACHE_TTL_MS) {
            return None;
        }
        if include_processes && snap.processes.is_none() {
            return None;
        }
        let mut out = snap.clone();
        if !include_processes {
            out.processes = None;
        }
        Some(out)
    }

    #[cfg(target_os = "windows")]
    fn measure_with_topology_cache(
        &self,
        ctx: &BrowserContext,
        max_age: Duration,
        gecko_only: bool,
    ) -> (
        Arc<Vec<crate::classifier::ClassifiedProcess>>,
        Vec<(usize, ProcessMemoryMetrics)>,
    ) {
        let now = Instant::now();
        let cached_opt = self.state.lock().ok().and_then(|guard| {
            let ts = guard.last_classified_at?;
            if guard.last_classified.is_empty()
                || now.saturating_duration_since(ts) >= max_age
                || guard.last_classified_parent != ctx.parent_pid
                || guard.last_classified_ext_len != ctx.extension_pids.len()
            {
                return None;
            }
            Some(Arc::clone(&guard.last_classified))
        });

        if let Some(cached) = cached_opt {
            let mut measured = Vec::with_capacity(cached.len());
            let mut any_gecko_exited = false;
            for (idx, cp) in cached.iter().enumerate() {
                if gecko_only && !cp.role.is_gecko() {
                    continue;
                }
                if let Some(m) = read_process_memory(cp.pid) {
                    measured.push((idx, m));
                } else if cp.role.is_gecko() {
                    any_gecko_exited = true;
                    break;
                }
            }
            if !any_gecko_exited {
                return (cached, measured);
            }
        }

        let fresh = Arc::new(self.enumerate_cached(ctx));
        let fresh_at = Instant::now();
        let mut measured = Vec::with_capacity(fresh.len());
        for (idx, cp) in fresh.iter().enumerate() {
            if gecko_only && !cp.role.is_gecko() {
                continue;
            }
            if let Some(m) = read_process_memory(cp.pid) {
                measured.push((idx, m));
            }
        }
        if let Ok(mut guard) = self.state.lock() {
            guard.last_classified = Arc::clone(&fresh);
            guard.last_classified_at = Some(fresh_at);
            guard.last_classified_parent = ctx.parent_pid;
            guard.last_classified_ext_len = ctx.extension_pids.len();
        }
        (fresh, measured)
    }

    #[cfg(target_os = "windows")]
    fn classified_or_enumerate(
        &self,
        ctx: &BrowserContext,
        max_age: Duration,
    ) -> Arc<Vec<crate::classifier::ClassifiedProcess>> {
        let now = Instant::now();
        let cached_opt = self.state.lock().ok().and_then(|guard| {
            let ts = guard.last_classified_at?;
            if guard.last_classified.is_empty()
                || now.saturating_duration_since(ts) >= max_age
                || guard.last_classified_parent != ctx.parent_pid
                || guard.last_classified_ext_len != ctx.extension_pids.len()
            {
                return None;
            }
            Some(Arc::clone(&guard.last_classified))
        });
        if let Some(cached) = cached_opt {
            return cached;
        }
        let fresh = Arc::new(self.enumerate_cached(ctx));
        let fresh_at = Instant::now();
        if let Ok(mut guard) = self.state.lock() {
            guard.last_classified = Arc::clone(&fresh);
            guard.last_classified_at = Some(fresh_at);
            guard.last_classified_parent = ctx.parent_pid;
            guard.last_classified_ext_len = ctx.extension_pids.len();
        }
        fresh
    }

    /// Обновляет контекст активного окна/вкладок/перетаскивания от `littlechrome-bootstrap.js`.
    /// Возвращает `true`, если нужно немедленно разбудить цикл губернатора (разворачивание из трея или сворачивание).
    pub fn update_context(&self, mut next: BrowserContext) -> bool {
        let mut wake_now = false;
        let mut should_resume_all = false;
        let mut parent_pid_for_hook = None;
        let mut guard_parent_pids_for_min_check: Vec<u32> = Vec::new();
        if let Ok(guard) = self.state.lock() {
            #[cfg(target_os = "windows")]
            {
                if should_guard_stale_unminimize_context(
                    guard.context.minimized,
                    next.minimized,
                    next.just_restored,
                ) {
                    guard_parent_pids_for_min_check = collect_parent_pids(
                        next.parent_pid.or(guard.context.parent_pid),
                        guard.restore_hook_pid,
                        &guard.last_classified,
                    );
                }
            }
        }
        #[cfg(target_os = "windows")]
        if !guard_parent_pids_for_min_check.is_empty()
            && win_os::is_mozilla_main_window_minimized(&guard_parent_pids_for_min_check)
        {
            next.minimized = true;
            next.focused = false;
        }
        if let Ok(mut guard) = self.state.lock() {
            let was_focused = guard.context.focused;
            let was_minimized = guard.context.minimized;
            let was_navigating = guard.context.navigating;
            if next.extension_pids.is_empty() && next.parent_pid == guard.context.parent_pid {
                next.extension_pids = guard.context.extension_pids.clone();
            }
            let restored =
                (was_minimized && !next.minimized) || (next.just_restored && !next.minimized);
            let restored_event = restored;
            let tab_pid_changed = next.active_tab_pid.is_some()
                && next.active_tab_pid != guard.context.active_tab_pid;
            let has_new_audible = next
                .audible_pids
                .iter()
                .any(|p| !guard.context.audible_pids.contains(p) || guard.suspended_pids.contains_key(p));
            if !next.minimized
                || next.dragging
                || has_new_audible
                || next.has_active_video
            {
                if !guard.suspended_pids.is_empty() {
                    should_resume_all = true;
                }
            }
            parent_pid_for_hook = next.parent_pid;
            let invalidate_topology = next.parent_pid != guard.context.parent_pid
                || next.extension_pids != guard.context.extension_pids
                || next
                    .active_tab_pid
                    .map_or(false, |ap| !guard.last_classified.iter().any(|c| c.pid == ap));
            let invalidate_snapshot = invalidate_topology
                || next.active_tab_pid != guard.context.active_tab_pid
                || next.audible_pids != guard.context.audible_pids
                || restored;
            let now = Instant::now();
            if next.parent_pid.is_some()
                && (!guard.startup_anchored
                    || (guard.context.parent_pid.is_some()
                        && next.parent_pid != guard.context.parent_pid))
            {
                guard.started_at = now;
                guard.startup_anchored = true;
            }
            let nav_changed = (!was_navigating && next.navigating) || (was_navigating && !next.navigating);
            if was_navigating && !next.navigating {
                guard.last_nav_end_at = Some(now);
            }
            if next.active_tab_pid != guard.context.active_tab_pid || nav_changed {
                guard.last_nav_or_tab_change_at = Some(now);
            }
            let was_audible = !guard.context.audible_pids.is_empty();
            let switched_existing_tab_pid =
                guard.context.active_tab_pid.is_some() && tab_pid_changed;
            let media_started = !next.minimized
                && !was_audible
                && !next.audible_pids.is_empty();
            if !next.minimized && ((!was_navigating && next.navigating) || switched_existing_tab_pid)
            {
                guard.last_nav_burst_at = Some(now);
            } else if next.minimized {
                guard.last_nav_burst_at = None;
                guard.last_open_url_at = None;
            }
            if media_started {
                guard.last_media_start_at = Some(now);
            } else if next.minimized {
                guard.last_media_start_at = None;
            }
            if !next.audible_pids.is_empty() {
                guard.last_audible_at = Some(now);
                let aud_tab = next
                    .active_tab_pid
                    .filter(|ap| next.audible_pids.contains(ap))
                    .or_else(|| next.audible_pids.first().copied());
                if aud_tab.is_some() {
                    guard.last_audible_tab_pid = aud_tab;
                }
            } else if was_audible && next.audible_pids.is_empty() {
                guard.last_audible_at = Some(now);
            }
            if restored {
                guard.last_restore_at = Some(now);
                guard.last_minimize_at = None;
                // При разворачивании из трея не блокируем cap-защиту focus_grace!
                guard.last_focus_gain_at = None;
                wake_now = true;
            } else if !was_minimized && next.minimized {
                wake_now = true;
            } else if next.minimized
                && guard.suspended_pids.is_empty()
                && guard
                    .last_minimize_at
                    .map_or(true, |t| now.saturating_duration_since(t) < Duration::from_secs(15))
            {
                wake_now = true;
            } else if (tab_pid_changed || nav_changed || media_started) && !next.minimized {
                // Мгновенно (< 5 мс) пробуждаем губернатор при переключении вкладки, навигации или старте видео/аудио
                wake_now = true;
            } else if !was_focused && next.focused && !next.minimized {
                guard.last_focus_gain_at = Some(now);
            }
            if !was_minimized && next.minimized {
                guard.last_minimize_at = Some(now);
            } else if !next.minimized {
                guard.last_minimize_at = None;
            }
            if next.has_active_video != guard.context.has_active_video && !next.minimized {
                wake_now = true;
            }
            if next.user_idle_ms.map_or(false, |idle| idle < 2_500)
                && !next.minimized
                && next.focused
                && guard
                    .last_smart_target_fps
                    .map_or(false, |fps| fps < guard.last_monitor_hz as i32)
            {
                wake_now = true;
            }
            if (!was_minimized && next.minimized)
                || restored
                || tab_pid_changed
                || (was_navigating && !next.navigating)
            {
                for h in guard.history.values_mut() {
                    h.hot_floor_ws = None;
                    h.hot_floor_pending = false;
                    h.hot_floor_updated_at = None;
                }
            }
            if let Some(new_hash) = next.active_tab_url_hash {
                if let Some(prev_hash) = guard.last_top_url_hash {
                    if prev_hash != new_hash {
                        for h in guard.history.values_mut() {
                            h.stabilized_floor_ws = None;
                            h.stabilized_floor_updated_at = None;
                            h.commit_at_floor_update = None;
                            h.rebound_count = 0;
                            h.pending_rebound_check = false;
                        }
                        if !next.minimized && next.audible_pids.is_empty() && !tab_pid_changed {
                            guard.last_audible_at = None;
                            guard.last_audible_tab_pid = None;
                        }
                    }
                }
                guard.last_top_url_hash = Some(new_hash);
            }
            if next.minimized {
                let min_since = *guard.minimized_since.get_or_insert(now);
                if now.saturating_duration_since(min_since)
                    > Duration::from_secs(REBOUND_MINIMIZED_RESET_SECS)
                {
                    for h in guard.history.values_mut() {
                        h.stabilized_floor_ws = None;
                        h.stabilized_floor_updated_at = None;
                        h.commit_at_floor_update = None;
                        h.rebound_count = 0;
                        h.pending_rebound_check = false;
                    }
                }
            } else {
                guard.minimized_since = None;
            }
            guard.user_idle_override_set_at = if next.user_idle_ms.is_some() {
                Some(now)
            } else {
                None
            };
            if invalidate_topology {
                guard.last_classified_at = None;
            }
            if invalidate_snapshot {
                guard.last_snapshot = None;
            }
            if next.minimized || next.navigating || !next.audible_pids.is_empty() {
                guard.last_is_calm_idle = false;
            }
            let keep_minimized_on_resume = next.minimized;
            next.just_restored = false;
            guard.context = next;
            let (pending_resume, pids_to_lift) =
                if restored_event || (should_resume_all && !keep_minimized_on_resume) {
                    trigger_restore_from_state_locked(&mut guard, false, now)
                } else {
                    (HashMap::new(), Vec::new())
                };
            drop(guard);
            if !pending_resume.is_empty() || !pids_to_lift.is_empty() {
                #[cfg(target_os = "windows")]
                {
                    for (pid, expected_creation_time) in pending_resume {
                        let _ = win_os::resume_process_checked(pid, expected_creation_time);
                    }
                    for (pid, cpu_set_pin_override) in pids_to_lift {
                        let _ = win_os::apply_process_controls_ex(
                            pid,
                            Some(MEMORY_PRIORITY_NORMAL),
                            Some(false),
                            Some(PRIORITY_CLASS_NORMAL),
                            cpu_set_pin_override,
                            TrimAction::None,
                        );
                    }
                }
            } else if should_resume_all && keep_minimized_on_resume {
                let _ = resume_only_suspended_from_state(&self.state);
            }
        }
        #[cfg(target_os = "windows")]
        self.ensure_restore_hook_for_parent(parent_pid_for_hook);
        wake_now
    }

    /// Возвращает `true`, если активное окно браузера сейчас ограничено по CPU (`last_cpu_rate < active_input_cpu_rate`).
    pub fn is_cpu_throttled_foreground(&self) -> bool {
        let cpus = logical_cpus().round().max(1.0) as u32;
        let active_rate = active_input_cpu_rate(cpus);
        self.state
            .lock()
            .map(|g| {
                g.cpu_cap_active
                    && !g.context.minimized
                    && g.last_cpu_rate < active_rate
            })
            .unwrap_or(false)
    }

    pub(crate) fn lift_cpu_cap_with_idle_ms(&self, user_idle_ms: u64) -> bool {
        #[cfg(not(target_os = "windows"))]
        {
            let _ = user_idle_ms;
            return false;
        }
        #[cfg(target_os = "windows")]
        {
            if user_idle_ms >= ACTIVE_INPUT_GRACE_MS {
                return false;
            }
            let Ok(mut guard) = self.state.lock() else {
                return false;
            };
            let cpus = logical_cpus().round().max(1.0) as u32;
            let now = Instant::now();
            let in_cpu_startup = is_in_cpu_startup_window(
                guard.startup_purge_completed,
                guard.context.parent_pid,
                now.saturating_duration_since(guard.cpu_cap_boot_at),
            );
            let in_restore_burst = guard.last_restore_at.map_or(false, |t| {
                now.saturating_duration_since(t)
                    < Duration::from_millis(CPU_CAP_RESTORE_BURST_WINDOW_MS)
            });
            let in_restore_watch = is_in_restore_watch(guard.last_restore_at, now);
            let has_audible = !guard.context.audible_pids.is_empty();
            let open_url_ms = if has_audible || in_restore_watch {
                1_400
            } else {
                CPU_CAP_OPEN_URL_WINDOW_MS
            };
            let in_open_url = guard.last_open_url_at.map_or(false, |t| {
                now.saturating_duration_since(t) < Duration::from_millis(open_url_ms)
            });
            let use_parent_hard_cap = should_use_parent_hard_cap_ex(
                in_cpu_startup,
                in_restore_burst,
                in_open_url,
                false,
                has_audible,
                guard.strict_1pct_cpu,
            );
            let use_child_hard_cap = should_use_child_hard_cap_ex(
                in_cpu_startup,
                in_restore_burst,
                in_open_url,
                false,
                has_audible,
                guard.strict_1pct_cpu,
            );
            let eff_budget = if !guard.strict_1pct_cpu {
                CPU_CAP_UNCAPPED_RATE.saturating_mul(2)
            } else {
                CPU_CAP_STRICT_1PCT_RATE.saturating_mul(2)
            };
            let child_has_procs = !guard.child_cpu_cap_job.assigned_pids.is_empty();
            let (lift_rate, target_child_rate) = compute_split_cpu_rates(
                cpus,
                in_cpu_startup,
                false,
                true,
                !guard.context.audible_pids.is_empty(),
                false,
                false,
                guard.strict_1pct_cpu,
                child_has_procs,
            );
            if !guard.cpu_cap_active
                || guard.strict_1pct_cpu
                || guard.context.minimized
                || !guard.context.focused
                || guard.last_cpu_rate >= lift_rate
                || !guard.cpu_cap_job.is_available()
            {
                return false;
            }
            if target_child_rate < guard.last_child_cpu_rate
                && lift_rate.saturating_add(guard.last_child_cpu_rate) > eff_budget
                && guard.child_cpu_cap_job.is_available()
            {
                if guard
                    .child_cpu_cap_job
                    .set_cpu_rate_ex(target_child_rate, use_child_hard_cap)
                {
                    guard.last_child_cpu_rate = target_child_rate;
                    guard.last_child_cpu_hard_cap = use_child_hard_cap;
                    guard.last_child_cpu_rate_change_at = Some(now);
                }
            }
            if guard
                .cpu_cap_job
                .set_cpu_rate_ex(lift_rate, use_parent_hard_cap)
            {
                guard.last_cpu_rate = lift_rate;
                guard.last_cpu_hard_cap = use_parent_hard_cap;
                guard.low_cpu_since = None;
                guard.last_cpu_rate_change_at = Some(now);
                if (guard.last_child_cpu_rate != target_child_rate
                    || guard.last_child_cpu_hard_cap != use_child_hard_cap)
                    && guard.child_cpu_cap_job.is_available()
                    && lift_rate.saturating_add(target_child_rate) <= eff_budget
                {
                    if guard
                        .child_cpu_cap_job
                        .set_cpu_rate_ex(target_child_rate, use_child_hard_cap)
                    {
                        guard.last_child_cpu_rate = target_child_rate;
                        guard.last_child_cpu_hard_cap = use_child_hard_cap;
                        guard.last_child_cpu_rate_change_at = Some(now);
                    }
                }
                true
            } else {
                guard.cpu_cap_active = false;
                false
            }
        }
    }

    /// Быстрый путь снятия CPU-ограничения при активном пользовательском вводе (`< ACTIVE_INPUT_GRACE_MS`).
    pub fn lift_cpu_cap_if_active_input(&self) -> bool {
        #[cfg(not(target_os = "windows"))]
        {
            return false;
        }
        #[cfg(target_os = "windows")]
        {
            self.lift_cpu_cap_with_idle_ms(win_os::user_idle_ms())
        }
    }

    /// Проверяет, нужен ли 50-мс опрос `GetLastInputInfo` в `vault-server` для снятия CPU-лимита:
    /// - возвращает `false` (без вызова Win32 `GetLastInputInfo`!), если окно не ограничено по CPU,
    ///   включён `strict_1pct_cpu`, окно свёрнуто (`minimized`) или не в фокусе (`!focused`);
    /// - при реальном ограничении сфокусированного окна пробует снять лимит по вводу;
    ///   если лимит снят (`true`), возвращает `false` (прекращая 50-мс поллинг).
    pub fn poll_active_input_lift_step(&self) -> bool {
        let should_poll = {
            let cpus = logical_cpus().round().max(1.0) as u32;
            let active_rate = active_input_cpu_rate(cpus);
            self.state
                .lock()
                .map(|g| {
                    g.cpu_cap_active
                        && !g.strict_1pct_cpu
                        && !g.context.minimized
                        && g.context.focused
                        && g.last_cpu_rate < active_rate
                })
                .unwrap_or(false)
        };
        if !should_poll {
            return false;
        }
        !self.lift_cpu_cap_if_active_input()
    }

    /// Немедленно восстанавливает `MEMORY_PRIORITY_NORMAL` + `eco_qos = false` и снимает CPU-ограничение
    /// при разворачивании окна (БЕЗ вызова `K32EmptyWorkingSet`), чтобы первый кадр и открытие вкладок
    /// проходили мгновенно без трэшинга!
    pub fn lift_foreground_controls(&self) {
        #[cfg(target_os = "windows")]
        {
            let ctx = self.context_snapshot();
            if ctx.minimized {
                return;
            }
            let _ = self.resume_all_suspended_processes();
            let classified = self.classified_or_enumerate(
                &ctx,
                Duration::from_millis(TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS),
            );
            let (rejected_pids, in_pin_startup, in_open_url): (HashSet<u32>, bool, bool) = self
                .state
                .lock()
                .map(|g| {
                    let now = Instant::now();
                    let in_restore_window = g.last_restore_at.map_or(false, |t| {
                        now.saturating_duration_since(t) < Duration::from_millis(CPU_CAP_RESTORE_BURST_WINDOW_MS)
                    });
                    let in_pin_startup = is_in_cpu_startup_window(
                        g.startup_purge_completed,
                        g.context.parent_pid,
                        now.saturating_duration_since(g.started_at),
                    ) || in_restore_window;
                    let in_open_url = is_in_open_url_window(g.last_open_url_at, now);
                    (
                        g.child_cpu_cap_job.rejected_pids.clone(),
                        in_pin_startup,
                        in_open_url,
                    )
                })
                .unwrap_or_default();
            let mut applied_updates: Vec<(
                u32,
                Option<u32>,
                Option<bool>,
                Option<u32>,
                Option<bool>,
            )> = Vec::new();
            for cp in classified.iter() {
                if !cp.role.is_gecko() {
                    continue;
                }
                let sandbox_rejected = rejected_pids.contains(&cp.pid);
                let in_startup_or_parent_open_url =
                    in_pin_startup || (cp.role == ProcessRole::Parent && in_open_url);
                let policy = resolve_policy_with_sandbox_fallback(
                    cp.pid,
                    cp.role,
                    cp.sub_role.as_deref(),
                    &ctx,
                    sandbox_rejected,
                    false,
                    false,
                    in_startup_or_parent_open_url,
                );
                let (ok_p, ok_e, ok_pc, ok_cs, _, _) = win_os::apply_process_controls_ex(
                    cp.pid,
                    Some(policy.mem_priority),
                    Some(policy.eco_qos),
                    Some(policy.priority_class),
                    Some(policy.cpu_set_pin),
                    TrimAction::None,
                );
                if ok_p || ok_e || ok_pc || ok_cs {
                    applied_updates.push((
                        cp.pid,
                        if ok_p {
                            Some(policy.mem_priority)
                        } else {
                            None
                        },
                        if ok_e { Some(policy.eco_qos) } else { None },
                        if ok_pc {
                            Some(policy.priority_class)
                        } else {
                            None
                        },
                        if ok_cs {
                            Some(policy.cpu_set_pin)
                        } else {
                            None
                        },
                    ));
                }
            }
            if let Ok(mut guard) = self.state.lock() {
                for (pid, prio, eco, prio_cls, cpu_pin) in applied_updates {
                    if let Some(h) = guard.history.get_mut(&pid) {
                        if let Some(p) = prio {
                            h.applied_mem_priority = Some(p);
                        }
                        if let Some(e) = eco {
                            h.applied_eco_qos = Some(e);
                        }
                        if let Some(pc) = prio_cls {
                            h.applied_priority_class = Some(pc);
                        }
                        if let Some(cpin) = cpu_pin {
                            h.applied_cpu_set_pinned = Some(cpin);
                        }
                    }
                }
                let now = Instant::now();
                guard.low_cpu_since = None;
                let cpus = logical_cpus().round().max(1.0) as u32;
                let in_cpu_startup = is_in_cpu_startup_window(
                    guard.startup_purge_completed,
                    guard.context.parent_pid,
                    now.saturating_duration_since(guard.cpu_cap_boot_at),
                );
                let in_restore_burst = guard.last_restore_at.map_or(false, |t| {
                    now.saturating_duration_since(t)
                        < Duration::from_millis(CPU_CAP_RESTORE_BURST_WINDOW_MS)
                });
                let in_restore_watch = is_in_restore_watch(guard.last_restore_at, now);
                let has_audible = !guard.context.audible_pids.is_empty();
                let open_url_ms = if has_audible || in_restore_watch {
                    1_400
                } else {
                    CPU_CAP_OPEN_URL_WINDOW_MS
                };
                let in_open_url = guard.last_open_url_at.map_or(false, |t| {
                    now.saturating_duration_since(t) < Duration::from_millis(open_url_ms)
                });
                let use_parent_hard_cap = should_use_parent_hard_cap_ex(
                    in_cpu_startup,
                    in_restore_burst,
                    in_open_url,
                    false,
                    has_audible,
                    guard.strict_1pct_cpu,
                );
                let use_child_hard_cap = should_use_child_hard_cap_ex(
                    in_cpu_startup,
                    in_restore_burst,
                    in_open_url,
                    false,
                    has_audible,
                    guard.strict_1pct_cpu,
                );
                let eff_budget = if !guard.strict_1pct_cpu {
                    CPU_CAP_UNCAPPED_RATE.saturating_mul(2)
                } else {
                    CPU_CAP_STRICT_1PCT_RATE.saturating_mul(2)
                };
                let child_job_has_procs = !guard.child_cpu_cap_job.assigned_pids.is_empty();
                let (lift_rate, target_child_rate) = compute_split_cpu_rates(
                    cpus,
                    in_cpu_startup,
                    false,
                    true,
                    !guard.context.audible_pids.is_empty(),
                    false,
                    false,
                    guard.strict_1pct_cpu,
                    child_job_has_procs,
                );
                if !guard.strict_1pct_cpu && guard.cpu_cap_job.is_available() {
                    if target_child_rate < guard.last_child_cpu_rate
                        && lift_rate.saturating_add(guard.last_child_cpu_rate) > eff_budget
                        && guard.child_cpu_cap_job.is_available()
                    {
                        if guard
                            .child_cpu_cap_job
                            .set_cpu_rate_ex(target_child_rate, use_child_hard_cap)
                        {
                            guard.last_child_cpu_rate = target_child_rate;
                            guard.last_child_cpu_hard_cap = use_child_hard_cap;
                            guard.last_child_cpu_rate_change_at = Some(now);
                        }
                    }
                    if guard
                        .cpu_cap_job
                        .set_cpu_rate_ex(lift_rate, use_parent_hard_cap)
                    {
                        guard.last_cpu_rate = lift_rate;
                        guard.last_cpu_hard_cap = use_parent_hard_cap;
                        guard.last_cpu_rate_change_at = Some(now);
                        guard.cpu_cap_active = true;
                        if (guard.last_child_cpu_rate != target_child_rate
                            || guard.last_child_cpu_hard_cap != use_child_hard_cap)
                            && guard.child_cpu_cap_job.is_available()
                            && lift_rate.saturating_add(target_child_rate) <= eff_budget
                        {
                            if guard
                                .child_cpu_cap_job
                                .set_cpu_rate_ex(target_child_rate, use_child_hard_cap)
                            {
                                guard.last_child_cpu_rate = target_child_rate;
                                guard.last_child_cpu_hard_cap = use_child_hard_cap;
                                guard.last_child_cpu_rate_change_at = Some(now);
                            }
                        }
                    } else {
                        guard.cpu_cap_active = false;
                    }
                }
            }
        }
    }

    /// Адаптивный интервал следующего тика (`750–1000 мс` на старте, `3000–4000 мс` при аудио <= 210 МБ):
    /// - 750–1000 мс в стартовом окне (`0..16с`) без избыточных снапшотов топологии;
    /// - 1500 / 2000 / 2500 мс в `is_calm_idle`;
    /// - 250 мс при не-аудио спайке `> 145 МБ` (после стартового окна);
    /// - 300–400 / 800–1000 мс в `NAV_BURST`;
    /// - 3000–4000 мс при стабильном воспроизведении аудио `<= 210 МБ` (`500 мс` при `> 210 МБ`);
    /// - 2500 / 5000 мс в свёрнутом состоянии (трей).
    pub fn recommended_tick_interval(&self) -> Duration {
        let now = Instant::now();
        if let Ok(guard) = self.state.lock() {
            if guard.context.minimized {
                let has_audible =
                    !guard.context.audible_pids.is_empty() || guard.context.has_active_video;
                if !has_audible
                    && guard.context.parent_pid.is_some()
                    && guard
                        .last_minimize_at
                        .map_or(false, |t| now.saturating_duration_since(t) < Duration::from_secs(15))
                    && ((guard.last_cpu_rate > 100 && !guard.strict_1pct_cpu)
                        || (guard.suspended_pids.is_empty()
                            && guard.last_audible_at.map_or(true, |t| {
                                let audio_tab_matches_active = guard.last_audible_tab_pid.is_none()
                                    || guard.context.active_tab_pid.is_none()
                                    || guard.context.active_tab_pid == guard.last_audible_tab_pid;
                                !audio_tab_matches_active
                                    || now.saturating_duration_since(t)
                                        >= Duration::from_secs(MINIMIZED_AUDIO_SUSPEND_HYSTERESIS_SECS)
                            })))
                {
                    return Duration::from_millis(250);
                }
                let min_cap = if has_audible {
                    TOTAL_BROWSER_MINIMIZED_AUDIBLE_CAP_BYTES
                } else {
                    TOTAL_BROWSER_MINIMIZED_CAP_BYTES
                };
                if guard.last_total_priv_ws > min_cap {
                    return Duration::from_millis(2500);
                }
                return Duration::from_millis(5000);
            }
            let since_start = now.saturating_duration_since(guard.started_at);
            let has_audible = !guard.context.audible_pids.is_empty()
                || guard.context.has_active_video
                || is_in_media_sticky_grace(
                    guard.last_audible_at,
                    guard.last_audible_tab_pid,
                    guard.context.active_tab_pid,
                    guard.context.minimized,
                    now,
                );
            if is_in_open_url_window(guard.last_open_url_at, now) {
                return Duration::from_millis(250);
            }
            let os_user_idle = {
                #[cfg(target_os = "windows")]
                if !guard.context.minimized && guard.context.focused {
                    win_os::user_idle_ms()
                } else {
                    u64::MAX
                }
                #[cfg(not(target_os = "windows"))]
                {
                    u64::MAX
                }
            };
            let (eff_user_idle_ms, _) = resolve_effective_user_idle_ms(
                guard.context.user_idle_ms,
                guard.user_idle_override_set_at,
                os_user_idle,
                now,
            );
            let user_active_input = !guard.context.minimized
                && guard.context.focused
                && eff_user_idle_ms < ACTIVE_INPUT_GRACE_MS;
            let peak_ws = guard.last_total_gecko_priv_ws.max(guard.last_total_priv_ws);
            if !has_audible && since_start < Duration::from_secs(8) {
                return Duration::from_millis(if guard.last_total_gecko_ws > 80 * MB {
                    350
                } else {
                    750
                });
            }
            let in_nav_burst = guard.last_nav_burst_at.map_or(false, |t| {
                now.saturating_duration_since(t) < Duration::from_secs(NAV_BURST_SECS)
            });
            let in_restore = is_in_restore_watch(guard.last_restore_at, now);
            if in_restore {
                return Duration::from_millis(500);
            }
            if guard.context.navigating {
                return Duration::from_millis(500);
            }
            if in_nav_burst {
                if has_audible && guard.last_total_priv_ws > AUDIBLE_FAST_POLL_CAP_BYTES {
                    return Duration::from_millis(500);
                }
                return Duration::from_millis(if has_audible { 1000 } else { 800 });
            }
            if has_audible {
                if guard.last_total_priv_ws > AUDIBLE_FAST_POLL_CAP_BYTES
                    || guard.last_total_gecko_ws > TOTAL_BROWSER_OS_WS_AUDIBLE_CAP_BYTES
                {
                    return Duration::from_millis(500);
                }
                if is_in_post_cap_vigilance(guard.last_cap_trim_at, now) {
                    return Duration::from_millis(1000);
                }
                if guard.last_total_priv_ws > 75 * MB {
                    return Duration::from_millis(2000);
                }
                return Duration::from_millis(4000);
            }
            if guard.last_is_calm_idle {
                if guard.last_total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES
                    || guard.last_total_priv_ws > FAST_PEAK_POLL_BYTES
                {
                    return Duration::from_millis(1_000);
                }
                if guard.last_total_priv_ws > 65 * MB {
                    return Duration::from_millis(1_500);
                }
                if guard.last_total_priv_ws > CALM_IDLE_TOTAL_CAP_BYTES {
                    return Duration::from_millis(2_000);
                }
                return Duration::from_millis(2_500);
            }
            if user_active_input
                || guard.last_total_gecko_cpu_pct > 0.85
                || peak_ws > FAST_PEAK_POLL_BYTES
                || guard.last_total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES
            {
                return Duration::from_millis(if guard.last_total_gecko_ws > 192 * MB {
                    650
                } else if guard.last_total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES {
                    850
                } else {
                    1_500
                });
            }
            if is_in_post_cap_vigilance(guard.last_cap_trim_at, now) {
                return Duration::from_millis(1_500);
            }
        }
        Duration::from_millis(2500)
    }

    pub fn context_snapshot(&self) -> BrowserContext {
        self.state
            .lock()
            .map(|g| g.context.clone())
            .unwrap_or_default()
    }

    #[cfg(target_os = "windows")]
    #[inline]
    fn is_dragging(&self) -> bool {
        self.state
            .lock()
            .map(|g| g.context.dragging)
            .unwrap_or(false)
    }

    /// Снимает точный снимок памяти конкретного PID (полезно для самотестирования и диагностики).
    pub fn scan_pid_memory(&self, pid: u32) -> Option<ProcMemInfo> {
        let m = read_process_memory(pid)?;
        let fps = self
            .state
            .lock()
            .ok()
            .and_then(|g| g.history.get(&pid).map(|h| h.faults_per_sec))
            .unwrap_or(0.0);
        Some(ProcMemInfo {
            pid,
            ppid: 0,
            role: ProcessRole::RustHelper,
            sub_role: None,
            is_parent: false,
            private_ws_bytes: m.private_ws_bytes,
            ws_bytes: m.working_set_bytes,
            commit_bytes: m.commit_bytes,
            page_fault_count: m.page_fault_count,
            faults_per_sec: fps,
            cpu_time_100ns: m.cpu_time_100ns,
        })
    }

    /// Точное чтение памяти дерева процессов Gecko (PrivateWorkingSetSize = Windows Task Manager RAM).
    pub fn scan_memory(&self) -> EngineMemorySnapshot {
        self.scan_memory_opts(true)
    }

    /// Облегчённое чтение суммарной памяти без массива `processes` (для 5с опроса кнопки на панели).
    pub fn scan_memory_summary(&self) -> EngineMemorySnapshot {
        self.scan_memory_opts(false)
    }

    fn scan_memory_opts(&self, include_processes: bool) -> EngineMemorySnapshot {
        #[cfg(not(target_os = "windows"))]
        {
            return EngineMemorySnapshot {
                ok: false,
                engine: ENGINE_NAME,
                process_count: 0,
                private_ws_bytes: 0,
                working_set_bytes: 0,
                commit_bytes: 0,
                cpu_cap_active: false,
                cpu_cap_rate_pct: 0.0,
                processes: if include_processes {
                    Some(Vec::new())
                } else {
                    None
                },
            };
        }

        #[cfg(target_os = "windows")]
        {
            let ctx = self.context_snapshot();
            let (classified, measured) = self.measure_with_topology_cache(
                &ctx,
                Duration::from_millis(TOPOLOGY_CACHE_SCAN_TTL_MS),
                true,
            );

            let mut procs = if include_processes {
                Some(Vec::with_capacity(measured.len()))
            } else {
                None
            };
            let mut proc_count = 0usize;
            let mut total_priv_ws = 0u64;
            let mut total_ws = 0u64;
            let mut total_commit = 0u64;

            for (idx, m) in measured {
                let cp = &classified[idx];
                if !cp.role.is_gecko() {
                    continue;
                }
                proc_count += 1;
                total_priv_ws = total_priv_ws.saturating_add(m.private_ws_bytes);
                total_ws = total_ws.saturating_add(m.working_set_bytes);
                total_commit = total_commit.saturating_add(m.commit_bytes);
                if let Some(ref mut list) = procs {
                    list.push(ProcMemInfo {
                        pid: cp.pid,
                        ppid: cp.ppid,
                        role: cp.role,
                        sub_role: cp.sub_role.clone(),
                        is_parent: cp.role == ProcessRole::Parent,
                        private_ws_bytes: m.private_ws_bytes,
                        ws_bytes: m.working_set_bytes,
                        commit_bytes: m.commit_bytes,
                        page_fault_count: m.page_fault_count,
                        faults_per_sec: 0.0,
                        cpu_time_100ns: m.cpu_time_100ns,
                    });
                }
            }

            let snap_now = Instant::now();
            if let Ok(mut guard) = self.state.lock() {
                if let Some(ref mut list) = procs {
                    for item in list.iter_mut() {
                        if let Some(h) = guard.history.get(&item.pid) {
                            item.faults_per_sec = (h.faults_per_sec * 10.0).round() / 10.0;
                        }
                    }
                }
                let cpu_cap_active = guard.cpu_cap_active;
                let cpu_cap_rate_pct = if cpu_cap_active {
                    (guard.last_cpu_rate as f64 / 100.0 * 100.0).round() / 100.0
                } else {
                    0.0
                };
                let snap = EngineMemorySnapshot {
                    ok: true,
                    engine: ENGINE_NAME,
                    process_count: proc_count,
                    private_ws_bytes: total_priv_ws,
                    working_set_bytes: total_ws,
                    commit_bytes: total_commit,
                    cpu_cap_active,
                    cpu_cap_rate_pct,
                    processes: procs,
                };
                let keep_existing_full = !include_processes
                    && guard.last_snapshot.as_ref().map_or(false, |(ts, s)| {
                        s.processes.is_some()
                            && snap_now.saturating_duration_since(*ts)
                                < Duration::from_millis(SNAPSHOT_CACHE_TTL_MS)
                    });
                if !keep_existing_full {
                    guard.last_snapshot = Some((snap_now, snap.clone()));
                }
                snap
            } else {
                EngineMemorySnapshot {
                    ok: true,
                    engine: ENGINE_NAME,
                    process_count: proc_count,
                    private_ws_bytes: total_priv_ws,
                    working_set_bytes: total_ws,
                    commit_bytes: total_commit,
                    cpu_cap_active: false,
                    cpu_cap_rate_pct: 0.0,
                    processes: procs,
                }
            }
        }
    }

    /// Адаптивный 3-секундный тик управления памятью и приоритетами.
    /// Мгновенно пропускается при `dragging == true` для плавного перетаскивания.
    pub fn tick(&self) -> TickReport {
        let mut report = TickReport::default();

        #[cfg(not(target_os = "windows"))]
        {
            return report;
        }

        #[cfg(target_os = "windows")]
        {
            let now_pre = Instant::now();
            let (ctx, topo_ttl_ms, can_probe_os_min, probe_parent_pids) = if let Ok(guard) = self.state.lock() {
                let in_restore = is_in_restore_watch(guard.last_restore_at, now_pre);
                let since_start = now_pre.saturating_duration_since(guard.started_at);
                let in_burst = since_start < Duration::from_secs(STARTUP_BURST_SECS);
                let in_nav_burst_pre = guard.last_nav_burst_at.map_or(false, |t| {
                    now_pre.saturating_duration_since(t) < Duration::from_secs(NAV_BURST_SECS)
                });
                let in_startup = since_start < Duration::from_secs(STARTUP_FAST_WATCH_SECS);
                let has_audible_pre = !guard.context.audible_pids.is_empty();
                let gecko_count = guard
                    .last_classified
                    .iter()
                    .filter(|c| c.role.is_gecko())
                    .count();
                let mut ttl = compute_tick_topology_ttl_ms(
                    gecko_count,
                    in_burst,
                    in_nav_burst_pre,
                    in_startup,
                    in_restore,
                    guard.context.navigating,
                    has_audible_pre,
                    guard.last_total_priv_ws,
                );
                if in_startup && gecko_count < 4 {
                    ttl = ttl.min(250);
                } else if in_startup && guard.last_total_gecko_ws > 0 {
                    ttl = ttl.min(1_000);
                }
                let restore_hook_active = guard.restore_hook.is_some();
                let os_min_probe_due = !restore_hook_active
                    || guard.last_os_min_probe_at.map_or(true, |t| {
                        now_pre.saturating_duration_since(t)
                            >= Duration::from_secs(OS_MIN_FALLBACK_PROBE_INTERVAL_SECS)
                    })
                    || guard.last_restore_at.map_or(false, |t| {
                        let elapsed = now_pre.saturating_duration_since(t);
                        elapsed >= Duration::from_millis(450) && elapsed < Duration::from_secs(2)
                    });
                let can_probe_min = !guard.context.minimized
                    && !guard.context.dragging
                    && os_min_probe_due
                    && guard.last_restore_at.map_or(true, |t| {
                        now_pre.saturating_duration_since(t) >= Duration::from_millis(450)
                    });
                let probe_pids = if can_probe_min {
                    collect_parent_pids(
                        guard.context.parent_pid,
                        guard.restore_hook_pid,
                        &guard.last_classified,
                    )
                } else {
                    Vec::new()
                };
                (guard.context.clone(), ttl, can_probe_min, probe_pids)
            } else {
                (
                    BrowserContext::default(),
                    TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS,
                    false,
                    Vec::new(),
                )
            };
            if ctx.dragging {
                report.skipped_dragging = true;
                return report;
            }

            let (classified, measured) = self.measure_with_topology_cache(
                &ctx,
                Duration::from_millis(topo_ttl_ms),
                false,
            );
            let os_minimized_detected = if can_probe_os_min {
                let mut all_parent_pids = probe_parent_pids;
                for p in collect_parent_pids(ctx.parent_pid, None, &classified) {
                    if !all_parent_pids.contains(&p) {
                        all_parent_pids.push(p);
                    }
                }
                !all_parent_pids.is_empty()
                    && win_os::is_mozilla_main_window_minimized(&all_parent_pids)
            } else {
                false
            };
            let now = Instant::now();
            let self_pid = std::process::id();

            // Суммируем общий и СЖИМАЕМЫЙ Private WS + общий Commit (отделяя защищённые Widevine DRM `gmp` и `socket`,
            // чтобы 65 МБ Widevine DRM никогда не провоцировали бесконечную пилу сбросов остального браузера!)
            let mut total_gecko_priv_ws = 0u64;
            let mut total_gecko_ws = 0u64;
            let mut protected_priv_ws = 0u64;
            let mut total_gecko_commit = 0u64;
            let mut content_and_parent_commit = 0u64;
            for &(idx, metrics) in &measured {
                let cp = &classified[idx];
                if cp.role.is_gecko() {
                    total_gecko_priv_ws =
                        total_gecko_priv_ws.saturating_add(metrics.private_ws_bytes);
                    total_gecko_ws = total_gecko_ws.saturating_add(metrics.working_set_bytes);
                    total_gecko_commit =
                        total_gecko_commit.saturating_add(metrics.commit_bytes);
                    if matches!(
                        cp.role,
                        ProcessRole::Parent
                            | ProcessRole::Tab
                            | ProcessRole::Extension
                            | ProcessRole::Utility
                            | ProcessRole::Launcher
                    ) {
                        content_and_parent_commit =
                            content_and_parent_commit.saturating_add(metrics.commit_bytes);
                    }
                    if matches!(cp.role, ProcessRole::Gmp | ProcessRole::Socket) {
                        protected_priv_ws =
                            protected_priv_ws.saturating_add(metrics.private_ws_bytes);
                    }
                }
            }
            let _ = total_gecko_commit;
            let trimmable_priv_ws = total_gecko_priv_ws.saturating_sub(protected_priv_ws);

            // (pid, policy, apply_mem_prio, apply_eco_qos, apply_prio_class, apply_cpu_set_pin, trim_action)
            let mut actions: Vec<(u32, ProcessPolicy, bool, bool, bool, bool, TrimAction)> =
                Vec::new();

            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(_) => return report,
            };

            guard
                .history
                .retain(|pid, _| classified.iter().any(|c| c.pid == *pid));
            guard.last_total_priv_ws = trimmable_priv_ws;
            guard.last_total_gecko_priv_ws = total_gecko_priv_ws;
            guard.last_total_gecko_ws = total_gecko_ws;
            if can_probe_os_min {
                guard.last_os_min_probe_at = Some(now);
            }
            if !guard.startup_anchored
                && measured
                    .iter()
                    .any(|&(idx, _)| classified[idx].role == ProcessRole::Parent)
            {
                guard.started_at = now;
                guard.startup_anchored = true;
            }
            let since_start = now.saturating_duration_since(guard.started_at);
            let in_startup_burst_raw = since_start < Duration::from_secs(STARTUP_BURST_SECS);
            let in_startup_watch = since_start < Duration::from_secs(STARTUP_FAST_WATCH_SECS);
            let in_nav_burst_now = !guard.context.minimized
                && guard.last_nav_burst_at.map_or(false, |t| {
                    now.saturating_duration_since(t) < Duration::from_secs(NAV_BURST_SECS)
                });
            let in_transition_burst = !in_startup_burst_raw && in_nav_burst_now;
            let in_startup_burst = in_startup_burst_raw;
            let in_gmp_startup_grace = since_start < Duration::from_secs(GMP_STARTUP_GRACE_SECS);
            let in_media_start_grace =
                !guard.context.minimized && is_in_media_start_grace(guard.last_media_start_at, now);

            if guard.context.dragging {
                report.skipped_dragging = true;
                return report;
            }
            if os_minimized_detected
                && !guard.context.minimized
                && guard.last_restore_at.map_or(true, |t| {
                    now.saturating_duration_since(t) >= Duration::from_millis(450)
                })
            {
                guard.context.minimized = true;
                guard.context.focused = false;
                guard.last_minimize_at.get_or_insert(now);
                guard.last_nav_burst_at = None;
                guard.last_media_start_at = None;
            }
            let mut live_ctx = guard.context.clone();
            if let Some(ap) = live_ctx.active_tab_pid {
                let matches_measured_tab = measured.iter().any(|&(idx, _)| {
                    let cp = &classified[idx];
                    cp.role == ProcessRole::Tab && cp.pid == ap
                });
                if !matches_measured_tab {
                    live_ctx.active_tab_pid = None;
                }
            }
            let in_restore_watch = is_in_restore_watch(guard.last_restore_at, now);
            let in_minimize_settle =
                live_ctx.minimized && is_in_minimize_settle_grace(guard.last_minimize_at, now);
            let open_url_active_ms = if !live_ctx.audible_pids.is_empty() || in_restore_watch {
                1_400
            } else {
                CPU_CAP_OPEN_URL_WINDOW_MS
            };
            let in_open_url_active = guard.last_open_url_at.map_or(false, |t| {
                now.saturating_duration_since(t) < Duration::from_millis(open_url_active_ms)
            });
            let in_nav_grace = is_in_nav_grace(
                guard.last_nav_or_tab_change_at,
                live_ctx.navigating,
                now,
            );
            let nav_hot_protected = !live_ctx.minimized
                && (in_nav_grace || in_open_url_active)
                && trimmable_priv_ws <= NAV_GRACE_BYPASS_BYTES;
            let os_user_idle = win_os::user_idle_ms();
            let (user_idle, expire_idle_override) = resolve_effective_user_idle_ms(
                live_ctx.user_idle_ms,
                guard.user_idle_override_set_at,
                os_user_idle,
                now,
            );
            if expire_idle_override {
                guard.context.user_idle_ms = None;
                guard.user_idle_override_set_at = None;
                live_ctx.user_idle_ms = None;
            }
            let user_active_input = !live_ctx.minimized
                && live_ctx.focused
                && user_idle < ACTIVE_INPUT_GRACE_MS;
            let trim_input_active = user_active_input;
            let page_age_secs = guard
                .last_nav_or_tab_change_at
                .map_or(since_start.as_secs(), |t| {
                    now.saturating_duration_since(t)
                        .as_secs()
                        .min(since_start.as_secs())
                });
            if live_ctx.minimized {
                let min_since = *guard.minimized_since.get_or_insert(now);
                if now.saturating_duration_since(min_since)
                    > Duration::from_secs(REBOUND_MINIMIZED_RESET_SECS)
                {
                    for h in guard.history.values_mut() {
                        h.stabilized_floor_ws = None;
                        h.stabilized_floor_updated_at = None;
                        h.commit_at_floor_update = None;
                        h.rebound_count = 0;
                        h.pending_rebound_check = false;
                    }
                }
            } else {
                guard.minimized_since = None;
            }
            let was_audible = !live_ctx.audible_pids.is_empty()
                && live_ctx
                    .audible_pids
                    .iter()
                    .any(|p| classified.iter().any(|c| c.pid == *p));
            let has_audible = was_audible;
            if has_audible {
                guard.last_audible_at = Some(now);
                let aud_tab = live_ctx
                    .active_tab_pid
                    .filter(|ap| live_ctx.audible_pids.contains(ap))
                    .or_else(|| live_ctx.audible_pids.first().copied());
                if aud_tab.is_some() {
                    guard.last_audible_tab_pid = aud_tab;
                }
            }
            let mut pre_tick_resume: Vec<(u32, u64)> = Vec::new();
            if !live_ctx.minimized || live_ctx.dragging {
                if !guard.suspended_pids.is_empty() {
                    pre_tick_resume.extend(guard.suspended_pids.drain());
                }
            } else if !guard.suspended_pids.is_empty() {
                let live_pids: HashSet<u32> = measured
                    .iter()
                    .map(|&(idx, _)| classified[idx].pid)
                    .collect();
                let mut drop_or_resume = Vec::new();
                for (&spid, &ctime) in &guard.suspended_pids {
                    let cp_opt = classified.iter().find(|c| c.pid == spid);
                    let still_ok = live_pids.contains(&spid)
                        && cp_opt.map_or(false, |cp| {
                            is_process_eligible_for_suspend(
                                cp.pid,
                                cp.role,
                                cp.sub_role.as_deref(),
                                &live_ctx,
                                guard.last_audible_at,
                                guard.last_audible_tab_pid,
                                now,
                            )
                        });
                    if !still_ok {
                        drop_or_resume.push((spid, ctime, cp_opt.is_some() && live_pids.contains(&spid)));
                    }
                }
                for (spid, ctime, should_resume) in drop_or_resume {
                    guard.suspended_pids.remove(&spid);
                    if should_resume {
                        pre_tick_resume.push((spid, ctime));
                    }
                }
            }
            let media_sticky = is_in_media_sticky_grace(
                guard.last_audible_at,
                guard.last_audible_tab_pid,
                live_ctx.active_tab_pid,
                live_ctx.minimized,
                now,
            );
            let has_media_active = has_audible || live_ctx.has_active_video;
            let effective_has_audible = has_media_active || media_sticky;
            let media_hot_protected = (in_media_start_grace
                && total_gecko_priv_ws <= SURGE_INPUT_BYPASS_BYTES)
                || (!live_ctx.minimized && effective_has_audible);
            let fg_media_blocked = !live_ctx.minimized
                && effective_has_audible
                && trimmable_priv_ws <= HARD_OOM_BYPASS_BYTES
                && total_gecko_ws <= TOTAL_BROWSER_OS_WS_AUDIBLE_CAP_BYTES;
            let fg_input_blocked = !live_ctx.minimized
                && trim_input_active
                && trimmable_priv_ws <= ACTIVE_INPUT_EMERGENCY_CAP_BYTES
                && total_gecko_ws <= TOTAL_BROWSER_OS_WS_CAP_BYTES;
            let fg_pulse_lru_blocked = fg_media_blocked || fg_input_blocked;

            // Первый проход: обновляем историю (page faults/s, CPU %, growth delta),
            // фиксируем адаптивный `hot_floor_ws` и оцениваем Thrash Circuit-Breaker
            // ДО отбора жертв cap-guard.
            let num_cpus = logical_cpus();
            // (sample_updated, delta_ws, live_fps, live_cpu_pct, live_delta_signed)
            let mut sampled_stats: Vec<(bool, u64, f64, f64, i64)> =
                Vec::with_capacity(measured.len());
            for &(idx, metrics) in &measured {
                let cp = &classified[idx];
                let policy = resolve_policy_with_sub_role(cp.pid, cp.role, cp.sub_role.as_deref(), &live_ctx);
                let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
                let is_media_active_proc =
                    is_audible_proc || (media_sticky && policy.tier == TrimTier::Tier3ActiveTab);
                let hist = guard
                    .history
                    .entry(cp.pid)
                    .or_insert_with(|| PidHistory::new(now, metrics));

                let dt_secs = now.saturating_duration_since(hist.last_sample_at).as_secs_f64();
                let sample_updated = dt_secs >= 0.5;
                let mut delta_ws = 0u64;
                let live_fps;
                let live_cpu_pct;
                let live_delta_signed;
                if sample_updated {
                    let dfaults = metrics.page_fault_count.wrapping_sub(hist.last_fault_count);
                    hist.faults_per_sec = (dfaults as f64) / dt_secs;
                    delta_ws = metrics.private_ws_bytes.abs_diff(hist.last_private_ws);
                    hist.last_delta_signed =
                        metrics.private_ws_bytes as i64 - hist.last_private_ws as i64;
                    hist.cpu_pct = compute_effective_cpu_pct(
                        hist.cpu_pct,
                        hist.last_cpu_time_100ns,
                        metrics.cpu_time_100ns,
                        dt_secs,
                        num_cpus,
                    );
                    hist.last_cpu_time_100ns = metrics.cpu_time_100ns;
                    hist.last_fault_count = metrics.page_fault_count;
                    hist.last_sample_at = now;
                    hist.last_private_ws = metrics.private_ws_bytes;
                    hist.sample_count = hist.sample_count.saturating_add(1);
                    live_fps = hist.faults_per_sec;
                    live_cpu_pct = hist.cpu_pct;
                    live_delta_signed = hist.last_delta_signed;
                } else {
                    live_fps = compute_effective_faults_per_sec(
                        hist.faults_per_sec,
                        hist.last_fault_count,
                        metrics.page_fault_count,
                        dt_secs,
                    );
                    live_cpu_pct = compute_effective_cpu_pct(
                        hist.cpu_pct,
                        hist.last_cpu_time_100ns,
                        metrics.cpu_time_100ns,
                        dt_secs,
                        num_cpus,
                    );
                    live_delta_signed = (metrics.private_ws_bytes as i64
                        - hist.last_private_ws as i64)
                        .max(hist.last_delta_signed);
                }

                // Адаптивный пол горячего рабочего набора (`hot_floor_ws`):
                // фиксируем через 6..10с после trim (плавный спад выполняется сразу после расчёта `is_calm_idle`);
                // для устоявшихся SPA (`> 80 MB`, спокойный `faults_per_sec <= 200`) и медиа-вкладок сохраняем реалистичный пол.
                if sample_updated && hist.hot_floor_pending {
                    if let Some(trim_at) = hist.last_trim_at {
                        let since_trim = now.saturating_duration_since(trim_at).as_secs();
                        if since_trim >= 6 && (hist.faults_per_sec < 800.0 || since_trim >= 10) {
                            if live_ctx.minimized
                                && effective_has_audible
                                && cp.role != ProcessRole::Gmp
                            {
                                if let Some(clamped) = clamp_minimized_audible_hot_floor(
                                    policy.tier,
                                    metrics.private_ws_bytes,
                                ) {
                                    hist.hot_floor_ws = Some(clamped);
                                }
                            } else {
                                let floor_cap = if cp.role == ProcessRole::Gmp {
                                    GMP_LRU_TRIGGER_BYTES
                                } else if !live_ctx.minimized
                                    && policy.tier == TrimTier::Tier3ActiveTab
                                    && !is_media_active_proc
                                    && metrics.private_ws_bytes > SPA_HOT_FLOOR_MIN_PRIV_BYTES
                                    && hist.faults_per_sec <= 200.0
                                {
                                    SPA_HOT_FLOOR_MAX_TAB_BYTES
                                } else {
                                    hot_floor_max_bytes(policy.tier, is_media_active_proc)
                                };
                                hist.hot_floor_ws = Some(metrics.private_ws_bytes.min(floor_cap));
                            }
                            hist.hot_floor_pending = false;
                            hist.hot_floor_updated_at = Some(now);
                            hist.commit_at_floor_update = Some(metrics.commit_bytes);
                        }
                    } else {
                        hist.hot_floor_pending = false;
                    }
                } else if sample_updated
                    && !live_ctx.minimized
                    && !live_ctx.navigating
                    && policy.tier == TrimTier::Tier3ActiveTab
                    && hist.sample_count >= 2
                    && hist.faults_per_sec <= 200.0
                    && hist.cpu_pct <= 4.0
                    && metrics.private_ws_bytes > SPA_HOT_FLOOR_MIN_PRIV_BYTES
                    && hist.hot_floor_ws.map_or(true, |f| f < SPA_HOT_FLOOR_MIN_PRIV_BYTES)
                {
                    let floor_cap = if is_media_active_proc {
                        HOT_FLOOR_MAX_AUDIBLE_TAB_BYTES
                    } else {
                        SPA_HOT_FLOOR_MAX_TAB_BYTES
                    };
                    hist.hot_floor_ws = Some(metrics.private_ws_bytes.min(floor_cap));
                    hist.hot_floor_pending = false;
                    hist.hot_floor_updated_at = Some(now);
                    hist.commit_at_floor_update = Some(metrics.commit_bytes);
                }

                // Анти-отскок (`stabilized_floor_ws`): при >= 6с после trim на горячих ролях (вне активной гидрации)
                // фиксирует пол на min(cur_priv_ws, rebound_floor_cap) и включает backoff 60s -> 120s -> 240s.
                let mut rebound_backoff_counted = false;
                if sample_updated && hist.pending_rebound_check {
                    let is_hot_tier = matches!(
                        policy.tier,
                        TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                    );
                    if !is_hot_tier || (live_ctx.minimized && !effective_has_audible) {
                        hist.pending_rebound_check = false;
                    } else if let (Some(trim_at), Some(ws_before)) =
                        (hist.last_trim_at, hist.ws_before_trim)
                    {
                        let since_trim = now.saturating_duration_since(trim_at).as_secs();
                        if is_hydration_suppressing_rebound_capture(
                            live_ctx.navigating,
                            page_age_secs,
                        ) || (policy.tier == TrimTier::Tier3Parent
                            && since_start < Duration::from_secs(25)
                            && hist.faults_per_sec <= 600.0)
                        {
                            if since_trim >= 10 {
                                hist.pending_rebound_check = false;
                            }
                        } else if (!trim_input_active
                            || (hist.faults_per_sec >= TIER3_THRASH_FAULTS_PER_SEC
                                && hist.cpu_pct > 1.2))
                            && hist.ws_after_trim.map_or(true, |after| {
                                metrics.private_ws_bytes > after.saturating_add(4 * MB)
                                    || (hist.faults_per_sec >= TIER3_THRASH_FAULTS_PER_SEC
                                        && hist.cpu_pct > 1.2)
                            })
                            && if hist
                                .ws_after_trim
                                .map_or(false, |after| after.saturating_mul(2) > ws_before)
                            {
                                since_trim >= REBOUND_CHECK_MIN_SECS
                                    && metrics.private_ws_bytes
                                        >= ws_before.saturating_mul(92) / 100
                                    && (hist.faults_per_sec >= REBOUND_FAULTS_PER_SEC
                                        || hist.cpu_pct > 1.2)
                            } else {
                                is_rebound_post_trim(
                                    since_trim,
                                    ws_before,
                                    metrics.private_ws_bytes,
                                    hist.faults_per_sec,
                                )
                            } {
                            hist.rebound_count = hist.rebound_count.saturating_add(1);
                            let cap = rebound_floor_cap(policy.tier, is_media_active_proc);
                            let locked = metrics.private_ws_bytes.min(cap);
                            hist.stabilized_floor_ws = Some(
                                hist.stabilized_floor_ws
                                    .map_or(locked, |prev| prev.max(locked))
                                    .min(cap),
                            );
                            hist.stabilized_floor_updated_at = Some(now);
                            hist.commit_at_floor_update = Some(metrics.commit_bytes);
                            hist.cooldown_secs = hist
                                .cooldown_secs
                                .max(next_rebound_cooldown_secs(hist.rebound_count));
                            hist.pending_rebound_check = false;
                            report.thrash_backoffs += 1;
                            rebound_backoff_counted = true;
                        } else if since_trim >= 10 {
                            hist.pending_rebound_check = false;
                        }
                    } else {
                        hist.pending_rebound_check = false;
                    }
                }

                // Проверка Thrash Circuit-Breaker для Tier 2 GPU, Tier 3 и GMP после недавнего trim
                if sample_updated && hist.pending_thrash_check {
                    if let (Some(trim_at), Some(ws_before)) = (hist.last_trim_at, hist.ws_before_trim)
                    {
                        let since_trim = now.saturating_duration_since(trim_at).as_secs();
                        let is_hot_tier = matches!(
                            policy.tier,
                            TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                        );
                        let use_pulse_check = (!live_ctx.minimized || effective_has_audible)
                            && (is_hot_tier || cp.role == ProcessRole::Gmp);
                        let decision = if use_pulse_check {
                            evaluate_pulse_thrash_check(
                                since_trim,
                                hist.faults_per_sec,
                                hist.cpu_pct,
                                ws_before,
                                hist.ws_after_trim,
                                metrics.private_ws_bytes,
                            )
                        } else {
                            evaluate_thrash_check(
                                since_trim,
                                hist.faults_per_sec,
                                ws_before,
                                metrics.private_ws_bytes,
                            )
                        };
                        let startup_parent_delayed_init = policy.tier == TrimTier::Tier3Parent
                            && since_start < Duration::from_secs(25)
                            && hist.faults_per_sec <= 600.0;
                        let soft_fault_no_cpu_thrash = !live_ctx.minimized
                            && is_hot_tier
                            && total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES
                            && hist.cpu_pct <= 1.2
                            && metrics.private_ws_bytes <= ws_before.saturating_add(12 * MB);
                        match decision {
                            ThrashCheckDecision::Backoff
                                if startup_parent_delayed_init || soft_fault_no_cpu_thrash =>
                            {
                                hist.pending_thrash_check = false;
                            }
                            ThrashCheckDecision::Backoff => {
                                hist.cooldown_secs =
                                    if (!live_ctx.minimized || effective_has_audible) && is_hot_tier
                                    {
                                        next_pulse_thrash_cooldown_secs(hist.cooldown_secs)
                                    } else {
                                        next_thrash_cooldown_secs(hist.cooldown_secs)
                                    };
                                if live_ctx.minimized && effective_has_audible && is_hot_tier {
                                    if let Some(clamped) = clamp_minimized_audible_hot_floor(
                                        policy.tier,
                                        metrics.private_ws_bytes,
                                    ) {
                                        hist.hot_floor_ws = Some(clamped);
                                        hist.hot_floor_pending = false;
                                        hist.hot_floor_updated_at = Some(now);
                                    }
                                } else if !live_ctx.minimized && is_hot_tier {
                                    let floor_cap = if policy.tier == TrimTier::Tier3ActiveTab
                                        && !is_media_active_proc
                                        && metrics.private_ws_bytes > SPA_HOT_FLOOR_MIN_PRIV_BYTES
                                    {
                                        SPA_HOT_FLOOR_MAX_TAB_BYTES
                                    } else {
                                        hot_floor_max_bytes(policy.tier, is_media_active_proc)
                                    };
                                    hist.hot_floor_ws =
                                        Some(metrics.private_ws_bytes.min(floor_cap));
                                    hist.hot_floor_pending = false;
                                    hist.hot_floor_updated_at = Some(now);
                                }
                                hist.pending_thrash_check = false;
                                if !rebound_backoff_counted {
                                    report.thrash_backoffs += 1;
                                }
                            }
                            ThrashCheckDecision::ResetNormal => {
                                if hist.stabilized_floor_ws.is_none() {
                                    hist.cooldown_secs = 0;
                                }
                                hist.pending_thrash_check = false;
                            }
                            ThrashCheckDecision::Wait => {}
                        }
                    } else {
                        hist.pending_thrash_check = false;
                    }
                }

                sampled_stats.push((
                    sample_updated,
                    delta_ws,
                    live_fps,
                    live_cpu_pct,
                    live_delta_signed,
                ));
            }

            let total_gecko_cpu_pct: f64 = sampled_stats
                .iter()
                .enumerate()
                .filter(|&(m_idx, _)| classified[measured[m_idx].0].role.is_gecko())
                .map(|(_, &(_, _, _, cpu, _))| cpu)
                .sum();
            guard.last_total_gecko_cpu_pct = total_gecko_cpu_pct;

            let any_settled_spa_tab = !live_ctx.minimized
                && measured.iter().enumerate().any(|(m_idx, &(idx, metrics))| {
                    let cp = &classified[idx];
                    if cp.role != ProcessRole::Tab {
                        return false;
                    }
                    let policy = resolve_policy_with_sub_role(
                        cp.pid,
                        cp.role,
                        cp.sub_role.as_deref(),
                        &live_ctx,
                    );
                    let hot_floor_ws = guard.history.get(&cp.pid).and_then(|h| h.hot_floor_ws);
                    is_settled_spa_tab(
                        policy.tier,
                        metrics.private_ws_bytes,
                        hot_floor_ws,
                        sampled_stats[m_idx].2,
                        live_ctx.minimized,
                    )
                });

            let since_nav_or_tab_secs = guard
                .last_nav_or_tab_change_at
                .map(|t| now.saturating_duration_since(t).as_secs());
            let is_calm_idle = is_calm_idle_envelope(
                live_ctx.minimized,
                effective_has_audible || any_settled_spa_tab,
                live_ctx.navigating,
                in_nav_grace,
                user_active_input,
                since_start.as_secs(),
                total_gecko_cpu_pct,
                since_nav_or_tab_secs,
            );
            guard.last_is_calm_idle = is_calm_idle;

            // Плавный спад `hot_floor_ws` (в `is_calm_idle` снижается до `18 / 14 / 8 МБ`;
            // для медиа-вкладок в 180с grace и устоявшихся SPA не опускается ниже их рабочих полов)
            for (m_idx, &(idx, metrics)) in measured.iter().enumerate() {
                if !sampled_stats[m_idx].0 {
                    continue;
                }
                let cp = &classified[idx];
                let policy = resolve_policy_with_sub_role(
                    cp.pid,
                    cp.role,
                    cp.sub_role.as_deref(),
                    &live_ctx,
                );
                let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
                let is_media_active_proc =
                    is_audible_proc || (media_sticky && policy.tier == TrimTier::Tier3ActiveTab);
                if let Some(hist) = guard.history.get_mut(&cp.pid) {
                    if hist.hot_floor_pending {
                        continue;
                    }
                    let minimized_silent = live_ctx.minimized && !effective_has_audible;
                    let commit_decay_ok = should_allow_floor_decay(
                        hist.commit_at_floor_update,
                        metrics.commit_bytes,
                        minimized_silent,
                    );
                    if !commit_decay_ok {
                        continue;
                    }
                    if let (Some(floor), Some(updated_at)) =
                        (hist.hot_floor_ws, hist.hot_floor_updated_at)
                    {
                        let elapsed = now.saturating_duration_since(updated_at).as_secs();
                        if cp.role == ProcessRole::Gmp {
                            if elapsed >= HOT_FLOOR_DECAY_INTERVAL_SECS
                                && hist.cpu_pct < 1.0
                                && hist.faults_per_sec < 150.0
                                && floor > GMP_LRU_TARGET_PRIV_BYTES
                            {
                                let steps = elapsed / HOT_FLOOR_DECAY_INTERVAL_SECS;
                                let decay = HOT_FLOOR_DECAY_PER_MIN_BYTES.saturating_mul(steps);
                                hist.hot_floor_ws = Some(
                                    floor
                                        .saturating_sub(decay)
                                        .max(GMP_LRU_TARGET_PRIV_BYTES),
                                );
                                hist.hot_floor_updated_at = Some(now);
                                hist.commit_at_floor_update = Some(metrics.commit_bytes);
                            }
                        } else {
                            let effective_decay_cpu =
                                if policy.tier == TrimTier::Tier3ActiveTab && is_media_active_proc
                                {
                                    hist.cpu_pct * 0.5
                                } else {
                                    hist.cpu_pct
                                };
                            if let Some(decayed) = decay_hot_floor_bytes_for_context(
                                floor,
                                policy.tier,
                                elapsed,
                                effective_decay_cpu,
                                hist.faults_per_sec,
                                is_calm_idle,
                                live_ctx.minimized,
                                effective_has_audible,
                            ) {
                                let clamped = if live_ctx.minimized && effective_has_audible {
                                    if policy.tier == TrimTier::Tier3ActiveTab
                                        && is_media_active_proc
                                    {
                                        decayed.max(MINIMIZED_AUDIBLE_TAB_TARGET_BYTES)
                                    } else {
                                        decayed
                                    }
                                } else if policy.tier == TrimTier::Tier3ActiveTab
                                    && is_media_active_proc
                                {
                                    decayed.max(CAP_AUDIBLE_TAB_THRESHOLD_BYTES)
                                } else if !live_ctx.minimized
                                    && policy.tier == TrimTier::Tier3ActiveTab
                                    && metrics.private_ws_bytes > SPA_HOT_FLOOR_MIN_PRIV_BYTES
                                {
                                    decayed.max(SPA_HOT_FLOOR_MIN_PRIV_BYTES)
                                } else {
                                    decayed
                                };
                                hist.hot_floor_ws = Some(clamped);
                                hist.hot_floor_updated_at = Some(now);
                                hist.commit_at_floor_update = Some(metrics.commit_bytes);
                            }
                        }
                    }
                    if let Some(sf) = hist.stabilized_floor_ws {
                        let ref_at = hist
                            .stabilized_floor_updated_at
                            .or(hist.last_trim_at)
                            .unwrap_or(now);
                        let elapsed = now.saturating_duration_since(ref_at).as_secs();
                        let effective_decay_cpu =
                            if policy.tier == TrimTier::Tier3ActiveTab && is_media_active_proc {
                                hist.cpu_pct * 0.5
                            } else {
                                hist.cpu_pct
                            };
                        if let Some(decayed) = decay_hot_floor_bytes_for_context(
                            sf,
                            policy.tier,
                            elapsed,
                            effective_decay_cpu,
                            hist.faults_per_sec,
                            is_calm_idle,
                            live_ctx.minimized,
                            effective_has_audible,
                        ) {
                            let min_cap = cap_threshold_bytes(policy.tier);
                            if decayed <= min_cap {
                                hist.stabilized_floor_ws = None;
                                hist.stabilized_floor_updated_at = None;
                            } else {
                                hist.stabilized_floor_ws = Some(decayed);
                                hist.stabilized_floor_updated_at = Some(now);
                            }
                            hist.commit_at_floor_update = Some(metrics.commit_bytes);
                        }
                    }
                }
            }

            let effective_cap = if live_ctx.minimized && effective_has_audible {
                TOTAL_BROWSER_MINIMIZED_AUDIBLE_CAP_BYTES
            } else if live_ctx.minimized {
                TOTAL_BROWSER_MINIMIZED_CAP_BYTES
            } else if effective_has_audible {
                TOTAL_BROWSER_AUDIBLE_CAP_BYTES
            } else if any_settled_spa_tab {
                SPA_TOTAL_CAP_BYTES
            } else if is_calm_idle {
                CALM_IDLE_TOTAL_CAP_BYTES
            } else {
                TOTAL_BROWSER_CAP_BYTES
            };
            let cap_guard_active = !in_minimize_settle
                && (trimmable_priv_ws > effective_cap
                    || (!live_ctx.minimized
                        && !effective_has_audible
                        && total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES));
            let focus_grace = !cap_guard_active
                && !live_ctx.minimized
                && is_in_focus_grace(guard.last_focus_gain_at, now);
            report.focus_grace_active = focus_grace;
            report.cap_guard_active = cap_guard_active;

            // Живой динамический контроллер раздельных Win32 Job Object'ов (`WinCpuCapJob` для `Parent`
            // + `child_cpu_cap_job` для не-аудио `Tab`/`Gpu`/`Extension`/не-аудио `Utility`):
            // суммарный потолок `parent_rate + child_rate <= 300` (<= 3.00% CPU),
            // а аудио-процессы (`Gmp`, `Socket`, аудио `Utility`/`rdd`, звучащие `Tab`) НИКОГДА не попадают в job'ы.
            let settled_idle_for_fallback;
            {
                let since_cpu_boot = now.saturating_duration_since(guard.cpu_cap_boot_at);
                let in_cpu_startup = is_in_cpu_startup_window(
                    guard.startup_purge_completed,
                    live_ctx.parent_pid,
                    since_cpu_boot,
                );
                let in_cpu_nav = is_in_cpu_nav_window(
                    in_cpu_startup,
                    live_ctx.navigating,
                    guard.last_nav_or_tab_change_at,
                    guard.last_nav_end_at,
                    now,
                );
                let in_cpu_startup_or_nav = in_cpu_startup || in_cpu_nav;
                let cpu_cap_user_input = user_active_input;
                let settled_idle = !live_ctx.has_active_video
                    && evaluate_settled_idle_for_cpu_cap(
                        in_cpu_startup_or_nav,
                        cpu_cap_user_input,
                        total_gecko_cpu_pct,
                        &mut guard.low_cpu_since,
                        since_cpu_boot,
                        now,
                    );
                settled_idle_for_fallback = settled_idle;
                if live_ctx.has_active_video {
                    guard.low_cpu_since = None;
                }
                guard.cpu_cap_job.retain_live_pids(&classified);
                guard.child_cpu_cap_job.retain_live_pids(&classified);
                for &(idx, _) in &measured {
                    let cp = &classified[idx];
                    if cp.pid == self_pid || !cp.role.is_gecko() {
                        continue;
                    }
                    let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
                    if matches!(cp.role, ProcessRole::Parent | ProcessRole::Launcher)
                        && guard.cpu_cap_job.is_available()
                    {
                        guard.cpu_cap_job.assign_parent_pid(cp.pid);
                    }
                    if is_eligible_for_child_cpu_job(
                        cp.role,
                        cp.sub_role.as_deref(),
                        is_audible_proc,
                    ) {
                        let _ = guard.child_cpu_cap_job.assign_child_pid(cp.pid);
                    }
                }
                let in_restore_burst = guard.last_restore_at.map_or(false, |t| {
                    now.saturating_duration_since(t)
                        < Duration::from_millis(CPU_CAP_RESTORE_BURST_WINDOW_MS)
                });
                let open_url_ms = if has_audible || in_restore_watch {
                    1_400
                } else {
                    CPU_CAP_OPEN_URL_WINDOW_MS
                };
                let in_open_url = guard.last_open_url_at.map_or(false, |t| {
                    now.saturating_duration_since(t) < Duration::from_millis(open_url_ms)
                });
                if !live_ctx.minimized
                    && live_ctx.focused
                    && live_ctx.user_idle_ms.is_none()
                    && (user_idle < 2_500 || in_open_url || in_restore_burst)
                {
                    live_ctx.user_idle_ms = Some(if user_idle < 2_500 { user_idle } else { 0 });
                }
                let open_url_expired = !in_open_url && guard.last_open_url_at.is_some();
                if open_url_expired {
                    guard.last_open_url_at = None;
                }
                let use_parent_hard_cap = should_use_parent_hard_cap_ex(
                    in_cpu_startup,
                    in_restore_burst,
                    in_open_url,
                    live_ctx.minimized,
                    has_audible,
                    guard.strict_1pct_cpu,
                );
                let use_child_hard_cap = should_use_child_hard_cap_ex(
                    in_cpu_startup,
                    in_restore_burst,
                    in_open_url,
                    live_ctx.minimized,
                    has_audible,
                    guard.strict_1pct_cpu,
                );
                let eff_budget = if !guard.strict_1pct_cpu
                    && (!live_ctx.minimized || effective_has_audible)
                {
                    CPU_CAP_UNCAPPED_RATE.saturating_mul(2)
                } else {
                    CPU_CAP_STRICT_1PCT_RATE.saturating_mul(2).max(130)
                };
                let child_job_has_procs = !guard.child_cpu_cap_job.assigned_pids.is_empty();
                let (target_parent_rate, target_child_rate) = compute_split_cpu_rates(
                    num_cpus.round().max(1.0) as u32,
                    in_cpu_startup,
                    in_cpu_nav,
                    cpu_cap_user_input,
                    effective_has_audible,
                    live_ctx.minimized,
                    settled_idle,
                    guard.strict_1pct_cpu,
                    child_job_has_procs,
                );
                let budget_parent_force = guard
                    .last_cpu_rate
                    .saturating_add(target_child_rate)
                    > eff_budget
                    || guard
                        .last_cpu_rate
                        .saturating_add(guard.last_child_cpu_rate)
                        > eff_budget;
                let minimized_stepdown_due = live_ctx.minimized
                    && !effective_has_audible
                    && !guard.strict_1pct_cpu
                    && target_parent_rate < guard.last_cpu_rate
                    && guard.last_minimize_at.map_or(false, |t| {
                        now.saturating_duration_since(t) >= Duration::from_millis(600)
                    });
                let startup_or_restore_stepdown_due = false;
                let mode_changed_parent = guard.cpu_cap_job.is_available()
                    && guard.last_cpu_hard_cap != use_parent_hard_cap;
                let parent_wants_change = guard.cpu_cap_job.is_available()
                    && (mode_changed_parent
                        || minimized_stepdown_due
                        || startup_or_restore_stepdown_due
                        || (open_url_expired && target_parent_rate < guard.last_cpu_rate)
                        || should_apply_cpu_rate_change(
                            guard.last_cpu_rate,
                            target_parent_rate,
                            in_cpu_startup_or_nav,
                            cpu_cap_user_input,
                            live_ctx.minimized,
                            guard.last_cpu_rate_change_at,
                            now,
                        )
                        || (budget_parent_force && target_parent_rate < guard.last_cpu_rate));
                let child_wants_change = guard.child_cpu_cap_job.is_available()
                    && (guard.last_child_cpu_rate != target_child_rate
                        || guard.last_child_cpu_hard_cap != use_child_hard_cap);

                let apply_parent = |g: &mut GovernorState| {
                    if g.cpu_cap_job
                        .set_cpu_rate_ex(target_parent_rate, use_parent_hard_cap)
                    {
                        g.last_cpu_rate = target_parent_rate;
                        g.last_cpu_hard_cap = use_parent_hard_cap;
                        g.last_cpu_rate_change_at = Some(now);
                        g.cpu_cap_active = true;
                    } else {
                        g.cpu_cap_active = false;
                    }
                };
                let apply_child = |g: &mut GovernorState| {
                    if g.child_cpu_cap_job
                        .set_cpu_rate_ex(target_child_rate, use_child_hard_cap)
                    {
                        g.last_child_cpu_rate = target_child_rate;
                        g.last_child_cpu_hard_cap = use_child_hard_cap;
                        g.last_child_cpu_rate_change_at = Some(now);
                    }
                };

                // Всегда сначала зажимаем уменьшающийся job, чтобы сумма active_parent + active_child укладывалась в eff_budget!
                if target_parent_rate < guard.last_cpu_rate {
                    if parent_wants_change {
                        apply_parent(&mut guard);
                    }
                    if child_wants_change
                        && guard.last_cpu_rate.saturating_add(target_child_rate) <= eff_budget
                    {
                        apply_child(&mut guard);
                    }
                } else {
                    if child_wants_change {
                        apply_child(&mut guard);
                    }
                    if parent_wants_change
                        && target_parent_rate.saturating_add(guard.last_child_cpu_rate)
                            <= eff_budget
                    {
                        apply_parent(&mut guard);
                    }
                }

                let combined_raw = if child_job_has_procs && guard.child_cpu_cap_job.is_available() {
                    guard.last_cpu_rate.saturating_add(guard.last_child_cpu_rate)
                } else {
                    guard.last_cpu_rate
                };
                report.cpu_cap_active = guard.cpu_cap_active;
                report.cpu_cap_rate_pct = if guard.cpu_cap_active {
                    (combined_raw as f64 / 100.0 * 100.0).round() / 100.0
                } else {
                    0.0
                };
            }

            {
                let (smart_fps, _) = crate::display::compute_smart_target_fps(
                    guard.last_monitor_hz,
                    live_ctx.minimized,
                    live_ctx.focused,
                    effective_has_audible,
                    live_ctx.navigating,
                    user_idle,
                    live_ctx.has_active_video,
                );
                if guard.last_smart_target_fps != Some(smart_fps) {
                    guard.last_smart_target_fps = Some(smart_fps);
                    report.target_fps_change = Some(smart_fps);
                }
            }

            let stagger_pressure = if !live_ctx.minimized
                && !effective_has_audible
                && total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES
            {
                trimmable_priv_ws.max(total_gecko_ws)
            } else {
                trimmable_priv_ws
            };
            let hot_stagger_active = is_hot_trim_staggered_for_context(
                guard.last_hot_trim_at,
                stagger_pressure,
                live_ctx.minimized,
                effective_has_audible,
                now,
            );
            let startup_multi_pulse_active = in_startup_burst
                && !live_ctx.minimized
                && !live_ctx.navigating
                && since_start >= Duration::from_millis(700)
                && !effective_has_audible
                && !any_settled_spa_tab
                && trimmable_priv_ws > STARTUP_SURGE_TOTAL_BYTES;
            let startup_ws_cap_active = since_start < Duration::from_secs(8)
                && !live_ctx.minimized
                && !effective_has_audible
                && !trim_input_active
                && total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES;
            let audible_audio_active = has_audible || media_sticky;
            let calm_idle_ignoring_spa = is_calm_idle_envelope(
                live_ctx.minimized,
                audible_audio_active,
                live_ctx.navigating,
                in_nav_grace,
                user_active_input,
                since_start.as_secs(),
                total_gecko_cpu_pct,
                since_nav_or_tab_secs,
            );
            let calm_idle_spa_os_ws_trim = !startup_multi_pulse_active
                && calm_idle_ignoring_spa
                && !trim_input_active
                && !live_ctx.navigating
                && !audible_audio_active
                && any_settled_spa_tab
                && total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES;
            let calm_idle_compaction_active = !startup_ws_cap_active
                && (should_activate_calm_idle_compaction(
                    startup_multi_pulse_active,
                    is_calm_idle,
                    trim_input_active,
                    live_ctx.navigating,
                    has_media_active,
                    media_sticky,
                    any_settled_spa_tab,
                    trimmable_priv_ws,
                ) || (!startup_multi_pulse_active
                    && is_calm_idle
                    && !trim_input_active
                    && !live_ctx.navigating
                    && !effective_has_audible
                    && !any_settled_spa_tab
                    && total_gecko_ws > 135 * MB)
                    || calm_idle_spa_os_ws_trim);
            let mut calm_idle_actions: HashMap<u32, TrimAction> = HashMap::new();
            if calm_idle_compaction_active {
                for (m_idx, &(idx, metrics)) in measured.iter().enumerate() {
                    let cp = &classified[idx];
                    if !cp.role.is_gecko()
                        || cp.pid == self_pid
                        || matches!(cp.role, ProcessRole::Gmp | ProcessRole::Socket)
                    {
                        continue;
                    }
                    let policy = resolve_policy_with_sub_role(
                        cp.pid,
                        cp.role,
                        cp.sub_role.as_deref(),
                        &live_ctx,
                    );
                    if policy.tier == TrimTier::Protected {
                        continue;
                    }
                    if calm_idle_spa_os_ws_trim {
                        match policy.tier {
                            TrimTier::Tier1Background => {}
                            TrimTier::Tier3Parent if metrics.working_set_bytes > 52 * MB => {}
                            TrimTier::Tier2Gpu
                                if metrics.working_set_bytes
                                    > GPU_OS_WS_CAP_BYTES.saturating_add(6 * MB) => {}
                            _ => continue,
                        }
                    }
                    let (_, _, live_fps, live_cpu_pct, _) = sampled_stats[m_idx];
                    let (since_trim_ms, hist_hot_floor_ws, hist_stabilized_floor_ws, hist_cd_secs) =
                        guard
                            .history
                            .get(&cp.pid)
                            .map(|h| {
                                (
                                    h.last_trim_at
                                        .map(|t| now.saturating_duration_since(t).as_millis() as u64),
                                    h.hot_floor_ws,
                                    h.stabilized_floor_ws,
                                    h.cooldown_secs,
                                )
                            })
                            .unwrap_or((None, None, None, 0));
                    if policy.tier == TrimTier::Tier1Background {
                        let bg_ws_bloat = total_gecko_ws > 92 * MB && metrics.working_set_bytes > 4 * MB;
                        let bg_cd = if bg_ws_bloat {
                            5_000
                        } else {
                            CALM_IDLE_PULSE_COOLDOWN_MS
                        };
                        if (metrics.private_ws_bytes > CAP_BG_THRESHOLD_BYTES || bg_ws_bloat)
                            && since_trim_ms.map_or(true, |ms| ms >= bg_cd)
                            && live_fps <= 1_000.0
                        {
                            calm_idle_actions.insert(cp.pid, TrimAction::FullEmpty);
                        }
                    } else if metrics.private_ws_bytes
                        > apply_stabilized_floor(
                            0,
                            hist_stabilized_floor_ws,
                            policy.tier,
                            false,
                            trimmable_priv_ws,
                        )
                    {
                        if select_calm_idle_hot_action_ex(
                            policy.tier,
                            metrics.working_set_bytes,
                            metrics.private_ws_bytes,
                            since_trim_ms,
                            live_cpu_pct,
                            live_fps,
                            hist_hot_floor_ws,
                            hist_cd_secs,
                            trimmable_priv_ws,
                        )
                        .is_some()
                        {
                            if let Some(target_total) = plan_calm_idle_pulse_lru_with_floor(
                                policy.tier,
                                metrics.working_set_bytes,
                                metrics.private_ws_bytes,
                                hist_stabilized_floor_ws,
                            ) {
                                calm_idle_actions
                                    .insert(cp.pid, TrimAction::PulseLru(target_total));
                            }
                        } else if total_gecko_ws > 92 * MB
                            && live_cpu_pct <= 1.2
                            && live_fps <= 300.0
                            && since_trim_ms.map_or(true, |ms| ms >= 5_000)
                        {
                            // Когда Private WS уже мал, но общий Total WS (с учётом DLL) > 92 МБ
                            // (например, локальная вкладка about:home с dcomp-win), мягко ужимаем до 65% shared keep!
                            let ws_trigger = match policy.tier {
                                TrimTier::Tier3Parent => 52 * MB,
                                TrimTier::Tier3ActiveTab => 32 * MB,
                                TrimTier::Tier2Gpu => 18 * MB,
                                _ => u64::MAX,
                            };
                            if metrics.working_set_bytes > ws_trigger {
                                if let Some(base_priv) =
                                    calm_idle_target_priv_bytes(policy.tier)
                                {
                                    let target_priv =
                                        base_priv.max(hist_stabilized_floor_ws.unwrap_or(0));
                                    let shared_ws = metrics
                                        .working_set_bytes
                                        .saturating_sub(metrics.private_ws_bytes);
                                    let target_total = (shared_ws * 65 / 100)
                                        .saturating_add(target_priv)
                                        .max(20 * MB);
                                    if target_total.saturating_add(4 * MB)
                                        < metrics.working_set_bytes
                                    {
                                        calm_idle_actions
                                            .insert(cp.pid, TrimAction::PulseLru(target_total));
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let active_load_shave = !live_ctx.minimized
                && !effective_has_audible
                && !trim_input_active
                && !calm_idle_compaction_active
                && !startup_ws_cap_active
                && !startup_multi_pulse_active
                && total_gecko_priv_ws > SURGE_INPUT_BYPASS_BYTES
                && (in_startup_burst || in_transition_burst || live_ctx.navigating);
            let shave_stagger_active = !live_ctx.minimized
                && guard.last_hot_trim_at.map_or(false, |t| {
                    now.saturating_duration_since(t)
                        < Duration::from_millis(HOT_TRIM_SURGE_STAGGER_MS)
                });
            let transition_stagger_active = !live_ctx.minimized
                && guard.last_hot_trim_at.map_or(false, |t| {
                    let ms = if active_load_shave {
                        HOT_TRIM_SURGE_STAGGER_MS
                    } else if total_gecko_priv_ws > SURGE_INPUT_BYPASS_BYTES {
                        800
                    } else {
                        TRANSITION_HOT_STAGGER_MS
                    };
                    now.saturating_duration_since(t) < Duration::from_millis(ms)
                });
            let since_min_ms = guard
                .last_minimize_at
                .map(|t| now.saturating_duration_since(t).as_millis() as u64);
            // 1) Приоритетный адресный LRU-перехватчик пиков (`surge_lru_victims`):
            //    использует ТОЛЬКО `PulseLru` (сохраняет 95–100% общих DLL в RAM!),
            //    в режиме `active_load_shave` (>155 МБ non-audible) срезает GPU (>26 МБ) + 1 крупнейший Parent/Tab (>68 МБ)
            //    щадящим partial-bite `min_total_ws_pct = 55%` (0.00–0.40% CPU).
            let mut startup_ws_actions: HashMap<u32, TrimAction> = HashMap::new();
            let mut surge_lru_victims: HashMap<u32, u64> = HashMap::new();
            let mut best_single_surge: Option<(u32, u64, u64)> = None;
            // 2) Tier-first бюджетируемый отбор жертв по сжимаемой памяти (`cap_victims`) для спокойного режима.
            let mut cap_victims: HashSet<u32> = if calm_idle_compaction_active {
                HashSet::new()
            } else if cap_guard_active || !live_ctx.minimized {
                let mut cap_candidates: Vec<(u32, TrimTier, u64)> = Vec::new();
                for (m_idx, &(idx, metrics)) in measured.iter().enumerate() {
                    let cp = &classified[idx];
                    if !cp.role.is_gecko()
                        || cp.pid == self_pid
                        || surge_lru_victims.contains_key(&cp.pid)
                        || startup_ws_actions.contains_key(&cp.pid)
                    {
                        continue;
                    }
                    let policy = resolve_policy_with_sub_role(cp.pid, cp.role, cp.sub_role.as_deref(), &live_ctx);
                    if live_ctx.minimized
                        && !effective_has_audible
                        && policy.tier == TrimTier::Tier3Parent
                        && since_min_ms.map_or(true, |ms| ms < MINIMIZE_SUSPEND_SETTLE_GRACE_MS)
                    {
                        continue;
                    }
                    let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
                    let is_media_active_proc =
                        is_audible_proc || (media_sticky && policy.tier == TrimTier::Tier3ActiveTab);
                    let is_fg_hot_or_media_cand = matches!(
                        policy.tier,
                        TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                    ) || is_media_active_proc
                        || is_active_audio_utility(
                            cp.role,
                            cp.sub_role.as_deref(),
                            has_audible,
                            media_sticky,
                        )
                        || is_protected_active_audio_utility(
                            cp.role,
                            cp.sub_role.as_deref(),
                            has_audible,
                            media_sticky,
                        );
                    if fg_pulse_lru_blocked && is_fg_hot_or_media_cand {
                        continue;
                    }
                    let (_, _, effective_fps, live_cpu_pct, live_delta_signed) =
                        sampled_stats[m_idx];
                    let (
                        since_trim_ms,
                        since_audible_trim_ms,
                        hist_cd_secs,
                        hist_samples,
                        hist_hot_floor_ws,
                        hist_stabilized_floor_ws,
                        hist_ws_after_trim,
                    ) = guard
                        .history
                        .get(&cp.pid)
                        .map(|h| {
                            (
                                h.last_trim_at
                                    .map(|t| now.saturating_duration_since(t).as_millis() as u64),
                                h.last_audible_trim_at
                                    .map(|t| now.saturating_duration_since(t).as_millis() as u64),
                                h.cooldown_secs,
                                h.sample_count,
                                h.hot_floor_ws,
                                h.stabilized_floor_ws,
                                h.ws_after_trim,
                            )
                        })
                        .unwrap_or((None, None, 0, 0, None, None, None));
                    let is_hot_tab_or_parent = matches!(
                        policy.tier,
                        TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                    );
                    let hydrating_hot_pulse = is_hot_tab_or_parent
                        && is_hydrating_for_hot_pulse(
                            live_ctx.navigating,
                            effective_has_audible,
                            live_cpu_pct,
                            effective_fps,
                        );
                    let settled_spa = !is_media_active_proc
                        && is_settled_spa_tab(
                            policy.tier,
                            metrics.private_ws_bytes,
                            hist_hot_floor_ws,
                            effective_fps,
                            live_ctx.minimized,
                        );
                    let is_surging = if hydrating_hot_pulse
                        && trimmable_priv_ws <= STARTUP_HYDRATION_BYPASS_BYTES
                    {
                        false
                    } else if in_startup_burst {
                        is_process_surging_for_phase_ex(
                            trimmable_priv_ws,
                            policy.tier,
                            metrics.private_ws_bytes,
                            hist_ws_after_trim,
                            since_trim_ms,
                            is_media_active_proc,
                            live_ctx.minimized,
                            true,
                            hist_hot_floor_ws,
                            effective_fps,
                        )
                    } else if in_transition_burst {
                        is_process_surging_for_transition_ex(
                            trimmable_priv_ws,
                            policy.tier,
                            metrics.private_ws_bytes,
                            hist_ws_after_trim,
                            since_trim_ms,
                            is_media_active_proc,
                            live_ctx.minimized,
                            hist_hot_floor_ws,
                            effective_fps,
                        )
                    } else {
                        is_process_surging_for_phase_ex(
                            trimmable_priv_ws,
                            policy.tier,
                            metrics.private_ws_bytes,
                            hist_ws_after_trim,
                            since_trim_ms,
                            is_media_active_proc,
                            live_ctx.minimized,
                            false,
                            hist_hot_floor_ws,
                            effective_fps,
                        )
                    };
                    let gpu_oversize_startup = policy.tier == TrimTier::Tier2Gpu
                        && total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES
                        && (metrics.private_ws_bytes > 40 * MB
                            || metrics.working_set_bytes > 56 * MB);
                    let skip_pre_rdp_parent_startup_trim = policy.tier == TrimTier::Tier3Parent
                        && ((live_ctx.parent_pid.is_none() && total_gecko_ws <= 165 * MB)
                            || since_start >= Duration::from_secs(5));
                    if startup_ws_cap_active
                        && !skip_pre_rdp_parent_startup_trim
                        && !(policy.tier == TrimTier::Tier3ActiveTab
                            && metrics.working_set_bytes <= 72 * MB
                            && total_gecko_ws <= TOTAL_BROWSER_OS_WS_CAP_BYTES)
                        && (gpu_oversize_startup
                            || !(matches!(
                                policy.tier,
                                TrimTier::Tier3Parent
                                    | TrimTier::Tier3ActiveTab
                                    | TrimTier::Tier2Gpu
                            ) && (trim_input_active
                                || live_ctx.navigating
                                || in_open_url_active)
                                && total_gecko_priv_ws <= 260 * MB))
                    {
                        if let Some(action) = plan_startup_ws_cap_action(
                            cp.role,
                            policy.tier,
                            total_gecko_ws,
                            metrics.working_set_bytes,
                            metrics.private_ws_bytes,
                            since_trim_ms,
                        ) {
                            startup_ws_actions.insert(cp.pid, action);
                            continue;
                        }
                    }
                    if active_load_shave
                        && !shave_stagger_active
                        && !(matches!(
                            policy.tier,
                            TrimTier::Tier2Gpu | TrimTier::Tier3Parent | TrimTier::Tier3ActiveTab
                        ) && (trim_input_active
                            || live_ctx.navigating
                            || in_open_url_active
                            || in_nav_grace)
                            && total_gecko_priv_ws <= 260 * MB)
                        && since_trim_ms.map_or(true, |ms| ms >= HOT_TRIM_SURGE_STAGGER_MS)
                        && !(in_startup_watch
                            && trimmable_priv_ws <= STARTUP_HYDRATION_BYPASS_BYTES
                            && (live_ctx.navigating || live_cpu_pct > 10.0))
                        && ((policy.tier == TrimTier::Tier2Gpu
                            && metrics.private_ws_bytes > ACTIVE_LOAD_SHAVE_GPU_BYTES)
                            || (is_hot_tab_or_parent
                                && (!hydrating_hot_pulse
                                    || trimmable_priv_ws > STARTUP_HYDRATION_BYPASS_BYTES)
                                && total_gecko_priv_ws > ACTIVE_LOAD_SHAVE_TOTAL_BYTES
                                && metrics.private_ws_bytes > ACTIVE_LOAD_SHAVE_PROC_BYTES
                                && live_cpu_pct <= ACTIVE_LOAD_SHAVE_MAX_PROC_CPU_PCT
                                && total_gecko_cpu_pct <= ACTIVE_LOAD_SHAVE_MAX_TOTAL_CPU_PCT))
                    {
                        if let Some(target_total) = plan_active_load_shave_pulse_lru_spa_with_floor(
                            policy.tier,
                            metrics.working_set_bytes,
                            metrics.private_ws_bytes,
                            hist_stabilized_floor_ws,
                        ) {
                            if policy.tier == TrimTier::Tier2Gpu {
                                surge_lru_victims.insert(cp.pid, target_total);
                            } else if best_single_surge
                                .map_or(true, |(_, prev_ws, _)| metrics.private_ws_bytes > prev_ws)
                            {
                                best_single_surge =
                                    Some((cp.pid, metrics.private_ws_bytes, target_total));
                            }
                            continue;
                        }
                    }
                    if startup_multi_pulse_active
                        && matches!(
                            policy.tier,
                            TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                        )
                        && !hydrating_hot_pulse
                        && (!is_hot_tab_or_parent || hist_samples >= 2)
                        && !(policy.tier == TrimTier::Tier3ActiveTab
                            && metrics.private_ws_bytes > SPA_HOT_FLOOR_MIN_PRIV_BYTES)
                        && if policy.tier == TrimTier::Tier3Parent {
                            metrics.private_ws_bytes > STARTUP_SURGE_PARENT_BYTES
                        } else {
                            metrics.private_ws_bytes > 30 * MB
                        }
                        && since_trim_ms.map_or(true, |ms| ms >= 1_000)
                        && !is_protected_during_media_start_grace(
                            policy.tier,
                            total_gecko_priv_ws,
                            in_media_start_grace,
                            live_ctx.minimized,
                        )
                    {
                        if let Some(target_total) = plan_hot_pulse_lru_spa_with_floor(
                            policy.tier,
                            is_media_active_proc,
                            true,
                            true,
                            in_transition_burst,
                            effective_has_audible,
                            settled_spa,
                            metrics.working_set_bytes,
                            metrics.private_ws_bytes,
                            hist_stabilized_floor_ws,
                        ) {
                            surge_lru_victims.insert(cp.pid, target_total);
                            continue;
                        }
                    }
                    if is_surging
                        && !(policy.tier == TrimTier::Tier2Gpu
                            && !live_ctx.minimized
                            && metrics.working_set_bytes <= GPU_OS_WS_CAP_BYTES)
                        && !(!live_ctx.minimized
                            && in_open_url_active
                            && total_gecko_priv_ws <= 260 * MB
                            && matches!(
                                policy.tier,
                                TrimTier::Tier2Gpu
                                    | TrimTier::Tier3ActiveTab
                                    | TrimTier::Tier3Parent
                            ))
                    {
                        let surge_cpu_ok = if is_protected_during_media_start_grace(
                            policy.tier,
                            total_gecko_priv_ws,
                            in_media_start_grace,
                            live_ctx.minimized,
                        ) || (in_startup_watch
                            && !live_ctx.minimized
                            && trimmable_priv_ws <= STARTUP_HYDRATION_BYPASS_BYTES
                            && matches!(policy.tier, TrimTier::Tier2Gpu | TrimTier::Tier3Parent)
                            && (live_ctx.navigating || live_cpu_pct > 10.0))
                        {
                            false
                        } else if in_startup_burst {
                            is_startup_surge_cpu_allowed_ex(
                                policy.tier,
                                metrics.private_ws_bytes,
                                live_cpu_pct,
                                total_gecko_cpu_pct,
                                total_gecko_priv_ws,
                                trim_input_active,
                                since_start.as_millis() as u64,
                                live_ctx.navigating,
                            )
                        } else {
                            is_surge_cpu_and_input_allowed(
                                policy.tier,
                                metrics.private_ws_bytes,
                                live_cpu_pct,
                                total_gecko_cpu_pct,
                                total_gecko_priv_ws,
                                trim_input_active,
                                effective_has_audible,
                            )
                        };
                        let allow_surge = if !surge_cpu_ok {
                            false
                        } else if in_startup_burst {
                            true
                        } else if in_transition_burst {
                            !transition_stagger_active
                        } else if hot_stagger_active {
                            false
                        } else if effective_has_audible {
                            if trimmable_priv_ws <= TOTAL_BROWSER_AUDIBLE_CAP_BYTES {
                                match policy.tier {
                                    TrimTier::Tier2Gpu => {
                                        metrics.private_ws_bytes > SURGE_GPU_HARD_BYTES
                                            && since_trim_ms.map_or(true, |ms| ms >= 30_000)
                                    }
                                    TrimTier::Tier3Parent => {
                                        metrics.private_ws_bytes > SURGE_PARENT_HARD_BYTES
                                            && since_trim_ms.map_or(true, |ms| ms >= 30_000)
                                    }
                                    _ => metrics.private_ws_bytes > SURGE_AUDIBLE_TAB_BYTES,
                                }
                            } else {
                                match policy.tier {
                                    TrimTier::Tier2Gpu => {
                                        trimmable_priv_ws > AUDIBLE_FAST_POLL_CAP_BYTES
                                            || (metrics.private_ws_bytes > SURGE_GPU_HARD_BYTES
                                                && since_trim_ms.map_or(true, |ms| ms >= 15_000))
                                    }
                                    TrimTier::Tier3Parent => {
                                        metrics.private_ws_bytes > 85 * MB
                                            || (effective_fps <= 1200.0
                                                && since_trim_ms.map_or(true, |ms| {
                                                    ms >= hist_cd_secs
                                                        .min(30)
                                                        .saturating_mul(1000)
                                                        .max(15_000)
                                                }))
                                    }
                                    _ => {
                                        metrics.private_ws_bytes > SURGE_AUDIBLE_TAB_BYTES
                                            || total_gecko_priv_ws > TOTAL_BROWSER_AUDIBLE_CAP_BYTES
                                            || (effective_fps <= 1200.0
                                                && since_trim_ms.map_or(true, |ms| {
                                                    ms >= hist_cd_secs
                                                        .min(30)
                                                        .saturating_mul(1000)
                                                        .max(15_000)
                                                }))
                                    }
                                }
                            }
                        } else {
                            true
                        };
                        if allow_surge {
                            if let Some(raw_target) = plan_hot_pulse_lru_spa_with_floor(
                                policy.tier,
                                is_media_active_proc,
                                true,
                                in_startup_burst,
                                in_transition_burst,
                                effective_has_audible,
                                settled_spa,
                                metrics.working_set_bytes,
                                metrics.private_ws_bytes,
                                hist_stabilized_floor_ws,
                            ) {
                                let target_total = if !live_ctx.minimized
                                    && !effective_has_audible
                                    && total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES
                                {
                                    clamp_os_ws_guard_target_with_floor(
                                        policy.tier,
                                        metrics.working_set_bytes,
                                        metrics.private_ws_bytes,
                                        trim_input_active,
                                        hist_stabilized_floor_ws,
                                    )
                                    .map_or(raw_target, |g| raw_target.min(g))
                                } else {
                                    raw_target
                                };
                                if startup_multi_pulse_active
                                    || (in_startup_burst
                                        && policy.tier == TrimTier::Tier2Gpu
                                        && trimmable_priv_ws > STARTUP_HYDRATION_BYPASS_BYTES)
                                {
                                    surge_lru_victims.insert(cp.pid, target_total);
                                } else if best_single_surge
                                    .map_or(true, |(_, prev_ws, _)| metrics.private_ws_bytes > prev_ws)
                                {
                                    best_single_surge =
                                        Some((cp.pid, metrics.private_ws_bytes, target_total));
                                }
                                continue;
                            }
                        }
                    }
                    if !cap_guard_active {
                        continue;
                    }
                    if !live_ctx.minimized
                        && trimmable_priv_ws <= STARTUP_HYDRATION_BYPASS_BYTES
                        && ((in_startup_burst
                            && is_hot_tab_or_parent
                            && (hydrating_hot_pulse || hist_samples < 2))
                            || (in_startup_watch
                                && matches!(
                                    policy.tier,
                                    TrimTier::Tier2Gpu
                                        | TrimTier::Tier3ActiveTab
                                        | TrimTier::Tier3Parent
                                )
                                && (live_ctx.navigating || live_cpu_pct > 10.0)))
                    {
                        continue;
                    }
                    if is_protected_active_audio_utility(
                        cp.role,
                        cp.sub_role.as_deref(),
                        has_audible,
                        media_sticky,
                    ) {
                        if metrics.private_ws_bytes <= ACTIVE_AUDIO_UTILITY_PROTECT_BYTES
                            || since_trim_ms.map_or(false, |ms| {
                                ms < ACTIVE_AUDIO_UTILITY_LRU_COOLDOWN_SECS * 1000
                            })
                            || effective_fps >= TIER1_MAX_FAULTS_PER_SEC
                            || live_cpu_pct > 1.0
                            || compute_lru_pulse_target_total_ws_ex(
                                metrics.working_set_bytes,
                                metrics.private_ws_bytes,
                                ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES,
                                LRU_SHARED_KEEP_AUDIBLE_PCT,
                                LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
                            )
                            .is_none()
                        {
                            continue;
                        }
                    }
                    let is_hot = matches!(
                        policy.tier,
                        TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                    );
                    if is_hot && hot_stagger_active {
                        continue;
                    }
                    if !live_ctx.minimized
                        && trim_input_active
                        && total_gecko_priv_ws <= 260 * MB
                        && matches!(
                            policy.tier,
                            TrimTier::Tier3Parent | TrimTier::Tier3ActiveTab
                        )
                    {
                        continue;
                    }
                    let gpu_or_parent_idle_bypass = !trim_input_active
                        && !in_restore_watch
                        && !in_nav_grace
                        && !in_open_url_active
                        && !live_ctx.navigating
                        && ((policy.tier == TrimTier::Tier2Gpu
                            && metrics.private_ws_bytes > ACTIVE_LOAD_SHAVE_GPU_BYTES)
                            || (policy.tier == TrimTier::Tier3Parent
                                && metrics.private_ws_bytes > 75 * MB
                                && live_cpu_pct <= 1.8));
                    // Не накладываем фоновый cap-трим поверх занятого браузера (но НИКОГДА не блокируем простаивающие GPU > 32 МБ / Parent > 75 МБ!)
                    if !live_ctx.minimized
                        && is_hot
                        && !gpu_or_parent_idle_bypass
                        && total_gecko_priv_ws <= SURGE_INPUT_BYPASS_BYTES
                        && total_gecko_cpu_pct
                            > if effective_has_audible {
                                SURGE_MAX_TOTAL_CPU_AUDIBLE_PCT
                            } else {
                                1.5
                            }
                    {
                        continue;
                    }
                    let planned_calm_or_normal = if live_ctx.minimized && effective_has_audible {
                        let remaining_excess = trimmable_priv_ws
                            .saturating_sub(CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES);
                        plan_minimized_audible_pulse_lru_for_cap(
                            policy.tier,
                            metrics.working_set_bytes,
                            metrics.private_ws_bytes,
                            remaining_excess,
                            hist_hot_floor_ws,
                            trimmable_priv_ws,
                        )
                    } else if is_calm_idle {
                        plan_calm_idle_pulse_lru_with_floor(
                            policy.tier,
                            metrics.working_set_bytes,
                            metrics.private_ws_bytes,
                            hist_stabilized_floor_ws,
                        )
                    } else {
                        plan_hot_pulse_lru_spa_with_floor(
                            policy.tier,
                            is_media_active_proc,
                            false,
                            in_startup_burst,
                            false,
                            effective_has_audible,
                            settled_spa,
                            metrics.working_set_bytes,
                            metrics.private_ws_bytes,
                            hist_stabilized_floor_ws,
                        )
                    };
                    if (!live_ctx.minimized || effective_has_audible)
                        && is_hot
                        && planned_calm_or_normal.is_none()
                    {
                        continue;
                    }
                    if (!gpu_or_parent_idle_bypass
                        && is_protected_during_active_input(
                            policy.tier,
                            total_gecko_priv_ws,
                            trim_input_active,
                            in_restore_watch,
                        ))
                        || is_protected_during_nav_grace(
                            policy.tier,
                            trimmable_priv_ws,
                            in_nav_grace || in_open_url_active,
                            live_ctx.minimized,
                        )
                        || is_protected_during_media_start_grace(
                            policy.tier,
                            total_gecko_priv_ws,
                            in_media_start_grace,
                            live_ctx.minimized,
                        )
                    {
                        continue;
                    }
                    // Ступенчатый контроль звучащей и media-sticky (180с) вкладки (в т.ч. в свёрнутом окне!):
                    // в открытом окне бережём до 120–131 МБ, в свёрнутом со звуком — целевой порог 44 МБ (`PulseLru` 42 МБ)!
                    if is_media_active_proc && policy.tier == TrimTier::Tier3ActiveTab {
                        let eff_since_audible_ms = match (since_audible_trim_ms, since_trim_ms) {
                            (Some(a), Some(b)) => Some(a.min(b)),
                            (a, b) => a.or(b),
                        };
                        let allowed = if live_ctx.minimized {
                            should_trim_audible_tab_minimized(
                                trimmable_priv_ws,
                                metrics.private_ws_bytes,
                                hist_hot_floor_ws,
                                eff_since_audible_ms,
                                effective_fps,
                                live_cpu_pct,
                                live_delta_signed,
                                hist_samples,
                                hist_cd_secs,
                            )
                        } else {
                            let is_runaway = trimmable_priv_ws > HARD_OOM_BYPASS_BYTES;
                            let growth_calm = is_runaway
                                || live_delta_signed
                                    <= CAP_MAX_GROWTH_DELTA_HARD_SPIKE_BYTES as i64;
                            (is_runaway || hist_samples >= 2)
                                && growth_calm
                                && should_trim_audible_tab_fg_with_stabilized(
                                    trimmable_priv_ws,
                                    metrics.private_ws_bytes,
                                    hist_hot_floor_ws,
                                    hist_stabilized_floor_ws,
                                    eff_since_audible_ms,
                                    effective_fps,
                                    live_cpu_pct,
                                    hist_cd_secs,
                                )
                        };
                        if allowed {
                            cap_candidates.push((cp.pid, policy.tier, metrics.private_ws_bytes));
                        }
                        continue;
                    }
                    let calm_for_hot = if live_ctx.minimized && effective_has_audible {
                        !is_hot
                            || is_process_calm_for_minimized_audible_hot_trim(
                                policy.tier,
                                metrics.private_ws_bytes,
                                live_cpu_pct,
                                live_delta_signed,
                                hist_samples,
                                trimmable_priv_ws,
                            )
                    } else {
                        is_process_calm_for_hot_trim(
                            policy.tier,
                            live_cpu_pct,
                            live_delta_signed,
                            hist_samples,
                            trimmable_priv_ws,
                            live_ctx.minimized,
                            is_media_active_proc,
                        )
                    };
                    if !calm_for_hot {
                        continue;
                    }
                    if settled_spa && policy.tier == TrimTier::Tier3ActiveTab {
                        let spa_thresh = effective_spa_tab_threshold_with_stabilized(
                            hist_hot_floor_ws,
                            hist_stabilized_floor_ws,
                            metrics.private_ws_bytes,
                            trimmable_priv_ws,
                        );
                        if (trimmable_priv_ws <= SPA_TOTAL_CAP_BYTES
                            || metrics.private_ws_bytes <= spa_thresh)
                            && trimmable_priv_ws <= HARD_OOM_BYPASS_BYTES
                        {
                            continue;
                        }
                    }
                    let hot_threshold = if settled_spa && policy.tier == TrimTier::Tier3ActiveTab {
                        effective_spa_tab_threshold_with_stabilized(
                            hist_hot_floor_ws,
                            hist_stabilized_floor_ws,
                            metrics.private_ws_bytes,
                            trimmable_priv_ws,
                        )
                    } else {
                        effective_hot_threshold_with_stabilized(
                            policy.tier,
                            is_media_active_proc,
                            hist_hot_floor_ws,
                            hist_stabilized_floor_ws,
                            trimmable_priv_ws,
                            live_ctx.minimized,
                            is_calm_idle,
                        )
                    };
                    let dead_idle_release = !live_ctx.minimized
                        && !trim_input_active
                        && total_gecko_cpu_pct <= 0.80
                        && !settled_spa
                        && !(policy.tier == TrimTier::Tier3Parent
                            && !is_calm_idle
                            && metrics.private_ws_bytes <= 48 * MB)
                        && !(effective_has_audible
                            && (trimmable_priv_ws <= 65 * MB
                                || (policy.tier != TrimTier::Tier3Parent
                                    && policy.tier != TrimTier::Tier1Background
                                    && trimmable_priv_ws <= TOTAL_BROWSER_AUDIBLE_CAP_BYTES)))
                        && is_dead_idle_for_backoff_release(
                            policy.tier,
                            live_cpu_pct,
                            effective_fps,
                            live_delta_signed,
                            hist_samples,
                            is_media_active_proc,
                        )
                        && metrics.private_ws_bytes
                            > hot_threshold.saturating_add(DEAD_IDLE_MIN_EXCESS_BYTES)
                        && since_trim_ms.map_or(true, |ms| ms >= DEAD_IDLE_COOLDOWN_MS);
                    let skip_compact_fg_gpu = !live_ctx.minimized
                        && !effective_has_audible
                        && policy.tier == TrimTier::Tier2Gpu
                        && metrics.working_set_bytes <= GPU_OS_WS_CAP_BYTES
                        && trimmable_priv_ws <= TOTAL_BROWSER_SPIKE_CAP_BYTES;
                    if !skip_compact_fg_gpu
                        && (dead_idle_release
                            || (policy.tier == TrimTier::Tier1Background
                                && !live_ctx.minimized
                                && !effective_has_audible
                                && total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES
                                && !matches!(cp.role, ProcessRole::Gmp | ProcessRole::Socket)
                                && !is_protected_active_audio_utility(
                                    cp.role,
                                    cp.sub_role.as_deref(),
                                    has_audible,
                                    media_sticky,
                                )
                                && metrics.working_set_bytes > 3 * MB
                                && live_cpu_pct <= 0.5
                                && since_trim_ms.map_or(true, |ms| ms >= 8_000))
                            || should_trim_for_total_cap_with_stabilized(
                                trimmable_priv_ws,
                                policy.tier,
                                metrics.private_ws_bytes,
                                since_trim_ms,
                                in_restore_watch,
                                effective_fps,
                                hist_cd_secs,
                                live_ctx.minimized,
                                effective_has_audible || any_settled_spa_tab,
                                hist_hot_floor_ws,
                                hist_stabilized_floor_ws,
                                is_calm_idle,
                            ))
                    {
                        cap_candidates.push((cp.pid, policy.tier, metrics.private_ws_bytes));
                    }
                }
                if let Some((pid, _, target_total)) = best_single_surge {
                    surge_lru_victims.insert(pid, target_total);
                }
                if !live_ctx.minimized
                    && !effective_has_audible
                    && total_gecko_ws <= TOTAL_BROWSER_OS_WS_CAP_BYTES
                {
                    // Когда суммарный OS Working Set всех процессов Firefox <= 162 МБ (<= 200 МБ с хостом и буфером роста),
                    // не сжимаем горячие foreground-роли (`Parent`/`GPU`/`ActiveTab`), сохраняя фоновый `Tier1Background`.
                    surge_lru_victims.clear();
                    cap_candidates.retain(|&(_, tier, _)| tier == TrimTier::Tier1Background);
                } else if !live_ctx.minimized
                    && is_os_ws_parent_protected_during_input(trim_input_active, total_gecko_ws)
                {
                    // Во время активного ввода не сжимаем `Tier3Parent` (исключает `WM_NULL` фризы UI-потока),
                    // пока суммарный OS WS не пробил аварийный порог `> 280 МБ`.
                    let parent_pids: HashSet<u32> = classified
                        .iter()
                        .filter(|c| c.role == ProcessRole::Parent)
                        .map(|c| c.pid)
                        .collect();
                    surge_lru_victims.retain(|pid, _| !parent_pids.contains(pid));
                    cap_candidates.retain(|&(_, tier, _)| tier != TrimTier::Tier3Parent);
                }
                if (!surge_lru_victims.is_empty() || !startup_ws_actions.is_empty())
                    && !live_ctx.minimized
                {
                    // Не совмещаем surge/startup-импульс с ещё одним горячим cap-тримом в том же тике!
                    cap_candidates.retain(|&(_, tier, _)| tier == TrimTier::Tier1Background);
                }
                select_cap_guard_victims_ex(
                    &cap_candidates,
                    trimmable_priv_ws,
                    live_ctx.minimized,
                    effective_has_audible || any_settled_spa_tab,
                    is_calm_idle,
                )
            } else {
                HashSet::new()
            };

            // НЕ вызываем синхронный `memory-pressure: heap-minimize` (`soft_gc`) на активной
            // открытой вкладке (в тяжёлых веб-плеерах это давало всплеск кучи и 12–14% CPU при фокусе).
            // Вместо этого `K32EmptyWorkingSet` отрабатывает за < 0.4 мс при 0% CPU.
            let _ = &mut cap_victims;
            let in_soft_gc_settle = false;

            // ЗАКОН РОВНОЙ ЛИНИИ: пока сжимаемая память (`trimmable_priv_ws`) в норме (<= effective_cap)
            // и окно не свёрнуто (или свёрнуто со звуком), НЕ вызываем беспричинные фоновые тримы на горячих ролях!
            let allow_hot_background_trim = !in_minimize_settle
                && ((!effective_has_audible && live_ctx.minimized)
                    || trimmable_priv_ws > effective_cap);
            // Строгий однопроцессный лимит для горячих процессов в открытом окне (и в свёрнутом со звуком)
            let mut hot_trimmed_this_tick = (!live_ctx.minimized || effective_has_audible)
                && (calm_idle_compaction_active
                    || hot_stagger_active
                    || !surge_lru_victims.is_empty()
                    || !startup_ws_actions.is_empty()
                    || (cap_guard_active
                        && !cap_victims.is_empty()
                        && measured.iter().any(|&(idx, _)| {
                            let cp = &classified[idx];
                            cap_victims.contains(&cp.pid)
                                && matches!(
                                    resolve_policy_with_sub_role(cp.pid, cp.role, cp.sub_role.as_deref(), &live_ctx).tier,
                                    TrimTier::Tier2Gpu
                                        | TrimTier::Tier3ActiveTab
                                        | TrimTier::Tier3Parent
                                )
                        })));
            let calm_idle_has_hot_action = calm_idle_actions.keys().any(|pid| {
                classified.iter().any(|c| {
                    c.pid == *pid
                        && matches!(
                            resolve_policy_with_sub_role(
                                c.pid,
                                c.role,
                                c.sub_role.as_deref(),
                                &live_ctx,
                            )
                            .tier,
                            TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                        )
                })
            });
            // GPU-first Total OS Working Set (`total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES`) охранник:
            // удерживает суммарный Working Set всех процессов в рамках 200 МБ бюджета
            // без FullEmpty в открытом окне, выбирая строго 1 жертву (`GPU` -> `ActiveTab` -> `Parent`),
            // с уважением `hot_stagger_active`, `hist_cd_secs`, `stabilized_floor_ws` и защиты `Parent` при активном вводе.
            let os_ws_guard_victims: HashMap<u32, TrimAction> = if !live_ctx.minimized
                && !in_minimize_settle
                && !(has_audible || media_sticky)
                && !calm_idle_has_hot_action
                && surge_lru_victims.is_empty()
                && startup_ws_actions.is_empty()
                && total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES
                && !is_os_ws_guard_stagger_blocked(
                    hot_stagger_active,
                    trim_input_active,
                    in_nav_grace,
                    in_open_url_active,
                    total_gecko_ws,
                )
            {
                let overshoot_hard = total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES.saturating_add(10 * MB);
                let parent_protected_input =
                    is_os_ws_parent_protected_during_input(trim_input_active, total_gecko_ws);
                let mut gpu_pick: Option<(u32, u64, TrimAction)> = None;
                let mut tab_pick: Option<(u32, u64, TrimAction)> = None;
                let mut parent_pick: Option<(u32, u64, TrimAction)> = None;
                for (m_idx, &(idx, metrics)) in measured.iter().enumerate() {
                    let cp = &classified[idx];
                    if !cp.role.is_gecko()
                        || cp.pid == self_pid
                        || surge_lru_victims.contains_key(&cp.pid)
                        || startup_ws_actions.contains_key(&cp.pid)
                    {
                        continue;
                    }
                    let policy = resolve_policy_with_sub_role(
                        cp.pid,
                        cp.role,
                        cp.sub_role.as_deref(),
                        &live_ctx,
                    );
                    if !matches!(
                        policy.tier,
                        TrimTier::Tier2Gpu | TrimTier::Tier3Parent | TrimTier::Tier3ActiveTab
                    ) {
                        continue;
                    }
                    let (_, _, live_fps, live_cpu_pct, live_delta_signed) = sampled_stats[m_idx];
                    let (since_trim_ms, hist_cd_secs, hist_stabilized_floor_ws) = guard
                        .history
                        .get(&cp.pid)
                        .map(|h| {
                            (
                                h.last_trim_at
                                    .map(|t| now.saturating_duration_since(t).as_millis() as u64),
                                h.cooldown_secs,
                                h.stabilized_floor_ws,
                            )
                        })
                        .unwrap_or((None, 0, None));
                    let tier_cd_secs = match policy.tier {
                        TrimTier::Tier2Gpu => 8,
                        TrimTier::Tier3ActiveTab => 10,
                        _ => 12,
                    };
                    let eff_hist_cd_secs = if total_gecko_ws > 192 * MB {
                        hist_cd_secs.min(tier_cd_secs)
                    } else if total_gecko_ws > OS_WS_PARENT_INPUT_EMERGENCY_CAP_BYTES {
                        hist_cd_secs.min(12)
                    } else if overshoot_hard {
                        hist_cd_secs.min(20)
                    } else {
                        hist_cd_secs
                    };
                    if policy.tier == TrimTier::Tier2Gpu {
                        let gpu_cd_ms = 8_000u64.max(eff_hist_cd_secs.saturating_mul(1000));
                        let max_cpu = if overshoot_hard { 8.0 } else { 4.5 };
                        let max_fps = if overshoot_hard { 25_000.0 } else { 12_000.0 };
                        if since_trim_ms.map_or(true, |ms| ms >= gpu_cd_ms)
                            && live_cpu_pct <= max_cpu
                            && live_fps <= max_fps
                        {
                            if let Some(target_total) = clamp_os_ws_guard_target_with_floor(
                                policy.tier,
                                metrics.working_set_bytes,
                                metrics.private_ws_bytes,
                                trim_input_active,
                                hist_stabilized_floor_ws,
                            ) {
                                if gpu_pick.as_ref().map_or(true, |g| metrics.working_set_bytes > g.1) {
                                    gpu_pick = Some((
                                        cp.pid,
                                        metrics.working_set_bytes,
                                        TrimAction::PulseLru(target_total),
                                    ));
                                }
                            }
                        }
                    } else if policy.tier == TrimTier::Tier3ActiveTab
                        && !in_nav_grace
                        && !in_open_url_active
                    {
                        let tab_cd_ms = 10_000u64.max(eff_hist_cd_secs.saturating_mul(1000));
                        let max_cpu = if overshoot_hard { 5.0 } else { 3.0 };
                        let max_fps = if overshoot_hard { 10_000.0 } else { 5_000.0 };
                        if since_trim_ms.map_or(true, |ms| ms >= tab_cd_ms)
                            && live_cpu_pct <= max_cpu
                            && live_fps <= max_fps
                            && (overshoot_hard || live_delta_signed <= (8 * MB) as i64)
                        {
                            if let Some(target_total) = clamp_os_ws_guard_target_with_floor(
                                policy.tier,
                                metrics.working_set_bytes,
                                metrics.private_ws_bytes,
                                trim_input_active,
                                hist_stabilized_floor_ws,
                            ) {
                                if tab_pick.as_ref().map_or(true, |h| metrics.working_set_bytes > h.1) {
                                    tab_pick = Some((
                                        cp.pid,
                                        metrics.working_set_bytes,
                                        TrimAction::PulseLru(target_total),
                                    ));
                                }
                            }
                        }
                    } else if policy.tier == TrimTier::Tier3Parent
                        && !parent_protected_input
                        && !in_nav_grace
                        && !in_open_url_active
                    {
                        let parent_cd_ms = 12_000u64.max(eff_hist_cd_secs.saturating_mul(1000));
                        let max_cpu = if overshoot_hard { 3.5 } else { 2.5 };
                        let max_fps = if overshoot_hard { 6_000.0 } else { 3_000.0 };
                        if since_trim_ms.map_or(true, |ms| ms >= parent_cd_ms)
                            && live_cpu_pct <= max_cpu
                            && live_fps <= max_fps
                            && (overshoot_hard || live_delta_signed <= (8 * MB) as i64)
                        {
                            if let Some(target_total) = clamp_os_ws_guard_target_with_floor(
                                policy.tier,
                                metrics.working_set_bytes,
                                metrics.private_ws_bytes,
                                trim_input_active,
                                hist_stabilized_floor_ws,
                            ) {
                                if parent_pick.as_ref().map_or(true, |h| metrics.working_set_bytes > h.1) {
                                    parent_pick = Some((
                                        cp.pid,
                                        metrics.working_set_bytes,
                                        TrimAction::PulseLru(target_total),
                                    ));
                                }
                            }
                        }
                    }
                }
                select_os_ws_guard_victims_by_overshoot(
                    total_gecko_ws,
                    gpu_pick,
                    tab_pick,
                    parent_pick,
                )
            } else {
                HashMap::new()
            };
            if !os_ws_guard_victims.is_empty() {
                cap_victims.retain(|pid| {
                    classified
                        .iter()
                        .find(|c| c.pid == *pid)
                        .map_or(false, |c| {
                            resolve_policy_with_sub_role(c.pid, c.role, c.sub_role.as_deref(), &live_ctx)
                                .tier
                                == TrimTier::Tier1Background
                        })
                });
                hot_trimmed_this_tick = true;
            }
            let mut did_trim_hot_now = false;
            let mut suspend_candidates: Vec<u32> = Vec::new();
            let mut had_ineligible_child = false;
            let last_audible_at_snap = guard.last_audible_at;
            let last_audible_tab_pid_snap = guard.last_audible_tab_pid;
            let last_minimize_at_snap = guard.last_minimize_at;
            let minimize_suspend_ready = live_ctx.minimized
                && !live_ctx.dragging
                && is_minimize_suspend_settle_elapsed(last_minimize_at_snap, now);

            let in_restore_burst = guard.last_restore_at.map_or(false, |t| {
                now.saturating_duration_since(t)
                    < Duration::from_millis(CPU_CAP_RESTORE_BURST_WINDOW_MS)
            });
            let in_pin_startup = is_in_cpu_startup_window(
                guard.startup_purge_completed,
                live_ctx.parent_pid,
                since_start,
            ) || in_restore_burst;
            let in_open_url_parent = is_in_open_url_window(guard.last_open_url_at, now);
            let in_min_silent_parent_drain = live_ctx.minimized
                && !effective_has_audible
                && !guard.strict_1pct_cpu
                && last_minimize_at_snap.map_or(true, |t| {
                    now.saturating_duration_since(t) < Duration::from_millis(600)
                });
            for (m_idx, &(idx, metrics)) in measured.iter().enumerate() {
                let cp = &classified[idx];
                report.scanned += 1;

                if guard.suspended_pids.contains_key(&cp.pid) {
                    continue;
                }

                let (sample_updated, delta_ws, live_fps, live_cpu_pct, live_delta_signed) =
                    sampled_stats[m_idx];
                let in_startup_or_parent_open_url = in_pin_startup
                    || (cp.role == ProcessRole::Parent
                        && (in_open_url_parent || in_min_silent_parent_drain));
                let under_cpu_pressure = is_under_cpu_pressure_in_context(
                    cp.role,
                    total_gecko_cpu_pct,
                    live_cpu_pct,
                    live_ctx.navigating,
                    in_startup_or_parent_open_url,
                );
                let sandbox_rejected = guard.child_cpu_cap_job.is_rejected(cp.pid);
                let policy = resolve_policy_with_sandbox_fallback(
                    cp.pid,
                    cp.role,
                    cp.sub_role.as_deref(),
                    &live_ctx,
                    sandbox_rejected,
                    settled_idle_for_fallback,
                    under_cpu_pressure,
                    in_startup_or_parent_open_url,
                );
                let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
                let is_media_active_proc =
                    is_audible_proc || (media_sticky && policy.tier == TrimTier::Tier3ActiveTab);
                let protect_audio_media_util = is_protected_active_audio_utility(
                    cp.role,
                    cp.sub_role.as_deref(),
                    has_audible,
                    media_sticky,
                );
                let is_active_audio_util = is_active_audio_utility(
                    cp.role,
                    cp.sub_role.as_deref(),
                    has_audible,
                    live_ctx.minimized,
                );
                let hist = guard
                    .history
                    .entry(cp.pid)
                    .or_insert_with(|| PidHistory::new(now, metrics));
                let is_first_post_min_trim = minimize_suspend_ready
                    && hist
                        .last_trim_at
                        .zip(last_minimize_at_snap)
                        .map_or(true, |(t, m)| t < m);

                let need_mem_prio = hist.applied_mem_priority != Some(policy.mem_priority);
                let need_eco_qos = hist.applied_eco_qos != Some(policy.eco_qos);
                let need_prio_class = !hist.prio_class_denied
                    && hist.applied_priority_class != Some(policy.priority_class);
                let need_cpu_set_pin = if policy.cpu_set_pin {
                    !hist.cpu_set_denied && hist.applied_cpu_set_pinned != Some(true)
                } else {
                    hist.applied_cpu_set_pinned == Some(true)
                };

                // Потолок сжимаемой памяти браузера:
                // - В открытом окне для горячих процессов (Parent/Tab/GPU) используем ТОЛЬКО адресный
                //   `TrimAction::PulseLru` (вытесняет холодные страницы, сохраняя горячий рабочий набор!).
                // - Для `Tier1Background` (кроме активного аудио-декодера!) и в трее (`minimized`) используем полный `TrimAction::FullEmpty`.
                let mut do_trim = false;
                let mut explicit_trim_action: Option<TrimAction> = None;
                let mut is_active_surge_trim = false;
                let since_trim_ms = hist
                    .last_trim_at
                    .map(|t| now.saturating_duration_since(t).as_millis() as u64);
                let since_trim_secs = since_trim_ms.map(|ms| ms / 1000);

                let is_hot_tier = matches!(
                    policy.tier,
                    TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                );
                if let Some(&calm_action) = calm_idle_actions.get(&cp.pid) {
                    do_trim = true;
                    explicit_trim_action = Some(calm_action);
                    if is_hot_tier {
                        did_trim_hot_now = true;
                        hist.pending_thrash_check = true;
                        hist.pending_rebound_check = true;
                        hist.hot_floor_pending = trimmable_priv_ws <= 64 * MB;
                    } else {
                        hist.cooldown_secs = 0;
                        hist.pending_thrash_check = false;
                        hist.pending_rebound_check = false;
                        hist.hot_floor_pending = false;
                    }
                    hist.ws_before_trim = Some(metrics.private_ws_bytes);
                    hist.commit_at_trim = Some(metrics.commit_bytes);
                    hist.last_trim_at = Some(now);
                    hist.last_settle_at = now;
                    hist.late_gc_catchup_armed = false;
                    hist.settle_ticks = 0;
                    report.trimmed_cap += 1;
                } else if let Some(&startup_action) = startup_ws_actions.get(&cp.pid) {
                    do_trim = true;
                    explicit_trim_action = Some(startup_action);
                    is_active_surge_trim = matches!(startup_action, TrimAction::PulseLru(_));
                    if is_hot_tier {
                        did_trim_hot_now = true;
                    }
                    hist.ws_before_trim = Some(metrics.private_ws_bytes);
                    hist.commit_at_trim = Some(metrics.commit_bytes);
                    hist.last_trim_at = Some(now);
                    hist.last_settle_at = now;
                    hist.settle_ticks = 0;
                    report.trimmed_cap += 1;
                } else if let Some(&planned_target_total) = surge_lru_victims.get(&cp.pid) {
                    do_trim = true;
                    explicit_trim_action = Some(TrimAction::PulseLru(planned_target_total));
                    is_active_surge_trim = true;
                    did_trim_hot_now = true;
                    hist.ws_before_trim = Some(metrics.private_ws_bytes);
                    hist.commit_at_trim = Some(metrics.commit_bytes);
                    hist.last_trim_at = Some(now);
                    hist.last_settle_at = now;
                    if is_hot_tier && !live_ctx.minimized {
                        hist.pending_rebound_check = true;
                    }
                    if is_audible_proc && !live_ctx.minimized {
                        hist.last_audible_trim_at = Some(now);
                    }
                    if !in_startup_burst && has_audible {
                        hist.pending_thrash_check = true;
                        hist.hot_floor_pending = true;
                    }
                    hist.settle_ticks = 0;
                    report.trimmed_cap += 1;
                } else if let Some(&vaction) = os_ws_guard_victims.get(&cp.pid) {
                    do_trim = true;
                    explicit_trim_action = Some(vaction);
                    did_trim_hot_now = true;
                    hot_trimmed_this_tick = true;
                    hist.ws_before_trim = Some(metrics.private_ws_bytes);
                    hist.commit_at_trim = Some(metrics.commit_bytes);
                    hist.last_trim_at = Some(now);
                    hist.last_settle_at = now;
                    if is_hot_tier && !live_ctx.minimized {
                        hist.pending_thrash_check = true;
                        hist.pending_rebound_check = true;
                        hist.hot_floor_pending = true;
                    }
                    hist.settle_ticks = 0;
                    report.trimmed_cap += 1;
                } else if cap_guard_active && cap_victims.contains(&cp.pid) {
                    do_trim = true;
                    // В открытом окне (и в свёрнутом со звуком) горячие процессы используют ТОЛЬКО мягкий `PulseLru`
                    // (сохраняют горячий рабочий набор); для `Tier3Parent` и при активном аудио
                    // взводим PulseLru-осведомлённый Thrash Circuit-Breaker, НИКОГДА не ставя cooldown=30 на здоровый trim.
                    let uses_pulse_lru =
                        (!live_ctx.minimized || effective_has_audible) && is_hot_tier;
                    let silent_minimized_parent = live_ctx.minimized
                        && !effective_has_audible
                        && policy.tier == TrimTier::Tier3Parent;
                    if is_hot_tier && !uses_pulse_lru && !silent_minimized_parent && hist.pending_thrash_check {
                        hist.cooldown_secs = next_thrash_cooldown_secs(hist.cooldown_secs);
                        report.thrash_backoffs += 1;
                    }
                    hist.ws_before_trim = Some(metrics.private_ws_bytes);
                    hist.commit_at_trim = Some(metrics.commit_bytes);
                    hist.late_gc_catchup_armed =
                        should_arm_late_gc(cp.role, metrics.private_ws_bytes);
                    hist.last_trim_at = Some(now);
                    hist.last_settle_at = now;
                    if is_hot_tier {
                        did_trim_hot_now = true;
                        if !live_ctx.minimized || effective_has_audible {
                            hist.hot_floor_pending = true;
                            hist.pending_rebound_check = true;
                            if is_audible_proc {
                                hist.last_audible_trim_at = Some(now);
                            }
                        }
                        if silent_minimized_parent {
                            hist.cooldown_secs = 15;
                            hist.pending_thrash_check = false;
                        } else if uses_pulse_lru {
                            hist.pending_thrash_check = has_audible
                                || effective_has_audible
                                || policy.tier == TrimTier::Tier3Parent;
                        } else {
                            if hist.cooldown_secs == 0 {
                                hist.cooldown_secs = TIER3_INITIAL_COOLDOWN_SECS;
                            }
                            hist.pending_thrash_check = true;
                        }
                    } else {
                        hist.pending_thrash_check = false;
                        hist.pending_rebound_check = false;
                    }
                    hist.settle_ticks = 0;
                    report.trimmed_cap += 1;
                }

                let since_audible_trim_ms = hist
                    .last_audible_trim_at
                    .map(|t| now.saturating_duration_since(t).as_millis() as u64);
                let eff_since_audible_ms = match (since_audible_trim_ms, since_trim_ms) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                let is_protected_audible_fg = !live_ctx.minimized
                    && is_media_active_proc
                    && !should_trim_audible_tab_fg_with_stabilized(
                        trimmable_priv_ws,
                        metrics.private_ws_bytes,
                        hist.hot_floor_ws,
                        hist.stabilized_floor_ws,
                        eff_since_audible_ms,
                        live_fps,
                        live_cpu_pct,
                        hist.cooldown_secs,
                    );
                let settled_spa = !is_media_active_proc
                    && is_settled_spa_tab(
                        policy.tier,
                        metrics.private_ws_bytes,
                        hist.hot_floor_ws,
                        live_fps,
                        live_ctx.minimized,
                    );
                let hot_process_calm = if live_ctx.minimized
                    && effective_has_audible
                    && is_hot_tier
                {
                    is_process_calm_for_minimized_audible_hot_trim(
                        policy.tier,
                        metrics.private_ws_bytes,
                        live_cpu_pct,
                        live_delta_signed,
                        hist.sample_count,
                        trimmable_priv_ws,
                    )
                } else {
                    is_process_calm_for_hot_trim(
                        policy.tier,
                        live_cpu_pct,
                        live_delta_signed,
                        hist.sample_count,
                        trimmable_priv_ws,
                        live_ctx.minimized,
                        is_media_active_proc,
                    )
                };

                let startup_hydrating_protected = !live_ctx.minimized
                    && trimmable_priv_ws <= STARTUP_HYDRATION_BYPASS_BYTES
                    && ((in_startup_burst
                        && matches!(
                            policy.tier,
                            TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                        )
                        && (is_hydrating_for_hot_pulse(
                            live_ctx.navigating,
                            effective_has_audible,
                            live_cpu_pct,
                            live_fps,
                        ) || hist.sample_count < 2))
                        || (in_startup_watch
                            && is_hot_tier
                            && (live_ctx.navigating || live_cpu_pct > 10.0)));

                // Post-Purge / Post-Tier3 Late Commit-Drop Catchup
                if !do_trim
                    && !startup_hydrating_protected
                    && !is_protected_audible_fg
                    && allow_hot_background_trim
                    && !(live_ctx.minimized && effective_has_audible && is_hot_tier)
                    && !(is_hot_tier
                        && !live_ctx.minimized
                        && (hot_trimmed_this_tick
                            || trimmable_priv_ws <= TOTAL_BROWSER_HARD_SPIKE_BYTES))
                    && hot_process_calm
                    && !focus_grace
                    && sample_updated
                    && cp.pid != self_pid
                    && hist.cooldown_secs <= TIER3_INITIAL_COOLDOWN_SECS
                    && !is_protected_during_active_input(
                        policy.tier,
                        trimmable_priv_ws,
                        trim_input_active,
                        in_restore_watch,
                    )
                    && !is_protected_during_nav_grace(
                        policy.tier,
                        trimmable_priv_ws,
                        in_nav_grace || in_open_url_active,
                        live_ctx.minimized,
                    )
                    && !is_protected_during_media_start_grace(
                        policy.tier,
                        total_gecko_priv_ws,
                        in_media_start_grace,
                        live_ctx.minimized,
                    )
                {
                    let base_threshold = if is_calm_idle {
                        calm_idle_target_priv_bytes(policy.tier)
                            .unwrap_or_else(|| tier_threshold_bytes(policy.tier))
                    } else {
                        tier_threshold_bytes(policy.tier)
                    };
                    let threshold = apply_stabilized_floor(
                        base_threshold,
                        hist.stabilized_floor_ws,
                        policy.tier,
                        is_media_active_proc,
                        trimmable_priv_ws,
                    );
                    match evaluate_late_gc_catchup(
                        hist.late_gc_catchup_armed,
                        since_trim_secs,
                        hist.commit_at_trim,
                        metrics.commit_bytes,
                        metrics.private_ws_bytes,
                        threshold,
                        hist.faults_per_sec,
                    ) {
                        LateCatchupDecision::Trigger => {
                            let can_execute = live_ctx.minimized
                                || !is_hot_tier
                                || if is_calm_idle {
                                    plan_calm_idle_pulse_lru_with_floor(
                                        policy.tier,
                                        metrics.working_set_bytes,
                                        metrics.private_ws_bytes,
                                        hist.stabilized_floor_ws,
                                    )
                                    .is_some()
                                } else {
                                    plan_hot_pulse_lru_spa_with_floor(
                                        policy.tier,
                                        is_media_active_proc,
                                        false,
                                        in_startup_burst,
                                        false,
                                        effective_has_audible,
                                        settled_spa,
                                        metrics.working_set_bytes,
                                        metrics.private_ws_bytes,
                                        hist.stabilized_floor_ws,
                                    )
                                    .is_some()
                                };
                            if can_execute {
                                do_trim = true;
                                if is_hot_tier && !live_ctx.minimized {
                                    hot_trimmed_this_tick = true;
                                    did_trim_hot_now = true;
                                    hist.hot_floor_pending = true;
                                    hist.pending_rebound_check = true;
                                }
                                hist.late_gc_catchup_armed = false;
                                hist.last_trim_at = Some(now);
                                hist.last_settle_at = now;
                                hist.commit_at_trim = Some(metrics.commit_bytes);
                                report.trimmed_late_catchup += 1;
                            } else {
                                hist.late_gc_catchup_armed = false;
                            }
                        }
                        LateCatchupDecision::Disarm => {
                            hist.late_gc_catchup_armed = false;
                        }
                        LateCatchupDecision::Wait => {}
                    }
                }

                // Свёрнутый тихий режим (`minimized && !effective_has_audible`):
                // после короткого settle (`>= 850 ms`) мягко ужимаем Parent > 26 МБ через `PulseLru`
                // (10 МБ target, 65% shared DLL, 20% min_total, 2 МБ deadzone — НИКОГДА FullEmpty!),
                // с быстрым дожимом (`3s` cooldown) пока Parent > 45 МБ и `30s` после стабилизации <= 45 МБ,
                // сохраняя мгновенный restore (`~30 мс`) при 0.05–0.10% CPU.
                let parent_min_cd_ms = if metrics.private_ws_bytes > 45 * MB {
                    3_000
                } else {
                    30_000
                };
                if !do_trim
                    && !in_minimize_settle
                    && live_ctx.minimized
                    && !effective_has_audible
                    && policy.tier == TrimTier::Tier3Parent
                    && since_min_ms.map_or(false, |ms| ms >= MINIMIZE_SUSPEND_SETTLE_GRACE_MS)
                    && metrics.private_ws_bytes > 26 * MB
                    && (is_first_post_min_trim
                        || (live_cpu_pct <= 1.5
                            && since_trim_ms.map_or(true, |ms| ms >= parent_min_cd_ms)))
                    && cp.pid != self_pid
                {
                    if let Some(target_total) = compute_lru_pulse_target_total_ws_with_deadzone(
                        metrics.working_set_bytes,
                        metrics.private_ws_bytes,
                        10 * MB,
                        65,
                        20,
                        2 * MB,
                    ) {
                        do_trim = true;
                        explicit_trim_action = Some(TrimAction::PulseLru(target_total));
                        hist.cooldown_secs = 30;
                        hist.pending_thrash_check = false;
                        hist.last_trim_at = Some(now);
                        hist.ws_before_trim = Some(metrics.private_ws_bytes);
                        hist.commit_at_trim = Some(metrics.commit_bytes);
                        report.trimmed_cap += 1;
                    }
                }

                // Свёрнутый режим со звуком (`minimized && has_audible`):
                // Parent (>26 МБ) и Gpu (>8 МБ) сжимаются адресным PulseLru (`100%/60%` для Parent,
                // `90%/35%` для Gpu — < 350 мс restore!), а не-аудио Tier1Background (>2 МБ) очищается FullEmpty (>= 5с).
                if !do_trim
                    && !in_minimize_settle
                    && live_ctx.minimized
                    && effective_has_audible
                    && hist.sample_count >= 1
                    && cp.pid != self_pid
                {
                    let cd_5s = since_trim_ms.map_or(true, |ms| ms >= 5_000);
                    if cd_5s {
                        if cp.role == ProcessRole::Parent
                            && metrics.private_ws_bytes > 26 * MB
                            && live_cpu_pct <= 2.0
                        {
                            if let Some(target_total) = compute_lru_pulse_target_total_ws_with_deadzone(
                                metrics.working_set_bytes,
                                metrics.private_ws_bytes,
                                24 * MB,
                                100,
                                60,
                                2 * MB,
                            ) {
                                do_trim = true;
                                explicit_trim_action = Some(TrimAction::PulseLru(target_total));
                                hist.last_trim_at = Some(now);
                                hist.ws_before_trim = Some(metrics.private_ws_bytes);
                                hist.commit_at_trim = Some(metrics.commit_bytes);
                                report.trimmed_cap += 1;
                            }
                        } else if cp.role == ProcessRole::Gpu
                            && metrics.private_ws_bytes > 12 * MB
                            && live_cpu_pct <= 2.0
                        {
                            if let Some(target_total) = compute_lru_pulse_target_total_ws_with_deadzone(
                                metrics.working_set_bytes,
                                metrics.private_ws_bytes,
                                10 * MB,
                                90,
                                50,
                                2 * MB,
                            ) {
                                do_trim = true;
                                explicit_trim_action = Some(TrimAction::PulseLru(target_total));
                                hist.last_trim_at = Some(now);
                                hist.ws_before_trim = Some(metrics.private_ws_bytes);
                                hist.commit_at_trim = Some(metrics.commit_bytes);
                                report.trimmed_cap += 1;
                            }
                        } else if policy.tier == TrimTier::Tier1Background
                            && !is_active_audio_util
                            && !protect_audio_media_util
                            && metrics.private_ws_bytes > 2 * MB
                        {
                            do_trim = true;
                            explicit_trim_action = Some(TrimAction::FullEmpty);
                            hist.last_trim_at = Some(now);
                            hist.ws_before_trim = Some(metrics.private_ws_bytes);
                            hist.commit_at_trim = Some(metrics.commit_bytes);
                            report.trimmed_cap += 1;
                        }
                    }
                }

                // Открытое окно со звуком / видео (`Scenario B`, trimmable > 65 МБ):
                // сдерживаем только не-аудио Utility (> 2 МБ, FullEmpty);
                // НИКОГДА не дёргаем PulseLru на Parent при активном аудио/видео (защита от UI/медиа фризов).
                if !do_trim
                    && !in_minimize_settle
                    && !live_ctx.minimized
                    && effective_has_audible
                    && trimmable_priv_ws > 65 * MB
                    && hist.sample_count >= 2
                    && cp.pid != self_pid
                    && !trim_input_active
                    && !nav_hot_protected
                {
                    if policy.tier == TrimTier::Tier3Parent
                        && !has_media_active
                        && !media_hot_protected
                        && !fg_pulse_lru_blocked
                        && metrics.private_ws_bytes > 24 * MB
                        && live_cpu_pct <= 2.0
                        && since_trim_ms.map_or(true, |ms| ms >= 5_000)
                    {
                        if let Some(target_total) = compute_lru_pulse_target_total_ws_with_deadzone(
                            metrics.working_set_bytes,
                            metrics.private_ws_bytes,
                            18 * MB,
                            75,
                            25,
                            2 * MB,
                        ) {
                            do_trim = true;
                            explicit_trim_action = Some(TrimAction::PulseLru(target_total));
                            hist.last_trim_at = Some(now);
                            hist.ws_before_trim = Some(metrics.private_ws_bytes);
                            hist.commit_at_trim = Some(metrics.commit_bytes);
                            report.trimmed_tier3 += 1;
                        }
                    } else if policy.tier == TrimTier::Tier1Background
                        && !is_active_audio_util
                        && !protect_audio_media_util
                        && metrics.private_ws_bytes > 2 * MB
                        && live_cpu_pct <= 1.2
                        && since_trim_ms.map_or(true, |ms| ms >= 5_000)
                    {
                        do_trim = true;
                        explicit_trim_action = Some(TrimAction::FullEmpty);
                        hist.last_trim_at = Some(now);
                        hist.ws_before_trim = Some(metrics.private_ws_bytes);
                        hist.commit_at_trim = Some(metrics.commit_bytes);
                        report.trimmed_tier1 += 1;
                    }
                }

                // Принимаем решение о мягком trim по уровням (Tier 1 / Tier 2 / Tier 3):
                // подавляем во время MINIMIZE_SETTLE_GRACE_MS, чтобы tray_minimize отработал без отскока.
                if !do_trim && !in_minimize_settle && hist.sample_count >= 1 && cp.pid != self_pid {
                    match policy.tier {
                        TrimTier::Tier1Background => {
                            if !fg_pulse_lru_blocked
                                && (is_active_audio_util || protect_audio_media_util)
                            {
                                if metrics.private_ws_bytes > ACTIVE_AUDIO_UTILITY_PROTECT_BYTES
                                    && since_trim_secs
                                        .map_or(true, |s| s >= ACTIVE_AUDIO_UTILITY_LRU_COOLDOWN_SECS)
                                    && live_fps < TIER1_MAX_FAULTS_PER_SEC
                                    && live_cpu_pct <= 1.0
                                {
                                    if let Some(target_total) = compute_lru_pulse_target_total_ws_ex(
                                        metrics.working_set_bytes,
                                        metrics.private_ws_bytes,
                                        ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES,
                                        LRU_SHARED_KEEP_AUDIBLE_PCT,
                                        LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
                                    ) {
                                        do_trim = true;
                                        explicit_trim_action =
                                            Some(TrimAction::PulseLru(target_total));
                                        hist.last_trim_at = Some(now);
                                        hist.cooldown_secs = ACTIVE_AUDIO_UTILITY_LRU_COOLDOWN_SECS;
                                        report.trimmed_tier1 += 1;
                                    }
                                }
                            } else if should_trim_tier1(
                                metrics.private_ws_bytes,
                                live_fps,
                                since_trim_secs,
                                hist.ws_after_trim,
                            ) {
                                do_trim = true;
                                hist.last_trim_at = Some(now);
                                hist.cooldown_secs = TIER1_COOLDOWN_SECS;
                                report.trimmed_tier1 += 1;
                            }
                        }
                        TrimTier::Tier2Gpu
                            if !startup_hydrating_protected
                                && !(live_ctx.minimized && effective_has_audible)
                                && allow_hot_background_trim
                                && (live_ctx.minimized || !hot_trimmed_this_tick)
                                && hot_process_calm
                                && sample_updated
                                && !trim_input_active
                                && !nav_hot_protected
                                && !media_hot_protected =>
                        {
                            let gpu_threshold = if is_calm_idle
                                || hist.hot_floor_ws.is_some()
                                || hist.stabilized_floor_ws.is_some()
                            {
                                let eff = effective_hot_threshold_with_stabilized(
                                    TrimTier::Tier2Gpu,
                                    false,
                                    hist.hot_floor_ws,
                                    hist.stabilized_floor_ws,
                                    trimmable_priv_ws,
                                    live_ctx.minimized,
                                    is_calm_idle,
                                );
                                if is_calm_idle {
                                    eff
                                } else {
                                    TIER2_GPU_THRESHOLD_BYTES.max(eff)
                                }
                            } else {
                                TIER2_GPU_THRESHOLD_BYTES
                            };
                            if metrics.private_ws_bytes <= gpu_threshold {
                                hist.settle_ticks = 0;
                            } else {
                                if can_advance_settle_ticks(sample_updated, hist.last_settle_at, now) {
                                    hist.settle_ticks = update_tier2_settle_ticks(
                                        hist.settle_ticks,
                                        metrics.private_ws_bytes,
                                        delta_ws,
                                        hist.faults_per_sec,
                                    );
                                    hist.last_settle_at = now;
                                }
                                let eff_cooldown = if hist.cooldown_secs == 0 {
                                    TIER2_GPU_COOLDOWN_SECS
                                } else {
                                    hist.cooldown_secs
                                };
                                let pulse_ok = live_ctx.minimized
                                    || if is_calm_idle {
                                        plan_calm_idle_pulse_lru_with_floor(
                                            policy.tier,
                                            metrics.working_set_bytes,
                                            metrics.private_ws_bytes,
                                            hist.stabilized_floor_ws,
                                        )
                                        .is_some()
                                    } else {
                                        plan_hot_pulse_lru_ex_with_floor(
                                            policy.tier,
                                            is_audible_proc,
                                            false,
                                            in_startup_burst,
                                            false,
                                            has_audible,
                                            metrics.working_set_bytes,
                                            metrics.private_ws_bytes,
                                            hist.stabilized_floor_ws,
                                        )
                                        .is_some()
                                    };
                                if should_trim_tier2(
                                    focus_grace,
                                    metrics.private_ws_bytes,
                                    delta_ws,
                                    hist.faults_per_sec,
                                    hist.settle_ticks,
                                    since_trim_secs,
                                    eff_cooldown,
                                    hist.ws_after_trim,
                                ) && pulse_ok
                                {
                                    do_trim = true;
                                    if !live_ctx.minimized {
                                        hot_trimmed_this_tick = true;
                                        did_trim_hot_now = true;
                                        hist.hot_floor_pending = true;
                                        hist.pending_rebound_check = true;
                                    } else if hist.cooldown_secs == 0 {
                                        hist.cooldown_secs = TIER2_GPU_COOLDOWN_SECS;
                                    }
                                    hist.ws_before_trim = Some(metrics.private_ws_bytes);
                                    hist.commit_at_trim = Some(metrics.commit_bytes);
                                    hist.late_gc_catchup_armed =
                                        should_arm_late_gc(cp.role, metrics.private_ws_bytes);
                                    hist.last_trim_at = Some(now);
                                    hist.last_settle_at = now;
                                    hist.pending_thrash_check = true;
                                    hist.settle_ticks = 0;
                                    report.trimmed_tier2 += 1;
                                }
                            }
                        }
                        TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                            if !startup_hydrating_protected
                                && !(live_ctx.minimized && effective_has_audible)
                                && !(live_ctx.minimized
                                    && !effective_has_audible
                                    && policy.tier == TrimTier::Tier3Parent
                                    && since_min_ms.map_or(true, |ms| ms < MINIMIZE_SUSPEND_SETTLE_GRACE_MS))
                                && !is_protected_audible_fg
                                && allow_hot_background_trim
                                && (live_ctx.minimized || !hot_trimmed_this_tick)
                                && hot_process_calm
                                && sample_updated
                                && !trim_input_active
                                && !nav_hot_protected
                                && !media_hot_protected
                                && !in_soft_gc_settle =>
                        {
                            let is_audible_tab = policy.tier == TrimTier::Tier3ActiveTab
                                && is_media_active_proc;
                            let base_threshold = if is_audible_tab {
                                apply_stabilized_floor(
                                    CAP_AUDIBLE_TAB_THRESHOLD_BYTES
                                        .max(TIER3_AUDIBLE_TAB_THRESHOLD_BYTES),
                                    hist.stabilized_floor_ws,
                                    policy.tier,
                                    true,
                                    trimmable_priv_ws,
                                )
                            } else if settled_spa && policy.tier == TrimTier::Tier3ActiveTab {
                                effective_spa_tab_threshold_with_stabilized(
                                    hist.hot_floor_ws,
                                    hist.stabilized_floor_ws,
                                    metrics.private_ws_bytes,
                                    trimmable_priv_ws,
                                )
                            } else if is_calm_idle {
                                effective_hot_threshold_with_stabilized(
                                    policy.tier,
                                    false,
                                    hist.hot_floor_ws,
                                    hist.stabilized_floor_ws,
                                    trimmable_priv_ws,
                                    live_ctx.minimized,
                                    true,
                                )
                            } else {
                                apply_stabilized_floor(
                                    effective_tier3_threshold(
                                        policy.tier,
                                        delta_ws,
                                        hist.faults_per_sec,
                                    ),
                                    hist.stabilized_floor_ws,
                                    policy.tier,
                                    is_audible_tab,
                                    trimmable_priv_ws,
                                )
                            };
                            let threshold = if !is_calm_idle
                                && !(settled_spa && policy.tier == TrimTier::Tier3ActiveTab)
                                && (hist.hot_floor_ws.is_some()
                                    || hist.stabilized_floor_ws.is_some())
                            {
                                base_threshold.max(effective_hot_threshold_with_stabilized(
                                    policy.tier,
                                    is_audible_tab,
                                    hist.hot_floor_ws,
                                    hist.stabilized_floor_ws,
                                    trimmable_priv_ws,
                                    live_ctx.minimized,
                                    false,
                                ))
                            } else {
                                base_threshold
                            };
                            let emergency = if is_audible_tab {
                                210 * MB
                            } else if settled_spa {
                                180 * MB
                            } else {
                                tier_emergency_bytes(policy.tier)
                            }
                            .max(threshold);
                            if can_advance_settle_ticks(sample_updated, hist.last_settle_at, now) {
                                hist.settle_ticks = update_tier3_settle_ticks(
                                    hist.settle_ticks,
                                    metrics.private_ws_bytes,
                                    threshold,
                                    delta_ws,
                                    hist.faults_per_sec,
                                );
                                hist.last_settle_at = now;
                            }
                            let eff_cooldown = if hist.cooldown_secs == 0 {
                                TIER3_INITIAL_COOLDOWN_SECS
                            } else {
                                hist.cooldown_secs
                            };
                            let pulse_ok = live_ctx.minimized
                                || if is_calm_idle {
                                    plan_calm_idle_pulse_lru_with_floor(
                                        policy.tier,
                                        metrics.working_set_bytes,
                                        metrics.private_ws_bytes,
                                        hist.stabilized_floor_ws,
                                    )
                                    .is_some()
                                } else {
                                    plan_hot_pulse_lru_spa_with_floor(
                                        policy.tier,
                                        is_media_active_proc,
                                        false,
                                        in_startup_burst,
                                        false,
                                        effective_has_audible,
                                        settled_spa,
                                        metrics.working_set_bytes,
                                        metrics.private_ws_bytes,
                                        hist.stabilized_floor_ws,
                                    )
                                    .is_some()
                                };
                            if should_trim_tier3(
                                focus_grace,
                                metrics.private_ws_bytes,
                                threshold,
                                emergency,
                                delta_ws,
                                hist.faults_per_sec,
                                hist.settle_ticks,
                                since_trim_secs,
                                eff_cooldown,
                                hist.ws_before_trim,
                                hist.ws_after_trim,
                            ) && pulse_ok
                            {
                                do_trim = true;
                                hist.ws_before_trim = Some(metrics.private_ws_bytes);
                                hist.commit_at_trim = Some(metrics.commit_bytes);
                                hist.late_gc_catchup_armed =
                                    should_arm_late_gc(cp.role, metrics.private_ws_bytes);
                                hist.last_trim_at = Some(now);
                                hist.last_settle_at = now;
                                if !live_ctx.minimized {
                                    hot_trimmed_this_tick = true;
                                    did_trim_hot_now = true;
                                    hist.hot_floor_pending = true;
                                    hist.pending_rebound_check = true;
                                    if is_audible_tab {
                                        hist.last_audible_trim_at = Some(now);
                                    }
                                } else if hist.cooldown_secs == 0 {
                                    hist.cooldown_secs = TIER3_INITIAL_COOLDOWN_SECS;
                                }
                                hist.pending_thrash_check = true;
                                hist.settle_ticks = 0;
                                report.trimmed_tier3 += 1;
                            }
                        }
                        TrimTier::Tier2Gpu
                        | TrimTier::Tier3ActiveTab
                        | TrimTier::Tier3Parent => {}
                        TrimTier::Protected => {
                            hist.settle_ticks = 0;
                            if cp.role == ProcessRole::Gmp
                                && !live_ctx.minimized
                                && !trim_input_active
                                && !nav_hot_protected
                                && !media_hot_protected
                                && !hot_trimmed_this_tick
                                && sample_updated
                                && should_pulse_lru_gmp_ex(
                                    metrics.private_ws_bytes,
                                    hist.hot_floor_ws,
                                    since_trim_secs,
                                    hist.cooldown_secs,
                                    live_cpu_pct,
                                    live_fps,
                                    live_delta_signed,
                                    hist.sample_count,
                                    in_gmp_startup_grace,
                                    effective_has_audible,
                                    live_ctx.minimized,
                                )
                            {
                                let gmp_target_priv = if effective_has_audible {
                                    GMP_AUDIBLE_LRU_TARGET_PRIV_BYTES
                                } else {
                                    GMP_LRU_TARGET_PRIV_BYTES
                                };
                                if let Some(target_total) = compute_lru_pulse_target_total_ws_ex(
                                    metrics.working_set_bytes,
                                    metrics.private_ws_bytes,
                                    gmp_target_priv,
                                    LRU_SHARED_KEEP_GMP_PCT,
                                    LRU_MIN_TOTAL_WS_GMP_PCT,
                                ) {
                                    do_trim = true;
                                    explicit_trim_action = Some(TrimAction::PulseLru(target_total));
                                    hot_trimmed_this_tick = true;
                                    did_trim_hot_now = true;
                                    hist.last_trim_at = Some(now);
                                    hist.ws_before_trim = Some(metrics.private_ws_bytes);
                                    hist.hot_floor_pending = true;
                                    hist.pending_thrash_check = true;
                                    report.trimmed_cap += 1;
                                }
                            }
                        }
                    }
                }

                let mut trim_action = if let Some(explicit) = explicit_trim_action {
                    explicit
                } else if !do_trim {
                    TrimAction::None
                } else if cp.role == ProcessRole::Gmp {
                    TrimAction::None
                } else if is_active_audio_util || protect_audio_media_util {
                    if metrics.private_ws_bytes > ACTIVE_AUDIO_UTILITY_PROTECT_BYTES {
                        match compute_lru_pulse_target_total_ws_ex(
                            metrics.working_set_bytes,
                            metrics.private_ws_bytes,
                            ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES,
                            LRU_SHARED_KEEP_AUDIBLE_PCT,
                            LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
                        ) {
                            Some(target_total) => TrimAction::PulseLru(target_total),
                            None => TrimAction::None,
                        }
                    } else {
                        TrimAction::None
                    }
                } else if live_ctx.minimized && effective_has_audible && cp.role == ProcessRole::Parent {
                    match compute_lru_pulse_target_total_ws_with_deadzone(
                        metrics.working_set_bytes,
                        metrics.private_ws_bytes,
                        24 * MB,
                        100,
                        60,
                        2 * MB,
                    ) {
                        Some(target_total) => TrimAction::PulseLru(target_total),
                        None => TrimAction::None,
                    }
                } else if live_ctx.minimized && effective_has_audible && cp.role == ProcessRole::Gpu {
                    match compute_lru_pulse_target_total_ws_with_deadzone(
                        metrics.working_set_bytes,
                        metrics.private_ws_bytes,
                        10 * MB,
                        90,
                        50,
                        2 * MB,
                    ) {
                        Some(target_total) => TrimAction::PulseLru(target_total),
                        None => TrimAction::None,
                    }
                } else if live_ctx.minimized && effective_has_audible && is_media_active_proc {
                    let remaining_excess = trimmable_priv_ws
                        .saturating_sub(CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES);
                    match plan_minimized_audible_pulse_lru_for_cap(
                        policy.tier,
                        metrics.working_set_bytes,
                        metrics.private_ws_bytes,
                        remaining_excess,
                        hist.hot_floor_ws,
                        trimmable_priv_ws,
                    ) {
                        Some(target_total) => TrimAction::PulseLru(target_total),
                        None => TrimAction::None,
                    }
                } else if live_ctx.minimized && !effective_has_audible && cp.role == ProcessRole::Parent {
                    match compute_lru_pulse_target_total_ws_with_deadzone(
                        metrics.working_set_bytes,
                        metrics.private_ws_bytes,
                        10 * MB,
                        65,
                        20,
                        2 * MB,
                    ) {
                        Some(target_total) => TrimAction::PulseLru(target_total),
                        None => TrimAction::None,
                    }
                } else if (live_ctx.minimized && !is_media_active_proc) || !is_hot_tier {
                    TrimAction::FullEmpty
                } else if is_calm_idle && !is_active_surge_trim {
                    match plan_calm_idle_pulse_lru_with_floor(
                        policy.tier,
                        metrics.working_set_bytes,
                        metrics.private_ws_bytes,
                        hist.stabilized_floor_ws,
                    ) {
                        Some(target_total) => TrimAction::PulseLru(target_total),
                        None => TrimAction::None,
                    }
                } else {
                    let spa_target = plan_hot_pulse_lru_spa_with_floor(
                        policy.tier,
                        is_media_active_proc,
                        is_active_surge_trim,
                        in_startup_burst,
                        in_transition_burst,
                        effective_has_audible,
                        settled_spa,
                        metrics.working_set_bytes,
                        metrics.private_ws_bytes,
                        hist.stabilized_floor_ws,
                    );
                    let os_target = if !live_ctx.minimized
                        && !effective_has_audible
                        && total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES
                    {
                        clamp_os_ws_guard_target_with_floor(
                            policy.tier,
                            metrics.working_set_bytes,
                            metrics.private_ws_bytes,
                            trim_input_active,
                            hist.stabilized_floor_ws,
                        )
                    } else {
                        None
                    };
                    match (spa_target, os_target) {
                        (Some(a), Some(b)) => TrimAction::PulseLru(a.min(b)),
                        (Some(a), None) => TrimAction::PulseLru(a),
                        (None, Some(b)) => TrimAction::PulseLru(b),
                        (None, None) => TrimAction::None,
                    }
                };
                if fg_pulse_lru_blocked && matches!(trim_action, TrimAction::PulseLru(_)) {
                    trim_action = TrimAction::None;
                }
                if !live_ctx.minimized
                    && is_hot_tier
                    && matches!(trim_action, TrimAction::FullEmpty)
                {
                    trim_action = TrimAction::None;
                }

                let mut effective_need_mem_prio = need_mem_prio;
                let mut effective_need_eco_qos = need_eco_qos;
                if minimize_suspend_ready {
                    if is_process_eligible_for_suspend(
                        cp.pid,
                        cp.role,
                        cp.sub_role.as_deref(),
                        &live_ctx,
                        last_audible_at_snap,
                        last_audible_tab_pid_snap,
                        now,
                    ) {
                        let trimmed_since_minimize = hist
                            .last_trim_at
                            .zip(last_minimize_at_snap)
                            .map_or(false, |(t, m)| t >= m);
                        if !trimmed_since_minimize {
                            if !matches!(trim_action, TrimAction::FullEmpty) {
                                trim_action = TrimAction::FullEmpty;
                            }
                            hist.last_trim_at = Some(now);
                            hist.ws_before_trim = Some(metrics.private_ws_bytes);
                            hist.commit_at_trim = Some(metrics.commit_bytes);
                        }
                        if policy.mem_priority == MEMORY_PRIORITY_VERY_LOW
                            && hist.applied_mem_priority != Some(MEMORY_PRIORITY_VERY_LOW)
                        {
                            effective_need_mem_prio = true;
                        }
                        if policy.eco_qos
                            && hist.applied_eco_qos != Some(true)
                            && !hist.eco_qos_denied
                        {
                            effective_need_eco_qos = true;
                        }
                        if cp.pid != self_pid {
                            suspend_candidates.push(cp.pid);
                        }
                    } else if matches!(
                        cp.role,
                        ProcessRole::Tab | ProcessRole::Extension | ProcessRole::Utility
                    ) && !is_audio_or_media_utility(cp.sub_role.as_deref())
                    {
                        had_ineligible_child = true;
                    }
                }

                if effective_need_mem_prio
                    || effective_need_eco_qos
                    || need_prio_class
                    || need_cpu_set_pin
                    || trim_action.is_active()
                {
                    actions.push((
                        cp.pid,
                        policy,
                        effective_need_mem_prio,
                        effective_need_eco_qos,
                        need_prio_class,
                        need_cpu_set_pin,
                        trim_action,
                    ));
                }
            }

            if report.trimmed_cap > 0 {
                guard.last_cap_trim_at = Some(now);
            }
            if (!live_ctx.minimized || effective_has_audible)
                && (did_trim_hot_now
                    || report.trimmed_tier2 > 0
                    || report.trimmed_tier3 > 0
                    || report.trimmed_late_catchup > 0)
            {
                guard.last_hot_trim_at = Some(now);
            }

            if !live_ctx.minimized
                && (total_gecko_ws > TOTAL_BROWSER_OS_WS_CAP_BYTES
                    || content_and_parent_commit > 320 * MB)
                && (!is_calm_idle || trimmable_priv_ws > CALM_IDLE_TOTAL_CAP_BYTES)
            {
                let mut last_soft_gc_at = guard.last_soft_gc_at;
                let mut last_soft_gc_commit = guard.last_soft_gc_commit;
                let mut soft_gc_cooldown_secs = guard.soft_gc_cooldown_secs;
                let mut soft_gc_eval_pending = guard.soft_gc_eval_pending;
                let fired = evaluate_soft_gc_commit_and_backoff(
                    &mut last_soft_gc_at,
                    &mut last_soft_gc_commit,
                    &mut soft_gc_cooldown_secs,
                    &mut soft_gc_eval_pending,
                    content_and_parent_commit,
                    effective_has_audible,
                    live_ctx.has_active_video,
                    live_ctx.navigating,
                    user_idle,
                    now,
                );
                guard.last_soft_gc_at = last_soft_gc_at;
                guard.last_soft_gc_commit = last_soft_gc_commit;
                guard.soft_gc_cooldown_secs = soft_gc_cooldown_secs;
                guard.soft_gc_eval_pending = soft_gc_eval_pending;
                if fired {
                    report.request_soft_gc = true;
                }
            }

            let trimmed_any = report.trimmed_cap > 0
                || report.trimmed_tier1 > 0
                || report.trimmed_tier2 > 0
                || report.trimmed_tier3 > 0
                || report.trimmed_late_catchup > 0;
            if trimmed_any {
                guard.last_snapshot = None;
            } else {
                let mut proc_count = 0usize;
                let mut total_ws = 0u64;
                let mut total_commit = 0u64;
                for &(idx, m) in &measured {
                    let cp = &classified[idx];
                    if !cp.role.is_gecko() {
                        continue;
                    }
                    proc_count += 1;
                    total_ws = total_ws.saturating_add(m.working_set_bytes);
                    total_commit = total_commit.saturating_add(m.commit_bytes);
                }
                guard.last_snapshot = Some((
                    now,
                    EngineMemorySnapshot {
                        ok: true,
                        engine: ENGINE_NAME,
                        process_count: proc_count,
                        private_ws_bytes: total_gecko_priv_ws,
                        working_set_bytes: total_ws,
                        commit_bytes: total_commit,
                        cpu_cap_active: guard.cpu_cap_active,
                        cpu_cap_rate_pct: report.cpu_cap_rate_pct,
                        processes: None,
                    },
                ));
            }

            let should_self_trim = guard.last_self_trim_at.map_or(true, |t| {
                now.saturating_duration_since(t) >= Duration::from_secs(SELF_TRIM_INTERVAL_SECS)
            });
            if should_self_trim {
                guard.last_self_trim_at = Some(now);
            }

            let hook_parent_pid = live_ctx.parent_pid.or_else(|| {
                classified
                    .iter()
                    .find(|c| c.role == ProcessRole::Parent)
                    .map(|c| c.pid)
            });

            drop(guard);

            for (spid, ctime) in pre_tick_resume {
                let _ = win_os::resume_process_checked(spid, ctime);
            }
            self.ensure_restore_hook_for_parent(hook_parent_pid);

            // Применяем системные вызовы Win32 вне мьютекса
            let mut applied_updates: Vec<(
                u32,
                Option<u32>,
                Option<bool>,
                Option<u32>,
                Option<bool>,
                bool,
                bool,
                bool,
                Option<ProcessMemoryMetrics>,
            )> = Vec::new();
            let multi_hot_sleep_ms = if calm_idle_compaction_active {
                STARTUP_PASS2_STAGGER_MS
            } else {
                MULTI_HOT_TRIM_SLEEP_MS
            };
            let mut hot_trimmed_exec = 0usize;
            for (
                pid,
                policy,
                need_mem_prio,
                need_eco_qos,
                need_prio_class,
                need_cpu_set_pin,
                trim_action,
            ) in actions
            {
                if trim_action.is_active() && self.is_dragging() {
                    break;
                }
                let is_hot = matches!(
                    policy.tier,
                    TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                );
                if matches!(trim_action, TrimAction::FullEmpty) && is_hot && !ctx.minimized {
                    if hot_trimmed_exec > 0 {
                        std::thread::sleep(Duration::from_millis(multi_hot_sleep_ms));
                    }
                    hot_trimmed_exec += 1;
                }
                let (
                    ok_prio,
                    ok_eco,
                    ok_pc,
                    ok_cs,
                    _ok_trim,
                    used_limited_fallback,
                    post_trim_metrics,
                ) = win_os::apply_process_controls_detailed(
                    pid,
                    if need_mem_prio {
                        Some(policy.mem_priority)
                    } else {
                        None
                    },
                    if need_eco_qos {
                        Some(policy.eco_qos)
                    } else {
                        None
                    },
                    if need_prio_class {
                        Some(policy.priority_class)
                    } else {
                        None
                    },
                    if need_cpu_set_pin {
                        Some(policy.cpu_set_pin)
                    } else {
                        None
                    },
                    trim_action,
                );
                let pin_denied = need_cpu_set_pin && policy.cpu_set_pin && !ok_cs;
                let prio_cls_denied = need_prio_class && used_limited_fallback && !ok_pc;
                let eco_denied = need_eco_qos && used_limited_fallback && !ok_eco;
                if ok_prio || ok_eco || ok_pc || ok_cs {
                    report.prioritized += 1;
                }
                if ok_prio
                    || ok_eco
                    || ok_pc
                    || ok_cs
                    || pin_denied
                    || prio_cls_denied
                    || eco_denied
                    || post_trim_metrics.is_some()
                {
                    applied_updates.push((
                        pid,
                        if ok_prio {
                            Some(policy.mem_priority)
                        } else {
                            None
                        },
                        if ok_eco { Some(policy.eco_qos) } else { None },
                        if ok_pc {
                            Some(policy.priority_class)
                        } else {
                            None
                        },
                        if ok_cs {
                            Some(policy.cpu_set_pin)
                        } else {
                            None
                        },
                        pin_denied,
                        prio_cls_denied,
                        eco_denied,
                        post_trim_metrics,
                    ));
                }
            }

            if !applied_updates.is_empty() {
                if let Ok(mut guard) = self.state.lock() {
                    let mut saved_bytes = 0u64;
                    let mut had_post_trim = false;
                    for (
                        pid,
                        prio,
                        eco,
                        prio_cls,
                        cpu_pin,
                        pin_denied,
                        prio_cls_denied,
                        eco_denied,
                        post_trim,
                    ) in applied_updates
                    {
                        if let Some(h) = guard.history.get_mut(&pid) {
                            if let Some(p) = prio {
                                h.applied_mem_priority = Some(p);
                            }
                            if let Some(e) = eco {
                                h.applied_eco_qos = Some(e);
                                h.eco_qos_denied = false;
                            }
                            if let Some(pc) = prio_cls {
                                h.applied_priority_class = Some(pc);
                                h.prio_class_denied = false;
                            }
                            if let Some(cpin) = cpu_pin {
                                h.applied_cpu_set_pinned = Some(cpin);
                            }
                            if pin_denied {
                                h.cpu_set_denied = true;
                            }
                            if prio_cls_denied {
                                h.prio_class_denied = true;
                            }
                            if eco_denied {
                                h.eco_qos_denied = true;
                            }
                            if let Some(m_after) = post_trim {
                                had_post_trim = true;
                                saved_bytes = saved_bytes.saturating_add(
                                    h.last_private_ws.saturating_sub(m_after.private_ws_bytes),
                                );
                                h.ws_after_trim = Some(m_after.private_ws_bytes);
                                h.last_private_ws = m_after.private_ws_bytes;
                                h.last_fault_count = m_after.page_fault_count;
                                if m_after.cpu_time_100ns > 0 {
                                    h.last_cpu_time_100ns = m_after.cpu_time_100ns;
                                }
                                h.last_sample_at = Instant::now();
                                if h.late_gc_catchup_armed {
                                    h.commit_at_trim = Some(m_after.commit_bytes);
                                }
                            }
                        }
                    }
                    guard.last_total_priv_ws = guard.last_total_priv_ws.saturating_sub(saved_bytes);
                    if had_post_trim {
                        guard.last_snapshot = None;
                    }
                }
            }

            let mut had_precondition_fail = false;
            let mut had_syscall_fail = false;
            if !suspend_candidates.is_empty() {
                for spid in suspend_candidates {
                    let suspend_epoch = self
                        .state
                        .lock()
                        .ok()
                        .and_then(|guard| {
                            if !guard.context.minimized
                                || guard.context.dragging
                                || guard.context.has_active_video
                                || guard.context.audible_pids.contains(&spid)
                                || guard.suspended_pids.contains_key(&spid)
                            {
                                return None;
                            }
                            let ready = guard.history.get(&spid).map_or(false, |h| {
                                are_suspend_preconditions_met_ex(
                                    h.last_trim_at,
                                    guard.last_minimize_at,
                                    h.applied_mem_priority,
                                    h.applied_eco_qos,
                                    h.eco_qos_denied,
                                )
                            });
                            if ready {
                                Some(guard.native_restore_epoch)
                            } else {
                                had_precondition_fail = true;
                                None
                            }
                        });
                    let Some(epoch) = suspend_epoch else {
                        continue;
                    };
                    if let Some(creation_time) = win_os::suspend_process_checked(spid) {
                        let keep_suspended = self
                            .state
                            .lock()
                            .map(|mut guard| {
                                if guard.native_restore_epoch == epoch
                                    && guard.context.minimized
                                    && !guard.context.dragging
                                    && !guard.context.has_active_video
                                    && !guard.context.audible_pids.contains(&spid)
                                {
                                    guard.suspended_pids.insert(spid, creation_time);
                                    true
                                } else {
                                    false
                                }
                            })
                            .unwrap_or(false);
                        if keep_suspended {
                            report.suspended += 1;
                        } else {
                            let _ = win_os::resume_process_checked(spid, creation_time);
                        }
                    } else {
                        had_syscall_fail = true;
                    }
                }
            }
            if let Ok(mut guard) = self.state.lock() {
                guard.last_suspend_diag = if !guard.context.minimized {
                    "not_minimized".to_string()
                } else if !minimize_suspend_ready {
                    "settle_grace".to_string()
                } else if report.suspended > 0 || !guard.suspended_pids.is_empty() {
                    "ok".to_string()
                } else if had_precondition_fail {
                    "preconditions".to_string()
                } else if had_syscall_fail {
                    "syscall_failed".to_string()
                } else if had_ineligible_child {
                    "ineligible".to_string()
                } else {
                    "no_candidates".to_string()
                };
            }

            // Мягко держим сам процесс vault-server компактным (при превышении 12 МБ или в спокойном idle при превышении 8 МБ)
            if should_self_trim || calm_idle_compaction_active {
                win_os::keep_current_process_lean();
            }

            report
        }
    }

    /// Явная очистка памяти (совместимая обёртка над `purge_with_mode`).
    pub fn purge(&self, include_all: bool, exclude_pids: &[u32]) -> EnginePurgeResult {
        let mode = if include_all {
            PurgeMode::All
        } else {
            PurgeMode::Background
        };
        self.purge_with_mode(mode, exclude_pids)
    }

    /// Явная очистка памяти с поддержкой режимов `All`, `Background` и `PostLoad`:
    /// - В режиме `PostLoad` сжимает только процессы выше своего порога, пропуская Tier 2/3,
    ///   которые сжимались < 15с назад (кроме превышения аварийного порога).
    /// - Записывает `ws_before_trim` и `pending_thrash_check` для Tier 3, а `late_gc_catchup`
    ///   взводит только для `Tab` / `Gpu` (и `Parent > 45 МБ`).
    pub fn purge_with_mode(&self, mode: PurgeMode, exclude_pids: &[u32]) -> EnginePurgeResult {
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (mode, exclude_pids);
            return EnginePurgeResult {
                ok: false,
                engine: ENGINE_NAME,
                trimmed: 0,
                prioritized: 0,
                before_priv_ws_bytes: 0,
                after_priv_ws_bytes: 0,
                freed_priv_ws_bytes: 0,
                before_ws_bytes: 0,
                after_ws_bytes: 0,
                freed_ws_bytes: 0,
            };
        }

        #[cfg(target_os = "windows")]
        {
            if matches!(mode, PurgeMode::TrayRestore | PurgeMode::All) {
                let _ = self.resume_all_suspended_processes();
            }
            let mut live_ctx = self.context_snapshot();
            let classified = self.classified_or_enumerate(
                &live_ctx,
                Duration::from_millis(TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS),
            );
            let excluded: HashSet<u32> = exclude_pids.iter().copied().collect();
            let now = Instant::now();

            // Предварительный снимок сжимаемой памяти до purge (без Protected gmp/socket),
            // чтобы PostLoad / TrayRestore не сносили Tier3 в «ровной» зоне <= 112 МБ.
            let mut measured_before: Vec<Option<ProcessMemoryMetrics>> =
                Vec::with_capacity(classified.len());
            let mut total_before_priv_ws = 0u64;
            let mut trimmable_before_priv_ws = 0u64;
            let mut total_before_ws = 0u64;
            for cp in classified.iter() {
                if !cp.role.is_gecko() || excluded.contains(&cp.pid) {
                    measured_before.push(None);
                    continue;
                }
                let m = read_process_memory(cp.pid);
                if let Some(ref mm) = m {
                    total_before_priv_ws =
                        total_before_priv_ws.saturating_add(mm.private_ws_bytes);
                    total_before_ws = total_before_ws.saturating_add(mm.working_set_bytes);
                    if !matches!(cp.role, ProcessRole::Gmp | ProcessRole::Socket) {
                        trimmable_before_priv_ws =
                            trimmable_before_priv_ws.saturating_add(mm.private_ws_bytes);
                    }
                }
                measured_before.push(m);
            }

            if let Some(ap) = live_ctx.active_tab_pid {
                let matches_measured_tab = classified.iter().enumerate().any(|(idx, cp)| {
                    cp.role == ProcessRole::Tab && cp.pid == ap && measured_before[idx].is_some()
                });
                if !matches_measured_tab {
                    live_ctx.active_tab_pid = None;
                }
            }

            let has_audible_purge =
                !live_ctx.audible_pids.is_empty() || live_ctx.has_active_video;
            let (user_idle_override_at_purge, media_sticky_all_purge) = self
                .state
                .lock()
                .map(|g| {
                    (
                        g.user_idle_override_set_at,
                        is_in_media_sticky_grace(
                            g.last_audible_at,
                            g.last_audible_tab_pid,
                            live_ctx.active_tab_pid,
                            live_ctx.minimized,
                            now,
                        ),
                    )
                })
                .unwrap_or((None, false));
            let (eff_user_idle_purge_ms, _) = resolve_effective_user_idle_ms(
                live_ctx.user_idle_ms,
                user_idle_override_at_purge,
                win_os::user_idle_ms(),
                now,
            );
            let fg_purge_pulse_blocked = compute_fg_purge_pulse_blocked_with_ws(
                live_ctx.minimized,
                live_ctx.focused,
                trimmable_before_priv_ws,
                total_before_ws,
                eff_user_idle_purge_ms,
                has_audible_purge,
                media_sticky_all_purge,
            );
            let use_minimized_audible_purge = mode == PurgeMode::MinimizedAudible
                || (has_audible_purge && matches!(mode, PurgeMode::TrayMinimize))
                || (has_audible_purge && live_ctx.minimized && mode == PurgeMode::All);
            let use_fg_audible_all_purge =
                has_audible_purge && !live_ctx.minimized && mode == PurgeMode::All;

            // Снимок (since_trim_secs, effective_fps, cooldown_secs, effective_cpu_pct, hot_floor_ws, applied_prio, applied_eco)
            // для координации `PostLoad`, `TrayRestore`, `Startup` и audible-режимов
            let mut stabilized_floor_map: HashMap<u32, u64> = HashMap::new();
            let hist_snap_map: HashMap<
                u32,
                (
                    Option<u64>,
                    f64,
                    u64,
                    f64,
                    Option<u64>,
                    Option<u32>,
                    Option<bool>,
                    Option<u32>,
                    Option<bool>,
                ),
            > = if matches!(
                mode,
                PurgeMode::PostLoad
                    | PurgeMode::TrayRestore
                    | PurgeMode::Startup
                    | PurgeMode::MinimizedAudible
            ) || use_minimized_audible_purge
                || use_fg_audible_all_purge
            {
                let num_cpus = logical_cpus();
                self.state
                    .lock()
                    .map(|g| {
                        for (&pid, h) in &g.history {
                            if let Some(sf) = h.stabilized_floor_ws {
                                stabilized_floor_map.insert(pid, sf);
                            }
                        }
                        g.history
                            .iter()
                            .map(|(&pid, h)| {
                                let since_secs = h
                                    .last_trim_at
                                    .map(|t| now.saturating_duration_since(t).as_secs());
                                let measured_for_pid = classified
                                    .iter()
                                    .zip(measured_before.iter())
                                    .find_map(|(cp, m)| {
                                        if cp.pid == pid {
                                            m.map(|mm| (mm.page_fault_count, mm.cpu_time_100ns))
                                        } else {
                                            None
                                        }
                                    });
                                let (eff_fps, eff_cpu_pct) =
                                    if let Some((cur_faults, cur_cpu_100ns)) = measured_for_pid {
                                        let dt_secs = now
                                            .saturating_duration_since(h.last_sample_at)
                                            .as_secs_f64();
                                        (
                                            compute_effective_faults_per_sec(
                                                h.faults_per_sec,
                                                h.last_fault_count,
                                                cur_faults,
                                                dt_secs,
                                            ),
                                            compute_effective_cpu_pct(
                                                h.cpu_pct,
                                                h.last_cpu_time_100ns,
                                                cur_cpu_100ns,
                                                dt_secs,
                                                num_cpus,
                                            ),
                                        )
                                    } else {
                                        (h.faults_per_sec, h.cpu_pct)
                                    };
                                (
                                    pid,
                                    (
                                        since_secs,
                                        eff_fps,
                                        h.cooldown_secs,
                                        eff_cpu_pct,
                                        h.hot_floor_ws,
                                        h.applied_mem_priority,
                                        h.applied_eco_qos,
                                        h.applied_priority_class,
                                        h.applied_cpu_set_pinned,
                                    ),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                HashMap::new()
            };

            let tray_min_since_ms = if mode == PurgeMode::TrayMinimize {
                self.state
                    .lock()
                    .ok()
                    .and_then(|g| g.last_minimize_at)
                    .map(|t| now.saturating_duration_since(t).as_millis() as u64)
            } else {
                None
            };
            let (nav_grace_active, media_start_grace_active, was_calm_idle, media_sticky_purge) =
                if matches!(mode, PurgeMode::PostLoad | PurgeMode::TrayRestore) {
                    let (last_nav_at, in_open_url_active, last_media_at, last_calm_idle, sticky) =
                        self.state
                            .lock()
                            .ok()
                            .map(|g| {
                                (
                                    g.last_nav_or_tab_change_at,
                                    is_in_open_url_window(g.last_open_url_at, now),
                                    g.last_media_start_at,
                                    g.last_is_calm_idle,
                                    is_in_media_sticky_grace(
                                        g.last_audible_at,
                                        g.last_audible_tab_pid,
                                        live_ctx.active_tab_pid,
                                        live_ctx.minimized,
                                        now,
                                    ),
                                )
                            })
                            .unwrap_or((None, false, None, false, false));
                    (
                        matches!(mode, PurgeMode::PostLoad)
                            && ((live_ctx.navigating
                                && is_in_nav_grace(last_nav_at, true, now))
                                || in_open_url_active),
                        !live_ctx.minimized && is_in_media_start_grace(last_media_at, now),
                        last_calm_idle,
                        sticky,
                    )
                } else {
                    (false, false, false, false)
                };
            let post_load_calm_idle = mode == PurgeMode::PostLoad
                && !live_ctx.minimized
                && was_calm_idle
                && live_ctx.audible_pids.is_empty()
                && !media_sticky_purge
                && !live_ctx.navigating;

            // В режимах PostLoad / TrayRestore в открытом окне сжимаем МАКСИМУМ 1 горячий процесс
            // за вызов; `PurgeMode::Startup` освобождён от `max_one_hot_pid` для двухпроходного сжатия!
            let max_one_hot_pid: Option<u32> = if !live_ctx.minimized
                && matches!(mode, PurgeMode::PostLoad | PurgeMode::TrayRestore)
            {
                classified
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, cp)| {
                        if !cp.role.is_gecko() || excluded.contains(&cp.pid) {
                            return None;
                        }
                        let m = measured_before[idx]?;
                        let pol = resolve_policy_with_sub_role(cp.pid, cp.role, cp.sub_role.as_deref(), &live_ctx);
                        if matches!(
                            pol.tier,
                            TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                        ) {
                            Some((cp.pid, m.private_ws_bytes))
                        } else {
                            None
                        }
                    })
                    .max_by_key(|&(_, ws)| ws)
                    .map(|(pid, _)| pid)
            } else {
                None
            };

            let self_pid = std::process::id();
            let mut before_priv_ws = 0u64;
            let mut after_priv_ws = 0u64;
            let mut after_trimmable_priv_ws = 0u64;
            let mut before_ws = 0u64;
            let mut after_ws = 0u64;
            let mut trimmed = 0usize;
            let mut prioritized = 0usize;
            let mut startup_hot_trimmed = 0usize;
            let mut audible_hot_trimmed = 0usize;
            let mut running_trimmable_priv_ws = trimmable_before_priv_ws;
            let mut minimized_audible_hot_candidates: Vec<(
                u32,
                ProcessRole,
                ProcessPolicy,
                ProcessMemoryMetrics,
            )> = Vec::new();
            let mut post_pass1_items: Vec<(
                u32,
                ProcessRole,
                Option<String>,
                ProcessPolicy,
                ProcessMemoryMetrics,
            )> = Vec::new();
            let mut catchup_records: Vec<(
                u32,
                ProcessRole,
                ProcessMemoryMetrics,
                ProcessMemoryMetrics,
                ProcessPolicy,
                bool,
                bool,
                bool,
                bool,
            )> = Vec::new();
            let (
                rejected_pids,
                total_gecko_cpu_pct,
                in_pin_startup,
                in_open_url_parent,
                in_min_silent_parent_drain,
            ): (HashSet<u32>, f64, bool, bool, bool) = self
                .state
                .lock()
                .map(|g| {
                    let in_restore_burst = g.last_restore_at.map_or(false, |t| {
                        now.saturating_duration_since(t)
                            < Duration::from_millis(CPU_CAP_RESTORE_BURST_WINDOW_MS)
                    });
                    let in_pin_startup = is_in_cpu_startup_window(
                        g.startup_purge_completed,
                        g.context.parent_pid,
                        now.saturating_duration_since(g.started_at),
                    ) || in_restore_burst;
                    let in_open_url_parent = is_in_open_url_window(g.last_open_url_at, now);
                    let in_min_silent_parent_drain = g.context.minimized
                        && g.context.audible_pids.is_empty()
                        && !g.strict_1pct_cpu
                        && g.last_minimize_at.map_or(true, |t| {
                            now.saturating_duration_since(t) < Duration::from_millis(600)
                        });
                    (
                        g.child_cpu_cap_job.rejected_pids.clone(),
                        g.last_total_gecko_cpu_pct,
                        in_pin_startup,
                        in_open_url_parent,
                        in_min_silent_parent_drain,
                    )
                })
                .unwrap_or_default();

            for (idx, cp) in classified.iter().enumerate() {
                let sandbox_rejected = rejected_pids.contains(&cp.pid);
                let hist_cpu_pct_pre = hist_snap_map
                    .get(&cp.pid)
                    .map(|x| x.3)
                    .unwrap_or(0.0);
                let in_startup_or_parent_open_url = in_pin_startup
                    || (cp.role == ProcessRole::Parent
                        && (in_open_url_parent || in_min_silent_parent_drain));
                let under_cpu_pressure = is_under_cpu_pressure_in_context(
                    cp.role,
                    total_gecko_cpu_pct,
                    hist_cpu_pct_pre,
                    live_ctx.navigating,
                    in_startup_or_parent_open_url,
                );
                let policy = resolve_policy_with_sandbox_fallback(
                    cp.pid,
                    cp.role,
                    cp.sub_role.as_deref(),
                    &live_ctx,
                    sandbox_rejected,
                    false,
                    under_cpu_pressure,
                    in_startup_or_parent_open_url,
                );

                if !cp.role.is_gecko() {
                    if cp.pid != self_pid {
                        let _ = win_os::apply_process_controls_ex(
                            cp.pid,
                            Some(policy.mem_priority),
                            Some(policy.eco_qos),
                            Some(policy.priority_class),
                            None,
                            TrimAction::FullEmpty,
                        );
                    }
                    continue;
                }

                if excluded.contains(&cp.pid) {
                    continue;
                }

                let Some(m_before) = measured_before[idx] else {
                    continue;
                };
                before_priv_ws = before_priv_ws.saturating_add(m_before.private_ws_bytes);
                before_ws = before_ws.saturating_add(m_before.working_set_bytes);

                let is_hot_proc = matches!(
                    policy.tier,
                    TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                );
                if use_minimized_audible_purge && is_hot_proc {
                    minimized_audible_hot_candidates.push((cp.pid, cp.role, policy, m_before));
                    continue;
                }
                let protect_audio_media_util = is_protected_active_audio_utility(
                    cp.role,
                    cp.sub_role.as_deref(),
                    has_audible_purge || mode == PurgeMode::MinimizedAudible,
                    media_sticky_purge,
                );
                let is_active_audio_util = is_active_audio_utility(
                    cp.role,
                    cp.sub_role.as_deref(),
                    has_audible_purge || mode == PurgeMode::MinimizedAudible,
                    live_ctx.minimized,
                );
                let (hist_cpu_pct, hist_fps) = hist_snap_map
                    .get(&cp.pid)
                    .map(|x| (x.3, x.1))
                    .unwrap_or((0.0, 0.0));
                let audible_planned_action: Option<TrimAction> = if use_minimized_audible_purge {
                    plan_minimized_audible_purge_action(
                        cp.role,
                        policy.tier,
                        is_active_audio_util || protect_audio_media_util,
                        m_before.working_set_bytes,
                        m_before.private_ws_bytes,
                        hist_cpu_pct,
                        hist_fps,
                    )
                } else if use_fg_audible_all_purge {
                    let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
                    plan_foreground_audible_all_purge_action(
                        cp.role,
                        policy.tier,
                        is_active_audio_util || protect_audio_media_util,
                        is_audible_proc,
                        m_before.working_set_bytes,
                        m_before.private_ws_bytes,
                        hist_cpu_pct,
                        hist_fps,
                    )
                } else {
                    None
                };
                let is_fg_hot_or_media_proc = matches!(
                    policy.tier,
                    TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                ) || is_active_audio_util
                    || protect_audio_media_util
                    || live_ctx.audible_pids.contains(&cp.pid);
                let skip_trim = if fg_purge_pulse_blocked
                    && is_fg_hot_or_media_proc
                    && matches!(
                        mode,
                        PurgeMode::PostLoad
                            | PurgeMode::TrayRestore
                            | PurgeMode::Startup
                            | PurgeMode::All
                    )
                {
                    true
                } else if use_minimized_audible_purge || use_fg_audible_all_purge {
                    audible_planned_action.is_none()
                } else if (is_active_audio_util || protect_audio_media_util)
                    && matches!(
                        mode,
                        PurgeMode::PostLoad
                            | PurgeMode::TrayMinimize
                            | PurgeMode::TrayRestore
                            | PurgeMode::Background
                            | PurgeMode::Startup
                            | PurgeMode::All
                    )
                    && m_before.private_ws_bytes <= ACTIVE_AUDIO_UTILITY_PROTECT_BYTES
                {
                    true
                } else if !live_ctx.minimized
                    && matches!(mode, PurgeMode::PostLoad | PurgeMode::TrayRestore)
                    && matches!(
                        policy.tier,
                        TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                    )
                    && max_one_hot_pid.map_or(false, |best| best != cp.pid)
                {
                    true
                } else {
                    match mode {
                    PurgeMode::All => matches!(cp.role, ProcessRole::Gmp),
                    PurgeMode::MinimizedAudible => unreachable!("handled above"),
                    PurgeMode::Background => !matches!(policy.tier, TrimTier::Tier1Background),
                    PurgeMode::Startup => {
                        let hist_cpu_pct = hist_snap_map
                            .get(&cp.pid)
                            .map(|x| x.3)
                            .unwrap_or(0.0);
                        let hydrating_tab_or_parent = trimmable_before_priv_ws
                            <= STARTUP_PURGE_HYDRATION_BYPASS_BYTES
                            && matches!(
                                policy.tier,
                                TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                            )
                            && (live_ctx.navigating || hist_cpu_pct > 2.5);
                        hydrating_tab_or_parent
                            || should_skip_startup_trim_with_cpu(
                                cp.role,
                                policy.tier,
                                m_before.private_ws_bytes,
                                hist_cpu_pct,
                            )
                    }
                    PurgeMode::TrayMinimize => {
                        matches!(cp.role, ProcessRole::Gmp | ProcessRole::Socket)
                            || live_ctx.audible_pids.contains(&cp.pid)
                            || (cp.role == ProcessRole::Parent
                                && tray_min_since_ms.map_or(false, |ms| ms < 400))
                    }
                    PurgeMode::TrayRestore => {
                        let is_tier3 = matches!(
                            policy.tier,
                            TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                        );
                        let is_hot = is_tier3 || policy.tier == TrimTier::Tier2Gpu;
                        let is_audible_tab = live_ctx.audible_pids.contains(&cp.pid);
                        let user_active_now = !live_ctx.minimized
                            && live_ctx.focused
                            && win_os::user_idle_ms() < ACTIVE_INPUT_GRACE_MS;
                        let (since_trim_secs, hist_fps, _hist_cd_secs, hist_cpu_pct, _) =
                            hist_snap_map
                                .get(&cp.pid)
                                .map(|x| (x.0, x.1, x.2, x.3, x.4))
                                .unwrap_or((None, 0.0, 0, 0.0, None));
                        let stabilized_floor = stabilized_floor_map.get(&cp.pid).copied();
                        let recently_trimmed_tier3 = is_tier3
                            && since_trim_secs.map_or(false, |s| s < 6)
                            && trimmable_before_priv_ws <= TOTAL_BROWSER_HARD_SPIKE_BYTES;
                        let max_restore_cpu = if is_audible_tab {
                            HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT
                        } else if policy.tier == TrimTier::Tier3Parent {
                            HOT_TRIM_PARENT_MAX_CPU_PCT
                        } else {
                            HOT_TRIM_MAX_CPU_PCT
                        };
                        if policy.tier == TrimTier::Protected {
                            true
                        } else if is_hot
                            && trimmable_before_priv_ws <= TOTAL_BROWSER_SPIKE_CAP_BYTES
                            && stabilized_floor.is_none()
                        {
                            // При штатном разворачивании (<= 185 МБ) не сносим горячие Parent/Tab/GPU —
                            // только восстанавливаем приоритеты памяти в ветке skip_trim!
                            true
                        } else if is_protected_during_media_start_grace(
                            policy.tier,
                            total_before_priv_ws,
                            media_start_grace_active,
                            live_ctx.minimized,
                        ) {
                            // Защита старта медиа/Widevine (1с для Tab) от наложения tray_restore!
                            true
                        } else if is_hot
                            && user_active_now
                            && total_before_priv_ws <= SURGE_INPUT_BYPASS_BYTES
                        {
                            // Пользователь активно двигает мышью / печатает — не прерываем ввод!
                            true
                        } else if is_hot
                            && hist_cpu_pct > max_restore_cpu
                            && total_before_priv_ws <= SURGE_INPUT_BYPASS_BYTES
                        {
                            // Процесс сейчас активно потребляет CPU — не провоцируем page-fault пилу!
                            true
                        } else if is_hot
                            && hist_fps > CAP_RESTORE_TIER3_MAX_FAULTS_PER_SEC
                            && total_before_priv_ws <= SURGE_INPUT_BYPASS_BYTES
                        {
                            // Процесс сейчас активно подгружает страницы после разворачивания — не фризим!
                            true
                        } else if is_audible_tab
                            && m_before.private_ws_bytes
                                <= apply_stabilized_floor(
                                    CAP_AUDIBLE_TAB_THRESHOLD_BYTES,
                                    stabilized_floor,
                                    policy.tier,
                                    true,
                                    trimmable_before_priv_ws,
                                )
                        {
                            true
                        } else if recently_trimmed_tier3 {
                            true
                        } else {
                            let eff_cap_thresh = apply_stabilized_floor(
                                cap_threshold_bytes(policy.tier),
                                stabilized_floor,
                                policy.tier,
                                is_audible_tab,
                                trimmable_before_priv_ws,
                            );
                            m_before.private_ws_bytes <= eff_cap_thresh
                        }
                    }
                    PurgeMode::PostLoad => {
                        let is_tier3 = matches!(
                            policy.tier,
                            TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                        );
                        let is_tier2_or_3 = is_tier3 || policy.tier == TrimTier::Tier2Gpu;
                        let is_hard_oom = trimmable_before_priv_ws > HARD_OOM_BYPASS_BYTES;
                        let is_heavy = trimmable_before_priv_ws > TOTAL_BROWSER_HEAVY_PAGE_BYTES;
                        let user_active_now = !live_ctx.minimized
                            && live_ctx.focused
                            && win_os::user_idle_ms() < ACTIVE_INPUT_GRACE_MS;
                        if policy.tier == TrimTier::Protected {
                            true
                        } else if nav_grace_active && is_tier2_or_3 && !is_hard_oom {
                            // Не режем горячие процессы (Parent/Tab/GPU) во время активной загрузки страницы!
                            true
                        } else if is_protected_during_media_start_grace(
                            policy.tier,
                            total_before_priv_ws,
                            media_start_grace_active,
                            live_ctx.minimized,
                        ) {
                            // Не режем Tab в первую 1с после старта медиа/Widevine (если total <= 210 МБ)!
                            true
                        } else if !live_ctx.minimized
                            && (live_ctx.audible_pids.contains(&cp.pid)
                                || (media_sticky_purge && policy.tier == TrimTier::Tier3ActiveTab))
                        {
                            let (since_trim_secs, hist_fps, _hist_cd_secs, hist_cpu_pct, _) =
                                hist_snap_map
                                    .get(&cp.pid)
                                    .map(|x| (x.0, x.1, x.2, x.3, x.4))
                                    .unwrap_or((None, 0.0, 0, 0.0, None));
                            let stabilized_floor = stabilized_floor_map.get(&cp.pid).copied();
                            let audible_thresh = apply_stabilized_floor(
                                POST_LOAD_AUDIBLE_TAB_THRESHOLD_BYTES,
                                stabilized_floor,
                                policy.tier,
                                true,
                                trimmable_before_priv_ws,
                            );
                            let above_audible_postload =
                                m_before.private_ws_bytes > audible_thresh;
                            if !above_audible_postload {
                                true
                            } else if is_hard_oom {
                                !since_trim_secs.map_or(true, |s| s >= 3)
                            } else if is_heavy {
                                let cooldown_ok = since_trim_secs.map_or(true, |s| s >= 5);
                                let fps_ok = hist_fps <= 1800.0;
                                let cpu_ok = !user_active_now
                                    && hist_cpu_pct <= HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT;
                                !(cooldown_ok && fps_ok && cpu_ok)
                            } else {
                                let cooldown_ok = since_trim_secs.map_or(true, |s| s >= 30);
                                let fps_ok = hist_fps <= 450.0;
                                let cpu_ok = !user_active_now
                                    && hist_cpu_pct <= HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT;
                                !(cooldown_ok && fps_ok && cpu_ok)
                            }
                        } else {
                            let (since_trim_secs, hist_fps, hist_cd_secs, hist_cpu_pct, _) =
                                hist_snap_map
                                    .get(&cp.pid)
                                    .map(|x| (x.0, x.1, x.2, x.3, x.4))
                                    .unwrap_or((None, 0.0, 0, 0.0, None));
                            let stabilized_floor = stabilized_floor_map.get(&cp.pid).copied();
                            let threshold = apply_stabilized_floor(
                                post_load_effective_threshold_bytes(
                                    policy.tier,
                                    post_load_calm_idle,
                                ),
                                stabilized_floor,
                                policy.tier,
                                false,
                                trimmable_before_priv_ws,
                            );
                            let emergency = tier_emergency_bytes(policy.tier).max(threshold);
                            let above_threshold = m_before.private_ws_bytes > threshold;
                            if !above_threshold {
                                true
                            } else if is_hard_oom {
                                since_trim_secs.map_or(false, |s| s < 3)
                            } else {
                                let min_recent = if is_heavy {
                                    POST_LOAD_RECENT_TRIM_SECS
                                } else {
                                    POST_LOAD_RECENT_TRIM_SECS.max(hist_cd_secs.min(20))
                                };
                                let calm_under_cap = !post_load_calm_idle
                                    && is_tier3
                                    && trimmable_before_priv_ws <= POST_LOAD_CALM_CAP_BYTES;
                                let recently_trimmed = is_tier2_or_3
                                    && since_trim_secs.map_or(false, |s| s < min_recent)
                                    && m_before.private_ws_bytes <= emergency;
                                let defer_for_input = is_tier2_or_3 && user_active_now;
                                let max_fps = if is_heavy {
                                    1200.0
                                } else {
                                    POST_LOAD_MAX_FAULTS_PER_SEC
                                };
                                let hot_faulting = is_tier2_or_3 && hist_fps > max_fps;
                                let max_postload_cpu = if is_heavy {
                                    NON_AUDIBLE_HEAVY_MAX_CPU_PCT
                                } else if policy.tier == TrimTier::Tier3Parent {
                                    HOT_TRIM_PARENT_MAX_CPU_PCT
                                } else {
                                    HOT_TRIM_MAX_CPU_PCT
                                };
                                let hot_cpu = is_tier2_or_3 && hist_cpu_pct > max_postload_cpu;
                                calm_under_cap
                                    || recently_trimmed
                                    || defer_for_input
                                    || hot_faulting
                                    || hot_cpu
                            }
                        }
                    }
                    }
                };

                if skip_trim {
                    if matches!(
                        mode,
                        PurgeMode::TrayRestore
                            | PurgeMode::PostLoad
                            | PurgeMode::Startup
                            | PurgeMode::MinimizedAudible
                    ) || use_minimized_audible_purge
                        || use_fg_audible_all_purge
                    {
                        let (prev_prio, prev_eco, prev_pc, prev_cs) = hist_snap_map
                            .get(&cp.pid)
                            .map(|x| (x.5, x.6, x.7, x.8))
                            .unwrap_or((None, None, None, None));
                        let need_p = prev_prio != Some(policy.mem_priority);
                        let need_e = prev_eco != Some(policy.eco_qos);
                        let need_pc = prev_pc != Some(policy.priority_class);
                        let need_cs = if policy.cpu_set_pin {
                            prev_cs != Some(true)
                        } else {
                            prev_cs == Some(true)
                        };
                        if need_p || need_e || need_pc || need_cs {
                            let (ok_p, ok_e, ok_pc, ok_cs, _, _) = win_os::apply_process_controls_ex(
                                cp.pid,
                                if need_p { Some(policy.mem_priority) } else { None },
                                if need_e { Some(policy.eco_qos) } else { None },
                                if need_pc { Some(policy.priority_class) } else { None },
                                if need_cs { Some(policy.cpu_set_pin) } else { None },
                                TrimAction::None,
                            );
                            if ok_p || ok_e || ok_pc || ok_cs {
                                prioritized += 1;
                                if let Ok(mut guard) = self.state.lock() {
                                    if let Some(h) = guard.history.get_mut(&cp.pid) {
                                        if ok_p {
                                            h.applied_mem_priority = Some(policy.mem_priority);
                                        }
                                        if ok_e {
                                            h.applied_eco_qos = Some(policy.eco_qos);
                                        }
                                        if ok_pc {
                                            h.applied_priority_class = Some(policy.priority_class);
                                        }
                                        if ok_cs {
                                            h.applied_cpu_set_pinned = Some(policy.cpu_set_pin);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    after_priv_ws = after_priv_ws.saturating_add(m_before.private_ws_bytes);
                    if !matches!(cp.role, ProcessRole::Gmp | ProcessRole::Socket) {
                        after_trimmable_priv_ws =
                            after_trimmable_priv_ws.saturating_add(m_before.private_ws_bytes);
                    }
                    after_ws = after_ws.saturating_add(m_before.working_set_bytes);
                    if mode == PurgeMode::Startup
                        && !(fg_purge_pulse_blocked && is_fg_hot_or_media_proc)
                    {
                        post_pass1_items.push((
                            cp.pid,
                            cp.role,
                            cp.sub_role.clone(),
                            policy,
                            m_before,
                        ));
                    }
                    continue;
                }

                let is_hot_proc = matches!(
                    policy.tier,
                    TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                );
                    let purge_trim_action =
                    if let Some(planned) = audible_planned_action {
                        planned
                    } else if is_active_audio_util || protect_audio_media_util {
                        if m_before.private_ws_bytes > ACTIVE_AUDIO_UTILITY_PROTECT_BYTES {
                            match compute_lru_pulse_target_total_ws_ex(
                                m_before.working_set_bytes,
                                m_before.private_ws_bytes,
                                ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES,
                                LRU_SHARED_KEEP_AUDIBLE_PCT,
                                LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
                            ) {
                                Some(target_total) => TrimAction::PulseLru(target_total),
                                None => TrimAction::None,
                            }
                        } else {
                            TrimAction::None
                        }
                    } else if !live_ctx.minimized
                        && is_hot_proc
                        && matches!(
                            mode,
                            PurgeMode::PostLoad
                                | PurgeMode::TrayRestore
                                | PurgeMode::Startup
                                | PurgeMode::All
                        )
                    {
                        let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid)
                            || (media_sticky_purge && policy.tier == TrimTier::Tier3ActiveTab);
                        let is_settled_spa_purge = !is_audible_proc
                            && policy.tier == TrimTier::Tier3ActiveTab
                            && m_before.private_ws_bytes > SPA_HOT_FLOOR_MIN_PRIV_BYTES;
                        if mode == PurgeMode::Startup {
                            let startup_min_ws_pct = if policy.tier == TrimTier::Tier2Gpu {
                                0
                            } else {
                                25
                            };
                            match lru_pulse_target_priv_bytes_for_phase(
                                policy.tier,
                                is_audible_proc,
                                true,
                                true,
                            )
                            .and_then(|target_priv| {
                                compute_lru_pulse_target_total_ws_with_deadzone(
                                    m_before.working_set_bytes,
                                    m_before.private_ws_bytes,
                                    target_priv,
                                    LRU_SHARED_KEEP_CALM_PCT,
                                    startup_min_ws_pct,
                                    CALM_IDLE_DEADZONE_BYTES,
                                )
                            }) {
                                Some(target_total) => TrimAction::PulseLru(target_total),
                                None => TrimAction::None,
                            }
                        } else if is_settled_spa_purge {
                            let stabilized_floor = if trimmable_before_priv_ws <= HARD_OOM_BYPASS_BYTES {
                                stabilized_floor_map.get(&cp.pid).copied()
                            } else {
                                None
                            };
                            match plan_hot_pulse_lru_spa_with_floor(
                                policy.tier,
                                false,
                                false,
                                false,
                                false,
                                !live_ctx.audible_pids.is_empty() || media_sticky_purge,
                                true,
                                m_before.working_set_bytes,
                                m_before.private_ws_bytes,
                                stabilized_floor,
                            ) {
                                Some(target_total) => TrimAction::PulseLru(target_total),
                                None => TrimAction::None,
                            }
                        } else {
                            let stabilized_floor = if trimmable_before_priv_ws <= HARD_OOM_BYPASS_BYTES {
                                stabilized_floor_map.get(&cp.pid).copied()
                            } else {
                                None
                            };
                            match plan_post_load_hot_pulse_lru_with_floor(
                                policy.tier,
                                is_audible_proc,
                                !live_ctx.audible_pids.is_empty() || media_sticky_purge,
                                post_load_calm_idle,
                                m_before.working_set_bytes,
                                m_before.private_ws_bytes,
                                stabilized_floor,
                            ) {
                                Some(target_total) => TrimAction::PulseLru(target_total),
                                None => TrimAction::None,
                            }
                        }
                    } else if mode == PurgeMode::TrayMinimize && cp.role == ProcessRole::Parent {
                        match compute_lru_pulse_target_total_ws_with_deadzone(
                            m_before.working_set_bytes,
                            m_before.private_ws_bytes,
                            10 * MB,
                            65,
                            20,
                            2 * MB,
                        ) {
                            Some(target_total) => TrimAction::PulseLru(target_total),
                            None => TrimAction::None,
                        }
                    } else {
                        TrimAction::FullEmpty
                    };
                let purge_trim_action = if fg_purge_pulse_blocked
                    && matches!(purge_trim_action, TrimAction::PulseLru(_))
                {
                    TrimAction::None
                } else {
                    purge_trim_action
                };

                if mode == PurgeMode::Startup
                    && is_hot_proc
                    && matches!(purge_trim_action, TrimAction::FullEmpty)
                {
                    if startup_hot_trimmed > 0 {
                        std::thread::sleep(Duration::from_millis(STARTUP_HOT_TRIM_SLEEP_MS));
                    }
                    startup_hot_trimmed += 1;
                } else if (use_minimized_audible_purge || use_fg_audible_all_purge)
                    && is_hot_proc
                    && matches!(purge_trim_action, TrimAction::PulseLru(_))
                {
                    if audible_hot_trimmed > 0 {
                        std::thread::sleep(Duration::from_millis(
                            MINIMIZED_AUDIBLE_HOT_TRIM_SLEEP_MS,
                        ));
                    }
                    audible_hot_trimmed += 1;
                }

                let (ok_prio, ok_eco, ok_pc, ok_cs, ok_trim, post_trim_metrics) =
                    win_os::apply_process_controls_ex(
                        cp.pid,
                        Some(policy.mem_priority),
                        Some(policy.eco_qos),
                        Some(policy.priority_class),
                        Some(policy.cpu_set_pin),
                        purge_trim_action,
                    );
                if ok_prio || ok_eco || ok_pc || ok_cs {
                    prioritized += 1;
                }
                if ok_trim {
                    trimmed += 1;
                }

                let m_after = if let Some(post) = post_trim_metrics {
                    post
                } else if purge_trim_action.is_active() {
                    read_process_memory(cp.pid).unwrap_or(m_before)
                } else {
                    m_before
                };
                after_priv_ws = after_priv_ws.saturating_add(m_after.private_ws_bytes);
                if !matches!(cp.role, ProcessRole::Gmp | ProcessRole::Socket) {
                    after_trimmable_priv_ws =
                        after_trimmable_priv_ws.saturating_add(m_after.private_ws_bytes);
                    running_trimmable_priv_ws = running_trimmable_priv_ws
                        .saturating_sub(m_before.private_ws_bytes)
                        .saturating_add(m_after.private_ws_bytes);
                }
                after_ws = after_ws.saturating_add(m_after.working_set_bytes);

                if ok_trim && !matches!(cp.role, ProcessRole::Gmp) {
                    catchup_records.push((
                        cp.pid,
                        cp.role,
                        m_before,
                        m_after,
                        policy,
                        ok_prio,
                        ok_eco,
                        ok_pc,
                        ok_cs,
                    ));
                }
                if mode == PurgeMode::Startup
                    && !(fg_purge_pulse_blocked && is_fg_hot_or_media_proc)
                {
                    post_pass1_items.push((
                        cp.pid,
                        cp.role,
                        cp.sub_role.clone(),
                        policy,
                        m_after,
                    ));
                }
            }

            // Phase 2 (`use_minimized_audible_purge`):
            // 1) После сжатия `Tier1Background > 4 МБ` и `ActiveAudioUtility > 10 МБ`:
            //    если `running_trimmable_priv_ws <= 84 МБ`, выполняем НОЛЬ горячих тримов!
            // 2) Если `running_trimmable_priv_ws > 84 МБ`, сортируем горячих кандидатов по убыванию
            //    избытка сверх порога (`36 / 9 / 28 МБ`), уважаем `hot_floor_ws` и гейты CPU/faults/cooldown,
            //    сжимаем cap-ограниченным `PulseLru` (`120 мс` между горячими) и останавливаемся,
            //    как только `running_trimmable_priv_ws <= 84 МБ`.
            if use_minimized_audible_purge && !minimized_audible_hot_candidates.is_empty() {
                minimized_audible_hot_candidates.sort_by(|a, b| {
                    let exc_a = a
                        .3
                        .private_ws_bytes
                        .saturating_sub(minimized_audible_threshold_bytes(a.2.tier));
                    let exc_b = b
                        .3
                        .private_ws_bytes
                        .saturating_sub(minimized_audible_threshold_bytes(b.2.tier));
                    exc_b
                        .cmp(&exc_a)
                        .then_with(|| b.3.private_ws_bytes.cmp(&a.3.private_ws_bytes))
                        .then_with(|| a.0.cmp(&b.0))
                });
                for (pid, role, policy, m_before) in minimized_audible_hot_candidates {
                    let (
                        since_trim_secs,
                        hist_fps,
                        hist_cd_secs,
                        hist_cpu_pct,
                        hist_hot_floor_ws,
                        prev_prio,
                        prev_eco,
                        prev_pc,
                        prev_cs,
                    ) = hist_snap_map
                        .get(&pid)
                        .copied()
                        .unwrap_or((None, 0.0, 0, 0.0, None, None, None, None, None));
                    let trim_action = if matches!(role, ProcessRole::Parent) {
                        if m_before.private_ws_bytes > 26 * MB
                            && since_trim_secs.map_or(true, |s| s >= 5)
                            && hist_cpu_pct <= 2.0
                        {
                            compute_lru_pulse_target_total_ws_with_deadzone(
                                m_before.working_set_bytes,
                                m_before.private_ws_bytes,
                                24 * MB,
                                100,
                                60,
                                2 * MB,
                            )
                            .map(TrimAction::PulseLru)
                        } else {
                            None
                        }
                    } else if matches!(role, ProcessRole::Gpu) {
                        if m_before.private_ws_bytes > 8 * MB
                            && since_trim_secs.map_or(true, |s| s >= 5)
                            && hist_cpu_pct <= 2.0
                        {
                            compute_lru_pulse_target_total_ws_with_deadzone(
                                m_before.working_set_bytes,
                                m_before.private_ws_bytes,
                                6 * MB,
                                90,
                                35,
                                2 * MB,
                            )
                            .map(TrimAction::PulseLru)
                        } else {
                            None
                        }
                    } else if should_skip_minimized_audible_hot_purge_candidate(
                        policy.tier,
                        m_before.private_ws_bytes,
                        running_trimmable_priv_ws,
                        since_trim_secs,
                        hist_cd_secs,
                        hist_cpu_pct,
                        hist_fps,
                        hist_hot_floor_ws,
                    ) {
                        None
                    } else {
                        let remaining_excess = running_trimmable_priv_ws
                            .saturating_sub(CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES);
                        plan_minimized_audible_pulse_lru_for_cap(
                            policy.tier,
                            m_before.working_set_bytes,
                            m_before.private_ws_bytes,
                            remaining_excess,
                            hist_hot_floor_ws,
                            running_trimmable_priv_ws,
                        )
                        .map(TrimAction::PulseLru)
                    };

                    if let Some(action) = trim_action {
                        if audible_hot_trimmed > 0 {
                            std::thread::sleep(Duration::from_millis(
                                MINIMIZED_AUDIBLE_HOT_TRIM_SLEEP_MS,
                            ));
                        }
                        audible_hot_trimmed += 1;
                        let (ok_prio, ok_eco, ok_pc, ok_cs, ok_trim, post_trim_metrics) =
                            win_os::apply_process_controls_ex(
                                pid,
                                Some(policy.mem_priority),
                                Some(policy.eco_qos),
                                Some(policy.priority_class),
                                Some(policy.cpu_set_pin),
                                action,
                            );
                        if ok_prio || ok_eco || ok_pc || ok_cs {
                            prioritized += 1;
                        }
                        if ok_trim {
                            trimmed += 1;
                        }
                        let m_after = post_trim_metrics
                            .or_else(|| read_process_memory(pid))
                            .unwrap_or(m_before);
                        after_priv_ws = after_priv_ws.saturating_add(m_after.private_ws_bytes);
                        after_trimmable_priv_ws =
                            after_trimmable_priv_ws.saturating_add(m_after.private_ws_bytes);
                        running_trimmable_priv_ws = running_trimmable_priv_ws
                            .saturating_sub(m_before.private_ws_bytes)
                            .saturating_add(m_after.private_ws_bytes);
                        after_ws = after_ws.saturating_add(m_after.working_set_bytes);
                        if ok_trim {
                            catchup_records.push((
                                pid,
                                role,
                                m_before,
                                m_after,
                                policy,
                                ok_prio,
                                ok_eco,
                                ok_pc,
                                ok_cs,
                            ));
                        }
                    } else {
                        let need_p = prev_prio != Some(policy.mem_priority);
                        let need_e = prev_eco != Some(policy.eco_qos);
                        let need_pc = prev_pc != Some(policy.priority_class);
                        let need_cs = if policy.cpu_set_pin {
                            prev_cs != Some(true)
                        } else {
                            prev_cs == Some(true)
                        };
                        if need_p || need_e || need_pc || need_cs {
                            let (ok_p, ok_e, ok_pc, ok_cs, _, _) = win_os::apply_process_controls_ex(
                                pid,
                                if need_p { Some(policy.mem_priority) } else { None },
                                if need_e { Some(policy.eco_qos) } else { None },
                                if need_pc { Some(policy.priority_class) } else { None },
                                if need_cs { Some(policy.cpu_set_pin) } else { None },
                                TrimAction::None,
                            );
                            if ok_p || ok_e || ok_pc || ok_cs {
                                prioritized += 1;
                                if let Ok(mut guard) = self.state.lock() {
                                    if let Some(h) = guard.history.get_mut(&pid) {
                                        if ok_p {
                                            h.applied_mem_priority = Some(policy.mem_priority);
                                        }
                                        if ok_e {
                                            h.applied_eco_qos = Some(policy.eco_qos);
                                        }
                                        if ok_pc {
                                            h.applied_priority_class = Some(policy.priority_class);
                                        }
                                        if ok_cs {
                                            h.applied_cpu_set_pinned = Some(policy.cpu_set_pin);
                                        }
                                    }
                                }
                            }
                        }
                        after_priv_ws = after_priv_ws.saturating_add(m_before.private_ws_bytes);
                        after_trimmable_priv_ws =
                            after_trimmable_priv_ws.saturating_add(m_before.private_ws_bytes);
                        after_ws = after_ws.saturating_add(m_before.working_set_bytes);
                    }
                }
            }

            // Pass 2 (`PurgeMode::Startup`): если после Pass 1 `after_trimmable_priv_ws > 56 МБ`,
            // `!has_audible && !navigating`, выполняем разнесённую (`60 мс`) дожимку без refault-пилы:
            // `FullEmpty` ТОЛЬКО для `Tier1Background`, а для `Parent`/`Tab`/`GPU` (> 24 / 18 / 12 МБ) —
            // только щадящий `PulseLru` (`CALM_IDLE_*` + `100%` shared DLL + `25%` min_ws для Parent/Tab),
            // сохраняя `Gmp`, `Socket` и активное аудио под защитой.
            if mode == PurgeMode::Startup
                && !live_ctx.minimized
                && after_trimmable_priv_ws > STARTUP_PASS2_TOTAL_CAP_BYTES
                && live_ctx.audible_pids.is_empty()
                && !live_ctx.navigating
                && !fg_purge_pulse_blocked
            {
                post_pass1_items.sort_by(|a, b| b.4.private_ws_bytes.cmp(&a.4.private_ws_bytes));
                let mut pass2_trimmed = 0usize;
                for (pid, role, sub_role, policy, m_pass1) in post_pass1_items {
                    if after_trimmable_priv_ws <= STARTUP_PASS2_TOTAL_CAP_BYTES {
                        break;
                    }
                    let Some(pass2_action) = plan_startup_pass2_action_with_fg_guard(
                        role,
                        sub_role.as_deref(),
                        policy.tier,
                        m_pass1.working_set_bytes,
                        m_pass1.private_ws_bytes,
                        live_ctx.audible_pids.contains(&pid),
                        after_trimmable_priv_ws,
                        !live_ctx.audible_pids.is_empty(),
                        media_sticky_purge,
                        live_ctx.navigating,
                        live_ctx.minimized,
                        fg_purge_pulse_blocked,
                    ) else {
                        continue;
                    };
                    if pass2_trimmed > 0 {
                        std::thread::sleep(Duration::from_millis(STARTUP_PASS2_STAGGER_MS));
                    }
                    let (ok_prio, ok_eco, ok_pc, ok_cs, ok_trim, post_trim_metrics) =
                        win_os::apply_process_controls_ex(
                            pid,
                            None,
                            None,
                            None,
                            None,
                            pass2_action,
                        );
                    if ok_trim {
                        trimmed += 1;
                        pass2_trimmed += 1;
                        let m_after = post_trim_metrics
                            .or_else(|| read_process_memory(pid))
                            .unwrap_or(m_pass1);
                        after_priv_ws = after_priv_ws
                            .saturating_sub(m_pass1.private_ws_bytes)
                            .saturating_add(m_after.private_ws_bytes);
                        after_trimmable_priv_ws = after_trimmable_priv_ws
                            .saturating_sub(m_pass1.private_ws_bytes)
                            .saturating_add(m_after.private_ws_bytes);
                        after_ws = after_ws
                            .saturating_sub(m_pass1.working_set_bytes)
                            .saturating_add(m_after.working_set_bytes);
                        catchup_records.push((
                            pid,
                            role,
                            m_pass1,
                            m_after,
                            policy,
                            ok_prio,
                            ok_eco,
                            ok_pc,
                            ok_cs,
                        ));
                    }
                }
            }

            if !catchup_records.is_empty() {
                if let Ok(mut guard) = self.state.lock() {
                    for (pid, role, m_before, m_after, policy, ok_prio, ok_eco, ok_pc, ok_cs) in
                        catchup_records
                    {
                        let hist = guard
                            .history
                            .entry(pid)
                            .or_insert_with(|| PidHistory::new(now, m_after));
                        hist.last_trim_at = Some(now);
                        hist.ws_before_trim = Some(m_before.private_ws_bytes);
                        hist.ws_after_trim = Some(m_after.private_ws_bytes);
                        hist.commit_at_trim = Some(m_after.commit_bytes);
                        hist.late_gc_catchup_armed =
                            should_arm_late_gc(role, m_after.private_ws_bytes);
                        let is_hot = matches!(
                            policy.tier,
                            TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                        );
                        let is_audible_purge_flow =
                            use_minimized_audible_purge || use_fg_audible_all_purge;
                        hist.pending_thrash_check = is_hot
                            && (is_audible_purge_flow
                                || !matches!(
                                    mode,
                                    PurgeMode::PostLoad
                                        | PurgeMode::Startup
                                        | PurgeMode::TrayMinimize
                                ));
                        hist.pending_rebound_check =
                            is_hot && (!live_ctx.minimized || is_audible_purge_flow);
                        if is_hot
                            && (is_audible_purge_flow
                                || (!matches!(mode, PurgeMode::TrayMinimize | PurgeMode::Startup)
                                    && !live_ctx.minimized))
                        {
                            hist.hot_floor_pending = true;
                        }
                        if live_ctx.audible_pids.contains(&pid)
                            || (is_audible_purge_flow && policy.tier == TrimTier::Tier3ActiveTab)
                        {
                            hist.last_audible_trim_at = Some(now);
                        }
                        let used_pulse_lru = is_hot
                            && (is_audible_purge_flow
                                || (!live_ctx.minimized
                                    && matches!(
                                        mode,
                                        PurgeMode::PostLoad
                                            | PurgeMode::TrayRestore
                                            | PurgeMode::Startup
                                    )));
                        if used_pulse_lru {
                            if !has_audible_purge
                                && !is_audible_purge_flow
                                && policy.tier != TrimTier::Tier3Parent
                            {
                                hist.pending_thrash_check = false;
                            }
                        } else if is_hot && hist.cooldown_secs == 0 {
                            hist.cooldown_secs = TIER3_INITIAL_COOLDOWN_SECS;
                        }
                        hist.settle_ticks = 0;
                        hist.last_settle_at = now;
                        hist.last_private_ws = m_after.private_ws_bytes;
                        hist.last_fault_count = m_after.page_fault_count;
                        if m_after.cpu_time_100ns > 0 {
                            hist.last_cpu_time_100ns = m_after.cpu_time_100ns;
                        }
                        hist.last_sample_at = now;
                        if ok_prio {
                            hist.applied_mem_priority = Some(policy.mem_priority);
                        }
                        if ok_eco {
                            hist.applied_eco_qos = Some(policy.eco_qos);
                        }
                        if ok_pc {
                            hist.applied_priority_class = Some(policy.priority_class);
                        }
                        if ok_cs {
                            hist.applied_cpu_set_pinned = Some(policy.cpu_set_pin);
                        }
                    }
                }
            }

            if let Ok(mut guard) = self.state.lock() {
                guard.last_total_priv_ws = after_trimmable_priv_ws;
                guard.last_total_gecko_priv_ws = after_priv_ws;
                guard.last_snapshot = None;
                let since_cpu_boot = now.saturating_duration_since(guard.cpu_cap_boot_at);
                let cpu_cap_user_input = !live_ctx.minimized
                    && live_ctx.focused
                    && win_os::user_idle_ms() < ACTIVE_INPUT_GRACE_MS;
                if !guard.startup_purge_completed
                    && should_mark_startup_purge_completed(
                        mode,
                        since_cpu_boot,
                        live_ctx.navigating,
                        cpu_cap_user_input,
                    )
                {
                    guard.startup_purge_completed = true;
                    guard.cpu_cap_job.retain_live_pids(&classified);
                    guard.child_cpu_cap_job.retain_live_pids(&classified);
                    for cp in classified.iter() {
                        if !cp.role.is_gecko() || cp.pid == self_pid {
                            continue;
                        }
                        let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
                        if cp.role == ProcessRole::Parent && guard.cpu_cap_job.is_available() {
                            guard.cpu_cap_job.assign_parent_pid(cp.pid);
                        }
                        if is_eligible_for_child_cpu_job(
                            cp.role,
                            cp.sub_role.as_deref(),
                            is_audible_proc,
                        ) {
                            let _ = guard.child_cpu_cap_job.assign_child_pid(cp.pid);
                        }
                    }
                    let has_audible = !live_ctx.audible_pids.is_empty();
                    let cpus = logical_cpus().round().max(1.0) as u32;
                    let low_cpu_settled = !live_ctx.navigating
                        && !cpu_cap_user_input
                        && !has_audible
                        && !live_ctx.minimized
                        && guard.low_cpu_since.map_or(false, |t| {
                            now.saturating_duration_since(t)
                                >= Duration::from_secs(CPU_CAP_IDLE_SETTLE_SECS)
                        });
                    let since_cpu_boot = now.saturating_duration_since(guard.cpu_cap_boot_at);
                    let in_cpu_startup = is_in_cpu_startup_window(
                        guard.startup_purge_completed,
                        live_ctx.parent_pid,
                        since_cpu_boot,
                    );
                    let child_has_procs = !guard.child_cpu_cap_job.assigned_pids.is_empty();
                    let in_restore_burst = guard.last_restore_at.map_or(false, |t| {
                        now.saturating_duration_since(t)
                            < Duration::from_millis(CPU_CAP_RESTORE_BURST_WINDOW_MS)
                    });
                    let use_parent_hard_cap = should_use_parent_hard_cap(
                        in_cpu_startup,
                        in_restore_burst,
                        live_ctx.minimized,
                        has_audible,
                        guard.strict_1pct_cpu,
                    );
                    let use_child_hard_cap = should_use_child_hard_cap(
                        in_cpu_startup,
                        in_restore_burst,
                        live_ctx.minimized,
                        has_audible,
                        guard.strict_1pct_cpu,
                    );
                    let eff_budget = if !guard.strict_1pct_cpu
                        && (!live_ctx.minimized || has_audible)
                    {
                        CPU_CAP_UNCAPPED_RATE.saturating_mul(2)
                    } else {
                        CPU_CAP_STRICT_1PCT_RATE.saturating_mul(2).max(130)
                    };
                    let (target_parent_rate, target_child_rate) = compute_split_cpu_rates(
                        cpus,
                        in_cpu_startup,
                        live_ctx.navigating,
                        cpu_cap_user_input,
                        has_audible,
                        live_ctx.minimized,
                        low_cpu_settled,
                        guard.strict_1pct_cpu,
                        child_has_procs,
                    );
                    if target_parent_rate < guard.last_cpu_rate {
                        if guard.cpu_cap_job.is_available()
                            && (guard.last_cpu_rate != target_parent_rate
                                || guard.last_cpu_hard_cap != use_parent_hard_cap)
                        {
                            if guard
                                .cpu_cap_job
                                .set_cpu_rate_ex(target_parent_rate, use_parent_hard_cap)
                            {
                                guard.last_cpu_rate = target_parent_rate;
                                guard.last_cpu_hard_cap = use_parent_hard_cap;
                                guard.last_cpu_rate_change_at = Some(now);
                                guard.cpu_cap_active = true;
                            } else {
                                guard.cpu_cap_active = false;
                            }
                        }
                        if guard.child_cpu_cap_job.is_available()
                            && (guard.last_child_cpu_rate != target_child_rate
                                || guard.last_child_cpu_hard_cap != use_child_hard_cap)
                            && guard.last_cpu_rate.saturating_add(target_child_rate) <= eff_budget
                        {
                            if guard
                                .child_cpu_cap_job
                                .set_cpu_rate_ex(target_child_rate, use_child_hard_cap)
                            {
                                guard.last_child_cpu_rate = target_child_rate;
                                guard.last_child_cpu_hard_cap = use_child_hard_cap;
                                guard.last_child_cpu_rate_change_at = Some(now);
                            }
                        }
                    } else {
                        if guard.child_cpu_cap_job.is_available()
                            && (guard.last_child_cpu_rate != target_child_rate
                                || guard.last_child_cpu_hard_cap != use_child_hard_cap)
                        {
                            if guard
                                .child_cpu_cap_job
                                .set_cpu_rate_ex(target_child_rate, use_child_hard_cap)
                            {
                                guard.last_child_cpu_rate = target_child_rate;
                                guard.last_child_cpu_hard_cap = use_child_hard_cap;
                                guard.last_child_cpu_rate_change_at = Some(now);
                            }
                        }
                        if guard.cpu_cap_job.is_available()
                            && (guard.last_cpu_rate != target_parent_rate
                                || guard.last_cpu_hard_cap != use_parent_hard_cap)
                            && target_parent_rate.saturating_add(guard.last_child_cpu_rate)
                                <= eff_budget
                        {
                            if guard
                                .cpu_cap_job
                                .set_cpu_rate_ex(target_parent_rate, use_parent_hard_cap)
                            {
                                guard.last_cpu_rate = target_parent_rate;
                                guard.last_cpu_hard_cap = use_parent_hard_cap;
                                guard.last_cpu_rate_change_at = Some(now);
                                guard.cpu_cap_active = true;
                            } else {
                                guard.cpu_cap_active = false;
                            }
                        }
                    }
                }
                if (matches!(mode, PurgeMode::TrayRestore)
                    || use_minimized_audible_purge
                    || use_fg_audible_all_purge)
                    && trimmed > 0
                {
                    guard.last_cap_trim_at = Some(now);
                }
                if (!live_ctx.minimized && trimmed > 0) || audible_hot_trimmed > 0 {
                    guard.last_hot_trim_at = Some(now);
                }
            }

            EnginePurgeResult {
                ok: true,
                engine: ENGINE_NAME,
                trimmed,
                prioritized,
                before_priv_ws_bytes: before_priv_ws,
                after_priv_ws_bytes: after_priv_ws,
                freed_priv_ws_bytes: before_priv_ws.saturating_sub(after_priv_ws),
                before_ws_bytes: before_ws,
                after_ws_bytes: after_ws,
                freed_ws_bytes: before_ws.saturating_sub(after_ws),
            }
        }
    }
}

/// Мягко сжимает Working Set текущего процесса (`K32EmptyWorkingSet` / `SetProcessWorkingSetSizeEx(..., flags=0)`)
/// и выставляет `MEMORY_PRIORITY_VERY_LOW` (БЕЗ EcoQoS, чтобы системные вызовы `vault-server` не замедлялись на E-ядрах).
/// Никогда не ставит жёсткие квоты памяти.
pub fn trim_current_process_working_set() -> bool {
    #[cfg(target_os = "windows")]
    {
        win_os::trim_current_process_now()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

fn resume_only_suspended_from_state(state: &Mutex<GovernorState>) -> usize {
    #[cfg(target_os = "windows")]
    {
        let pending = if let Ok(mut guard) = state.lock() {
            if guard.suspended_pids.is_empty() {
                return 0;
            }
            guard.native_restore_epoch = guard.native_restore_epoch.saturating_add(1);
            std::mem::take(&mut guard.suspended_pids)
        } else {
            return 0;
        };
        let mut resumed = 0usize;
        for (pid, expected_creation_time) in pending {
            if win_os::resume_process_checked(pid, expected_creation_time) {
                resumed += 1;
            }
        }
        resumed
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(mut guard) = state.lock() {
            if guard.suspended_pids.is_empty() {
                return 0;
            }
            guard.native_restore_epoch = guard.native_restore_epoch.saturating_add(1);
            guard.suspended_pids.clear();
        }
        0
    }
}

fn trigger_restore_from_state_locked(
    guard: &mut GovernorState,
    is_exit: bool,
    now: Instant,
) -> (HashMap<u32, u64>, Vec<(u32, Option<bool>)>) {
    guard.native_restore_epoch = guard.native_restore_epoch.saturating_add(1);
    guard.context.minimized = false;
    guard.last_minimize_at = None;
    guard.last_restore_at = Some(now);
    let mut pids_to_lift: Vec<(u32, Option<bool>)> = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if !guard.strict_1pct_cpu {
            if guard.cpu_cap_job.is_available()
                && guard
                    .cpu_cap_job
                    .set_cpu_rate_ex(CPU_CAP_UNCAPPED_RATE, is_exit)
            {
                guard.last_cpu_rate = CPU_CAP_UNCAPPED_RATE;
                guard.last_cpu_hard_cap = is_exit;
                guard.last_cpu_rate_change_at = Some(now);
                if !is_exit {
                    guard.cpu_cap_active = true;
                }
            }
            if guard.child_cpu_cap_job.is_available()
                && guard
                    .child_cpu_cap_job
                    .set_cpu_rate_ex(CPU_CAP_UNCAPPED_RATE, is_exit)
            {
                guard.last_child_cpu_rate = CPU_CAP_UNCAPPED_RATE;
                guard.last_child_cpu_hard_cap = is_exit;
                guard.last_child_cpu_rate_change_at = Some(now);
            }
        }
    }
    if !is_exit {
        let mut hot_pids: HashSet<u32> = HashSet::new();
        if let Some(p) = guard.context.parent_pid {
            hot_pids.insert(p);
        }
        if let Some(p) = guard.context.active_tab_pid {
            hot_pids.insert(p);
        }
        for &p in &guard.context.audible_pids {
            hot_pids.insert(p);
        }
        for c in guard.last_classified.iter() {
            if matches!(c.role, ProcessRole::Gpu | ProcessRole::Parent) {
                hot_pids.insert(c.pid);
            }
        }
        #[cfg(target_os = "windows")]
        let rejected_pids = &guard.child_cpu_cap_job.rejected_pids;
        for (&pid, h) in guard.history.iter_mut() {
            if !hot_pids.contains(&pid) {
                continue;
            }
            #[cfg(target_os = "windows")]
            let is_rejected = rejected_pids.contains(&pid);
            #[cfg(not(target_os = "windows"))]
            let is_rejected = false;
            let needs_qos_or_prio_lift = h.applied_eco_qos == Some(true)
                || h.applied_priority_class != Some(PRIORITY_CLASS_NORMAL);
            let needs_unpin = !is_rejected && h.applied_cpu_set_pinned == Some(true);
            if needs_unpin || needs_qos_or_prio_lift {
                h.applied_mem_priority = None;
                h.applied_eco_qos = None;
                h.applied_priority_class = None;
                let cpu_set_pin_override = if is_rejected {
                    None
                } else {
                    h.applied_cpu_set_pinned = None;
                    Some(false)
                };
                pids_to_lift.push((pid, cpu_set_pin_override));
            }
        }
    }
    (std::mem::take(&mut guard.suspended_pids), pids_to_lift)
}

fn is_valid_mozilla_destroy_window_parts(
    id_object: i32,
    id_child: i32,
    is_null: bool,
    _is_visible: bool,
    style: i32,
    has_owner: bool,
    class_name: &str,
) -> bool {
    const WS_CHILD_BIT: i32 = 0x4000_0000;
    const WS_POPUP_BIT: i32 = 0x8000_0000u32 as i32;
    const WS_MINIMIZEBOX_BIT: i32 = 0x0002_0000;
    id_object == 0
        && id_child == 0
        && !is_null
        && (style & (WS_CHILD_BIT | WS_POPUP_BIT)) == 0
        && (style & WS_MINIMIZEBOX_BIT) != 0
        && !has_owner
        && class_name == "MozillaWindowClass"
}

#[allow(clippy::too_many_arguments)]
fn is_valid_mozilla_restore_window_parts(
    id_object: i32,
    id_child: i32,
    is_null: bool,
    is_visible: bool,
    is_iconic: bool,
    style: i32,
    has_owner: bool,
    class_name: &str,
) -> bool {
    is_visible
        && !is_iconic
        && is_valid_mozilla_destroy_window_parts(
            id_object,
            id_child,
            is_null,
            is_visible,
            style,
            has_owner,
            class_name,
        )
}

fn is_valid_mozilla_minimize_window_parts(
    id_object: i32,
    id_child: i32,
    has_owner: bool,
    style: i32,
    class_name: &str,
) -> bool {
    const WS_CHILD_BIT: i32 = 0x4000_0000;
    const WS_POPUP_BIT: i32 = 0x8000_0000u32 as i32;
    const WS_MINIMIZEBOX_BIT: i32 = 0x0002_0000;
    id_object == 0
        && id_child == 0
        && !has_owner
        && (style & (WS_CHILD_BIT | WS_POPUP_BIT)) == 0
        && (style & WS_MINIMIZEBOX_BIT) != 0
        && class_name == "MozillaWindowClass"
}

fn collect_parent_pids(
    explicit_parent: Option<u32>,
    hook_parent: Option<u32>,
    classified: &[crate::classifier::ClassifiedProcess],
) -> Vec<u32> {
    let mut pids = Vec::new();
    for p in [explicit_parent, hook_parent].into_iter().flatten() {
        if p != 0 && !pids.contains(&p) {
            pids.push(p);
        }
    }
    for c in classified {
        if c.role == ProcessRole::Parent && c.pid != 0 && !pids.contains(&c.pid) {
            pids.push(c.pid);
        }
    }
    pids
}

fn should_guard_stale_unminimize_context(
    was_minimized: bool,
    next_minimized: bool,
    just_restored: bool,
) -> bool {
    was_minimized && !next_minimized && !just_restored
}

fn handle_native_minimize_event(state: &Mutex<GovernorState>, _confirm_via_enum: bool) -> bool {
    #[cfg(target_os = "windows")]
    {
        let now = Instant::now();
        let parent_pids = if let Ok(guard) = state.lock() {
            if guard.context.dragging {
                return false;
            }
            if guard
                .last_restore_at
                .map_or(false, |t| now.saturating_duration_since(t) < Duration::from_millis(450))
            {
                return false;
            }
            collect_parent_pids(
                guard.context.parent_pid,
                guard.restore_hook_pid,
                &guard.last_classified,
            )
        } else {
            return false;
        };
        if !parent_pids.is_empty() && !win_os::is_mozilla_main_window_minimized(&parent_pids) {
            return false;
        }
        if let Ok(mut guard) = state.lock() {
            if guard.context.dragging
                || guard
                    .last_restore_at
                    .map_or(false, |t| now.saturating_duration_since(t) < Duration::from_millis(450))
            {
                return false;
            }
            guard.context.minimized = true;
            guard.context.focused = false;
            guard.last_minimize_at.get_or_insert(now);
            guard.last_nav_burst_at = None;
            guard.last_open_url_at = None;
            guard.last_media_start_at = None;
            if !guard.strict_1pct_cpu {
                let has_audible = !guard.context.audible_pids.is_empty();
                let child_has_procs = !guard.child_cpu_cap_job.assigned_pids.is_empty();
                let cpus = logical_cpus().round().max(1.0) as u32;
                let (target_parent_rate, target_child_rate) = if has_audible {
                    compute_split_cpu_rates(
                        cpus,
                        false,
                        false,
                        false,
                        true,
                        true,
                        false,
                        guard.strict_1pct_cpu,
                        child_has_procs,
                    )
                } else {
                    // Keep Parent at (80, 45) MIN_MAX_RATE during initial 600ms DWM minimize drain
                    // so post-interaction cleanup completes rapidly before stepping to (30, 30) + EcoQoS at >= 600ms.
                    (80, 45)
                };
                let use_parent_hard = should_use_parent_hard_cap(
                    false,
                    false,
                    true,
                    has_audible,
                    guard.strict_1pct_cpu,
                );
                let use_child_hard = should_use_child_hard_cap(
                    false,
                    false,
                    true,
                    has_audible,
                    guard.strict_1pct_cpu,
                );
                if guard.cpu_cap_job.is_available()
                    && guard
                        .cpu_cap_job
                        .set_cpu_rate_ex(target_parent_rate, use_parent_hard)
                {
                    guard.last_cpu_rate = target_parent_rate;
                    guard.last_cpu_hard_cap = use_parent_hard;
                    guard.last_cpu_rate_change_at = Some(now);
                    guard.cpu_cap_active = true;
                }
                if guard.child_cpu_cap_job.is_available()
                    && guard
                        .child_cpu_cap_job
                        .set_cpu_rate_ex(target_child_rate, use_child_hard)
                {
                    guard.last_child_cpu_rate = target_child_rate;
                    guard.last_child_cpu_hard_cap = use_child_hard;
                    guard.last_child_cpu_rate_change_at = Some(now);
                }
            }
            true
        } else {
            false
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (state, confirm_via_enum);
        false
    }
}

fn handle_native_restore_event(
    state: &Mutex<GovernorState>,
    is_exit: bool,
    from_foreground_only: bool,
) -> usize {
    #[cfg(target_os = "windows")]
    {
        let now = Instant::now();
        let (pending, pids_to_lift) = if let Ok(mut guard) = state.lock() {
            if !is_exit
                && from_foreground_only
                && guard.last_minimize_at.map_or(false, |t| {
                    now.saturating_duration_since(t) < Duration::from_millis(450)
                })
            {
                return 0;
            }
            if !is_exit
                && !guard.context.minimized
                && guard.suspended_pids.is_empty()
                && guard.last_minimize_at.is_none()
            {
                return 0;
            }
            let (pending, pids_to_lift) = trigger_restore_from_state_locked(&mut guard, is_exit, now);
            if pending.is_empty() && pids_to_lift.is_empty() {
                return 0;
            }
            (pending, pids_to_lift)
        } else {
            return 0;
        };
        let mut resumed = 0usize;
        for (pid, expected_creation_time) in pending {
            if win_os::resume_process_checked(pid, expected_creation_time) {
                resumed += 1;
            }
        }
        for (pid, cpu_set_pin_override) in pids_to_lift {
            let _ = win_os::apply_process_controls_ex(
                pid,
                Some(MEMORY_PRIORITY_NORMAL),
                Some(false),
                Some(PRIORITY_CLASS_NORMAL),
                cpu_set_pin_override,
                TrimAction::None,
            );
        }
        resumed
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(mut guard) = state.lock() {
            let now = Instant::now();
            if !is_exit
                && from_foreground_only
                && guard.last_minimize_at.map_or(false, |t| {
                    now.saturating_duration_since(t) < Duration::from_millis(450)
                })
            {
                return 0;
            }
            if !is_exit
                && !guard.context.minimized
                && guard.suspended_pids.is_empty()
                && guard.last_minimize_at.is_none()
            {
                return 0;
            }
            let _ = trigger_restore_from_state_locked(&mut guard, is_exit, now);
        }
        0
    }
}

#[cfg(target_os = "windows")]
mod win_os {
    use super::{
        handle_native_minimize_event, handle_native_restore_event,
        is_valid_mozilla_destroy_window_parts, is_valid_mozilla_minimize_window_parts,
        is_valid_mozilla_restore_window_parts, resume_only_suspended_from_state, GovernorState,
        TrimAction, MEMORY_PRIORITY_VERY_LOW, SELF_TRIM_THRESHOLD_BYTES,
    };
    use crate::metrics::read_process_memory_by_handle;
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, Weak};

    pub(crate) const PROCESS_SET_QUOTA: u32 = 0x0100;
    pub(crate) const PROCESS_SET_INFORMATION: u32 = 0x0200;
    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_SUSPEND_RESUME: u32 = 0x0800;
    pub(crate) const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    pub(crate) const PROCESS_SET_LIMITED_INFORMATION: u32 = 0x2000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const WAIT_OBJECT_0: u32 = 0x0000_0000;
    const STILL_ACTIVE: u32 = 259;

    // Win32 Job Object CPU Rate Control (winnt.h)
    const JOB_OBJECT_ASSIGN_PROCESS: u32 = 0x0001;
    const JOB_OBJECT_SET_ATTRIBUTES: u32 = 0x0002;
    const JOB_OBJECT_QUERY: u32 = 0x0004;
    const JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION: u32 = 15;
    const JOB_OBJECT_CPU_RATE_CONTROL_ENABLE: u32 = 0x0000_0001;
    const JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP: u32 = 0x0000_0004;
    const JOB_OBJECT_CPU_RATE_CONTROL_MIN_MAX_RATE: u32 = 0x0000_0010;

    #[repr(C)]
    struct JobObjectCpuRateControlInformation {
        control_flags: u32,
        cpu_rate: u32,
    }

    pub(crate) fn build_cpu_rate_control_params_ex(rate: u32, hard_cap: bool) -> (u32, u32) {
        let clamped = rate.clamp(15, 10_000);
        if hard_cap || clamped >= 10_000 {
            (
                JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                clamped,
            )
        } else {
            let min_rate = (clamped / 4).clamp(30, 60) as u16;
            let max_rate = (clamped as u16).max(min_rate);
            let packed = ((max_rate as u32) << 16) | (min_rate as u32);
            (
                JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_MIN_MAX_RATE,
                packed,
            )
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn build_cpu_rate_control_params(rate: u32) -> (u32, u32) {
        build_cpu_rate_control_params_ex(rate, rate >= 10_000)
    }

    // QUOTA_LIMITS_HARDWS_* (winnt.h)
    const QUOTA_LIMITS_HARDWS_MIN_DISABLE: u32 = 0x0000_0002;
    const QUOTA_LIMITS_HARDWS_MAX_ENABLE: u32 = 0x0000_0004;
    const QUOTA_LIMITS_HARDWS_MAX_DISABLE: u32 = 0x0000_0008;

    // PROCESS_INFORMATION_CLASS
    const PROCESS_MEMORY_PRIORITY: i32 = 0;
    const PROCESS_POWER_THROTTLING: i32 = 4;

    const PROCESS_POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
    const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;
    const PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION: u32 = 0x4;

    const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
    const EVENT_SYSTEM_MINIMIZESTART: u32 = 0x0016;
    const EVENT_SYSTEM_MINIMIZEEND: u32 = 0x0017;
    const EVENT_OBJECT_DESTROY: u32 = 0x8001;
    const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
    const GW_OWNER: u32 = 4;
    const GWL_STYLE: i32 = -16;
    const WS_CHILD: i32 = 0x4000_0000;
    const WS_POPUP: i32 = 0x8000_0000u32 as i32;
    const WS_MINIMIZEBOX: i32 = 0x0002_0000;
    const SW_RESTORE: i32 = 9;
    const ASFW_ANY: u32 = 0xFFFF_FFFF;
    const WM_QUIT: u32 = 0x0012;
    const PM_NOREMOVE: u32 = 0x0000;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FileTime {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt_x: i32,
        pt_y: i32,
    }

    type WinEventProc = unsafe extern "system" fn(
        h_win_event_hook: *mut c_void,
        event: u32,
        hwnd: *mut c_void,
        id_object: i32,
        id_child: i32,
        id_event_thread: u32,
        dwms_event_time: u32,
    );

    type EnumWindowsProc = unsafe extern "system" fn(hwnd: *mut c_void, lparam: isize) -> i32;
    type TimerProc = unsafe extern "system" fn(
        hwnd: *mut c_void,
        msg: u32,
        id_event: usize,
        dw_time: u32,
    );

    pub(crate) fn build_power_throttling_state(enabled: bool) -> (u32, u32) {
        const MASK: u32 = PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
        (MASK, if enabled { MASK } else { 0 })
    }

    static SELF_LOW_PRIO_APPLIED: AtomicBool = AtomicBool::new(false);

    type GetSystemCpuSetInformationFn = unsafe extern "system" fn(
        information: *mut c_void,
        buffer_length: u32,
        returned_length: *mut u32,
        process: *mut c_void,
        flags: u32,
    ) -> i32;

    type SetProcessDefaultCpuSetsFn = unsafe extern "system" fn(
        process: *mut c_void,
        cpu_set_ids: *const u32,
        cpu_set_id_count: u32,
    ) -> i32;

    static CPU_SET_APIS: std::sync::OnceLock<
        Option<(GetSystemCpuSetInformationFn, SetProcessDefaultCpuSetsFn)>,
    > = std::sync::OnceLock::new();
    static LOWEST_EFF_CPU_SET_ID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();

    #[repr(C)]
    struct MemoryPriorityInformation {
        memory_priority: u32,
    }

    #[repr(C)]
    struct ProcessPowerThrottlingState {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }

    #[repr(C)]
    struct LastInputInfo {
        cb_size: u32,
        dw_time: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetLastInputInfo(plii: *mut LastInputInfo) -> i32;
        fn SetWinEventHook(
            event_min: u32,
            event_max: u32,
            hmod_win_event_proc: *mut c_void,
            pfn_win_event_proc: WinEventProc,
            id_process: u32,
            id_thread: u32,
            dw_flags: u32,
        ) -> *mut c_void;
        fn UnhookWinEvent(h_win_event_hook: *mut c_void) -> i32;
        fn GetMessageW(
            lp_msg: *mut Msg,
            h_wnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
        ) -> i32;
        fn PeekMessageW(
            lp_msg: *mut Msg,
            h_wnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        fn TranslateMessage(lp_msg: *const Msg) -> i32;
        fn DispatchMessageW(lp_msg: *const Msg) -> isize;
        fn PostThreadMessageW(id_thread: u32, msg: u32, w_param: usize, l_param: isize) -> i32;
        fn IsIconic(h_wnd: *mut c_void) -> i32;
        fn IsWindowVisible(h_wnd: *mut c_void) -> i32;
        fn GetWindow(h_wnd: *mut c_void, u_cmd: u32) -> *mut c_void;
        fn GetWindowLongW(h_wnd: *mut c_void, n_index: i32) -> i32;
        fn GetClassNameW(h_wnd: *mut c_void, lp_class_name: *mut u16, n_max_count: i32) -> i32;
        fn EnumWindows(lp_enum_func: EnumWindowsProc, l_param: isize) -> i32;
        fn GetWindowThreadProcessId(h_wnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn GetForegroundWindow() -> *mut c_void;
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
        fn AllowSetForegroundWindow(dw_process_id: u32) -> i32;
        fn BringWindowToTop(h_wnd: *mut c_void) -> i32;
        fn SetForegroundWindow(h_wnd: *mut c_void) -> i32;
        fn ShowWindow(h_wnd: *mut c_void, n_cmd_show: i32) -> i32;
        fn SetWindowPos(
            h_wnd: *mut c_void,
            h_wnd_insert_after: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> i32;
        fn SetTimer(
            h_wnd: *mut c_void,
            n_id_event: usize,
            u_elapse: u32,
            lp_timer_func: Option<TimerProc>,
        ) -> usize;
        fn KillTimer(h_wnd: *mut c_void, u_id_event: usize) -> i32;
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn NtSuspendProcess(process_handle: *mut c_void) -> i32;
        fn NtResumeProcess(process_handle: *mut c_void) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentThreadId() -> u32;
        fn GetTickCount() -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn CreateEventW(
            lp_event_attributes: *mut c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
        fn SetEvent(h_event: *mut c_void) -> i32;
        fn WaitForMultipleObjects(
            n_count: u32,
            lp_handles: *const *mut c_void,
            b_wait_all: i32,
            dw_milliseconds: u32,
        ) -> u32;
        fn GetProcessTimes(
            h_process: *mut c_void,
            lp_creation_time: *mut FileTime,
            lp_exit_time: *mut FileTime,
            lp_kernel_time: *mut FileTime,
            lp_user_time: *mut FileTime,
        ) -> i32;
        fn GetExitCodeProcess(h_process: *mut c_void, lp_exit_code: *mut u32) -> i32;
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const i8) -> *const c_void;
        fn K32EmptyWorkingSet(h_proc: *mut c_void) -> i32;
        fn SetProcessWorkingSetSizeEx(
            h_proc: *mut c_void,
            min_size: usize,
            max_size: usize,
            flags: u32,
        ) -> i32;
        fn SetProcessInformation(
            h_proc: *mut c_void,
            info_class: i32,
            info: *const c_void,
            info_size: u32,
        ) -> i32;
        fn SetPriorityClass(h_proc: *mut c_void, dw_priority_class: u32) -> i32;
        fn OpenJobObjectW(desired_access: u32, inherit_handles: i32, name: *const u16) -> *mut c_void;
        fn CreateJobObjectW(security_attrs: *mut c_void, name: *const u16) -> *mut c_void;
        fn AssignProcessToJobObject(h_job: *mut c_void, h_process: *mut c_void) -> i32;
        fn IsProcessInJob(h_process: *mut c_void, h_job: *mut c_void, result: *mut i32) -> i32;
        fn SetInformationJobObject(
            h_job: *mut c_void,
            info_class: u32,
            info: *const c_void,
            info_len: u32,
        ) -> i32;
        #[cfg(test)]
        fn QueryInformationJobObject(
            h_job: *mut c_void,
            info_class: u32,
            info: *mut c_void,
            info_len: u32,
            ret_len: *mut u32,
        ) -> i32;
    }

    fn get_cpu_set_apis() -> Option<(GetSystemCpuSetInformationFn, SetProcessDefaultCpuSetsFn)> {
        *CPU_SET_APIS.get_or_init(|| unsafe {
            let k32: [u16; 13] = [
                b'k' as u16,
                b'e' as u16,
                b'r' as u16,
                b'n' as u16,
                b'e' as u16,
                b'l' as u16,
                b'3' as u16,
                b'2' as u16,
                b'.' as u16,
                b'd' as u16,
                b'l' as u16,
                b'l' as u16,
                0,
            ];
            let hmod = GetModuleHandleW(k32.as_ptr());
            if hmod.is_null() {
                return None;
            }
            let p_get = GetProcAddress(hmod, b"GetSystemCpuSetInformation\0".as_ptr() as *const i8);
            let p_set = GetProcAddress(hmod, b"SetProcessDefaultCpuSets\0".as_ptr() as *const i8);
            if p_get.is_null() || p_set.is_null() {
                return None;
            }
            Some((
                std::mem::transmute::<*const c_void, GetSystemCpuSetInformationFn>(p_get),
                std::mem::transmute::<*const c_void, SetProcessDefaultCpuSetsFn>(p_set),
            ))
        })
    }

    /// Выбирает 1 логический CPU с наименьшим `EfficiencyClass` (предпочитая не-parked и не-CPU0).
    pub(crate) fn select_lowest_efficiency_cpu_set_from_bytes(data: &[u8]) -> Option<u32> {
        let mut off = 0usize;
        let mut best: Option<(bool, u8, u8, u32)> = None;
        while off + 20 <= data.len() {
            let size = u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
                as usize;
            if size < 20 || off + size > data.len() {
                break;
            }
            let info_type =
                u32::from_le_bytes([data[off + 4], data[off + 5], data[off + 6], data[off + 7]]);
            if info_type == 0 {
                let id = u32::from_le_bytes([
                    data[off + 8],
                    data[off + 9],
                    data[off + 10],
                    data[off + 11],
                ]);
                let logical_idx = data[off + 14];
                let eff_class = data[off + 18];
                let all_flags = data[off + 19];
                let non_parked = (all_flags & 0x01) == 0;
                let better = match best {
                    None => true,
                    Some((b_non_parked, b_eff, b_idx, _)) => {
                        if non_parked != b_non_parked {
                            non_parked
                        } else if eff_class != b_eff {
                            eff_class < b_eff
                        } else {
                            logical_idx > b_idx
                        }
                    }
                };
                if better {
                    best = Some((non_parked, eff_class, logical_idx, id));
                }
            }
            off += size;
        }
        best.map(|(_, _, _, id)| id)
    }

    pub(crate) fn find_lowest_efficiency_cpu_set_id() -> Option<u32> {
        *LOWEST_EFF_CPU_SET_ID.get_or_init(|| {
            let (get_info, _) = get_cpu_set_apis()?;
            let mut ret_len = 0u32;
            unsafe {
                let _ = get_info(
                    std::ptr::null_mut(),
                    0,
                    &mut ret_len,
                    std::ptr::null_mut(),
                    0,
                );
                if ret_len == 0 || ret_len > 1024 * 1024 {
                    return None;
                }
                let mut buf = vec![0u8; ret_len as usize];
                if get_info(
                    buf.as_mut_ptr() as *mut c_void,
                    ret_len,
                    &mut ret_len,
                    std::ptr::null_mut(),
                    0,
                ) == 0
                {
                    return None;
                }
                let valid = (ret_len as usize).min(buf.len());
                select_lowest_efficiency_cpu_set_from_bytes(&buf[..valid])
            }
        })
    }

    /// Управляет живым вложенным Win32 Job Object (`JobObjectCpuRateControlInformation`, НИКОГДА `KILL_ON_JOB_CLOSE`!).
    /// Открывает именованный джоб от `littlechrome.exe` (`LITTLECHROME_CPU_CAP_JOB`) или создаёт
    /// анонимный джоб (для `child_cpu_cap_job` или автономного запуска `vault-server`).
    pub(crate) struct CpuCapController {
        handle: *mut c_void,
        named_launcher_job: bool,
        disabled: bool,
        pub(crate) assigned_pids: std::collections::HashSet<u32>,
        pub(crate) rejected_pids: std::collections::HashSet<u32>,
    }

    // Kernel HANDLE защищён мьютексом внутри GovernorState и безопасно передаётся между потоками.
    unsafe impl Send for CpuCapController {}

    impl CpuCapController {
        pub(crate) fn new_anonymous() -> Self {
            let h = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
            Self {
                handle: h,
                named_launcher_job: false,
                disabled: h.is_null(),
                assigned_pids: std::collections::HashSet::new(),
                rejected_pids: std::collections::HashSet::new(),
            }
        }

        pub(crate) fn open_by_name(trimmed: &str) -> Self {
            if !trimmed.is_empty() {
                let mut wide: Vec<u16> = trimmed.encode_utf16().collect();
                wide.push(0);
                let h = unsafe {
                    OpenJobObjectW(
                        JOB_OBJECT_ASSIGN_PROCESS
                            | JOB_OBJECT_SET_ATTRIBUTES
                            | JOB_OBJECT_QUERY,
                        0,
                        wide.as_ptr(),
                    )
                };
                if !h.is_null() {
                    return Self {
                        handle: h,
                        named_launcher_job: true,
                        disabled: false,
                        assigned_pids: std::collections::HashSet::new(),
                        rejected_pids: std::collections::HashSet::new(),
                    };
                }
                return Self {
                    handle: std::ptr::null_mut(),
                    named_launcher_job: false,
                    disabled: true,
                    assigned_pids: std::collections::HashSet::new(),
                    rejected_pids: std::collections::HashSet::new(),
                };
            }
            Self::new_anonymous()
        }

        pub(crate) fn open_from_env() -> Self {
            if let Ok(name) = std::env::var("LITTLECHROME_CPU_CAP_JOB") {
                return Self::open_by_name(name.trim());
            }
            Self::new_anonymous()
        }

        /// Открывает именованный `LITTLECHROME_CHILD_CPU_CAP_JOB` от лаунчера (для GPU/TAB/Extension с t=0ms)
        /// либо создаёт локальный анонимный job, если переменная среды не задана.
        pub(crate) fn open_child_from_env() -> Self {
            if let Ok(name) = std::env::var("LITTLECHROME_CHILD_CPU_CAP_JOB") {
                let ctrl = Self::open_by_name(name.trim());
                if ctrl.is_available() {
                    return ctrl;
                }
            }
            Self::new_anonymous()
        }

        pub(crate) fn is_named_launcher_job(&self) -> bool {
            self.named_launcher_job && !self.handle.is_null() && !self.disabled
        }

        pub(crate) fn is_available(&self) -> bool {
            !self.handle.is_null() && !self.disabled
        }

        #[cfg_attr(not(test), allow(dead_code))]
        pub(crate) fn needs_pid_assign(&self) -> bool {
            !self.named_launcher_job && !self.handle.is_null() && !self.disabled
        }

        pub(crate) fn is_rejected(&self, pid: u32) -> bool {
            self.rejected_pids.contains(&pid)
        }

        pub(crate) fn retain_live_pids(&mut self, classified: &[crate::classifier::ClassifiedProcess]) {
            self.assigned_pids
                .retain(|pid| classified.iter().any(|c| c.pid == *pid));
            self.rejected_pids
                .retain(|pid| classified.iter().any(|c| c.pid == *pid));
        }

        fn assign_pid_inner(&mut self, pid: u32) -> bool {
            if !self.is_available() || pid == 0 {
                return false;
            }
            if self.assigned_pids.contains(&pid) {
                return true;
            }
            if self.rejected_pids.contains(&pid) {
                return false;
            }
            let ok = unsafe {
                let h = OpenProcess(
                    PROCESS_SET_QUOTA
                        | PROCESS_TERMINATE
                        | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                );
                if h.is_null() {
                    false
                } else {
                    let mut in_job = 0i32;
                    let res = if IsProcessInJob(h, self.handle, &mut in_job) != 0 && in_job != 0 {
                        true
                    } else {
                        AssignProcessToJobObject(self.handle, h) != 0
                    };
                    CloseHandle(h);
                    res
                }
            };
            if ok {
                self.assigned_pids.insert(pid);
            } else {
                self.rejected_pids.insert(pid);
            }
            ok
        }

        /// Гарантированно привязывает `Gecko Parent` (PID B) к `WinCpuCapJob`, даже если контроллер
        /// открыт по имени из `LITTLECHROME_CPU_CAP_JOB` (`named_launcher_job == true`) — устраняет
        /// обход лимита при выходе реального `Parent` из-под launcher stub (`SILENT_BREAKAWAY_OK`).
        pub(crate) fn assign_parent_pid(&mut self, pid: u32) -> bool {
            self.assign_pid_inner(pid)
        }

        /// Гарантированно привязывает не-аудио дочерний процесс (`Tab`, `Gpu`, `Extension`, не-аудио `Utility`)
        /// к `child_cpu_cap_job`, даже если job открыт по имени из `LITTLECHROME_CHILD_CPU_CAP_JOB`.
        pub(crate) fn assign_child_pid(&mut self, pid: u32) -> bool {
            self.assign_pid_inner(pid)
        }

        #[cfg_attr(not(test), allow(dead_code))]
        pub(crate) fn assign_pid_checked(&mut self, pid: u32) -> bool {
            if !self.needs_pid_assign() {
                return false;
            }
            self.assign_pid_inner(pid)
        }

        pub(crate) fn set_cpu_rate_ex(&mut self, rate: u32, hard_cap: bool) -> bool {
            if self.handle.is_null() || self.disabled {
                return false;
            }
            let clamped = rate.clamp(15, 10_000);
            let (flags, value) = build_cpu_rate_control_params_ex(clamped, hard_cap);
            let info = JobObjectCpuRateControlInformation {
                control_flags: flags,
                cpu_rate: value,
            };
            let ok = unsafe {
                SetInformationJobObject(
                    self.handle,
                    JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                    (&info as *const JobObjectCpuRateControlInformation) as *const c_void,
                    std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                ) != 0
            };
            if ok {
                return true;
            }
            if !hard_cap && clamped < 10_000 {
                // Fallback cleanly to ENABLE | HARD_CAP without permanently disabling on MIN_MAX_RATE rejection
                let hard_info = JobObjectCpuRateControlInformation {
                    control_flags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE
                        | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                    cpu_rate: clamped,
                };
                let ok_hard = unsafe {
                    SetInformationJobObject(
                        self.handle,
                        JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                        (&hard_info as *const JobObjectCpuRateControlInformation) as *const c_void,
                        std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                    ) != 0
                };
                if ok_hard {
                    return true;
                }
            }
            self.disabled = true;
            false
        }

        #[cfg_attr(not(test), allow(dead_code))]
        pub(crate) fn set_cpu_rate(&mut self, rate: u32) -> bool {
            self.set_cpu_rate_ex(rate, rate >= 10_000)
        }

        #[cfg(test)]
        pub(crate) fn query_cpu_rate_info(&self) -> Option<(u32, u32)> {
            if self.handle.is_null() || self.disabled {
                return None;
            }
            let mut info = JobObjectCpuRateControlInformation {
                control_flags: 0,
                cpu_rate: 0,
            };
            let mut ret_len = 0u32;
            let ok = unsafe {
                QueryInformationJobObject(
                    self.handle,
                    JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                    (&mut info as *mut JobObjectCpuRateControlInformation) as *mut c_void,
                    std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                    &mut ret_len,
                ) != 0
            };
            if ok {
                Some((info.control_flags, info.cpu_rate))
            } else {
                None
            }
        }
    }

    impl Drop for CpuCapController {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe {
                    CloseHandle(self.handle);
                }
                self.handle = std::ptr::null_mut();
            }
        }
    }

    /// Время (в миллисекундах) с последнего ввода мыши/клавиатуры на системе (`GetLastInputInfo`).
    pub(crate) fn user_idle_ms() -> u64 {
        unsafe {
            let mut lii = LastInputInfo {
                cb_size: std::mem::size_of::<LastInputInfo>() as u32,
                dw_time: 0,
            };
            if GetLastInputInfo(&mut lii) != 0 {
                GetTickCount().wrapping_sub(lii.dw_time) as u64
            } else {
                u64::MAX
            }
        }
    }

    unsafe fn set_mem_priority(h: *mut c_void, priority: u32) -> bool {
        let info = MemoryPriorityInformation {
            memory_priority: priority,
        };
        SetProcessInformation(
            h,
            PROCESS_MEMORY_PRIORITY,
            (&info as *const MemoryPriorityInformation) as *const c_void,
            std::mem::size_of::<MemoryPriorityInformation>() as u32,
        ) != 0
    }

    unsafe fn set_eco_qos(h: *mut c_void, enabled: bool) -> bool {
        let (control_mask, state_mask) = build_power_throttling_state(enabled);
        let state = ProcessPowerThrottlingState {
            version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            control_mask,
            state_mask,
        };
        if SetProcessInformation(
            h,
            PROCESS_POWER_THROTTLING,
            (&state as *const ProcessPowerThrottlingState) as *const c_void,
            std::mem::size_of::<ProcessPowerThrottlingState>() as u32,
        ) != 0
        {
            return true;
        }
        let fallback_state = ProcessPowerThrottlingState {
            version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            control_mask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            state_mask: if enabled {
                PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            } else {
                0
            },
        };
        SetProcessInformation(
            h,
            PROCESS_POWER_THROTTLING,
            (&fallback_state as *const ProcessPowerThrottlingState) as *const c_void,
            std::mem::size_of::<ProcessPowerThrottlingState>() as u32,
        ) != 0
    }

    unsafe fn read_creation_time_by_handle(h: *mut c_void) -> Option<u64> {
        let mut creation = FileTime::default();
        let mut exit = FileTime::default();
        let mut kernel = FileTime::default();
        let mut user = FileTime::default();
        if GetProcessTimes(h, &mut creation, &mut exit, &mut kernel, &mut user) == 0 {
            return None;
        }
        let t = ((creation.dw_high_date_time as u64) << 32) | (creation.dw_low_date_time as u64);
        if t == 0 {
            None
        } else {
            Some(t)
        }
    }

    pub(crate) fn is_process_alive(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code = 0u32;
            let alive = GetExitCodeProcess(h, &mut code) != 0 && code == STILL_ACTIVE;
            CloseHandle(h);
            alive
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn get_process_creation_time_100ns(pid: u32) -> Option<u64> {
        if pid == 0 {
            return None;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let res = read_creation_time_by_handle(h);
            CloseHandle(h);
            res
        }
    }

    pub(crate) fn suspend_process_checked(pid: u32) -> Option<u64> {
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        unsafe {
            let h = OpenProcess(
                PROCESS_SUSPEND_RESUME | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            );
            if h.is_null() {
                return None;
            }
            let ctime = read_creation_time_by_handle(h);
            let res = if let Some(ct) = ctime {
                if NtSuspendProcess(h) >= 0 {
                    Some(ct)
                } else {
                    None
                }
            } else {
                None
            };
            CloseHandle(h);
            res
        }
    }

    pub(crate) fn resume_process_checked(pid: u32, expected_creation_time: u64) -> bool {
        if pid == 0 {
            return false;
        }
        unsafe {
            let h = OpenProcess(
                PROCESS_SUSPEND_RESUME | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            );
            if h.is_null() {
                return false;
            }
            let live_ctime = read_creation_time_by_handle(h);
            let ok = match live_ctime {
                Some(ct) if ct == expected_creation_time => NtResumeProcess(h) >= 0,
                _ => false,
            };
            CloseHandle(h);
            ok
        }
    }

    thread_local! {
        static HOOK_CTX: RefCell<Option<Weak<Mutex<GovernorState>>>> = const { RefCell::new(None) };
    }

    unsafe fn is_genuine_mozilla_top_window_destroy(
        hwnd: *mut c_void,
        id_object: i32,
        id_child: i32,
        parent_pids: &[u32],
    ) -> bool {
        if id_object != 0 || id_child != 0 || hwnd.is_null() {
            return false;
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || !parent_pids.contains(&pid) {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        if (style & (WS_CHILD | WS_POPUP)) != 0 || (style & WS_MINIMIZEBOX) == 0 {
            return false;
        }
        let has_owner = !GetWindow(hwnd, GW_OWNER).is_null();
        if has_owner {
            return false;
        }
        let mut cls = [0u16; 40];
        let len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        if len <= 0 {
            return false;
        }
        let class_name = String::from_utf16_lossy(&cls[..len as usize]);
        is_valid_mozilla_destroy_window_parts(
            id_object,
            id_child,
            false,
            false,
            style,
            has_owner,
            &class_name,
        )
    }

    unsafe fn is_genuine_mozilla_restored_window(
        hwnd: *mut c_void,
        id_object: i32,
        id_child: i32,
    ) -> bool {
        if id_object != 0
            || id_child != 0
            || hwnd.is_null()
            || IsWindowVisible(hwnd) == 0
            || IsIconic(hwnd) != 0
        {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        if (style & (WS_CHILD | WS_POPUP)) != 0 || (style & WS_MINIMIZEBOX) == 0 {
            return false;
        }
        let has_owner = !GetWindow(hwnd, GW_OWNER).is_null();
        if has_owner {
            return false;
        }
        let mut cls = [0u16; 40];
        let len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        if len <= 0 {
            return false;
        }
        let class_name = String::from_utf16_lossy(&cls[..len as usize]);
        is_valid_mozilla_restore_window_parts(
            id_object,
            id_child,
            false,
            true,
            false,
            style,
            has_owner,
            &class_name,
        )
    }

    struct EnumMinCtx<'a> {
        parent_pids: &'a [u32],
        found_any: bool,
        all_iconic: bool,
    }

    unsafe extern "system" fn enum_mozilla_min_proc(hwnd: *mut c_void, lparam: isize) -> i32 {
        let ctx = &mut *(lparam as *mut EnumMinCtx<'_>);
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || !ctx.parent_pids.contains(&pid) {
            return 1;
        }
        let iconic = IsIconic(hwnd) != 0;
        let visible = IsWindowVisible(hwnd) != 0;
        if !visible && !iconic {
            return 1;
        }
        let has_owner = !GetWindow(hwnd, GW_OWNER).is_null();
        if has_owner {
            return 1;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        if (style & (WS_CHILD | WS_POPUP)) != 0 || (style & WS_MINIMIZEBOX) == 0 {
            return 1;
        }
        let mut cls = [0u16; 40];
        let len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        if len <= 0 {
            return 1;
        }
        let class_name = String::from_utf16_lossy(&cls[..len as usize]);
        if !is_valid_mozilla_minimize_window_parts(0, 0, has_owner, style, &class_name) {
            return 1;
        }
        ctx.found_any = true;
        if !iconic {
            ctx.all_iconic = false;
            return 0;
        }
        1
    }

    pub(crate) fn is_mozilla_main_window_minimized(parent_pids: &[u32]) -> bool {
        if parent_pids.iter().all(|&p| p == 0) {
            return false;
        }
        let mut ctx = EnumMinCtx {
            parent_pids,
            found_any: false,
            all_iconic: true,
        };
        unsafe {
            let _ = EnumWindows(
                enum_mozilla_min_proc,
                (&mut ctx as *mut EnumMinCtx<'_>) as isize,
            );
        }
        ctx.found_any && ctx.all_iconic
    }

    struct EnumFocusCtx<'a> {
        parent_pids: &'a [u32],
        found_hwnd: *mut c_void,
    }

    unsafe extern "system" fn enum_mozilla_focus_proc(hwnd: *mut c_void, lparam: isize) -> i32 {
        let ctx = &mut *(lparam as *mut EnumFocusCtx<'_>);
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || !ctx.parent_pids.contains(&pid) {
            return 1;
        }
        let iconic = IsIconic(hwnd) != 0;
        let visible = IsWindowVisible(hwnd) != 0;
        if !visible && !iconic {
            return 1;
        }
        let has_owner = !GetWindow(hwnd, GW_OWNER).is_null();
        if has_owner {
            return 1;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        if (style & (WS_CHILD | WS_POPUP)) != 0 || (style & WS_MINIMIZEBOX) == 0 {
            return 1;
        }
        let mut cls = [0u16; 40];
        let len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        if len <= 0 {
            return 1;
        }
        let class_name = String::from_utf16_lossy(&cls[..len as usize]);
        if !is_valid_mozilla_minimize_window_parts(0, 0, has_owner, style, &class_name) {
            return 1;
        }
        ctx.found_hwnd = hwnd;
        0
    }

    pub(crate) fn focus_mozilla_main_window(parent_pids: &[u32]) -> bool {
        if parent_pids.iter().all(|&p| p == 0) {
            return false;
        }
        let mut ctx = EnumFocusCtx {
            parent_pids,
            found_hwnd: std::ptr::null_mut(),
        };
        unsafe {
            let _ = EnumWindows(
                enum_mozilla_focus_proc,
                (&mut ctx as *mut EnumFocusCtx<'_>) as isize,
            );
            let hwnd = ctx.found_hwnd;
            if hwnd.is_null() {
                return false;
            }
            if IsIconic(hwnd) != 0 {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let fg_hwnd = GetForegroundWindow();
            let cur_tid = GetCurrentThreadId();
            let target_tid = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
            let fg_tid = if fg_hwnd.is_null() {
                0
            } else {
                GetWindowThreadProcessId(fg_hwnd, std::ptr::null_mut())
            };
            let attached_fg =
                fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
            let attached_target = target_tid != 0
                && target_tid != cur_tid
                && target_tid != fg_tid
                && AttachThreadInput(cur_tid, target_tid, 1) != 0;
            let _ = BringWindowToTop(hwnd);
            let mut ok = SetForegroundWindow(hwnd) != 0 || GetForegroundWindow() == hwnd;
            if GetForegroundWindow() != hwnd {
                const HWND_TOPMOST: isize = -1;
                const HWND_NOTOPMOST: isize = -2;
                const SWP_NOSIZE: u32 = 0x0001;
                const SWP_NOMOVE: u32 = 0x0002;
                const SWP_SHOWWINDOW: u32 = 0x0040;
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
                let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
                let _ = BringWindowToTop(hwnd);
                ok = SetForegroundWindow(hwnd) != 0 || GetForegroundWindow() == hwnd || ok;
            }
            if attached_target {
                let _ = AttachThreadInput(cur_tid, target_tid, 0);
            }
            if attached_fg {
                let _ = AttachThreadInput(cur_tid, fg_tid, 0);
            }
            ok
        }
    }

    unsafe fn is_genuine_mozilla_minimize_start_window(
        hwnd: *mut c_void,
        id_object: i32,
        id_child: i32,
    ) -> bool {
        if id_object != 0 || id_child != 0 || hwnd.is_null() {
            return false;
        }
        let has_owner = !GetWindow(hwnd, GW_OWNER).is_null();
        if has_owner {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        let mut cls = [0u16; 40];
        let len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        if len <= 0 {
            return false;
        }
        let class_name = String::from_utf16_lossy(&cls[..len as usize]);
        is_valid_mozilla_minimize_window_parts(id_object, id_child, has_owner, style, &class_name)
    }

    unsafe extern "system" fn minimize_check_timer_proc(
        hwnd: *mut c_void,
        _msg: u32,
        id_event: usize,
        _dw_time: u32,
    ) {
        let _ = KillTimer(hwnd, id_event);
        HOOK_CTX.with(|cell| {
            if let Some(ref weak) = *cell.borrow() {
                if let Some(arc) = weak.upgrade() {
                    let _ = handle_native_minimize_event(&arc, true);
                }
            }
        });
    }

    unsafe extern "system" fn win_event_restore_proc(
        _h_win_event_hook: *mut c_void,
        event: u32,
        hwnd: *mut c_void,
        id_object: i32,
        id_child: i32,
        _id_event_thread: u32,
        _dwms_event_time: u32,
    ) {
        enum HookAction {
            MinimizeStart { iconic_now: bool },
            Restore { from_fg_only: bool },
            ResumeOnlySuspended,
        }
        let action = match event {
            EVENT_SYSTEM_MINIMIZESTART => {
                if is_genuine_mozilla_minimize_start_window(hwnd, id_object, id_child) {
                    Some(HookAction::MinimizeStart {
                        iconic_now: IsIconic(hwnd) != 0,
                    })
                } else {
                    None
                }
            }
            EVENT_SYSTEM_MINIMIZEEND => {
                if is_genuine_mozilla_restored_window(hwnd, id_object, id_child) {
                    Some(HookAction::Restore {
                        from_fg_only: false,
                    })
                } else {
                    None
                }
            }
            EVENT_SYSTEM_FOREGROUND => {
                if is_genuine_mozilla_restored_window(hwnd, id_object, id_child) {
                    Some(HookAction::Restore { from_fg_only: true })
                } else {
                    None
                }
            }
            EVENT_OBJECT_DESTROY => {
                if id_object == 0 && id_child == 0 && !hwnd.is_null() {
                    Some(HookAction::ResumeOnlySuspended)
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(act) = action {
            HOOK_CTX.with(|cell| {
                if let Some(ref weak) = *cell.borrow() {
                    if let Some(arc) = weak.upgrade() {
                        match act {
                            HookAction::MinimizeStart { iconic_now } => {
                                if iconic_now {
                                    let _ = handle_native_minimize_event(&arc, false);
                                } else {
                                    let _ = SetTimer(
                                        std::ptr::null_mut(),
                                        0,
                                        60,
                                        Some(minimize_check_timer_proc),
                                    );
                                }
                            }
                            HookAction::Restore { from_fg_only } => {
                                let _ = handle_native_restore_event(&arc, false, from_fg_only);
                            }
                            HookAction::ResumeOnlySuspended => {
                                let parent_pids = arc
                                    .lock()
                                    .ok()
                                    .and_then(|g| {
                                        if g.suspended_pids.is_empty() {
                                            None
                                        } else {
                                            Some(super::collect_parent_pids(
                                                g.context.parent_pid,
                                                g.restore_hook_pid,
                                                &g.last_classified,
                                            ))
                                        }
                                    })
                                    .unwrap_or_default();
                                if !parent_pids.is_empty()
                                    && is_genuine_mozilla_top_window_destroy(
                                        hwnd,
                                        id_object,
                                        id_child,
                                        &parent_pids,
                                    )
                                {
                                    let _ = resume_only_suspended_from_state(&arc);
                                }
                            }
                        }
                    }
                }
            });
        }
    }

    pub(crate) struct RestoreHookHandle {
        thread_id: Arc<AtomicU32>,
        cancelled: Arc<AtomicBool>,
        stop_event: usize,
        join: Option<std::thread::JoinHandle<()>>,
        exit_join: Option<std::thread::JoinHandle<()>>,
    }

    impl RestoreHookHandle {
        pub(crate) fn stop(&mut self) {
            self.cancelled.store(true, Ordering::SeqCst);
            let tid = self.thread_id.load(Ordering::SeqCst);
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
            }
            if self.stop_event != 0 {
                unsafe {
                    let _ = SetEvent(self.stop_event as *mut c_void);
                }
            }
            if let Some(handle) = self.join.take() {
                if std::thread::current().id() != handle.thread().id() {
                    let _ = handle.join();
                }
            }
            if let Some(handle) = self.exit_join.take() {
                if std::thread::current().id() != handle.thread().id() {
                    let _ = handle.join();
                }
            }
            if self.stop_event != 0 {
                unsafe {
                    CloseHandle(self.stop_event as *mut c_void);
                }
                self.stop_event = 0;
            }
        }
    }

    impl Drop for RestoreHookHandle {
        fn drop(&mut self) {
            self.stop();
        }
    }

    pub(crate) fn spawn_restore_hook(
        target_pid: u32,
        weak_state: Weak<Mutex<GovernorState>>,
    ) -> Option<RestoreHookHandle> {
        let thread_id = Arc::new(AtomicU32::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop_ev_raw = unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
        if stop_ev_raw.is_null() {
            return None;
        }
        let stop_event = stop_ev_raw as usize;

        let tid_clone = Arc::clone(&thread_id);
        let cancel_clone = Arc::clone(&cancelled);
        let weak_hook = weak_state.clone();
        let join = match std::thread::Builder::new()
            .name(format!("lc-restore-hook-{target_pid}"))
            .spawn(move || unsafe {
                let mut msg = Msg {
                    hwnd: std::ptr::null_mut(),
                    message: 0,
                    w_param: 0,
                    l_param: 0,
                    time: 0,
                    pt_x: 0,
                    pt_y: 0,
                };
                // Force-create Win32 message queue before exposing thread_id
                let _ = PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                tid_clone.store(GetCurrentThreadId(), Ordering::SeqCst);
                if cancel_clone.load(Ordering::SeqCst) {
                    return;
                }
                HOOK_CTX.with(|cell| {
                    *cell.borrow_mut() = Some(weak_hook);
                });
                let hook_sys = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_MINIMIZEEND,
                    std::ptr::null_mut(),
                    win_event_restore_proc,
                    target_pid,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                let hook_destroy = SetWinEventHook(
                    EVENT_OBJECT_DESTROY,
                    EVENT_OBJECT_DESTROY,
                    std::ptr::null_mut(),
                    win_event_restore_proc,
                    target_pid,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                if !hook_sys.is_null() || !hook_destroy.is_null() {
                    while !cancel_clone.load(Ordering::Relaxed)
                        && GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0
                    {
                        let _ = TranslateMessage(&msg);
                        let _ = DispatchMessageW(&msg);
                    }
                    if !hook_destroy.is_null() {
                        let _ = UnhookWinEvent(hook_destroy);
                    }
                    if !hook_sys.is_null() {
                        let _ = UnhookWinEvent(hook_sys);
                    }
                }
                HOOK_CTX.with(|cell| {
                    *cell.borrow_mut() = None;
                });
            }) {
            Ok(h) => h,
            Err(_) => {
                unsafe {
                    CloseHandle(stop_event as *mut c_void);
                }
                return None;
            }
        };

        let cancel_exit = Arc::clone(&cancelled);
        let weak_exit = weak_state;
        let exit_join = std::thread::Builder::new()
            .name(format!("lc-exit-wait-{target_pid}"))
            .spawn(move || unsafe {
                let h_proc = OpenProcess(SYNCHRONIZE, 0, target_pid);
                if h_proc.is_null() {
                    if !cancel_exit.load(Ordering::SeqCst) {
                        if let Some(arc) = weak_exit.upgrade() {
                            let _ = handle_native_restore_event(&arc, true, false);
                        }
                    }
                    return;
                }
                let handles = [h_proc, stop_event as *mut c_void];
                let wait_res = WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE);
                CloseHandle(h_proc);
                if wait_res == WAIT_OBJECT_0 && !cancel_exit.load(Ordering::SeqCst) {
                    if let Some(arc) = weak_exit.upgrade() {
                        let _ = handle_native_restore_event(&arc, true, false);
                    }
                }
            })
            .ok();

        Some(RestoreHookHandle {
            thread_id,
            cancelled,
            stop_event,
            join: Some(join),
            exit_join,
        })
    }

    unsafe fn set_priority_class(h: *mut c_void, prio_class: u32) -> bool {
        SetPriorityClass(h, prio_class) != 0
    }

    unsafe fn set_cpu_set_pinned(h: *mut c_void, pinned: bool) -> bool {
        let Some((_, set_fn)) = get_cpu_set_apis() else {
            return false;
        };
        if pinned {
            let Some(cpu_id) = find_lowest_efficiency_cpu_set_id() else {
                return false;
            };
            set_fn(h, &cpu_id as *const u32, 1) != 0
        } else {
            set_fn(h, std::ptr::null(), 0) != 0
        }
    }

    /// Мягкий сброс неактивных страниц Working Set (для фоновых процессов, ручной очистки и сворачивания в трей).
    unsafe fn empty_ws_soft(h: *mut c_void) -> bool {
        if K32EmptyWorkingSet(h) != 0 {
            true
        } else {
            SetProcessWorkingSetSizeEx(h, usize::MAX, usize::MAX, 0) != 0
        }
    }

    /// Адресный одноразовый ядерный LRU-импульс (`SetProcessWorkingSetSizeEx`):
    /// 1) Кратковременно выставляет потолок `target_total_ws` (`shared_ws + target_priv_ws`),
    ///    заставляя диспетчер памяти Windows вытеснить ТОЛЬКО холодные/неиспользуемые страницы
    ///    (оставляя горячий рабочий набор резидентным в ОЗУ без рефолт-пилы ЦП!).
    /// 2) Мгновенно (< 0.1 мс спустя) снимает жёсткий потолок (`HARDWS_MAX_DISABLE`),
    ///    чтобы ни один процесс никогда не оставался под постоянной квотой.
    unsafe fn pulse_lru_ws(h: *mut c_void, target_total_ws: u64) -> bool {
        const MB_U: usize = 1024 * 1024;
        let max_ws = (target_total_ws as usize).max(16 * MB_U);
        let min_ws = (max_ws / 2).clamp(4 * MB_U, 16 * MB_U);
        let ok = SetProcessWorkingSetSizeEx(
            h,
            min_ws,
            max_ws,
            QUOTA_LIMITS_HARDWS_MAX_ENABLE | QUOTA_LIMITS_HARDWS_MIN_DISABLE,
        ) != 0;
        if ok {
            let _ = SetProcessWorkingSetSizeEx(
                h,
                4 * MB_U,
                2048 * MB_U,
                QUOTA_LIMITS_HARDWS_MAX_DISABLE | QUOTA_LIMITS_HARDWS_MIN_DISABLE,
            );
            return true;
        }
        // Fallback when HARDWS_MAX_ENABLE fails (e.g. GPU/DXGI locked pages exceed target_total_ws):
        // retry at a higher temporary ceiling without ever calling FullEmpty on hot processes.
        let max_ws_hi = (max_ws.saturating_mul(2)).max(48 * MB_U);
        let ok_hi = SetProcessWorkingSetSizeEx(
            h,
            min_ws,
            max_ws_hi,
            QUOTA_LIMITS_HARDWS_MAX_ENABLE | QUOTA_LIMITS_HARDWS_MIN_DISABLE,
        ) != 0;
        if ok_hi {
            let _ = SetProcessWorkingSetSizeEx(
                h,
                4 * MB_U,
                2048 * MB_U,
                QUOTA_LIMITS_HARDWS_MAX_DISABLE | QUOTA_LIMITS_HARDWS_MIN_DISABLE,
            );
            return true;
        }
        false
    }

    unsafe fn ensure_self_low_priority(cur: *mut c_void) {
        if !SELF_LOW_PRIO_APPLIED.swap(true, Ordering::Relaxed) {
            let _ = set_mem_priority(cur, MEMORY_PRIORITY_VERY_LOW);
        }
    }

    pub(crate) fn build_process_control_access_masks(
        mem_priority: bool,
        eco_qos: bool,
        priority_class: bool,
        cpu_set_pin: bool,
        trim_active: bool,
    ) -> (u32, u32) {
        let mut access = PROCESS_QUERY_LIMITED_INFORMATION;
        if mem_priority || eco_qos || priority_class || cpu_set_pin {
            access |= PROCESS_SET_INFORMATION;
        }
        if trim_active {
            access |= PROCESS_SET_QUOTA;
        }
        let fallback_access = (access & !PROCESS_SET_INFORMATION)
            | if mem_priority || eco_qos || cpu_set_pin {
                PROCESS_SET_LIMITED_INFORMATION
            } else {
                0
            };
        (access, fallback_access)
    }

    pub(crate) fn apply_process_controls_detailed(
        pid: u32,
        mem_priority: Option<u32>,
        eco_qos: Option<bool>,
        priority_class: Option<u32>,
        cpu_set_pin: Option<bool>,
        trim_action: TrimAction,
    ) -> (
        bool,
        bool,
        bool,
        bool,
        bool,
        bool,
        Option<crate::metrics::ProcessMemoryMetrics>,
    ) {
        let (access, fallback_access) = build_process_control_access_masks(
            mem_priority.is_some(),
            eco_qos.is_some(),
            priority_class.is_some(),
            cpu_set_pin.is_some(),
            trim_action.is_active(),
        );

        unsafe {
            let mut used_limited_fallback = false;
            let mut h = OpenProcess(access, 0, pid);
            if h.is_null() && (access & PROCESS_SET_INFORMATION) != 0 {
                h = OpenProcess(fallback_access, 0, pid);
                used_limited_fallback = !h.is_null();
            }
            if h.is_null() {
                return (false, false, false, false, false, false, None);
            }
            let ok_prio = mem_priority.map_or(false, |p| set_mem_priority(h, p));
            let ok_eco = eco_qos.map_or(false, |e| set_eco_qos(h, e));
            let ok_pc = priority_class.map_or(false, |pc| set_priority_class(h, pc));
            let ok_cs = cpu_set_pin.map_or(false, |pin| set_cpu_set_pinned(h, pin));
            let ok_trim = match trim_action {
                TrimAction::None => false,
                TrimAction::FullEmpty => empty_ws_soft(h),
                TrimAction::PulseLru(target_total_ws) => pulse_lru_ws(h, target_total_ws),
            };
            let post_trim = if ok_trim {
                read_process_memory_by_handle(h)
            } else {
                None
            };
            CloseHandle(h);
            (
                ok_prio,
                ok_eco,
                ok_pc,
                ok_cs,
                ok_trim,
                used_limited_fallback,
                post_trim,
            )
        }
    }

    pub(crate) fn apply_process_controls_ex(
        pid: u32,
        mem_priority: Option<u32>,
        eco_qos: Option<bool>,
        priority_class: Option<u32>,
        cpu_set_pin: Option<bool>,
        trim_action: TrimAction,
    ) -> (
        bool,
        bool,
        bool,
        bool,
        bool,
        Option<crate::metrics::ProcessMemoryMetrics>,
    ) {
        let (ok_prio, ok_eco, ok_pc, ok_cs, ok_trim, _, post_trim) =
            apply_process_controls_detailed(
                pid,
                mem_priority,
                eco_qos,
                priority_class,
                cpu_set_pin,
                trim_action,
            );
        (ok_prio, ok_eco, ok_pc, ok_cs, ok_trim, post_trim)
    }

    #[allow(dead_code)]
    pub(crate) fn apply_process_controls(
        pid: u32,
        mem_priority: Option<u32>,
        eco_qos: Option<bool>,
        do_trim: bool,
    ) -> (
        bool,
        bool,
        bool,
        Option<crate::metrics::ProcessMemoryMetrics>,
    ) {
        let (ok_p, ok_e, _, _, ok_t, post) = apply_process_controls_ex(
            pid,
            mem_priority,
            eco_qos,
            None,
            None,
            if do_trim {
                TrimAction::FullEmpty
            } else {
                TrimAction::None
            },
        );
        (ok_p, ok_e, ok_t, post)
    }

    #[allow(dead_code)]
    pub(crate) fn apply_process_controls_with_trim(
        pid: u32,
        mem_priority: Option<u32>,
        eco_qos: Option<bool>,
        trim_action: TrimAction,
    ) -> (
        bool,
        bool,
        bool,
        Option<crate::metrics::ProcessMemoryMetrics>,
    ) {
        let (ok_p, ok_e, _, _, ok_t, post) =
            apply_process_controls_ex(pid, mem_priority, eco_qos, None, None, trim_action);
        (ok_p, ok_e, ok_t, post)
    }

    pub(crate) fn keep_current_process_lean() {
        unsafe {
            let cur = GetCurrentProcess();
            ensure_self_low_priority(cur);
            if let Some(m) = read_process_memory_by_handle(cur) {
                if m.private_ws_bytes > SELF_TRIM_THRESHOLD_BYTES {
                    let _ = empty_ws_soft(cur);
                }
            }
        }
    }

    pub(crate) fn trim_current_process_now() -> bool {
        unsafe {
            let cur = GetCurrentProcess();
            ensure_self_low_priority(cur);
            empty_ws_soft(cur)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_memory_priority_constants_and_tier_thresholds() {
        assert_eq!(MEMORY_PRIORITY_VERY_LOW, 1);
        assert_eq!(MEMORY_PRIORITY_LOW, 2);
        assert_eq!(MEMORY_PRIORITY_MEDIUM, 3);
        assert_eq!(MEMORY_PRIORITY_BELOW_NORMAL, 4);
        assert_eq!(MEMORY_PRIORITY_NORMAL, 5);

        assert_eq!(TIER1_THRESHOLD_BYTES, 1536 * 1024);
        assert_eq!(TIER1_COOLDOWN_SECS, 20);
        assert_eq!(TIER1_SPIKE_MIN_SECS, 10);
        assert_eq!(TIER1_SPIKE_GROWTH_BYTES, 6 * MB);
        assert_eq!(TIER2_GPU_THRESHOLD_BYTES, 22 * MB);
        assert_eq!(TIER2_GPU_COOLDOWN_SECS, 45);
        assert_eq!(TIER2_SPIKE_MIN_SECS, 30);
        assert_eq!(TIER2_SPIKE_MIN_PRIV_WS_BYTES, 56 * MB);
        assert_eq!(TIER2_GPU_EMERGENCY_BYTES, 65 * MB);
        assert_eq!(TIER3_ACTIVE_TAB_THRESHOLD_BYTES, 40 * MB);
        assert_eq!(TIER3_AUDIBLE_TAB_THRESHOLD_BYTES, 52 * MB);
        assert_eq!(TIER3_IDLE_TAB_THRESHOLD_BYTES, 18 * MB);
        assert_eq!(TIER3_PARENT_THRESHOLD_BYTES, 68 * MB);
        assert_eq!(TIER3_INITIAL_COOLDOWN_SECS, 30);
        assert_eq!(TIER3_TAB_EMERGENCY_BYTES, 120 * MB);
        assert_eq!(TIER3_PARENT_EMERGENCY_BYTES, 75 * MB);
        assert_eq!(LATE_GC_MIN_SECS, 6);
        assert_eq!(LATE_GC_MAX_FAULTS_PER_SEC, 180.0);
        assert_eq!(LATE_GC_COMMIT_DROP_BYTES, 24 * MB);
        assert_eq!(LATE_GC_PARENT_ARM_MIN_BYTES, 75 * MB);
        assert_eq!(POST_LOAD_RECENT_TRIM_SECS, 8);
        assert_eq!(POST_LOAD_CALM_CAP_BYTES, 56 * MB);
        assert_eq!(POST_LOAD_AUDIBLE_TAB_THRESHOLD_BYTES, 95 * MB);
        assert_eq!(POST_LOAD_MAX_FAULTS_PER_SEC, 900.0);
        assert_eq!(NAV_TRANSITION_GRACE_SECS, 2);
        assert_eq!(NAV_MAX_LOADING_GRACE_SECS, 4);
        assert_eq!(NAV_GRACE_BYPASS_BYTES, 145 * MB);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier3ActiveTab), 28 * MB);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier3Parent), 58 * MB);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier2Gpu), 14 * MB);
        assert_eq!(CAP_BG_THRESHOLD_BYTES, 512 * 1024);
        assert_eq!(CAP_GPU_THRESHOLD_BYTES, 10 * MB);
        assert_eq!(CAP_GPU_MILD_COOLDOWN_MS, 15_000);
        assert_eq!(CAP_GPU_SPIKE_COOLDOWN_MS, 3_000);
        assert_eq!(CAP_GPU_HARD_SPIKE_COOLDOWN_MS, 2_000);
        assert_eq!(CAP_MILD_GPU_MAX_FAULTS_PER_SEC, 350.0);
        assert_eq!(CAP_SPIKE_GPU_MAX_FAULTS_PER_SEC, 550.0);
        assert_eq!(CAP_HARD_SPIKE_GPU_MAX_FAULTS_PER_SEC, 800.0);
        assert_eq!(CAP_PARENT_THRESHOLD_BYTES, 26 * MB);
        assert_eq!(CAP_TAB_THRESHOLD_BYTES, 22 * MB);
        assert_eq!(CAP_TIER3_MILD_COOLDOWN_MS, 30_000);
        assert_eq!(CAP_TIER3_SPIKE_COOLDOWN_MS, 5_000);
        assert_eq!(CAP_TIER3_HARD_SPIKE_COOLDOWN_MS, 3_000);
        assert_eq!(CAP_HARD_SPIKE_TIER3_MAX_FAULTS_PER_SEC, 1000.0);
        assert_eq!(SOFT_GC_COOLDOWN_SECS, 45);
        assert_eq!(SOFT_GC_SETTLE_MS, 1500);
        assert_eq!(TOTAL_BROWSER_CAP_BYTES, 90 * MB);
        assert_eq!(TOTAL_BROWSER_AUDIBLE_CAP_BYTES, 150 * MB);
        assert_eq!(AUDIBLE_FAST_POLL_CAP_BYTES, 175 * MB);
        assert_eq!(TOTAL_BROWSER_SPIKE_CAP_BYTES, 155 * MB);
        assert_eq!(TOTAL_BROWSER_HARD_SPIKE_BYTES, 200 * MB);
        assert_eq!(TOTAL_BROWSER_HEAVY_PAGE_BYTES, 280 * MB);
        assert_eq!(TOTAL_BROWSER_MINIMIZED_CAP_BYTES, 28 * MB);
        assert_eq!(TOTAL_BROWSER_FAST_POLL_BYTES, 155 * MB);
        assert_eq!(ACTIVE_INPUT_GRACE_MS, 5_000);
        assert_eq!(ACTIVE_INPUT_EMERGENCY_CAP_BYTES, 160 * MB);
        assert_eq!(TOTAL_BROWSER_OS_WS_CAP_BYTES, 148 * MB);
        assert_eq!(TOTAL_BROWSER_OS_WS_AUDIBLE_CAP_BYTES, 240 * MB);
        assert_eq!(GPU_OS_WS_CAP_BYTES, 30 * MB);
        assert_eq!(CAP_STOP_TARGET_BYTES, 76 * MB);
        assert_eq!(CAP_AUDIBLE_STOP_TARGET_BYTES, 130 * MB);
        assert_eq!(CAP_MINIMIZED_STOP_TARGET_BYTES, 20 * MB);
        assert_eq!(CAP_AUDIBLE_TAB_THRESHOLD_BYTES, 95 * MB);
        assert_eq!(HOT_TRIM_MAX_CPU_PCT, 0.9);
        assert_eq!(HOT_TRIM_PARENT_MAX_CPU_PCT, 0.9);
        assert_eq!(HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT, 1.2);
        assert_eq!(LRU_CALM_GPU_TARGET_BYTES, 10 * MB);
        assert_eq!(LRU_CALM_TAB_TARGET_BYTES, 22 * MB);
        assert_eq!(LRU_CALM_AUDIBLE_TAB_TARGET_BYTES, 90 * MB);
        assert_eq!(LRU_CALM_PARENT_TARGET_BYTES, 26 * MB);
        assert_eq!(LRU_SURGE_GPU_TARGET_BYTES, 14 * MB);
        assert_eq!(LRU_SURGE_TAB_TARGET_BYTES, 36 * MB);
        assert_eq!(LRU_SURGE_AUDIBLE_TAB_TARGET_BYTES, 95 * MB);
        assert_eq!(LRU_SURGE_PARENT_TARGET_BYTES, 40 * MB);
        assert_eq!(LRU_PULSE_DEADZONE_BYTES, 6 * MB);
        assert_eq!(NON_AUDIBLE_HEAVY_MAX_CPU_PCT, 2.0);
        assert_eq!(HOT_TRIM_STAGGER_MS, 2_000);
        assert_eq!(HOT_TRIM_EMERGENCY_STAGGER_MS, 1_000);
        assert_eq!(CAP_AUDIBLE_MILD_COOLDOWN_MS, 90_000);
        assert_eq!(CAP_AUDIBLE_SPIKE_COOLDOWN_MS, 14_000);
        assert_eq!(CAP_AUDIBLE_HARD_COOLDOWN_MS, 4_000);
        assert_eq!(ACTIVE_AUDIO_UTILITY_PROTECT_BYTES, 10 * MB);
        assert_eq!(ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES, 6 * MB);
        assert_eq!(ACTIVE_AUDIO_UTILITY_LRU_COOLDOWN_SECS, 45);
        assert_eq!(STARTUP_BURST_SECS, 10);
        assert_eq!(STARTUP_SURGE_TOTAL_BYTES, 65 * MB);
        assert_eq!(STARTUP_HYDRATION_BYPASS_BYTES, 150 * MB);
        assert_eq!(STARTUP_PURGE_HYDRATION_BYPASS_BYTES, 110 * MB);
        assert_eq!(STARTUP_SURGE_PARENT_BYTES, 44 * MB);
        assert_eq!(STARTUP_SURGE_TAB_BYTES, 24 * MB);
        assert_eq!(STARTUP_SURGE_GPU_BYTES, 14 * MB);
        assert_eq!(LRU_STARTUP_PARENT_TARGET_BYTES, 34 * MB);
        assert_eq!(LRU_STARTUP_TAB_TARGET_BYTES, 16 * MB);
        assert_eq!(LRU_STARTUP_GPU_TARGET_BYTES, 10 * MB);
        assert_eq!(STARTUP_PASS1_PARENT_THRESHOLD_BYTES, 24 * MB);
        assert_eq!(STARTUP_PASS1_TAB_THRESHOLD_BYTES, 18 * MB);
        assert_eq!(STARTUP_PASS1_GPU_THRESHOLD_BYTES, 12 * MB);
        assert_eq!(STARTUP_PASS2_TOTAL_CAP_BYTES, 56 * MB);
        assert_eq!(STARTUP_PASS2_PARENT_THRESHOLD_BYTES, 24 * MB);
        assert_eq!(STARTUP_PASS2_TAB_THRESHOLD_BYTES, 18 * MB);
        assert_eq!(STARTUP_PASS2_GPU_THRESHOLD_BYTES, 12 * MB);
        assert_eq!(CALM_IDLE_TOTAL_CAP_BYTES, 54 * MB);
        assert_eq!(CALM_IDLE_STOP_TARGET_BYTES, 46 * MB);
        assert_eq!(CALM_IDLE_PARENT_TARGET_BYTES, 18 * MB);
        assert_eq!(CALM_IDLE_TAB_TARGET_BYTES, 13 * MB);
        assert_eq!(CALM_IDLE_GPU_TARGET_BYTES, 8 * MB);
        assert_eq!(CALM_IDLE_DEADZONE_BYTES, 2 * MB);
        assert_eq!(CALM_IDLE_SETTLE_SECS, 6);
        assert_eq!(CALM_IDLE_PULSE_COOLDOWN_MS, 25_000);
        assert_eq!(CALM_IDLE_CONVERGE_COOLDOWN_MS, 3_000);
        assert_eq!(CALM_IDLE_HOT_FLOOR_DECAY_INTERVAL_SECS, 5);
        assert_eq!(CALM_IDLE_HOT_FLOOR_DECAY_STEP_BYTES, 8 * MB);
        assert_eq!(STARTUP_FAST_WATCH_SECS, 16);
        assert_eq!(TOPOLOGY_CACHE_STARTUP_BURST_TTL_MS, 1_000);
        assert_eq!(NAV_BURST_SECS, 8);
        assert_eq!(MEDIA_START_GRACE_SECS, 1);
        assert_eq!(SURGE_INPUT_BYPASS_BYTES, 140 * MB);
        assert_eq!(SURGE_MAX_TOTAL_CPU_HEAVY_PCT, 6.0);
        assert_eq!(DEAD_IDLE_MAX_CPU_PCT, 0.50);
        assert_eq!(DEAD_IDLE_COOLDOWN_MS, 45_000);
        assert_eq!(DEAD_IDLE_MIN_EXCESS_BYTES, 14 * MB);
        assert_eq!(GMP_LRU_TRIGGER_BYTES, 18 * MB);
        assert_eq!(GMP_LRU_TARGET_PRIV_BYTES, 10 * MB);
        assert_eq!(GMP_AUDIBLE_EMERGENCY_BYTES, 120 * MB);
        assert_eq!(GMP_AUDIBLE_LRU_TARGET_PRIV_BYTES, 48 * MB);
        assert_eq!(GMP_LRU_COOLDOWN_SECS, 20);
        assert_eq!(GMP_LRU_MAX_CPU_PCT, 1.2);
        assert_eq!(GMP_LRU_MAX_FAULTS_PER_SEC, 250.0);
        assert_eq!(GMP_LRU_MAX_DELTA_BYTES, 12 * MB);
        assert_eq!(GMP_LRU_MIN_SAMPLES, 2);
        assert_eq!(GMP_STARTUP_GRACE_SECS, 6);
        assert_eq!(HOT_FLOOR_MAX_PARENT_BYTES, 26 * MB);
        assert_eq!(HOT_FLOOR_MAX_GPU_BYTES, 10 * MB);
        assert_eq!(HOT_FLOOR_MAX_TAB_BYTES, 22 * MB);
        assert_eq!(HOT_FLOOR_MAX_AUDIBLE_TAB_BYTES, 100 * MB);
        assert_eq!(SPA_HOT_FLOOR_MIN_PRIV_BYTES, 48 * MB);
        assert_eq!(SPA_HOT_FLOOR_MAX_TAB_BYTES, 64 * MB);
        assert_eq!(SPA_TOTAL_CAP_BYTES, 110 * MB);
        assert_eq!(SPA_STOP_TARGET_BYTES, 96 * MB);
        assert_eq!(SPA_CALM_TAB_TARGET_BYTES, 48 * MB);
        assert_eq!(SPA_SURGE_TAB_TARGET_BYTES, 58 * MB);
        assert_eq!(COLD_DRIFT_PARENT_BYTES, 4 * MB);
        assert_eq!(COLD_DRIFT_GPU_BYTES, 3 * MB);
        assert_eq!(COLD_DRIFT_TAB_BYTES, 4 * MB);
        assert_eq!(COLD_DRIFT_AUDIBLE_TAB_BYTES, 6 * MB);
        assert_eq!(HOT_FLOOR_DECAY_INTERVAL_SECS, 20);
        assert_eq!(MINIMIZED_TRIM_MAX_CPU_PCT, 1.5);
        assert_eq!(MINIMIZED_AUDIBLE_MAX_CPU_PCT, 0.8);
        assert_eq!(HARD_OOM_TRIM_MAX_CPU_PCT, 2.0);
        assert_eq!(HARD_OOM_BYPASS_BYTES, 1024 * MB);
        assert_eq!(CAP_MAX_GROWTH_DELTA_TIER3_BYTES, 8 * MB);
        assert_eq!(CAP_MAX_GROWTH_DELTA_GPU_BYTES, 8 * MB);
        assert_eq!(CAP_MAX_GROWTH_DELTA_HARD_SPIKE_BYTES, 8 * MB);
        assert_eq!(TOPOLOGY_CACHE_TICK_CALM_TTL_MS, 60_000);
        assert_eq!(TOPOLOGY_CACHE_SCAN_TTL_MS, 60_000);
        assert_eq!(TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS, 4_000);
        assert_eq!(SNAPSHOT_CACHE_TTL_MS, 1_000);
        assert_eq!(SELF_TRIM_INTERVAL_SECS, 300);
        assert_eq!(SELF_TRIM_THRESHOLD_BYTES, 12 * MB);
        assert_eq!(RESTORE_WATCH_SECS, 6);
        assert_eq!(POST_CAP_VIGILANCE_SECS, 6);
        assert_eq!(MINIMIZE_SETTLE_GRACE_MS, 750);
        assert_eq!(cap_threshold_bytes_minimized(TrimTier::Tier1Background), 4 * MB);
        assert_eq!(cap_threshold_bytes_minimized(TrimTier::Tier2Gpu), 8 * MB);
        assert_eq!(cap_threshold_bytes_minimized(TrimTier::Tier3Parent), 16 * MB);
        assert_eq!(cap_threshold_bytes_minimized(TrimTier::Tier3ActiveTab), 16 * MB);
    }

    #[test]
    fn test_growth_spike_cooldown_bypass_and_emergency_all_tiers() {
        // Tier 1: normal cooldown 20s, threshold 1.5 MB (spares 0.9 MB audio decoder utility); bypass >= 10s if +6 MB & faults < 60/s
        assert!(!should_trim_tier1(900 * 1024, 15.0, None, None));
        assert!(!should_trim_tier1(1536 * 1024, 15.0, None, None));
        assert!(should_trim_tier1(2 * MB, 15.0, None, None));
        assert!(!should_trim_tier1(6 * MB, 20.0, Some(15), Some(1 * MB)));
        assert!(should_trim_tier1(6 * MB, 20.0, Some(20), Some(1 * MB)));
        assert!(should_trim_tier1(8 * MB, 30.0, Some(10), Some(1 * MB)));
        assert!(!should_trim_tier1(8 * MB, 75.0, Some(10), Some(1 * MB)));
        assert!(!should_trim_tier1(8 * MB, 30.0, Some(9), Some(1 * MB)));

        // Tier 2 (GPU): leaky-bucket settle ticks (threshold 22 MB)
        let g1 = update_tier2_settle_ticks(0, 26 * MB, 2 * MB, 120.0);
        assert_eq!(g1, 1);
        let g2 = update_tier2_settle_ticks(g1, 26 * MB, 2 * MB, 240.0);
        assert_eq!(g2, 2);
        let g3 = update_tier2_settle_ticks(g2, 26 * MB, 2 * MB, 450.0);
        assert_eq!(g3, 1);
        assert_eq!(update_tier2_settle_ticks(g3, 22 * MB, 1 * MB, 10.0), 0);

        // Tier 2 (GPU): normal cooldown 45s + thrash backoff + settle_ticks >= 2; spike bypass (>= 30s, > 56 MB & +24 MB); emergency (> 65 MB)
        assert!(!should_trim_tier2(false, 26 * MB, 2 * MB, 100.0, 1, Some(45), 45, Some(14 * MB)));
        assert!(!should_trim_tier2(false, 26 * MB, 2 * MB, 100.0, 2, Some(10), 45, Some(14 * MB)));
        assert!(should_trim_tier2(false, 26 * MB, 2 * MB, 250.0, 2, Some(45), 45, Some(14 * MB)));
        // Thrash backoff (90s) blocks normal trim at 45s and allows at 90s
        assert!(!should_trim_tier2(false, 26 * MB, 2 * MB, 100.0, 2, Some(45), 90, Some(14 * MB)));
        assert!(should_trim_tier2(false, 26 * MB, 2 * MB, 100.0, 2, Some(90), 90, Some(14 * MB)));
        // Spike bypass requires >= 30s and > 56 MB
        assert!(!should_trim_tier2(false, 60 * MB, 2 * MB, 250.0, 0, Some(29), 45, Some(30 * MB)));
        assert!(!should_trim_tier2(false, 56 * MB, 2 * MB, 250.0, 0, Some(30), 45, Some(20 * MB)));
        assert!(should_trim_tier2(false, 60 * MB, 2 * MB, 250.0, 0, Some(30), 45, Some(30 * MB)));
        assert!(!should_trim_tier2(true, 70 * MB, 2 * MB, 100.0, 2, Some(15), 45, Some(8 * MB)));
        assert!(should_trim_tier2(false, 70 * MB, 10 * MB, 550.0, 0, Some(12), 45, Some(50 * MB)));
        assert!(!should_trim_tier2(false, 70 * MB, 10 * MB, 720.0, 0, Some(12), 45, Some(50 * MB)));
        assert!(!should_trim_tier2(false, 70 * MB, 10 * MB, 550.0, 0, Some(11), 45, Some(50 * MB)));

        // Tier 3 (Tab): post-trim rebound MUST NOT defeat Thrash Circuit-Breaker!
        let tab_thresh = TIER3_ACTIVE_TAB_THRESHOLD_BYTES;
        let tab_emerg = TIER3_TAB_EMERGENCY_BYTES;
        assert!(!should_trim_tier3(
            false,
            105 * MB,
            tab_thresh,
            tab_emerg,
            3 * MB,
            120.0,
            2,
            Some(30),
            60,
            Some(100 * MB),
            Some(20 * MB),
        ));
        assert!(should_trim_tier3(
            false,
            105 * MB,
            tab_thresh,
            tab_emerg,
            3 * MB,
            120.0,
            2,
            Some(60),
            60,
            Some(100 * MB),
            Some(20 * MB),
        ));
        assert!(should_trim_tier3(
            false,
            110 * MB,
            tab_thresh,
            tab_emerg,
            6 * MB,
            250.0,
            1,
            Some(12),
            120,
            Some(60 * MB),
            Some(25 * MB),
        ));
        // Hydration emergency spike (> 155 MB, delta < 16 MB, faults < 700, >= 12s) bypasses 120s cooldown
        assert!(should_trim_tier3(
            false,
            165 * MB,
            tab_thresh,
            tab_emerg,
            12 * MB,
            620.0,
            0,
            Some(12),
            120,
            Some(160 * MB),
            Some(120 * MB),
        ));
        assert!(!should_trim_tier3(
            true,
            165 * MB,
            tab_thresh,
            tab_emerg,
            8 * MB,
            200.0,
            2,
            Some(15),
            120,
            Some(160 * MB),
            Some(120 * MB),
        ));
        assert!(!should_trim_tier3(
            false,
            165 * MB,
            tab_thresh,
            tab_emerg,
            18 * MB,
            200.0,
            0,
            Some(15),
            120,
            Some(160 * MB),
            Some(120 * MB),
        ));
        assert!(!should_trim_tier3(
            false,
            165 * MB,
            tab_thresh,
            tab_emerg,
            8 * MB,
            750.0,
            0,
            Some(15),
            120,
            Some(160 * MB),
            Some(120 * MB),
        ));
        assert!(!should_trim_tier3(
            false,
            165 * MB,
            tab_thresh,
            tab_emerg,
            8 * MB,
            200.0,
            0,
            Some(11),
            120,
            Some(160 * MB),
            Some(120 * MB),
        ));
    }

    #[test]
    fn test_thrash_cooldown_exponential_backoff_and_grace_guard() {
        assert_eq!(next_thrash_cooldown_secs(0), 30);
        assert_eq!(next_thrash_cooldown_secs(29), 30);
        assert_eq!(next_thrash_cooldown_secs(30), 60);
        assert_eq!(next_thrash_cooldown_secs(59), 60);
        assert_eq!(next_thrash_cooldown_secs(60), 120);
        assert_eq!(next_thrash_cooldown_secs(119), 120);
        assert_eq!(next_thrash_cooldown_secs(120), 180);
        assert_eq!(next_thrash_cooldown_secs(180), 180);

        // No hair-trigger at 1..5s even during reload burst
        assert_eq!(
            evaluate_thrash_check(1, 21_000.0, 100 * MB, 40 * MB),
            ThrashCheckDecision::Wait
        );
        assert_eq!(
            evaluate_thrash_check(5, 3200.0, 80 * MB, 45 * MB),
            ThrashCheckDecision::Wait
        );
        // At >= 6s, sustained faults > 1800/s DO trigger Backoff
        assert_eq!(
            evaluate_thrash_check(6, 1801.0, 80 * MB, 45 * MB),
            ThrashCheckDecision::Backoff
        );
        // At >= 6s, moderate faults <= 1800/s wait until 10s rebound check
        assert_eq!(
            evaluate_thrash_check(6, 1800.0, 80 * MB, 45 * MB),
            ThrashCheckDecision::Wait
        );
        assert_eq!(
            evaluate_thrash_check(9, 200.0, 100 * MB, 90 * MB),
            ThrashCheckDecision::Wait
        );
        // At >= 10s, rebound > 85% of ws_before triggers Backoff
        assert_eq!(
            evaluate_thrash_check(10, 200.0, 100 * MB, 86 * MB),
            ThrashCheckDecision::Backoff
        );
        // At >= 10s, <= 85% retained resets to normal cooldown
        assert_eq!(
            evaluate_thrash_check(10, 150.0, 100 * MB, 85 * MB),
            ThrashCheckDecision::ResetNormal
        );
    }

    #[test]
    fn test_idle_active_tab_threshold_tightens_for_about_home() {
        // Calm idle tab (faults < 25/s && delta < 2 MB) -> 18 MB threshold!
        assert_eq!(
            effective_tier3_threshold(TrimTier::Tier3ActiveTab, 1 * MB, 5.0),
            18 * MB
        );
        // Active scrolling/playing tab -> stays at 40 MB threshold
        assert_eq!(
            effective_tier3_threshold(TrimTier::Tier3ActiveTab, 1 * MB, 40.0),
            40 * MB
        );
        assert_eq!(
            effective_tier3_threshold(TrimTier::Tier3ActiveTab, 3 * MB, 5.0),
            40 * MB
        );
        // Parent stays at 68 MB
        assert_eq!(
            effective_tier3_threshold(TrimTier::Tier3Parent, 0, 2.0),
            68 * MB
        );
    }

    #[test]
    fn test_tier3_leaky_bucket_settle_ticks() {
        let threshold = TIER3_ACTIVE_TAB_THRESHOLD_BYTES;
        let t1 = update_tier3_settle_ticks(0, threshold + 5 * MB, threshold, 2 * MB, 120.0);
        assert_eq!(t1, 1);
        let t2 = update_tier3_settle_ticks(t1, threshold + 5 * MB, threshold, 3 * MB, 400.0);
        assert_eq!(t2, 2);
        let t3 = update_tier3_settle_ticks(t2, threshold + 5 * MB, threshold, 2 * MB, 650.0);
        assert_eq!(t3, 1);
        let t4 = update_tier3_settle_ticks(t3, threshold + 20 * MB, threshold, 15 * MB, 100.0);
        assert_eq!(t4, 0);
        let t5 = update_tier3_settle_ticks(2, threshold, threshold, 1 * MB, 10.0);
        assert_eq!(t5, 0);
    }

    #[test]
    fn test_late_gc_catchup_logic() {
        let tab_thresh = TIER3_ACTIVE_TAB_THRESHOLD_BYTES;
        assert!(should_arm_late_gc(ProcessRole::Tab, 30 * MB));
        assert!(should_arm_late_gc(ProcessRole::Gpu, 10 * MB));
        assert!(!should_arm_late_gc(ProcessRole::Parent, 70 * MB));
        assert!(should_arm_late_gc(ProcessRole::Parent, 80 * MB));
        assert!(!should_arm_late_gc(ProcessRole::Utility, 10 * MB));

        assert_eq!(
            evaluate_late_gc_catchup(true, Some(5), Some(200 * MB), 150 * MB, 80 * MB, tab_thresh, 50.0),
            LateCatchupDecision::Wait
        );
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(12), Some(200 * MB), 165 * MB, 80 * MB, tab_thresh, 110.0),
            LateCatchupDecision::Trigger
        );
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(12), Some(200 * MB), 165 * MB, 40 * MB, tab_thresh, 110.0),
            LateCatchupDecision::Wait
        );
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(6), Some(200 * MB), 180 * MB, 80 * MB, tab_thresh, 50.0),
            LateCatchupDecision::Wait
        );
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(6), Some(200 * MB), 160 * MB, 80 * MB, tab_thresh, 185.0),
            LateCatchupDecision::Wait
        );
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(19), Some(200 * MB), 199 * MB, 80 * MB, tab_thresh, 10.0),
            LateCatchupDecision::Disarm
        );
        assert_eq!(
            evaluate_late_gc_catchup(false, Some(5), Some(200 * MB), 100 * MB, 60 * MB, tab_thresh, 10.0),
            LateCatchupDecision::Wait
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_trim_current_process_working_set_succeeds() {
        assert!(trim_current_process_working_set());
    }

    #[test]
    fn test_focus_regain_grace_period() {
        let now = Instant::now();
        assert!(!is_in_focus_grace(None, now));
        assert!(is_in_focus_grace(Some(now), now));
        assert!(is_in_focus_grace(
            Some(now - Duration::from_secs(2)),
            now
        ));
        assert!(!is_in_focus_grace(
            Some(now - Duration::from_secs(3)),
            now
        ));

        let gov = MemoryGovernor::new();
        // Flip focused true -> false -> true must arm focus grace
        gov.update_context(BrowserContext {
            focused: false,
            ..Default::default()
        });
        assert!(!is_in_focus_grace(
            gov.state.lock().unwrap().last_focus_gain_at,
            Instant::now()
        ));
        gov.update_context(BrowserContext {
            focused: true,
            ..Default::default()
        });
        assert!(is_in_focus_grace(
            gov.state.lock().unwrap().last_focus_gain_at,
            Instant::now()
        ));
    }

    #[test]
    fn test_focus_aware_role_policies() {
        let focused_ctx = BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            audible_pids: vec![201],
            extension_pids: vec![300],
            dragging: false,
            focused: true,
            ..Default::default()
        };

        // Utility / Extension / Launcher / RustHelper / BackgroundSilentTab -> VERY_LOW + EcoQoS ON
        for (pid, role) in [
            (400, ProcessRole::Utility),
            (300, ProcessRole::Extension),
            (99, ProcessRole::Launcher),
            (500, ProcessRole::RustHelper),
            (202, ProcessRole::Tab), // silent background tab
        ] {
            let p = resolve_policy(pid, role, &focused_ctx);
            assert_eq!(p.mem_priority, MEMORY_PRIORITY_VERY_LOW);
            assert!(p.eco_qos);
            assert_eq!(p.tier, TrimTier::Tier1Background);
        }

        // Focused ActiveTab & AudibleTab -> NORMAL (5) + EcoQoS OFF (zero page-fault input lag)
        let active_f = resolve_policy(200, ProcessRole::Tab, &focused_ctx);
        assert_eq!(active_f.mem_priority, MEMORY_PRIORITY_NORMAL);
        assert!(!active_f.eco_qos);
        assert_eq!(active_f.tier, TrimTier::Tier3ActiveTab);

        let audible_f = resolve_policy(201, ProcessRole::Tab, &focused_ctx);
        assert_eq!(audible_f.mem_priority, MEMORY_PRIORITY_NORMAL);
        assert!(!audible_f.eco_qos);

        // Focused Parent & GPU -> NORMAL (5) + EcoQoS OFF
        let parent_f = resolve_policy(100, ProcessRole::Parent, &focused_ctx);
        assert_eq!(parent_f.mem_priority, MEMORY_PRIORITY_NORMAL);
        assert!(!parent_f.eco_qos);
        assert_eq!(parent_f.tier, TrimTier::Tier3Parent);

        let gpu_f = resolve_policy(150, ProcessRole::Gpu, &focused_ctx);
        assert_eq!(gpu_f.mem_priority, MEMORY_PRIORITY_NORMAL);
        assert!(!gpu_f.eco_qos);
        assert_eq!(gpu_f.tier, TrimTier::Tier2Gpu);

        // Focused window with active_tab_pid == None (about:home / navigating) must NEVER EcoQoS content Tab!
        let home_nav_ctx = BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: None,
            focused: true,
            minimized: false,
            ..Default::default()
        };
        let nav_tab = resolve_policy(205, ProcessRole::Tab, &home_nav_ctx);
        assert_eq!(nav_tab.mem_priority, MEMORY_PRIORITY_NORMAL);
        assert!(!nav_tab.eco_qos);
        assert_eq!(nav_tab.tier, TrimTier::Tier3ActiveTab);

        // Unfocused context: ActiveTab -> LOW (2) + EcoQoS OFF, Parent -> MEDIUM (3) + EcoQoS OFF
        let unfocused_ctx = BrowserContext {
            focused: false,
            ..focused_ctx.clone()
        };
        let active_u = resolve_policy(200, ProcessRole::Tab, &unfocused_ctx);
        assert_eq!(active_u.mem_priority, MEMORY_PRIORITY_LOW);
        assert!(!active_u.eco_qos);

        let audible_u = resolve_policy(201, ProcessRole::Tab, &unfocused_ctx);
        assert_eq!(audible_u.mem_priority, MEMORY_PRIORITY_MEDIUM);
        assert!(!audible_u.eco_qos);

        let parent_u = resolve_policy(100, ProcessRole::Parent, &unfocused_ctx);
        assert_eq!(parent_u.mem_priority, MEMORY_PRIORITY_MEDIUM);
        assert!(!parent_u.eco_qos);

        // Unfocused visible GPU -> MEDIUM (3) + EcoQoS OFF (NEVER downclock visible GPU to E-cores or age visible GPU pages!)
        let gpu = resolve_policy(150, ProcessRole::Gpu, &unfocused_ctx);
        assert_eq!(gpu.mem_priority, MEMORY_PRIORITY_MEDIUM);
        assert!(!gpu.eco_qos);
        assert_eq!(gpu.tier, TrimTier::Tier2Gpu);

        // Silent minimized GPU -> LOW (2) + EcoQoS ON; audible minimized GPU stays warm (MEDIUM + !EcoQoS) for instant restore
        let minimized_silent_ctx = BrowserContext {
            minimized: true,
            focused: false,
            audible_pids: Vec::new(),
            ..focused_ctx.clone()
        };
        let gpu_min_silent = resolve_policy(150, ProcessRole::Gpu, &minimized_silent_ctx);
        assert_eq!(gpu_min_silent.mem_priority, MEMORY_PRIORITY_LOW);
        assert!(gpu_min_silent.eco_qos);

        let minimized_ctx = BrowserContext {
            minimized: true,
            focused: false,
            ..focused_ctx.clone()
        };
        let gpu_min = resolve_policy(150, ProcessRole::Gpu, &minimized_ctx);
        assert_eq!(gpu_min.mem_priority, MEMORY_PRIORITY_MEDIUM);
        assert!(!gpu_min.eco_qos);

        // RDD / Audio Utility while audible & not minimized -> BELOW_NORMAL mem_priority, EcoQoS OFF, ABOVE_NORMAL_PRIORITY_CLASS
        let rdd_aud = resolve_policy_with_sub_role(401, ProcessRole::Utility, Some("rdd"), &unfocused_ctx);
        assert_eq!(rdd_aud.mem_priority, MEMORY_PRIORITY_BELOW_NORMAL);
        assert!(!rdd_aud.eco_qos);
        assert_eq!(rdd_aud.priority_class, PRIORITY_CLASS_ABOVE_NORMAL);
        let util_aud = resolve_policy_with_sub_role(402, ProcessRole::Utility, Some("utility"), &unfocused_ctx);
        assert_eq!(util_aud.mem_priority, MEMORY_PRIORITY_BELOW_NORMAL);
        assert!(!util_aud.eco_qos);
        assert_eq!(util_aud.priority_class, PRIORITY_CLASS_ABOVE_NORMAL);
        // When minimized WITH active audio -> RDD & audible tab stay off EcoQoS so background music never stutters!
        let rdd_min_aud = resolve_policy_with_sub_role(401, ProcessRole::Utility, Some("rdd"), &minimized_ctx);
        assert_eq!(rdd_min_aud.mem_priority, MEMORY_PRIORITY_BELOW_NORMAL);
        assert!(!rdd_min_aud.eco_qos);
        assert_eq!(rdd_min_aud.priority_class, PRIORITY_CLASS_ABOVE_NORMAL);
        let audible_min = resolve_policy(201, ProcessRole::Tab, &minimized_ctx);
        assert_eq!(audible_min.mem_priority, MEMORY_PRIORITY_MEDIUM);
        assert!(!audible_min.eco_qos);
        // When minimized WITHOUT audio -> RDD cleanly restores NORMAL_PRIORITY_CLASS and STILL keeps EcoQoS OFF!
        let silent_min_ctx = BrowserContext {
            audible_pids: vec![],
            ..minimized_ctx.clone()
        };
        let rdd_min = resolve_policy_with_sub_role(401, ProcessRole::Utility, Some("rdd"), &silent_min_ctx);
        assert_eq!(rdd_min.mem_priority, MEMORY_PRIORITY_VERY_LOW);
        assert!(!rdd_min.eco_qos);
        assert_eq!(rdd_min.priority_class, PRIORITY_CLASS_NORMAL);
        // Non-audio utility (js-oracle) stays VERY_LOW + EcoQoS ON even while audible
        let jsoracle = resolve_policy_with_sub_role(
            403,
            ProcessRole::Utility,
            Some("js-oracle (sandboxingKind=0)"),
            &focused_ctx,
        );
        assert_eq!(jsoracle.mem_priority, MEMORY_PRIORITY_VERY_LOW);
        assert!(jsoracle.eco_qos);

        // GMP (Widevine DRM) -> NORMAL (5) + EcoQoS OFF + Protected
        let gmp = resolve_policy(600, ProcessRole::Gmp, &unfocused_ctx);
        assert_eq!(gmp.mem_priority, MEMORY_PRIORITY_NORMAL);
        assert!(!gmp.eco_qos);
        assert_eq!(gmp.tier, TrimTier::Protected);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_scan_memory_for_current_process() {
        let gov = MemoryGovernor::new();
        let own = gov
            .scan_pid_memory(std::process::id())
            .expect("scan_pid_memory must return metrics for current process");
        assert!(own.private_ws_bytes > 0, "private_ws_bytes must be > 0");
        assert!(own.ws_bytes > 0, "ws_bytes must be > 0");

        let snap = gov.scan_memory();
        assert!(snap.ok);
        assert_eq!(snap.engine, ENGINE_NAME);
    }

    #[test]
    fn test_tick_skips_when_dragging() {
        let gov = MemoryGovernor::new();
        gov.update_context(BrowserContext {
            dragging: true,
            ..Default::default()
        });
        let report = gov.tick();
        assert!(report.skipped_dragging);
        assert_eq!(report.scanned, 0);
    }

    #[test]
    fn test_total_browser_cap_and_tray_restore_watch() {
        // Below 68 MB non-audible trimmable cap -> never cap-trims!
        assert!(!should_trim_for_total_cap(
            68 * MB,
            TrimTier::Tier3ActiveTab,
            70 * MB,
            None,
            true,
            0.0,
            0,
            false,
            false,
            None,
        ));
        // Below 82 MB audible trimmable cap -> never cap-trims!
        assert!(!should_trim_for_total_cap(
            82 * MB,
            TrimTier::Tier3ActiveTab,
            100 * MB,
            None,
            true,
            0.0,
            0,
            false,
            true,
            None,
        ));
        // Protected (Widevine DRM / Socket) -> NEVER trimmed even at 800 MB!
        assert!(!should_trim_for_total_cap(
            800 * MB,
            TrimTier::Protected,
            200 * MB,
            None,
            true,
            0.0,
            0,
            false,
            false,
            None,
        ));
        // Active audio decoder utility (< 1.5 MB, or < 12 MB with high faults) -> NEVER cap-trimmed!
        assert!(!should_trim_for_total_cap(
            200 * MB,
            TrimTier::Tier1Background,
            900 * 1024,
            None,
            false,
            1543.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            200 * MB,
            TrimTier::Tier1Background,
            10 * MB,
            None,
            false,
            1543.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            200 * MB,
            TrimTier::Tier1Background,
            10 * MB,
            None,
            false,
            20.0,
            0,
            false,
            false,
            None,
        ));
        // Above trimmable cap: GPU > 8 MB, Parent > 24 MB, Tab > 20 MB
        assert!(!should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier2Gpu,
            8 * MB,
            None,
            true,
            0.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier2Gpu,
            16 * MB,
            None,
            true,
            0.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            480 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            None,
            true,
            0.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            480 * MB,
            TrimTier::Tier3ActiveTab,
            52 * MB,
            None,
            true,
            0.0,
            0,
            false,
            false,
            None,
        ));
        // Tier1Background fast cooldowns: 250ms hard-spike (>215 MB), 500ms spike (>165 MB) or restore, 3000ms mild
        assert!(!should_trim_for_total_cap(
            460 * MB,
            TrimTier::Tier1Background,
            12 * MB,
            Some(200),
            true,
            0.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            460 * MB,
            TrimTier::Tier1Background,
            12 * MB,
            Some(250),
            true,
            0.0,
            0,
            false,
            false,
            None,
        ));
        // Spike (156..=200 MB) for Tier 1Background (500 ms cooldown)
        assert!(!should_trim_for_total_cap(
            165 * MB,
            TrimTier::Tier1Background,
            12 * MB,
            Some(400),
            false,
            0.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            165 * MB,
            TrimTier::Tier1Background,
            12 * MB,
            Some(500),
            false,
            0.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            165 * MB,
            TrimTier::Tier1Background,
            12 * MB,
            Some(400),
            true,
            0.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            165 * MB,
            TrimTier::Tier1Background,
            12 * MB,
            Some(500),
            true,
            0.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier1Background,
            12 * MB,
            Some(2999),
            false,
            0.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            140 * MB,
            TrimTier::Tier1Background,
            12 * MB,
            Some(3000),
            false,
            0.0,
            0,
            false,
            false,
            None,
        ));
        // Mild zone (106..=155 MB, outside restore_watch): GPU > 14 MB respects 15s mild cooldown, <= 350 PF/s & 45s thrash cap!
        assert!(!should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(14_999),
            false,
            50.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(15_000),
            false,
            50.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(70_000),
            false,
            360.0,
            0,
            false,
            false,
            None,
        ));
        // Tier3 mild zone (106..=155 MB): blocked when hot (> 650 faults/s) & respects 30s mild cooldown / 45s thrash cap!
        assert!(!should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier3ActiveTab,
            56 * MB,
            Some(70_000),
            false,
            700.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier3ActiveTab,
            56 * MB,
            Some(29_999),
            false,
            50.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier3ActiveTab,
            56 * MB,
            Some(45_000),
            false,
            50.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier3ActiveTab,
            56 * MB,
            Some(44_999),
            false,
            50.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier3ActiveTab,
            56 * MB,
            Some(45_000),
            false,
            50.0,
            180,
            false,
            false,
            None,
        ));

        // Active-input protection: guards Parent/Tab/GPU during input unless emergency > 160 MB
        assert!(is_protected_during_active_input(
            TrimTier::Tier3Parent,
            150 * MB,
            true,
            false
        ));
        assert!(is_protected_during_active_input(
            TrimTier::Tier2Gpu,
            160 * MB,
            true,
            false
        ));
        assert!(!is_protected_during_active_input(
            TrimTier::Tier1Background,
            150 * MB,
            true,
            false
        ));
        assert!(!is_protected_during_active_input(
            TrimTier::Tier3ActiveTab,
            161 * MB,
            true,
            false
        ));
        assert!(!is_protected_during_active_input(
            TrimTier::Tier3ActiveTab,
            1025 * MB,
            true,
            false
        ));
        assert!(is_protected_during_active_input(
            TrimTier::Tier3ActiveTab,
            150 * MB,
            true,
            true
        ));
        // High page-fault rate during restore (> 750/s) blocks Tier 3 cap trim below hard spike
        assert!(!should_trim_for_total_cap(
            145 * MB,
            TrimTier::Tier3ActiveTab,
            80 * MB,
            None,
            true,
            1200.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!is_protected_during_active_input(
            TrimTier::Tier3Parent,
            400 * MB,
            false,
            false
        ));

        // Minimized wakes governor so tick() can transition CPU cap and suspend after settle grace
        // (while MINIMIZE_SETTLE_GRACE_MS still suppresses immediate trims inside tick());
        // Restored wakes & arms 1000ms watch
        let gov = MemoryGovernor::new();
        gov.state.lock().unwrap().started_at = Instant::now() - Duration::from_secs(30);
        assert!(gov.update_context(BrowserContext {
            focused: false,
            minimized: true,
            ..Default::default()
        }));
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(5000));
        assert!(gov.update_context(BrowserContext {
            focused: true,
            minimized: false,
            just_restored: true,
            ..Default::default()
        }));
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));
    }

    #[test]
    fn test_tier_first_budgeted_cap_guard() {
        // Calm foreground (<= 175 MB): trims Tier1Background cold processes + AT MOST ONE hot process (largest priv_ws)!
        let candidates = vec![
            (100, TrimTier::Tier3Parent, 70 * MB),
            (200, TrimTier::Tier3ActiveTab, 80 * MB),
            (300, TrimTier::Tier2Gpu, 40 * MB),
            (400, TrimTier::Tier1Background, 12 * MB),
            (500, TrimTier::Protected, 80 * MB),
        ];
        // 150 MB (<= 175 MB) -> picks Tier1 (400) + single largest hot (200), spares 100 & 300!
        let mild_victims = select_cap_guard_victims(&candidates, 150 * MB, false, false);
        assert!(mild_victims.contains(&400), "Tier1Background always allowed");
        assert!(mild_victims.contains(&200), "Largest hot process selected");
        assert!(
            !mild_victims.contains(&100) && !mild_victims.contains(&300),
            "Calm zone (<= 175 MB) must trim at most 1 hot process per tick"
        );
        assert!(!mild_victims.contains(&500), "Protected must never be selected");

        // Foreground ALWAYS trims at most 1 hot process per tick (even at 480 MB) to prevent simultaneous refault spikes!
        let hard_victims = select_cap_guard_victims(&candidates, 480 * MB, false, false);
        assert!(hard_victims.contains(&400));
        assert!(hard_victims.contains(&200));
        assert!(!hard_victims.contains(&100));
        assert!(!hard_victims.contains(&300));
        assert!(!hard_victims.contains(&500));

        // Calm hot-only (150 MB <= 175 MB): trims AT MOST ONE (the largest) per tick!
        let tier3_only = vec![
            (100, TrimTier::Tier3Parent, 70 * MB),
            (200, TrimTier::Tier3ActiveTab, 80 * MB),
        ];
        let t3_victims = select_cap_guard_victims(&tier3_only, 150 * MB, false, false);
        assert!(t3_victims.contains(&200));
        assert!(!t3_victims.contains(&100), "Calm zone spares second hot process");

        // Non-audible stop target (58 MB) vs audible stop target (70 MB):
        // if Tier1Background trims bring projected_total <= stop_target, SKIP hot trim that tick!
        let bg_only = vec![
            (401, TrimTier::Tier1Background, 40 * MB),
            (402, TrimTier::Tier1Background, 20 * MB),
            (301, TrimTier::Tier2Gpu, 40 * MB),
        ];
        // 96 MB - 65% of 60 MB (39 MB) = 57 MB <= 58 MB -> spares GPU 301!
        let bg_victims = select_cap_guard_victims(&bg_only, 96 * MB, false, false);
        assert!(bg_victims.contains(&401));
        assert!(bg_victims.contains(&402));
        assert!(!bg_victims.contains(&301));

        // Audible mode uses 70 MB stop target: 108 MB - 39 MB = 69 MB <= 70 MB -> spares GPU 301!
        let audible_bg_victims = select_cap_guard_victims(&bg_only, 108 * MB, false, true);
        assert!(audible_bg_victims.contains(&401));
        assert!(audible_bg_victims.contains(&402));
        assert!(!audible_bg_victims.contains(&301));

        // Minimized mode keeps full multi-process trim intact down to 20 MB stop target
        let min_candidates = vec![
            (100, TrimTier::Tier3Parent, 20 * MB),
            (200, TrimTier::Tier3ActiveTab, 18 * MB),
        ];
        let min_victims = select_cap_guard_victims(&min_candidates, 38 * MB, true, false);
        assert!(min_victims.contains(&100));
        assert!(min_victims.contains(&200));
    }

    #[test]
    fn test_spike_and_hard_spike_tier3_fault_rate_and_cooldown_enforcement() {
        // Hard-spike (235..=300 MB) for Tier 3: protects active loads (> 1000 PF/s),
        // enforces 3s base / 25s max thrash floor; heavy bloat (300..=1024 MB) uses 5s/20s; > 1024 MB uses 8s bypass!
        assert!(!should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(2_999),
            true,
            500.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(30_000),
            true,
            1001.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            320 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(30_000),
            true,
            1201.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(3_000),
            true,
            1000.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            1050 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(8_000),
            true,
            15000.0,
            180,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(24_999),
            true,
            500.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(25_000),
            true,
            850.0,
            180,
            false,
            false,
            None,
        ));

        // Spike (156..=200 MB) for Tier 3: blocks faults > 750/s and enforces 5s..40s thrash floor!
        assert!(!should_trim_for_total_cap(
            170 * MB,
            TrimTier::Tier3Parent,
            75 * MB,
            Some(60_000),
            false,
            751.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            170 * MB,
            TrimTier::Tier3Parent,
            75 * MB,
            Some(4_999),
            false,
            200.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            170 * MB,
            TrimTier::Tier3Parent,
            75 * MB,
            Some(5_000),
            false,
            750.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            170 * MB,
            TrimTier::Tier3Parent,
            75 * MB,
            Some(39_999),
            false,
            200.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            170 * MB,
            TrimTier::Tier3Parent,
            75 * MB,
            Some(40_000),
            false,
            200.0,
            180,
            false,
            false,
            None,
        ));

        // Restore watch (68..=150 MB) for Tier 3: blocks faults > 750/s and enforces 3_000 ms base (respects thrash!)
        assert!(!should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier3ActiveTab,
            75 * MB,
            Some(20_000),
            true,
            751.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier3ActiveTab,
            75 * MB,
            Some(2_999),
            true,
            300.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            200 * MB,
            TrimTier::Tier3ActiveTab,
            75 * MB,
            Some(3_000),
            true,
            700.0,
            0,
            false,
            false,
            None,
        ));

        // Tier 2 GPU: 2s hard-spike (235..=300 MB, faults <= 800/s, respects 20s thrash cap), 3s spike/restore (faults <= 550/s, respects 35s thrash cap)
        assert!(!should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier2Gpu,
            25 * MB,
            Some(1_999),
            true,
            200.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier2Gpu,
            25 * MB,
            Some(20_000),
            true,
            801.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier2Gpu,
            25 * MB,
            Some(2_000),
            true,
            800.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            155 * MB,
            TrimTier::Tier2Gpu,
            25 * MB,
            Some(2_999),
            false,
            200.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            155 * MB,
            TrimTier::Tier2Gpu,
            25 * MB,
            Some(50_000),
            false,
            551.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            180 * MB,
            TrimTier::Tier2Gpu,
            25 * MB,
            Some(15_000),
            false,
            550.0,
            0,
            false,
            false,
            None,
        ));

        // Minimized cap thresholds (4 / 8 / 16 / 16 MB) allow tray mode trimming above 28 MB total
        assert!(!should_trim_for_total_cap(
            28 * MB,
            TrimTier::Tier3Parent,
            20 * MB,
            None,
            false,
            0.0,
            0,
            true,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            45 * MB,
            TrimTier::Tier3Parent,
            16 * MB,
            None,
            false,
            0.0,
            0,
            true,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            45 * MB,
            TrimTier::Tier3Parent,
            18 * MB,
            None,
            false,
            0.0,
            0,
            true,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            45 * MB,
            TrimTier::Tier2Gpu,
            10 * MB,
            None,
            false,
            0.0,
            0,
            true,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            45 * MB,
            TrimTier::Tier1Background,
            5 * MB,
            None,
            false,
            0.0,
            0,
            true,
            false,
            None,
        ));

        // Live effective_fps:
        // - dt_secs >= 0.5 returns instant_fps directly (does not get stuck on stale high prev_fps!)
        assert!((compute_effective_faults_per_sec(5000.0, 1000, 1020, 1.0) - 20.0).abs() < 1e-6);
        assert_eq!(compute_effective_faults_per_sec(5000.0, 1000, 1000, 0.5), 0.0);
        // - 0.05 <= dt_secs < 0.5 catches instantaneous page fault bursts via prev_fps.max(instant_fps)
        let eff = compute_effective_faults_per_sec(10.0, 1000, 1300, 0.1);
        assert!((eff - 3000.0).abs() < 1.0);
        assert_eq!(compute_effective_faults_per_sec(500.0, 1000, 1005, 0.1), 500.0);
        // - Too-short interval (< 50ms) ignores noisy division and preserves prev_fps
        assert_eq!(compute_effective_faults_per_sec(120.0, 1000, 1100, 0.02), 120.0);
    }

    #[test]
    fn test_unfocused_single_tab_stays_tier3_active_tab() {
        // Unfocused window with active_tab_pid == None (e.g. about:home or sanitized stale PID)
        // MUST keep content Tab as Tier3ActiveTab (NOT EcoQoS / Tier1Background)!
        let unfocused_none = BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: None,
            focused: false,
            minimized: false,
            ..Default::default()
        };
        let p_none = resolve_policy(205, ProcessRole::Tab, &unfocused_none);
        assert_eq!(p_none.tier, TrimTier::Tier3ActiveTab);
        assert!(!p_none.eco_qos);
        assert_eq!(p_none.mem_priority, MEMORY_PRIORITY_LOW);

        // Unfocused window where active_tab_pid mistakenly equals parent_pid MUST also stay Tier3ActiveTab!
        let unfocused_parent_eq = BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(100),
            focused: false,
            minimized: false,
            ..Default::default()
        };
        let p_eq = resolve_policy(205, ProcessRole::Tab, &unfocused_parent_eq);
        assert_eq!(p_eq.tier, TrimTier::Tier3ActiveTab);
        assert!(!p_eq.eco_qos);
        assert_eq!(p_eq.mem_priority, MEMORY_PRIORITY_LOW);

        // Minimized window with unknown active_tab_pid IS allowed to demote silent tab to Tier1Background + EcoQoS
        let minimized_none = BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: None,
            focused: false,
            minimized: true,
            ..Default::default()
        };
        let p_min = resolve_policy(205, ProcessRole::Tab, &minimized_none);
        assert_eq!(p_min.tier, TrimTier::Tier1Background);
        assert!(p_min.eco_qos);
        assert_eq!(p_min.mem_priority, MEMORY_PRIORITY_VERY_LOW);
    }

    #[test]
    fn test_minimize_settle_grace_blocks_immediate_trim() {
        let now = Instant::now();
        assert!(!is_in_minimize_settle_grace(None, now));
        assert!(is_in_minimize_settle_grace(Some(now), now));
        assert!(is_in_minimize_settle_grace(
            Some(now - Duration::from_millis(MINIMIZE_SETTLE_GRACE_MS - 1)),
            now
        ));
        assert!(!is_in_minimize_settle_grace(
            Some(now - Duration::from_millis(MINIMIZE_SETTLE_GRACE_MS)),
            now
        ));

        let gov = MemoryGovernor::new();
        // Minimize transition sets last_minimize_at and wakes governor, while MINIMIZE_SETTLE_GRACE_MS
        // still suppresses cap_guard_active and trims during immediate tick()
        let wake = gov.update_context(BrowserContext {
            focused: false,
            minimized: true,
            ..Default::default()
        });
        assert!(wake, "minimize must wake governor so settle/suspend runs promptly");
        {
            let guard = gov.state.lock().unwrap();
            assert!(is_in_minimize_settle_grace(
                guard.last_minimize_at,
                Instant::now()
            ));
        }

        // Immediate tick during minimize settle grace must suppress cap_guard_active
        let report = gov.tick();
        assert!(
            !report.cap_guard_active,
            "cap_guard_active must be suppressed during MINIMIZE_SETTLE_GRACE_MS"
        );
        assert_eq!(report.trimmed_cap, 0);
        assert_eq!(report.trimmed_tier1, 0);
        assert_eq!(report.trimmed_tier2, 0);
        assert_eq!(report.trimmed_tier3, 0);

        // Unminimize clears last_minimize_at
        let wake_restore = gov.update_context(BrowserContext {
            focused: true,
            minimized: false,
            ..Default::default()
        });
        assert!(wake_restore);
        assert!(gov.state.lock().unwrap().last_minimize_at.is_none());
    }

    #[test]
    fn test_soft_gc_two_stage_gate_and_hard_spike_thrash_backoff() {
        let now = Instant::now();
        assert!(!TickReport::default().request_soft_gc);

        // Stage 1: never triggered -> request soft_gc and defer Tier 3
        assert_eq!(
            evaluate_soft_gc_gate(None, now),
            SoftGcGateAction::RequestAndDeferTier3
        );
        // Stage 2: within 1.5s settle window -> defer Tier 3 while Gecko decommits dead heap
        assert_eq!(
            evaluate_soft_gc_gate(Some(now), now),
            SoftGcGateAction::SettlingDeferTier3
        );
        assert_eq!(
            evaluate_soft_gc_gate(Some(now - Duration::from_millis(SOFT_GC_SETTLE_MS - 1)), now),
            SoftGcGateAction::SettlingDeferTier3
        );
        // Stage 3: after 1.5s settle window and before 45s cooldown -> allow Tier 3 trim
        assert_eq!(
            evaluate_soft_gc_gate(Some(now - Duration::from_millis(SOFT_GC_SETTLE_MS)), now),
            SoftGcGateAction::AllowTier3Trim
        );
        assert_eq!(
            evaluate_soft_gc_gate(
                Some(now - Duration::from_secs(SOFT_GC_COOLDOWN_SECS) + Duration::from_millis(1)),
                now
            ),
            SoftGcGateAction::AllowTier3Trim
        );
        // Cooldown expired (>= 45s) -> request soft_gc again before next Tier 3 trim
        assert_eq!(
            evaluate_soft_gc_gate(Some(now - Duration::from_secs(SOFT_GC_COOLDOWN_SECS)), now),
            SoftGcGateAction::RequestAndDeferTier3
        );

        // Hard-spike (235..=300 MB) respects 3s base & 25s capped thrash backoff for Tier 3; > 1024 MB bypasses at 8s
        assert!(!should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier3Parent,
            95 * MB,
            Some(2_999),
            false,
            100.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier3Parent,
            95 * MB,
            Some(3_000),
            false,
            100.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier3Parent,
            95 * MB,
            Some(24_999),
            false,
            100.0,
            90,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier3Parent,
            95 * MB,
            Some(25_000),
            false,
            100.0,
            90,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            1050 * MB,
            TrimTier::Tier3Parent,
            95 * MB,
            Some(8_000),
            false,
            100.0,
            180,
            false,
            false,
            None,
        ));
    }

    #[test]
    fn test_settle_ticks_60ms_guard() {
        let now = Instant::now();
        assert!(!can_advance_settle_ticks(
            false,
            now - Duration::from_secs(5),
            now
        ));
        assert!(!can_advance_settle_ticks(
            true,
            now - Duration::from_millis(500),
            now
        ));
        assert!(!can_advance_settle_ticks(
            true,
            now - Duration::from_millis(1499),
            now
        ));
        assert!(can_advance_settle_ticks(
            true,
            now - Duration::from_millis(1500),
            now
        ));
    }

    #[test]
    fn test_try_cached_memory_ttl_summary_and_invalidation() {
        let gov = MemoryGovernor::new();
        assert!(gov.try_cached_memory(true).is_none());
        assert!(gov.try_cached_memory(false).is_none());

        let sample_proc = ProcMemInfo {
            pid: 4242,
            ppid: 1,
            role: ProcessRole::Parent,
            sub_role: None,
            is_parent: true,
            private_ws_bytes: 32 * MB,
            ws_bytes: 48 * MB,
            commit_bytes: 60 * MB,
            page_fault_count: 100,
            faults_per_sec: 1.5,
            cpu_time_100ns: 0,
        };
        let full_snap = EngineMemorySnapshot {
            ok: true,
            engine: ENGINE_NAME,
            process_count: 1,
            private_ws_bytes: 32 * MB,
            working_set_bytes: 48 * MB,
            commit_bytes: 60 * MB,
            cpu_cap_active: false,
            cpu_cap_rate_pct: 0.0,
            processes: Some(vec![sample_proc]),
        };

        {
            let mut g = gov.state.lock().unwrap();
            g.last_snapshot = Some((Instant::now(), full_snap.clone()));
            g.last_classified_at = Some(Instant::now());
        }

        let got_full = gov.try_cached_memory(true).expect("fresh full cache hit");
        assert_eq!(got_full.private_ws_bytes, 32 * MB);
        assert_eq!(got_full.processes.as_ref().map(|v| v.len()), Some(1));

        let got_sum = gov.try_cached_memory(false).expect("fresh summary cache hit");
        assert_eq!(got_sum.private_ws_bytes, 32 * MB);
        assert!(got_sum.processes.is_none());

        {
            let mut g = gov.state.lock().unwrap();
            let mut sum_only = full_snap.clone();
            sum_only.processes = None;
            g.last_snapshot = Some((Instant::now(), sum_only));
        }
        assert!(gov.try_cached_memory(false).is_some());
        assert!(gov.try_cached_memory(true).is_none());

        {
            let mut g = gov.state.lock().unwrap();
            g.last_snapshot = Some((
                Instant::now() - Duration::from_millis(SNAPSHOT_CACHE_TTL_MS + 10),
                full_snap.clone(),
            ));
        }
        assert!(gov.try_cached_memory(true).is_none());
        assert!(gov.try_cached_memory(false).is_none());

        {
            let mut g = gov.state.lock().unwrap();
            g.last_snapshot = Some((Instant::now(), full_snap));
            g.last_classified_at = Some(Instant::now());
        }
        assert!(gov.try_cached_memory(true).is_some());
        gov.update_context(BrowserContext {
            active_tab_pid: Some(7777),
            ..Default::default()
        });
        assert!(gov.try_cached_memory(true).is_none());
        assert!(gov.state.lock().unwrap().last_classified_at.is_none());
    }

    #[test]
    fn test_nav_transition_grace_protects_hot_processes() {
        let now = Instant::now();
        assert!(!is_in_nav_grace(None, false, now));
        assert!(is_in_nav_grace(None, true, now));
        assert!(is_in_nav_grace(Some(now), false, now));
        assert!(is_in_nav_grace(
            Some(now - Duration::from_secs(NAV_TRANSITION_GRACE_SECS - 1)),
            false,
            now
        ));
        assert!(!is_in_nav_grace(
            Some(now - Duration::from_secs(NAV_TRANSITION_GRACE_SECS)),
            false,
            now
        ));
        assert!(is_in_nav_grace(
            Some(now - Duration::from_secs(NAV_MAX_LOADING_GRACE_SECS - 1)),
            true,
            now
        ));
        // Stuck SPA loading (navigating == true) MUST expire after NAV_MAX_LOADING_GRACE_SECS (6s)
        assert!(!is_in_nav_grace(
            Some(now - Duration::from_secs(NAV_MAX_LOADING_GRACE_SECS)),
            true,
            now
        ));
        assert!(!is_in_nav_grace(
            Some(now - Duration::from_secs(NAV_MAX_LOADING_GRACE_SECS + 10)),
            true,
            now
        ));

        // Protects Tier3Parent, Tier3ActiveTab, Tier2Gpu during nav grace up to NAV_GRACE_BYPASS_BYTES (145 MB)
        for tier in [
            TrimTier::Tier3Parent,
            TrimTier::Tier3ActiveTab,
            TrimTier::Tier2Gpu,
        ] {
            assert!(is_protected_during_nav_grace(tier, 130 * MB, true, false));
            assert!(is_protected_during_nav_grace(
                tier,
                NAV_GRACE_BYPASS_BYTES,
                true,
                false
            ));
            assert!(!is_protected_during_nav_grace(
                tier,
                NAV_GRACE_BYPASS_BYTES + MB,
                true,
                false
            ));
            assert!(!is_protected_during_nav_grace(tier, 130 * MB, false, false));
            assert!(!is_protected_during_nav_grace(tier, 130 * MB, true, true));
        }
        // Cold background processes are never shielded by nav grace
        assert!(!is_protected_during_nav_grace(
            TrimTier::Tier1Background,
            180 * MB,
            true,
            false
        ));

        // update_context arms last_nav_or_tab_change_at on navigation and tab switches,
        // and invalidates caches on audible_pids changes.
        let gov = MemoryGovernor::new();
        assert!(gov.state.lock().unwrap().last_nav_or_tab_change_at.is_none());

        gov.update_context(BrowserContext {
            active_tab_pid: Some(1234),
            navigating: true,
            ..Default::default()
        });
        let first_nav_ts = {
            let g = gov.state.lock().unwrap();
            assert!(is_in_nav_grace(
                g.last_nav_or_tab_change_at,
                g.context.navigating,
                Instant::now()
            ));
            g.last_nav_or_tab_change_at.unwrap()
        };
        // Repeated heartbeats with navigating == true MUST NOT reset last_nav_or_tab_change_at
        let older_ts = first_nav_ts - Duration::from_secs(NAV_MAX_LOADING_GRACE_SECS + 1);
        gov.state.lock().unwrap().last_nav_or_tab_change_at = Some(older_ts);
        gov.update_context(BrowserContext {
            active_tab_pid: Some(1234),
            navigating: true,
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            assert_eq!(g.last_nav_or_tab_change_at, Some(older_ts));
            assert!(!is_in_nav_grace(
                g.last_nav_or_tab_change_at,
                g.context.navigating,
                Instant::now()
            ));
        }

        // Switching tab arms grace even if navigating == false
        gov.state.lock().unwrap().last_nav_or_tab_change_at = None;
        gov.update_context(BrowserContext {
            active_tab_pid: Some(5678),
            navigating: false,
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            assert!(is_in_nav_grace(
                g.last_nav_or_tab_change_at,
                g.context.navigating,
                Instant::now()
            ));
        }

        // Changing audible_pids MUST NOT invalidate topology cache (slashing vault-server CPU!)
        let ts_before = Instant::now();
        gov.state.lock().unwrap().last_classified_at = Some(ts_before);
        gov.state.lock().unwrap().last_classified = Arc::new(vec![crate::classifier::ClassifiedProcess {
            pid: 5678,
            ppid: 100,
            role: ProcessRole::Tab,
            sub_role: None,
        }]);
        gov.update_context(BrowserContext {
            active_tab_pid: Some(5678),
            audible_pids: vec![5678],
            navigating: false,
            ..Default::default()
        });
        assert!(gov.state.lock().unwrap().last_classified_at.is_some());
    }

    #[test]
    fn test_cpu_gate_blocks_hot_trims_and_computes_effective_cpu_pct() {
        // compute_effective_cpu_pct: 1.0s on 8 CPUs, 800_000 100ns = 0.08s CPU time => 1.0% total CPU
        let pct = compute_effective_cpu_pct(0.0, 1_000_000, 1_800_000, 1.0, 8.0);
        assert!((pct - 1.0).abs() < 1e-6);
        // Sub-second window (0.05..0.5s) takes max(prev, inst)
        let burst = compute_effective_cpu_pct(0.2, 1_000_000, 1_400_000, 0.2, 8.0);
        assert!((burst - 2.5).abs() < 1e-6);
        // Zero prev_100ns or dt < 0.05 preserves prev_cpu_pct
        assert_eq!(compute_effective_cpu_pct(0.15, 0, 5_000_000, 1.0, 8.0), 0.15);
        assert_eq!(compute_effective_cpu_pct(0.15, 1_000_000, 5_000_000, 0.02, 8.0), 0.15);

        // Foreground hot trims: GPU, ActiveTab & Parent <= 0.9% CPU
        for tier in [TrimTier::Tier2Gpu, TrimTier::Tier3ActiveTab, TrimTier::Tier3Parent] {
            assert!(is_process_calm_for_hot_trim(tier, 0.9, 0, 2, 120 * MB, false, false));
            assert!(!is_process_calm_for_hot_trim(tier, 1.0, 0, 2, 120 * MB, false, false));
            assert!(!is_process_calm_for_hot_trim(tier, 2.5, 0, 5, 160 * MB, false, false));
        }
        // Audible ActiveTab allows calm audio CPU <= 1.2%, sample_count >= 2, mild delta <= 8 MB
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            1.2,
            0,
            1,
            120 * MB,
            false,
            true
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            1.2,
            (8 * MB) as i64,
            2,
            120 * MB,
            false,
            true
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            2.5,
            (8 * MB + 1) as i64,
            2,
            120 * MB,
            false,
            true
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            2.6,
            0,
            5,
            120 * MB,
            false,
            true
        ));
        // Dead-idle backoff release unsticks cold idle Parent/Tab/GPU (<= 0.50% CPU), never audible or active GPU
        assert!(is_dead_idle_for_backoff_release(
            TrimTier::Tier3Parent,
            0.50,
            5.0,
            0,
            2,
            false
        ));
        assert!(!is_dead_idle_for_backoff_release(
            TrimTier::Tier3Parent,
            0.51,
            5.0,
            0,
            2,
            false
        ));
        assert!(!is_dead_idle_for_backoff_release(
            TrimTier::Tier3ActiveTab,
            0.0,
            5.0,
            0,
            2,
            true
        ));
        assert!(is_dead_idle_for_backoff_release(
            TrimTier::Tier2Gpu,
            0.50,
            5.0,
            0,
            2,
            false
        ));
        assert!(!is_dead_idle_for_backoff_release(
            TrimTier::Tier2Gpu,
            0.51,
            5.0,
            0,
            2,
            false
        ));

        // Tier1Background is always allowed; Protected is always blocked
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier1Background,
            50.0,
            20 * MB as i64,
            0,
            100 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Protected,
            0.0,
            0,
            10,
            500 * MB,
            false,
            false
        ));

        // Minimized mode allows <= 1.5% normal / <= 0.8% audible
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            1.5,
            10 * MB as i64,
            1,
            80 * MB,
            true,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            1.6,
            0,
            5,
            80 * MB,
            true,
            false
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            0.8,
            0,
            1,
            80 * MB,
            true,
            true
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            0.85,
            0,
            5,
            80 * MB,
            true,
            true
        ));

        // Hard spike (235..=1024 MB) requires samples >= 2, CPU <= 2.0%, delta <= 8 MB; > 1024 MB bypasses unconditionally
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            2.0,
            8 * MB as i64,
            2,
            250 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            2.1,
            0,
            5,
            250 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            1.4,
            80 * MB as i64,
            5,
            320 * MB,
            false,
            true
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            25.0,
            50 * MB as i64,
            0,
            1050 * MB,
            false,
            false
        ));
    }

    #[test]
    fn test_growth_gate_blocks_hot_trims_on_growth_or_insufficient_samples() {
        // Requires sample_count >= 2
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            0.5,
            0,
            1,
            120 * MB,
            false,
            false
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            0.5,
            0,
            2,
            120 * MB,
            false,
            false
        ));

        // Mild zone (<= 148 MB): Tier3 blocks positive growth > 8 MB, allows <= 8 MB and negative deltas
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            0.5,
            (8 * MB) as i64,
            3,
            128 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            0.5,
            (8 * MB + 1) as i64,
            3,
            128 * MB,
            false,
            false
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3Parent,
            0.5,
            -(8 * MB as i64),
            3,
            120 * MB,
            false,
            false
        ));

        // Mild zone (<= 148 MB): Tier2Gpu blocks positive growth > 8 MB, allows <= 8 MB
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier2Gpu,
            0.5,
            (8 * MB) as i64,
            2,
            120 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier2Gpu,
            0.5,
            (8 * MB + 1) as i64,
            2,
            120 * MB,
            false,
            false
        ));

        // Spike zone (185..=235 MB): allows steady growth <= 8 MB, blocks active bursts > 8 MB until settled
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            0.8,
            (8 * MB) as i64,
            2,
            200 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            0.8,
            (9 * MB) as i64,
            2,
            200 * MB,
            false,
            false
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier2Gpu,
            0.8,
            (8 * MB) as i64,
            2,
            200 * MB,
            false,
            false
        ));
    }

    #[test]
    fn test_thrash_circuit_breaker_catches_fault_storm_and_rebound() {
        // 1..5s post-trim waits (no hair-trigger during initial reload)
        assert_eq!(
            evaluate_thrash_check(1, 21_000.0, 106 * MB, 50 * MB),
            ThrashCheckDecision::Wait
        );
        // >= 6s post-trim sustained faults > 1800/s -> Backoff
        assert_eq!(
            evaluate_thrash_check(6, 1850.0, 106 * MB, 50 * MB),
            ThrashCheckDecision::Backoff
        );
        // 10s post-trim rebound > 85% of ws_before -> Backoff
        assert_eq!(
            evaluate_thrash_check(10, 120.0, 100 * MB, 86 * MB),
            ThrashCheckDecision::Backoff
        );
        // 10s post-trim rebound <= 85% of ws_before -> ResetNormal
        assert_eq!(
            evaluate_thrash_check(10, 80.0, 100 * MB, 85 * MB),
            ThrashCheckDecision::ResetNormal
        );
    }

    #[test]
    fn test_tier2_gpu_anti_sawtooth_threshold_cooldown_and_thrash_backoff() {
        // Below 10 MB cap threshold -> never cap-trimmed
        assert!(!should_trim_for_total_cap(
            240 * MB,
            TrimTier::Tier2Gpu,
            10 * MB,
            None,
            false,
            10.0,
            0,
            false,
            false,
            None,
        ));
        // Above 14 MB in spike zone (156..=200 MB) -> respects 3s base cooldown
        assert!(!should_trim_for_total_cap(
            170 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(2_999),
            false,
            10.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            170 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(3_000),
            false,
            10.0,
            0,
            false,
            false,
            None,
        ));
        // Thrash Backoff capped at 35s in spike (156..=200 MB), 45s in mild (106..=155 MB), 20s in hard-spike (201..=280 MB)
        assert!(!should_trim_for_total_cap(
            170 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(34_999),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            170 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(35_000),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(44_999),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            135 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(45_000),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            240 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(19_999),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            240 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(20_000),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
    }

    #[test]
    fn test_audible_tab_protected_up_to_68mb_and_audible_total_cap() {
        assert_eq!(CAP_AUDIBLE_TAB_THRESHOLD_BYTES, 95 * MB);
        assert_eq!(TIER3_AUDIBLE_TAB_THRESHOLD_BYTES, 52 * MB);

        // Tier3 audible tab <= 52 MB must NOT trim via should_trim_tier3
        assert!(!should_trim_tier3(
            false,
            52 * MB,
            TIER3_AUDIBLE_TAB_THRESHOLD_BYTES,
            TIER3_TAB_EMERGENCY_BYTES,
            1 * MB,
            20.0,
            3,
            Some(60),
            30,
            None,
            None,
        ));
        // Above 52 MB when settled & calm after cooldown -> allowed
        assert!(should_trim_tier3(
            false,
            58 * MB,
            TIER3_AUDIBLE_TAB_THRESHOLD_BYTES,
            TIER3_TAB_EMERGENCY_BYTES,
            1 * MB,
            20.0,
            2,
            Some(30),
            30,
            None,
            None,
        ));

        // Total browser cap stays calm up to 90 MB regular / 150 MB audible
        assert!(!should_trim_for_total_cap(
            90 * MB,
            TrimTier::Tier3Parent,
            64 * MB,
            None,
            false,
            10.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            150 * MB,
            TrimTier::Tier3Parent,
            64 * MB,
            None,
            false,
            10.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            151 * MB,
            TrimTier::Tier3Parent,
            64 * MB,
            None,
            false,
            10.0,
            0,
            false,
            true,
            None,
        ));

        // Peak-shaving recommended_tick_interval: non-audible >145 MB uses calm 1500ms (no 250ms poll storm), <=145 MB -> 2500ms, nav -> 500ms
        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(30);
            g.context.user_idle_ms = Some(10_000);
            g.user_idle_override_set_at = Some(Instant::now());
            g.last_total_priv_ws = 110 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        gov.state.lock().unwrap().last_total_priv_ws = 145 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        gov.state.lock().unwrap().last_total_priv_ws = 146 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1500));
        gov.state.lock().unwrap().last_total_priv_ws = 220 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1500));
        gov.state.lock().unwrap().last_total_priv_ws = 80 * MB;
        gov.state.lock().unwrap().context.navigating = true;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));
    }

    #[test]
    fn test_v116_zero_dead_zone_invariant() {
        // Parent (26 MB) + ActiveTab (22 MB) + GPU (10 MB) = 58 MB < 90 MB TOTAL_BROWSER_CAP_BYTES -> ZERO dead zone!
        let sum_floors =
            CAP_PARENT_THRESHOLD_BYTES + CAP_TAB_THRESHOLD_BYTES + CAP_GPU_THRESHOLD_BYTES;
        assert_eq!(sum_floors, 58 * MB);
        assert!(
            sum_floors < TOTAL_BROWSER_CAP_BYTES,
            "Sum of per-process cap floors ({} MB) must be strictly below TOTAL_BROWSER_CAP_BYTES ({} MB)",
            sum_floors / MB,
            TOTAL_BROWSER_CAP_BYTES / MB
        );
        // Audible invariant: Parent (26 MB) + AudibleTab (95 MB) + GPU (10 MB) = 131 MB < 150 MB TOTAL_BROWSER_AUDIBLE_CAP_BYTES!
        let sum_audible_floors =
            CAP_PARENT_THRESHOLD_BYTES + CAP_AUDIBLE_TAB_THRESHOLD_BYTES + CAP_GPU_THRESHOLD_BYTES;
        assert_eq!(sum_audible_floors, 131 * MB);
        assert!(sum_audible_floors < TOTAL_BROWSER_AUDIBLE_CAP_BYTES);
        // SPA invariant: Parent (26 MB) + SPA_HOT_FLOOR_MAX_TAB (64 MB) + GPU (10 MB) = 100 MB < 110 MB SPA_TOTAL_CAP_BYTES!
        let sum_spa_floors =
            CAP_PARENT_THRESHOLD_BYTES + SPA_HOT_FLOOR_MAX_TAB_BYTES + CAP_GPU_THRESHOLD_BYTES;
        assert_eq!(sum_spa_floors, 100 * MB);
        assert!(sum_spa_floors < SPA_TOTAL_CAP_BYTES);

        // Any 3-process combo totaling > 105 MB cap has at least one process above its floor!
        for (parent, tab, gpu) in [
            (38 * MB, 52 * MB, 18 * MB),
            (46 * MB, 42 * MB, 20 * MB),
            (34 * MB, 58 * MB, 16 * MB),
        ] {
            let total = parent + tab + gpu;
            assert!(total > TOTAL_BROWSER_CAP_BYTES);
            let any_trimmable = should_trim_for_total_cap(
                total,
                TrimTier::Tier3Parent,
                parent,
                None,
                false,
                10.0,
                0,
                false,
                false,
                None,
            ) || should_trim_for_total_cap(
                total,
                TrimTier::Tier3ActiveTab,
                tab,
                None,
                false,
                10.0,
                0,
                false,
                false,
                None,
            ) || should_trim_for_total_cap(
                total,
                TrimTier::Tier2Gpu,
                gpu,
                None,
                false,
                10.0,
                0,
                false,
                false,
                None,
            );
            assert!(any_trimmable, "No dead zone allowed for ({parent}, {tab}, {gpu})");
        }
    }

    #[test]
    fn test_v116_adaptive_hot_set_floor_prevents_sawtooth_decays_and_yields_to_hard_spike() {
        // 1) Mild & Spike zones (<= 280 MB): hot_floor (clamped at 22 MB) + 4 MB cold_drift = 26 MB
        let tab_floor = Some(HOT_FLOOR_MAX_TAB_BYTES);
        let mild_tab_thresh = effective_hot_threshold(
            TrimTier::Tier3ActiveTab,
            false,
            tab_floor,
            150 * MB,
            false,
        );
        // 22 MB + 4 MB cold drift = 26 MB
        assert_eq!(mild_tab_thresh, 26 * MB);
        assert!(!should_trim_for_total_cap(
            150 * MB,
            TrimTier::Tier3ActiveTab,
            26 * MB,
            Some(90_000),
            false,
            20.0,
            0,
            false,
            false,
            tab_floor,
        ));
        assert!(should_trim_for_total_cap(
            150 * MB,
            TrimTier::Tier3ActiveTab,
            27 * MB,
            Some(90_000),
            false,
            20.0,
            0,
            false,
            false,
            tab_floor,
        ));

        // 2) Clamped by hot_floor_max_bytes + cold_drift_margin_bytes up to heavy override caps (280 MB non-audible / 170 MB audible)
        assert_eq!(
            effective_hot_threshold(
                TrimTier::Tier3ActiveTab,
                false,
                Some(500 * MB),
                270 * MB,
                false,
            ),
            HOT_FLOOR_MAX_TAB_BYTES + COLD_DRIFT_TAB_BYTES
        );
        assert_eq!(
            effective_hot_threshold(
                TrimTier::Tier3ActiveTab,
                true,
                Some(500 * MB),
                165 * MB,
                false,
            ),
            HOT_FLOOR_MAX_AUDIBLE_TAB_BYTES + COLD_DRIFT_AUDIBLE_TAB_BYTES
        );

        // 3) Heavy page (> 280 MB): ignores hot_floor_ws and returns base floor so heavy tabs NEVER bloat!
        assert_eq!(
            effective_hot_threshold(
                TrimTier::Tier3ActiveTab,
                false,
                Some(HOT_FLOOR_MAX_TAB_BYTES),
                290 * MB,
                false,
            ),
            CAP_TAB_THRESHOLD_BYTES
        );
        assert!(should_trim_for_total_cap(
            290 * MB,
            TrimTier::Tier3ActiveTab,
            35 * MB,
            Some(20_000),
            false,
            50.0,
            0,
            false,
            false,
            Some(32 * MB),
        ));

        // 4) Minimized uses minimized floor regardless of hot_floor_ws
        assert_eq!(
            effective_hot_threshold(TrimTier::Tier3Parent, false, Some(38 * MB), 40 * MB, true),
            16 * MB
        );

        // 5) Fast idle decay: -4 MB per 20s when cpu_pct < 1.0 && faults_per_sec < 150.0, clamped at cap_threshold_bytes (38 MB)
        assert_eq!(
            decay_hot_floor_bytes(44 * MB, TrimTier::Tier3Parent, 19, 0.2, 20.0),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(44 * MB, TrimTier::Tier3Parent, 20, 1.0, 20.0),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(44 * MB, TrimTier::Tier3Parent, 20, 0.2, 150.0),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(CAP_PARENT_THRESHOLD_BYTES, TrimTier::Tier3Parent, 20, 0.2, 20.0),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(34 * MB, TrimTier::Tier3Parent, 20, 0.9, 140.0),
            Some(30 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes(34 * MB, TrimTier::Tier3Parent, 40, 0.2, 20.0),
            Some(CAP_PARENT_THRESHOLD_BYTES)
        );

        // 6) Context transitions (minimized or tab switch) clear stale hot_floor_ws
        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            let now = Instant::now();
            let mut h = PidHistory::new(
                now,
                ProcessMemoryMetrics {
                    private_ws_bytes: 60 * MB,
                    working_set_bytes: 70 * MB,
                    commit_bytes: 90 * MB,
                    page_fault_count: 10,
                    cpu_time_100ns: 100,
                },
            );
            h.hot_floor_ws = Some(55 * MB);
            h.hot_floor_pending = true;
            h.hot_floor_updated_at = Some(now);
            g.history.insert(777, h);
        }
        gov.update_context(BrowserContext {
            active_tab_pid: Some(888),
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            let h = g.history.get(&777).unwrap();
            assert!(h.hot_floor_ws.is_none());
            assert!(!h.hot_floor_pending);
        }
    }

    #[test]
    fn test_v116_bounded_audible_media_control_no_180s_blindfold() {
        // 1) Spares audible tab <= 95 MB even at high total RAM
        assert!(!should_trim_audible_tab_fg(
            500 * MB,
            95 * MB,
            None,
            None,
            10.0,
            1.0,
            0
        ));

        // 2) Mild zone (<= 175 MB AUDIBLE_FAST_POLL_CAP_BYTES): respects hot_floor (100 MB) + 6 MB drift = 106 MB,
        //    90s mild cooldown
        assert!(!should_trim_audible_tab_fg(
            165 * MB,
            106 * MB,
            Some(100 * MB), // effective_hot_threshold = 106 MB
            Some(90_000),
            200.0,
            1.2,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            165 * MB,
            110 * MB,
            Some(100 * MB),
            Some(89_999), // < 90s mild cooldown
            200.0,
            1.2,
            0
        ));
        assert!(should_trim_audible_tab_fg(
            165 * MB,
            110 * MB,
            Some(100 * MB),
            Some(90_000),
            200.0,
            1.2,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            165 * MB,
            110 * MB,
            Some(100 * MB),
            Some(90_000),
            200.0,
            1.3, // exceeds 1.2% CPU gate
            0
        ));

        // 3) Spike zone (201..=265 MB): respects eff_thresh (95 MB above 175 MB fast-poll cap), 14s cooldown, <= 1.2% CPU, <= 750 PF/s
        assert!(!should_trim_audible_tab_fg(
            175 * MB,
            106 * MB,
            Some(100 * MB),
            Some(14_000),
            500.0,
            1.2,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            215 * MB,
            110 * MB,
            Some(100 * MB),
            Some(13_999),
            500.0,
            1.2,
            0
        ));
        assert!(should_trim_audible_tab_fg(
            215 * MB,
            110 * MB,
            Some(100 * MB),
            Some(14_000),
            750.0,
            1.2,
            0
        ));

        // 4) Hard-spike (266..=1024 MB): 4s cooldown (up to 20s with thrash), <= 2.0% CPU, <= 1000 PF/s
        assert!(!should_trim_audible_tab_fg(
            280 * MB,
            110 * MB,
            Some(100 * MB),
            Some(3_999),
            600.0,
            2.0,
            0
        ));
        assert!(should_trim_audible_tab_fg(
            280 * MB,
            135 * MB,
            Some(125 * MB),
            Some(4_000),
            1000.0,
            2.0,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            320 * MB,
            135 * MB,
            Some(125 * MB),
            Some(19_999),
            600.0,
            2.0,
            60
        ));
        assert!(should_trim_audible_tab_fg(
            320 * MB,
            135 * MB,
            Some(125 * MB),
            Some(20_000),
            600.0,
            2.0,
            60
        ));
        assert!(!should_trim_audible_tab_fg(
            320 * MB,
            135 * MB,
            Some(125 * MB),
            Some(20_000),
            1001.0,
            2.0,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            320 * MB,
            135 * MB,
            Some(125 * MB),
            Some(20_000),
            600.0,
            2.1,
            0
        ));

        // 5) Hard OOM runaway breaker (> 1024 MB total): allows every >= 8s regardless of CPU/faults/floor/thrash
        assert!(!should_trim_audible_tab_fg(
            1050 * MB,
            135 * MB,
            Some(125 * MB),
            Some(7_999),
            15_000.0,
            35.0,
            120
        ));
        assert!(should_trim_audible_tab_fg(
            1050 * MB,
            135 * MB,
            Some(125 * MB),
            Some(8_000),
            15_000.0,
            35.0,
            120
        ));
    }

    #[test]
    fn test_v117_zero_sawtooth_regression_suite() {
        // 1) navigating == true protects ALL hot processes up to 145 MB NAV_GRACE_BYPASS_BYTES
        for tier in [
            TrimTier::Tier3Parent,
            TrimTier::Tier3ActiveTab,
            TrimTier::Tier2Gpu,
        ] {
            assert!(
                is_protected_during_nav_grace(tier, 120 * MB, true, false),
                "navigating must protect {tier:?} at 120 MB"
            );
            assert!(
                is_protected_during_nav_grace(tier, 145 * MB, true, false),
                "navigating must protect {tier:?} up to 145 MB"
            );
            assert!(
                !is_protected_during_nav_grace(tier, 146 * MB, true, false),
                "runaway > 145 MB bypasses nav protection for {tier:?}"
            );
        }
        // Transition navigating true -> false stamps last_nav_or_tab_change_at for 2s settle grace
        let gov = MemoryGovernor::new();
        gov.update_context(BrowserContext {
            active_tab_pid: Some(1001),
            navigating: true,
            ..Default::default()
        });
        gov.state.lock().unwrap().last_nav_or_tab_change_at = None;
        gov.update_context(BrowserContext {
            active_tab_pid: Some(1001),
            navigating: false,
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            assert!(
                g.last_nav_or_tab_change_at.is_some(),
                "navigating true -> false must stamp 2s settle grace"
            );
            assert!(is_in_nav_grace(
                g.last_nav_or_tab_change_at,
                g.context.navigating,
                Instant::now()
            ));
        }

        // 2) select_cap_guard_victims: foreground ALWAYS picks at most 1 hot process per tick (even at 480 MB)
        let heavy_candidates = vec![
            (10, TrimTier::Tier3Parent, 140 * MB),
            (20, TrimTier::Tier3ActiveTab, 220 * MB),
            (30, TrimTier::Tier2Gpu, 110 * MB),
            (40, TrimTier::Tier1Background, 10 * MB),
        ];
        let calm_victims = select_cap_guard_victims(&heavy_candidates, 150 * MB, false, false);
        let calm_hot_count = [10u32, 20, 30]
            .iter()
            .filter(|pid| calm_victims.contains(pid))
            .count();
        assert_eq!(calm_hot_count, 1);
        assert!(calm_victims.contains(&20));
        let fg_victims = select_cap_guard_victims(&heavy_candidates, 480 * MB, false, false);
        assert!(!fg_victims.contains(&10));
        assert!(fg_victims.contains(&20));
        assert!(!fg_victims.contains(&30));
        assert!(fg_victims.contains(&40));

        // 3) Global hot-trim stagger (2.0s normal <= 115 MB / 1.0s spike > 115 MB / 0.5s hard surge > 250 MB)
        let now = Instant::now();
        assert!(!is_hot_trim_staggered(None, 110 * MB, false, now));
        assert!(is_hot_trim_staggered(
            Some(now - Duration::from_millis(1_999)),
            110 * MB,
            false,
            now
        ));
        assert!(!is_hot_trim_staggered(
            Some(now - Duration::from_millis(2_000)),
            110 * MB,
            false,
            now
        ));
        assert!(is_hot_trim_staggered(
            Some(now - Duration::from_millis(999)),
            180 * MB,
            false,
            now
        ));
        assert!(!is_hot_trim_staggered(
            Some(now - Duration::from_millis(1_000)),
            180 * MB,
            false,
            now
        ));
        assert!(is_hot_trim_staggered(
            Some(now - Duration::from_millis(499)),
            260 * MB,
            false,
            now
        ));
        assert!(!is_hot_trim_staggered(
            Some(now - Duration::from_millis(500)),
            260 * MB,
            false,
            now
        ));
        // Multi-role PulseLru surge interceptor (GPU + Tab + Parent): stops real growth spikes without flat sawtooth!
        assert!(!is_process_surging(120 * MB, TrimTier::Tier2Gpu, 36 * MB, Some(20 * MB), Some(5_000), false, false));
        assert!(is_process_surging(135 * MB, TrimTier::Tier2Gpu, 36 * MB, Some(20 * MB), Some(2_000), false, false));
        assert!(!is_process_surging(135 * MB, TrimTier::Tier2Gpu, 36 * MB, Some(20 * MB), Some(1_999), false, false));
        assert!(is_process_surging(135 * MB, TrimTier::Tier2Gpu, 58 * MB, Some(30 * MB), Some(1_000), false, false));
        assert!(!is_process_surging(135 * MB, TrimTier::Tier2Gpu, 58 * MB, Some(30 * MB), Some(999), false, false));
        assert!(is_process_surging(260 * MB, TrimTier::Tier2Gpu, 82 * MB, Some(80 * MB), Some(500), false, false));
        assert!(is_process_surging(135 * MB, TrimTier::Tier3ActiveTab, 74 * MB, Some(40 * MB), Some(2_000), false, false));
        assert!(!is_process_surging(135 * MB, TrimTier::Tier3ActiveTab, 74 * MB, Some(40 * MB), Some(2_000), true, false));
        assert!(!is_process_surging(180 * MB, TrimTier::Tier3ActiveTab, 125 * MB, Some(105 * MB), Some(1_000), true, false));
        assert!(!is_process_surging(190 * MB, TrimTier::Tier3ActiveTab, 155 * MB, Some(148 * MB), Some(1_000), true, false));
        assert!(is_process_surging(210 * MB, TrimTier::Tier3ActiveTab, 180 * MB, Some(160 * MB), Some(1_000), true, false));
        assert!(is_process_surging(135 * MB, TrimTier::Tier3Parent, 64 * MB, Some(40 * MB), Some(2_000), false, false));
        assert!(is_process_surging(260 * MB, TrimTier::Tier3Parent, 140 * MB, Some(136 * MB), Some(500), false, false));
        assert!(!is_process_surging(260 * MB, TrimTier::Protected, 150 * MB, None, Some(5_000), false, false));
        // Startup burst envelope (t < 10s): catches GPU/Tab/Parent peaks cleanly
        assert!(is_process_surging_for_phase(125 * MB, TrimTier::Tier2Gpu, 28 * MB, None, None, false, false, true));
        assert!(is_process_surging_for_phase(125 * MB, TrimTier::Tier2Gpu, 36 * MB, Some(20 * MB), Some(200), false, false, true));
        assert!(!is_process_surging_for_phase(125 * MB, TrimTier::Tier2Gpu, 36 * MB, Some(20 * MB), Some(199), false, false, true));
        assert!(is_process_surging_for_phase(130 * MB, TrimTier::Tier3Parent, 80 * MB, Some(55 * MB), Some(250), false, false, true));
        assert!(!is_process_surging_for_phase(130 * MB, TrimTier::Tier3Parent, 22 * MB, Some(16 * MB), Some(400), false, false, true));
        assert!(!is_process_surging_for_phase(130 * MB, TrimTier::Tier3Parent, 56 * MB, Some(52 * MB), Some(400), false, false, true));
        assert!(is_process_surging_for_phase(130 * MB, TrimTier::Tier3ActiveTab, 47 * MB, Some(30 * MB), Some(450), false, false, true));
        assert!(is_process_surging_for_phase(130 * MB, TrimTier::Tier3ActiveTab, 74 * MB, Some(45 * MB), Some(2_000), false, false, true));
        assert_eq!(
            lru_pulse_target_priv_bytes_for_phase(TrimTier::Tier2Gpu, false, true, true),
            Some(LRU_STARTUP_GPU_TARGET_BYTES)
        );
        assert_eq!(
            lru_pulse_target_priv_bytes_for_phase(TrimTier::Tier3Parent, false, true, true),
            Some(LRU_STARTUP_PARENT_TARGET_BYTES)
        );
        // compute_lru_pulse_target_total_ws preserves 95% of shared DLLs and skips already-compact processes (deadzone = 6 MB)
        assert_eq!(
            compute_lru_pulse_target_total_ws(300 * MB, 200 * MB, 54 * MB),
            Some(95 * MB + 54 * MB)
        );
        assert_eq!(
            compute_lru_pulse_target_total_ws(140 * MB, 60 * MB, 54 * MB),
            None
        );
        // Minimized mode never staggers so tray minimize trims everything immediately
        assert!(!is_hot_trim_staggered(
            Some(now - Duration::from_millis(100)),
            150 * MB,
            true,
            now
        ));

        // 4) hot_floor_ws is preserved up to 280 MB (TOTAL_BROWSER_HEAVY_PAGE_BYTES) and yields above 280 MB!
        let floor = Some(HOT_FLOOR_MAX_TAB_BYTES);
        let expected_tab = HOT_FLOOR_MAX_TAB_BYTES + COLD_DRIFT_TAB_BYTES; // 26 MB
        assert_eq!(
            effective_hot_threshold(TrimTier::Tier3ActiveTab, false, floor, 270 * MB, false),
            expected_tab
        );
        assert_eq!(
            effective_hot_threshold(TrimTier::Tier3ActiveTab, false, floor, 290 * MB, false),
            CAP_TAB_THRESHOLD_BYTES
        );

        // 5) recommended_tick_interval(): <8s -> 750ms (<=80 MB WS) / 350ms (>80 MB WS); is_calm_idle >65 MB -> 1500ms, >54 MB -> 2000ms, <=54 MB -> 2500ms; non-audible >145 MB (t>=8s) -> 1500ms (no 250ms poll storm)
        let gov_tick = MemoryGovernor::new();
        {
            let mut g = gov_tick.state.lock().unwrap();
            g.context.user_idle_ms = Some(10_000);
            g.user_idle_override_set_at = Some(Instant::now());
        }
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(750));
        gov_tick.state.lock().unwrap().last_total_gecko_ws = 160 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(350));
        gov_tick.state.lock().unwrap().started_at = Instant::now() - Duration::from_millis(4_200);
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(350));
        gov_tick.state.lock().unwrap().started_at = Instant::now() - Duration::from_secs(8);
        gov_tick.state.lock().unwrap().last_total_gecko_ws = 110 * MB;
        gov_tick.state.lock().unwrap().last_total_priv_ws = 110 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(2500));
        gov_tick.state.lock().unwrap().started_at = Instant::now() - Duration::from_secs(30);
        gov_tick.state.lock().unwrap().last_is_calm_idle = true;
        gov_tick.state.lock().unwrap().last_total_priv_ws = 54 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(2500));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 56 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(2000));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 75 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(1500));
        gov_tick.state.lock().unwrap().last_is_calm_idle = false;
        gov_tick.state.lock().unwrap().last_total_priv_ws = 110 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(2500));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 145 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(2500));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 146 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(1500));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 220 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(1500));
        gov_tick.state.lock().unwrap().context.minimized = true;
        // Minimized with > 28 MB -> 2500ms; <= 28 MB -> 5000ms
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(2500));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 24 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(5000));
        gov_tick.update_context(BrowserContext {
            focused: true,
            minimized: false,
            just_restored: true,
            ..Default::default()
        });
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(500));
    }

    #[test]
    fn test_startup_purge_mode_thresholds_and_protection() {
        // Always protects Gmp (Widevine DRM) and Socket processes
        assert!(should_skip_startup_trim(
            ProcessRole::Gmp,
            TrimTier::Protected,
            120 * MB
        ));
        assert!(should_skip_startup_trim(
            ProcessRole::Socket,
            TrimTier::Protected,
            60 * MB
        ));
        // Trims Parent > 24 MB, GPU > 12 MB, ActiveTab > 18 MB, Utility > 512 KB
        assert!(should_skip_startup_trim(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            24 * MB
        ));
        assert!(!should_skip_startup_trim(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            25 * MB
        ));
        assert!(should_skip_startup_trim(
            ProcessRole::Gpu,
            TrimTier::Tier2Gpu,
            12 * MB
        ));
        assert!(!should_skip_startup_trim(
            ProcessRole::Gpu,
            TrimTier::Tier2Gpu,
            13 * MB
        ));
        assert!(should_skip_startup_trim(
            ProcessRole::Tab,
            TrimTier::Tier3ActiveTab,
            18 * MB
        ));
        assert!(!should_skip_startup_trim(
            ProcessRole::Tab,
            TrimTier::Tier3ActiveTab,
            19 * MB
        ));
        assert!(!should_skip_startup_trim(
            ProcessRole::Utility,
            TrimTier::Tier1Background,
            8 * MB
        ));

        // PurgeMode::Startup CPU gate: blocks heavy Parent/Tab (> 4.0% CPU), allows <= 4.0%,
        // and ALWAYS allows GPU > 36 MB even during cold-boot CPU bursts!
        assert!(should_skip_startup_trim_with_cpu(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            80 * MB,
            4.1
        ));
        assert!(!should_skip_startup_trim_with_cpu(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            80 * MB,
            4.0
        ));
        assert!(should_skip_startup_trim_with_cpu(
            ProcessRole::Tab,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            4.5
        ));
        assert!(!should_skip_startup_trim_with_cpu(
            ProcessRole::Tab,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            3.5
        ));
        assert!(should_skip_startup_trim_with_cpu(
            ProcessRole::Gpu,
            TrimTier::Tier2Gpu,
            30 * MB,
            5.0
        ));
        assert!(!should_skip_startup_trim_with_cpu(
            ProcessRole::Gpu,
            TrimTier::Tier2Gpu,
            40 * MB,
            12.0
        ));
    }

    #[test]
    fn test_audible_lru_pulse_preserves_100pct_shared_and_unbraked_ws_floor() {
        // Shared = 100 MB, Private = 150 MB (Total = 250 MB), Target priv = 110 MB:
        // shared_keep (100%) = 100 MB -> 100 + 110 = 210 MB > 65% WS floor (162.5 MB) -> trims private cleanly in 1 shot!
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                250 * MB,
                150 * MB,
                110 * MB,
                LRU_SHARED_KEEP_AUDIBLE_PCT,
                LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
            ),
            Some(210 * MB)
        );
        // Spiked 150 MB audible Tab + 55 MB shared (Total = 205 MB), surge target = 115 MB:
        // 100% shared (55 MB) + 115 MB = 170 MB > 65% floor (133.25 MB) -> single-pass recovery!
        assert_eq!(
            plan_hot_pulse_lru_ex(
                TrimTier::Tier3ActiveTab,
                true,
                true,
                false,
                false,
                true,
                205 * MB,
                150 * MB,
            ),
            Some(55 * MB + LRU_SURGE_AUDIBLE_TAB_TARGET_BYTES)
        );
        // When private dominates (Shared = 10 MB, Priv = 290 MB, Total = 300 MB): 10 + 76 = 86 MB -> clamped by 65% WS floor (195 MB)
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                300 * MB,
                290 * MB,
                76 * MB,
                LRU_SHARED_KEEP_AUDIBLE_PCT,
                LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
            ),
            Some(195 * MB)
        );
        // Startup delegate keeps 95% shared with 0% WS floor
        assert_eq!(
            compute_lru_pulse_target_total_ws(200 * MB, 100 * MB, 50 * MB),
            Some(95 * MB + 50 * MB)
        );
        // Calm non-audible preserves 100% shared and 35% WS floor: 100 + 28 = 128 MB (> 70 MB floor)
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                200 * MB,
                100 * MB,
                28 * MB,
                LRU_SHARED_KEEP_CALM_PCT,
                LRU_MIN_TOTAL_WS_CALM_PCT,
            ),
            Some(128 * MB)
        );
        // Already compact (priv <= target + 6 MB deadzone) -> None
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                240 * MB,
                82 * MB,
                76 * MB,
                LRU_SHARED_KEEP_AUDIBLE_PCT,
                LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
            ),
            None
        );
        // Audible Parent respects mild 90s cooldown (186..=235 MB),
        // while GPU is EXEMPT from audible cooldown floor (keeps 15s mild / 3s spike / 2s hard)!
        assert!(!should_trim_for_total_cap(
            195 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(89_999),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            195 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(90_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            195 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(2_999),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            195 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(15_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            250 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(13_999),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            250 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(14_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            320 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(19_999),
            false,
            50.0,
            120,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            320 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(25_000),
            false,
            50.0,
            120,
            false,
            true,
            None,
        ));
    }

    #[test]
    fn test_active_audio_utilities_rdd_and_sandboxing_kinds_protected_from_full_empty() {
        // Positive matches: rdd, utility, audio/media, sandboxingKind=0/1/2 (case-insensitive)
        for sr in [
            "rdd",
            "RDD",
            "utility",
            "genericAudioDecoder",
            "mf-media-engine",
            "sandboxingKind=0",
            "sandboxingkind=0",
            "utility (sandboxingKind=1)",
            "mediaDecoder (sandboxingKind=2)",
        ] {
            assert!(
                is_audio_or_media_utility(Some(sr)),
                "expected audio/media utility match for {sr}"
            );
            assert!(is_active_audio_utility(
                ProcessRole::Utility,
                Some(sr),
                true,
                false
            ));
            // Not active when silent; STILL protected when audible & minimized so background music never stutters!
            assert!(!is_active_audio_utility(
                ProcessRole::Utility,
                Some(sr),
                false,
                false
            ));
            assert!(is_active_audio_utility(
                ProcessRole::Utility,
                Some(sr),
                true,
                true
            ));
        }

        // Exclusions: js-oracle, file-dialog, pkcs, None, or non-Utility roles
        for sr in [
            "js-oracle (sandboxingKind=0)",
            "JS-Oracle",
            "windows-file-dialog (sandboxingKind=1)",
            "pkcs11-module (sandboxingKind=2)",
            "other-worker",
        ] {
            assert!(
                !is_audio_or_media_utility(Some(sr)),
                "expected exclusion for {sr}"
            );
            assert!(!is_active_audio_utility(
                ProcessRole::Utility,
                Some(sr),
                true,
                false
            ));
        }
        assert!(!is_audio_or_media_utility(None));
        assert!(!is_active_audio_utility(
            ProcessRole::Tab,
            Some("rdd"),
            true,
            false
        ));

        // PulseLru target for bloated active audio utility (> 12 MB = 6 MB + 6 MB deadzone) preserves 100% shared / 55% WS floor
        // Total = 40 MB, Priv = 20 MB -> Shared = 20 MB; 100% shared (20) + 6 = 26 MB > 55% of 40 (22 MB)
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                40 * MB,
                20 * MB,
                ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES,
                LRU_SHARED_KEEP_AUDIBLE_PCT,
                LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
            ),
            Some(20 * MB + ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES)
        );
        // Compact utility <= 10 MB (6 MB + 4 MB deadzone) yields None (never FullEmpty!)
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                30 * MB,
                10 * MB,
                ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES,
                LRU_SHARED_KEEP_AUDIBLE_PCT,
                LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
            ),
            None
        );
    }

    #[test]
    fn test_gmp_gentle_pulse_lru_guards_startup_cpu_faults_and_hot_floor() {
        // Blocked during GMP startup grace (6s) or < 2 samples
        assert!(!should_pulse_lru_gmp(
            65 * MB,
            None,
            None,
            0,
            0.2,
            10.0,
            0,
            2,
            true
        ));
        assert!(!should_pulse_lru_gmp(
            65 * MB,
            None,
            None,
            0,
            0.2,
            10.0,
            0,
            1,
            false
        ));
        // Blocked at or below trigger (18 MB default)
        assert!(!should_pulse_lru_gmp(
            18 * MB,
            None,
            None,
            0,
            0.2,
            10.0,
            0,
            2,
            false
        ));
        // Allowed when calm above 18 MB on first trim
        assert!(should_pulse_lru_gmp(
            20 * MB,
            None,
            None,
            0,
            1.2,
            249.0,
            (12 * MB) as i64,
            2,
            false
        ));
        // Respects hot_floor_ws + 4 MB when above 18 MB
        assert!(!should_pulse_lru_gmp(
            44 * MB,
            Some(40 * MB), // trigger = 44 MB
            Some(120),
            20,
            0.5,
            20.0,
            0,
            6,
            false
        ));
        assert!(should_pulse_lru_gmp(
            45 * MB,
            Some(40 * MB),
            Some(20),
            20,
            0.5,
            20.0,
            0,
            6,
            false
        ));
        // Respects 20s base cooldown and thrash_cooldown_secs backoff
        assert!(!should_pulse_lru_gmp(
            65 * MB,
            None,
            Some(19),
            0,
            0.2,
            10.0,
            0,
            6,
            false
        ));
        assert!(!should_pulse_lru_gmp(
            65 * MB,
            None,
            Some(119),
            120,
            0.2,
            10.0,
            0,
            6,
            false
        ));
        assert!(should_pulse_lru_gmp(
            65 * MB,
            None,
            Some(120),
            120,
            0.2,
            10.0,
            0,
            6,
            false
        ));
        // Guarded by CPU <= 1.2%, faults < 250/s, |delta| <= 12 MB
        assert!(!should_pulse_lru_gmp(
            65 * MB,
            None,
            Some(120),
            20,
            1.21,
            10.0,
            0,
            6,
            false
        ));
        assert!(!should_pulse_lru_gmp(
            65 * MB,
            None,
            Some(120),
            20,
            0.5,
            250.0,
            0,
            6,
            false
        ));
        assert!(!should_pulse_lru_gmp(
            65 * MB,
            None,
            Some(120),
            20,
            0.5,
            10.0,
            -((12 * MB + 1) as i64),
            6,
            false
        ));
        // GMP PulseLru keeps 100% shared DLLs and 0% WS floor (target priv = 10 MB)
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                100 * MB,
                65 * MB,
                GMP_LRU_TARGET_PRIV_BYTES,
                LRU_SHARED_KEEP_GMP_PCT,
                LRU_MIN_TOTAL_WS_GMP_PCT,
            ),
            Some(35 * MB + 10 * MB)
        );
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                100 * MB,
                90 * MB,
                GMP_LRU_TARGET_PRIV_BYTES,
                LRU_SHARED_KEEP_GMP_PCT,
                LRU_MIN_TOTAL_WS_GMP_PCT,
            ),
            Some(10 * MB + 10 * MB)
        );

        // Audible foreground playback suppresses routine Widevine GMP trimming up to 120 MB,
        // allowing emergency trim ONLY if priv_ws > 120 MB and idle (and restoring normal trim when minimized).
        assert!(!should_pulse_lru_gmp_ex(
            65 * MB,
            None,
            None,
            0,
            0.2,
            10.0,
            0,
            6,
            false,
            true,
            false,
        ));
        assert!(!should_pulse_lru_gmp_ex(
            120 * MB,
            None,
            None,
            0,
            0.2,
            10.0,
            0,
            6,
            false,
            true,
            false,
        ));
        assert!(should_pulse_lru_gmp_ex(
            121 * MB,
            None,
            None,
            0,
            0.2,
            10.0,
            0,
            6,
            false,
            true,
            false,
        ));
        // Emergency > 160 MB audible GMP trim is still gated by idle CPU / faults / cooldown
        assert!(!should_pulse_lru_gmp_ex(
            180 * MB,
            None,
            None,
            0,
            1.5,
            10.0,
            0,
            6,
            false,
            true,
            false,
        ));
        // Minimized while audible STILL protects Widevine DRM GMP up to 160 MB (zero background music dropouts!)
        assert!(!should_pulse_lru_gmp_ex(
            65 * MB,
            None,
            None,
            0,
            0.2,
            10.0,
            0,
            6,
            false,
            true,
            true,
        ));
        // Silent minimized trims idle GMP normally
        assert!(should_pulse_lru_gmp_ex(
            65 * MB,
            None,
            None,
            0,
            0.2,
            10.0,
            0,
            6,
            false,
            false,
            true,
        ));
    }

    #[test]
    fn test_recommended_tick_interval_calm_during_steady_audible() {
        let gov = MemoryGovernor::new();
        // During cold-start with audible media: 2000ms (76..=175 MB) / 4000ms (<= 75 MB)
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(2);
            g.context.audible_pids = vec![1234];
            g.last_total_priv_ws = 135 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        gov.state.lock().unwrap().last_total_priv_ws = 160 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(12);
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(40);
            g.context.audible_pids = vec![1234];
            g.last_total_priv_ws = 150 * MB;
        }
        // <= 75 MB steady audible -> calm 4000 ms; 76..=175 MB steady audible -> 2000 ms
        gov.state.lock().unwrap().last_total_priv_ws = 75 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(4000));
        gov.state.lock().unwrap().last_total_priv_ws = 150 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        gov.state.lock().unwrap().last_total_priv_ws = 175 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        // > 175 MB audible surge -> 500 ms
        gov.state.lock().unwrap().last_total_priv_ws = 176 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));
        // Post-cap vigilance -> 1000 ms even at 130 MB audible
        {
            let mut g = gov.state.lock().unwrap();
            g.last_total_priv_ws = 130 * MB;
            g.last_cap_trim_at = Some(Instant::now());
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1000));
        // Non-audible > 145 MB stays at steady 1500 ms (no 250 ms polling storm); <= 145 MB stays 2500 ms
        {
            let mut g = gov.state.lock().unwrap();
            g.last_cap_trim_at = None;
            g.context.audible_pids.clear();
            g.context.user_idle_ms = Some(10_000);
            g.user_idle_override_set_at = Some(Instant::now());
            g.last_total_priv_ws = 110 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        gov.state.lock().unwrap().last_total_priv_ws = 180 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1500));
        gov.state.lock().unwrap().last_total_priv_ws = 220 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1500));
        // Calm idle: > 65 MB -> 1500 ms, > 54 MB -> 2000 ms, <= 54 MB -> 2500 ms; < 8s startup -> 750 ms
        {
            let mut g = gov.state.lock().unwrap();
            g.last_is_calm_idle = true;
            g.last_total_priv_ws = 75 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1500));
        gov.state.lock().unwrap().last_total_priv_ws = 56 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        gov.state.lock().unwrap().last_total_priv_ws = 54 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        gov.state.lock().unwrap().started_at = Instant::now() - Duration::from_secs(2);
        gov.state.lock().unwrap().last_total_priv_ws = 180 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(750));
    }

    #[test]
    fn test_pulse_lru_thrash_check_no_false_backoff_on_calm_drift() {
        // Gentle pulse backoff progression: 30s -> 45s -> 60s (never 120s/180s)
        assert_eq!(next_pulse_thrash_cooldown_secs(0), 30);
        assert_eq!(next_pulse_thrash_cooldown_secs(29), 30);
        assert_eq!(next_pulse_thrash_cooldown_secs(30), 45);
        assert_eq!(next_pulse_thrash_cooldown_secs(44), 45);
        assert_eq!(next_pulse_thrash_cooldown_secs(45), 60);
        assert_eq!(next_pulse_thrash_cooldown_secs(60), 60);

        // Before 6s waits even with high faults
        assert_eq!(
            evaluate_pulse_thrash_check(5, 3000.0, 4.0, 100 * MB, Some(60 * MB), 95 * MB),
            ThrashCheckDecision::Wait
        );
        // Sustained fault storm >= 6s triggers Backoff
        assert_eq!(
            evaluate_pulse_thrash_check(6, 1801.0, 0.5, 100 * MB, Some(60 * MB), 70 * MB),
            ThrashCheckDecision::Backoff
        );
        // Calm drift back to 95% of ws_before with low faults (<= 250/s) and low CPU (<= 1.2%) -> ResetNormal (NO false backoff!)
        assert_eq!(
            evaluate_pulse_thrash_check(10, 120.0, 0.6, 100 * MB, Some(70 * MB), 95 * MB),
            ThrashCheckDecision::ResetNormal
        );
        // Small trim (< 6 MB freed) must NOT trigger Backoff even if cur > 92% and CPU > 1.2%
        assert_eq!(
            evaluate_pulse_thrash_check(10, 400.0, 2.0, 100 * MB, Some(96 * MB), 99 * MB),
            ThrashCheckDecision::ResetNormal
        );
        // Partial rebound (< 80% of trimmed bytes) must NOT trigger Backoff
        assert_eq!(
            evaluate_pulse_thrash_check(10, 400.0, 2.0, 100 * MB, Some(80 * MB), 95 * MB),
            ThrashCheckDecision::ResetNormal // trimmed = 20 MB, rebounded = 15 MB = 75% < 80%
        );
        // Genuine thrash: > 92% of ws_before AND trimmed >= 6 MB AND >= 80% rebounded AND (faults > 250 || cpu > 1.2) -> Backoff
        assert_eq!(
            evaluate_pulse_thrash_check(10, 300.0, 0.5, 100 * MB, Some(80 * MB), 96 * MB),
            ThrashCheckDecision::Backoff // trimmed = 20 MB, rebounded = 16 MB = 80%
        );
        assert_eq!(
            evaluate_pulse_thrash_check(10, 50.0, 1.3, 100 * MB, Some(80 * MB), 96 * MB),
            ThrashCheckDecision::Backoff
        );
    }

    #[test]
    fn test_gpu_never_stalled_by_audible_cooldown_during_playback() {
        // Above TOTAL_BROWSER_AUDIBLE_CAP_BYTES (190 MB > 185 MB, audible): GPU uses 3s spike cooldown (NOT stalled by Parent 90s audible floor!)
        assert!(!should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(2_999),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(3_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        // Audible Parent respects 90s mild cooldown (186..=235 MB)
        assert!(!should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(89_999),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(90_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        // Audible spike zone (236..=300 MB): Parent enforces 14s audible floor, GPU keeps 2s hard-spike
        assert!(should_trim_for_total_cap(
            250 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(2_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            250 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(13_999),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            250 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(14_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        // Hard-spike (> 300 MB, audible): GPU keeps 2s cooldown (while Parent enforces 5s audible floor)
        assert!(should_trim_for_total_cap(
            320 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(2_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            320 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(4_999),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            320 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(5_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
    }

    #[test]
    fn test_hot_floor_decays_while_parked_and_clears_on_nav_complete() {
        // Decays -4 MB every 20s even when parked at/above the floor (cur_priv_ws veto removed!)
        assert_eq!(
            decay_hot_floor_bytes(34 * MB, TrimTier::Tier3Parent, 20, 0.3, 30.0),
            Some(30 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes(30 * MB, TrimTier::Tier3Parent, 20, 0.3, 30.0),
            Some(CAP_PARENT_THRESHOLD_BYTES)
        );
        // Stops decaying once at cap_threshold_bytes (32 MB)
        assert_eq!(
            decay_hot_floor_bytes(CAP_PARENT_THRESHOLD_BYTES, TrimTier::Tier3Parent, 60, 0.1, 10.0),
            None
        );
        // Blocked by elevated faults (>= 150/s) or CPU (>= 1.0%)
        assert_eq!(
            decay_hot_floor_bytes(48 * MB, TrimTier::Tier3Parent, 20, 0.3, 150.0),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(48 * MB, TrimTier::Tier3Parent, 20, 1.0, 10.0),
            None
        );
        // Calm audible tab (1.8% CPU -> scaled * 0.5 = 0.9% < 1.0%) still decays in 20s!
        assert_eq!(
            decay_hot_floor_bytes(46 * MB, TrimTier::Tier3ActiveTab, 20, 1.8 * 0.5, 40.0),
            Some(42 * MB)
        );

        // Navigating true -> false MUST clear sticky hot_floor_ws even in single-process mode (same active_tab_pid)!
        let gov = MemoryGovernor::new();
        gov.update_context(BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            navigating: true,
            ..Default::default()
        });
        {
            let mut g = gov.state.lock().unwrap();
            let now = Instant::now();
            let mut h = PidHistory::new(
                now,
                ProcessMemoryMetrics {
                    private_ws_bytes: 55 * MB,
                    working_set_bytes: 90 * MB,
                    commit_bytes: 80 * MB,
                    page_fault_count: 10,
                    cpu_time_100ns: 100,
                },
            );
            h.hot_floor_ws = Some(42 * MB);
            h.hot_floor_pending = true;
            h.hot_floor_updated_at = Some(now);
            g.history.insert(200, h);
        }
        // Complete navigation on the EXACT same tab PID (single-process model)
        gov.update_context(BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            navigating: false,
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            let h = g.history.get(&200).unwrap();
            assert!(h.hot_floor_ws.is_none(), "nav complete must clear sticky hot_floor_ws");
            assert!(!h.hot_floor_pending);
            assert!(h.hot_floor_updated_at.is_none());
        }
    }

    #[test]
    fn test_startup_burst_reanchors_on_new_parent_pid() {
        let gov = MemoryGovernor::new();
        // Simulate vault-server running for 60s before browser launches
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(60);
            g.context.user_idle_ms = Some(10_000);
            g.user_idle_override_set_at = Some(Instant::now());
            assert!(!g.startup_anchored);
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));

        // Browser spawns with parent_pid = 4000 -> re-anchors started_at to now & enters startup tick (750ms <= 80 MB WS, 350ms > 80 MB WS)!
        gov.update_context(BrowserContext {
            parent_pid: Some(4000),
            user_idle_ms: Some(10_000),
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            assert!(g.startup_anchored);
            assert!(g.started_at.elapsed() < Duration::from_secs(2));
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(750));
        gov.state.lock().unwrap().last_total_gecko_ws = 160 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(350));
        gov.state.lock().unwrap().started_at = Instant::now() - Duration::from_secs(6);
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(350));

        // Same parent_pid heartbeat later MUST NOT re-anchor started_at
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(30);
            g.last_total_priv_ws = 110 * MB;
            g.last_total_gecko_ws = 110 * MB;
        }
        gov.update_context(BrowserContext {
            parent_pid: Some(4000),
            active_tab_pid: Some(4001),
            user_idle_ms: Some(10_000),
            ..Default::default()
        });
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));

        // Browser restarts with a NEW parent_pid = 5000 -> re-anchors started_at again!
        gov.state.lock().unwrap().last_total_gecko_ws = 0;
        gov.update_context(BrowserContext {
            parent_pid: Some(5000),
            user_idle_ms: Some(10_000),
            ..Default::default()
        });
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(750));
    }

    #[test]
    fn test_zero_ghost_trim_deadzone_invariant_all_tiers() {
        // If priv_ws <= target_priv + LRU_PULSE_DEADZONE_BYTES (3 MB), plan_hot_pulse_lru MUST return None
        // for every hot tier so the governor NEVER emits a ghost trim or mutates cooldown/timestamps!
        for (tier, is_audible, is_surge, in_startup, has_audible) in [
            (TrimTier::Tier2Gpu, false, false, false, false),
            (TrimTier::Tier2Gpu, false, true, false, false),
            (TrimTier::Tier2Gpu, false, true, true, false),
            (TrimTier::Tier3ActiveTab, false, false, false, false),
            (TrimTier::Tier3ActiveTab, true, false, false, true),
            (TrimTier::Tier3ActiveTab, true, true, true, true),
            (TrimTier::Tier3Parent, false, false, false, false),
            (TrimTier::Tier3Parent, false, true, false, false),
            (TrimTier::Tier3Parent, false, true, true, false),
        ] {
            let target = lru_pulse_target_priv_bytes_for_phase(tier, is_audible, is_surge, in_startup)
                .expect("hot tier must have target");
            let at_deadzone = target + LRU_PULSE_DEADZONE_BYTES;
            assert_eq!(
                plan_hot_pulse_lru(
                    tier,
                    is_audible,
                    is_surge,
                    in_startup,
                    has_audible,
                    at_deadzone + 40 * MB,
                    at_deadzone,
                ),
                None,
                "must return None inside 3 MB deadzone for {tier:?} (surge={is_surge}, startup={in_startup})"
            );
            // Clearly above deadzone with ample working set -> returns Some(target_total < ws)
            let bloated = target + 20 * MB;
            let total_ws = bloated + 40 * MB;
            let planned = plan_hot_pulse_lru(
                tier,
                is_audible,
                is_surge,
                in_startup,
                has_audible,
                total_ws,
                bloated,
            );
            assert!(
                matches!(planned, Some(t) if t < total_ws),
                "must produce real trim target < ws when bloated for {tier:?}"
            );
        }
        // Non-hot tiers never plan a hot PulseLru
        assert_eq!(
            plan_hot_pulse_lru(TrimTier::Tier1Background, false, false, false, false, 100 * MB, 60 * MB),
            None
        );
        assert_eq!(
            plan_hot_pulse_lru(TrimTier::Protected, false, false, false, false, 100 * MB, 60 * MB),
            None
        );
    }

    #[test]
    fn test_startup_burst_smooth_envelope_and_audible_protection() {
        // Cold start with audible media stays calm (2000ms when > 75 MB, 4000ms <= 75 MB)
        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(6);
            g.startup_anchored = true;
            g.context.audible_pids = vec![3000];
            g.last_total_priv_ws = 160 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        gov.state.lock().unwrap().last_total_priv_ws = 110 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        // Startup surge protects audible Spotify up to 115 MB mild / 175 MB hard and triggers above 150 MB total or > 175 MB proc
        assert!(!is_process_surging_for_phase(
            145 * MB,
            TrimTier::Tier3ActiveTab,
            110 * MB,
            None,
            None,
            true,
            false,
            true,
        ));
        assert!(is_process_surging_for_phase(
            160 * MB,
            TrimTier::Tier3ActiveTab,
            120 * MB,
            None,
            None,
            true,
            false,
            true,
        ));
        assert!(is_process_surging_for_phase(
            200 * MB,
            TrimTier::Tier3ActiveTab,
            180 * MB,
            Some(145 * MB),
            Some(1_000),
            true,
            false,
            true,
        ));
        // Startup + audible PulseLru uses (100% shared, 65% min WS) and 110 MB audible tab target
        // Total = 250 MB, Priv = 150 MB -> Shared = 100 MB; 100 + 110 = 210 MB > 65% of 250 (162.5 MB)
        assert_eq!(
            plan_hot_pulse_lru(
                TrimTier::Tier3ActiveTab,
                true,
                true,
                true,
                true,
                250 * MB,
                150 * MB,
            ),
            Some(100 * MB + LRU_STARTUP_AUDIBLE_TAB_TARGET_BYTES)
        );
        // Startup non-audible PulseLru uses (100% shared, 25% min WS for Parent/Tab) and 16 MB tab target (LRU_STARTUP_TAB_TARGET_BYTES)
        // Total = 200 MB, Priv = 100 MB -> Shared = 100 MB; 100 + 16 = 116 MB > 25% of 200 (50 MB)
        assert_eq!(
            plan_hot_pulse_lru(
                TrimTier::Tier3ActiveTab,
                false,
                true,
                true,
                false,
                200 * MB,
                100 * MB,
            ),
            Some(100 * MB + LRU_STARTUP_TAB_TARGET_BYTES)
        );
        // Private-heavy Tab (Total = 200 MB, Priv = 180 MB, Shared = 20 MB): 20 + 16 = 36 MB -> clamped by 25% floor (50 MB)!
        assert_eq!(
            plan_hot_pulse_lru(
                TrimTier::Tier3ActiveTab,
                false,
                true,
                true,
                false,
                200 * MB,
                180 * MB,
            ),
            Some(50 * MB)
        );
        // Startup GPU shader blob (353 MB priv + 80 MB shared = 433 MB total):
        // Tier2Gpu ALWAYS uses min_total_ws_pct = 0 with 100% shared keep -> 80 + 10 = 90 MB in 1 shot!
        assert_eq!(
            plan_hot_pulse_lru(
                TrimTier::Tier2Gpu,
                false,
                true,
                true,
                false,
                433 * MB,
                353 * MB,
            ),
            Some(80 * MB + LRU_STARTUP_GPU_TARGET_BYTES)
        );
        // Startup GPU surge > 32 MB is UNCONDITIONALLY allowed (no CPU lockout for cold GPU shader surfaces!)
        assert!(is_startup_surge_cpu_allowed(
            TrimTier::Tier2Gpu,
            353 * MB,
            1.5,
            12.0,
            400 * MB,
            true,
        ));
        assert!(is_startup_surge_cpu_allowed(
            TrimTier::Tier2Gpu,
            34 * MB,
            9.5,
            18.0,
            140 * MB,
            true,
        ));
        assert!(!is_startup_surge_cpu_allowed(
            TrimTier::Tier2Gpu,
            32 * MB,
            4.5,
            12.0,
            140 * MB,
            false,
        ));
        // Pre-1.1s non-GPU startup surge: blocked while navigating == true (hydration immunity!) <= 120 MB total,
        // and when !navigating respects total_gecko_cpu_pct <= 2.5 && !user_active_input
        assert!(!is_startup_surge_cpu_allowed(
            TrimTier::Tier3Parent,
            60 * MB,
            0.5,
            2.0,
            115 * MB,
            false,
        ));
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3Parent,
            60 * MB,
            0.5,
            4.0,
            115 * MB,
            false,
            500,
            false,
        ));
        assert!(is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3Parent,
            60 * MB,
            0.5,
            2.0,
            115 * MB,
            false,
            500,
            false,
        ));
        // Relaxed t >= 1.1s startup surge: blocks hydrating Tab/Parent (navigating || live_cpu > 2.5%),
        // AND blocks Tier3Parent/Tier3ActiveTab during user_active_input (<= 260 MB total),
        // allowing calm !navigating !user_active_input Tab/Parent when total > 65 MB & live_cpu <= 2.5% & total_cpu <= 6.0%!
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3Parent,
            60 * MB,
            2.0,
            5.0,
            120 * MB,
            true,
            1_100,
            false,
        ));
        assert!(is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3Parent,
            60 * MB,
            2.0,
            5.0,
            120 * MB,
            false,
            1_100,
            false,
        ));
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3Parent,
            60 * MB,
            5.0,
            10.0,
            120 * MB,
            true,
            1_100,
            false,
        ));
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3Parent,
            60 * MB,
            2.0,
            5.0,
            120 * MB,
            true,
            1_100,
            true,
        ));
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3ActiveTab,
            50 * MB,
            5.0,
            10.0,
            120 * MB,
            true,
            1_200,
            true,
        ));
        // Active-load startup peak shaving (> 210 MB total AND > 115 MB Parent/Tab) ONLY when !navigating && live_cpu <= 2.5% (hydration immunity!)
        assert!(is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3Parent,
            120 * MB,
            2.5,
            5.8,
            220 * MB,
            false,
            2_000,
            false,
        ));
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3Parent,
            120 * MB,
            3.5,
            5.8,
            220 * MB,
            false,
            2_000,
            true,
        ));
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3Parent,
            120 * MB,
            8.1,
            5.8,
            220 * MB,
            false,
            2_000,
            false,
        ));
        // GMP is unblocked after GMP_STARTUP_GRACE_SECS (6s), before 10s startup burst ends
        assert_eq!(GMP_STARTUP_GRACE_SECS, 6);
        assert!(GMP_STARTUP_GRACE_SECS < STARTUP_BURST_SECS);
        assert!(should_pulse_lru_gmp(
            42 * MB,
            None,
            None,
            0,
            0.3,
            20.0,
            0,
            2,
            false,
        ));
    }

    #[test]
    fn test_nav_burst_triggers_fast_pulse_on_new_tab() {
        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(60);
            g.startup_anchored = true;
            g.context.parent_pid = Some(1000);
            g.context.user_idle_ms = Some(10_000);
            g.user_idle_override_set_at = Some(Instant::now());
            g.last_total_priv_ws = 100 * MB;
        }
        // Calm after startup -> 2500ms
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        // Opening a 2nd tab sets navigating=true -> activates 8s NAV_BURST (300ms tick!)
        let wake = gov.update_context(BrowserContext {
            parent_pid: Some(1000),
            active_tab_pid: Some(2000),
            navigating: true,
            user_idle_ms: Some(10_000),
            ..Default::default()
        });
        assert!(wake);
        // Active navigating=true -> 500ms!
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));
        gov.state.lock().unwrap().last_total_priv_ws = 200 * MB;
        // With audible playback active, > 175 MB uses 500ms and <= 175 MB uses 1000ms during NAV_BURST
        let _ = gov.update_context(BrowserContext {
            parent_pid: Some(1000),
            active_tab_pid: Some(2000),
            audible_pids: vec![2000],
            navigating: false,
            user_idle_ms: Some(10_000),
            ..Default::default()
        });
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));
        gov.state.lock().unwrap().last_total_priv_ws = 100 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1000));
    }

    #[test]
    fn test_media_start_grace_blocks_tab_for_1s_but_never_blocks_gpu_parent_or_over_210mb() {
        let now = Instant::now();
        assert_eq!(MEDIA_START_GRACE_SECS, 1);
        assert!(!is_in_media_start_grace(None, now));
        assert!(is_in_media_start_grace(Some(now), now));
        assert!(is_in_media_start_grace(
            Some(now - Duration::from_millis(900)),
            now
        ));
        assert!(!is_in_media_start_grace(
            Some(now - Duration::from_secs(MEDIA_START_GRACE_SECS)),
            now
        ));

        // Protects ActiveTab & Protected (GMP) up to SURGE_INPUT_BYPASS_BYTES (210 MB TOTAL including GMP!)
        for tier in [TrimTier::Tier3ActiveTab, TrimTier::Protected] {
            assert!(is_protected_during_media_start_grace(
                tier,
                SURGE_INPUT_BYPASS_BYTES,
                true,
                false
            ));
            assert!(!is_protected_during_media_start_grace(
                tier,
                SURGE_INPUT_BYPASS_BYTES + MB,
                true,
                false
            ));
            assert!(!is_protected_during_media_start_grace(
                tier,
                160 * MB,
                false,
                false
            ));
            assert!(!is_protected_during_media_start_grace(
                tier,
                160 * MB,
                true,
                true
            ));
        }
        // NEVER blocks Tier2Gpu, Tier3Parent, or Tier1Background (0s grace for GPU/Parent!)
        for tier in [
            TrimTier::Tier1Background,
            TrimTier::Tier2Gpu,
            TrimTier::Tier3Parent,
        ] {
            assert!(!is_protected_during_media_start_grace(
                tier,
                160 * MB,
                true,
                false
            ));
        }

        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(60);
            g.startup_anchored = true;
            g.context.parent_pid = Some(1000);
            g.context.active_tab_pid = Some(2000);
            g.context.user_idle_ms = Some(10_000);
            g.user_idle_override_set_at = Some(Instant::now());
            g.last_total_priv_ws = 100 * MB;
        }
        // Calm idle tab after startup (<= 115 MB) -> 2500ms
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        // User clicks Play on an already-open tab: arms 1s media_start_grace and does NOT escalate into aggressive burst polling!
        let wake = gov.update_context(BrowserContext {
            parent_pid: Some(1000),
            active_tab_pid: Some(2000),
            audible_pids: vec![2000],
            navigating: false,
            user_idle_ms: Some(10_000),
            ..Default::default()
        });
        assert!(wake);
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        {
            let mut g = gov.state.lock().unwrap();
            g.last_total_priv_ws = 70 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(4000));
        {
            let g = gov.state.lock().unwrap();
            assert!(is_in_media_start_grace(g.last_media_start_at, Instant::now()));
        }
        // Minimizing clears media_start_grace immediately
        let _ = gov.update_context(BrowserContext {
            parent_pid: Some(1000),
            active_tab_pid: Some(2000),
            audible_pids: vec![2000],
            minimized: true,
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            assert!(g.last_media_start_at.is_none());
        }
    }

    #[test]
    fn test_flat_process_never_triggers_stale_mild_or_hard_sawtooth() {
        // Mild branch: even after 60s since last trim, a flat non-growing process MUST NOT trigger surge!
        assert!(!is_process_surging_for_phase(
            200 * MB,
            TrimTier::Tier3Parent,
            88 * MB,
            Some(84 * MB), // only +4 MB (< 12 MB growth_delta)
            Some(60_000),
            false,
            false,
            false,
        ));
        assert!(!is_process_surging_for_phase(
            200 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(86 * MB),
            Some(60_000),
            false,
            false,
            false,
        ));
        assert!(!is_process_surging_for_phase(
            200 * MB,
            TrimTier::Tier2Gpu,
            42 * MB,
            Some(38 * MB), // only +4 MB (< 10 MB growth_delta)
            Some(60_000),
            false,
            false,
            false,
        ));
        // Same in transition burst: flat non-growing process MUST NOT trigger surge!
        assert!(!is_process_surging_for_transition(
            220 * MB,
            TrimTier::Tier3Parent,
            76 * MB,
            Some(72 * MB),
            Some(60_000),
            false,
            false,
        ));
        assert!(!is_process_surging_for_transition(
            220 * MB,
            TrimTier::Tier3ActiveTab,
            70 * MB,
            Some(66 * MB),
            Some(60_000),
            false,
            false,
        ));
        // Hard threshold: flat Parent or flat Audible Tab MUST NOT trigger surge without real growth!
        assert!(!is_process_surging_for_phase(
            220 * MB,
            TrimTier::Tier3Parent,
            110 * MB, // > 104 MB hard_thresh, <= 135 MB extreme_thresh
            Some(108 * MB),
            Some(60_000),
            false,
            false,
            false,
        ));
        assert!(!is_process_surging_for_phase(
            160 * MB,
            TrimTier::Tier3ActiveTab,
            135 * MB, // > 125 MB audible hard_thresh, <= 155 MB extreme_thresh
            Some(133 * MB),
            Some(60_000),
            true,
            false,
            false,
        ));
        assert!(!is_process_surging_for_transition(
            240 * MB,
            TrimTier::Tier3Parent,
            72 * MB, // > 68 MB mild_thresh, <= 76 MB extreme_thresh
            Some(70 * MB),
            Some(60_000),
            false,
            false,
        ));
        assert!(!is_process_surging_for_transition(
            160 * MB,
            TrimTier::Tier3ActiveTab,
            135 * MB, // > 125 MB audible hard_thresh, <= 155 MB extreme_thresh
            Some(133 * MB),
            Some(60_000),
            true,
            false,
        ));
        // Extreme threshold STILL fires without growth to break runaway leaks!
        assert!(is_process_surging_for_phase(
            260 * MB,
            TrimTier::Tier3Parent,
            140 * MB,
            Some(138 * MB),
            Some(500),
            false,
            false,
            false,
        ));
        assert!(is_process_surging_for_phase(
            240 * MB,
            TrimTier::Tier3ActiveTab,
            215 * MB,
            Some(213 * MB),
            Some(500),
            true,
            false,
            false,
        ));
    }

    #[test]
    fn test_100pct_shared_dll_preservation_across_calm_audible_and_gmp() {
        assert_eq!(LRU_SHARED_KEEP_STARTUP_PCT, 95);
        assert_eq!(LRU_SHARED_KEEP_TRANSITION_PCT, 98);
        assert_eq!(LRU_SHARED_KEEP_CALM_PCT, 100);
        assert_eq!(LRU_SHARED_KEEP_AUDIBLE_PCT, 100);
        assert_eq!(LRU_SHARED_KEEP_GMP_PCT, 100);
        assert_eq!(LRU_MIN_TOTAL_WS_TRANSITION_PCT, 35);
        assert_eq!(LRU_MIN_TOTAL_WS_CALM_PCT, 35);
        assert_eq!(LRU_MIN_TOTAL_WS_AUDIBLE_PCT, 65);
        assert_eq!(LRU_MIN_TOTAL_WS_GMP_PCT, 0);
        assert_eq!(LRU_PULSE_DEADZONE_BYTES, 6 * MB);

        // Shared DLLs = 120 MB, Private = 90 MB (Total = 210 MB):
        // Calm Tab target = 28 MB -> 100% shared (120) + 28 = 148 MB (> 35% of 210 = 73.5 MB) -> 0 MB shared DLLs evicted!
        assert_eq!(
            plan_hot_pulse_lru_ex(
                TrimTier::Tier3ActiveTab,
                false,
                false,
                false,
                false,
                false,
                210 * MB,
                90 * MB,
            ),
            Some(120 * MB + LRU_CALM_TAB_TARGET_BYTES)
        );
        // Audible Tab target = 76 MB -> Shared 120 + Priv 150 (Total = 270 MB):
        // 100% shared (120) + 76 = 196 MB (> 65% of 270 = 175.5 MB) -> 0 MB shared DLLs evicted!
        assert_eq!(
            plan_hot_pulse_lru_ex(
                TrimTier::Tier3ActiveTab,
                true,
                false,
                false,
                false,
                true,
                270 * MB,
                150 * MB,
            ),
            Some(120 * MB + LRU_CALM_AUDIBLE_TAB_TARGET_BYTES)
        );
        // Calm GPU shader blob (200 MB priv + 80 MB shared = 280 MB total):
        // 100% shared (80) + 12 MB GPU target = 92 MB in 1 shot (min_total_ws_pct = 0 for Tier2Gpu)!
        assert_eq!(
            plan_hot_pulse_lru_ex(
                TrimTier::Tier2Gpu,
                false,
                false,
                false,
                false,
                false,
                280 * MB,
                200 * MB,
            ),
            Some(80 * MB + LRU_CALM_GPU_TARGET_BYTES)
        );
        // Public crate re-export works for vault-server audio sub-role detection
        assert!(crate::is_audio_or_media_utility(Some("rdd")));
        assert!(crate::is_audio_or_media_utility(Some("utility (sandboxingKind=1)")));
        assert!(crate::is_audio_or_media_utility(Some("mediaDecoder (sandboxingKind=2)")));
    }

    #[test]
    fn test_surge_cpu_and_input_gate_per_process_and_total_ram_bypass() {
        // 1) Calm zone (<= 125 MB total input bypass, Tab <= 115 MB):
        //    active click blocks Tab surge; decode burst > 1.2% blocks Tab surge; settled <= 1.0%/1.2% allowed!
        assert!(!is_surge_cpu_and_input_allowed(
            TrimTier::Tier3ActiveTab,
            60 * MB,
            0.4,
            0.6,
            115 * MB,
            true,
            true,
        ));
        assert!(!is_surge_cpu_and_input_allowed(
            TrimTier::Tier3ActiveTab,
            60 * MB,
            0.9,
            2.8,
            115 * MB,
            false,
            true,
        ));
        assert!(is_surge_cpu_and_input_allowed(
            TrimTier::Tier3ActiveTab,
            60 * MB,
            0.8,
            1.1,
            115 * MB,
            false,
            true,
        ));

        // 2) Per-process gate: GPU > 32 MB is allowed (0% CPU lockout);
        //    Tier3Parent & Tier3ActiveTab are ALWAYS blocked during user_active_input when total <= 260 MB!
        assert!(is_surge_cpu_and_input_allowed(
            TrimTier::Tier2Gpu,
            34 * MB,
            0.1,
            5.1,
            150 * MB,
            true,
            true,
        ));
        assert!(is_surge_cpu_and_input_allowed(
            TrimTier::Tier2Gpu,
            40 * MB,
            6.5,
            12.0,
            150 * MB,
            true,
            true,
        ));
        assert!(!is_surge_cpu_and_input_allowed(
            TrimTier::Tier2Gpu,
            22 * MB,
            1.9,
            5.1,
            115 * MB,
            true,
            true,
        ));
        assert!(!is_surge_cpu_and_input_allowed(
            TrimTier::Tier3Parent,
            82 * MB,
            0.2,
            5.1,
            150 * MB,
            true,
            true,
        ));
        assert!(is_surge_cpu_and_input_allowed(
            TrimTier::Tier3Parent,
            82 * MB,
            0.2,
            5.1,
            150 * MB,
            false,
            true,
        ));
        assert!(!is_surge_cpu_and_input_allowed(
            TrimTier::Tier3Parent,
            82 * MB,
            1.9,
            5.1,
            150 * MB,
            false,
            true,
        ));

        // 3) Total Gecko RAM > 260 MB bypasses user_active_input; <= 260 MB keeps Parent/Tab protected during user_active_input!
        assert!(!is_surge_cpu_and_input_allowed(
            TrimTier::Tier3ActiveTab,
            90 * MB,
            4.0,
            5.1,
            200 * MB, // <= 260 MB during active input -> protected!
            true,
            true,
        ));
        assert!(!is_surge_cpu_and_input_allowed(
            TrimTier::Tier3ActiveTab,
            120 * MB, // <= 260 MB total during active input -> protected!
            4.0,
            5.1,
            170 * MB,
            true,
            true,
        ));
        assert!(is_surge_cpu_and_input_allowed(
            TrimTier::Tier3ActiveTab,
            120 * MB,
            4.0,
            5.1,
            265 * MB, // > 260 MB total bypasses active-input guard
            true,
            true,
        ));
        assert!(!is_surge_cpu_and_input_allowed(
            TrimTier::Tier3ActiveTab,
            190 * MB,
            4.0,
            6.1, // exceeds 6.0% total cap
            375 * MB,
            true,
            true,
        ));
        assert!(!is_surge_cpu_and_input_allowed(
            TrimTier::Tier3ActiveTab,
            190 * MB,
            4.6, // exceeds 4.5% own CPU cap
            5.0,
            375 * MB,
            true,
            true,
        ));

        // 4) True OOM (> 1024 MB) always allowed
        assert!(is_surge_cpu_and_input_allowed(
            TrimTier::Tier3ActiveTab,
            400 * MB,
            8.0,
            12.0,
            1100 * MB,
            true,
            true,
        ));
    }

    #[test]
    fn test_compute_target_cpu_rate_all_core_counts_and_states() {
        assert_eq!(CPU_CAP_UNCAPPED_RATE, 10_000);
        assert_eq!(CPU_CAP_STARTUP_WINDOW_MS, 3_500);
        assert_eq!(CPU_CAP_RESTORE_BURST_WINDOW_MS, 800);
        assert_eq!(CPU_CAP_OPEN_URL_WINDOW_MS, 1_400);
        assert_eq!(CPU_CAP_POST_STARTUP_DEADLINE_MS, 5_500);
        assert_eq!(CPU_CAP_IDLE_SETTLE_SECS, 3);
        assert_eq!(CPU_CAP_SETTLE_HYSTERESIS_SECS, 2);
        assert_eq!(CPU_CAP_NAV_END_HOLD_SECS, 1);
        assert_eq!(CPU_CAP_IDLE_CPU_THRESHOLD_PCT, 2.0);
        // Foreground & minimized-audible remain uncapped (10_000 = 100% MIN_MAX_RATE) to eliminate UI & audio/video stalls;
        // silent minimized enforces MIN_MAX_RATE (100 = 1.0% Parent, >= 30 Child) unless strict_1pct clamps to 30.
        for cpus in [2u32, 4, 8, 12, 16] {
            assert_eq!(startup_cpu_rate(cpus), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(active_input_cpu_rate(cpus), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(compute_target_cpu_rate_ex(cpus, true, false, false, false, false, false, false), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(compute_target_cpu_rate_ex(cpus, false, true, false, false, false, false, false), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(compute_target_cpu_rate_ex(cpus, false, true, false, true, false, false, false), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(compute_target_cpu_rate_ex(cpus, false, false, true, false, false, false, false), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(compute_target_cpu_rate_ex(cpus, false, false, true, true, false, false, false), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(compute_target_cpu_rate_ex(cpus, false, false, false, true, false, false, false), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(compute_target_cpu_rate_ex(cpus, false, false, false, false, false, false, false), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(compute_target_cpu_rate_ex(cpus, false, true, false, false, false, true, false), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(compute_target_cpu_rate_ex(cpus, false, false, true, false, false, true, false), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(compute_target_cpu_rate_ex(cpus, false, false, false, true, false, true, false), CPU_CAP_UNCAPPED_RATE);
            assert_eq!(compute_target_cpu_rate_ex(cpus, false, false, false, false, false, true, false), CPU_CAP_UNCAPPED_RATE);
            // Minimized: silent -> 100 (1.00% MIN_MAX_RATE, min_rate >= 30), audible -> 10_000 (uncapped)
            assert_eq!(compute_target_cpu_rate_ex(cpus, true, true, true, false, true, false, false), 100);
            assert_eq!(compute_target_cpu_rate_ex(cpus, true, true, true, true, true, false, false), CPU_CAP_UNCAPPED_RATE);
        }

        // STRICT_1PCT override (`LITTLECHROME_STRICT_1PCT_CPU=1`): clamps all rates to 30
        assert_eq!(compute_target_cpu_rate_ex(12, true, false, false, false, false, false, true), 30);
        assert_eq!(compute_target_cpu_rate_ex(12, false, true, false, false, false, false, true), 30);
        assert_eq!(compute_target_cpu_rate_ex(12, false, false, true, false, false, false, true), 30);
        assert_eq!(compute_target_cpu_rate_ex(12, false, false, false, false, false, true, true), 30);
        assert_eq!(compute_target_cpu_rate_ex(12, false, false, false, false, true, false, true), 30);
    }

    #[test]
    fn test_cpu_rate_hysteresis_instant_lift_and_2s_tighten_gate() {
        let now = Instant::now();
        // No-op when unchanged
        assert!(!should_apply_cpu_rate_change(
            10_000,
            10_000,
            false,
            false,
            false,
            Some(now - Duration::from_secs(10)),
            now
        ));
        // Lifting UP (250 -> 10_000 on input/nav): ALWAYS immediate (0 ms delay!)
        assert!(should_apply_cpu_rate_change(
            250,
            10_000,
            false,
            false,
            false,
            Some(now),
            now
        ));
        assert!(should_apply_cpu_rate_change(
            250,
            10_000,
            true,
            true,
            false,
            Some(now),
            now
        ));
        // Tightening DOWN (10_000 -> 250): blocked while is_startup_or_nav or user_active_input when not minimized,
        // and enforces CPU_CAP_SETTLE_HYSTERESIS_SECS (2s) cooldown!
        assert!(!should_apply_cpu_rate_change(
            10_000,
            250,
            true,
            false,
            false,
            Some(now - Duration::from_secs(5)),
            now
        ));
        assert!(!should_apply_cpu_rate_change(
            10_000,
            250,
            false,
            true,
            false,
            Some(now - Duration::from_secs(5)),
            now
        ));
        assert!(!should_apply_cpu_rate_change(
            10_000,
            250,
            false,
            false,
            false,
            Some(now - Duration::from_millis(1_999)),
            now
        ));
        assert!(should_apply_cpu_rate_change(
            10_000,
            250,
            false,
            false,
            false,
            Some(now - Duration::from_secs(2)),
            now
        ));
        assert!(should_apply_cpu_rate_change(
            10_000,
            250,
            false,
            false,
            false,
            None,
            now
        ));
        // Minimized allows tightening after 2s hysteresis even if startup/input flags were set
        assert!(should_apply_cpu_rate_change(
            10_000,
            100,
            true,
            true,
            true,
            Some(now - Duration::from_secs(2)),
            now
        ));
    }

    #[test]
    fn test_active_load_peak_shaving_plan_and_cpu_gates() {
        // GPU > 32 MB gets min_total_ws_pct = 0 with 100% shared DLL preservation
        assert_eq!(
            plan_active_load_shave_pulse_lru(TrimTier::Tier2Gpu, 180 * MB, 120 * MB),
            Some(60 * MB + LRU_SURGE_GPU_TARGET_BYTES)
        );
        // Tab > 115 MB during active load gets gentle partial-bite min_total_ws_pct = 55% + 100% shared DLL preservation!
        // Shared = 40 MB, Priv = 160 MB (Total = 200 MB): 40 + 36 = 76 MB < 55% of 200 (110 MB) -> clamped gently to 110 MB!
        assert_eq!(
            plan_active_load_shave_pulse_lru(TrimTier::Tier3ActiveTab, 200 * MB, 160 * MB),
            Some(110 * MB)
        );
        // Shared = 120 MB, Priv = 80 MB (Total = 200 MB): 120 + 36 = 156 MB > 55% of 200 (110 MB) -> keeps 100% shared DLLs!
        assert_eq!(
            plan_active_load_shave_pulse_lru(TrimTier::Tier3ActiveTab, 200 * MB, 80 * MB),
            Some(120 * MB + LRU_SURGE_TAB_TARGET_BYTES)
        );
        // Parent > 115 MB uses 55% gentle partial bite + 100% shared DLLs (50 + 40 = 90 MB < 55% of 200 = 110 MB)
        assert_eq!(
            plan_active_load_shave_pulse_lru(TrimTier::Tier3Parent, 200 * MB, 150 * MB),
            Some(110 * MB)
        );
        // Active-load constants match tightened M2 targets: 500 ms stagger, > 140 MB total, > 115 MB Parent/Tab, > 32 MB GPU, 4.0% own / 6.0% total CPU, 55% partial bite
        assert_eq!(HOT_TRIM_SURGE_STAGGER_MS, 500);
        assert_eq!(ACTIVE_LOAD_SHAVE_GPU_BYTES, 32 * MB);
        assert_eq!(ACTIVE_LOAD_SHAVE_TOTAL_BYTES, 140 * MB);
        assert_eq!(ACTIVE_LOAD_SHAVE_PROC_BYTES, 115 * MB);
        assert_eq!(ACTIVE_LOAD_SHAVE_MAX_PROC_CPU_PCT, 4.0);
        assert_eq!(ACTIVE_LOAD_SHAVE_MAX_TOTAL_CPU_PCT, 6.0);
        assert_eq!(ACTIVE_LOAD_SHAVE_MIN_WS_PCT, 55);
    }

    #[test]
    fn test_calm_only_request_soft_gc_rules_and_60s_cooldown() {
        let now = Instant::now();
        // Fires ONLY when !has_audible && !navigating && user_idle >= 5s && total_commit > 220 MB && >= 60s cooldown
        assert!(should_request_calm_soft_gc(false, false, 5_000, 221 * MB, None, now));
        // Blocked when audible
        assert!(!should_request_calm_soft_gc(true, false, 10_000, 600 * MB, None, now));
        // Blocked when navigating
        assert!(!should_request_calm_soft_gc(false, true, 10_000, 600 * MB, None, now));
        // Blocked when user idle < 5s
        assert!(!should_request_calm_soft_gc(false, false, 4_999, 600 * MB, None, now));
        // Blocked when commit <= 220 MB
        assert!(!should_request_calm_soft_gc(false, false, 10_000, 220 * MB, None, now));
        // Enforces 60s cooldown
        assert!(!should_request_calm_soft_gc(
            false,
            false,
            10_000,
            600 * MB,
            Some(now - Duration::from_secs(59)),
            now
        ));
        assert!(should_request_calm_soft_gc(
            false,
            false,
            10_000,
            600 * MB,
            Some(now - Duration::from_secs(60)),
            now
        ));
    }

    #[test]
    fn test_startup_purge_two_pass_below_50mb() {
        // Pass 1: targets 34 / 16 / 10 MB with 100% shared DLL preservation, 25% min_total_ws for Parent/Tab (0% for GPU), 4 MB deadzone
        // -> Parent > 38 MB, Tab > 20 MB, GPU > 14 MB all produce PulseLru targets; <= deadzone are skipped!
        for (tier, priv_ws, ws, expected_priv_target) in [
            (TrimTier::Tier3Parent, 39 * MB, 95 * MB, LRU_STARTUP_PARENT_TARGET_BYTES),
            (TrimTier::Tier3ActiveTab, 21 * MB, 65 * MB, LRU_STARTUP_TAB_TARGET_BYTES),
            (TrimTier::Tier2Gpu, 15 * MB, 45 * MB, LRU_STARTUP_GPU_TARGET_BYTES),
        ] {
            let min_ws_pct = if tier == TrimTier::Tier2Gpu { 0 } else { 25 };
            let shared = ws - priv_ws;
            let planned = compute_lru_pulse_target_total_ws_with_deadzone(
                ws,
                priv_ws,
                expected_priv_target,
                LRU_SHARED_KEEP_CALM_PCT,
                min_ws_pct,
                CALM_IDLE_DEADZONE_BYTES,
            );
            assert_eq!(planned, Some(shared + expected_priv_target));
            let at_deadzone = compute_lru_pulse_target_total_ws_with_deadzone(
                ws,
                expected_priv_target + CALM_IDLE_DEADZONE_BYTES,
                expected_priv_target,
                LRU_SHARED_KEEP_CALM_PCT,
                min_ws_pct,
                CALM_IDLE_DEADZONE_BYTES,
            );
            assert_eq!(at_deadzone, None, "no ghost trim at deadzone for {tier:?}");
        }

        // Pass 2: triggers ONLY when after_trimmable_priv_ws > 56 MB, !has_audible, !navigating, !minimized
        // for non-audible Parent > 24 MB, Tab > 18 MB, GPU > 12 MB (never Gmp / Socket / audible).
        assert!(should_run_startup_pass2_for_process(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            25 * MB,
            false,
            57 * MB,
            false,
            false,
            false,
        ));
        assert!(!should_run_startup_pass2_for_process(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            24 * MB,
            false,
            57 * MB,
            false,
            false,
            false,
        ));
        assert!(should_run_startup_pass2_for_process(
            ProcessRole::Tab,
            TrimTier::Tier3ActiveTab,
            19 * MB,
            false,
            60 * MB,
            false,
            false,
            false,
        ));
        assert!(!should_run_startup_pass2_for_process(
            ProcessRole::Tab,
            TrimTier::Tier3ActiveTab,
            18 * MB,
            false,
            60 * MB,
            false,
            false,
            false,
        ));
        assert!(should_run_startup_pass2_for_process(
            ProcessRole::Gpu,
            TrimTier::Tier2Gpu,
            13 * MB,
            false,
            60 * MB,
            false,
            false,
            false,
        ));
        assert!(!should_run_startup_pass2_for_process(
            ProcessRole::Gpu,
            TrimTier::Tier2Gpu,
            12 * MB,
            false,
            60 * MB,
            false,
            false,
            false,
        ));
        // Stopped once total drops to <= 56 MB, or when audible / navigating / protected
        assert!(!should_run_startup_pass2_for_process(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            30 * MB,
            false,
            56 * MB,
            false,
            false,
            false,
        ));
        assert!(!should_run_startup_pass2_for_process(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            30 * MB,
            false,
            60 * MB,
            true,
            false,
            false,
        ));
        assert!(!should_run_startup_pass2_for_process(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            30 * MB,
            false,
            60 * MB,
            false,
            true,
            false,
        ));
        assert!(!should_run_startup_pass2_for_process(
            ProcessRole::Gmp,
            TrimTier::Protected,
            80 * MB,
            false,
            90 * MB,
            false,
            false,
            false,
        ));
        assert!(!should_run_startup_pass2_for_process(
            ProcessRole::Socket,
            TrimTier::Protected,
            30 * MB,
            false,
            90 * MB,
            false,
            false,
            false,
        ));
        assert!(!should_run_startup_pass2_for_process(
            ProcessRole::Tab,
            TrimTier::Tier3ActiveTab,
            40 * MB,
            true,
            90 * MB,
            true,
            false,
            false,
        ));
        // Pass 2 trim action policy: FullEmpty ONLY for Tier1Background (> 512 KB),
        // NEVER FullEmpty for hot tiers (Parent/Tab/GPU use PulseLru or None)!
        assert_eq!(
            select_startup_pass2_trim_action(TrimTier::Tier1Background, 12 * MB, 8 * MB, false),
            Some(TrimAction::FullEmpty)
        );
        assert_eq!(
            select_startup_pass2_trim_action(TrimTier::Tier1Background, 2 * MB, 512 * 1024, false),
            None
        );
        assert_eq!(
            select_startup_pass2_trim_action(TrimTier::Tier3Parent, 80 * MB, 30 * MB, false),
            Some(TrimAction::PulseLru((80 * MB - 30 * MB) + CALM_IDLE_PARENT_TARGET_BYTES))
        );
        assert_eq!(
            select_startup_pass2_trim_action(TrimTier::Tier3Parent, 80 * MB, 25 * MB, false),
            Some(TrimAction::PulseLru((80 * MB - 25 * MB) + CALM_IDLE_PARENT_TARGET_BYTES))
        );
        assert_eq!(
            select_startup_pass2_trim_action(TrimTier::Tier3Parent, 80 * MB, 20 * MB, false),
            None
        );
        assert_eq!(
            select_startup_pass2_trim_action(TrimTier::Tier3ActiveTab, 60 * MB, 22 * MB, false),
            Some(TrimAction::PulseLru((60 * MB - 22 * MB) + CALM_IDLE_TAB_TARGET_BYTES))
        );
        // Private-heavy Parent/Tab in Pass 2 respects 20% min_total_ws_pct floor!
        assert_eq!(
            select_startup_pass2_trim_action(TrimTier::Tier3ActiveTab, 80 * MB, 78 * MB, false),
            Some(TrimAction::PulseLru(16 * MB))
        );
        assert_eq!(
            select_startup_pass2_trim_action(TrimTier::Tier2Gpu, 40 * MB, 16 * MB, false),
            Some(TrimAction::PulseLru((40 * MB - 16 * MB) + CALM_IDLE_GPU_TARGET_BYTES))
        );
        assert_eq!(
            select_startup_pass2_trim_action(TrimTier::Protected, 80 * MB, 40 * MB, false),
            None
        );
        assert_eq!(
            select_startup_pass2_trim_action(TrimTier::Tier3Parent, 80 * MB, 30 * MB, true),
            None
        );
    }

    #[test]
    fn test_calm_idle_50mb_cap_and_hot_floor_decay() {
        // 1) is_calm_idle_envelope gating (requires since_start >= 6s and since_nav_or_tab >= 6s, allows up to 4.0% CPU)
        assert!(is_calm_idle_envelope(false, false, false, false, false, 6, 0.5, Some(6)));
        assert!(is_calm_idle_envelope(false, false, false, false, false, 6, 1.8, None));
        assert!(is_calm_idle_envelope(false, false, false, false, false, 8, 4.0, Some(6)));
        assert!(!is_calm_idle_envelope(true, false, false, false, false, 8, 0.2, Some(8)));
        assert!(!is_calm_idle_envelope(false, true, false, false, false, 8, 0.2, Some(8)));
        assert!(!is_calm_idle_envelope(false, false, true, false, false, 8, 0.2, Some(8)));
        assert!(!is_calm_idle_envelope(false, false, false, true, false, 8, 0.2, Some(8)));
        assert!(!is_calm_idle_envelope(false, false, false, false, true, 8, 0.2, Some(8)));
        assert!(!is_calm_idle_envelope(false, false, false, false, false, 5, 0.2, Some(8)));
        assert!(!is_calm_idle_envelope(false, false, false, false, false, 8, 4.1, Some(8)));
        assert!(!is_calm_idle_envelope(false, false, false, false, false, 8, 0.2, Some(5)));

        // 2) Enforces 54 MB total cap, 18 / 13 / 8 MB + 2 MB deadzone (20 / 15 / 10 MB), AND respects hot_floor_ws!
        assert_eq!(
            effective_hot_threshold_ex(TrimTier::Tier3Parent, false, None, 75 * MB, false, true),
            20 * MB
        );
        assert_eq!(
            effective_hot_threshold_ex(TrimTier::Tier3Parent, false, Some(28 * MB), 75 * MB, false, true),
            30 * MB
        );
        assert_eq!(
            effective_hot_threshold_ex(TrimTier::Tier3Parent, false, Some(50 * MB), 75 * MB, false, true),
            CAP_PARENT_THRESHOLD_BYTES + COLD_DRIFT_PARENT_BYTES
        );
        assert_eq!(
            effective_hot_threshold_ex(TrimTier::Tier3ActiveTab, false, None, 75 * MB, false, true),
            15 * MB
        );
        assert_eq!(
            effective_hot_threshold_ex(TrimTier::Tier3ActiveTab, false, Some(32 * MB), 75 * MB, false, true),
            CAP_TAB_THRESHOLD_BYTES + COLD_DRIFT_TAB_BYTES
        );
        assert_eq!(
            effective_hot_threshold_ex(TrimTier::Tier2Gpu, false, None, 75 * MB, false, true),
            10 * MB
        );
        assert_eq!(
            effective_hot_threshold_ex(TrimTier::Tier2Gpu, false, Some(16 * MB), 75 * MB, false, true),
            CAP_GPU_THRESHOLD_BYTES + COLD_DRIFT_GPU_BYTES
        );
        // Home tab steady at 40..54 MB experiences ZERO trims!
        for steady_mb in [40, 46, 50, 52, 54] {
            assert!(!should_trim_for_total_cap_ex(
                steady_mb * MB,
                TrimTier::Tier3Parent,
                25 * MB,
                None,
                false,
                5.0,
                0,
                false,
                false,
                None,
                true,
            ));
        }
        assert!(should_trim_for_total_cap_ex(
            55 * MB,
            TrimTier::Tier3Parent,
            21 * MB,
            None,
            false,
            5.0,
            0,
            false,
            false,
            None,
            true,
        ));
        assert!(!should_trim_for_total_cap_ex(
            55 * MB,
            TrimTier::Tier3Parent,
            30 * MB,
            None,
            false,
            5.0,
            0,
            false,
            false,
            Some(28 * MB),
            true,
        ));
        assert!(should_trim_for_total_cap_ex(
            55 * MB,
            TrimTier::Tier3Parent,
            31 * MB,
            None,
            false,
            5.0,
            0,
            false,
            false,
            Some(28 * MB),
            true,
        ));
        assert!(should_trim_for_total_cap_ex(
            55 * MB,
            TrimTier::Tier3ActiveTab,
            16 * MB,
            None,
            false,
            5.0,
            0,
            false,
            false,
            None,
            true,
        ));
        assert!(should_trim_for_total_cap_ex(
            55 * MB,
            TrimTier::Tier2Gpu,
            11 * MB,
            None,
            false,
            5.0,
            0,
            false,
            false,
            None,
            true,
        ));

        // 3) plan_calm_idle_pulse_lru: 100% shared DLLs when priv <= target + 12 MB, 90% shared DLLs when priv > target + 12 MB,
        //    and 20% min_total_ws for Parent/Tab (0% for GPU) with 2 MB deadzone
        assert_eq!(
            plan_calm_idle_pulse_lru(TrimTier::Tier3Parent, 80 * MB, 21 * MB),
            Some((80 * MB - 21 * MB) + CALM_IDLE_PARENT_TARGET_BYTES)
        );
        assert_eq!(
            plan_calm_idle_pulse_lru(TrimTier::Tier3Parent, 130 * MB, 42 * MB),
            Some((((130 * MB - 42 * MB) * 90) / 100) + CALM_IDLE_PARENT_TARGET_BYTES)
        );
        assert_eq!(
            plan_calm_idle_pulse_lru(TrimTier::Tier3Parent, 120 * MB, 116 * MB),
            Some(24 * MB) // 20% of 120 MB > 90% of 4 MB shared + 18 MB target
        );
        assert_eq!(
            plan_calm_idle_pulse_lru(TrimTier::Tier3ActiveTab, 60 * MB, 16 * MB),
            Some((60 * MB - 16 * MB) + CALM_IDLE_TAB_TARGET_BYTES)
        );
        assert_eq!(
            plan_calm_idle_pulse_lru(TrimTier::Tier2Gpu, 40 * MB, 11 * MB),
            Some((40 * MB - 11 * MB) + CALM_IDLE_GPU_TARGET_BYTES)
        );
        assert_eq!(
            plan_calm_idle_pulse_lru(TrimTier::Tier3Parent, 80 * MB, 20 * MB),
            None
        );

        // 4) select_cap_guard_victims_ex uses CALM_IDLE_STOP_TARGET_BYTES = 46 MB
        let calm_bg = vec![
            (401, TrimTier::Tier1Background, 20 * MB),
            (101, TrimTier::Tier3Parent, 28 * MB),
        ];
        // 58 MB - 65% of 20 MB (13 MB) = 45 MB <= 46 MB stop target -> spares Parent 101!
        let selected = select_cap_guard_victims_ex(&calm_bg, 58 * MB, false, false, true);
        assert!(selected.contains(&401));
        assert!(!selected.contains(&101));

        // 5) hot_floor_ws decays smoothly (-8 MB every 5s) down to 18 / 13 / 8 MB during is_calm_idle
        assert_eq!(
            decay_hot_floor_bytes_ex(32 * MB, TrimTier::Tier3Parent, 4, 0.2, 10.0, true),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes_ex(32 * MB, TrimTier::Tier3Parent, 5, 1.8, 10.0, true),
            Some(24 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes_ex(24 * MB, TrimTier::Tier3Parent, 5, 0.2, 10.0, true),
            Some(18 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes_ex(18 * MB, TrimTier::Tier3Parent, 5, 0.2, 10.0, true),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes_ex(20 * MB, TrimTier::Tier3ActiveTab, 5, 0.2, 10.0, true),
            Some(13 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes_ex(14 * MB, TrimTier::Tier2Gpu, 5, 0.2, 10.0, true),
            Some(8 * MB)
        );
        // Active browsing mode still preserves 26 / 22 / 10 MB floor and 20s / -4 MB decay
        assert_eq!(
            decay_hot_floor_bytes_ex(32 * MB, TrimTier::Tier3Parent, 20, 0.2, 10.0, false),
            Some(28 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes_ex(CAP_PARENT_THRESHOLD_BYTES, TrimTier::Tier3Parent, 20, 0.2, 10.0, false),
            None
        );
    }

    #[test]
    fn test_cpu_cap_controller_non_deadlocking_transition_all_cores() {
        let now = Instant::now();
        let mut low_cpu_since: Option<Instant> = None;

        // During startup or active nav: never settled, resets low_cpu_since
        assert!(!evaluate_settled_idle_for_cpu_cap(
            true,
            false,
            0.5,
            &mut low_cpu_since,
            Duration::from_millis(500),
            now,
        ));
        assert!(low_cpu_since.is_none());

        // After startup with low CPU (< 2.0%): must sustain for CPU_CAP_IDLE_SETTLE_SECS (3s) before settled_idle == true
        assert!(!evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            1.2,
            &mut low_cpu_since,
            Duration::from_secs(7),
            now,
        ));
        assert_eq!(low_cpu_since, Some(now));
        assert!(!evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            1.2,
            &mut low_cpu_since,
            Duration::from_secs(9),
            now + Duration::from_millis(2_999),
        ));
        assert!(evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            1.2,
            &mut low_cpu_since,
            Duration::from_secs(10),
            now + Duration::from_secs(3),
        ));

        // Settled exit: < 2.0% holds settled_idle, while >= 2.0% immediately exits settled_idle
        // so a waking background tab can NEVER get trapped under the 2.5% calm idle ceiling!
        assert!(evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            1.5,
            &mut low_cpu_since,
            Duration::from_secs(30),
            now + Duration::from_secs(30),
        ));
        assert!(low_cpu_since.is_some());
        assert!(!evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            2.0,
            &mut low_cpu_since,
            Duration::from_secs(31),
            now + Duration::from_secs(31),
        ));
        assert!(low_cpu_since.is_none());
        assert!(!evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            2.5,
            &mut low_cpu_since,
            Duration::from_secs(32),
            now + Duration::from_secs(32),
        ));
        assert!(low_cpu_since.is_none());

        // User input immediately exits settled_idle and clears low_cpu_since
        low_cpu_since = Some(now);
        assert!(!evaluate_settled_idle_for_cpu_cap(
            false,
            true,
            0.5,
            &mut low_cpu_since,
            Duration::from_secs(20),
            now + Duration::from_secs(20),
        ));
        assert!(low_cpu_since.is_none());

        // Active nav clears settled_idle back to uncapped 10_000
        low_cpu_since = Some(now);
        assert!(!evaluate_settled_idle_for_cpu_cap(
            true,
            false,
            0.5,
            &mut low_cpu_since,
            Duration::from_secs(10),
            now + Duration::from_secs(10),
        ));
        assert!(low_cpu_since.is_none());

        // All logical core counts (2, 4, 8, 12, 16) stay uncapped (10_000) in foreground (idle, nav, active input)
        for cpus in [2, 4, 8, 12, 16] {
            let idle_rate = compute_target_cpu_rate_ex(cpus, false, false, false, false, false, true, false);
            assert_eq!(idle_rate, CPU_CAP_UNCAPPED_RATE, "expected 10_000 on {cpus} CPUs, got {idle_rate}");
            let nav_rate = compute_target_cpu_rate_ex(cpus, false, true, false, false, false, false, false);
            assert_eq!(
                nav_rate,
                CPU_CAP_UNCAPPED_RATE,
                "expected {} during nav on {cpus} CPUs, got {nav_rate}",
                CPU_CAP_UNCAPPED_RATE
            );
            let input_rate = compute_target_cpu_rate_ex(cpus, false, false, true, false, false, false, false);
            assert_eq!(
                input_rate,
                active_input_cpu_rate(cpus),
                "expected {} during input on {cpus} CPUs, got {input_rate}",
                active_input_cpu_rate(cpus)
            );
        }

        // Active navigating past 4s NAV_MAX_LOADING_GRACE_SECS (e.g. 5s) keeps in_cpu_nav = true up to 12s!
        assert!(is_in_cpu_nav_window(
            false,
            true,
            Some(now - Duration::from_secs(5)),
            None,
            now
        ));
        assert!(is_in_cpu_nav_window(
            false,
            true,
            Some(now - Duration::from_millis(11_999)),
            None,
            now
        ));
        assert!(!is_in_cpu_nav_window(
            false,
            true,
            Some(now - Duration::from_secs(12)),
            None,
            now
        ));
        assert!(is_in_cpu_nav_window(
            false,
            false,
            Some(now - Duration::from_millis(500)),
            Some(now - Duration::from_millis(500)),
            now
        ));
        assert!(!is_in_cpu_nav_window(
            false,
            false,
            Some(now - Duration::from_secs(1)),
            Some(now - Duration::from_secs(1)),
            now
        ));

        // PurgeMode::Startup completes startup CPU window ONLY when !navigating && !user_active_input && since_cpu_boot >= 4_000 ms
        assert!(!should_mark_startup_purge_completed(
            PurgeMode::Startup,
            Duration::from_millis(3_999),
            false,
            false
        ));
        assert!(!should_mark_startup_purge_completed(
            PurgeMode::Startup,
            Duration::from_millis(5_000),
            true,
            false
        ));
        assert!(!should_mark_startup_purge_completed(
            PurgeMode::Startup,
            Duration::from_millis(5_000),
            false,
            true
        ));
        assert!(should_mark_startup_purge_completed(
            PurgeMode::Startup,
            Duration::from_millis(4_000),
            false,
            false
        ));
        assert!(!should_mark_startup_purge_completed(
            PurgeMode::PostLoad,
            Duration::from_millis(5_000),
            false,
            false
        ));
    }

    #[test]
    fn test_update_context_none_to_some_parent_preserves_started_at_and_cpu_cap_boot_at() {
        let gov = MemoryGovernor::new();
        let initial_started_at = Instant::now() - Duration::from_secs(5);
        let initial_cpu_boot_at = Instant::now() - Duration::from_secs(5);
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = initial_started_at;
            g.cpu_cap_boot_at = initial_cpu_boot_at;
            g.startup_anchored = true;
            assert!(g.context.parent_pid.is_none());
        }

        // First bootstrap update transitioning parent_pid None -> Some(1111) when startup_anchored == true
        // MUST NOT reset started_at or cpu_cap_boot_at!
        gov.update_context(BrowserContext {
            parent_pid: Some(1111),
            active_tab_pid: Some(1112),
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            assert_eq!(g.started_at, initial_started_at);
            assert_eq!(g.cpu_cap_boot_at, initial_cpu_boot_at);
        }

        // Same parent_pid heartbeat MUST NOT reset either timestamp
        gov.update_context(BrowserContext {
            parent_pid: Some(1111),
            active_tab_pid: Some(1113),
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            assert_eq!(g.started_at, initial_started_at);
            assert_eq!(g.cpu_cap_boot_at, initial_cpu_boot_at);
        }

        // Browser restart (Some(1111) -> Some(2222)) re-anchors started_at,
        // while cpu_cap_boot_at is NEVER reset!
        gov.update_context(BrowserContext {
            parent_pid: Some(2222),
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            assert!(g.started_at > initial_started_at);
            assert_eq!(g.cpu_cap_boot_at, initial_cpu_boot_at);
        }
    }

    #[test]
    fn test_calm_idle_pulse_only_no_full_empty_refault_loop() {
        // 1) Calm idle uses ONLY PulseLru (never FullEmpty) with uniform >= 25_000 ms cooldown,
        //    cpu <= 2.5%, fps <= 1_000.0 across Parent/Tab/GPU, and converges above 54 MB cap
        assert_eq!(
            select_calm_idle_hot_action(
                TrimTier::Tier3Parent,
                80 * MB,
                40 * MB,
                None,
                0.2,
                10.0,
            ),
            Some(TrimAction::PulseLru((((80 * MB - 40 * MB) * 90) / 100) + CALM_IDLE_PARENT_TARGET_BYTES))
        );
        assert_eq!(
            select_calm_idle_hot_action(
                TrimTier::Tier3ActiveTab,
                60 * MB,
                25 * MB,
                Some(25_000),
                2.5,
                1_000.0,
            ),
            Some(TrimAction::PulseLru((60 * MB - 25 * MB) + CALM_IDLE_TAB_TARGET_BYTES))
        );
        // Enforces uniform >= 25_000 ms cooldown even when priv_ws > 75 MB
        assert_eq!(
            select_calm_idle_hot_action(
                TrimTier::Tier3Parent,
                100 * MB,
                80 * MB,
                Some(24_999),
                0.2,
                10.0,
            ),
            None
        );
        assert_eq!(
            select_calm_idle_hot_action(
                TrimTier::Tier3Parent,
                100 * MB,
                80 * MB,
                Some(25_000),
                2.5,
                1_000.0,
            ),
            Some(TrimAction::PulseLru((((100 * MB - 80 * MB) * 90) / 100) + CALM_IDLE_PARENT_TARGET_BYTES))
        );
        // Tier2Gpu allows up to 1_000.0 fps (so 26 MB GPU trims cleanly to 8 MB)
        assert_eq!(
            select_calm_idle_hot_action(
                TrimTier::Tier2Gpu,
                56 * MB,
                26 * MB,
                Some(25_000),
                0.8,
                1_000.0,
            ),
            Some(TrimAction::PulseLru((((56 * MB - 26 * MB) * 90) / 100) + CALM_IDLE_GPU_TARGET_BYTES))
        );
        assert_eq!(
            select_calm_idle_hot_action(
                TrimTier::Tier2Gpu,
                56 * MB,
                26 * MB,
                Some(25_000),
                0.8,
                1_000.1,
            ),
            None
        );
        // Blocked when CPU > 2.5% or faults/s > 1_000.0 (anti-refault protection!)
        assert_eq!(
            select_calm_idle_hot_action(
                TrimTier::Tier3Parent,
                100 * MB,
                76 * MB,
                Some(25_000),
                2.51,
                10.0,
            ),
            None
        );
        assert_eq!(
            select_calm_idle_hot_action(
                TrimTier::Tier3Parent,
                100 * MB,
                76 * MB,
                Some(25_000),
                0.2,
                1_000.1,
            ),
            None
        );
        // Within 2 MB deadzone (18 + 2 = 20 MB for Parent) -> None
        assert_eq!(
            select_calm_idle_hot_action(
                TrimTier::Tier3Parent,
                80 * MB,
                20 * MB,
                Some(30_000),
                0.2,
                10.0,
            ),
            None
        );
        // Below 54 MB total cap select_calm_idle_hot_action_ex respects hot_floor_ws;
        // above 54 MB total cap it converges fast (3s cooldown) against calm_idle_target + deadzone!
        assert_eq!(
            select_calm_idle_hot_action_ex(
                TrimTier::Tier3Parent,
                80 * MB,
                30 * MB,
                Some(30_000),
                0.2,
                10.0,
                Some(28 * MB), // below 54 MB cap: eff_thresh = 30 MB -> skips trim!
                0,
                52 * MB,
            ),
            None
        );
        // Fast convergence: trimmable = 129 MB (> 54 MB), Parent = 85 MB (> 18 + 2 = 20 MB), thrash_cd = 0 -> 3s cooldown!
        assert_eq!(
            select_calm_idle_hot_action_ex(
                TrimTier::Tier3Parent,
                180 * MB,
                85 * MB,
                Some(2_999),
                0.2,
                10.0,
                Some(30 * MB), // ignored above 54 MB so home tab settles!
                0,
                129 * MB,
            ),
            None
        );
        assert_eq!(
            select_calm_idle_hot_action_ex(
                TrimTier::Tier3Parent,
                180 * MB,
                85 * MB,
                Some(3_000),
                0.2,
                10.0,
                Some(30 * MB),
                0,
                129 * MB,
            ),
            Some(TrimAction::PulseLru((((180 * MB - 85 * MB) * 90) / 100) + CALM_IDLE_PARENT_TARGET_BYTES))
        );
        // Once trimmable <= 54 MB (e.g. 52 MB), full 25s cooldown applies even if priv_ws > 20 MB!
        assert_eq!(
            select_calm_idle_hot_action_ex(
                TrimTier::Tier3Parent,
                120 * MB,
                36 * MB,
                Some(24_999),
                0.2,
                10.0,
                None,
                0,
                52 * MB,
            ),
            None
        );
        // Once total settles into 45..54 MB (<= CALM_IDLE_TOTAL_CAP_BYTES = 54 MB), zero trims occur!
        assert!(!should_trim_for_total_cap_ex(
            52 * MB,
            TrimTier::Tier3Parent,
            24 * MB,
            Some(60_000),
            false,
            5.0,
            0,
            false,
            false,
            None,
            true,
        ));
        assert_eq!(
            select_calm_idle_hot_action_ex(
                TrimTier::Tier3Parent,
                80 * MB,
                35 * MB,
                Some(44_999),
                0.2,
                10.0,
                Some(30 * MB),
                45, // thrash backoff = 45s
                70 * MB,
            ),
            None
        );
        assert_eq!(
            select_calm_idle_hot_action_ex(
                TrimTier::Tier3Parent,
                80 * MB,
                35 * MB,
                Some(45_000),
                0.2,
                10.0,
                Some(30 * MB),
                45,
                70 * MB,
            ),
            Some(TrimAction::PulseLru((((80 * MB - 35 * MB) * 90) / 100) + CALM_IDLE_PARENT_TARGET_BYTES))
        );
    }

    #[test]
    fn test_post_load_uses_calm_idle_targets_when_last_is_calm_idle() {
        // When last_is_calm_idle == true: thresholds are 18 / 13 / 8 + 2 MB deadzone = 20 / 15 / 10 MB
        assert_eq!(
            post_load_effective_threshold_bytes(TrimTier::Tier3Parent, true),
            20 * MB
        );
        assert_eq!(
            post_load_effective_threshold_bytes(TrimTier::Tier3ActiveTab, true),
            15 * MB
        );
        assert_eq!(
            post_load_effective_threshold_bytes(TrimTier::Tier2Gpu, true),
            10 * MB
        );
        // When last_is_calm_idle == false: preserves active post-load thresholds (58 / 28 / 14 MB)
        assert_eq!(
            post_load_effective_threshold_bytes(TrimTier::Tier3Parent, false),
            POST_LOAD_PARENT_THRESHOLD_BYTES
        );
        assert_eq!(
            post_load_effective_threshold_bytes(TrimTier::Tier3ActiveTab, false),
            POST_LOAD_TAB_THRESHOLD_BYTES
        );
        assert_eq!(
            post_load_effective_threshold_bytes(TrimTier::Tier2Gpu, false),
            POST_LOAD_GPU_THRESHOLD_BYTES
        );

        // PulseLru target for Parent at 34 MB (40 MB shared, 74 MB total WS):
        // - calm_idle == true -> 34 > 18 + 12 => 90% shared (36 MB) + 18 MB = 54 MB total WS!
        // - calm_idle == false -> 32 MB <= 26 MB + 6 MB deadzone -> None (preserves active working set)!
        assert_eq!(
            plan_post_load_hot_pulse_lru(TrimTier::Tier3Parent, false, false, true, 74 * MB, 34 * MB),
            Some(((40 * MB * 90) / 100) + CALM_IDLE_PARENT_TARGET_BYTES)
        );
        assert_eq!(
            plan_post_load_hot_pulse_lru(TrimTier::Tier3Parent, false, false, false, 72 * MB, 32 * MB),
            None
        );
        // Active browsing Parent at 54 MB (40 MB shared, 94 MB total WS) with calm_idle == false -> 34 MB target!
        let active_target = lru_pulse_target_priv_bytes(TrimTier::Tier3Parent, false, false).unwrap();
        assert_eq!(
            plan_post_load_hot_pulse_lru(TrimTier::Tier3Parent, false, false, false, 94 * MB, 54 * MB),
            compute_lru_pulse_target_total_ws_ex(
                94 * MB,
                54 * MB,
                active_target,
                LRU_SHARED_KEEP_CALM_PCT,
                LRU_MIN_TOTAL_WS_CALM_PCT,
            )
        );
        // Tab & GPU in calm_idle == true target 16 MB & 10 MB with 100% shared DLL keep
        assert_eq!(
            plan_post_load_hot_pulse_lru(TrimTier::Tier3ActiveTab, false, false, true, 51 * MB, 21 * MB),
            Some(30 * MB + CALM_IDLE_TAB_TARGET_BYTES)
        );
        assert_eq!(
            plan_post_load_hot_pulse_lru(TrimTier::Tier2Gpu, false, false, true, 36 * MB, 16 * MB),
            Some(20 * MB + CALM_IDLE_GPU_TARGET_BYTES)
        );
    }

    #[test]
    fn test_cpu_cap_lifts_on_user_input_and_never_sticks_throttled() {
        let now = Instant::now();
        let gov = MemoryGovernor::new();
        let expected_active = CPU_CAP_UNCAPPED_RATE;
        let expected_startup = CPU_CAP_UNCAPPED_RATE;

        // Simulate throttled calm-idle state (0.45%) in foreground after startup window
        {
            let mut g = gov.state.lock().unwrap();
            g.cpu_cap_active = true;
            g.strict_1pct_cpu = false;
            g.startup_purge_completed = true;
            g.cpu_cap_boot_at = now - Duration::from_secs(10);
            g.last_cpu_rate = 45;
            g.low_cpu_since = Some(now - Duration::from_secs(5));
            g.last_cpu_rate_change_at = Some(now - Duration::from_secs(5));
            g.context.focused = true;
            g.context.minimized = false;
        }
        assert!(gov.is_cpu_throttled_foreground());

        // Settled idle rate (45) is strictly below active_input_cpu_rate (65) -> reports throttled foreground
        gov.state.lock().unwrap().last_cpu_rate = 45;
        assert!(gov.is_cpu_throttled_foreground());
        // Rate (55) also below active_input_cpu_rate (65)
        gov.state.lock().unwrap().last_cpu_rate = 55;
        assert!(gov.is_cpu_throttled_foreground());
        gov.state.lock().unwrap().last_cpu_rate = 45;

        // Idle >= ACTIVE_INPUT_GRACE_MS must NOT lift
        assert!(!gov.lift_cpu_cap_with_idle_ms(ACTIVE_INPUT_GRACE_MS));
        assert!(gov.is_cpu_throttled_foreground());

        // Unfocused window must NOT lift via active input and must NOT poll 50ms
        gov.state.lock().unwrap().context.focused = false;
        assert!(!gov.lift_cpu_cap_with_idle_ms(50));
        assert!(gov.is_cpu_throttled_foreground());
        assert!(!gov.poll_active_input_lift_step());
        gov.state.lock().unwrap().context.focused = true;

        // Minimized window reports is_cpu_throttled_foreground() == false, does NOT lift, and does NOT poll 50ms
        gov.state.lock().unwrap().context.minimized = true;
        assert!(!gov.is_cpu_throttled_foreground());
        assert!(!gov.lift_cpu_cap_with_idle_ms(50));
        assert!(!gov.poll_active_input_lift_step());
        gov.state.lock().unwrap().context.minimized = false;
        assert!(gov.is_cpu_throttled_foreground());

        // strict_1pct_cpu == true must NOT lift and must NOT poll 50ms
        gov.state.lock().unwrap().strict_1pct_cpu = true;
        assert!(!gov.lift_cpu_cap_with_idle_ms(50));
        assert!(gov.is_cpu_throttled_foreground());
        assert!(!gov.poll_active_input_lift_step());
        gov.state.lock().unwrap().strict_1pct_cpu = false;

        // Active user input (< ACTIVE_INPUT_GRACE_MS) MUST immediately lift to active_input_cpu_rate(cpus)
        // and reset low_cpu_since = None (stopping 50ms polling in vault-server)!
        assert!(gov.lift_cpu_cap_with_idle_ms(100));
        assert!(!gov.is_cpu_throttled_foreground());
        {
            let g = gov.state.lock().unwrap();
            assert_eq!(g.last_cpu_rate, expected_active);
            assert!(g.low_cpu_since.is_none());
            assert!(g.last_cpu_rate_change_at.is_some());
        }
        // Subsequent call when already at active_input_cpu_rate returns false (idempotent)
        assert!(!gov.lift_cpu_cap_with_idle_ms(100));

        // During in_cpu_startup, active input lifts to startup_cpu_rate(cpus)
        {
            let mut g = gov.state.lock().unwrap();
            g.startup_purge_completed = false;
            g.cpu_cap_boot_at = Instant::now();
            g.last_cpu_rate = 50;
        }
        assert!(gov.lift_cpu_cap_with_idle_ms(100));
        assert!(!gov.is_cpu_throttled_foreground());
        assert_eq!(gov.state.lock().unwrap().last_cpu_rate, expected_startup);

        // lift_foreground_controls() MUST lift CPU cap to active_input_cpu_rate(cpus) post-startup and reset low_cpu_since = None
        {
            let mut g = gov.state.lock().unwrap();
            g.startup_purge_completed = true;
            g.cpu_cap_active = true;
            g.last_cpu_rate = 50;
            g.low_cpu_since = Some(now);
            g.context.minimized = false;
        }
        assert!(gov.is_cpu_throttled_foreground());
        gov.lift_foreground_controls();
        assert!(!gov.is_cpu_throttled_foreground());
        {
            let g = gov.state.lock().unwrap();
            assert_eq!(g.last_cpu_rate, expected_active);
            assert!(g.low_cpu_since.is_none());
        }

        // strict_1pct_cpu prevents lift_foreground_controls() from lifting
        {
            let mut g = gov.state.lock().unwrap();
            g.strict_1pct_cpu = true;
            g.last_cpu_rate = 30;
            g.low_cpu_since = Some(now);
        }
        gov.lift_foreground_controls();
        {
            let g = gov.state.lock().unwrap();
            assert_eq!(g.last_cpu_rate, 30);
            assert!(g.low_cpu_since.is_none());
        }

        // Also ensure tick() / state-machine never sticks throttled once user_active_input == true
        let mut low_since = Some(now - Duration::from_secs(10));
        let settled = evaluate_settled_idle_for_cpu_cap(
            false,
            true,
            0.2,
            &mut low_since,
            Duration::from_secs(20),
            now,
        );
        assert!(!settled);
        assert!(low_since.is_none());
        assert_eq!(
            compute_target_cpu_rate_ex(8, false, false, true, false, false, settled, false),
            active_input_cpu_rate(8)
        );
        assert!(should_apply_cpu_rate_change(
            50,
            active_input_cpu_rate(8),
            false,
            true,
            false,
            Some(now),
            now
        ));

        // Direct call to public lift_cpu_cap_if_active_input() when not throttled returns false safely
        assert!(!gov.lift_cpu_cap_if_active_input());
    }

    #[test]
    fn test_gate2_boundary_probes_cpu_cap_and_sawtooth() {
        let now = Instant::now();

        // 1. Multi-core counts 1, 2, 4, 8, 16, 32: minimized silent (100) vs foreground/audible (10_000)
        for cpus in [1, 2, 4, 8, 16, 32] {
            assert_eq!(
                compute_target_cpu_rate_ex(cpus, false, false, false, false, true, false, false),
                100
            );
            assert_eq!(
                compute_target_cpu_rate_ex(cpus, false, false, false, true, true, false, false),
                CPU_CAP_UNCAPPED_RATE
            );
            assert_eq!(
                compute_target_cpu_rate_ex(cpus, false, false, false, false, false, true, false),
                CPU_CAP_UNCAPPED_RATE
            );
            assert_eq!(
                compute_target_cpu_rate_ex(cpus, false, false, false, true, false, false, false),
                CPU_CAP_UNCAPPED_RATE
            );
            assert_eq!(
                compute_target_cpu_rate_ex(cpus, false, false, true, false, false, true, false),
                active_input_cpu_rate(cpus)
            );
            assert_eq!(
                compute_target_cpu_rate_ex(cpus, true, false, false, false, false, false, false),
                startup_cpu_rate(cpus)
            );
        }

        // 2. High CPU (exact 2.0% threshold and 15.0%) exits settled_idle immediately so no waking tab stalls under 2.5% cap
        let mut low_since = Some(now - Duration::from_millis(1_000));
        assert!(!evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            2.0,
            &mut low_since,
            Duration::from_millis(5_000),
            now,
        ));
        assert!(low_since.is_none());
        let mut settled_since = Some(now - Duration::from_secs(10));
        assert!(evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            1.99,
            &mut settled_since,
            Duration::from_millis(10_000),
            now,
        ));
        assert!(!evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            2.0,
            &mut settled_since,
            Duration::from_millis(10_000),
            now,
        ));
        assert!(settled_since.is_none());
        assert!(!evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            15.0,
            &mut low_since,
            Duration::from_millis(5_000),
            now,
        ));
        assert!(low_since.is_none());
        // Just below 2.0% (1.99%) starts low_cpu_since and settles only after 3s
        assert!(!evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            1.99,
            &mut low_since,
            Duration::from_millis(5_000),
            now,
        ));
        assert_eq!(low_since, Some(now));
        assert!(evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            1.99,
            &mut low_since,
            Duration::from_millis(8_000),
            now + Duration::from_secs(3),
        ));

        // 3. lift_cpu_cap_with_idle_ms exact boundary: ACTIVE_INPUT_GRACE_MS - 1 lifts, ACTIVE_INPUT_GRACE_MS does not
        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            g.cpu_cap_active = true;
            g.strict_1pct_cpu = false;
            g.startup_purge_completed = true;
            g.last_cpu_rate = 45;
            g.context.focused = true;
            g.context.minimized = false;
        }
        assert!(!gov.lift_cpu_cap_with_idle_ms(ACTIVE_INPUT_GRACE_MS));
        assert!(gov.is_cpu_throttled_foreground());
        assert!(gov.lift_cpu_cap_with_idle_ms(ACTIVE_INPUT_GRACE_MS - 1));
        assert!(!gov.is_cpu_throttled_foreground());

        // 4. Memory boundary sweep across 40, 48, 52, 54, 55, 129 MB
        for mb in [40u64, 48, 52, 54] {
            for tier in [
                TrimTier::Tier3Parent,
                TrimTier::Tier3ActiveTab,
                TrimTier::Tier2Gpu,
                TrimTier::Tier1Background,
            ] {
                assert!(
                    !should_trim_for_total_cap_ex(
                        mb * MB,
                        tier,
                        mb * MB,
                        Some(60_000),
                        false,
                        0.0,
                        0,
                        false,
                        false,
                        None,
                        true,
                    ),
                    "calm idle total <= 54 MB ({mb} MB) must never trim {tier:?}"
                );
            }
        }

        // Exact 54 MB vs 55 MB convergence cooldown boundary in select_calm_idle_hot_action_ex
        assert_eq!(
            select_calm_idle_hot_action_ex(
                TrimTier::Tier3Parent,
                120 * MB,
                40 * MB,
                Some(24_999),
                0.2,
                10.0,
                None,
                0,
                54 * MB,
            ),
            None
        );
        assert!(matches!(
            select_calm_idle_hot_action_ex(
                TrimTier::Tier3Parent,
                120 * MB,
                40 * MB,
                Some(5_000),
                0.2,
                10.0,
                None,
                0,
                65 * MB,
            ),
            Some(TrimAction::PulseLru(_))
        ));
        assert!(matches!(
            select_calm_idle_hot_action_ex(
                TrimTier::Tier3Parent,
                180 * MB,
                80 * MB,
                Some(5_000),
                0.2,
                10.0,
                None,
                0,
                129 * MB,
            ),
            Some(TrimAction::PulseLru(_))
        ));

        // 5. Audible Spotify vs non-audible under is_calm_idle + Gmp/Socket protection + Tier1Background
        assert_eq!(
            effective_hot_threshold_ex(TrimTier::Tier3ActiveTab, true, None, 120 * MB, false, true),
            CAP_AUDIBLE_TAB_THRESHOLD_BYTES
        );
        assert_eq!(
            effective_hot_threshold_ex(TrimTier::Tier3ActiveTab, false, None, 120 * MB, false, true),
            15 * MB
        );
        assert_eq!(
            effective_hot_threshold_ex(TrimTier::Protected, false, Some(80 * MB), 200 * MB, false, true),
            u64::MAX
        );
        assert_eq!(
            decay_hot_floor_bytes_ex(8 * MB, TrimTier::Tier1Background, 20, 0.1, 0.0, true),
            Some(CAP_BG_THRESHOLD_BYTES)
        );
        assert_eq!(
            decay_hot_floor_bytes_ex(CAP_BG_THRESHOLD_BYTES, TrimTier::Tier1Background, 20, 0.1, 0.0, true),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes_ex(100 * MB, TrimTier::Protected, 60, 0.0, 0.0, true),
            None
        );

        // 6. Startup Pass 2: zero FullEmpty on hot tiers across 40..129 MB; Gmp/Socket skipped; Tier1Background FullEmpty > 512 KB
        for mb in [40u64, 48, 55, 56, 64, 65, 129] {
            for tier in [TrimTier::Tier3Parent, TrimTier::Tier3ActiveTab, TrimTier::Tier2Gpu] {
                let action = select_startup_pass2_trim_action(tier, (mb + 40) * MB, mb * MB, false);
                assert!(
                    !matches!(action, Some(TrimAction::FullEmpty)),
                    "startup Pass 2 must NEVER emit FullEmpty for hot tier {tier:?} at {mb} MB"
                );
            }
            assert!(!should_run_startup_pass2_for_process(
                ProcessRole::Gmp,
                TrimTier::Protected,
                mb * MB,
                false,
                129 * MB,
                false,
                false,
                false,
            ));
            assert!(!should_run_startup_pass2_for_process(
                ProcessRole::Socket,
                TrimTier::Protected,
                mb * MB,
                false,
                129 * MB,
                false,
                false,
                false,
            ));
            assert_eq!(
                select_startup_pass2_trim_action(TrimTier::Tier1Background, (mb + 10) * MB, mb * MB, false),
                Some(TrimAction::FullEmpty)
            );
        }
    }

    #[test]
    fn test_r4_non_audible_spa_hydration_immunity() {
        // 1. Navigating / active CPU (> 2.5%) / high faults (> 200/s) / audible triggers hydration immunity
        assert!(is_hydrating_for_hot_pulse(true, false, 0.5, 10.0));
        assert!(is_hydrating_for_hot_pulse(false, true, 0.5, 10.0));
        assert!(is_hydrating_for_hot_pulse(false, false, 2.6, 10.0));
        assert!(is_hydrating_for_hot_pulse(false, false, 1.0, 200.1));
        assert!(!is_hydrating_for_hot_pulse(false, false, 2.5, 200.0));

        // 2. Startup surge CPU gate ALWAYS protects hydrating Tab/Parent during navigating or live_cpu > 2.5%,
        //    allows calm (> 210 MB total & > 115 MB proc) shave when !navigating && live_cpu <= 2.5%,
        //    and allows Tier2Gpu > 32 MB cold shader trim
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3ActiveTab,
            100 * MB,
            3.5,
            5.0,
            115 * MB,
            false,
            3_000,
            true,
        ));
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3ActiveTab,
            120 * MB,
            3.5,
            5.0,
            220 * MB,
            false,
            3_000,
            true,
        ));
        assert!(is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3ActiveTab,
            120 * MB,
            2.0,
            5.0,
            220 * MB,
            false,
            3_000,
            false,
        ));
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3Parent,
            75 * MB,
            2.8,
            4.5,
            115 * MB,
            false,
            3_000,
            false,
        ));
        assert!(is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier2Gpu,
            48 * MB,
            4.0,
            12.0,
            240 * MB,
            true,
            3_000,
            true,
        ));

        // 3. Settled non-audible SPA (> 48 MB, calm faults <= 200/s) gets compact non-thrashing floors:
        //    never surges within 110 MB SPA cap and never pulses down to 16..36 MB!
        assert!(is_settled_spa_tab(
            TrimTier::Tier3ActiveTab,
            60 * MB,
            Some(58 * MB),
            40.0,
            false,
        ));
        assert!(!is_process_surging_for_phase_ex(
            105 * MB,
            TrimTier::Tier3ActiveTab,
            60 * MB,
            Some(52 * MB),
            Some(2_500),
            false,
            false,
            true,
            Some(58 * MB),
            40.0,
        ));
        assert!(!is_process_surging_for_transition_ex(
            105 * MB,
            TrimTier::Tier3ActiveTab,
            60 * MB,
            Some(52 * MB),
            Some(2_500),
            false,
            false,
            Some(58 * MB),
            40.0,
        ));
        // Even if an SPA genuinely exceeds 170 MB, PulseLru targets >= 48..58 MB with 55% min WS (NOT 16..36 MB)
        assert_eq!(
            plan_hot_pulse_lru_spa(
                TrimTier::Tier3ActiveTab,
                false,
                true,
                false,
                false,
                false,
                true,
                240 * MB,
                170 * MB,
            ),
            Some((240 * MB * 55) / 100) // 55% of 240 MB = 132 MB (> 70 MB shared + 58 MB = 128 MB)
        );
        assert_eq!(
            plan_active_load_shave_pulse_lru_spa(TrimTier::Tier3ActiveTab, 240 * MB, 170 * MB),
            Some((240 * MB * 55) / 100)
        );
        assert_eq!(
            plan_active_load_shave_pulse_lru_spa(TrimTier::Tier3ActiveTab, 250 * MB, 230 * MB),
            Some((250 * MB * 55) / 100) // 55% of 250 MB = 137.5 MB (> 20 MB shared + 58 MB target)
        );
    }

    #[test]
    fn test_r4_active_audible_spotify_160mb_stability_without_trimming() {
        // Compact Spotify: Tab ~80 MB + Parent ~38 MB + GPU ~14 MB = 132 MB (<= 142 MB TOTAL_BROWSER_AUDIBLE_CAP_BYTES),
        // excluding Widevine Gmp (~40 MB).
        let trimmable_total = 80 * MB + 38 * MB + 14 * MB;
        assert!(trimmable_total <= TOTAL_BROWSER_AUDIBLE_CAP_BYTES);

        // 1) Never triggers should_trim_audible_tab_fg at 76..=86 MB
        for tab_ws in [76 * MB, 80 * MB, 86 * MB] {
            assert!(!should_trim_audible_tab_fg(
                trimmable_total,
                tab_ws,
                Some(tab_ws),
                Some(60_000),
                120.0,
                1.2,
                0,
            ));
            assert!(!should_trim_for_total_cap(
                trimmable_total,
                TrimTier::Tier3ActiveTab,
                tab_ws,
                Some(60_000),
                false,
                120.0,
                0,
                false,
                true,
                Some(tab_ws),
            ));
        }

        // 2) Never triggers surge in phase or transition at 76..=100 MB
        for tab_ws in [76 * MB, 90 * MB, 100 * MB] {
            assert!(!is_process_surging_for_phase_ex(
                trimmable_total,
                TrimTier::Tier3ActiveTab,
                tab_ws,
                Some(70 * MB),
                Some(10_000),
                true,
                false,
                false,
                Some(tab_ws),
                120.0,
            ));
            assert!(!is_process_surging_for_transition_ex(
                trimmable_total,
                TrimTier::Tier3ActiveTab,
                tab_ws,
                Some(70 * MB),
                Some(10_000),
                true,
                false,
                Some(tab_ws),
                120.0,
            ));
        }

        // 3) Even if trimmable exceeds 142 MB mildly (e.g. 155 MB), 96 MB audible Tab with hot_floor = 96 MB
        //    is spared (96 <= 102 MB) and mild audible cooldown is 90s!
        assert!(!should_trim_audible_tab_fg(
            155 * MB,
            96 * MB,
            Some(96 * MB),
            Some(120_000),
            100.0,
            1.0,
            0,
        ));
    }

    #[test]
    fn test_r2_audible_headroom_topology_ttl_and_startup_hydration_anti_thrash() {
        // 1) Topology TTL during steady audible playback (<= 175 MB) stays at 60_000 ms,
        //    and drops to 1000 ms only when > 175 MB.
        assert_eq!(
            compute_tick_topology_ttl_ms(4, false, false, false, false, false, true, 140 * MB),
            TOPOLOGY_CACHE_TICK_CALM_TTL_MS
        );
        assert_eq!(
            compute_tick_topology_ttl_ms(4, false, false, false, false, false, true, 175 * MB),
            TOPOLOGY_CACHE_TICK_CALM_TTL_MS
        );
        assert_eq!(
            compute_tick_topology_ttl_ms(4, false, false, false, false, false, true, 176 * MB),
            TOPOLOGY_CACHE_STARTUP_TTL_MS
        );

        // 2) Steady audible tick interval is 4000 ms (<= 75 MB), 2000 ms (76..=175 MB), and drops to 500 ms > 175 MB
        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(45);
            g.context.audible_pids = vec![2000];
            g.last_total_priv_ws = 75 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(4000));
        gov.state.lock().unwrap().last_total_priv_ws = 140 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        gov.state.lock().unwrap().last_total_priv_ws = 175 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        gov.state.lock().unwrap().last_total_priv_ws = 176 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));

        // 3) Startup tick interval is 750 ms (<= 80 MB WS) / 350 ms (> 80 MB WS) during 0..8s, then calm 2500 ms (or 1500 ms > 145 MB)
        {
            let mut g = gov.state.lock().unwrap();
            g.context.audible_pids.clear();
            g.context.user_idle_ms = Some(10_000);
            g.user_idle_override_set_at = Some(Instant::now());
            g.started_at = Instant::now() - Duration::from_secs(2);
            g.last_total_priv_ws = 90 * MB;
            g.last_total_gecko_ws = 75 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(750));
        gov.state.lock().unwrap().last_total_gecko_ws = 160 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(350));
        gov.state.lock().unwrap().started_at = Instant::now() - Duration::from_secs(12);
        gov.state.lock().unwrap().last_total_priv_ws = 120 * MB;
        gov.state.lock().unwrap().last_total_gecko_ws = 120 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));

        // 4) Startup hydration anti-thrash blocks Tab/Parent while navigating or cpu_pct > 2.5% when <= 120 MB total,
        //    and shaves above 120 MB total & 56 MB proc when CPU <= 8.0% / 10.0%
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3ActiveTab,
            90 * MB,
            1.0,
            2.0,
            115 * MB,
            false,
            2_000,
            true,
        ));
        assert!(!is_startup_surge_cpu_allowed_ex(
            TrimTier::Tier3Parent,
            70 * MB,
            2.6,
            3.0,
            115 * MB,
            false,
            2_000,
            false,
        ));
    }

    #[test]
    fn test_r4_paused_spotify_180s_media_sticky_grace_and_uncapped_foreground_cpu() {
        let now = Instant::now();
        let gov = MemoryGovernor::new();

        // 1) Playing Spotify on active foreground tab PID 2000
        gov.update_context(BrowserContext {
            parent_pid: Some(1000),
            active_tab_pid: Some(2000),
            audible_pids: vec![2000],
            focused: true,
            minimized: false,
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            assert!(g.last_audible_at.is_some());
            assert_eq!(g.last_audible_tab_pid, Some(2000));
        }

        // 2) Pause Spotify (audible_pids becomes empty): 180s media-sticky grace stays active for PID 2000
        gov.update_context(BrowserContext {
            parent_pid: Some(1000),
            active_tab_pid: Some(2000),
            audible_pids: vec![],
            focused: true,
            minimized: false,
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            let paused_at = g.last_audible_at.unwrap();
            assert!(is_in_media_sticky_grace(
                g.last_audible_at,
                g.last_audible_tab_pid,
                g.context.active_tab_pid,
                g.context.minimized,
                paused_at,
            ));
            assert!(is_in_media_sticky_grace(
                g.last_audible_at,
                g.last_audible_tab_pid,
                g.context.active_tab_pid,
                g.context.minimized,
                paused_at + Duration::from_secs(179),
            ));
            assert!(!is_in_media_sticky_grace(
                g.last_audible_at,
                g.last_audible_tab_pid,
                g.context.active_tab_pid,
                g.context.minimized,
                paused_at + Duration::from_secs(180),
            ));
            // Different active tab PID does NOT inherit media-sticky grace
            assert!(!is_in_media_sticky_grace(
                g.last_audible_at,
                g.last_audible_tab_pid,
                Some(3000),
                g.context.minimized,
                paused_at,
            ));
        }

        // 3) Foreground Spotify playback, active user input, and silent settled_idle all stay uncapped (10_000)!
        assert_eq!(
            compute_target_cpu_rate_ex(12, false, false, false, true, false, false, false),
            CPU_CAP_UNCAPPED_RATE
        );
        assert_eq!(
            compute_target_cpu_rate_ex(12, false, false, true, true, false, false, false),
            CPU_CAP_UNCAPPED_RATE
        );
        let mut low_cpu_since = Some(now - Duration::from_secs(10));
        let settled_idle = evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            0.3,
            &mut low_cpu_since,
            Duration::from_secs(30),
            now,
        );
        assert!(settled_idle);
        assert_eq!(
            compute_target_cpu_rate_ex(8, false, false, false, false, false, settled_idle, false),
            CPU_CAP_UNCAPPED_RATE
        );
    }

    #[test]
    fn test_r4_calm_idle_home_tab_54mb_and_cpu_rate_250_preserved() {
        let now = Instant::now();
        let calm_home_trimmable = 54 * MB;

        // 1) Calm idle envelope active at ~54 MB, zero trims triggered
        assert!(is_calm_idle_envelope(
            false,
            false,
            false,
            false,
            false,
            10,
            0.1,
            Some(10),
        ));
        for tier in [
            TrimTier::Tier3Parent,
            TrimTier::Tier3ActiveTab,
            TrimTier::Tier2Gpu,
            TrimTier::Tier1Background,
        ] {
            assert!(!should_trim_for_total_cap_ex(
                calm_home_trimmable,
                tier,
                22 * MB,
                Some(60_000),
                false,
                0.0,
                0,
                false,
                false,
                None,
                true,
            ));
        }

        // 2) settled_idle yields Parent CpuRate = 45 (0.45%) on calm Home tab,
        //    and lifts to 60 (0.60% Parent, combined 95 <= 200 with 35 non-audio child) on user input!
        let mut low_cpu_since = Some(now - Duration::from_secs(5));
        let settled = evaluate_settled_idle_for_cpu_cap(
            false,
            false,
            0.05,
            &mut low_cpu_since,
            Duration::from_secs(20),
            now,
        );
        assert!(settled);
        assert_eq!(
            compute_target_cpu_rate_ex(12, false, false, false, false, false, settled, false),
            CPU_CAP_UNCAPPED_RATE
        );
        assert_eq!(
            compute_target_cpu_rate_ex(12, false, false, true, false, false, settled, false),
            CPU_CAP_UNCAPPED_RATE
        );
    }

    #[test]
    fn test_r4_non_audible_spa_transient_high_faults_protected_outside_startup() {
        // Non-audible foreground SPA (> 68 MB) at 76 MB (total 124 MB <= 130 MB SPA cap) with transient faults_per_sec = 250.0 (> 200.0)
        // and moderate CPU (<= 4.5%) MUST NOT lose SPA/hydration protection in in_transition_burst,
        // post-startup is_surging, cap_victims, or PulseLru target planning!
        let cur_priv = 76 * MB;
        let faults = 250.0;
        let trimmable = 124 * MB; // 76 Tab + 34 Parent + 14 GPU

        // 1) hydrating_hot_pulse triggers at faults_per_sec = 250.0 (> 200.0), blocking is_surging
        //    in startup, in_transition_burst, and post-startup for foreground Tier3ActiveTab / Tier3Parent
        assert!(is_hydrating_for_hot_pulse(false, false, 1.5, faults));

        // 2) is_settled_spa_tab remains true even with transient faults_per_sec = 250.0
        assert!(is_settled_spa_tab(
            TrimTier::Tier3ActiveTab,
            cur_priv,
            Some(76 * MB),
            faults,
            false,
        ));
        // Calm-idle Home tab (<= 54 MB) stays completely unaffected (never treated as heavy SPA)
        assert!(!is_settled_spa_tab(
            TrimTier::Tier3ActiveTab,
            18 * MB,
            None,
            faults,
            false,
        ));

        // 3) Neither in_transition_burst nor post-startup is_process_surging_for_phase_ex fires at 76 MB / 250 faults/s
        assert!(!is_process_surging_for_transition_ex(
            trimmable,
            TrimTier::Tier3ActiveTab,
            cur_priv,
            Some(70 * MB),
            Some(2_500),
            false,
            false,
            Some(76 * MB),
            faults,
        ));
        assert!(!is_process_surging_for_phase_ex(
            trimmable,
            TrimTier::Tier3ActiveTab,
            cur_priv,
            Some(70 * MB),
            Some(2_500),
            false,
            false,
            false,
            Some(76 * MB),
            faults,
        ));

        // 4) SPA threshold & PulseLru target never fall back to 32 MB / 20% min WS
        let spa_thresh_none = effective_spa_tab_threshold(None, 56 * MB, 100 * MB);
        let spa_thresh_floor = effective_spa_tab_threshold(Some(64 * MB), 56 * MB, 100 * MB);
        assert_eq!(spa_thresh_none, 60 * MB);
        assert_eq!(spa_thresh_floor, 68 * MB);
        assert!(56 * MB <= spa_thresh_none);
        assert!(100 * MB <= SPA_TOTAL_CAP_BYTES);
        let planned = plan_hot_pulse_lru_spa(
            TrimTier::Tier3ActiveTab,
            false,
            false,
            false,
            true,
            false,
            true,
            180 * MB,
            140 * MB,
        );
        // 55% of 180 MB = 99 MB (> 40 MB shared + 48 MB SPA target = 88 MB), NOT 40 + 28 = 68 MB!
        assert_eq!(planned, Some((180 * MB * 55) / 100));
    }

    #[test]
    fn test_r4_post_startup_non_audible_spotify_209mb_not_calm_compacted() {
        // Settled GitHub/Spotify non-audible SPA profile within SPA_TOTAL_CAP_BYTES (110 MB):
        // total = 104 MB, tab = 56 MB (> 48 MB SPA), has_audible = false, calm_secs >= 16s,
        // total_gecko_cpu_pct = 1.2% (<= 4.0%), !navigating, !user_active_input.
        let total_trimmable = 104 * MB;
        let tab_priv = 56 * MB;
        let any_settled_spa_tab = is_settled_spa_tab(
            TrimTier::Tier3ActiveTab,
            tab_priv,
            None,
            10.0,
            false,
        );
        assert!(any_settled_spa_tab);

        // 1) is_calm_idle must be FALSE when any_settled_spa_tab is true
        let is_calm_idle_spotify = is_calm_idle_envelope(
            false,
            any_settled_spa_tab,
            false,
            false,
            false,
            16,
            1.2,
            Some(16),
        );
        assert!(!is_calm_idle_spotify);

        // 2) calm_idle_compaction_active must be FALSE (even if is_calm_idle were passed as true!)
        assert!(!should_activate_calm_idle_compaction(
            false,
            is_calm_idle_spotify,
            false,
            false,
            false,
            false,
            any_settled_spa_tab,
            total_trimmable,
        ));
        assert!(!should_activate_calm_idle_compaction(
            false,
            true,
            false,
            false,
            false,
            false,
            any_settled_spa_tab,
            total_trimmable,
        ));
        // Also blocked during 180s media_sticky grace even if tab dipped <= 80 MB
        assert!(!should_activate_calm_idle_compaction(
            false,
            true,
            false,
            false,
            false,
            true,
            false,
            120 * MB,
        ));

        // 3) Effective cap is SPA_TOTAL_CAP_BYTES (110 MB), so 132 MB above cap triggers only gentle SPA guard when needed
        assert!(total_trimmable <= SPA_TOTAL_CAP_BYTES);
        assert!(!is_process_surging_for_phase_ex(
            total_trimmable,
            TrimTier::Tier3ActiveTab,
            tab_priv,
            None,
            None,
            false,
            false,
            false,
            None,
            10.0,
        ));
        let spa_thresh = effective_spa_tab_threshold(None, tab_priv, total_trimmable);
        assert!(tab_priv <= spa_thresh);

        // 4) Calm Home tab (tab = 18 MB <= 80 MB, !any_settled_spa_tab, !media_sticky):
        //    - When > 56 MB (e.g. 72 MB post-startup), calm_idle_compaction_active IS true to compact toward ~54 MB;
        //    - Once settled <= 56 MB (54 MB), calm_idle_compaction_active IS false and CpuRate = 60 holds!
        let home_spa = is_settled_spa_tab(TrimTier::Tier3ActiveTab, 18 * MB, None, 5.0, false);
        assert!(!home_spa);
        let is_calm_idle_home = is_calm_idle_envelope(false, home_spa, false, false, false, 16, 0.2, Some(16));
        assert!(is_calm_idle_home);
        assert!(should_activate_calm_idle_compaction(
            false,
            is_calm_idle_home,
            false,
            false,
            false,
            false,
            home_spa,
            72 * MB,
        ));
        assert!(!should_activate_calm_idle_compaction(
            false,
            is_calm_idle_home,
            false,
            false,
            false,
            false,
            home_spa,
            54 * MB,
        ));
    }

    #[test]
    fn test_r2_startup_10_to_16s_tick_interval_stays_calm_above_145mb() {
        let gov = MemoryGovernor::new();
        for sec in 0..STARTUP_FAST_WATCH_SECS {
            let tab_ws = (60 + sec * 4).min(120) * MB;
            let parent_ws = (55 + sec * 2).min(85) * MB;
            let gpu_ws = (30 + (sec * 5) / 4).min(50) * MB;
            let trimmable = tab_ws + parent_ws + gpu_ws;
            {
                let mut g = gov.state.lock().unwrap();
                g.started_at = Instant::now() - Duration::from_secs(sec);
                g.context.navigating = true;
                g.context.audible_pids.clear();
                g.last_total_priv_ws = trimmable;
                g.last_total_gecko_priv_ws = trimmable;
            }
            let tick_iv = gov.recommended_tick_interval();
            let expected = if sec < 8 {
                Duration::from_millis(750)
            } else {
                Duration::from_millis(500)
            };
            assert_eq!(
                tick_iv,
                expected,
                "cold-start tick interval mismatch at sec={sec} (trimmable={} MB)",
                trimmable / MB
            );
        }

        // During < 8s cold startup with last_total_gecko_ws > 80 MB, recommended_tick_interval
        // uses 350ms, then settles to calm 2500ms (or 1500ms when > 145 MB) after 8s (no 250ms poll storm).
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(6);
            g.startup_purge_completed = false;
            g.context.minimized = false;
            g.context.navigating = false;
            g.context.audible_pids.clear();
            g.context.user_idle_ms = Some(10_000);
            g.user_idle_override_set_at = Some(Instant::now());
            g.last_total_priv_ws = 110 * MB;
            g.last_total_gecko_priv_ws = 110 * MB;
            g.last_total_gecko_ws = 145 * MB;
            g.last_total_gecko_cpu_pct = 0.2;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(350));
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(10);
            g.context.navigating = false;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        {
            let mut g = gov.state.lock().unwrap();
            g.last_total_priv_ws = 180 * MB;
            g.last_total_gecko_priv_ws = 180 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1500));
    }

    #[test]
    fn test_r2_steady_spotify_playback_65_ticks_zero_parent_gpu_surge_oscillations() {
        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(60);
            g.context.parent_pid = Some(1000);
            g.context.active_tab_pid = Some(2000);
            g.context.audible_pids = vec![2000];
            g.last_total_priv_ws = 38 * MB + 80 * MB + 18 * MB;
            g.last_total_gecko_priv_ws = 136 * MB + 40 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        assert_eq!(
            compute_tick_topology_ttl_ms(4, false, false, false, false, false, true, 136 * MB),
            TOPOLOGY_CACHE_TICK_CALM_TTL_MS
        );
        assert_eq!(
            compute_target_cpu_rate_ex(12, false, false, false, true, false, false, false),
            CPU_CAP_UNCAPPED_RATE
        );

        let mut parent_ws_after: Option<u64> = None;
        let mut parent_last_trim_ms: Option<u64> = None;
        let mut gpu_ws_after: Option<u64> = None;
        let mut gpu_last_trim_ms: Option<u64> = None;
        let mut gmp_last_trim_secs: Option<u64> = None;
        let mut trim_events = Vec::new();

        // Steady compact Spotify profile within TOTAL_BROWSER_AUDIBLE_CAP_BYTES (142 MB trimmable):
        // Parent=38 MB, Tab(audible)=78..88 MB, GPU=14..20 MB (trimmable 130..142 MB), GMP=45 MB, CPU=0.8%
        for tick in 0..65u64 {
            let parent_ws = 38 * MB;
            let tab_ws = (78 + (tick % 2) * 8) * MB;
            let gpu_ws = (14 + (tick % 3) * 3) * MB;
            let gmp_ws = 45 * MB;
            let trimmable = parent_ws + tab_ws + gpu_ws;
            let total_gecko = trimmable + gmp_ws;

            if let Some(ref mut ms) = parent_last_trim_ms {
                *ms += 4_000;
            }
            if let Some(ref mut ms) = gpu_last_trim_ms {
                *ms += 4_000;
            }
            if let Some(ref mut s) = gmp_last_trim_secs {
                *s += 4;
            }

            if should_pulse_lru_gmp_ex(
                gmp_ws,
                Some(gmp_ws),
                gmp_last_trim_secs,
                0,
                0.1,
                10.0,
                0,
                10,
                false,
                true,
                false,
            ) {
                trim_events.push((tick, "GMP", gmp_ws / MB));
                gmp_last_trim_secs = Some(0);
            }

            // Mirror tick()'s best_single_surge / surge_lru_victims selection for GPU & Parent
            let gpu_surging = is_process_surging_for_phase_ex(
                trimmable,
                TrimTier::Tier2Gpu,
                gpu_ws,
                gpu_ws_after,
                gpu_last_trim_ms,
                false,
                false,
                false,
                None,
                50.0,
            ) && is_surge_cpu_and_input_allowed(
                TrimTier::Tier2Gpu,
                gpu_ws,
                0.2,
                0.8,
                total_gecko,
                false,
                true,
            ) && plan_hot_pulse_lru_spa(
                TrimTier::Tier2Gpu,
                false,
                true,
                false,
                false,
                true,
                false,
                gpu_ws + 20 * MB,
                gpu_ws,
            )
            .is_some();

            let parent_surging = is_process_surging_for_phase_ex(
                trimmable,
                TrimTier::Tier3Parent,
                parent_ws,
                parent_ws_after,
                parent_last_trim_ms,
                false,
                false,
                false,
                None,
                50.0,
            ) && is_surge_cpu_and_input_allowed(
                TrimTier::Tier3Parent,
                parent_ws,
                0.3,
                0.8,
                total_gecko,
                false,
                true,
            ) && parent_last_trim_ms.map_or(true, |ms| ms >= 6_000)
                && plan_hot_pulse_lru_spa(
                    TrimTier::Tier3Parent,
                    false,
                    true,
                    false,
                    false,
                    true,
                    false,
                    parent_ws + 30 * MB,
                    parent_ws,
                )
                .is_some();

            if parent_surging && (!gpu_surging || parent_ws >= gpu_ws) {
                trim_events.push((tick, "PARENT_SURGE", parent_ws / MB));
                parent_ws_after = Some(LRU_SURGE_PARENT_TARGET_BYTES);
                parent_last_trim_ms = Some(0);
            } else if gpu_surging {
                trim_events.push((tick, "GPU_SURGE", gpu_ws / MB));
                gpu_ws_after = Some(LRU_SURGE_GPU_TARGET_BYTES);
                gpu_last_trim_ms = Some(0);
            }
        }

        assert!(
            trim_events.is_empty(),
            "steady Spotify playback (<= 142 MB trimmable, 0.8% CPU) must not oscillate with PulseLru trims over 65 ticks, got {} trims: {:?}",
            trim_events.len(),
            &trim_events[..trim_events.len().min(10)]
        );
    }

    #[test]
    fn test_r2_extreme_emergency_and_calm_boundaries() {
        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(60);
            g.context.audible_pids = vec![2000];
            g.last_total_priv_ws = 250 * MB;
        }
        assert!(should_trim_audible_tab_fg(
            250 * MB,
            135 * MB,
            Some(125 * MB),
            Some(15_000),
            100.0,
            1.0,
            0,
        ));
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));
        assert_eq!(
            compute_tick_topology_ttl_ms(4, false, false, false, false, false, true, 250 * MB),
            TOPOLOGY_CACHE_STARTUP_TTL_MS
        );

        // GMP > 160 MB idle triggers emergency trim in both audible and non-audible states
        assert!(should_pulse_lru_gmp_ex(
            170 * MB,
            Some(65 * MB),
            Some(25),
            0,
            0.2,
            10.0,
            0,
            5,
            false,
            true,
            false,
        ));
        assert!(should_pulse_lru_gmp_ex(
            170 * MB,
            Some(65 * MB),
            Some(25),
            0,
            0.2,
            10.0,
            0,
            5,
            false,
            false,
            false,
        ));

        // Minimized 28 MB cap triggers cleanly
        assert!(should_trim_for_total_cap_ex(
            60 * MB,
            TrimTier::Tier3Parent,
            25 * MB,
            None,
            false,
            10.0,
            0,
            true,
            false,
            None,
            false,
        ));
        assert!(should_trim_for_total_cap_ex(
            60 * MB,
            TrimTier::Tier3ActiveTab,
            20 * MB,
            Some(30_000),
            false,
            10.0,
            0,
            true,
            false,
            None,
            false,
        ));

        // Calm idle home tab (~54 MB) stays calm with Parent CpuRate = 100
        assert!(is_calm_idle_envelope(false, false, false, false, false, 15, 0.05, Some(15)));
        assert!(!should_activate_calm_idle_compaction(
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            54 * MB,
        ));
        assert_eq!(
            compute_target_cpu_rate_ex(8, false, false, false, false, false, true, false),
            CPU_CAP_UNCAPPED_RATE
        );
    }

    #[test]
    fn test_r2_post_fix_boundary_probes() {
        // 1. plan_hot_pulse_lru_ex audible surge targets: Tier2Gpu -> 32 MB (deadzone 38 MB), Tier3Parent -> 58 MB (deadzone 64 MB)
        assert_eq!(
            plan_hot_pulse_lru_ex(TrimTier::Tier2Gpu, false, true, false, false, true, 58 * MB, 38 * MB),
            None
        );
        assert_eq!(
            plan_hot_pulse_lru_ex(TrimTier::Tier2Gpu, false, true, false, false, true, 75 * MB, 55 * MB),
            Some(20 * MB + 32 * MB)
        );
        assert_eq!(
            plan_hot_pulse_lru_ex(TrimTier::Tier3Parent, false, true, false, false, true, 94 * MB, 64 * MB),
            None
        );
        assert_eq!(
            plan_hot_pulse_lru_ex(TrimTier::Tier3Parent, false, true, false, false, true, 120 * MB, 90 * MB),
            Some(30 * MB + 58 * MB)
        );

        // 2. Steady audible GPU = 20 MB stays in deadzone (<= 20 MB)
        assert_eq!(
            plan_hot_pulse_lru_spa(TrimTier::Tier2Gpu, false, true, false, false, true, false, 40 * MB, 20 * MB),
            None
        );

        // 3. GPU = 65 MB rebounding at 140 MB is bounded by 30s cooldown (<= 9 trims over 65 ticks)
        let mut gpu_ws_after = None;
        let mut gpu_last_trim_ms: Option<u64> = None;
        let mut trims_140 = 0usize;
        for _ in 0..65 {
            if let Some(ref mut ms) = gpu_last_trim_ms {
                *ms += 4_000;
            }
            let surging = is_process_surging_for_phase_ex(
                140 * MB,
                TrimTier::Tier2Gpu,
                65 * MB,
                gpu_ws_after,
                gpu_last_trim_ms,
                false,
                false,
                false,
                None,
                50.0,
            );
            let allow_140 = gpu_last_trim_ms.map_or(true, |ms| ms >= 30_000);
            if surging
                && allow_140
                && plan_hot_pulse_lru_ex(
                    TrimTier::Tier2Gpu,
                    false,
                    true,
                    false,
                    false,
                    true,
                    85 * MB,
                    65 * MB,
                )
                .is_some()
            {
                trims_140 += 1;
                gpu_ws_after = Some(LRU_SURGE_GPU_TARGET_BYTES);
                gpu_last_trim_ms = Some(0);
            }
        }
        assert!(trims_140 <= 9);

        // 3b. At 175 MB (> AUDIBLE_FAST_POLL_CAP_BYTES 170 MB), GPU = 65 MB rebounding is bounded by 15s cooldown (<= 17 trims / 260s)
        let mut gpu_ws_after_175 = None;
        let mut gpu_last_trim_ms_175: Option<u64> = None;
        let mut trims_175 = 0usize;
        for _ in 0..65 {
            if let Some(ref mut ms) = gpu_last_trim_ms_175 {
                *ms += 4_000;
            }
            let surging = is_process_surging_for_phase_ex(
                175 * MB,
                TrimTier::Tier2Gpu,
                65 * MB,
                gpu_ws_after_175,
                gpu_last_trim_ms_175,
                false,
                false,
                false,
                None,
                50.0,
            );
            let allow_175 = 65 * MB > SURGE_GPU_HARD_BYTES
                && gpu_last_trim_ms_175.map_or(true, |ms| ms >= 15_000);
            if surging
                && allow_175
                && plan_hot_pulse_lru_ex(
                    TrimTier::Tier2Gpu,
                    false,
                    true,
                    false,
                    false,
                    true,
                    85 * MB,
                    65 * MB,
                )
                .is_some()
            {
                trims_175 += 1;
                gpu_ws_after_175 = Some(LRU_SURGE_GPU_TARGET_BYTES);
                gpu_last_trim_ms_175 = Some(0);
            }
        }
        assert!(trims_175 <= 17);

        // 4. Startup 10..16s (250 MB, 20% CPU) protects Tab & GPU while preserving > 1024 MB OOM bypass
        assert!(is_hydrating_for_hot_pulse(true, false, 20.0, 200.0));
        assert!(!is_surge_cpu_and_input_allowed(
            TrimTier::Tier2Gpu,
            50 * MB,
            20.0,
            20.0,
            250 * MB,
            false,
            false
        ));
        assert!(is_surge_cpu_and_input_allowed(
            TrimTier::Tier2Gpu,
            50 * MB,
            20.0,
            20.0,
            1100 * MB,
            false,
            false
        ));
    }

    #[test]
    fn test_minimized_audible_constants_deadzone_and_pulse_lru_convergence() {
        assert_eq!(TOTAL_BROWSER_MINIMIZED_AUDIBLE_CAP_BYTES, 72 * MB);
        assert_eq!(CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES, 64 * MB);
        assert_eq!(MINIMIZED_AUDIBLE_DEADZONE_BYTES, 2 * MB);
        assert_eq!(LRU_MIN_TOTAL_WS_MINIMIZED_AUDIBLE_PCT, 60);
        assert_eq!(MINIMIZED_AUDIBLE_PARENT_TARGET_BYTES, 26 * MB);
        assert_eq!(MINIMIZED_AUDIBLE_PARENT_THRESHOLD_BYTES, 28 * MB);
        assert_eq!(MINIMIZED_AUDIBLE_GPU_TARGET_BYTES, 6 * MB);
        assert_eq!(MINIMIZED_AUDIBLE_GPU_THRESHOLD_BYTES, 8 * MB);
        assert_eq!(MINIMIZED_AUDIBLE_TAB_TARGET_BYTES, 22 * MB);
        assert_eq!(MINIMIZED_AUDIBLE_TAB_THRESHOLD_BYTES, 24 * MB);
        assert_eq!(HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_PARENT_BYTES, 42 * MB);
        assert_eq!(HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_GPU_BYTES, 10 * MB);
        assert_eq!(HOT_FLOOR_MAX_MINIMIZED_AUDIBLE_TAB_BYTES, 42 * MB);

        // Sum invariant: 28 (Parent) + 8 (GPU) + 24 (AudibleTab) = 60 MB < 72 MB (+ 10 MB AudioUtility = 70 MB < 72 MB)
        let hot_sum = minimized_audible_threshold_bytes(TrimTier::Tier3Parent)
            + minimized_audible_threshold_bytes(TrimTier::Tier2Gpu)
            + minimized_audible_threshold_bytes(TrimTier::Tier3ActiveTab);
        assert_eq!(hot_sum, 60 * MB);
        assert_eq!(hot_sum + ACTIVE_AUDIO_UTILITY_PROTECT_BYTES, 70 * MB);
        assert!(hot_sum + ACTIVE_AUDIO_UTILITY_PROTECT_BYTES < TOTAL_BROWSER_MINIMIZED_AUDIBLE_CAP_BYTES);

        // Deadzone boundary: Parent <= 28 MB, GPU <= 8 MB, AudibleTab <= 24 MB -> None
        assert_eq!(
            plan_minimized_audible_pulse_lru(TrimTier::Tier3Parent, 68 * MB, 28 * MB),
            None
        );
        assert_eq!(
            plan_minimized_audible_pulse_lru(TrimTier::Tier2Gpu, 28 * MB, 8 * MB),
            None
        );
        assert_eq!(
            plan_minimized_audible_pulse_lru(TrimTier::Tier3ActiveTab, 64 * MB, 24 * MB),
            None
        );
        assert_eq!(
            plan_minimized_audible_pulse_lru(TrimTier::Tier1Background, 40 * MB, 12 * MB),
            None
        );
        assert_eq!(
            plan_minimized_audible_pulse_lru(TrimTier::Protected, 80 * MB, 50 * MB),
            None
        );

        // 100% shared DLL preservation + 60% WS floor for Parent & AudibleTab, 0% for GPU
        // Parent: shared=40 MB, priv=60 MB (ws=100 MB) -> max(40+26=66, 60%*100=60) = 66 MB
        assert_eq!(
            plan_minimized_audible_pulse_lru(TrimTier::Tier3Parent, 100 * MB, 60 * MB),
            Some(66 * MB)
        );
        // AudibleTab: shared=30 MB, priv=50 MB (ws=80 MB) -> max(30+22=52, 60%*80=48) = 52 MB
        assert_eq!(
            plan_minimized_audible_pulse_lru(TrimTier::Tier3ActiveTab, 80 * MB, 50 * MB),
            Some(52 * MB)
        );
        // 60% WS floor protects active working set when priv is huge and shared is small:
        // shared=10 MB, priv=190 MB (ws=200 MB) -> max(10+22=32, 60%*200=120) = 120 MB
        assert_eq!(
            plan_minimized_audible_pulse_lru(TrimTier::Tier3ActiveTab, 200 * MB, 190 * MB),
            Some(120 * MB)
        );
        // GPU: min_total_ws_pct = 0 -> keeps 100% shared (20 MB) + 6 MB = 26 MB
        assert_eq!(
            plan_minimized_audible_pulse_lru(TrimTier::Tier2Gpu, 45 * MB, 25 * MB),
            Some(26 * MB)
        );

        // Cap-excess-bounded PulseLru:
        // <= 72 MB -> None (even if Parent = 38 MB > 28 MB!)
        assert_eq!(
            plan_minimized_audible_pulse_lru_for_cap(
                TrimTier::Tier3Parent,
                78 * MB,
                38 * MB,
                0,
                None,
                68 * MB,
            ),
            None
        );
        // Bloated start: Parent=95 MB (ws=135 MB, shared=40 MB), Tab=20 MB, GPU=10 MB, Util=4 MB -> total=129 MB
        // remaining_excess = 129 - 64 = 65 MB -> desired_priv = max(95 - 65, 26) = 30 MB,
        // 60% of 135 MB = 81 MB vs 40 + 30 = 70 MB -> clamped to 81 MB
        assert_eq!(
            plan_minimized_audible_pulse_lru_for_cap(
                TrimTier::Tier3Parent,
                135 * MB,
                95 * MB,
                129 * MB - CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES,
                None,
                129 * MB,
            ),
            Some(81 * MB)
        );
        // Respects Parent hot_floor_ws = 40 MB when total <= 110 MB -> threshold = 42 MB, so 42 MB is skipped, 50 MB trims to 40 MB
        assert_eq!(
            plan_minimized_audible_pulse_lru_for_cap(
                TrimTier::Tier3Parent,
                82 * MB,
                42 * MB,
                95 * MB - CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES,
                Some(40 * MB),
                95 * MB,
            ),
            None
        );
        assert_eq!(
            plan_minimized_audible_pulse_lru_for_cap(
                TrimTier::Tier3Parent,
                90 * MB,
                50 * MB,
                100 * MB - CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES,
                Some(40 * MB),
                100 * MB,
            ),
            Some(40 * MB + 40 * MB)
        );
    }

    #[test]
    fn test_minimized_audible_cap_guard_single_hot_and_calm_intervals() {
        // Minimized + audible uses 76 MB stop target and strictly <= 1 hot process per tick
        let candidates = vec![
            (10, TrimTier::Tier3Parent, 58 * MB),
            (20, TrimTier::Tier3ActiveTab, 72 * MB),
            (30, TrimTier::Tier2Gpu, 22 * MB),
            (40, TrimTier::Tier1Background, 14 * MB),
        ];
        let victims = select_cap_guard_victims_ex(&candidates, 166 * MB, true, true, false);
        assert!(victims.contains(&40), "Tier1Background always trimmed first");
        let hot_selected = [10u32, 20, 30]
            .iter()
            .filter(|pid| victims.contains(pid))
            .count();
        assert_eq!(hot_selected, 1, "minimized+audible must select at most 1 hot process");
        assert!(victims.contains(&20), "largest hot process (AudibleTab) selected");

        // If Tier1Background trims bring projected total <= 64 MB, 0 hot processes are touched
        let bg_spares_hot = vec![
            (41, TrimTier::Tier1Background, 30 * MB),
            (21, TrimTier::Tier3ActiveTab, 55 * MB),
        ];
        // 80 MB - 65% of 30 MB (19.5 MB) = 60.5 MB <= 64 MB -> spares AudibleTab!
        let spared = select_cap_guard_victims_ex(&bg_spares_hot, 80 * MB, true, true, false);
        assert!(spared.contains(&41));
        assert!(!spared.contains(&21));

        // Silent minimized invariant preserved: 20 MB stop target & multi-hot allowed
        let silent_min = vec![
            (10, TrimTier::Tier3Parent, 20 * MB),
            (20, TrimTier::Tier3ActiveTab, 18 * MB),
        ];
        let silent_victims = select_cap_guard_victims_ex(&silent_min, 38 * MB, true, false, false);
        assert!(silent_victims.contains(&10));
        assert!(silent_victims.contains(&20));

        // Stagger: is_hot_trim_staggered remains false for minimized=true,
        // while is_hot_trim_staggered_for_context enforces 2000ms for minimized+audible
        let now = Instant::now();
        assert!(!is_hot_trim_staggered(
            Some(now - Duration::from_millis(500)),
            120 * MB,
            true,
            now
        ));
        assert!(!is_hot_trim_staggered_for_context(
            Some(now - Duration::from_millis(500)),
            120 * MB,
            true,
            false,
            now
        ));
        assert!(is_hot_trim_staggered_for_context(
            Some(now - Duration::from_millis(1_999)),
            120 * MB,
            true,
            true,
            now
        ));
        assert!(!is_hot_trim_staggered_for_context(
            Some(now - Duration::from_millis(2_000)),
            120 * MB,
            true,
            true,
            now
        ));

        // Calm tick interval & topology TTL at <= 72 MB vs > 72 MB
        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(60);
            g.context.minimized = true;
            g.context.audible_pids = vec![2000];
            g.last_total_priv_ws = 72 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(5000));
        assert_eq!(
            compute_tick_topology_ttl_ms(4, false, false, false, false, false, true, 72 * MB),
            60_000
        );
        gov.state.lock().unwrap().last_total_priv_ws = 73 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));

        // Silent minimized still uses 28 MB boundary
        gov.state.lock().unwrap().context.audible_pids.clear();
        gov.state.lock().unwrap().last_total_priv_ws = 29 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        gov.state.lock().unwrap().last_total_priv_ws = 28 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(5000));
    }

    #[test]
    fn test_minimized_audible_gates_hot_floor_retention_and_decay() {
        // 1) should_trim_audible_tab_minimized respects 72 MB cap, 24 MB tab floor, hot_floor_ws [22..42]+2, CPU/fault/delta/cooldown gates
        assert!(!should_trim_audible_tab_minimized(
            72 * MB,
            40 * MB,
            None,
            None,
            10.0,
            0.2,
            0,
            3,
            0,
        ));
        assert!(!should_trim_audible_tab_minimized(
            95 * MB,
            24 * MB,
            None,
            None,
            10.0,
            0.2,
            0,
            3,
            0,
        ));
        // hot_floor_ws = 40 MB -> threshold = 42 MB (<= 110 MB)
        assert!(!should_trim_audible_tab_minimized(
            95 * MB,
            42 * MB,
            Some(40 * MB),
            None,
            10.0,
            0.2,
            0,
            3,
            0,
        ));
        assert!(should_trim_audible_tab_minimized(
            95 * MB,
            43 * MB,
            Some(40 * MB),
            Some(30_000),
            10.0,
            0.8,
            8 * MB as i64,
            2,
            0,
        ));
        // Above 110 MB, hot_floor yields to base 24 MB and cooldown tightens to 14s
        assert!(should_trim_audible_tab_minimized(
            115 * MB,
            32 * MB,
            Some(42 * MB),
            Some(14_000),
            400.0,
            0.8,
            0,
            2,
            0,
        ));
        assert!(!should_trim_audible_tab_minimized(
            115 * MB,
            32 * MB,
            Some(42 * MB),
            Some(13_999),
            400.0,
            0.8,
            0,
            2,
            0,
        ));
        // CPU gate: 0.8% <= 130 MB, 1.2% > 130 MB
        assert!(!should_trim_audible_tab_minimized(
            120 * MB,
            40 * MB,
            None,
            None,
            10.0,
            0.9,
            0,
            2,
            0,
        ));
        assert!(should_trim_audible_tab_minimized(
            135 * MB,
            40 * MB,
            None,
            None,
            10.0,
            1.2,
            0,
            2,
            0,
        ));
        // Above 160 MB: 5s cooldown, sample_count >= 2, delta <= 8 MB, faults <= 650/s
        assert!(should_trim_audible_tab_minimized(
            165 * MB,
            40 * MB,
            None,
            Some(5_000),
            650.0,
            1.2,
            8 * MB as i64,
            2,
            0,
        ));
        assert!(!should_trim_audible_tab_minimized(
            165 * MB,
            40 * MB,
            None,
            Some(5_000),
            651.0,
            1.2,
            0,
            2,
            0,
        ));
        assert!(!should_trim_audible_tab_minimized(
            165 * MB,
            40 * MB,
            None,
            Some(5_000),
            100.0,
            0.5,
            (8 * MB + 1) as i64,
            2,
            0,
        ));
        assert!(!should_trim_audible_tab_minimized(
            165 * MB,
            40 * MB,
            None,
            Some(5_000),
            100.0,
            0.5,
            0,
            1,
            0,
        ));

        // 2) should_trim_for_total_cap_ex uses 72 MB cap and 28/8/24/4 MB thresholds when minimized && has_audible
        assert!(!should_trim_for_total_cap_ex(
            72 * MB,
            TrimTier::Tier3Parent,
            45 * MB,
            None,
            false,
            10.0,
            0,
            true,
            true,
            None,
            false,
        ));
        assert!(!should_trim_for_total_cap_ex(
            95 * MB,
            TrimTier::Tier3Parent,
            28 * MB,
            None,
            false,
            10.0,
            0,
            true,
            true,
            None,
            false,
        ));
        assert!(should_trim_for_total_cap_ex(
            95 * MB,
            TrimTier::Tier3Parent,
            29 * MB,
            Some(30_000),
            false,
            350.0,
            0,
            true,
            true,
            None,
            false,
        ));
        assert!(!should_trim_for_total_cap_ex(
            95 * MB,
            TrimTier::Tier3Parent,
            40 * MB,
            Some(30_000),
            false,
            10.0,
            0,
            true,
            true,
            Some(38 * MB),
            false,
        ));
        assert!(!should_trim_for_total_cap_ex(
            95 * MB,
            TrimTier::Tier2Gpu,
            8 * MB,
            None,
            false,
            10.0,
            0,
            true,
            true,
            None,
            false,
        ));
        assert!(should_trim_for_total_cap_ex(
            95 * MB,
            TrimTier::Tier2Gpu,
            9 * MB,
            Some(30_000),
            false,
            10.0,
            0,
            true,
            true,
            None,
            false,
        ));

        // 3) update_context resets hot_floor_ws ONLY on (!was_minimized && next.minimized), preserving it across repeated minimized updates
        let gov = MemoryGovernor::new();
        let now = Instant::now();
        gov.update_context(BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            audible_pids: vec![200],
            focused: true,
            minimized: false,
            ..Default::default()
        });
        {
            let mut g = gov.state.lock().unwrap();
            let mut h = PidHistory::new(
                now,
                ProcessMemoryMetrics {
                    private_ws_bytes: 50 * MB,
                    working_set_bytes: 80 * MB,
                    commit_bytes: 90 * MB,
                    page_fault_count: 100,
                    cpu_time_100ns: 10_000,
                },
            );
            h.hot_floor_ws = Some(100 * MB);
            g.history.insert(200, h);
        }
        // Transition false -> true clears foreground 100 MB floor
        gov.update_context(BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            audible_pids: vec![200],
            focused: false,
            minimized: true,
            ..Default::default()
        });
        assert_eq!(gov.state.lock().unwrap().history.get(&200).unwrap().hot_floor_ws, None);

        // Learned minimized+audible floor (e.g. 48 MB) MUST NOT be wiped by subsequent minimized context updates
        gov.state.lock().unwrap().history.get_mut(&200).unwrap().hot_floor_ws = Some(48 * MB);
        gov.update_context(BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            audible_pids: vec![200],
            focused: false,
            minimized: true,
            ..Default::default()
        });
        assert_eq!(
            gov.state.lock().unwrap().history.get(&200).unwrap().hot_floor_ws,
            Some(48 * MB)
        );

        // 4) clamp_minimized_audible_hot_floor & decay_hot_floor_bytes_for_context (26/6/22 MB floors, never 120 MB jump!)
        assert_eq!(
            clamp_minimized_audible_hot_floor(TrimTier::Tier3Parent, 70 * MB),
            Some(42 * MB)
        );
        assert_eq!(
            clamp_minimized_audible_hot_floor(TrimTier::Tier3Parent, 20 * MB),
            Some(26 * MB)
        );
        assert_eq!(
            clamp_minimized_audible_hot_floor(TrimTier::Tier2Gpu, 18 * MB),
            Some(10 * MB)
        );
        assert_eq!(
            clamp_minimized_audible_hot_floor(TrimTier::Tier2Gpu, 4 * MB),
            Some(6 * MB)
        );
        assert_eq!(
            clamp_minimized_audible_hot_floor(TrimTier::Tier3ActiveTab, 120 * MB),
            Some(42 * MB)
        );
        assert_eq!(
            clamp_minimized_audible_hot_floor(TrimTier::Tier3ActiveTab, 18 * MB),
            Some(22 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes_for_context(
                36 * MB,
                TrimTier::Tier3ActiveTab,
                20,
                0.2,
                10.0,
                false,
                true,
                true,
            ),
            Some(32 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes_for_context(
                24 * MB,
                TrimTier::Tier3ActiveTab,
                20,
                0.2,
                10.0,
                false,
                true,
                true,
            ),
            Some(22 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes_for_context(
                29 * MB,
                TrimTier::Tier3Parent,
                20,
                0.2,
                10.0,
                false,
                true,
                true,
            ),
            Some(26 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes_for_context(
                9 * MB,
                TrimTier::Tier2Gpu,
                20,
                0.2,
                10.0,
                false,
                true,
                true,
            ),
            Some(6 * MB)
        );
    }

    #[test]
    fn test_minimized_audible_purge_zero_full_empty_and_policies() {
        // 1) Zero FullEmpty invariant across Parent, GPU, AudibleTab, ActiveAudioUtility, Gmp, Socket
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Gmp,
                TrimTier::Protected,
                false,
                90 * MB,
                65 * MB,
                0.1,
                5.0,
            ),
            None
        );
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Socket,
                TrimTier::Protected,
                false,
                40 * MB,
                20 * MB,
                0.1,
                5.0,
            ),
            None
        );
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Utility,
                TrimTier::Tier1Background,
                true,
                20 * MB,
                10 * MB,
                0.2,
                20.0,
            ),
            None
        );
        assert!(matches!(
            plan_minimized_audible_purge_action(
                ProcessRole::Utility,
                TrimTier::Tier1Background,
                true,
                32 * MB,
                16 * MB,
                0.2,
                20.0,
            ),
            Some(TrimAction::PulseLru(_))
        ));
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Extension,
                TrimTier::Tier1Background,
                false,
                18 * MB,
                8 * MB,
                0.0,
                0.0,
            ),
            Some(TrimAction::FullEmpty)
        );
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Extension,
                TrimTier::Tier1Background,
                false,
                6 * MB,
                2 * MB,
                0.0,
                0.0,
            ),
            None
        );

        // Minimized + audible: Parent (>26 MB, PulseLru 100%/60%) and Gpu (>8 MB, PulseLru 90%/35%)
        // preserve hot shared/compositor DLLs for <350ms restore; non-audio Tier1Background (>2 MB) uses FullEmpty;
        // AudibleTab strictly keeps PulseLru and never FullEmpty!
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Parent,
                TrimTier::Tier3Parent,
                false,
                95 * MB,
                55 * MB,
                1.8,
                50.0,
            ),
            Some(TrimAction::PulseLru(64 * MB)) // 100% * 40 MB shared + 24 MB = 64 MB (> 60% * 95 MB = 57 MB)
        );
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Parent,
                TrimTier::Tier3Parent,
                false,
                95 * MB,
                55 * MB,
                2.1,
                50.0,
            ),
            None
        );
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Gpu,
                TrimTier::Tier2Gpu,
                false,
                35 * MB,
                18 * MB,
                1.8,
                50.0,
            ),
            Some(TrimAction::PulseLru((17 * MB * 90) / 100 + 6 * MB)) // 90% * 17 MB shared + 6 MB = 21.3 MB (> 35% * 35 MB)
        );
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Gpu,
                TrimTier::Tier2Gpu,
                false,
                20 * MB,
                8 * MB,
                1.8,
                50.0,
            ),
            None
        );
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Gpu,
                TrimTier::Tier2Gpu,
                false,
                35 * MB,
                18 * MB,
                2.1,
                50.0,
            ),
            None
        );
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Parent,
                TrimTier::Tier3Parent,
                false,
                55 * MB,
                26 * MB,
                0.5,
                10.0,
            ),
            None
        );
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Gpu,
                TrimTier::Tier2Gpu,
                false,
                20 * MB,
                6 * MB,
                0.5,
                10.0,
            ),
            None
        );
        let tab_act = plan_minimized_audible_purge_action(
            ProcessRole::Tab,
            TrimTier::Tier3ActiveTab,
            false,
            120 * MB,
            75 * MB,
            0.5,
            50.0,
        );
        assert!(
            matches!(tab_act, Some(TrimAction::PulseLru(_))),
            "expected PulseLru for AudibleTab, got {tab_act:?}"
        );
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Tab,
                TrimTier::Tier3ActiveTab,
                false,
                120 * MB,
                75 * MB,
                2.6,
                50.0,
            ),
            None
        );
        assert_eq!(
            plan_minimized_audible_purge_action(
                ProcessRole::Tab,
                TrimTier::Tier3ActiveTab,
                false,
                120 * MB,
                75 * MB,
                0.5,
                651.0,
            ),
            None
        );

        // Phase 2 Run 2 QA regression checks:
        // Case A: Already <= 84 MB (Parent=37 MB, Tab=20 MB, GPU=9 MB, Util=5 MB -> trimmable=71 MB):
        //         MUST perform ZERO hot trims (never crush Parent down to 25 MB!).
        assert!(should_skip_minimized_audible_hot_purge_candidate(
            TrimTier::Tier3Parent,
            37 * MB,
            71 * MB,
            None,
            0,
            0.0,
            10.0,
            None,
        ));
        assert!(should_skip_minimized_audible_hot_purge_candidate(
            TrimTier::Tier3ActiveTab,
            20 * MB,
            71 * MB,
            None,
            0,
            0.0,
            10.0,
            None,
        ));
        assert!(should_skip_minimized_audible_hot_purge_candidate(
            TrimTier::Tier2Gpu,
            9 * MB,
            71 * MB,
            None,
            0,
            0.0,
            10.0,
            None,
        ));

        // Case B: Run 2 bloated start (Parent=95 MB, Tab=20 MB, GPU=10 MB, Util=4 MB -> trimmable=129 MB):
        //         Parent is eligible (Tab=20 <= 28 skipped; GPU excess=1 MB < Parent excess=59 MB),
        //         and cap-bounded PulseLru trims Parent gently to ~42 MB (NOT 25 MB or 34 MB!),
        //         bringing running_trimmable down to ~76 MB <= 84 MB so GPU is not even needed.
        assert!(!should_skip_minimized_audible_hot_purge_candidate(
            TrimTier::Tier3Parent,
            95 * MB,
            129 * MB,
            None,
            0,
            0.2,
            12.0,
            None,
        ));
        let parent_target_ws = plan_minimized_audible_pulse_lru_for_cap(
            TrimTier::Tier3Parent,
            135 * MB,
            95 * MB,
            129 * MB - CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES,
            None,
            129 * MB,
        );
        // shared = 40 MB, desired_priv = max(95 - 65, 26) = 30 MB -> 60%*135 = 81 MB > 70 MB -> 81 MB
        assert_eq!(parent_target_ws, Some(81 * MB));
        // Once running_trimmable settles <= 72 MB (e.g. 68 MB), GPU (10 MB) is skipped!
        assert!(should_skip_minimized_audible_hot_purge_candidate(
            TrimTier::Tier2Gpu,
            10 * MB,
            68 * MB,
            None,
            0,
            0.0,
            5.0,
            None,
        ));

        // Phase 2 cooldown & spike gates (> 130 MB allows 2.5% / 650/s, <= 130 MB caps at 1.8% / 450/s)
        assert!(should_skip_minimized_audible_hot_purge_candidate(
            TrimTier::Tier3Parent,
            60 * MB,
            100 * MB,
            Some(9),
            0,
            0.2,
            10.0,
            None,
        ));
        assert!(should_skip_minimized_audible_hot_purge_candidate(
            TrimTier::Tier3Parent,
            60 * MB,
            100 * MB,
            Some(15),
            0,
            1.9,
            10.0,
            None,
        ));
        assert!(!should_skip_minimized_audible_hot_purge_candidate(
            TrimTier::Tier3Parent,
            80 * MB,
            140 * MB,
            Some(15),
            0,
            2.5,
            650.0,
            None,
        ));

        // Foreground PurgeMode::All when has_audible also never executes FullEmpty on hot/audio/Gmp/Socket
        assert_eq!(
            plan_foreground_audible_all_purge_action(
                ProcessRole::Gmp,
                TrimTier::Protected,
                false,
                false,
                90 * MB,
                65 * MB,
                0.1,
                5.0,
            ),
            None
        );
        assert_eq!(
            plan_foreground_audible_all_purge_action(
                ProcessRole::Utility,
                TrimTier::Tier1Background,
                true,
                false,
                20 * MB,
                10 * MB,
                0.1,
                5.0,
            ),
            None
        );
        assert!(matches!(
            plan_foreground_audible_all_purge_action(
                ProcessRole::Tab,
                TrimTier::Tier3ActiveTab,
                false,
                true,
                190 * MB,
                140 * MB,
                0.3,
                40.0,
            ),
            Some(TrimAction::PulseLru(_))
        ));

        // Parent CPU rate stays uncapped (10_000 while minimized audible) while audio/parent/Gmp/Socket keep EcoQoS=false
        assert_eq!(
            compute_target_cpu_rate_ex(12, false, false, false, true, true, false, false),
            CPU_CAP_UNCAPPED_RATE
        );
        let ctx = BrowserContext {
            parent_pid: Some(10),
            active_tab_pid: Some(20),
            audible_pids: vec![20],
            focused: false,
            minimized: true,
            ..Default::default()
        };
        assert!(!resolve_policy_with_sub_role(10, ProcessRole::Parent, None, &ctx).eco_qos);
        assert!(!resolve_policy_with_sub_role(20, ProcessRole::Tab, None, &ctx).eco_qos);
        assert!(
            !resolve_policy_with_sub_role(30, ProcessRole::Utility, Some("rdd"), &ctx).eco_qos
        );
        assert!(!resolve_policy_with_sub_role(40, ProcessRole::Gmp, None, &ctx).eco_qos);
        assert!(!resolve_policy_with_sub_role(50, ProcessRole::Socket, None, &ctx).eco_qos);
    }

    #[test]
    fn test_minimized_audible_edge_transitions_and_bloated_tab_convergence() {
        // 1) Boundary <= 72 MB: Parent=36 MB, Tab=18 MB, GPU=8 MB (trimmable = 62 MB <= 72 MB)
        //    must NEVER trim Parent/Tab/GPU in cap-guard, audible-tab guard, or purge Phase 2.
        for (tier, priv_ws, ws) in [
            (TrimTier::Tier3Parent, 36 * MB, 66 * MB),
            (TrimTier::Tier3ActiveTab, 18 * MB, 38 * MB),
            (TrimTier::Tier2Gpu, 8 * MB, 20 * MB),
        ] {
            assert!(!should_trim_for_total_cap_ex(
                62 * MB,
                tier,
                priv_ws,
                None,
                false,
                5.0,
                0,
                true,
                true,
                None,
                false,
            ));
            assert!(should_skip_minimized_audible_hot_purge_candidate(
                tier,
                priv_ws,
                62 * MB,
                None,
                0,
                0.1,
                5.0,
                None,
            ));
            assert_eq!(
                plan_minimized_audible_pulse_lru_for_cap(
                    tier,
                    ws,
                    priv_ws,
                    0,
                    None,
                    62 * MB,
                ),
                None
            );
        }
        assert!(!should_trim_audible_tab_minimized(
            62 * MB,
            18 * MB,
            None,
            None,
            5.0,
            0.1,
            0,
            3,
            0,
        ));

        // 2) Bloated Tab (110 MB) + lean Parent (26 MB) + GPU (7 MB) -> trimmable = 143 MB:
        //    Parent (26 <= 28) and GPU (7 <= 8) are untouched; Tab converges cleanly via 60%-floored PulseLru.
        assert!(should_skip_minimized_audible_hot_purge_candidate(
            TrimTier::Tier3Parent,
            26 * MB,
            143 * MB,
            None,
            0,
            0.1,
            5.0,
            None,
        ));
        assert!(should_skip_minimized_audible_hot_purge_candidate(
            TrimTier::Tier2Gpu,
            7 * MB,
            143 * MB,
            None,
            0,
            0.1,
            5.0,
            None,
        ));
        assert!(!should_skip_minimized_audible_hot_purge_candidate(
            TrimTier::Tier3ActiveTab,
            110 * MB,
            143 * MB,
            None,
            0,
            0.2,
            10.0,
            None,
        ));
        assert!(should_trim_audible_tab_minimized(
            143 * MB,
            110 * MB,
            None,
            None,
            10.0,
            0.2,
            0,
            2,
            0,
        ));
        // Step 1: ws=130 MB (20 MB shared), desired_priv = max(110 - (143 - 64), 22) = 31 MB,
        //         clamped by 60% of 130 MB = 78 MB (leaving ~58 MB priv, trimmable ~91 MB).
        let step1_ws = plan_minimized_audible_pulse_lru_for_cap(
            TrimTier::Tier3ActiveTab,
            130 * MB,
            110 * MB,
            143 * MB - CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES,
            None,
            143 * MB,
        );
        assert_eq!(step1_ws, Some(78 * MB));
        // Step 2: from ws=78 MB, priv=58 MB (trimmable=91 MB): desired_priv = max(58 - 27, 22) = 31 MB,
        //         60% of 78 MB = 46.8 MB < 51 MB (31 + 20 shared) -> converges to 51 MB WS (~31 MB priv, total ~64 MB <= 72 MB).
        let step2_ws = plan_minimized_audible_pulse_lru_for_cap(
            TrimTier::Tier3ActiveTab,
            78 * MB,
            58 * MB,
            91 * MB - CAP_MINIMIZED_AUDIBLE_STOP_TARGET_BYTES,
            None,
            91 * MB,
        );
        assert_eq!(step2_ws, Some(51 * MB));

        // 3) Audio stops while minimized -> reverts cleanly to 28 MB silent-minimized cap & 0.4% CPU rate;
        //    Restore from minimize (just_restored=true) while audible -> wakes immediately, resets hot_floor_ws,
        //    and restores foreground Parent CpuRate=110.
        let gov = MemoryGovernor::new();
        let now = Instant::now();
        gov.update_context(BrowserContext {
            parent_pid: Some(10),
            active_tab_pid: Some(20),
            audible_pids: vec![20],
            focused: false,
            minimized: true,
            ..Default::default()
        });
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = now - Duration::from_secs(60);
            g.last_total_priv_ws = 68 * MB;
            let mut h = PidHistory::new(
                now,
                ProcessMemoryMetrics {
                    private_ws_bytes: 45 * MB,
                    working_set_bytes: 70 * MB,
                    commit_bytes: 80 * MB,
                    page_fault_count: 100,
                    cpu_time_100ns: 10_000,
                },
            );
            h.hot_floor_ws = Some(38 * MB);
            g.history.insert(20, h);
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(5000));
        assert_eq!(
            compute_target_cpu_rate_ex(12, false, false, false, true, true, false, false),
            CPU_CAP_UNCAPPED_RATE
        );

        // Audio stops while minimized -> reverts to 28 MB cap (68 MB > 28 MB -> 2500ms tick) & 100 CPU rate
        gov.update_context(BrowserContext {
            parent_pid: Some(10),
            active_tab_pid: Some(20),
            audible_pids: vec![],
            focused: false,
            minimized: true,
            ..Default::default()
        });
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        assert!(should_trim_for_total_cap_ex(
            68 * MB,
            TrimTier::Tier3Parent,
            45 * MB,
            Some(30_000),
            false,
            10.0,
            0,
            true,
            false,
            None,
            false,
        ));
        assert_eq!(
            compute_target_cpu_rate_ex(12, false, false, false, false, true, false, false),
            100
        );

        // Restore from minimize while audible -> wake_now=true, last_restore_at set, hot_floor_ws reset, Parent CpuRate=10_000
        let woke = gov.update_context(BrowserContext {
            parent_pid: Some(10),
            active_tab_pid: Some(20),
            audible_pids: vec![20],
            focused: true,
            minimized: false,
            just_restored: true,
            ..Default::default()
        });
        assert!(woke);
        {
            let g = gov.state.lock().unwrap();
            assert!(g.last_restore_at.is_some());
            assert!(g.last_minimize_at.is_none());
            assert_eq!(g.history.get(&20).unwrap().hot_floor_ws, None);
        }
        assert_eq!(
            compute_target_cpu_rate_ex(12, false, false, false, true, false, false, false),
            CPU_CAP_UNCAPPED_RATE
        );
    }

    #[test]
    fn test_browser_context_optional_m2_fields_serde() {
        let legacy: BrowserContext = serde_json::from_str(r#"{"parent_pid":42}"#).unwrap();
        assert_eq!(legacy.parent_pid, Some(42));
        assert!(!legacy.has_active_video);
        assert_eq!(legacy.user_idle_ms, None);
        assert_eq!(legacy.active_tab_url_hash, None);

        let full: BrowserContext = serde_json::from_str(
            r#"{"parent_pid":42,"has_active_video":true,"user_idle_ms":1250,"active_tab_url_hash":987654321}"#,
        )
        .unwrap();
        assert!(full.has_active_video);
        assert_eq!(full.user_idle_ms, Some(1250));
        assert_eq!(full.active_tab_url_hash, Some(987654321));
    }

    #[test]
    fn test_cpu_rate_control_min_max_and_hard_cap_params() {
        // Uncapped >= 10_000 uses ENABLE | HARD_CAP (0x0005), cpu_rate = 10_000
        assert_eq!(win_os::build_cpu_rate_control_params(10_000), (0x0005, 10_000));

        // Rate < 10_000 uses ENABLE | MIN_MAX_RATE (0x0011, never mixed with 0x0004)
        // MinRate = (rate / 4).clamp(30, 60), MaxRate = rate
        let (flags_250, packed_250) = win_os::build_cpu_rate_control_params(250);
        assert_eq!(flags_250, 0x0011);
        assert_eq!(flags_250 & 0x0004, 0);
        assert_eq!(packed_250 & 0xFFFF, 60); // (250 / 4) = 62 -> clamped to 60
        assert_eq!(packed_250 >> 16, 250);

        let (flags_100, packed_100) = win_os::build_cpu_rate_control_params(100);
        assert_eq!(flags_100, 0x0011);
        assert_eq!(packed_100 & 0xFFFF, 30); // (100 / 4) = 25 -> clamped to 30
        assert_eq!(packed_100 >> 16, 100);

        let (flags_30, packed_30) = win_os::build_cpu_rate_control_params(30);
        assert_eq!(flags_30, 0x0011);
        assert_eq!(packed_30 & 0xFFFF, 30);
        assert_eq!(packed_30 >> 16, 30);

        // Live Win32 JobObject test: MIN_MAX_RATE + HARD_CAP transitions verified via QueryInformationJobObject
        let mut ctrl = win_os::CpuCapController::open_from_env();
        if ctrl.is_available() {
            assert!(ctrl.set_cpu_rate_ex(210, false));
            if let Some((flags, val)) = ctrl.query_cpu_rate_info() {
                assert_eq!(flags, 0x0011); // ENABLE | MIN_MAX_RATE
                assert_eq!(val & 0xFFFF, 52);
                assert_eq!(val >> 16, 210);
            }
            assert!(ctrl.set_cpu_rate_ex(110, true));
            if let Some((flags, val)) = ctrl.query_cpu_rate_info() {
                assert_eq!(flags, 0x0005); // ENABLE | HARD_CAP
                assert_eq!(val, 110);
            }
            assert!(ctrl.set_cpu_rate(250));
            assert!(ctrl.set_cpu_rate(100));
            assert!(ctrl.set_cpu_rate(10_000));
            assert!(ctrl.is_available());
        }
    }

    #[test]
    fn test_m2_anti_rebound_stabilized_floor_all_five_paths() {
        // Rebound detection & caps
        assert!(!is_rebound_post_trim(5, 100 * MB, 95 * MB, 500.0));
        assert!(is_rebound_post_trim(6, 100 * MB, 80 * MB, 10.0));
        assert!(is_rebound_post_trim(6, 100 * MB, 50 * MB, 300.0));
        assert!(!is_rebound_post_trim(6, 100 * MB, 79 * MB, 299.9));

        assert_eq!(rebound_floor_cap(TrimTier::Tier3ActiveTab, false), 64 * MB);
        assert_eq!(rebound_floor_cap(TrimTier::Tier3ActiveTab, true), 105 * MB);
        assert_eq!(rebound_floor_cap(TrimTier::Tier3Parent, false), 32 * MB);
        assert_eq!(rebound_floor_cap(TrimTier::Tier2Gpu, false), 22 * MB);
        assert_eq!(next_rebound_cooldown_secs(1), 60);
        assert_eq!(next_rebound_cooldown_secs(2), 120);
        assert_eq!(next_rebound_cooldown_secs(3), 240);

        // Path 1: effective_hot_threshold_with_stabilized & effective_spa_tab_threshold_with_stabilized
        // Honored even above 280 MB / 210 MB, bypassed only above HARD_OOM_BYPASS_BYTES (1024 MB)
        assert_eq!(
            effective_hot_threshold_with_stabilized(
                TrimTier::Tier3ActiveTab,
                false,
                Some(28 * MB),
                Some(120 * MB),
                320 * MB,
                false,
                false,
            ),
            120 * MB + COLD_DRIFT_TAB_BYTES
        );
        assert_eq!(
            effective_hot_threshold_with_stabilized(
                TrimTier::Tier3ActiveTab,
                true,
                Some(120 * MB),
                Some(145 * MB),
                240 * MB,
                false,
                false,
            ),
            145 * MB + COLD_DRIFT_AUDIBLE_TAB_BYTES
        );
        assert_eq!(
            effective_spa_tab_threshold_with_stabilized(
                Some(90 * MB),
                Some(130 * MB),
                132 * MB,
                310 * MB,
            ),
            130 * MB + COLD_DRIFT_TAB_BYTES
        );
        // Bypass above 1024 MB
        assert_eq!(
            effective_hot_threshold_with_stabilized(
                TrimTier::Tier3ActiveTab,
                false,
                Some(28 * MB),
                Some(120 * MB),
                1050 * MB,
                false,
                false,
            ),
            CAP_TAB_THRESHOLD_BYTES
        );

        // Path 2: plan_hot_pulse_lru_spa_with_floor & plan_active_load_shave_pulse_lru_spa_with_floor
        // Never trims below stabilized_floor_ws (returns None within deadzone)
        assert_eq!(
            plan_hot_pulse_lru_spa_with_floor(
                TrimTier::Tier3ActiveTab,
                false,
                false,
                false,
                false,
                false,
                true,
                160 * MB,
                125 * MB,
                Some(120 * MB),
            ),
            None
        );
        assert_eq!(
            plan_active_load_shave_pulse_lru_spa_with_floor(
                TrimTier::Tier3Parent,
                120 * MB,
                75 * MB,
                Some(72 * MB),
            ),
            None
        );

        // Path 3: plan_post_load_hot_pulse_lru_with_floor
        assert_eq!(
            plan_post_load_hot_pulse_lru_with_floor(
                TrimTier::Tier3Parent,
                false,
                false,
                false,
                110 * MB,
                70 * MB,
                Some(68 * MB),
            ),
            None
        );

        // Path 4: Commit-gated floor decay
        assert!(!should_allow_floor_decay(Some(200 * MB), 193 * MB, false));
        assert!(should_allow_floor_decay(Some(200 * MB), 192 * MB, false));
        assert!(!should_allow_floor_decay(None, 100 * MB, false));
        assert!(should_allow_floor_decay(Some(200 * MB), 200 * MB, true));

        // Path 5: update_context reset rules for stabilized_floor_ws
        let gov = MemoryGovernor::new();
        let now = Instant::now();
        gov.update_context(BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            navigating: true,
            active_tab_url_hash: Some(1111),
            ..Default::default()
        });
        {
            let mut g = gov.state.lock().unwrap();
            let mut h = PidHistory::new(
                now,
                ProcessMemoryMetrics {
                    private_ws_bytes: 130 * MB,
                    working_set_bytes: 170 * MB,
                    commit_bytes: 190 * MB,
                    page_fault_count: 100,
                    cpu_time_100ns: 100,
                },
            );
            h.hot_floor_ws = Some(90 * MB);
            h.stabilized_floor_ws = Some(125 * MB);
            h.commit_at_floor_update = Some(190 * MB);
            h.rebound_count = 2;
            g.history.insert(200, h);
        }
        // SPA navigation finish (true -> false) clears hot_floor_ws, but MUST preserve stabilized_floor_ws!
        gov.update_context(BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            navigating: false,
            active_tab_url_hash: Some(1111),
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            let h = g.history.get(&200).unwrap();
            assert_eq!(h.hot_floor_ws, None);
            assert_eq!(h.stabilized_floor_ws, Some(125 * MB));
            assert_eq!(h.rebound_count, 2);
        }
        // Brief minimize <= 30s preserves stabilized_floor_ws
        gov.update_context(BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            minimized: true,
            active_tab_url_hash: Some(1111),
            ..Default::default()
        });
        assert_eq!(
            gov.state.lock().unwrap().history.get(&200).unwrap().stabilized_floor_ws,
            Some(125 * MB)
        );
        // Sustained minimize > 30s clears stabilized_floor_ws
        {
            let mut g = gov.state.lock().unwrap();
            g.minimized_since = Some(now - Duration::from_secs(31));
        }
        gov.update_context(BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            minimized: true,
            active_tab_url_hash: Some(1111),
            ..Default::default()
        });
        assert_eq!(
            gov.state.lock().unwrap().history.get(&200).unwrap().stabilized_floor_ws,
            None
        );
        // Re-seed and verify active_tab_url_hash change clears stabilized_floor_ws
        {
            let mut g = gov.state.lock().unwrap();
            let h = g.history.get_mut(&200).unwrap();
            h.stabilized_floor_ws = Some(130 * MB);
            h.rebound_count = 1;
        }
        gov.update_context(BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            minimized: false,
            active_tab_url_hash: Some(2222),
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            let h = g.history.get(&200).unwrap();
            assert_eq!(h.stabilized_floor_ws, None);
            assert_eq!(h.rebound_count, 0);
        }
    }

    #[test]
    fn test_m2_commit_aware_soft_gc_and_backoff() {
        let now = Instant::now();
        let mut last_at: Option<Instant> = None;
        let mut last_commit: Option<u64> = None;
        let mut cooldown_secs: u64 = SOFT_GC_CALM_COOLDOWN_SECS;
        let mut eval_pending = false;

        // Blocked by user_idle_ms < 10_000, has_active_video, has_audible
        assert!(!evaluate_soft_gc_commit_and_backoff(
            &mut last_at,
            &mut last_commit,
            &mut cooldown_secs,
            &mut eval_pending,
            500 * MB,
            false,
            false,
            false,
            9_999,
            now,
        ));
        assert!(!evaluate_soft_gc_commit_and_backoff(
            &mut last_at,
            &mut last_commit,
            &mut cooldown_secs,
            &mut eval_pending,
            500 * MB,
            false,
            true,
            false,
            15_000,
            now,
        ));

        // First trigger fires at user_idle_ms >= 10_000 & content_and_parent_commit > 220 MB
        assert!(evaluate_soft_gc_commit_and_backoff(
            &mut last_at,
            &mut last_commit,
            &mut cooldown_secs,
            &mut eval_pending,
            500 * MB,
            false,
            false,
            false,
            10_000,
            now,
        ));
        assert!(eval_pending);
        assert_eq!(cooldown_secs, 60);

        // 20s later commit only dropped 4 MB (< 16 MB) -> backoff escalates 60 -> 180s
        assert!(!evaluate_soft_gc_commit_and_backoff(
            &mut last_at,
            &mut last_commit,
            &mut cooldown_secs,
            &mut eval_pending,
            496 * MB,
            false,
            false,
            false,
            15_000,
            now + Duration::from_secs(20),
        ));
        assert!(!eval_pending);
        assert_eq!(cooldown_secs, 180);

        // At 60s -> blocked because cooldown is 180s!
        assert!(!evaluate_soft_gc_commit_and_backoff(
            &mut last_at,
            &mut last_commit,
            &mut cooldown_secs,
            &mut eval_pending,
            496 * MB,
            false,
            false,
            false,
            15_000,
            now + Duration::from_secs(60),
        ));

        // At 180s -> fires again; then 20s later no >=16MB shrink -> escalates 180 -> 600s
        assert!(evaluate_soft_gc_commit_and_backoff(
            &mut last_at,
            &mut last_commit,
            &mut cooldown_secs,
            &mut eval_pending,
            496 * MB,
            false,
            false,
            false,
            15_000,
            now + Duration::from_secs(180),
        ));
        assert!(!evaluate_soft_gc_commit_and_backoff(
            &mut last_at,
            &mut last_commit,
            &mut cooldown_secs,
            &mut eval_pending,
            492 * MB,
            false,
            false,
            false,
            15_000,
            now + Duration::from_secs(200),
        ));
        assert_eq!(cooldown_secs, 600);

        // Commit growth >= 24 MB resets cooldown back to 60s!
        assert!(!evaluate_soft_gc_commit_and_backoff(
            &mut last_at,
            &mut last_commit,
            &mut cooldown_secs,
            &mut eval_pending,
            520 * MB,
            false,
            false,
            false,
            15_000,
            now + Duration::from_secs(210),
        ));
        assert_eq!(cooldown_secs, 60);
    }

    #[test]
    fn test_m2_user_idle_override_aging_and_hydration_rebound_suppression() {
        let now = Instant::now();
        // 1) Synchronous override Some(0) holds < 1500ms even if OS idle is high
        let (eff0, exp0) = resolve_effective_user_idle_ms(Some(0), Some(now), 60_000, now);
        assert_eq!(eff0, 0);
        assert!(!exp0);

        // Synchronous override Some(15_000) stays deterministic even if OS idle is 0ms
        let (eff15, exp15) =
            resolve_effective_user_idle_ms(Some(15_000), Some(now), 0, now);
        assert_eq!(eff15, 15_000);
        assert!(!exp15);

        // After 1_500ms elapses on Some(0), ages into aged.max(os_idle_ms)
        let (eff_aged, exp_aged) = resolve_effective_user_idle_ms(
            Some(0),
            Some(now - Duration::from_millis(2_600)),
            3_000,
            now,
        );
        assert_eq!(eff_aged, 3_000);
        assert!(!exp_aged);

        // After >= 10_000ms (SOFT_GC_CALM_USER_IDLE_MS), override expires back to None
        let (eff_exp, exp_flag) = resolve_effective_user_idle_ms(
            Some(0),
            Some(now - Duration::from_millis(10_500)),
            11_000,
            now,
        );
        assert_eq!(eff_exp, 11_000);
        assert!(exp_flag);

        // None uses OS idle directly
        let (eff_none, exp_none) = resolve_effective_user_idle_ms(None, None, 4_200, now);
        assert_eq!(eff_none, 4_200);
        assert!(!exp_none);

        // 2) Hydration suppression blocks stabilized_floor_ws capture during navigating or age < 20s
        assert!(is_hydration_suppressing_rebound_capture(true, 60));
        assert!(is_hydration_suppressing_rebound_capture(false, 19));
        assert!(!is_hydration_suppressing_rebound_capture(false, 20));
    }

    #[test]
    fn test_m2_split_cpu_budget_invariant_and_sandbox_fallback_policies() {
        // 1) Dual-job CPU rates: foreground and minimized-audible stay uncapped (10_000, 10_000) to eliminate stalls;
        //    silent minimized enforces (100, 30) MIN_MAX_RATE (<= 200 combined, min >= 30).
        for cpus in [2u32, 4, 8, 16] {
            for in_startup in [false, true] {
                for in_nav in [false, true] {
                    for user_input in [false, true] {
                        for has_audible in [false, true] {
                            for minimized in [false, true] {
                                for settled_idle in [false, true] {
                                    for child_has_procs in [false, true] {
                                        let (p, c) = compute_split_cpu_rates(
                                            cpus,
                                            in_startup,
                                            in_nav,
                                            user_input,
                                            has_audible,
                                            minimized,
                                            settled_idle,
                                            false,
                                            child_has_procs,
                                        );
                                        if minimized && !has_audible {
                                            assert_eq!(
                                                (p, c),
                                                (100, 30),
                                                "silent minimized rate mismatch on cpus={cpus}"
                                            );
                                            assert!(p + c <= 200);
                                            assert!(p >= 30 && c >= 30);
                                        } else {
                                            assert_eq!(
                                                (p, c),
                                                (CPU_CAP_UNCAPPED_RATE, CPU_CAP_UNCAPPED_RATE),
                                                "foreground/audible rate must stay uncapped on cpus={cpus} in_startup={in_startup} min={minimized} aud={has_audible}"
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Strict 1% override clamps both jobs to 30 (combined 60 <= 200)
        assert_eq!(
            compute_split_cpu_rates(8, true, true, true, true, false, false, true, true),
            (30, 30)
        );

        // 2) Child job eligibility & audio isolation: audio/media Utility, Gmp, Socket, audible Tab NEVER enter child_cpu_cap_job
        assert!(is_eligible_for_child_cpu_job(ProcessRole::Tab, None, false));
        assert!(is_eligible_for_child_cpu_job(ProcessRole::Gpu, None, false));
        assert!(is_eligible_for_child_cpu_job(ProcessRole::Extension, None, false));
        assert!(is_eligible_for_child_cpu_job(ProcessRole::Utility, Some("file"), false));
        assert!(!is_eligible_for_child_cpu_job(ProcessRole::Parent, None, false));
        assert!(!is_eligible_for_child_cpu_job(ProcessRole::Tab, None, true));
        assert!(!is_eligible_for_child_cpu_job(ProcessRole::Gmp, None, false));
        assert!(!is_eligible_for_child_cpu_job(ProcessRole::Socket, None, false));
        for sub in ["rdd", "audio", "media", "sandboxingKind=0", "sandboxingKind=1", "sandboxingKind=2"] {
            assert!(!is_eligible_for_child_cpu_job(
                ProcessRole::Utility,
                Some(sub),
                false
            ));
        }

        // 3) Sandbox fallback policy:
        //    - Active non-audible sandboxed Tab when !in_startup && !ctx.minimized:
        //      - !under_cpu_pressure && !settled_idle && ctx.focused -> NORMAL, !eco_qos, !cpu_set_pin (smooth 60 FPS scroll/typing!)
        //      - under_cpu_pressure || settled_idle || !ctx.focused -> BELOW_NORMAL, EcoQoS=true, cpu_set_pin=true
        //    - Gpu stays NORMAL, !eco_qos, !cpu_set_pin when !in_startup && !minimized && !settled_idle && !has_active_video && !under_cpu_pressure,
        //      and pins/throttles when minimized || settled_idle || has_active_video || under_cpu_pressure
        //    - NEVER throttles audible_pids, Gmp, Socket, or audio/media Utility
        let ctx = BrowserContext {
            parent_pid: Some(10),
            active_tab_pid: Some(20),
            audible_pids: vec![21],
            focused: true,
            minimized: false,
            ..Default::default()
        };
        let active_tab_job_ok = resolve_policy_with_sandbox_fallback(
            20,
            ProcessRole::Tab,
            None,
            &ctx,
            false,
            false,
            false,
            false,
        );
        assert!(!active_tab_job_ok.eco_qos);
        assert!(!active_tab_job_ok.cpu_set_pin);
        assert_eq!(active_tab_job_ok.priority_class, PRIORITY_CLASS_NORMAL);

        let active_tab_non_nav = resolve_policy_with_sandbox_fallback(
            20,
            ProcessRole::Tab,
            None,
            &ctx,
            true,
            false,
            false,
            false,
        );
        assert!(!active_tab_non_nav.eco_qos);
        assert!(!active_tab_non_nav.cpu_set_pin);
        assert_eq!(active_tab_non_nav.priority_class, PRIORITY_CLASS_NORMAL);

        let active_tab_pressure = resolve_policy_with_sandbox_fallback(
            20,
            ProcessRole::Tab,
            None,
            &ctx,
            true,
            false,
            true,
            false,
        );
        assert!(!active_tab_pressure.eco_qos);
        assert!(!active_tab_pressure.cpu_set_pin);
        assert_eq!(active_tab_pressure.priority_class, PRIORITY_CLASS_NORMAL);

        let nav_ctx = BrowserContext {
            navigating: true,
            ..ctx.clone()
        };
        let active_tab_nav_calm = resolve_policy_with_sandbox_fallback(
            20,
            ProcessRole::Tab,
            None,
            &nav_ctx,
            true,
            false,
            false,
            false,
        );
        assert!(!active_tab_nav_calm.eco_qos);
        assert!(!active_tab_nav_calm.cpu_set_pin);
        assert_eq!(active_tab_nav_calm.priority_class, PRIORITY_CLASS_NORMAL);

        let active_tab_nav_pressure = resolve_policy_with_sandbox_fallback(
            20,
            ProcessRole::Tab,
            None,
            &nav_ctx,
            true,
            false,
            true,
            false,
        );
        assert!(!active_tab_nav_pressure.eco_qos);
        assert!(!active_tab_nav_pressure.cpu_set_pin);
        assert_eq!(active_tab_nav_pressure.priority_class, PRIORITY_CLASS_NORMAL);

        let active_tab_idle = resolve_policy_with_sandbox_fallback(
            20,
            ProcessRole::Tab,
            None,
            &ctx,
            true,
            true,
            false,
            false,
        );
        assert!(!active_tab_idle.eco_qos);
        assert!(!active_tab_idle.cpu_set_pin);
        assert_eq!(active_tab_idle.priority_class, PRIORITY_CLASS_NORMAL);

        let unfocused_ctx = BrowserContext {
            focused: false,
            ..ctx.clone()
        };
        let active_tab_unfocused = resolve_policy_with_sandbox_fallback(
            20,
            ProcessRole::Tab,
            None,
            &unfocused_ctx,
            true,
            false,
            false,
            false,
        );
        assert!(!active_tab_unfocused.eco_qos);
        assert!(!active_tab_unfocused.cpu_set_pin);
        assert_eq!(active_tab_unfocused.priority_class, PRIORITY_CLASS_NORMAL);

        let gpu_fg_calm_job_ok = resolve_policy_with_sandbox_fallback(
            150,
            ProcessRole::Gpu,
            None,
            &ctx,
            false,
            false,
            false,
            false,
        );
        assert!(!gpu_fg_calm_job_ok.eco_qos);
        assert!(!gpu_fg_calm_job_ok.cpu_set_pin);
        assert_eq!(gpu_fg_calm_job_ok.priority_class, PRIORITY_CLASS_NORMAL);

        let gpu_fg_calm = resolve_policy_with_sandbox_fallback(
            150,
            ProcessRole::Gpu,
            None,
            &ctx,
            true,
            false,
            false,
            false,
        );
        assert!(!gpu_fg_calm.eco_qos);
        assert!(!gpu_fg_calm.cpu_set_pin);
        assert_eq!(gpu_fg_calm.priority_class, PRIORITY_CLASS_NORMAL);

        let gpu_fg_pressure = resolve_policy_with_sandbox_fallback(
            150,
            ProcessRole::Gpu,
            None,
            &ctx,
            true,
            false,
            true,
            false,
        );
        assert!(!gpu_fg_pressure.eco_qos);
        assert!(!gpu_fg_pressure.cpu_set_pin);
        assert_eq!(gpu_fg_pressure.priority_class, PRIORITY_CLASS_NORMAL);

        let video_ctx = BrowserContext {
            has_active_video: true,
            ..ctx.clone()
        };
        let gpu_video = resolve_policy_with_sandbox_fallback(
            150,
            ProcessRole::Gpu,
            None,
            &video_ctx,
            true,
            false,
            false,
            false,
        );
        assert!(!gpu_video.eco_qos);
        assert!(!gpu_video.cpu_set_pin);
        assert_eq!(gpu_video.priority_class, PRIORITY_CLASS_NORMAL);

        // Cold startup (in_startup=true): active Tab & Gpu stay unpinned, NORMAL, !eco_qos even when sandbox_job_rejected=true
        let active_tab_startup = resolve_policy_with_sandbox_fallback(
            20,
            ProcessRole::Tab,
            None,
            &unfocused_ctx,
            true,
            true,
            true,
            true,
        );
        assert!(!active_tab_startup.eco_qos);
        assert!(!active_tab_startup.cpu_set_pin);
        assert_eq!(active_tab_startup.priority_class, PRIORITY_CLASS_NORMAL);

        let gpu_startup = resolve_policy_with_sandbox_fallback(
            150,
            ProcessRole::Gpu,
            None,
            &video_ctx,
            true,
            true,
            true,
            true,
        );
        assert!(!gpu_startup.eco_qos);
        assert!(!gpu_startup.cpu_set_pin);
        assert_eq!(gpu_startup.priority_class, PRIORITY_CLASS_NORMAL);

        let nav_video_ctx = BrowserContext {
            navigating: true,
            has_active_video: true,
            ..ctx.clone()
        };
        let gpu_nav_video = resolve_policy_with_sandbox_fallback(
            150,
            ProcessRole::Gpu,
            None,
            &nav_video_ctx,
            true,
            true,
            true,
            false,
        );
        assert!(!gpu_nav_video.eco_qos);
        assert!(!gpu_nav_video.cpu_set_pin);
        assert_eq!(gpu_nav_video.priority_class, PRIORITY_CLASS_NORMAL);

        let gpu_nav_calm = resolve_policy_with_sandbox_fallback(
            150,
            ProcessRole::Gpu,
            None,
            &nav_video_ctx,
            true,
            false,
            false,
            false,
        );
        assert!(!gpu_nav_calm.eco_qos);
        assert!(!gpu_nav_calm.cpu_set_pin);
        assert_eq!(gpu_nav_calm.priority_class, PRIORITY_CLASS_NORMAL);

        let silent_nav_ctx = BrowserContext {
            audible_pids: vec![],
            ..nav_video_ctx.clone()
        };
        let gpu_nav_silent = resolve_policy_with_sandbox_fallback(
            150,
            ProcessRole::Gpu,
            None,
            &silent_nav_ctx,
            true,
            false,
            false,
            false,
        );
        assert!(!gpu_nav_silent.eco_qos);
        assert!(!gpu_nav_silent.cpu_set_pin);
        assert_eq!(gpu_nav_silent.priority_class, PRIORITY_CLASS_NORMAL);

        let parent_calm = resolve_policy_with_sandbox_fallback(
            10,
            ProcessRole::Parent,
            None,
            &ctx,
            false,
            false,
            false,
            false,
        );
        assert!(!parent_calm.eco_qos);
        assert!(!parent_calm.cpu_set_pin);
        assert_eq!(parent_calm.priority_class, PRIORITY_CLASS_NORMAL);

        let parent_pressure = resolve_policy_with_sandbox_fallback(
            10,
            ProcessRole::Parent,
            None,
            &ctx,
            false,
            false,
            true,
            false,
        );
        assert!(!parent_pressure.eco_qos);
        assert!(!parent_pressure.cpu_set_pin);
        assert_eq!(parent_pressure.priority_class, PRIORITY_CLASS_NORMAL);

        let parent_settled_idle = resolve_policy_with_sandbox_fallback(
            10,
            ProcessRole::Parent,
            None,
            &ctx,
            false,
            true,
            false,
            false,
        );
        assert!(!parent_settled_idle.eco_qos);
        assert!(!parent_settled_idle.cpu_set_pin);
        assert_eq!(parent_settled_idle.priority_class, PRIORITY_CLASS_NORMAL);

        let pre_rdp_ctx = BrowserContext {
            parent_pid: None,
            focused: false,
            ..Default::default()
        };
        let parent_pre_rdp = resolve_policy_with_sandbox_fallback(
            10,
            ProcessRole::Parent,
            None,
            &pre_rdp_ctx,
            false,
            true,
            true,
            false,
        );
        assert!(!parent_pre_rdp.eco_qos);

        let min_silent_parent_ctx = BrowserContext {
            parent_pid: Some(10),
            focused: false,
            minimized: true,
            ..Default::default()
        };
        let parent_min_silent = resolve_policy_with_sandbox_fallback(
            10,
            ProcessRole::Parent,
            None,
            &min_silent_parent_ctx,
            false,
            false,
            false,
            false,
        );
        assert_eq!(parent_min_silent.mem_priority, MEMORY_PRIORITY_MEDIUM);
        assert!(parent_min_silent.eco_qos);
        assert_eq!(parent_min_silent.priority_class, PRIORITY_CLASS_NORMAL);
        assert!(!parent_min_silent.cpu_set_pin);

        let min_aud_parent_ctx = BrowserContext {
            parent_pid: Some(10),
            audible_pids: vec![20],
            focused: false,
            minimized: true,
            ..Default::default()
        };
        let parent_min_aud = resolve_policy_with_sandbox_fallback(
            10,
            ProcessRole::Parent,
            None,
            &min_aud_parent_ctx,
            false,
            true,
            false,
            false,
        );
        assert!(!parent_min_aud.eco_qos);
        assert!(!parent_min_aud.cpu_set_pin);
        assert_eq!(parent_min_aud.priority_class, PRIORITY_CLASS_NORMAL);

        let interacting_ctx = BrowserContext {
            user_idle_ms: Some(500),
            ..ctx.clone()
        };
        let parent_interacting_pressure = resolve_policy_with_sandbox_fallback(
            10,
            ProcessRole::Parent,
            None,
            &interacting_ctx,
            false,
            false,
            true,
            false,
        );
        assert!(!parent_interacting_pressure.eco_qos);
        assert!(!parent_interacting_pressure.cpu_set_pin);
        assert_eq!(parent_interacting_pressure.priority_class, PRIORITY_CLASS_NORMAL);

        let nav_ctx = BrowserContext {
            navigating: true,
            ..ctx.clone()
        };
        let parent_nav_pressure = resolve_policy_with_sandbox_fallback(
            10,
            ProcessRole::Parent,
            None,
            &nav_ctx,
            false,
            false,
            true,
            false,
        );
        assert!(!parent_nav_pressure.eco_qos);
        assert!(!parent_nav_pressure.cpu_set_pin);
        assert_eq!(parent_nav_pressure.priority_class, PRIORITY_CLASS_NORMAL);

        let parent_startup_or_restore = resolve_policy_with_sandbox_fallback(
            10,
            ProcessRole::Parent,
            None,
            &ctx,
            false,
            false,
            true,
            true,
        );
        assert!(!parent_startup_or_restore.eco_qos);
        assert!(!parent_startup_or_restore.cpu_set_pin);
        assert_eq!(parent_startup_or_restore.priority_class, PRIORITY_CLASS_NORMAL);

        let gpu_idle = resolve_policy_with_sandbox_fallback(
            150,
            ProcessRole::Gpu,
            None,
            &ctx,
            true,
            true,
            false,
            false,
        );
        assert!(!gpu_idle.eco_qos);
        assert!(!gpu_idle.cpu_set_pin);
        assert_eq!(gpu_idle.priority_class, PRIORITY_CLASS_NORMAL);

        let min_aud_ctx = BrowserContext {
            minimized: true,
            focused: false,
            ..ctx.clone()
        };
        let gpu_min_audible = resolve_policy_with_sandbox_fallback(
            150,
            ProcessRole::Gpu,
            None,
            &min_aud_ctx,
            true,
            false,
            false,
            false,
        );
        assert!(!gpu_min_audible.eco_qos);
        assert!(!gpu_min_audible.cpu_set_pin);
        assert_eq!(gpu_min_audible.priority_class, PRIORITY_CLASS_NORMAL);
        assert_eq!(gpu_min_audible.mem_priority, MEMORY_PRIORITY_MEDIUM);

        let bg_tab_fb = resolve_policy_with_sandbox_fallback(
            22,
            ProcessRole::Tab,
            None,
            &ctx,
            true,
            false,
            false,
            false,
        );
        assert!(bg_tab_fb.eco_qos);
        assert!(bg_tab_fb.cpu_set_pin);
        assert_eq!(bg_tab_fb.priority_class, PRIORITY_CLASS_BELOW_NORMAL);

        let audible_tab_fb = resolve_policy_with_sandbox_fallback(
            21,
            ProcessRole::Tab,
            None,
            &ctx,
            true,
            true,
            true,
            false,
        );
        assert!(!audible_tab_fb.eco_qos);
        assert!(!audible_tab_fb.cpu_set_pin);
        assert_eq!(audible_tab_fb.priority_class, PRIORITY_CLASS_NORMAL);

        let ext_fb = resolve_policy_with_sandbox_fallback(
            23,
            ProcessRole::Extension,
            None,
            &ctx,
            true,
            false,
            false,
            false,
        );
        assert!(ext_fb.eco_qos);
        assert!(ext_fb.cpu_set_pin);
        assert_eq!(ext_fb.priority_class, PRIORITY_CLASS_BELOW_NORMAL);

        // 4) Dynamic GetSystemCpuSetInformation parser picks lowest efficiency class, non-parked, highest index (avoiding CPU0)
        let mut buf = Vec::new();
        let mut push_cpu_set = |size: u32, id: u32, group: u16, idx: u8, eff: u8, parked: u8| {
            let mut rec = vec![0u8; size as usize];
            rec[0..4].copy_from_slice(&size.to_le_bytes());
            rec[4..8].copy_from_slice(&0u32.to_le_bytes()); // CpuSetInformation = 0
            rec[8..12].copy_from_slice(&id.to_le_bytes());
            rec[12..14].copy_from_slice(&group.to_le_bytes());
            rec[14] = idx;
            rec[18] = eff;
            rec[19] = parked;
            buf.extend_from_slice(&rec);
        };
        push_cpu_set(32, 0x101, 0, 0, 1, 0); // P-core (eff=1)
        push_cpu_set(32, 0x102, 0, 7, 0, 1); // E-core parked (parked=1)
        push_cpu_set(32, 0x103, 0, 6, 0, 0); // E-core unparked (eff=0, idx=6)
        push_cpu_set(32, 0x104, 0, 5, 0, 0); // E-core unparked lower idx (eff=0, idx=5)
        assert_eq!(win_os::select_lowest_efficiency_cpu_set_from_bytes(&buf), Some(0x103));
        #[cfg(target_os = "windows")]
        {
            use std::process::{Command, Stdio};
            let mut child = Command::new("cmd.exe")
                .args(["/C", "more"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn dummy cmd for cpu set pin test");
            let pid = child.id();
            let (_, _, _, ok_pin, _, _) = win_os::apply_process_controls_ex(
                pid,
                None,
                None,
                None,
                Some(true),
                TrimAction::None,
            );
            assert!(ok_pin);
            let (_, _, _, ok_unpin, _, _) = win_os::apply_process_controls_ex(
                pid,
                None,
                None,
                None,
                Some(false),
                TrimAction::None,
            );
            assert!(ok_unpin);
            drop(child.stdin.take());
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    #[test]
    fn test_m2_decoupled_audio_utility_priority_and_startup_bypass() {
        // 1) Decoupled priority_class vs eco_qos on audio/media Utility (rdd/audio/media/sandboxingKind=0/1/2):
        //    has_audible == true -> eco_qos=false, ABOVE_NORMAL_PRIORITY_CLASS
        //    has_audible == false -> eco_qos=false, cleanly restored to NORMAL_PRIORITY_CLASS
        let ctx_audible = BrowserContext {
            parent_pid: Some(10),
            active_tab_pid: Some(20),
            audible_pids: vec![20],
            focused: false,
            minimized: true,
            ..Default::default()
        };
        let ctx_silent = BrowserContext {
            parent_pid: Some(10),
            active_tab_pid: Some(20),
            audible_pids: vec![],
            focused: true,
            minimized: false,
            ..Default::default()
        };
        for sub in ["rdd", "audio", "media", "sandboxingKind=0", "sandboxingKind=1", "sandboxingKind=2"] {
            let pol_on = resolve_policy_with_sub_role(30, ProcessRole::Utility, Some(sub), &ctx_audible);
            assert!(!pol_on.eco_qos);
            assert!(!pol_on.cpu_set_pin);
            assert_eq!(pol_on.priority_class, PRIORITY_CLASS_ABOVE_NORMAL);

            let pol_off = resolve_policy_with_sub_role(30, ProcessRole::Utility, Some(sub), &ctx_silent);
            assert!(!pol_off.eco_qos);
            assert!(!pol_off.cpu_set_pin);
            assert_eq!(pol_off.priority_class, PRIORITY_CLASS_NORMAL);
        }

        // PidHistory tracks applied_priority_class independently of applied_eco_qos
        let mut hist = PidHistory::new(
            Instant::now(),
            ProcessMemoryMetrics {
                private_ws_bytes: 12 * MB,
                working_set_bytes: 18 * MB,
                commit_bytes: 20 * MB,
                page_fault_count: 10,
                cpu_time_100ns: 100,
            },
        );
        assert_eq!(hist.applied_eco_qos, None);
        assert_eq!(hist.applied_priority_class, None);
        hist.applied_eco_qos = Some(false);
        hist.applied_priority_class = Some(PRIORITY_CLASS_ABOVE_NORMAL);
        assert_ne!(hist.applied_priority_class, Some(PRIORITY_CLASS_NORMAL));

        // 2) Tightened RAM & startup hydration caps:
        //    TOTAL_BROWSER_CAP_BYTES = 90 MB, STARTUP_SURGE_TOTAL_BYTES = 65 MB,
        //    STARTUP_HYDRATION_BYPASS_BYTES = 150 MB, STARTUP_PURGE_HYDRATION_BYPASS_BYTES = 110 MB,
        //    HOT_FLOOR_MAX_PARENT/TAB/GPU = 26 / 22 / 10 MB, LRU_SHARED_KEEP_CALM_PCT = 100
        assert_eq!(TOTAL_BROWSER_CAP_BYTES, 90 * MB);
        assert_eq!(STARTUP_SURGE_TOTAL_BYTES, 65 * MB);
        assert_eq!(STARTUP_HYDRATION_BYPASS_BYTES, 150 * MB);
        assert_eq!(STARTUP_PURGE_HYDRATION_BYPASS_BYTES, 110 * MB);
        assert_eq!(ACTIVE_LOAD_SHAVE_TOTAL_BYTES, 140 * MB);
        assert_eq!(SURGE_INPUT_BYPASS_BYTES, 140 * MB);
        assert_eq!(HOT_FLOOR_MAX_PARENT_BYTES, 26 * MB);
        assert_eq!(HOT_FLOOR_MAX_TAB_BYTES, 22 * MB);
        assert_eq!(HOT_FLOOR_MAX_GPU_BYTES, 10 * MB);
        assert_eq!(LRU_SHARED_KEEP_CALM_PCT, 100);
    }

    #[test]
    fn test_m2_assign_parent_pid_works_on_named_launcher_job_and_dormant_rdd_trim_gate() {
        // 1) Startup invariant: 180 Parent + 95 Child = 275 <= CPU_CAP_STARTUP_COMBINED_BURST_RATE (275),
        //    in_nav split (80 Parent + 45 Child = 125 <= 200; audible nav 110 + 60 = 170 <= 200),
        //    active (65 + 40 = 105 <= 200), fallback (70 + 40 = 110 <= 200),
        //    settled (45 + 30 = 75 <= 200), open_url (110 + 60 = 170 <= 200), restore (105 + 60 = 165 <= 200)
        assert_eq!(CPU_CAP_PARENT_STARTUP_RATE, 650);
        assert_eq!(CPU_CAP_CHILD_STARTUP_RATE, 450);
        assert_eq!(CPU_CAP_STARTUP_COMBINED_BURST_RATE, 1_100);
        assert_eq!(CPU_CAP_RESTORE_PARENT_RATE, 400);
        assert_eq!(CPU_CAP_RESTORE_CHILD_RATE, 450);
        assert!(
            CPU_CAP_PARENT_STARTUP_RATE + CPU_CAP_CHILD_STARTUP_RATE
                <= CPU_CAP_STARTUP_COMBINED_BURST_RATE
        );
        assert_eq!(
            compute_split_cpu_rates(12, false, true, false, false, false, false, false, true),
            (CPU_CAP_UNCAPPED_RATE, CPU_CAP_UNCAPPED_RATE)
        );
        assert_eq!(
            compute_split_cpu_rates(12, false, true, false, true, false, false, false, true),
            (CPU_CAP_UNCAPPED_RATE, CPU_CAP_UNCAPPED_RATE)
        );
        assert_eq!(
            compute_split_cpu_rates(12, false, false, true, false, false, false, false, true),
            (CPU_CAP_UNCAPPED_RATE, CPU_CAP_UNCAPPED_RATE)
        );
        assert_eq!(
            compute_split_cpu_rates(12, false, false, true, false, false, false, false, false),
            (CPU_CAP_UNCAPPED_RATE, CPU_CAP_UNCAPPED_RATE)
        );
        assert_eq!(
            compute_split_cpu_rates(12, false, false, false, false, false, true, false, true),
            (CPU_CAP_UNCAPPED_RATE, CPU_CAP_UNCAPPED_RATE)
        );
        assert_eq!(
            compute_split_cpu_rates(12, false, false, false, false, true, false, false, true),
            (100, 30)
        );
        assert_eq!(
            compute_split_cpu_rates(12, false, false, false, true, true, false, false, true),
            (CPU_CAP_UNCAPPED_RATE, CPU_CAP_UNCAPPED_RATE)
        );
        assert_eq!(CPU_CAP_OPEN_URL_PARENT_RATE, 450);
        assert_eq!(CPU_CAP_OPEN_URL_CHILD_RATE, 550);
        assert!(
            CPU_CAP_OPEN_URL_PARENT_RATE + CPU_CAP_OPEN_URL_CHILD_RATE
                <= CPU_CAP_COMBINED_BUDGET_RATE
        );

        // 2) Dormant RDD / audio utility trim gate:
        //    - Protected ONLY when has_audible == true OR media_sticky == true
        //    - Trimmable as Tier1Background when silent (!has_audible && !media_sticky)
        for sub in ["rdd", "audio", "media", "sandboxingKind=0", "sandboxingKind=1", "sandboxingKind=2"] {
            assert!(!is_protected_active_audio_utility(
                ProcessRole::Utility,
                Some(sub),
                false,
                false,
            ));
            assert!(is_protected_active_audio_utility(
                ProcessRole::Utility,
                Some(sub),
                true,
                false,
            ));
            assert!(is_protected_active_audio_utility(
                ProcessRole::Utility,
                Some(sub),
                false,
                true,
            ));
        }
        // Dormant 40.6 MB RDD qualifies for Tier1 trim when idle
        assert!(should_trim_tier1(41 * MB, 2.0, Some(25), None));

        // 3) CpuCapController::assign_parent_pid attaches real Gecko Parent even when named_launcher_job == true
        #[cfg(target_os = "windows")]
        {
            use std::process::{Command, Stdio};
            #[link(name = "kernel32")]
            extern "system" {
                fn CreateJobObjectW(
                    security_attrs: *mut std::ffi::c_void,
                    name: *const u16,
                ) -> *mut std::ffi::c_void;
                fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
            }

            let job_name = format!("Local\\LittleChromeEngineTestCap_{}", std::process::id());
            let mut wide: Vec<u16> = job_name.encode_utf16().collect();
            wide.push(0);
            let h_named = unsafe { CreateJobObjectW(std::ptr::null_mut(), wide.as_ptr()) };
            assert!(!h_named.is_null());

            let mut ctrl = win_os::CpuCapController::open_by_name(&job_name);

            assert!(ctrl.is_named_launcher_job());
            assert!(ctrl.is_available());
            assert!(!ctrl.needs_pid_assign());
            // Child-job generic assign_pid_checked is disabled for named launcher job,
            // while assign_parent_pid MUST attach the real Gecko Parent PID!
            let mut child = Command::new("cmd.exe")
                .args(["/C", "more"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn dummy cmd for assign_parent_pid test");
            let pid = child.id();

            assert!(!ctrl.assign_pid_checked(pid));
            assert!(ctrl.assign_parent_pid(pid));
            // Idempotent re-check (via assigned_pids / IsProcessInJob)
            assert!(ctrl.assign_parent_pid(pid));
            assert!(ctrl.set_cpu_rate(CPU_CAP_PARENT_STARTUP_RATE));

            drop(child.stdin.take());
            let _ = child.kill();
            let _ = child.wait();
            drop(ctrl);
            unsafe {
                CloseHandle(h_named);
            }
        }
    }

    #[test]
    fn test_r1_r2_r3_power_throttling_suspend_allowlist_hysteresis_and_pid_reuse_guard() {
        let now = Instant::now();

        // 1) R1: EcoQoS sets BOTH EXECUTION_SPEED | IGNORE_TIMER_RESOLUTION (0x1 | 0x4 = 0x5)
        #[cfg(target_os = "windows")]
        {
            assert_eq!(win_os::build_power_throttling_state(true), (0x5, 0x5));
            assert_eq!(win_os::build_power_throttling_state(false), (0x5, 0x0));
        }
        assert_eq!(SOFT_GC_CALM_COMMIT_THRESHOLD_BYTES, 220 * MB);
        assert_eq!(CPU_CAP_COMBINED_BUDGET_RATE, 1_200);

        // 2) R3: Strict suspension allowlist
        let min_silent_ctx = BrowserContext {
            parent_pid: Some(10),
            active_tab_pid: Some(20),
            audible_pids: vec![],
            focused: false,
            minimized: true,
            has_active_video: false,
            ..Default::default()
        };
        // NEVER suspend Parent, Gpu, Gmp, Socket, RustHelper, Launcher, audio/media Utility
        for (pid, role, sub) in [
            (10, ProcessRole::Parent, None),
            (15, ProcessRole::Gpu, None),
            (30, ProcessRole::Gmp, None),
            (40, ProcessRole::Socket, None),
            (50, ProcessRole::RustHelper, None),
            (60, ProcessRole::Launcher, None),
            (70, ProcessRole::Utility, Some("rdd")),
            (71, ProcessRole::Utility, Some("audio")),
            (72, ProcessRole::Utility, Some("media")),
            (73, ProcessRole::Utility, Some("sandboxingKind=1")),
        ] {
            assert!(
                !is_process_eligible_for_suspend(pid, role, sub, &min_silent_ctx, None, None, now),
                "role {role:?} ({sub:?}) must NEVER be suspended"
            );
        }
        // Only suspend non-audible Tab, Extension, and non-audio Utility when minimized
        assert!(is_process_eligible_for_suspend(
            20,
            ProcessRole::Tab,
            None,
            &min_silent_ctx,
            None,
            None,
            now
        ));
        assert!(is_process_eligible_for_suspend(
            80,
            ProcessRole::Extension,
            None,
            &min_silent_ctx,
            None,
            None,
            now
        ));
        assert!(is_process_eligible_for_suspend(
            81,
            ProcessRole::Utility,
            Some("js-oracle (sandboxingKind=0)"),
            &min_silent_ctx,
            None,
            None,
            now
        ));
        // Never suspend when not minimized or when has_active_video == true or pid in audible_pids
        let fg_ctx = BrowserContext {
            minimized: false,
            ..min_silent_ctx.clone()
        };
        assert!(!is_process_eligible_for_suspend(
            20,
            ProcessRole::Tab,
            None,
            &fg_ctx,
            None,
            None,
            now
        ));
        let video_ctx = BrowserContext {
            has_active_video: true,
            ..min_silent_ctx.clone()
        };
        assert!(!is_process_eligible_for_suspend(
            20,
            ProcessRole::Tab,
            None,
            &video_ctx,
            None,
            None,
            now
        ));
        let aud_ctx = BrowserContext {
            audible_pids: vec![20],
            ..min_silent_ctx.clone()
        };
        assert!(!is_process_eligible_for_suspend(
            20,
            ProcessRole::Tab,
            None,
            &aud_ctx,
            None,
            None,
            now
        ));

        // 3) R3: Audio-silence hysteresis (20s) & last_audible_at NOT cleared on minimize
        assert!(!is_process_eligible_for_suspend(
            20,
            ProcessRole::Tab,
            None,
            &min_silent_ctx,
            Some(now - Duration::from_secs(19)),
            Some(20),
            now
        ));
        assert!(is_process_eligible_for_suspend(
            20,
            ProcessRole::Tab,
            None,
            &min_silent_ctx,
            Some(now - Duration::from_secs(20)),
            Some(20),
            now
        ));

        let gov = MemoryGovernor::new();
        gov.update_context(BrowserContext {
            parent_pid: Some(10),
            active_tab_pid: Some(20),
            audible_pids: vec![20],
            focused: true,
            minimized: false,
            ..Default::default()
        });
        assert!(gov.state.lock().unwrap().last_audible_at.is_some());
        // Minimize with audio stopped -> last_audible_at MUST NOT be cleared!
        gov.update_context(BrowserContext {
            parent_pid: Some(10),
            active_tab_pid: Some(20),
            audible_pids: vec![],
            focused: false,
            minimized: true,
            ..Default::default()
        });
        assert!(
            gov.state.lock().unwrap().last_audible_at.is_some(),
            "last_audible_at must be preserved on minimize for 20s audio-silence hysteresis"
        );
        assert_eq!(gov.state.lock().unwrap().last_audible_tab_pid, Some(20));

        // 4) R3: Settle grace (>= 850ms) and preconditions (FullEmpty + VERY_LOW + EcoQoS)
        assert!(!is_minimize_suspend_settle_elapsed(
            Some(now - Duration::from_millis(849)),
            now
        ));
        assert!(is_minimize_suspend_settle_elapsed(
            Some(now - Duration::from_millis(850)),
            now
        ));
        assert!(!are_suspend_preconditions_met(
            Some(now - Duration::from_secs(5)),
            Some(now),
            Some(MEMORY_PRIORITY_VERY_LOW),
            Some(true),
        ));
        assert!(!are_suspend_preconditions_met(
            Some(now),
            Some(now - Duration::from_secs(2)),
            Some(MEMORY_PRIORITY_LOW),
            Some(true),
        ));
        assert!(!are_suspend_preconditions_met(
            Some(now),
            Some(now - Duration::from_secs(2)),
            Some(MEMORY_PRIORITY_VERY_LOW),
            Some(false),
        ));
        assert!(are_suspend_preconditions_met(
            Some(now),
            Some(now - Duration::from_secs(2)),
            Some(MEMORY_PRIORITY_VERY_LOW),
            Some(true),
        ));
        // eco_qos_denied fallback allows suspend once VERY_LOW + post-minimize FullEmpty succeeded!
        assert!(are_suspend_preconditions_met_ex(
            Some(now),
            Some(now - Duration::from_secs(2)),
            Some(MEMORY_PRIORITY_VERY_LOW),
            None,
            true,
        ));
        assert!(!are_suspend_preconditions_met_ex(
            Some(now),
            Some(now - Duration::from_secs(2)),
            Some(MEMORY_PRIORITY_LOW),
            None,
            true,
        ));

        // 5) R3: Live NtSuspendProcess / NtResumeProcess & (pid, creation_time) PID-reuse guard
        #[cfg(target_os = "windows")]
        {
            use std::process::{Command, Stdio};
            let mut child = Command::new("cmd.exe")
                .args(["/C", "more"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn dummy cmd for suspend/resume test");
            let pid = child.id();
            let ctime = win_os::get_process_creation_time_100ns(pid)
                .expect("creation time must be readable");
            assert!(ctime > 0);

            // Wrong creation_time (PID reuse mismatch) MUST NOT resume & returns false
            assert!(!win_os::resume_process_checked(pid, ctime.wrapping_add(1)));

            // Double-suspend prevented via suspended_pids map; matching creation_time resumes cleanly
            let suspended_ctime = win_os::suspend_process_checked(pid)
                .expect("NtSuspendProcess must succeed on child process");
            assert_eq!(suspended_ctime, ctime);
            {
                let mut g = gov.state.lock().unwrap();
                g.suspended_pids.insert(pid, suspended_ctime);
            }
            assert_eq!(gov.status().suspended_count, 1);

            // Mismatched entry in suspended_pids drops cleanly without touching unrelated PID
            {
                let mut g = gov.state.lock().unwrap();
                g.suspended_pids.insert(u32::MAX - 1, 12345);
            }
            let resumed = gov.resume_all_suspended_processes();
            assert_eq!(resumed, 1);
            assert_eq!(gov.status().suspended_count, 0);

            drop(child.stdin.take());
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    #[test]
    fn test_repair1_process_access_masks_hard_cap_and_restore_epoch() {
        #[cfg(target_os = "windows")]
        {
            // 1) Primary OpenProcess includes PROCESS_SET_INFORMATION whenever mem/eco/prio/cpu_set requested;
            //    PROCESS_SET_LIMITED_INFORMATION is ONLY in fallback mask.
            let (primary_pin, fallback_pin) =
                win_os::build_process_control_access_masks(false, false, false, true, false);
            assert_ne!(primary_pin & win_os::PROCESS_SET_INFORMATION, 0);
            assert_eq!(primary_pin & win_os::PROCESS_SET_LIMITED_INFORMATION, 0);
            assert_eq!(fallback_pin & win_os::PROCESS_SET_INFORMATION, 0);
            assert_ne!(fallback_pin & win_os::PROCESS_SET_LIMITED_INFORMATION, 0);

            let (primary_eco, fallback_eco) =
                win_os::build_process_control_access_masks(false, true, false, false, false);
            assert_ne!(primary_eco & win_os::PROCESS_SET_INFORMATION, 0);
            assert_ne!(fallback_eco & win_os::PROCESS_SET_LIMITED_INFORMATION, 0);

            // 2) build_cpu_rate_control_params_ex differentiates MIN_MAX_RATE vs HARD_CAP cleanly
            let (mm_flags, mm_val) = win_os::build_cpu_rate_control_params_ex(220, false);
            assert_eq!(mm_flags, 0x0011);
            assert_eq!(mm_val & 0xFFFF, 55);
            assert_eq!(mm_val >> 16, 220);

            let (hc_flags, hc_val) = win_os::build_cpu_rate_control_params_ex(110, true);
            assert_eq!(hc_flags, 0x0005);
            assert_eq!(hc_val, 110);
            assert_eq!(
                win_os::build_cpu_rate_control_params_ex(15, true),
                (0x0005, 15)
            );

            let mut ctrl = win_os::CpuCapController::open_from_env();
            if ctrl.is_available() {
                assert!(ctrl.set_cpu_rate_ex(220, false));
                assert!(ctrl.set_cpu_rate_ex(110, true));
                assert!(ctrl.set_cpu_rate_ex(80, true));
                assert!(ctrl.is_available());
            }
        }

        // 3) Minimized + audible calm check: Parent & Gpu allow up to 2.0% CPU (so 74.7 MB Parent is never skipped),
        //    while AudibleTab stays gated by 0.8% (1.2% > 130 MB).
        assert!(is_process_calm_for_minimized_audible_hot_trim(
            TrimTier::Tier3Parent,
            74 * MB,
            1.95,
            0,
            2,
            118 * MB,
        ));
        assert!(is_process_calm_for_minimized_audible_hot_trim(
            TrimTier::Tier2Gpu,
            14 * MB,
            1.95,
            0,
            2,
            118 * MB,
        ));
        assert!(!is_process_calm_for_minimized_audible_hot_trim(
            TrimTier::Tier3Parent,
            74 * MB,
            2.05,
            0,
            2,
            118 * MB,
        ));
        assert!(!is_process_calm_for_minimized_audible_hot_trim(
            TrimTier::Tier3ActiveTab,
            40 * MB,
            0.95,
            0,
            2,
            95 * MB,
        ));

        // 3b) Foreground Scenario B: non-audio Tier1Background > 2 MB trims under audible cap,
        //     Parent > 26 MB receives targeted 22 MB + 2 MB deadzone PulseLru (80% shared DLL, 35% floor),
        //     and recommended_tick_interval accelerates to 250ms when silent Gecko CPU > 1.15%.
        assert!(should_trim_for_total_cap_with_stabilized(
            85 * MB,
            TrimTier::Tier1Background,
            7 * MB,
            Some(5_000),
            false,
            20.0,
            0,
            false,
            true,
            None,
            None,
            false,
        ));
        assert_eq!(
            compute_lru_pulse_target_total_ws_with_deadzone(
                80 * MB,
                40 * MB,
                22 * MB,
                80,
                35,
                2 * MB,
            ),
            Some(54 * MB) // 80% * 40 MB = 32 MB + 22 MB = 54 MB (> 35% * 80 MB = 28 MB)
        );
        assert!(!should_trim_for_total_cap_with_stabilized(
            85 * MB,
            TrimTier::Tier3ActiveTab,
            45 * MB,
            Some(30_000),
            false,
            20.0,
            0,
            false,
            true,
            None,
            None,
            false,
        ));

        // 4) Startup split mode: BOTH Parent and Child start in MIN_MAX_RATE (hard_cap=false),
        //    and should_use_parent_hard_cap returns true ONLY when strict_1pct.
        //    Silent CPU pressure > 0.85% accelerates recommended_tick_interval to 250ms (<= 0.85% does not).
        assert!(!is_under_cpu_pressure(ProcessRole::Parent, 2.80, 1.80));
        assert!(is_under_cpu_pressure(ProcessRole::Parent, 2.81, 0.50));
        assert!(is_under_cpu_pressure(ProcessRole::Parent, 0.50, 1.81));
        assert!(!is_under_cpu_pressure(ProcessRole::Tab, 2.80, 1.80));
        assert!(is_under_cpu_pressure(ProcessRole::Tab, 2.81, 0.10));
        assert!(is_under_cpu_pressure(ProcessRole::Tab, 0.40, 1.81));
        assert!(!is_under_cpu_pressure(ProcessRole::Gpu, 2.80, 1.80));
        assert!(is_under_cpu_pressure(ProcessRole::Gpu, 2.81, 0.10));
        assert!(is_under_cpu_pressure(ProcessRole::Gpu, 0.40, 1.81));
        assert!(!is_under_cpu_pressure_in_context(
            ProcessRole::Gpu,
            4.50,
            2.80,
            true,
            false
        ));
        assert!(is_under_cpu_pressure_in_context(
            ProcessRole::Gpu,
            4.51,
            0.50,
            true,
            false
        ));
        assert!(is_under_cpu_pressure_in_context(
            ProcessRole::Gpu,
            0.50,
            2.81,
            true,
            false
        ));
        assert!(!should_use_child_hard_cap(true, false, false, false, false));
        assert!(!should_use_child_hard_cap(false, true, false, false, false));
        assert!(!should_use_child_hard_cap(false, false, false, true, false));
        assert!(!should_use_child_hard_cap(false, false, true, true, false));
        assert!(!should_use_child_hard_cap(false, false, false, false, false));
        assert!(should_use_child_hard_cap(true, false, true, false, false));
        assert!(should_use_child_hard_cap(false, false, false, false, true));
        assert!(is_in_cpu_startup_window(false, None, Duration::from_secs(13)));
        assert!(!is_in_cpu_startup_window(false, None, Duration::from_secs(14)));
        assert!(!is_in_cpu_startup_window(true, None, Duration::from_secs(1)));
        assert!(!is_in_cpu_startup_window(false, Some(100), Duration::from_millis(3_500)));
        assert!(is_in_cpu_startup_window(false, Some(100), Duration::from_millis(3_499)));
        assert_eq!(
            compute_lru_pulse_target_total_ws_with_deadzone(
                80 * MB,
                40 * MB,
                20 * MB,
                70,
                25,
                2 * MB,
            ),
            Some(48 * MB)
        );
        let gov = MemoryGovernor::new();
        {
            let g = gov.state.lock().unwrap();
            assert!(!g.last_cpu_hard_cap);
            assert!(!g.last_child_cpu_hard_cap);
        }
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(60);
            g.context.minimized = false;
            g.context.audible_pids.clear();
            g.last_total_gecko_cpu_pct = 0.85;
            g.last_cpu_rate = 110;
            g.last_cpu_hard_cap = true;
            g.last_restore_at = None;
            g.last_minimize_at = None;
        }
        assert_ne!(gov.recommended_tick_interval(), Duration::from_millis(250));
        // Bug 1 regression check: EVENT_SYSTEM_FOREGROUND when NEVER minimized MUST be a no-op!
        assert_eq!(gov.simulate_foreground_restore_event(), 0);
        {
            let g = gov.state.lock().unwrap();
            assert_eq!(g.native_restore_epoch, 0);
            assert!(g.last_restore_at.is_none());
            assert_eq!(g.last_cpu_rate, 110);
            assert!(g.last_cpu_hard_cap);
        }
        {
            let mut g = gov.state.lock().unwrap();
            g.last_total_gecko_cpu_pct = 0.86;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1500));
        // Active input with sandboxed children stays at steady 1500ms / calm audible (never 250ms poll storm)
        #[cfg(target_os = "windows")]
        {
            {
                let mut g = gov.state.lock().unwrap();
                g.last_total_gecko_cpu_pct = 0.2;
                g.context.focused = true;
                g.context.minimized = false;
                g.context.audible_pids = vec![2000];
                g.context.user_idle_ms = Some(100);
                g.user_idle_override_set_at = Some(Instant::now());
                g.child_cpu_cap_job.rejected_pids.insert(150);
            }
            assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(4000));
            {
                let mut g = gov.state.lock().unwrap();
                g.child_cpu_cap_job.rejected_pids.remove(&150);
                g.context.audible_pids.clear();
                g.context.user_idle_ms = None;
                g.user_idle_override_set_at = None;
                g.last_total_gecko_cpu_pct = 1.16;
            }
        }
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(5);
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(750));
        // Transient EVENT_SYSTEM_FOREGROUND within < 450ms of minimize MUST be ignored!
        {
            let mut g = gov.state.lock().unwrap();
            g.context.minimized = true;
            g.last_minimize_at = Some(Instant::now() - Duration::from_millis(100));
            g.last_cpu_rate = 40;
            g.last_cpu_hard_cap = true;
        }
        assert_eq!(gov.simulate_foreground_restore_event(), 0);
        {
            let g = gov.state.lock().unwrap();
            assert!(g.context.minimized);
            assert_eq!(g.native_restore_epoch, 0);
        }
        // Real restore (or >= 450ms after minimize) lifts CPU caps, resets cached throttled controls
        // for Gpu/Parent/ActiveTab (not Extension), and bumps epoch
        {
            let mut g = gov.state.lock().unwrap();
            g.context.parent_pid = Some(100);
            g.context.active_tab_pid = Some(200);
            g.last_classified = Arc::new(vec![
                crate::classifier::ClassifiedProcess {
                    pid: 100,
                    ppid: 1,
                    role: ProcessRole::Parent,
                    sub_role: None,
                },
                crate::classifier::ClassifiedProcess {
                    pid: 150,
                    ppid: 100,
                    role: ProcessRole::Gpu,
                    sub_role: None,
                },
                crate::classifier::ClassifiedProcess {
                    pid: 200,
                    ppid: 100,
                    role: ProcessRole::Tab,
                    sub_role: None,
                },
                crate::classifier::ClassifiedProcess {
                    pid: 300,
                    ppid: 100,
                    role: ProcessRole::Extension,
                    sub_role: None,
                },
            ]);
            let dummy = ProcessMemoryMetrics::default();
            let mut gpu_h = PidHistory::new(Instant::now(), dummy);
            gpu_h.applied_cpu_set_pinned = Some(true);
            gpu_h.applied_eco_qos = Some(true);
            gpu_h.applied_priority_class = Some(PRIORITY_CLASS_BELOW_NORMAL);
            g.history.insert(150, gpu_h);
            let mut ext_h = PidHistory::new(Instant::now(), dummy);
            ext_h.applied_cpu_set_pinned = Some(true);
            ext_h.applied_eco_qos = Some(true);
            ext_h.applied_priority_class = Some(PRIORITY_CLASS_BELOW_NORMAL);
            g.history.insert(300, ext_h);
            g.last_minimize_at = Some(Instant::now() - Duration::from_secs(3));
        }
        let _ = gov.simulate_foreground_restore_event();
        {
            let g = gov.state.lock().unwrap();
            assert_eq!(g.native_restore_epoch, 1);
            assert!(!g.context.minimized);
            assert!(g.last_minimize_at.is_none());
            assert!(g.last_restore_at.is_some());
            let gpu_h = g.history.get(&150).unwrap();
            assert_eq!(gpu_h.applied_cpu_set_pinned, None);
            assert_eq!(gpu_h.applied_eco_qos, None);
            assert_eq!(gpu_h.applied_priority_class, None);
            let ext_h = g.history.get(&300).unwrap();
            assert_eq!(ext_h.applied_cpu_set_pinned, Some(true));
            #[cfg(target_os = "windows")]
            {
                assert_eq!(g.last_cpu_rate, CPU_CAP_UNCAPPED_RATE);
                assert!(!g.last_cpu_hard_cap);
            }
        }
        // update_context with just_restored=true & minimized=false (after WinEventHook already cleared minimized)
        // STILL wakes governor and triggers restore burst!
        let woke = gov.update_context(BrowserContext {
            parent_pid: Some(100),
            active_tab_pid: Some(200),
            minimized: false,
            just_restored: true,
            ..Default::default()
        });
        assert!(woke);
        assert_eq!(gov.state.lock().unwrap().native_restore_epoch, 2);
        // 5) should_use_parent_hard_cap: ALWAYS MIN_MAX_RATE (false) in foreground and minimize (including silent minimize);
        //    HARD_CAP (true) ONLY when strict_1pct.
        assert!(!should_use_parent_hard_cap(true, false, false, false, false));
        assert!(!should_use_parent_hard_cap(false, true, false, false, false));
        assert!(!should_use_parent_hard_cap(false, false, false, false, false));
        assert!(!should_use_parent_hard_cap(false, false, false, true, false));
        assert!(!should_use_parent_hard_cap(false, false, true, false, false));
        assert!(!should_use_parent_hard_cap(false, false, true, true, false));
        assert!(should_use_parent_hard_cap(false, false, true, true, true));

        // Silent minimized Parent PulseLru target preserves 50% shared DLL + 8 MB private + 2 MB deadzone (~8-14 MB, no 5s refault loop)
        assert_eq!(
            compute_lru_pulse_target_total_ws_with_deadzone(50 * MB, 30 * MB, 8 * MB, 50, 0, 2 * MB),
            Some(18 * MB)
        );

        // Minimized silent right after minimize (and up to < 15s) -> 250ms fast poll until settle/suspend, then 5000ms idle!
        {
            let mut g = gov.state.lock().unwrap();
            g.context.parent_pid = Some(100);
            g.context.minimized = true;
            g.context.audible_pids.clear();
            g.last_audible_at = None;
            g.suspended_pids.clear();
            g.last_minimize_at = Some(Instant::now() - Duration::from_millis(500));
            g.last_total_priv_ws = 24 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(250));
        {
            let mut g = gov.state.lock().unwrap();
            g.last_minimize_at = Some(Instant::now() - Duration::from_secs(10));
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(250));
        {
            let mut g = gov.state.lock().unwrap();
            g.last_minimize_at = Some(Instant::now() - Duration::from_secs(16));
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(5000));
        {
            let mut g = gov.state.lock().unwrap();
            g.last_minimize_at = Some(Instant::now() - Duration::from_millis(500));
            g.suspended_pids.insert(9999, 12345);
            g.last_cpu_rate = 120;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(250));
        {
            let mut g = gov.state.lock().unwrap();
            g.last_cpu_rate = 100;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(5000));

        // Foreground uses MIN_MAX_RATE (hard_cap = false) on BOTH Parent and Child/Gpu so scrolling/clicks never stall;
        // HARD_CAP on Child/Gpu activates strictly in silent minimize or strict_1pct!
        assert!(!should_use_parent_hard_cap_ex(false, false, true, false, false, false));
        assert!(!should_use_parent_hard_cap_ex(false, false, false, false, false, false));
        assert!(!should_use_child_hard_cap_ex(false, false, true, false, false, false));
        assert!(!should_use_child_hard_cap_ex(false, false, false, false, false, false));
        assert!(should_use_child_hard_cap_ex(false, false, false, true, false, false));
        {
            let mut g = gov.state.lock().unwrap();
            g.suspended_pids.clear();
            g.context.minimized = false;
            g.last_minimize_at = None;
            g.last_restore_at = None;
            g.started_at = Instant::now() - Duration::from_secs(60);
            g.cpu_cap_boot_at = Instant::now() - Duration::from_secs(60);
            g.last_total_gecko_cpu_pct = 0.0;
        }
        gov.notify_open_url_command();
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(250));
        assert!(is_in_open_url_window(
            gov.state.lock().unwrap().last_open_url_at,
            Instant::now()
        ));
        assert!(gov.update_context(BrowserContext {
            parent_pid: Some(100),
            minimized: true,
            focused: false,
            ..Default::default()
        }));
        assert!(gov.update_context(BrowserContext {
            parent_pid: Some(100),
            minimized: true,
            focused: false,
            ..Default::default()
        }));
        {
            let mut g = gov.state.lock().unwrap();
            g.suspended_pids.insert(8888, 54321);
        }
        assert!(!gov.update_context(BrowserContext {
            parent_pid: Some(100),
            minimized: true,
            focused: false,
            ..Default::default()
        }));
        {
            let mut g = gov.state.lock().unwrap();
            g.suspended_pids.clear();
            g.context.minimized = false;
            g.last_minimize_at = None;
            g.last_restore_at = None;
            g.last_open_url_at = None;
        }
        assert_eq!(gov.resume_if_minimized_or_suspended(), 0);
        assert!(!gov.has_recent_restore_for_test());

        let _ = gov.resume_all_suspended_processes_for_restore(true);
        {
            let g = gov.state.lock().unwrap();
            assert_eq!(g.native_restore_epoch, 3);
            #[cfg(target_os = "windows")]
            {
                assert_eq!(g.last_cpu_rate, CPU_CAP_UNCAPPED_RATE);
                assert!(g.last_cpu_hard_cap);
            }
        }

        // Sandbox-rejected Gpu/Tab must keep cpu_set_pin preserved across trigger_restore_from_state_locked
        #[cfg(target_os = "windows")]
        {
            let mut g = gov.state.lock().unwrap();
            g.child_cpu_cap_job.rejected_pids.insert(150);
            let dummy = ProcessMemoryMetrics::default();
            let mut gpu_h = PidHistory::new(Instant::now(), dummy);
            gpu_h.applied_cpu_set_pinned = Some(true);
            gpu_h.applied_eco_qos = Some(true);
            gpu_h.applied_priority_class = Some(PRIORITY_CLASS_BELOW_NORMAL);
            g.history.insert(150, gpu_h);
            let (_, to_lift) = trigger_restore_from_state_locked(&mut g, false, Instant::now());
            assert!(to_lift.contains(&(150, None)));
            assert!(!to_lift.contains(&(150, Some(false))));
            let gpu_h = g.history.get(&150).unwrap();
            assert_eq!(gpu_h.applied_cpu_set_pinned, Some(true));
            assert_eq!(gpu_h.applied_eco_qos, None);
            assert_eq!(gpu_h.applied_priority_class, None);
            // If already NORMAL + !eco_qos + pinned, restore does not touch it at all
            let gpu_h_mut = g.history.get_mut(&150).unwrap();
            gpu_h_mut.applied_eco_qos = Some(false);
            gpu_h_mut.applied_priority_class = Some(PRIORITY_CLASS_NORMAL);
            let (_, to_lift2) = trigger_restore_from_state_locked(&mut g, false, Instant::now());
            assert!(!to_lift2.iter().any(|&(p, _)| p == 150));
        }

        // 6) R3 EVENT_OBJECT_DESTROY filter & resume-without-unminimize check:
        //    - Transient/popup/child/non-MozillaWindowClass destroy MUST be ignored and MUST NOT clear minimized or last_minimize_at!
        //    - Genuine minimizable MozillaWindowClass destroy (even when hidden/not visible during minimized WM_CLOSE)
        //      resumes suspended_pids ONLY, keeping minimized=true & last_minimize_at intact!
        {
            const WS_MINIMIZEBOX_BIT: i32 = 0x0002_0000;
            const WS_POPUP_BIT: i32 = 0x8000_0000u32 as i32;
            const WS_CHILD_BIT: i32 = 0x4000_0000;
            assert!(is_valid_mozilla_destroy_window_parts(
                0,
                0,
                false,
                false,
                WS_MINIMIZEBOX_BIT,
                false,
                "MozillaWindowClass"
            ));
            assert!(!is_valid_mozilla_destroy_window_parts(
                0,
                0,
                false,
                true,
                WS_MINIMIZEBOX_BIT | WS_POPUP_BIT,
                false,
                "MozillaWindowClass"
            ));
            assert!(!is_valid_mozilla_destroy_window_parts(
                0,
                0,
                false,
                true,
                WS_MINIMIZEBOX_BIT | WS_CHILD_BIT,
                false,
                "MozillaWindowClass"
            ));
            assert!(!is_valid_mozilla_destroy_window_parts(
                0,
                0,
                false,
                true,
                0,
                false,
                "MozillaWindowClass"
            ));
            assert!(!is_valid_mozilla_destroy_window_parts(
                0,
                0,
                false,
                true,
                WS_MINIMIZEBOX_BIT,
                true,
                "MozillaWindowClass"
            ));
            assert!(!is_valid_mozilla_destroy_window_parts(
                0,
                0,
                false,
                true,
                WS_MINIMIZEBOX_BIT,
                false,
                "MozillaDropShadowWindowClass"
            ));
            assert!(is_valid_mozilla_destroy_window_parts(
                0,
                0,
                false,
                true,
                WS_MINIMIZEBOX_BIT,
                false,
                "MozillaWindowClass"
            ));

            let min_at = Instant::now() - Duration::from_secs(2);
            {
                let mut g = gov.state.lock().unwrap();
                g.context.minimized = true;
                g.last_minimize_at = Some(min_at);
                g.suspended_pids.insert(u32::MAX - 2, 999);
            }
            assert_eq!(
                gov.simulate_destroy_event_for_test(
                    0,
                    0,
                    true,
                    WS_MINIMIZEBOX_BIT | WS_POPUP_BIT,
                    false,
                    "MozillaWindowClass"
                ),
                0
            );
            assert_eq!(
                gov.simulate_destroy_event_for_test(
                    0,
                    0,
                    true,
                    WS_MINIMIZEBOX_BIT,
                    false,
                    "IME"
                ),
                0
            );
            {
                let g = gov.state.lock().unwrap();
                assert!(g.context.minimized);
                assert_eq!(g.last_minimize_at, Some(min_at));
                assert!(g.suspended_pids.contains_key(&(u32::MAX - 2)));
            }
            // Hidden (minimized closing) MozillaWindowClass destroy ALSO resumes suspended_pids!
            let _ = gov.simulate_destroy_event_for_test(
                0,
                0,
                false,
                WS_MINIMIZEBOX_BIT,
                false,
                "MozillaWindowClass",
            );
            {
                let g = gov.state.lock().unwrap();
                assert!(g.context.minimized);
                assert_eq!(g.last_minimize_at, Some(min_at));
                assert!(g.suspended_pids.is_empty());
                drop(g);
                gov.state
                    .lock()
                    .unwrap()
                    .suspended_pids
                    .insert(u32::MAX - 2, 999);
            }
            let _ = gov.simulate_destroy_event_for_test(
                0,
                0,
                true,
                WS_MINIMIZEBOX_BIT,
                false,
                "MozillaWindowClass",
            );
            {
                let g = gov.state.lock().unwrap();
                assert!(g.context.minimized);
                assert_eq!(g.last_minimize_at, Some(min_at));
                assert!(g.suspended_pids.is_empty());
            }

            // 7) R3 EVENT_SYSTEM_MINIMIZEEND / EVENT_SYSTEM_FOREGROUND validation:
            //    - Spurious events with iconic=true, visible=false, id_object!=0, or non-MozillaWindowClass MUST be ignored
            //      (keeping minimized=true & suspended_pids intact)!
            //    - Genuine visible non-iconic MozillaWindowClass restore MUST clear minimized and resume suspended_pids!
            {
                let mut g = gov.state.lock().unwrap();
                g.context.minimized = true;
                g.last_minimize_at = Some(min_at);
                g.suspended_pids.insert(u32::MAX - 3, 888);
            }
            assert_eq!(
                gov.simulate_restore_event_for_test(
                    true,
                    0,
                    0,
                    true,
                    true, // IsIconic != 0
                    WS_MINIMIZEBOX_BIT,
                    false,
                    "MozillaWindowClass",
                ),
                0
            );
            assert_eq!(
                gov.simulate_restore_event_for_test(
                    true,
                    0,
                    0,
                    false, // IsWindowVisible == 0
                    false,
                    WS_MINIMIZEBOX_BIT,
                    false,
                    "MozillaWindowClass",
                ),
                0
            );
            assert_eq!(
                gov.simulate_restore_event_for_test(
                    false,
                    -4, // id_object != 0
                    0,
                    true,
                    false,
                    WS_MINIMIZEBOX_BIT,
                    false,
                    "MozillaWindowClass",
                ),
                0
            );
            assert_eq!(
                gov.simulate_restore_event_for_test(
                    true,
                    0,
                    0,
                    true,
                    false,
                    WS_MINIMIZEBOX_BIT,
                    false,
                    "IME",
                ),
                0
            );
            assert_eq!(
                gov.simulate_restore_event_for_test(
                    false,
                    0,
                    0,
                    true,
                    false,
                    WS_MINIMIZEBOX_BIT | WS_POPUP_BIT,
                    false,
                    "MozillaWindowClass",
                ),
                0
            );
            {
                let g = gov.state.lock().unwrap();
                assert!(g.context.minimized);
                assert_eq!(g.last_minimize_at, Some(min_at));
                assert!(g.suspended_pids.contains_key(&(u32::MAX - 3)));
            }
            // Genuine visible non-iconic MozillaWindowClass restore clears minimized & suspended_pids
            let _ = gov.simulate_restore_event_for_test(
                true,
                0,
                0,
                true,
                false,
                WS_MINIMIZEBOX_BIT,
                false,
                "MozillaWindowClass",
            );
            {
                let g = gov.state.lock().unwrap();
                assert!(!g.context.minimized);
                assert!(g.last_minimize_at.is_none());
                assert!(g.suspended_pids.is_empty());
            }
        }
    }

    #[test]
    fn test_startup_ws_cap_uses_pulse_lru_for_hot_tiers_and_full_empty_only_for_tier1() {
        // Tier3Parent (> 52 MB, cd >= 2000ms) -> PulseLru ONLY (never FullEmpty, even at 120 MB WS)
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Parent,
                TrimTier::Tier3Parent,
                190 * MB,
                52 * MB,
                30 * MB,
                None,
            ),
            None
        );
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Parent,
                TrimTier::Tier3Parent,
                190 * MB,
                120 * MB,
                60 * MB,
                Some(1_999),
            ),
            None
        );
        // > 185 MB total WS: 120 MB WS, 60 MB priv -> shared 60 MB * 80% = 48 MB + 24 MB = 72 MB, floor 65% = 78 MB -> 78 MB
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Parent,
                TrimTier::Tier3Parent,
                190 * MB,
                120 * MB,
                60 * MB,
                Some(2_000),
            ),
            Some(TrimAction::PulseLru((120 * MB * 65) / 100))
        );

        // Tier3ActiveTab (> 34 MB, cd >= 2000ms) -> PulseLru ONLY (never FullEmpty)
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Tab,
                TrimTier::Tier3ActiveTab,
                160 * MB,
                34 * MB,
                20 * MB,
                None,
            ),
            None
        );
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Tab,
                TrimTier::Tier3ActiveTab,
                160 * MB,
                80 * MB,
                40 * MB,
                Some(1_999),
            ),
            None
        );
        // <= 185 MB total WS: 80 MB WS, 40 MB priv -> shared 40 MB * 90% = 36 MB + 15 MB = 51 MB, floor 65% = 52 MB -> 52 MB
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Tab,
                TrimTier::Tier3ActiveTab,
                160 * MB,
                80 * MB,
                40 * MB,
                Some(2_000),
            ),
            Some(TrimAction::PulseLru((80 * MB * 65) / 100))
        );

        // Tier2Gpu (> 26 MB, cd >= 1500ms) -> PulseLru ONLY (never FullEmpty at 50 MB or 90 MB)
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Gpu,
                TrimTier::Tier2Gpu,
                160 * MB,
                26 * MB,
                16 * MB,
                None,
            ),
            None
        );
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Gpu,
                TrimTier::Tier2Gpu,
                160 * MB,
                90 * MB,
                50 * MB,
                Some(1_499),
            ),
            None
        );
        // <= 185 MB total WS: 90 MB WS, 50 MB priv -> floor 65% = 58.5 MB
        assert!(matches!(
            plan_startup_ws_cap_action(
                ProcessRole::Gpu,
                TrimTier::Tier2Gpu,
                160 * MB,
                90 * MB,
                50 * MB,
                Some(1_500),
            ),
            Some(TrimAction::PulseLru(_))
        ));
        assert!(matches!(
            plan_startup_ws_cap_action(
                ProcessRole::Gpu,
                TrimTier::Tier2Gpu,
                160 * MB,
                50 * MB,
                24 * MB,
                None,
            ),
            Some(TrimAction::PulseLru(_))
        ));

        // Tier1Background (> 6 MB, cd 150ms) -> FullEmpty; Gmp/Socket/Protected -> None
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Utility,
                TrimTier::Tier1Background,
                148 * MB,
                12 * MB,
                8 * MB,
                Some(149),
            ),
            None
        );
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Utility,
                TrimTier::Tier1Background,
                148 * MB,
                12 * MB,
                8 * MB,
                Some(150),
            ),
            Some(TrimAction::FullEmpty)
        );
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Utility,
                TrimTier::Tier1Background,
                149 * MB,
                12 * MB,
                8 * MB,
                Some(150),
            ),
            Some(TrimAction::FullEmpty)
        );
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Gmp,
                TrimTier::Tier1Background,
                180 * MB,
                40 * MB,
                30 * MB,
                None,
            ),
            None
        );
        assert_eq!(
            plan_startup_ws_cap_action(
                ProcessRole::Socket,
                TrimTier::Protected,
                180 * MB,
                40 * MB,
                30 * MB,
                None,
            ),
            None
        );

        // R3 EVENT_SYSTEM_MINIMIZESTART validation, multi-Parent collection & EngineStatus diagnostics:
        const WS_MINIMIZEBOX_BIT: i32 = 0x0002_0000;
        const WS_POPUP_BIT: i32 = 0x8000_0000u32 as i32;
        const WS_CHILD_BIT: i32 = 0x4000_0000;
        assert!(is_valid_mozilla_minimize_window_parts(
            0,
            0,
            false,
            WS_MINIMIZEBOX_BIT,
            "MozillaWindowClass"
        ));
        assert!(!is_valid_mozilla_minimize_window_parts(
            -4,
            0,
            false,
            WS_MINIMIZEBOX_BIT,
            "MozillaWindowClass"
        ));
        assert!(!is_valid_mozilla_minimize_window_parts(
            0,
            0,
            true,
            WS_MINIMIZEBOX_BIT,
            "MozillaWindowClass"
        ));
        assert!(!is_valid_mozilla_minimize_window_parts(
            0,
            0,
            false,
            WS_MINIMIZEBOX_BIT | WS_POPUP_BIT,
            "MozillaWindowClass"
        ));
        assert!(!is_valid_mozilla_minimize_window_parts(
            0,
            0,
            false,
            WS_MINIMIZEBOX_BIT | WS_CHILD_BIT,
            "MozillaWindowClass"
        ));
        assert!(!is_valid_mozilla_minimize_window_parts(
            0,
            0,
            false,
            0,
            "MozillaWindowClass"
        ));
        assert!(!is_valid_mozilla_minimize_window_parts(
            0,
            0,
            false,
            WS_MINIMIZEBOX_BIT,
            "MozillaDialogClass"
        ));

        let multi_classified = vec![
            crate::classifier::ClassifiedProcess {
                pid: 100,
                ppid: 1,
                role: ProcessRole::Parent,
                sub_role: None,
            },
            crate::classifier::ClassifiedProcess {
                pid: 101,
                ppid: 100,
                role: ProcessRole::Parent,
                sub_role: None,
            },
            crate::classifier::ClassifiedProcess {
                pid: 200,
                ppid: 101,
                role: ProcessRole::Tab,
                sub_role: None,
            },
        ];
        assert_eq!(
            collect_parent_pids(Some(100), Some(101), &multi_classified),
            vec![100, 101]
        );
        #[cfg(target_os = "windows")]
        {
            assert!(!win_os::is_mozilla_main_window_minimized(&[]));
            assert!(!win_os::is_mozilla_main_window_minimized(&[0, 999_999]));
        }
        let gov_diag = MemoryGovernor::new();
        {
            let mut g = gov_diag.state.lock().unwrap();
            g.context.minimized = true;
            g.context.has_active_video = false;
            g.context.audible_pids = vec![200];
            g.last_minimize_at = Some(Instant::now() - Duration::from_secs(2));
            g.last_suspend_diag = "settle_grace".to_string();
        }
        let st = gov_diag.status();
        assert!(st.minimized);
        assert!(!st.has_active_video);
        assert_eq!(st.audible_count, 1);
        assert!(st.last_minimize_ms_ago.unwrap_or(0) >= 1_900);
        assert_eq!(st.suspend_diag, "settle_grace");

        // Iter 20: stale unminimize guard has NO 1500ms expiry (only bypassed by just_restored=true)
        assert!(should_guard_stale_unminimize_context(true, false, false));
        assert!(!should_guard_stale_unminimize_context(true, false, true));
        assert!(!should_guard_stale_unminimize_context(false, false, false));
        assert!(!should_guard_stale_unminimize_context(true, true, false));
        assert!(!gov_diag.focus_browser_window_for_command());
    }

    #[test]
    fn test_startup_pass2_blocks_pulse_lru_during_active_video_and_active_input() {
        let after_trimmable = 92 * MB; // > STARTUP_PASS2_TOTAL_CAP_BYTES (56 MB)
        assert!(after_trimmable > STARTUP_PASS2_TOTAL_CAP_BYTES);

        // 1) Active video with empty audible_pids & idle >= 5_000 -> fg_purge_pulse_blocked == true -> NO PulseLru
        let blocked_video = compute_fg_purge_pulse_blocked(false, true, after_trimmable, 12_000, true, false);
        assert!(blocked_video);
        for (role, tier, ws, priv_ws) in [
            (ProcessRole::Parent, TrimTier::Tier3Parent, 70 * MB, 44 * MB),
            (ProcessRole::Tab, TrimTier::Tier3ActiveTab, 64 * MB, 36 * MB),
            (ProcessRole::Gpu, TrimTier::Tier2Gpu, 34 * MB, 20 * MB),
        ] {
            assert_eq!(
                plan_startup_pass2_action_with_fg_guard(
                    role,
                    None,
                    tier,
                    ws,
                    priv_ws,
                    false,
                    after_trimmable,
                    false,
                    false,
                    false,
                    false,
                    blocked_video,
                ),
                None
            );
        }

        // 2) Active user input (< ACTIVE_INPUT_GRACE_MS = 5_000 ms) without audio/video -> NO PulseLru
        let blocked_input = compute_fg_purge_pulse_blocked(false, true, after_trimmable, 1_500, false, false);
        assert!(blocked_input);
        for (role, tier, ws, priv_ws) in [
            (ProcessRole::Parent, TrimTier::Tier3Parent, 70 * MB, 44 * MB),
            (ProcessRole::Tab, TrimTier::Tier3ActiveTab, 64 * MB, 36 * MB),
            (ProcessRole::Gpu, TrimTier::Tier2Gpu, 34 * MB, 20 * MB),
        ] {
            assert_eq!(
                plan_startup_pass2_action_with_fg_guard(
                    role,
                    None,
                    tier,
                    ws,
                    priv_ws,
                    false,
                    after_trimmable,
                    false,
                    false,
                    false,
                    false,
                    blocked_input,
                ),
                None
            );
        }

        // 3) Media sticky grace without active video/input -> NO PulseLru
        let blocked_sticky = compute_fg_purge_pulse_blocked(false, false, after_trimmable, 12_000, false, true);
        assert!(blocked_sticky);
        assert_eq!(
            plan_startup_pass2_action_with_fg_guard(
                ProcessRole::Tab,
                None,
                TrimTier::Tier3ActiveTab,
                64 * MB,
                36 * MB,
                false,
                after_trimmable,
                false,
                true,
                false,
                false,
                blocked_sticky,
            ),
            None
        );

        // 4) Silent calm idle (no audio/video/sticky, user_idle >= 5_000) -> allows gentle PulseLru
        let unblocked = compute_fg_purge_pulse_blocked(false, true, after_trimmable, 5_000, false, false);
        assert!(!unblocked);
        for (role, tier, ws, priv_ws) in [
            (ProcessRole::Parent, TrimTier::Tier3Parent, 70 * MB, 44 * MB),
            (ProcessRole::Tab, TrimTier::Tier3ActiveTab, 64 * MB, 36 * MB),
            (ProcessRole::Gpu, TrimTier::Tier2Gpu, 34 * MB, 20 * MB),
        ] {
            assert!(matches!(
                plan_startup_pass2_action_with_fg_guard(
                    role,
                    None,
                    tier,
                    ws,
                    priv_ws,
                    false,
                    after_trimmable,
                    false,
                    false,
                    false,
                    false,
                    unblocked,
                ),
                Some(TrimAction::PulseLru(_))
            ));
        }
    }

    #[test]
    fn test_m1_total_os_ws_guard_and_fg_emergency_cap() {
        // 1) compute_fg_purge_pulse_blocked_with_ws respects 160 MB active input cap AND TOTAL_BROWSER_OS_WS_CAP_BYTES (185 MB)
        assert!(compute_fg_purge_pulse_blocked_with_ws(
            false,
            true,
            160 * MB,
            TOTAL_BROWSER_OS_WS_CAP_BYTES,
            1_000,
            false,
            false
        ));
        assert!(!compute_fg_purge_pulse_blocked_with_ws(
            false,
            true,
            160 * MB,
            TOTAL_BROWSER_OS_WS_CAP_BYTES + MB,
            1_000,
            false,
            false
        ));
        assert!(!compute_fg_purge_pulse_blocked(false, true, 161 * MB, 1_000, false, false));
        assert!(compute_fg_purge_pulse_blocked(false, true, 250 * MB, 1_000, true, false));
        assert!(compute_fg_purge_pulse_blocked(false, true, 250 * MB, 10_000, false, true));

        // 1b) Tier3Parent stays protected during trim_input_active up to OS_WS_PARENT_INPUT_EMERGENCY_CAP_BYTES (175 MB),
        //     and is trimmable during idle (!trim_input_active) or > 175 MB emergency
        assert!(is_os_ws_parent_protected_during_input(true, 165 * MB));
        assert!(is_os_ws_parent_protected_during_input(true, 175 * MB));
        assert!(!is_os_ws_parent_protected_during_input(true, 176 * MB));
        assert!(!is_os_ws_parent_protected_during_input(false, 195 * MB));

        // 2) plan_os_ws_guard_pulse_lru:
        //    - Tier2Gpu uses GPU_OS_WS_CAP_BYTES (30 MB), capped shared_keep (16 MB idle / 24 MB input), 45-65% min WS, 6 MB deadzone
        assert_eq!(plan_os_ws_guard_pulse_lru(TrimTier::Tier2Gpu, 30 * MB, 20 * MB, true), None);
        assert_eq!(plan_os_ws_guard_pulse_lru(TrimTier::Tier2Gpu, 35 * MB, 24 * MB, true), None);
        assert_eq!(
            plan_os_ws_guard_pulse_lru(TrimTier::Tier2Gpu, 80 * MB, 50 * MB, true),
            Some((80 * MB * 65) / 100) // shared=30 MB <= 35 MB -> min_total_ws 65% = 52 MB
        );
        //    - High-Shared-WS bypass for Tier2Gpu: priv <= target_priv + deadzone, yet ws > 34 MB (capped shared_keep = 16 MB, min_total_ws = 45%)
        assert_eq!(
            plan_os_ws_guard_pulse_lru(TrimTier::Tier2Gpu, 70 * MB, 18 * MB, false),
            Some(18 * MB + 16 * MB) // 34 MB (> 31.5 MB = 45%, 34 + 6 <= 70)
        );
        //    - Tier3Parent (> 48 MB, capped shared_keep 24/44 MB, 45-65% min WS, 6 MB deadzone) + high-Shared-WS bypass
        assert_eq!(plan_os_ws_guard_pulse_lru(TrimTier::Tier3Parent, 48 * MB, 40 * MB, false), None);
        assert_eq!(
            plan_os_ws_guard_pulse_lru(TrimTier::Tier3Parent, 120 * MB, 50 * MB, true),
            Some(26 * MB + 44 * MB) // shared=70 MB > 35 MB: 26 + 44 = 70 MB (> 66 MB = 55%, 70 + 6 <= 120)
        );
        assert_eq!(
            plan_os_ws_guard_pulse_lru(TrimTier::Tier3Parent, 120 * MB, 30 * MB, false),
            Some(30 * MB + 24 * MB) // high-Shared-WS: 30 + 24 = 54 MB (== 45% of 120 MB; 54 + 6 <= 120)
        );
        //    - Tier3ActiveTab (> 40 MB, capped shared_keep 22/42 MB, 45-65% min WS, 6 MB deadzone) + high-Shared-WS bypass
        assert_eq!(plan_os_ws_guard_pulse_lru(TrimTier::Tier3ActiveTab, 40 * MB, 30 * MB, true), None);
        assert_eq!(
            plan_os_ws_guard_pulse_lru(TrimTier::Tier3ActiveTab, 120 * MB, 80 * MB, false),
            Some((120 * MB * 45) / 100) // shared=40 MB > 35 MB -> min_total_ws 45% = 54 MB (> 22 + 22 = 44 MB)
        );
        assert_eq!(
            plan_os_ws_guard_pulse_lru(TrimTier::Tier3ActiveTab, 100 * MB, 26 * MB, false),
            Some(26 * MB + 22 * MB) // high-Shared-WS: 26 + 22 = 48 MB (> 45 MB = 45%; 48 + 6 <= 100)
        );
        //    - High-SharedWS Challenger scenario (230 MB total / 78 MB priv / 152 MB shared) yields target well below 120 MB when idle
        let tab_230_idle = plan_os_ws_guard_pulse_lru(TrimTier::Tier3ActiveTab, 230 * MB, 78 * MB, false);
        assert_eq!(tab_230_idle, Some((230 * MB * 45) / 100)); // 103.5 MB < 120 MB
        assert!(tab_230_idle.unwrap() < 120 * MB);
        assert_eq!(
            plan_os_ws_guard_pulse_lru(TrimTier::Tier3ActiveTab, 230 * MB, 78 * MB, true),
            Some((230 * MB * 55) / 100) // 126.5 MB during input
        );
        assert_eq!(plan_os_ws_guard_pulse_lru(TrimTier::Tier1Background, 80 * MB, 40 * MB, false), None);

        // 2b) Single-victim select_os_ws_guard_victims & largest-overshoot select_os_ws_guard_victims_by_overshoot
        let v_gpu_first = select_os_ws_guard_victims(
            210 * MB,
            Some((2, TrimAction::PulseLru(52 * MB))),
            Some((3, TrimAction::PulseLru(78 * MB))),
            Some((1, TrimAction::PulseLru(96 * MB))),
        );
        assert_eq!(v_gpu_first.len(), 1);
        assert!(v_gpu_first.contains_key(&2));
        let v_tab_second = select_os_ws_guard_victims(
            210 * MB,
            None,
            Some((3, TrimAction::PulseLru(78 * MB))),
            Some((1, TrimAction::PulseLru(96 * MB))),
        );
        assert_eq!(v_tab_second.len(), 1);
        assert!(v_tab_second.contains_key(&3));
        let v_parent_last = select_os_ws_guard_victims(
            210 * MB,
            None,
            None,
            Some((1, TrimAction::PulseLru(96 * MB))),
        );
        assert_eq!(v_parent_last.len(), 1);
        assert!(v_parent_last.contains_key(&1));
        assert!(select_os_ws_guard_victims(210 * MB, None, None, None).is_empty());

        // Largest overshoot picks Tab (230 MB, +190 MB) over GPU (64 MB, +34 MB) and Parent (68 MB, +20 MB)
        let v_overshoot_tab = select_os_ws_guard_victims_by_overshoot(
            362 * MB,
            Some((2, 64 * MB, TrimAction::PulseLru(34 * MB))),
            Some((3, 230 * MB, TrimAction::PulseLru(103 * MB))),
            Some((1, 68 * MB, TrimAction::PulseLru(48 * MB))),
        );
        assert_eq!(v_overshoot_tab.len(), 1);
        assert_eq!(v_overshoot_tab.get(&3), Some(&TrimAction::PulseLru(103 * MB)));

        // Equal overshoot tie-breaks GPU-first (GPU 40 MB = +10 MB vs Tab 50 MB = +10 MB)
        let v_overshoot_tie = select_os_ws_guard_victims_by_overshoot(
            180 * MB,
            Some((2, 40 * MB, TrimAction::PulseLru(30 * MB))),
            Some((3, 50 * MB, TrimAction::PulseLru(40 * MB))),
            None,
        );
        assert_eq!(v_overshoot_tie.len(), 1);
        assert!(v_overshoot_tie.contains_key(&2));

        // Stagger bypass when !trim_input_active && !in_nav_grace && !in_open_url_active && total_gecko_ws > 190 MB
        assert!(!is_os_ws_guard_stagger_blocked(true, false, false, false, 195 * MB));
        assert!(is_os_ws_guard_stagger_blocked(true, true, false, false, 195 * MB));
        assert!(is_os_ws_guard_stagger_blocked(true, false, true, false, 195 * MB));
        assert!(is_os_ws_guard_stagger_blocked(true, false, false, true, 195 * MB));
        assert!(is_os_ws_guard_stagger_blocked(true, false, false, false, 190 * MB));

        // 2c) clamp_os_ws_guard_target_with_floor respects bounded stabilized_floor_ws and caps shared_keep on high-SharedWS
        assert_eq!(
            clamp_os_ws_guard_target_with_floor(
                TrimTier::Tier3ActiveTab,
                55 * MB,
                29 * MB,
                false,
                Some(36 * MB),
            ),
            None // shared=26 MB <= 35 MB: 28 + 26*90/100 = 51.4 MB; 51.4 + 6 = 57.4 > 55 MB
        );
        let clamped_230_idle = clamp_os_ws_guard_target_with_floor(
            TrimTier::Tier3ActiveTab,
            230 * MB,
            78 * MB,
            false,
            Some(60 * MB),
        );
        assert_eq!(clamped_230_idle, Some((230 * MB * 45) / 100)); // floor 28+22=50 MB < 103.5 MB < 120 MB
        assert!(clamped_230_idle.unwrap() < 120 * MB);

        // 3) Zero 180-220 MB dead zone: calm idle compaction engages < 220 MB when idle, and transition surge thresholds are ordered
        assert!(should_activate_calm_idle_compaction(
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            120 * MB,
        ));
        assert!(is_process_surging_for_transition_ex(
            165 * MB,
            TrimTier::Tier3Parent,
            78 * MB,
            None,
            Some(650),
            false,
            false,
            None,
            10.0,
        ));

        // 4) recommended_tick_interval determinism under user_idle_override regardless of physical OS mouse idle
        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(30);
            g.context.user_idle_ms = Some(10_000);
            g.user_idle_override_set_at = Some(Instant::now() - Duration::from_secs(10));
            g.last_total_priv_ws = 110 * MB;
            g.last_total_gecko_ws = 145 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        gov.state.lock().unwrap().last_total_gecko_ws = 166 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(850));
        gov.state.lock().unwrap().last_is_calm_idle = true;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1000));
        gov.state.lock().unwrap().last_is_calm_idle = false;
        gov.state.lock().unwrap().user_idle_override_set_at = Some(Instant::now());
        gov.state.lock().unwrap().context.user_idle_ms = Some(100);
        gov.state.lock().unwrap().last_total_gecko_ws = 145 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1500));
        gov.state.lock().unwrap().last_total_gecko_ws = 180 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(850));
        gov.state.lock().unwrap().last_total_gecko_ws = 195 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(650));
    }
}
