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
pub const POST_LOAD_AUDIBLE_TAB_THRESHOLD_BYTES: u64 = 46 * MB;
pub const POST_LOAD_MAX_FAULTS_PER_SEC: f64 = 900.0;
pub const FOCUS_REGAIN_GRACE_SECS: u64 = 3;
pub const NAV_TRANSITION_GRACE_SECS: u64 = 2;
pub const NAV_MAX_LOADING_GRACE_SECS: u64 = 5;
pub const NAV_GRACE_BYPASS_BYTES: u64 = 260 * MB;

// Строгие гейты CPU (<= 1.5% MAX 1с CPU без рефолт-пилы Parent + мгновенный тихий перехват GPU-пиков!)
pub const HOT_TRIM_MAX_CPU_PCT: f64 = 1.5;
pub const HOT_TRIM_PARENT_MAX_CPU_PCT: f64 = 1.5;
pub const HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT: f64 = 2.5;
pub const HOT_TRIM_STAGGER_MS: u64 = 2_000;
pub const HOT_TRIM_EMERGENCY_STAGGER_MS: u64 = 1_000;
pub const HOT_TRIM_SURGE_STAGGER_MS: u64 = 500;
pub const SURGE_TOTAL_BYTES: u64 = 130 * MB;
pub const HARD_SURGE_TOTAL_BYTES: u64 = 200 * MB;
pub const SURGE_COOLDOWN_MS: u64 = 2_000;
pub const HARD_SURGE_COOLDOWN_MS: u64 = 1_000;
pub const SURGE_GROWTH_DELTA_BYTES: u64 = 14 * MB;
pub const SURGE_GPU_BYTES: u64 = 28 * MB;
pub const SURGE_GPU_HARD_BYTES: u64 = 44 * MB;
pub const SURGE_TAB_BYTES: u64 = 62 * MB;
pub const SURGE_AUDIBLE_TAB_BYTES: u64 = 70 * MB;
pub const SURGE_TAB_HARD_BYTES: u64 = 92 * MB;
pub const SURGE_PARENT_BYTES: u64 = 64 * MB;
pub const SURGE_PARENT_HARD_BYTES: u64 = 86 * MB;
pub const LRU_SURGE_GPU_TARGET_BYTES: u64 = 12 * MB;
pub const LRU_SURGE_TAB_TARGET_BYTES: u64 = 38 * MB;
pub const LRU_SURGE_AUDIBLE_TAB_TARGET_BYTES: u64 = 44 * MB;
pub const LRU_SURGE_PARENT_TARGET_BYTES: u64 = 42 * MB;
pub const LRU_CALM_GPU_TARGET_BYTES: u64 = 10 * MB;
pub const LRU_CALM_TAB_TARGET_BYTES: u64 = 32 * MB;
pub const LRU_CALM_AUDIBLE_TAB_TARGET_BYTES: u64 = 40 * MB;
pub const LRU_CALM_PARENT_TARGET_BYTES: u64 = 40 * MB;
// Стартовый burst-конверт (первые 16с после запуска Parent — покрывает холодный пик и позднюю гидрацию SPA):
// 150 мс тик (250 мс при аудио после 5с) + 200 мс обновление топологии перехватывают GPU до разгона,
// а плотный PulseLru (GPU 10 МБ / Parent 38 МБ / Tab 32 МБ) режет стартовый пик без роста CPU!
pub const STARTUP_BURST_SECS: u64 = 16;
pub const STARTUP_SURGE_TOTAL_BYTES: u64 = 92 * MB;
pub const STARTUP_SURGE_GROWTH_DELTA_BYTES: u64 = 5 * MB;
pub const STARTUP_SURGE_GPU_BYTES: u64 = 18 * MB;
pub const STARTUP_SURGE_GPU_HARD_BYTES: u64 = 28 * MB;
pub const STARTUP_SURGE_TAB_BYTES: u64 = 42 * MB;
pub const STARTUP_SURGE_AUDIBLE_TAB_BYTES: u64 = 50 * MB;
pub const STARTUP_SURGE_TAB_HARD_BYTES: u64 = 58 * MB;
pub const STARTUP_SURGE_PARENT_BYTES: u64 = 48 * MB;
pub const STARTUP_SURGE_PARENT_HARD_BYTES: u64 = 60 * MB;
pub const LRU_STARTUP_GPU_TARGET_BYTES: u64 = 10 * MB;
pub const LRU_STARTUP_TAB_TARGET_BYTES: u64 = 32 * MB;
pub const LRU_STARTUP_AUDIBLE_TAB_TARGET_BYTES: u64 = 40 * MB;
pub const LRU_STARTUP_PARENT_TARGET_BYTES: u64 = 38 * MB;
pub const DEAD_IDLE_MAX_CPU_PCT: f64 = 0.50;
pub const DEAD_IDLE_MAX_FAULTS_PER_SEC: f64 = 60.0;
pub const DEAD_IDLE_MAX_DELTA_BYTES: u64 = 2 * MB;
pub const DEAD_IDLE_COOLDOWN_MS: u64 = 45_000;
pub const DEAD_IDLE_MIN_EXCESS_BYTES: u64 = 14 * MB;
pub const MINIMIZED_TRIM_MAX_CPU_PCT: f64 = 1.5;
pub const MINIMIZED_AUDIBLE_MAX_CPU_PCT: f64 = 0.8;
pub const HARD_OOM_TRIM_MAX_CPU_PCT: f64 = 2.0;
pub const HARD_OOM_BYPASS_BYTES: u64 = 1024 * MB;
pub const TOTAL_BROWSER_HEAVY_PAGE_BYTES: u64 = 200 * MB;
pub const NON_AUDIBLE_HEAVY_MAX_CPU_PCT: f64 = 2.0;
pub const NON_AUDIBLE_HEAVY_MAX_GROWTH_BYTES: u64 = 8 * MB;
pub const NON_AUDIBLE_HEAVY_COOLDOWN_MS: u64 = 5_000;
pub const CAP_MAX_GROWTH_DELTA_TIER3_BYTES: u64 = 8 * MB;
pub const CAP_MAX_GROWTH_DELTA_GPU_BYTES: u64 = 8 * MB;
pub const CAP_MAX_GROWTH_DELTA_HARD_SPIKE_BYTES: u64 = 8 * MB;
pub const CAP_AUDIBLE_MILD_COOLDOWN_MS: u64 = 20_000;
pub const CAP_AUDIBLE_SPIKE_COOLDOWN_MS: u64 = 12_000;
pub const CAP_AUDIBLE_HARD_COOLDOWN_MS: u64 = 6_000;

pub const ACTIVE_AUDIO_UTILITY_PROTECT_BYTES: u64 = 10 * MB;
pub const ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES: u64 = 6 * MB;
pub const ACTIVE_AUDIO_UTILITY_LRU_COOLDOWN_SECS: u64 = 45;

pub const GMP_LRU_TRIGGER_BYTES: u64 = 28 * MB;
pub const GMP_LRU_TARGET_PRIV_BYTES: u64 = 18 * MB;
pub const GMP_LRU_COOLDOWN_SECS: u64 = 60;
pub const GMP_LRU_MAX_CPU_PCT: f64 = 1.2;
pub const GMP_LRU_MAX_FAULTS_PER_SEC: f64 = 120.0;
pub const GMP_LRU_MAX_DELTA_BYTES: u64 = 4 * MB;
pub const GMP_LRU_MIN_SAMPLES: u32 = 2;
pub const GMP_STARTUP_GRACE_SECS: u64 = 6;

const LRU_SHARED_KEEP_STARTUP_PCT: u64 = 45;
const LRU_SHARED_KEEP_CALM_PCT: u64 = 60;
const LRU_SHARED_KEEP_AUDIBLE_PCT: u64 = 65;
const LRU_SHARED_KEEP_GMP_PCT: u64 = 80;
const LRU_MIN_TOTAL_WS_CALM_PCT: u64 = 55;
const LRU_MIN_TOTAL_WS_AUDIBLE_PCT: u64 = 58;
const LRU_MIN_TOTAL_WS_GMP_PCT: u64 = 40;
pub const LRU_PULSE_DEADZONE_BYTES: u64 = 3 * MB;

// Адаптивный пол рабочего набора (`hot_floor_ws`):
// Parent 44 МБ + PulseLru исключают page-fault пики, удерживая общее ОЗУ ровно и компактно!
pub const HOT_FLOOR_MAX_PARENT_BYTES: u64 = 44 * MB;
pub const HOT_FLOOR_MAX_GPU_BYTES: u64 = 14 * MB;
pub const HOT_FLOOR_MAX_TAB_BYTES: u64 = 36 * MB;
pub const HOT_FLOOR_MAX_AUDIBLE_TAB_BYTES: u64 = 42 * MB;
pub const COLD_DRIFT_PARENT_BYTES: u64 = 4 * MB;
pub const COLD_DRIFT_GPU_BYTES: u64 = 3 * MB;
pub const COLD_DRIFT_TAB_BYTES: u64 = 4 * MB;
pub const COLD_DRIFT_AUDIBLE_TAB_BYTES: u64 = 4 * MB;
pub const HOT_FLOOR_DECAY_PER_MIN_BYTES: u64 = 4 * MB;

// Защита от инпут-лага и CPU-пилы во время зума/прокрутки карт и SPA:
// пока пользователь двигает мышью/скроллит/печатает (idle_ms < 2200 мс), НИКОГДА не вызываем
// K32EmptyWorkingSet на горячих Parent/Tab/GPU (кроме истинного OOM > 1024 МБ).
pub const ACTIVE_INPUT_GRACE_MS: u64 = 2_200;
pub const ACTIVE_INPUT_EMERGENCY_CAP_BYTES: u64 = 1024 * MB;

// Сбалансированные потолки по СЖИМАЕМОЙ памяти (`trimmable_priv_ws`, БЕЗ защищённого Widevine DRM `gmp`):
// Parent(46) + Tab(36) + GPU(14) = 96 МБ < 98 МБ — ноль мёртвых зон и ноль CPU-пилы в покое!
pub const TOTAL_BROWSER_CAP_BYTES: u64 = 98 * MB;
pub const TOTAL_BROWSER_AUDIBLE_CAP_BYTES: u64 = 108 * MB;
pub const TOTAL_BROWSER_SPIKE_CAP_BYTES: u64 = 135 * MB;
pub const TOTAL_BROWSER_HARD_SPIKE_BYTES: u64 = 160 * MB;
pub const TOTAL_BROWSER_MINIMIZED_CAP_BYTES: u64 = 28 * MB;
pub const TOTAL_BROWSER_FAST_POLL_BYTES: u64 = 135 * MB;
pub const CAP_COOLDOWN_MS: u64 = 3_000;
pub const CAP_GPU_MILD_COOLDOWN_MS: u64 = 8_000;
pub const CAP_GPU_SPIKE_COOLDOWN_MS: u64 = 3_000;
pub const CAP_GPU_HARD_SPIKE_COOLDOWN_MS: u64 = 2_000;
pub const CAP_TIER3_MILD_COOLDOWN_MS: u64 = 12_000;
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
pub const CAP_STOP_TARGET_BYTES: u64 = 82 * MB;
pub const CAP_AUDIBLE_STOP_TARGET_BYTES: u64 = 90 * MB;
pub const CAP_MINIMIZED_STOP_TARGET_BYTES: u64 = 20 * MB;
pub const MINIMIZE_SETTLE_GRACE_MS: u64 = 750;
pub const SETTLE_TICK_MIN_INTERVAL_MS: u64 = 1500;
const TOPOLOGY_CACHE_TICK_CALM_TTL_MS: u64 = 25_000;
const TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS: u64 = 4_000;
const TOPOLOGY_CACHE_STARTUP_TTL_MS: u64 = 1_000;
const TOPOLOGY_CACHE_STARTUP_BURST_TTL_MS: u64 = 200;
const TOPOLOGY_CACHE_SCAN_TTL_MS: u64 = 15_000;
const STARTUP_FAST_WATCH_SECS: u64 = 22;
const SNAPSHOT_CACHE_TTL_MS: u64 = 1_000;
const SELF_TRIM_INTERVAL_SECS: u64 = 120;
const SELF_TRIM_THRESHOLD_BYTES: u64 = 8 * MB;
pub const RESTORE_WATCH_SECS: u64 = 6;
pub const POST_CAP_VIGILANCE_SECS: u64 = 6;
pub const CAP_GPU_THRESHOLD_BYTES: u64 = 14 * MB;
pub const CAP_PARENT_THRESHOLD_BYTES: u64 = 46 * MB;
pub const CAP_TAB_THRESHOLD_BYTES: u64 = 36 * MB;
pub const CAP_AUDIBLE_TAB_THRESHOLD_BYTES: u64 = 44 * MB;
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
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineMemorySnapshot {
    pub ok: bool,
    pub engine: &'static str,
    pub process_count: usize,
    pub private_ws_bytes: u64,
    pub working_set_bytes: u64,
    pub commit_bytes: u64,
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
    pub scanned: usize,
    pub prioritized: usize,
    pub trimmed_tier1: usize,
    pub trimmed_tier2: usize,
    pub trimmed_tier3: usize,
    pub trimmed_cap: usize,
    pub trimmed_late_catchup: usize,
    pub thrash_backoffs: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcessPolicy {
    pub mem_priority: u32,
    pub eco_qos: bool,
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
    hot_floor_ws: Option<u64>,
    hot_floor_pending: bool,
    hot_floor_updated_at: Option<Instant>,
    settle_ticks: u32,
    applied_mem_priority: Option<u32>,
    applied_eco_qos: Option<bool>,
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
            hot_floor_ws: None,
            hot_floor_pending: false,
            hot_floor_updated_at: None,
            settle_ticks: 0,
            applied_mem_priority: None,
            applied_eco_qos: None,
        }
    }
}

struct GovernorState {
    started_at: Instant,
    startup_anchored: bool,
    context: BrowserContext,
    last_focus_gain_at: Option<Instant>,
    last_restore_at: Option<Instant>,
    last_minimize_at: Option<Instant>,
    last_nav_or_tab_change_at: Option<Instant>,
    #[allow(dead_code)]
    last_soft_gc_at: Option<Instant>,
    last_cap_trim_at: Option<Instant>,
    last_hot_trim_at: Option<Instant>,
    last_total_priv_ws: u64,
    history: HashMap<u32, PidHistory>,
    last_classified: Vec<crate::classifier::ClassifiedProcess>,
    last_classified_at: Option<Instant>,
    last_classified_parent: Option<u32>,
    last_classified_ext_len: usize,
    last_snapshot: Option<(Instant, EngineMemorySnapshot)>,
    last_self_trim_at: Option<Instant>,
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
/// Возвращает `None`, если процесс уже компактен (`priv_ws <= target_priv + LRU_PULSE_DEADZONE_BYTES`) или цель >= `ws_bytes`.
pub(crate) fn compute_lru_pulse_target_total_ws_ex(
    ws_bytes: u64,
    priv_ws_bytes: u64,
    target_priv_bytes: u64,
    shared_keep_pct: u64,
    min_total_ws_pct: u64,
) -> Option<u64> {
    if priv_ws_bytes <= target_priv_bytes.saturating_add(LRU_PULSE_DEADZONE_BYTES) {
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
    let target_priv =
        lru_pulse_target_priv_bytes_for_phase(tier, is_audible, is_active_surge, in_startup_burst)?;
    let (shared_keep_pct, min_total_ws_pct) = if in_startup_burst {
        if has_audible {
            (LRU_SHARED_KEEP_AUDIBLE_PCT, 55)
        } else {
            (LRU_SHARED_KEEP_STARTUP_PCT, 0)
        }
    } else if has_audible {
        (LRU_SHARED_KEEP_AUDIBLE_PCT, LRU_MIN_TOTAL_WS_AUDIBLE_PCT)
    } else {
        (LRU_SHARED_KEEP_CALM_PCT, LRU_MIN_TOTAL_WS_CALM_PCT)
    };
    compute_lru_pulse_target_total_ws_ex(
        ws_bytes,
        priv_ws_bytes,
        target_priv,
        shared_keep_pct,
        min_total_ws_pct,
    )
}

/// Адресный LRU-перехватчик пиков на старте / гидрации Spotify / Карт (для `GPU`, `Tab` и `Parent`):
/// использует `TrimAction::PulseLru` (НИКОГДА `K32EmptyWorkingSet`!), поэтому сохраняет горячий
/// рабочий набор в RAM и сбивает пики до ~140–170 МБ на старте и ~230–270 МБ при зуме Карт
/// БЕЗ 15–21% рефолт-пилы ЦП!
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
    if minimized {
        return false;
    }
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
        stale_mild_ms,
    ) = if in_startup_burst {
        match tier {
            TrimTier::Tier2Gpu => (
                STARTUP_SURGE_GPU_BYTES,
                STARTUP_SURGE_GPU_HARD_BYTES,
                44 * MB,
                350,
                200,
                150,
                STARTUP_SURGE_TOTAL_BYTES,
                STARTUP_SURGE_GROWTH_DELTA_BYTES,
                1_000,
                1_500,
            ),
            TrimTier::Tier3ActiveTab => {
                let mild = if is_audible {
                    STARTUP_SURGE_AUDIBLE_TAB_BYTES
                } else {
                    STARTUP_SURGE_TAB_BYTES
                };
                let hard = if is_audible {
                    STARTUP_SURGE_TAB_HARD_BYTES + 10 * MB
                } else {
                    STARTUP_SURGE_TAB_HARD_BYTES
                };
                (
                    mild,
                    hard,
                    78 * MB,
                    450,
                    250,
                    150,
                    STARTUP_SURGE_TOTAL_BYTES,
                    STARTUP_SURGE_GROWTH_DELTA_BYTES,
                    1_200,
                    1_800,
                )
            }
            TrimTier::Tier3Parent => (
                STARTUP_SURGE_PARENT_BYTES,
                STARTUP_SURGE_PARENT_HARD_BYTES,
                78 * MB,
                400,
                250,
                150,
                STARTUP_SURGE_TOTAL_BYTES,
                STARTUP_SURGE_GROWTH_DELTA_BYTES,
                1_200,
                1_800,
            ),
            TrimTier::Tier1Background | TrimTier::Protected => return false,
        }
    } else {
        match tier {
            TrimTier::Tier2Gpu => (
                SURGE_GPU_BYTES,
                SURGE_GPU_HARD_BYTES,
                72 * MB,
                SURGE_COOLDOWN_MS,
                HARD_SURGE_COOLDOWN_MS,
                500,
                SURGE_TOTAL_BYTES,
                10 * MB,
                3_000,
                4_500,
            ),
            TrimTier::Tier3ActiveTab => {
                let mild = if is_audible {
                    SURGE_AUDIBLE_TAB_BYTES
                } else {
                    SURGE_TAB_BYTES
                };
                let hard = if is_audible {
                    SURGE_TAB_HARD_BYTES + 10 * MB
                } else {
                    SURGE_TAB_HARD_BYTES
                };
                (
                    mild,
                    hard,
                    135 * MB,
                    2_000,
                    1_000,
                    500,
                    SURGE_TOTAL_BYTES,
                    12 * MB,
                    3_500,
                    5_000,
                )
            }
            TrimTier::Tier3Parent => (
                SURGE_PARENT_BYTES,
                SURGE_PARENT_HARD_BYTES,
                125 * MB,
                2_000,
                1_000,
                500,
                SURGE_TOTAL_BYTES,
                12 * MB,
                3_500,
                5_000,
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
        let stale_bloat = since_trim_ms.map_or(true, |ms| ms >= stale_hard_ms);
        return (grew_since_trim || stale_bloat) && since_trim_ms.map_or(true, |ms| ms >= hard_cd_ms);
    }
    if trimmable_priv_ws <= total_gate || cur_priv_ws <= mild_thresh {
        return false;
    }
    let stale_mild = since_trim_ms.map_or(true, |ms| ms >= stale_mild_ms);
    (grew_since_trim || stale_mild) && since_trim_ms.map_or(true, |ms| ms >= mild_cd_ms)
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
/// переключения вкладки (3с grace), кроме аварийного потолка > 180 МБ (`NAV_GRACE_BYPASS_BYTES`).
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

/// Порог пропуска процесса для мягкого стартового сжатия (`PurgeMode::Startup`):
/// сжимает все холодные/раздутые процессы Gecko (`Parent` > 24 МБ, `GPU` > 14 МБ, `Tab` > 40 МБ,
/// `Utility`/`Extension` > 512 КБ), кроме защищённых `Gmp` и `Socket`.
pub(crate) fn should_skip_startup_trim(
    role: ProcessRole,
    tier: TrimTier,
    priv_ws_bytes: u64,
) -> bool {
    if matches!(role, ProcessRole::Gmp | ProcessRole::Socket) || tier == TrimTier::Protected {
        return true;
    }
    priv_ws_bytes <= cap_threshold_bytes(tier)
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

/// Медленный спад `hot_floor_ws` (`-4 МБ/мин`) при простое (`cpu_pct < 0.8%` и `faults_per_sec < 120.0`),
/// ограниченный снизу базовым `cap_threshold_bytes(tier)`.
pub(crate) fn decay_hot_floor_bytes(
    hot_floor_ws: u64,
    tier: TrimTier,
    elapsed_secs: u64,
    cpu_pct: f64,
    faults_per_sec: f64,
) -> Option<u64> {
    let min_floor = cap_threshold_bytes(tier);
    if elapsed_secs < 60
        || cpu_pct >= 0.8
        || faults_per_sec >= 120.0
        || hot_floor_ws <= min_floor
    {
        return None;
    }
    let steps = elapsed_secs / 60;
    let decay = HOT_FLOOR_DECAY_PER_MIN_BYTES.saturating_mul(steps);
    Some(hot_floor_ws.saturating_sub(decay).max(min_floor))
}

/// Эффективный адаптивный порог горячего процесса с учётом измеренного `hot_floor_ws` (v1.1.7):
/// - `minimized`: компактные пороги трея (`4 / 8 / 16 / 16 МБ`);
/// - `> HARD_OOM_BYPASS_BYTES (750 МБ)`: обходит `hot_floor_ws`, возвращая базовый порог;
/// - `<= 750 МБ`: сохраняет `hot_floor_ws + cold_drift_margin` (с верхним ограничителем
///   `hot_floor_max_bytes + cold_drift_margin`, чтобы единичный холодный всплеск не заморозил пол на 500 МБ).
pub(crate) fn effective_hot_threshold(
    tier: TrimTier,
    is_audible: bool,
    hot_floor_ws: Option<u64>,
    trimmable_priv_ws: u64,
    minimized: bool,
) -> u64 {
    if tier == TrimTier::Protected {
        return u64::MAX;
    }
    if minimized {
        return cap_threshold_bytes_minimized(tier);
    }
    let base = if is_audible && tier == TrimTier::Tier3ActiveTab {
        CAP_AUDIBLE_TAB_THRESHOLD_BYTES
    } else {
        cap_threshold_bytes(tier)
    };
    if trimmable_priv_ws > TOTAL_BROWSER_HARD_SPIKE_BYTES {
        return base;
    }
    let drift = cold_drift_margin_bytes(tier, is_audible);
    let max_elevated = hot_floor_max_bytes(tier, is_audible).saturating_add(drift);
    let elevated = base.max(hot_floor_ws.map_or(0, |f| f.saturating_add(drift)));
    elevated.min(max_elevated).max(base)
}

/// Ступенчатое управление звучащей вкладкой в открытом окне (v1.1.7 — БЕЗ 10с пилы!):
/// - `<= 68 МБ`: никогда не трогаем;
/// - `trimmable > 750 МБ (HARD_OOM_BYPASS_BYTES)`: обрыв утечки каждые >= 30с;
/// - `trimmable > 450 МБ (HARD_SPIKE)`: `cur > eff_thresh`, >= 45с, CPU <= 12%, faults <= 2000/с;
/// - `trimmable > 300 МБ (SPIKE)`: `cur > eff_thresh`, >= 60с, CPU <= 6%, faults <= 900/с;
/// - мягкая зона (`<= 300 МБ`): `cur > eff_thresh`, >= 90с, CPU <= 6%, faults <= 450/с.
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
    if cur_priv_ws <= CAP_AUDIBLE_TAB_THRESHOLD_BYTES {
        return false;
    }
    if trimmable_priv_ws > HARD_OOM_BYPASS_BYTES {
        return since_audible_trim_ms.map_or(true, |ms| ms >= 8_000);
    }
    let eff_thresh = effective_hot_threshold(
        TrimTier::Tier3ActiveTab,
        true,
        hot_floor_ws,
        trimmable_priv_ws,
        false,
    );
    if cur_priv_ws <= eff_thresh {
        return false;
    }
    if trimmable_priv_ws > TOTAL_BROWSER_HARD_SPIKE_BYTES {
        let min_ms = CAP_AUDIBLE_HARD_COOLDOWN_MS
            .max(thrash_cooldown_secs.min(20).saturating_mul(1000));
        return since_audible_trim_ms.map_or(true, |ms| ms >= min_ms)
            && cpu_pct <= HARD_OOM_TRIM_MAX_CPU_PCT.max(HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT)
            && faults_per_sec <= 1000.0;
    }
    if trimmable_priv_ws > TOTAL_BROWSER_SPIKE_CAP_BYTES {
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
pub(crate) fn select_cap_guard_victims(
    candidates: &[(u32, TrimTier, u64)],
    total_gecko_priv_ws: u64,
    minimized: bool,
    has_audible: bool,
) -> HashSet<u32> {
    let mut ordered: Vec<(u32, TrimTier, u64)> = candidates.to_vec();
    ordered.sort_by(|a, b| {
        cap_tier_coldness_rank(a.1)
            .cmp(&cap_tier_coldness_rank(b.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });

    let cap_stop_target = if minimized {
        CAP_MINIMIZED_STOP_TARGET_BYTES
    } else if has_audible {
        CAP_AUDIBLE_STOP_TARGET_BYTES
    } else {
        CAP_STOP_TARGET_BYTES
    };
    let mut projected_total = total_gecko_priv_ws;
    let mut selected = HashSet::with_capacity(ordered.len());
    let mut trimmed_hot_this_tick = false;

    let allow_multi_hot = minimized;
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

/// Защита от инпут-лага и фризов после разворачивания: пока пользователь активно двигает мышью,
/// печатает, кликает или скроллит (`idle_ms < 750 мс`), НЕ трогаем горячие `Parent` / `ActiveTab` / `GPU`,
/// кроме аварийного спайка > 205 МБ.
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
    let cap_bytes = if minimized {
        TOTAL_BROWSER_MINIMIZED_CAP_BYTES
    } else if has_audible {
        TOTAL_BROWSER_AUDIBLE_CAP_BYTES
    } else {
        TOTAL_BROWSER_CAP_BYTES
    };
    if trimmable_priv_ws <= cap_bytes || tier == TrimTier::Protected {
        return false;
    }
    let proc_threshold =
        effective_hot_threshold(tier, false, hot_floor_ws, trimmable_priv_ws, minimized);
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
        let audible_floor_ms = if is_hard_spike {
            5_000
        } else if is_spike {
            8_000
        } else {
            15_000
        };
        let thrash_cap_secs = if is_hard_spike {
            20
        } else if is_spike {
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

pub(crate) fn is_audio_or_media_utility(sub_role: Option<&str>) -> bool {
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
    minimized: bool,
) -> bool {
    role == ProcessRole::Utility
        && has_audible
        && !minimized
        && is_audio_or_media_utility(sub_role)
}

/// Мягкий редкий `PulseLru` для `ProcessRole::Gmp` (Widevine DRM):
/// срабатывает только после стартового burst (>= 4 сэмпла), в спокойном состоянии
/// (`cpu <= 1.2%`, `faults < 120/s`, `|delta| <= 4 МБ`), не чаще 1 раза в `90с` (или thrash backoff)
/// и только при превышении `max(GMP_LRU_TRIGGER_BYTES, hot_floor_ws + 6 МБ)`.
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
    if in_startup_burst || sample_count < GMP_LRU_MIN_SAMPLES {
        return false;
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

/// Определяет политику памяти, EcoQoS и уровень адаптивного trim по роли, подроли и контексту браузера.
pub(crate) fn resolve_policy_with_sub_role(
    pid: u32,
    role: ProcessRole,
    sub_role: Option<&str>,
    ctx: &BrowserContext,
) -> ProcessPolicy {
    match role {
        ProcessRole::Utility => {
            if !ctx.minimized
                && !ctx.audible_pids.is_empty()
                && is_audio_or_media_utility(sub_role)
            {
                // Не отправляем активный RDD / аудиодекодер на E-ядра (EcoQoS) во время воспроизведения!
                ProcessPolicy {
                    mem_priority: MEMORY_PRIORITY_BELOW_NORMAL,
                    eco_qos: false,
                    tier: TrimTier::Tier1Background,
                }
            } else {
                ProcessPolicy {
                    mem_priority: MEMORY_PRIORITY_VERY_LOW,
                    eco_qos: true,
                    tier: TrimTier::Tier1Background,
                }
            }
        }
        ProcessRole::Extension | ProcessRole::Launcher | ProcessRole::RustHelper => ProcessPolicy {
            mem_priority: MEMORY_PRIORITY_VERY_LOW,
            eco_qos: true,
            tier: TrimTier::Tier1Background,
        },
        ProcessRole::Tab => {
            let is_active = ctx.active_tab_pid == Some(pid);
            let is_audible = ctx.audible_pids.contains(&pid);
            // Если активный PID ещё не определён (старт, about:home или совпадает с parent_pid)
            // и окно не свёрнуто, НЕ загоняем единственный контент-процесс в EcoQoS + Tier1Background!
            let active_tab_unknown = ctx.active_tab_pid.is_none()
                || (ctx.parent_pid.is_some() && ctx.active_tab_pid == ctx.parent_pid);
            let foreground_unknown = active_tab_unknown && !ctx.minimized;
            if is_active || is_audible || foreground_unknown {
                // Полный приоритет памяти в фокусе (ноль page-fault инпут-лага!),
                // и НИКОГДА EcoQoS на активной/звучащей/загружающейся вкладке!
                let mem_priority = if ctx.focused && !ctx.minimized {
                    MEMORY_PRIORITY_NORMAL
                } else if is_audible && !ctx.minimized {
                    // Воспроизведение медиа на фоне при просмотре других окон:
                    // MEDIUM вместо LOW, чтобы Windows не выгружала страницы плеера и не создавала page-fault пилу.
                    MEMORY_PRIORITY_MEDIUM
                } else {
                    MEMORY_PRIORITY_LOW
                };
                ProcessPolicy {
                    mem_priority,
                    eco_qos: false,
                    tier: TrimTier::Tier3ActiveTab,
                }
            } else {
                ProcessPolicy {
                    mem_priority: MEMORY_PRIORITY_VERY_LOW,
                    eco_qos: true,
                    tier: TrimTier::Tier1Background,
                }
            }
        }
        ProcessRole::Gpu => ProcessPolicy {
            mem_priority: if ctx.focused && !ctx.minimized {
                MEMORY_PRIORITY_NORMAL
            } else if !ctx.minimized {
                MEMORY_PRIORITY_MEDIUM
            } else {
                MEMORY_PRIORITY_LOW
            },
            // НИКОГДА не переводим видимый GPU-процесс в EcoQoS (E-ядра) при расфокусе окна — только при сворачивании!
            eco_qos: ctx.minimized,
            tier: TrimTier::Tier2Gpu,
        },
        ProcessRole::Socket => ProcessPolicy {
            mem_priority: MEMORY_PRIORITY_BELOW_NORMAL,
            eco_qos: false,
            tier: TrimTier::Protected,
        },
        ProcessRole::Parent => ProcessPolicy {
            mem_priority: if ctx.focused && !ctx.minimized {
                MEMORY_PRIORITY_NORMAL
            } else {
                MEMORY_PRIORITY_MEDIUM
            },
            eco_qos: false,
            tier: TrimTier::Tier3Parent,
        },
        ProcessRole::Gmp => ProcessPolicy {
            mem_priority: MEMORY_PRIORITY_NORMAL,
            eco_qos: false,
            tier: TrimTier::Protected,
        },
    }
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
        Self {
            state: Arc::new(Mutex::new(GovernorState {
                started_at: Instant::now(),
                startup_anchored: false,
                context: BrowserContext::default(),
                last_focus_gain_at: None,
                last_restore_at: None,
                last_minimize_at: None,
                last_nav_or_tab_change_at: None,
                last_soft_gc_at: None,
                last_cap_trim_at: None,
                last_hot_trim_at: None,
                last_total_priv_ws: 0,
                history: HashMap::new(),
                last_classified: Vec::new(),
                last_classified_at: None,
                last_classified_parent: None,
                last_classified_ext_len: 0,
                last_snapshot: None,
                last_self_trim_at: None,
            })),
            pid_cache: Arc::new(Mutex::new(HashMap::new())),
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
        Vec<crate::classifier::ClassifiedProcess>,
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
            Some(guard.last_classified.clone())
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

        let fresh = self.enumerate_cached(ctx);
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
            guard.last_classified = fresh.clone();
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
    ) -> Vec<crate::classifier::ClassifiedProcess> {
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
            Some(guard.last_classified.clone())
        });
        if let Some(cached) = cached_opt {
            return cached;
        }
        let fresh = self.enumerate_cached(ctx);
        let fresh_at = Instant::now();
        if let Ok(mut guard) = self.state.lock() {
            guard.last_classified = fresh.clone();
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
        if let Ok(mut guard) = self.state.lock() {
            let was_focused = guard.context.focused;
            let was_minimized = guard.context.minimized;
            let was_navigating = guard.context.navigating;
            if next.extension_pids.is_empty() && next.parent_pid == guard.context.parent_pid {
                next.extension_pids = guard.context.extension_pids.clone();
            }
            let restored = (was_minimized && !next.minimized) || next.just_restored;
            let tab_pid_changed = next.active_tab_pid.is_some()
                && next.active_tab_pid != guard.context.active_tab_pid;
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
                && (next.parent_pid != guard.context.parent_pid || !guard.startup_anchored)
            {
                guard.started_at = now;
                guard.startup_anchored = true;
            }
            let nav_changed = (!was_navigating && next.navigating) || (was_navigating && !next.navigating);
            if next.active_tab_pid != guard.context.active_tab_pid || nav_changed {
                guard.last_nav_or_tab_change_at = Some(now);
            }
            if restored {
                guard.last_restore_at = Some(now);
                guard.last_minimize_at = None;
                // При разворачивании из трея не блокируем cap-защиту focus_grace!
                guard.last_focus_gain_at = None;
                wake_now = true;
            } else if (tab_pid_changed || nav_changed) && !next.minimized {
                // Мгновенно (< 5 мс) пробуждаем губернатор при переключении вкладки или начале/конце навигации
                wake_now = true;
            } else if !was_focused && next.focused && !next.minimized {
                guard.last_focus_gain_at = Some(now);
            }
            if !was_minimized && next.minimized {
                guard.last_minimize_at = Some(now);
            } else if !next.minimized {
                guard.last_minimize_at = None;
            }
            if next.minimized || restored || tab_pid_changed || (was_navigating && !next.navigating)
            {
                for h in guard.history.values_mut() {
                    h.hot_floor_ws = None;
                    h.hot_floor_pending = false;
                    h.hot_floor_updated_at = None;
                }
            }
            if invalidate_topology {
                guard.last_classified_at = None;
            }
            if invalidate_snapshot {
                guard.last_snapshot = None;
            }
            next.just_restored = false;
            guard.context = next;
        }
        wake_now
    }

    /// Немедленно восстанавливает `MEMORY_PRIORITY_NORMAL` + `eco_qos = false` при разворачивании окна
    /// (БЕЗ вызова `K32EmptyWorkingSet`), чтобы первый кадр и открытие `about:preferences` / вкладок
    /// проходили мгновенно без трэшинга!
    pub fn lift_foreground_controls(&self) {
        #[cfg(target_os = "windows")]
        {
            let ctx = self.context_snapshot();
            if ctx.minimized {
                return;
            }
            let classified = self.classified_or_enumerate(
                &ctx,
                Duration::from_millis(TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS),
            );
            let mut applied_updates: Vec<(u32, Option<u32>, Option<bool>)> = Vec::new();
            for cp in &classified {
                if !cp.role.is_gecko() {
                    continue;
                }
                let policy = resolve_policy_with_sub_role(cp.pid, cp.role, cp.sub_role.as_deref(), &ctx);
                let (ok_p, ok_e, _, _) = win_os::apply_process_controls(
                    cp.pid,
                    Some(policy.mem_priority),
                    Some(policy.eco_qos),
                    false,
                );
                if ok_p || ok_e {
                    applied_updates.push((
                        cp.pid,
                        if ok_p {
                            Some(policy.mem_priority)
                        } else {
                            None
                        },
                        if ok_e { Some(policy.eco_qos) } else { None },
                    ));
                }
            }
            if let Ok(mut guard) = self.state.lock() {
                for (pid, prio, eco) in applied_updates {
                    if let Some(h) = guard.history.get_mut(&pid) {
                        if let Some(p) = prio {
                            h.applied_mem_priority = Some(p);
                        }
                        if let Some(e) = eco {
                            h.applied_eco_qos = Some(e);
                        }
                    }
                }
            }
        }
    }

    /// Адаптивный интервал следующего тика (0.02% CPU в покое + быстрый 500мс перехват GPU-пика при загрузке!):
    /// - 500 мс во время активной навигации или при разгоне > 185 МБ (успевает срезать 500 МБ GPU-пик до его роста!);
    /// - 1000 мс при разворачивании из трея;
    /// - 1500 мс в зоне спайка (> 148 МБ) или в пост-контроле;
    /// - 3000 мс в спокойном состоянии (<= 148 МБ);
    /// - 2500 / 5000 мс в свёрнутом состоянии (трей).
    pub fn recommended_tick_interval(&self) -> Duration {
        let now = Instant::now();
        if let Ok(guard) = self.state.lock() {
            if guard.context.minimized {
                if guard.last_total_priv_ws > TOTAL_BROWSER_MINIMIZED_CAP_BYTES {
                    return Duration::from_millis(2500);
                }
                return Duration::from_millis(5000);
            }
            let since_start = now.saturating_duration_since(guard.started_at);
            let has_audible = !guard.context.audible_pids.is_empty();
            if since_start < Duration::from_secs(STARTUP_BURST_SECS) {
                if has_audible && since_start >= Duration::from_secs(5) {
                    return Duration::from_millis(250);
                }
                return Duration::from_millis(150);
            }
            let in_startup_watch = since_start < Duration::from_secs(STARTUP_FAST_WATCH_SECS);
            if in_startup_watch
                || guard.context.navigating
                || (!has_audible && guard.last_total_priv_ws > TOTAL_BROWSER_HARD_SPIKE_BYTES)
                || (has_audible && guard.last_total_priv_ws > 220 * MB)
            {
                return Duration::from_millis(500);
            }
            let in_restore = is_in_restore_watch(guard.last_restore_at, now);
            if in_restore
                || (!has_audible && guard.last_total_priv_ws > TOTAL_BROWSER_FAST_POLL_BYTES)
                || is_in_post_cap_vigilance(guard.last_cap_trim_at, now)
            {
                return Duration::from_millis(1000);
            }
            if has_audible && guard.last_total_priv_ws > TOTAL_BROWSER_FAST_POLL_BYTES {
                return Duration::from_millis(2000);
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
            let faults_map: HashMap<u32, f64> = if include_processes {
                self.state
                    .lock()
                    .map(|g| {
                        g.history
                            .iter()
                            .map(|(&pid, h)| (pid, h.faults_per_sec))
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                HashMap::new()
            };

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
                    let fps = faults_map.get(&cp.pid).copied().unwrap_or(0.0);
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
                        faults_per_sec: (fps * 10.0).round() / 10.0,
                    });
                }
            }

            let snap = EngineMemorySnapshot {
                ok: true,
                engine: ENGINE_NAME,
                process_count: proc_count,
                private_ws_bytes: total_priv_ws,
                working_set_bytes: total_ws,
                commit_bytes: total_commit,
                processes: procs,
            };

            let snap_now = Instant::now();
            if let Ok(mut guard) = self.state.lock() {
                let keep_existing_full = !include_processes
                    && guard.last_snapshot.as_ref().map_or(false, |(ts, s)| {
                        s.processes.is_some()
                            && snap_now.saturating_duration_since(*ts)
                                < Duration::from_millis(SNAPSHOT_CACHE_TTL_MS)
                    });
                if !keep_existing_full {
                    guard.last_snapshot = Some((snap_now, snap.clone()));
                }
            }

            snap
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
            let (ctx, topo_ttl_ms) = if let Ok(guard) = self.state.lock() {
                let in_restore = is_in_restore_watch(guard.last_restore_at, now_pre);
                let since_start = now_pre.saturating_duration_since(guard.started_at);
                let in_burst = since_start < Duration::from_secs(STARTUP_BURST_SECS);
                let in_startup = since_start < Duration::from_secs(STARTUP_FAST_WATCH_SECS);
                let has_audible_pre = !guard.context.audible_pids.is_empty();
                let in_burst_topo =
                    in_burst && (!has_audible_pre || since_start < Duration::from_secs(5));
                let ttl = if in_burst_topo || guard.last_classified.len() < 5 {
                    TOPOLOGY_CACHE_STARTUP_BURST_TTL_MS
                } else if in_startup
                    || guard.context.navigating
                    || (!has_audible_pre && guard.last_total_priv_ws > 210 * MB)
                    || (has_audible_pre && guard.last_total_priv_ws > 220 * MB)
                {
                    TOPOLOGY_CACHE_STARTUP_TTL_MS
                } else if !in_restore
                    && ((has_audible_pre && guard.last_total_priv_ws <= 220 * MB)
                        || guard.last_total_priv_ws <= TOTAL_BROWSER_FAST_POLL_BYTES)
                {
                    TOPOLOGY_CACHE_TICK_CALM_TTL_MS
                } else {
                    TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS
                };
                (guard.context.clone(), ttl)
            } else {
                (BrowserContext::default(), TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS)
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
            let now = Instant::now();
            let self_pid = std::process::id();
            let alive_pids: HashSet<u32> = classified.iter().map(|c| c.pid).collect();

            // Суммируем общий и СЖИМАЕМЫЙ Private WS (отделяя защищённые Widevine DRM `gmp` и `socket`,
            // чтобы 65 МБ Widevine DRM никогда не провоцировали бесконечную пилу сбросов остального браузера!)
            let mut total_gecko_priv_ws = 0u64;
            let mut protected_priv_ws = 0u64;
            for &(idx, metrics) in &measured {
                let cp = &classified[idx];
                if cp.role.is_gecko() {
                    total_gecko_priv_ws =
                        total_gecko_priv_ws.saturating_add(metrics.private_ws_bytes);
                    if matches!(cp.role, ProcessRole::Gmp | ProcessRole::Socket) {
                        protected_priv_ws =
                            protected_priv_ws.saturating_add(metrics.private_ws_bytes);
                    }
                }
            }
            let trimmable_priv_ws = total_gecko_priv_ws.saturating_sub(protected_priv_ws);

            // (pid, policy, apply_mem_prio, apply_eco_qos, trim_action)
            let mut actions: Vec<(u32, ProcessPolicy, bool, bool, TrimAction)> = Vec::new();

            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(_) => return report,
            };

            guard.history.retain(|pid, _| alive_pids.contains(pid));
            guard.last_total_priv_ws = trimmable_priv_ws;
            if !guard.startup_anchored
                && measured
                    .iter()
                    .any(|&(idx, _)| classified[idx].role == ProcessRole::Parent)
            {
                guard.started_at = now;
                guard.startup_anchored = true;
            }
            let since_start = now.saturating_duration_since(guard.started_at);
            let in_startup_burst = since_start < Duration::from_secs(STARTUP_BURST_SECS);
            let in_gmp_startup_grace = since_start < Duration::from_secs(GMP_STARTUP_GRACE_SECS);

            if guard.context.dragging {
                report.skipped_dragging = true;
                return report;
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
            let in_nav_grace = is_in_nav_grace(
                guard.last_nav_or_tab_change_at,
                live_ctx.navigating,
                now,
            );
            let nav_hot_protected = !live_ctx.minimized
                && in_nav_grace
                && trimmable_priv_ws <= NAV_GRACE_BYPASS_BYTES;
            let user_active_input = !live_ctx.minimized
                && live_ctx.focused
                && win_os::user_idle_ms() < ACTIVE_INPUT_GRACE_MS;
            let has_audible = !live_ctx.audible_pids.is_empty()
                && live_ctx.audible_pids.iter().any(|p| alive_pids.contains(p));
            let effective_cap = if live_ctx.minimized {
                TOTAL_BROWSER_MINIMIZED_CAP_BYTES
            } else if has_audible {
                TOTAL_BROWSER_AUDIBLE_CAP_BYTES
            } else {
                TOTAL_BROWSER_CAP_BYTES
            };
            let cap_guard_active = !in_minimize_settle && trimmable_priv_ws > effective_cap;
            let focus_grace =
                !cap_guard_active && !live_ctx.minimized && is_in_focus_grace(guard.last_focus_gain_at, now);
            report.focus_grace_active = focus_grace;
            report.cap_guard_active = cap_guard_active;

            // Первый проход: обновляем историю (page faults/s, CPU %, growth delta),
            // фиксируем / плавно снижаем адаптивный `hot_floor_ws` и оцениваем Thrash Circuit-Breaker
            // ДО отбора жертв cap-guard.
            let num_cpus = logical_cpus();
            // (sample_updated, delta_ws, live_fps, live_cpu_pct, live_delta_signed)
            let mut sampled_stats: Vec<(bool, u64, f64, f64, i64)> =
                Vec::with_capacity(measured.len());
            for &(idx, metrics) in &measured {
                let cp = &classified[idx];
                let policy = resolve_policy_with_sub_role(cp.pid, cp.role, cp.sub_role.as_deref(), &live_ctx);
                let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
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
                // фиксируем через 6..10с после trim и плавно снижаем на 4 МБ/мин при простое.
                if sample_updated && hist.hot_floor_pending {
                    if let Some(trim_at) = hist.last_trim_at {
                        let since_trim = now.saturating_duration_since(trim_at).as_secs();
                        if since_trim >= 6 && (hist.faults_per_sec < 800.0 || since_trim >= 10) {
                            let floor_cap = if cp.role == ProcessRole::Gmp {
                                28 * MB
                            } else {
                                hot_floor_max_bytes(policy.tier, is_audible_proc)
                            };
                            hist.hot_floor_ws = Some(metrics.private_ws_bytes.min(floor_cap));
                            hist.hot_floor_pending = false;
                            hist.hot_floor_updated_at = Some(now);
                        }
                    } else {
                        hist.hot_floor_pending = false;
                    }
                } else if sample_updated {
                    if let (Some(floor), Some(updated_at)) =
                        (hist.hot_floor_ws, hist.hot_floor_updated_at)
                    {
                        let elapsed = now.saturating_duration_since(updated_at).as_secs();
                        if cp.role == ProcessRole::Gmp {
                            if elapsed >= 60
                                && hist.cpu_pct < 0.8
                                && hist.faults_per_sec < 120.0
                                && floor > GMP_LRU_TARGET_PRIV_BYTES
                            {
                                let steps = elapsed / 60;
                                let decay = HOT_FLOOR_DECAY_PER_MIN_BYTES.saturating_mul(steps);
                                hist.hot_floor_ws = Some(
                                    floor
                                        .saturating_sub(decay)
                                        .max(GMP_LRU_TARGET_PRIV_BYTES),
                                );
                                hist.hot_floor_updated_at = Some(now);
                            }
                        } else {
                            let effective_decay_cpu =
                                if policy.tier == TrimTier::Tier3ActiveTab && is_audible_proc {
                                    hist.cpu_pct * 0.5
                                } else {
                                    hist.cpu_pct
                                };
                            if let Some(decayed) = decay_hot_floor_bytes(
                                floor,
                                policy.tier,
                                elapsed,
                                effective_decay_cpu,
                                hist.faults_per_sec,
                            ) {
                                hist.hot_floor_ws = Some(decayed);
                                hist.hot_floor_updated_at = Some(now);
                            }
                        }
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
                        let use_pulse_check = !live_ctx.minimized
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
                        match decision {
                            ThrashCheckDecision::Backoff => {
                                hist.cooldown_secs = if !live_ctx.minimized && is_hot_tier {
                                    next_pulse_thrash_cooldown_secs(hist.cooldown_secs)
                                } else {
                                    next_thrash_cooldown_secs(hist.cooldown_secs)
                                };
                                hist.pending_thrash_check = false;
                                report.thrash_backoffs += 1;
                            }
                            ThrashCheckDecision::ResetNormal => {
                                hist.cooldown_secs = 0;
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

            let hot_stagger_active = is_hot_trim_staggered(
                guard.last_hot_trim_at,
                trimmable_priv_ws,
                live_ctx.minimized,
                now,
            );
            // 1) Приоритетный адресный LRU-перехватчик пиков (`surge_lru_victims`):
            //    использует ТОЛЬКО `PulseLru` (сохраняет горячий рабочий набор 42–80 МБ в RAM!),
            //    поэтому безопасно режет 880–1140 МБ пики Spotify/Карт прямо на старте БЕЗ 21% CPU-пилы!
            let mut surge_lru_victims: HashSet<u32> = HashSet::new();
            // 2) Tier-first бюджетируемый отбор жертв по сжимаемой памяти (`cap_victims`) для спокойного режима.
            let mut cap_victims: HashSet<u32> = if cap_guard_active || !live_ctx.minimized {
                let mut cap_candidates: Vec<(u32, TrimTier, u64)> = Vec::new();
                for (m_idx, &(idx, metrics)) in measured.iter().enumerate() {
                    let cp = &classified[idx];
                    if !cp.role.is_gecko() || cp.pid == self_pid {
                        continue;
                    }
                    let policy = resolve_policy_with_sub_role(cp.pid, cp.role, cp.sub_role.as_deref(), &live_ctx);
                    let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
                    let (_, _, effective_fps, live_cpu_pct, live_delta_signed) =
                        sampled_stats[m_idx];
                    let (
                        since_trim_ms,
                        since_audible_trim_ms,
                        hist_cd_secs,
                        hist_samples,
                        hist_hot_floor_ws,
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
                                h.ws_after_trim,
                            )
                        })
                        .unwrap_or((None, None, 0, 0, None, None));
                    if is_process_surging_for_phase(
                        trimmable_priv_ws,
                        policy.tier,
                        metrics.private_ws_bytes,
                        hist_ws_after_trim,
                        since_trim_ms,
                        is_audible_proc,
                        live_ctx.minimized,
                        in_startup_burst,
                    ) {
                        let allow_surge = if !in_startup_burst && has_audible {
                            match policy.tier {
                                TrimTier::Tier2Gpu => true,
                                TrimTier::Tier3Parent => {
                                    metrics.private_ws_bytes > 120 * MB
                                        || (effective_fps <= 1200.0
                                            && since_trim_ms.map_or(true, |ms| {
                                                ms >= hist_cd_secs
                                                    .min(30)
                                                    .saturating_mul(1000)
                                                    .max(6_000)
                                            }))
                                }
                                _ => {
                                    metrics.private_ws_bytes > 130 * MB
                                        || (effective_fps <= 1200.0
                                            && since_trim_ms.map_or(true, |ms| {
                                                ms >= hist_cd_secs
                                                    .min(30)
                                                    .saturating_mul(1000)
                                                    .max(8_000)
                                            }))
                                }
                            }
                        } else {
                            true
                        };
                        if allow_surge
                            && plan_hot_pulse_lru(
                                policy.tier,
                                is_audible_proc,
                                true,
                                in_startup_burst,
                                has_audible,
                                metrics.working_set_bytes,
                                metrics.private_ws_bytes,
                            )
                            .is_some()
                        {
                            surge_lru_victims.insert(cp.pid);
                            continue;
                        }
                    }
                    if !cap_guard_active {
                        continue;
                    }
                    if is_active_audio_utility(
                        cp.role,
                        cp.sub_role.as_deref(),
                        has_audible,
                        live_ctx.minimized,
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
                        && is_hot
                        && plan_hot_pulse_lru(
                            policy.tier,
                            is_audible_proc,
                            false,
                            in_startup_burst,
                            has_audible,
                            metrics.working_set_bytes,
                            metrics.private_ws_bytes,
                        )
                        .is_none()
                    {
                        continue;
                    }
                    if is_protected_during_active_input(
                        policy.tier,
                        trimmable_priv_ws,
                        user_active_input,
                        in_restore_watch,
                    ) || is_protected_during_nav_grace(
                        policy.tier,
                        trimmable_priv_ws,
                        in_nav_grace,
                        live_ctx.minimized,
                    ) {
                        continue;
                    }
                    // Ступенчатый контроль звучащей вкладки (аудио / WebAudio) БЕЗ 180с слепой блокировки:
                    // бережём <= 44 МБ, работаем на реальном CPU 2–2.5%, безусловно рвём утечки > 1024 МБ за 8с!
                    if !live_ctx.minimized
                        && is_audible_proc
                        && policy.tier == TrimTier::Tier3ActiveTab
                    {
                        let eff_since_audible_ms = match (since_audible_trim_ms, since_trim_ms) {
                            (Some(a), Some(b)) => Some(a.min(b)),
                            (a, b) => a.or(b),
                        };
                        let is_runaway = trimmable_priv_ws > HARD_OOM_BYPASS_BYTES;
                        let growth_calm =
                            is_runaway || live_delta_signed <= CAP_MAX_GROWTH_DELTA_HARD_SPIKE_BYTES as i64;
                        if (is_runaway || hist_samples >= 2)
                            && growth_calm
                            && should_trim_audible_tab_fg(
                                trimmable_priv_ws,
                                metrics.private_ws_bytes,
                                hist_hot_floor_ws,
                                eff_since_audible_ms,
                                effective_fps,
                                live_cpu_pct,
                                hist_cd_secs,
                            )
                        {
                            cap_candidates.push((cp.pid, policy.tier, metrics.private_ws_bytes));
                        }
                        continue;
                    }
                    if !is_process_calm_for_hot_trim(
                        policy.tier,
                        live_cpu_pct,
                        live_delta_signed,
                        hist_samples,
                        trimmable_priv_ws,
                        live_ctx.minimized,
                        is_audible_proc,
                    ) {
                        continue;
                    }
                    let hot_threshold = effective_hot_threshold(
                        policy.tier,
                        is_audible_proc,
                        hist_hot_floor_ws,
                        trimmable_priv_ws,
                        live_ctx.minimized,
                    );
                    let dead_idle_release = !live_ctx.minimized
                        && !(policy.tier == TrimTier::Tier3Parent
                            && metrics.private_ws_bytes <= 60 * MB)
                        && !(has_audible && trimmable_priv_ws <= TOTAL_BROWSER_SPIKE_CAP_BYTES)
                        && is_dead_idle_for_backoff_release(
                            policy.tier,
                            live_cpu_pct,
                            effective_fps,
                            live_delta_signed,
                            hist_samples,
                            is_audible_proc,
                        )
                        && metrics.private_ws_bytes
                            > hot_threshold.saturating_add(DEAD_IDLE_MIN_EXCESS_BYTES)
                        && since_trim_ms.map_or(true, |ms| ms >= DEAD_IDLE_COOLDOWN_MS);
                    if dead_idle_release
                        || should_trim_for_total_cap(
                            trimmable_priv_ws,
                            policy.tier,
                            metrics.private_ws_bytes,
                            since_trim_ms,
                            in_restore_watch,
                            effective_fps,
                            hist_cd_secs,
                            live_ctx.minimized,
                            has_audible,
                            hist_hot_floor_ws,
                        )
                    {
                        cap_candidates.push((cp.pid, policy.tier, metrics.private_ws_bytes));
                    }
                }
                select_cap_guard_victims(
                    &cap_candidates,
                    trimmable_priv_ws,
                    live_ctx.minimized,
                    has_audible,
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
            // и окно не свёрнуто, НЕ вызываем беспричинные фоновые K32EmptyWorkingSet на GPU / Parent / ActiveTab!
            let allow_hot_background_trim = !in_minimize_settle
                && (live_ctx.minimized || trimmable_priv_ws > effective_cap);
            // Строгий однопроцессный лимит для горячих процессов в открытом окне (<= 1 за 2.5с!)
            let mut hot_trimmed_this_tick = !live_ctx.minimized
                && (hot_stagger_active
                    || (cap_guard_active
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
            let mut did_trim_hot_now = false;

            for (m_idx, &(idx, metrics)) in measured.iter().enumerate() {
                let cp = &classified[idx];
                report.scanned += 1;

                let policy = resolve_policy_with_sub_role(cp.pid, cp.role, cp.sub_role.as_deref(), &live_ctx);
                let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
                let is_active_audio_util = is_active_audio_utility(
                    cp.role,
                    cp.sub_role.as_deref(),
                    has_audible,
                    live_ctx.minimized,
                );
                let (sample_updated, delta_ws, live_fps, live_cpu_pct, live_delta_signed) =
                    sampled_stats[m_idx];
                let hist = guard
                    .history
                    .entry(cp.pid)
                    .or_insert_with(|| PidHistory::new(now, metrics));

                let need_mem_prio = hist.applied_mem_priority != Some(policy.mem_priority);
                let need_eco_qos = hist.applied_eco_qos != Some(policy.eco_qos);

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
                if surge_lru_victims.contains(&cp.pid) {
                    do_trim = true;
                    is_active_surge_trim = true;
                    did_trim_hot_now = true;
                    hist.ws_before_trim = Some(metrics.private_ws_bytes);
                    hist.commit_at_trim = Some(metrics.commit_bytes);
                    hist.last_trim_at = Some(now);
                    hist.last_settle_at = now;
                    if is_audible_proc && !live_ctx.minimized {
                        hist.last_audible_trim_at = Some(now);
                    }
                    if !in_startup_burst && has_audible {
                        hist.pending_thrash_check = true;
                        hist.hot_floor_pending = true;
                    }
                    hist.settle_ticks = 0;
                    report.trimmed_cap += 1;
                } else if cap_guard_active && cap_victims.contains(&cp.pid) {
                    do_trim = true;
                    // В открытом окне горячие процессы используют ТОЛЬКО мягкий `PulseLru`
                    // (сохраняют горячий рабочий набор); для `Tier3Parent` (всегда) и при активном аудио
                    // взводим PulseLru-осведомлённый Thrash Circuit-Breaker, НИКОГДА не ставя cooldown=30 на здоровый trim.
                    let uses_pulse_lru = !live_ctx.minimized && is_hot_tier;
                    if is_hot_tier && !uses_pulse_lru && hist.pending_thrash_check {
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
                        if !live_ctx.minimized {
                            hist.hot_floor_pending = true;
                            if is_audible_proc {
                                hist.last_audible_trim_at = Some(now);
                            }
                        }
                        if uses_pulse_lru {
                            hist.pending_thrash_check =
                                has_audible || policy.tier == TrimTier::Tier3Parent;
                        } else {
                            if hist.cooldown_secs == 0 {
                                hist.cooldown_secs = TIER3_INITIAL_COOLDOWN_SECS;
                            }
                            hist.pending_thrash_check = true;
                        }
                    } else {
                        hist.pending_thrash_check = false;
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
                    && is_audible_proc
                    && !should_trim_audible_tab_fg(
                        trimmable_priv_ws,
                        metrics.private_ws_bytes,
                        hist.hot_floor_ws,
                        eff_since_audible_ms,
                        live_fps,
                        live_cpu_pct,
                        hist.cooldown_secs,
                    );
                let hot_process_calm = is_process_calm_for_hot_trim(
                    policy.tier,
                    live_cpu_pct,
                    live_delta_signed,
                    hist.sample_count,
                    trimmable_priv_ws,
                    live_ctx.minimized,
                    is_audible_proc,
                );

                // Post-Purge / Post-Tier3 Late Commit-Drop Catchup
                if !do_trim
                    && !is_protected_audible_fg
                    && allow_hot_background_trim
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
                        user_active_input,
                        in_restore_watch,
                    )
                    && !is_protected_during_nav_grace(
                        policy.tier,
                        trimmable_priv_ws,
                        in_nav_grace,
                        live_ctx.minimized,
                    )
                {
                    let threshold = tier_threshold_bytes(policy.tier);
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
                                || plan_hot_pulse_lru(
                                    policy.tier,
                                    is_audible_proc,
                                    false,
                                    in_startup_burst,
                                    has_audible,
                                    metrics.working_set_bytes,
                                    metrics.private_ws_bytes,
                                )
                                .is_some();
                            if can_execute {
                                do_trim = true;
                                if is_hot_tier && !live_ctx.minimized {
                                    hot_trimmed_this_tick = true;
                                    did_trim_hot_now = true;
                                    hist.hot_floor_pending = true;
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

                // Принимаем решение о мягком trim по уровням (Tier 1 / Tier 2 / Tier 3):
                // подавляем во время MINIMIZE_SETTLE_GRACE_MS, чтобы tray_minimize отработал без отскока.
                if !do_trim && !in_minimize_settle && hist.sample_count >= 1 && cp.pid != self_pid {
                    match policy.tier {
                        TrimTier::Tier1Background => {
                            if is_active_audio_util {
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
                            if allow_hot_background_trim
                                && (live_ctx.minimized || !hot_trimmed_this_tick)
                                && hot_process_calm
                                && sample_updated
                                && !user_active_input
                                && !nav_hot_protected =>
                        {
                            let gpu_threshold = if hist.hot_floor_ws.is_some() {
                                TIER2_GPU_THRESHOLD_BYTES.max(effective_hot_threshold(
                                    TrimTier::Tier2Gpu,
                                    false,
                                    hist.hot_floor_ws,
                                    trimmable_priv_ws,
                                    live_ctx.minimized,
                                ))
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
                                if should_trim_tier2(
                                    focus_grace,
                                    metrics.private_ws_bytes,
                                    delta_ws,
                                    hist.faults_per_sec,
                                    hist.settle_ticks,
                                    since_trim_secs,
                                    eff_cooldown,
                                    hist.ws_after_trim,
                                ) && (live_ctx.minimized
                                    || plan_hot_pulse_lru(
                                        policy.tier,
                                        is_audible_proc,
                                        false,
                                        in_startup_burst,
                                        has_audible,
                                        metrics.working_set_bytes,
                                        metrics.private_ws_bytes,
                                    )
                                    .is_some())
                                {
                                    do_trim = true;
                                    if !live_ctx.minimized {
                                        hot_trimmed_this_tick = true;
                                        did_trim_hot_now = true;
                                        hist.hot_floor_pending = true;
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
                            if !is_protected_audible_fg
                                && allow_hot_background_trim
                                && (live_ctx.minimized || !hot_trimmed_this_tick)
                                && hot_process_calm
                                && sample_updated
                                && !user_active_input
                                && !nav_hot_protected
                                && !in_soft_gc_settle =>
                        {
                            let is_audible_tab = policy.tier == TrimTier::Tier3ActiveTab
                                && is_audible_proc;
                            let base_threshold = if is_audible_tab {
                                TIER3_AUDIBLE_TAB_THRESHOLD_BYTES
                            } else {
                                effective_tier3_threshold(
                                    policy.tier,
                                    delta_ws,
                                    hist.faults_per_sec,
                                )
                            };
                            let threshold = if hist.hot_floor_ws.is_some() {
                                base_threshold.max(effective_hot_threshold(
                                    policy.tier,
                                    is_audible_tab,
                                    hist.hot_floor_ws,
                                    trimmable_priv_ws,
                                    live_ctx.minimized,
                                ))
                            } else {
                                base_threshold
                            };
                            let emergency = tier_emergency_bytes(policy.tier);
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
                            ) && (live_ctx.minimized
                                || plan_hot_pulse_lru(
                                    policy.tier,
                                    is_audible_proc,
                                    false,
                                    in_startup_burst,
                                    has_audible,
                                    metrics.working_set_bytes,
                                    metrics.private_ws_bytes,
                                )
                                .is_some())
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
                                && !user_active_input
                                && !nav_hot_protected
                                && !hot_trimmed_this_tick
                                && sample_updated
                                && should_pulse_lru_gmp(
                                    metrics.private_ws_bytes,
                                    hist.hot_floor_ws,
                                    since_trim_secs,
                                    hist.cooldown_secs,
                                    live_cpu_pct,
                                    live_fps,
                                    live_delta_signed,
                                    hist.sample_count,
                                    in_gmp_startup_grace,
                                )
                            {
                                if let Some(target_total) = compute_lru_pulse_target_total_ws_ex(
                                    metrics.working_set_bytes,
                                    metrics.private_ws_bytes,
                                    GMP_LRU_TARGET_PRIV_BYTES,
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

                let trim_action = if let Some(explicit) = explicit_trim_action {
                    explicit
                } else if !do_trim {
                    TrimAction::None
                } else if cp.role == ProcessRole::Gmp {
                    TrimAction::None
                } else if is_active_audio_util {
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
                } else if live_ctx.minimized || !is_hot_tier {
                    TrimAction::FullEmpty
                } else {
                    match plan_hot_pulse_lru(
                        policy.tier,
                        is_audible_proc,
                        is_active_surge_trim,
                        in_startup_burst,
                        has_audible,
                        metrics.working_set_bytes,
                        metrics.private_ws_bytes,
                    ) {
                        Some(target_total) => TrimAction::PulseLru(target_total),
                        None => TrimAction::None,
                    }
                };

                if need_mem_prio || need_eco_qos || trim_action.is_active() {
                    actions.push((
                        cp.pid,
                        policy,
                        need_mem_prio,
                        need_eco_qos,
                        trim_action,
                    ));
                }
            }

            if report.trimmed_cap > 0 {
                guard.last_cap_trim_at = Some(now);
            }
            if !live_ctx.minimized
                && (did_trim_hot_now
                    || report.trimmed_tier2 > 0
                    || report.trimmed_tier3 > 0
                    || report.trimmed_late_catchup > 0)
            {
                guard.last_hot_trim_at = Some(now);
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

            drop(guard);

            // Применяем системные вызовы Win32 вне мьютекса
            let mut applied_updates: Vec<(
                u32,
                Option<u32>,
                Option<bool>,
                Option<ProcessMemoryMetrics>,
            )> = Vec::new();
            let mut hot_trimmed_exec = 0usize;
            for (pid, policy, need_mem_prio, need_eco_qos, trim_action) in actions {
                if trim_action.is_active() && self.context_snapshot().dragging {
                    break;
                }
                let is_hot = matches!(
                    policy.tier,
                    TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                );
                if matches!(trim_action, TrimAction::FullEmpty) && is_hot && !ctx.minimized {
                    if hot_trimmed_exec > 0 {
                        std::thread::sleep(Duration::from_millis(MULTI_HOT_TRIM_SLEEP_MS));
                    }
                    hot_trimmed_exec += 1;
                }
                let (ok_prio, ok_eco, _ok_trim, post_trim_metrics) =
                    win_os::apply_process_controls_with_trim(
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
                        trim_action,
                    );
                if ok_prio || ok_eco {
                    report.prioritized += 1;
                }
                if ok_prio || ok_eco || post_trim_metrics.is_some() {
                    applied_updates.push((
                        pid,
                        if ok_prio {
                            Some(policy.mem_priority)
                        } else {
                            None
                        },
                        if ok_eco { Some(policy.eco_qos) } else { None },
                        post_trim_metrics,
                    ));
                }
            }

            if !applied_updates.is_empty() {
                if let Ok(mut guard) = self.state.lock() {
                    let mut saved_bytes = 0u64;
                    let mut had_post_trim = false;
                    for (pid, prio, eco, post_trim) in applied_updates {
                        if let Some(h) = guard.history.get_mut(&pid) {
                            if let Some(p) = prio {
                                h.applied_mem_priority = Some(p);
                            }
                            if let Some(e) = eco {
                                h.applied_eco_qos = Some(e);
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

            // Мягко держим сам процесс vault-server компактным не чаще 1 раза в 120с при превышении 8 МБ
            if should_self_trim {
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
            let mut trimmable_before_priv_ws = 0u64;
            for cp in &classified {
                if !cp.role.is_gecko() || excluded.contains(&cp.pid) {
                    measured_before.push(None);
                    continue;
                }
                let m = read_process_memory(cp.pid);
                if let Some(ref mm) = m {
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

            // Снимок (since_trim_secs, effective_fps, cooldown_secs, effective_cpu_pct) для координации `PostLoad` и `TrayRestore`
            let hist_snap_map: HashMap<u32, (Option<u64>, f64, u64, f64)> =
                if matches!(mode, PurgeMode::PostLoad | PurgeMode::TrayRestore) {
                    let measured_snap: HashMap<u32, (u32, u64)> = classified
                        .iter()
                        .zip(measured_before.iter())
                        .filter_map(|(cp, m)| {
                            m.map(|mm| (cp.pid, (mm.page_fault_count, mm.cpu_time_100ns)))
                        })
                        .collect();
                    let num_cpus = logical_cpus();
                    self.state
                        .lock()
                        .map(|g| {
                            g.history
                                .iter()
                                .map(|(&pid, h)| {
                                    let since_secs = h
                                        .last_trim_at
                                        .map(|t| now.saturating_duration_since(t).as_secs());
                                    let (eff_fps, eff_cpu_pct) =
                                        if let Some(&(cur_faults, cur_cpu_100ns)) =
                                            measured_snap.get(&pid)
                                        {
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
                                    (pid, (since_secs, eff_fps, h.cooldown_secs, eff_cpu_pct))
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                } else {
                    HashMap::new()
                };

            let nav_grace_active = if matches!(mode, PurgeMode::PostLoad) {
                let last_nav_at = self
                    .state
                    .lock()
                    .ok()
                    .and_then(|g| g.last_nav_or_tab_change_at);
                live_ctx.navigating && is_in_nav_grace(last_nav_at, true, now)
            } else {
                false
            };

            // В режимах PostLoad / TrayRestore в открытом окне ВСЕГДА сжимаем МАКСИМУМ 1 горячий процесс
            // за вызов (самый крупный — обычно GPU с холодными буферами), чтобы НИКОГДА не вызывать
            // одновременный рефолт Parent + Tab + GPU на тяжёлых SPA!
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
            let mut catchup_records: Vec<(
                u32,
                ProcessRole,
                ProcessMemoryMetrics,
                ProcessMemoryMetrics,
                ProcessPolicy,
                bool,
                bool,
            )> = Vec::new();

            for (idx, cp) in classified.iter().enumerate() {
                let policy = resolve_policy_with_sub_role(cp.pid, cp.role, cp.sub_role.as_deref(), &live_ctx);

                if !cp.role.is_gecko() {
                    if cp.pid != self_pid {
                        let _ = win_os::apply_process_controls(
                            cp.pid,
                            Some(policy.mem_priority),
                            Some(policy.eco_qos),
                            true,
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

                let has_audible_purge = !live_ctx.audible_pids.is_empty();
                let is_active_audio_util = is_active_audio_utility(
                    cp.role,
                    cp.sub_role.as_deref(),
                    has_audible_purge,
                    live_ctx.minimized,
                );
                let skip_trim = if is_active_audio_util
                    && matches!(
                        mode,
                        PurgeMode::PostLoad
                            | PurgeMode::TrayRestore
                            | PurgeMode::Background
                            | PurgeMode::Startup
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
                    PurgeMode::Background => !matches!(policy.tier, TrimTier::Tier1Background),
                    PurgeMode::Startup => {
                        should_skip_startup_trim(cp.role, policy.tier, m_before.private_ws_bytes)
                    }
                    PurgeMode::TrayMinimize => {
                        matches!(cp.role, ProcessRole::Gmp | ProcessRole::Socket)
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
                        let (since_trim_secs, hist_fps, _hist_cd_secs, hist_cpu_pct) =
                            hist_snap_map
                                .get(&cp.pid)
                                .copied()
                                .unwrap_or((None, 0.0, 0, 0.0));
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
                        } else if is_hot && trimmable_before_priv_ws <= TOTAL_BROWSER_SPIKE_CAP_BYTES {
                            // При штатном разворачивании (<= 148 МБ) не сносим горячие Parent/Tab/GPU —
                            // только восстанавливаем приоритеты памяти в ветке skip_trim!
                            true
                        } else if is_hot
                            && user_active_now
                            && trimmable_before_priv_ws <= TOTAL_BROWSER_HARD_SPIKE_BYTES
                        {
                            // Пользователь активно двигает мышью / печатает — не прерываем ввод!
                            true
                        } else if is_hot
                            && hist_cpu_pct > max_restore_cpu
                            && trimmable_before_priv_ws <= TOTAL_BROWSER_HARD_SPIKE_BYTES
                        {
                            // Процесс сейчас активно потребляет CPU — не провоцируем page-fault пилу!
                            true
                        } else if is_hot
                            && hist_fps > CAP_RESTORE_TIER3_MAX_FAULTS_PER_SEC
                            && trimmable_before_priv_ws <= TOTAL_BROWSER_HARD_SPIKE_BYTES
                        {
                            // Процесс сейчас активно подгружает страницы после разворачивания — не фризим!
                            true
                        } else if is_audible_tab
                            && m_before.private_ws_bytes <= CAP_AUDIBLE_TAB_THRESHOLD_BYTES
                        {
                            true
                        } else if recently_trimmed_tier3 {
                            true
                        } else {
                            m_before.private_ws_bytes <= cap_threshold_bytes(policy.tier)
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
                        if policy.tier == TrimTier::Protected {
                            true
                        } else if nav_grace_active && is_tier2_or_3 && !is_hard_oom {
                            // Не режем горячие процессы (Parent/Tab/GPU) во время активной загрузки страницы (кроме разгона > 220 МБ)!
                            true
                        } else if !live_ctx.minimized && live_ctx.audible_pids.contains(&cp.pid) {
                            let (since_trim_secs, hist_fps, _hist_cd_secs, hist_cpu_pct) =
                                hist_snap_map
                                    .get(&cp.pid)
                                    .copied()
                                    .unwrap_or((None, 0.0, 0, 0.0));
                            let above_audible_postload = m_before.private_ws_bytes
                                > POST_LOAD_AUDIBLE_TAB_THRESHOLD_BYTES;
                            if !above_audible_postload {
                                true
                            } else if is_hard_oom {
                                !since_trim_secs.map_or(true, |s| s >= 3)
                            } else if is_heavy {
                                let cooldown_ok = since_trim_secs.map_or(true, |s| s >= 5);
                                let fps_ok = hist_fps <= 1800.0;
                                let cpu_ok = hist_cpu_pct
                                    <= HARD_OOM_TRIM_MAX_CPU_PCT
                                        .max(HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT);
                                !(cooldown_ok && fps_ok && cpu_ok)
                            } else {
                                let cooldown_ok = since_trim_secs.map_or(true, |s| s >= 30);
                                let fps_ok = hist_fps <= 450.0;
                                let cpu_ok = hist_cpu_pct <= HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT;
                                !(cooldown_ok && fps_ok && cpu_ok)
                            }
                        } else {
                            let user_active_now = !live_ctx.minimized
                                && live_ctx.focused
                                && win_os::user_idle_ms() < ACTIVE_INPUT_GRACE_MS;
                            let (since_trim_secs, hist_fps, hist_cd_secs, hist_cpu_pct) =
                                hist_snap_map
                                    .get(&cp.pid)
                                    .copied()
                                    .unwrap_or((None, 0.0, 0, 0.0));
                            let threshold = post_load_threshold_bytes(policy.tier);
                            let emergency = tier_emergency_bytes(policy.tier);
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
                                let calm_under_cap =
                                    is_tier3 && trimmable_before_priv_ws <= POST_LOAD_CALM_CAP_BYTES;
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
                        PurgeMode::TrayRestore | PurgeMode::PostLoad | PurgeMode::Startup
                    ) {
                        let (ok_p, ok_e, _, _) = win_os::apply_process_controls(
                            cp.pid,
                            Some(policy.mem_priority),
                            Some(policy.eco_qos),
                            false,
                        );
                        if ok_p || ok_e {
                            prioritized += 1;
                            if let Ok(mut guard) = self.state.lock() {
                                if let Some(h) = guard.history.get_mut(&cp.pid) {
                                    if ok_p {
                                        h.applied_mem_priority = Some(policy.mem_priority);
                                    }
                                    if ok_e {
                                        h.applied_eco_qos = Some(policy.eco_qos);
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
                    continue;
                }

                let is_hot_proc = matches!(
                    policy.tier,
                    TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                );
                let purge_trim_action =
                    if is_active_audio_util && !matches!(mode, PurgeMode::TrayMinimize) {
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
                    } else if !live_ctx.minimized
                        && is_hot_proc
                        && matches!(
                            mode,
                            PurgeMode::PostLoad | PurgeMode::TrayRestore | PurgeMode::Startup
                        )
                    {
                        let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
                        let (shared_keep_pct, min_total_ws_pct) = match mode {
                            PurgeMode::Startup => (LRU_SHARED_KEEP_STARTUP_PCT, 0),
                            PurgeMode::PostLoad | PurgeMode::TrayRestore => {
                                if !live_ctx.audible_pids.is_empty() {
                                    (LRU_SHARED_KEEP_AUDIBLE_PCT, LRU_MIN_TOTAL_WS_AUDIBLE_PCT)
                                } else {
                                    (LRU_SHARED_KEEP_CALM_PCT, LRU_MIN_TOTAL_WS_CALM_PCT)
                                }
                            }
                            _ => (LRU_SHARED_KEEP_STARTUP_PCT, 0),
                        };
                        match lru_pulse_target_priv_bytes(policy.tier, is_audible_proc, false)
                            .and_then(|target_priv| {
                                compute_lru_pulse_target_total_ws_ex(
                                    m_before.working_set_bytes,
                                    m_before.private_ws_bytes,
                                    target_priv,
                                    shared_keep_pct,
                                    min_total_ws_pct,
                                )
                            }) {
                            Some(target_total) => TrimAction::PulseLru(target_total),
                            None => TrimAction::None,
                        }
                    } else {
                        TrimAction::FullEmpty
                    };

                if mode == PurgeMode::Startup
                    && is_hot_proc
                    && matches!(purge_trim_action, TrimAction::FullEmpty)
                {
                    if startup_hot_trimmed > 0 {
                        std::thread::sleep(Duration::from_millis(STARTUP_HOT_TRIM_SLEEP_MS));
                    }
                    startup_hot_trimmed += 1;
                }

                let (ok_prio, ok_eco, ok_trim, post_trim_metrics) =
                    win_os::apply_process_controls_with_trim(
                        cp.pid,
                        Some(policy.mem_priority),
                        Some(policy.eco_qos),
                        purge_trim_action,
                    );
                if ok_prio || ok_eco {
                    prioritized += 1;
                }
                if ok_trim {
                    trimmed += 1;
                }

                let m_after = post_trim_metrics
                    .or_else(|| read_process_memory(cp.pid))
                    .unwrap_or(m_before);
                after_priv_ws = after_priv_ws.saturating_add(m_after.private_ws_bytes);
                if !matches!(cp.role, ProcessRole::Gmp | ProcessRole::Socket) {
                    after_trimmable_priv_ws =
                        after_trimmable_priv_ws.saturating_add(m_after.private_ws_bytes);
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
                    ));
                }
            }

            if !catchup_records.is_empty() {
                if let Ok(mut guard) = self.state.lock() {
                    for (pid, role, m_before, m_after, policy, ok_prio, ok_eco) in catchup_records {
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
                        hist.pending_thrash_check = is_hot
                            && !matches!(
                                mode,
                                PurgeMode::PostLoad | PurgeMode::Startup | PurgeMode::TrayMinimize
                            );
                        if is_hot
                            && !matches!(mode, PurgeMode::TrayMinimize | PurgeMode::Startup)
                            && !live_ctx.minimized
                        {
                            hist.hot_floor_pending = true;
                        }
                        if !live_ctx.minimized && live_ctx.audible_pids.contains(&pid) {
                            hist.last_audible_trim_at = Some(now);
                        }
                        let used_pulse_lru = !live_ctx.minimized
                            && is_hot
                            && matches!(
                                mode,
                                PurgeMode::PostLoad | PurgeMode::TrayRestore | PurgeMode::Startup
                            );
                        let has_audible_purge = !live_ctx.audible_pids.is_empty();
                        if used_pulse_lru {
                            if !has_audible_purge && policy.tier != TrimTier::Tier3Parent {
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
                    }
                }
            }

            if let Ok(mut guard) = self.state.lock() {
                guard.last_total_priv_ws = after_trimmable_priv_ws;
                guard.last_snapshot = None;
                if matches!(mode, PurgeMode::TrayRestore) && trimmed > 0 {
                    guard.last_cap_trim_at = Some(now);
                }
                if !live_ctx.minimized && trimmed > 0 {
                    guard.last_hot_trim_at = Some(now);
                }
            }

            win_os::keep_current_process_lean();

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

#[cfg(target_os = "windows")]
mod win_os {
    use super::{TrimAction, MEMORY_PRIORITY_VERY_LOW, SELF_TRIM_THRESHOLD_BYTES};
    use crate::metrics::read_process_memory_by_handle;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_SET_INFORMATION: u32 = 0x0200;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    // QUOTA_LIMITS_HARDWS_* (winnt.h)
    const QUOTA_LIMITS_HARDWS_MIN_DISABLE: u32 = 0x0000_0002;
    const QUOTA_LIMITS_HARDWS_MAX_ENABLE: u32 = 0x0000_0004;
    const QUOTA_LIMITS_HARDWS_MAX_DISABLE: u32 = 0x0000_0008;

    // PROCESS_INFORMATION_CLASS
    const PROCESS_MEMORY_PRIORITY: i32 = 0;
    const PROCESS_POWER_THROTTLING: i32 = 4;

    const PROCESS_POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
    const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;

    static SELF_LOW_PRIO_APPLIED: AtomicBool = AtomicBool::new(false);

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
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetCurrentProcess() -> *mut c_void;
        fn GetTickCount() -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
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
        let state = ProcessPowerThrottlingState {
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
            (&state as *const ProcessPowerThrottlingState) as *const c_void,
            std::mem::size_of::<ProcessPowerThrottlingState>() as u32,
        ) != 0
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
        }
        ok
    }

    unsafe fn ensure_self_low_priority(cur: *mut c_void) {
        if !SELF_LOW_PRIO_APPLIED.swap(true, Ordering::Relaxed) {
            let _ = set_mem_priority(cur, MEMORY_PRIORITY_VERY_LOW);
        }
    }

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
        apply_process_controls_with_trim(
            pid,
            mem_priority,
            eco_qos,
            if do_trim {
                TrimAction::FullEmpty
            } else {
                TrimAction::None
            },
        )
    }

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
        let mut access = PROCESS_QUERY_LIMITED_INFORMATION;
        if mem_priority.is_some() || eco_qos.is_some() {
            access |= PROCESS_SET_INFORMATION;
        }
        if trim_action.is_active() {
            access |= PROCESS_SET_QUOTA;
        }

        unsafe {
            let h = OpenProcess(access, 0, pid);
            if h.is_null() {
                return (false, false, false, None);
            }
            let ok_prio = mem_priority.map_or(false, |p| set_mem_priority(h, p));
            let ok_eco = eco_qos.map_or(false, |e| set_eco_qos(h, e));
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
            (ok_prio, ok_eco, ok_trim, post_trim)
        }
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
        assert_eq!(POST_LOAD_AUDIBLE_TAB_THRESHOLD_BYTES, 46 * MB);
        assert_eq!(POST_LOAD_MAX_FAULTS_PER_SEC, 900.0);
        assert_eq!(NAV_TRANSITION_GRACE_SECS, 2);
        assert_eq!(NAV_MAX_LOADING_GRACE_SECS, 5);
        assert_eq!(NAV_GRACE_BYPASS_BYTES, 260 * MB);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier3ActiveTab), 28 * MB);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier3Parent), 58 * MB);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier2Gpu), 14 * MB);
        assert_eq!(CAP_BG_THRESHOLD_BYTES, 512 * 1024);
        assert_eq!(CAP_GPU_THRESHOLD_BYTES, 14 * MB);
        assert_eq!(CAP_GPU_MILD_COOLDOWN_MS, 8_000);
        assert_eq!(CAP_GPU_SPIKE_COOLDOWN_MS, 3_000);
        assert_eq!(CAP_GPU_HARD_SPIKE_COOLDOWN_MS, 2_000);
        assert_eq!(CAP_MILD_GPU_MAX_FAULTS_PER_SEC, 350.0);
        assert_eq!(CAP_SPIKE_GPU_MAX_FAULTS_PER_SEC, 550.0);
        assert_eq!(CAP_HARD_SPIKE_GPU_MAX_FAULTS_PER_SEC, 800.0);
        assert_eq!(CAP_PARENT_THRESHOLD_BYTES, 46 * MB);
        assert_eq!(CAP_TAB_THRESHOLD_BYTES, 36 * MB);
        assert_eq!(CAP_TIER3_MILD_COOLDOWN_MS, 12_000);
        assert_eq!(CAP_TIER3_SPIKE_COOLDOWN_MS, 5_000);
        assert_eq!(CAP_TIER3_HARD_SPIKE_COOLDOWN_MS, 3_000);
        assert_eq!(CAP_HARD_SPIKE_TIER3_MAX_FAULTS_PER_SEC, 1000.0);
        assert_eq!(SOFT_GC_COOLDOWN_SECS, 45);
        assert_eq!(SOFT_GC_SETTLE_MS, 1500);
        assert_eq!(TOTAL_BROWSER_CAP_BYTES, 98 * MB);
        assert_eq!(TOTAL_BROWSER_AUDIBLE_CAP_BYTES, 108 * MB);
        assert_eq!(TOTAL_BROWSER_SPIKE_CAP_BYTES, 135 * MB);
        assert_eq!(TOTAL_BROWSER_HARD_SPIKE_BYTES, 160 * MB);
        assert_eq!(TOTAL_BROWSER_MINIMIZED_CAP_BYTES, 28 * MB);
        assert_eq!(TOTAL_BROWSER_FAST_POLL_BYTES, 135 * MB);
        assert_eq!(ACTIVE_INPUT_EMERGENCY_CAP_BYTES, 1024 * MB);
        assert_eq!(CAP_STOP_TARGET_BYTES, 82 * MB);
        assert_eq!(CAP_AUDIBLE_STOP_TARGET_BYTES, 90 * MB);
        assert_eq!(CAP_MINIMIZED_STOP_TARGET_BYTES, 20 * MB);
        assert_eq!(CAP_AUDIBLE_TAB_THRESHOLD_BYTES, 44 * MB);
        assert_eq!(HOT_TRIM_MAX_CPU_PCT, 1.5);
        assert_eq!(HOT_TRIM_PARENT_MAX_CPU_PCT, 1.5);
        assert_eq!(HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT, 2.5);
        assert_eq!(LRU_CALM_TAB_TARGET_BYTES, 32 * MB);
        assert_eq!(LRU_CALM_AUDIBLE_TAB_TARGET_BYTES, 40 * MB);
        assert_eq!(LRU_CALM_PARENT_TARGET_BYTES, 40 * MB);
        assert_eq!(LRU_PULSE_DEADZONE_BYTES, 3 * MB);
        assert_eq!(NON_AUDIBLE_HEAVY_MAX_CPU_PCT, 2.0);
        assert_eq!(HOT_TRIM_STAGGER_MS, 2_000);
        assert_eq!(HOT_TRIM_EMERGENCY_STAGGER_MS, 1_000);
        assert_eq!(CAP_AUDIBLE_MILD_COOLDOWN_MS, 20_000);
        assert_eq!(CAP_AUDIBLE_SPIKE_COOLDOWN_MS, 12_000);
        assert_eq!(CAP_AUDIBLE_HARD_COOLDOWN_MS, 6_000);
        assert_eq!(ACTIVE_AUDIO_UTILITY_PROTECT_BYTES, 10 * MB);
        assert_eq!(ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES, 6 * MB);
        assert_eq!(ACTIVE_AUDIO_UTILITY_LRU_COOLDOWN_SECS, 45);
        assert_eq!(STARTUP_BURST_SECS, 16);
        assert_eq!(STARTUP_FAST_WATCH_SECS, 22);
        assert_eq!(DEAD_IDLE_MAX_CPU_PCT, 0.50);
        assert_eq!(DEAD_IDLE_COOLDOWN_MS, 45_000);
        assert_eq!(DEAD_IDLE_MIN_EXCESS_BYTES, 14 * MB);
        assert_eq!(GMP_LRU_TRIGGER_BYTES, 28 * MB);
        assert_eq!(GMP_LRU_TARGET_PRIV_BYTES, 18 * MB);
        assert_eq!(GMP_LRU_COOLDOWN_SECS, 60);
        assert_eq!(GMP_LRU_MAX_CPU_PCT, 1.2);
        assert_eq!(GMP_LRU_MAX_FAULTS_PER_SEC, 120.0);
        assert_eq!(GMP_LRU_MAX_DELTA_BYTES, 4 * MB);
        assert_eq!(GMP_LRU_MIN_SAMPLES, 2);
        assert_eq!(GMP_STARTUP_GRACE_SECS, 6);
        assert_eq!(HOT_FLOOR_MAX_PARENT_BYTES, 44 * MB);
        assert_eq!(HOT_FLOOR_MAX_GPU_BYTES, 14 * MB);
        assert_eq!(HOT_FLOOR_MAX_TAB_BYTES, 36 * MB);
        assert_eq!(HOT_FLOOR_MAX_AUDIBLE_TAB_BYTES, 42 * MB);
        assert_eq!(COLD_DRIFT_PARENT_BYTES, 4 * MB);
        assert_eq!(COLD_DRIFT_GPU_BYTES, 3 * MB);
        assert_eq!(COLD_DRIFT_TAB_BYTES, 4 * MB);
        assert_eq!(COLD_DRIFT_AUDIBLE_TAB_BYTES, 4 * MB);
        assert_eq!(MINIMIZED_TRIM_MAX_CPU_PCT, 1.5);
        assert_eq!(MINIMIZED_AUDIBLE_MAX_CPU_PCT, 0.8);
        assert_eq!(HARD_OOM_TRIM_MAX_CPU_PCT, 2.0);
        assert_eq!(HARD_OOM_BYPASS_BYTES, 1024 * MB);
        assert_eq!(CAP_MAX_GROWTH_DELTA_TIER3_BYTES, 8 * MB);
        assert_eq!(CAP_MAX_GROWTH_DELTA_GPU_BYTES, 8 * MB);
        assert_eq!(CAP_MAX_GROWTH_DELTA_HARD_SPIKE_BYTES, 8 * MB);
        assert_eq!(TOPOLOGY_CACHE_TICK_CALM_TTL_MS, 25_000);
        assert_eq!(TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS, 4_000);
        assert_eq!(SNAPSHOT_CACHE_TTL_MS, 1_000);
        assert_eq!(SELF_TRIM_INTERVAL_SECS, 120);
        assert_eq!(SELF_TRIM_THRESHOLD_BYTES, 8 * MB);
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

        // Minimized GPU -> LOW (2) + EcoQoS ON
        let minimized_ctx = BrowserContext {
            minimized: true,
            focused: false,
            ..focused_ctx.clone()
        };
        let gpu_min = resolve_policy(150, ProcessRole::Gpu, &minimized_ctx);
        assert_eq!(gpu_min.mem_priority, MEMORY_PRIORITY_LOW);
        assert!(gpu_min.eco_qos);

        // RDD / Audio Utility while audible & not minimized -> BELOW_NORMAL + EcoQoS OFF
        let rdd_aud = resolve_policy_with_sub_role(401, ProcessRole::Utility, Some("rdd"), &unfocused_ctx);
        assert_eq!(rdd_aud.mem_priority, MEMORY_PRIORITY_BELOW_NORMAL);
        assert!(!rdd_aud.eco_qos);
        let util_aud = resolve_policy_with_sub_role(402, ProcessRole::Utility, Some("utility"), &unfocused_ctx);
        assert_eq!(util_aud.mem_priority, MEMORY_PRIORITY_BELOW_NORMAL);
        assert!(!util_aud.eco_qos);
        // When minimized -> RDD back to VERY_LOW + EcoQoS ON
        let rdd_min = resolve_policy_with_sub_role(401, ProcessRole::Utility, Some("rdd"), &minimized_ctx);
        assert_eq!(rdd_min.mem_priority, MEMORY_PRIORITY_VERY_LOW);
        assert!(rdd_min.eco_qos);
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
        // Below 88 MB non-audible trimmable cap -> never cap-trims!
        assert!(!should_trim_for_total_cap(
            88 * MB,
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
        // Below 108 MB audible trimmable cap -> never cap-trims!
        assert!(!should_trim_for_total_cap(
            108 * MB,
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
            180 * MB,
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
            180 * MB,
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
            180 * MB,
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
        // Above trimmable cap: GPU > 12 MB, Parent > 20 MB, Tab > 32 MB
        assert!(!should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier2Gpu,
            12 * MB,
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
            44 * MB,
            None,
            true,
            0.0,
            0,
            false,
            false,
            None,
        ));
        // Tier1Background fast cooldowns: 250ms hard-spike (>160 MB), 500ms spike (>128 MB) or restore, 3000ms mild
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
        assert!(!should_trim_for_total_cap(
            155 * MB,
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
            155 * MB,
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
            155 * MB,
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
            155 * MB,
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
            115 * MB,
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
            115 * MB,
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
        // Mild zone (105..=135 MB, outside restore_watch): GPU > 14 MB respects 8s mild cooldown, <= 350 PF/s & 45s thrash cap!
        assert!(!should_trim_for_total_cap(
            115 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(7_999),
            false,
            50.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            115 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(8_000),
            false,
            50.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            115 * MB,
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
        // Tier3 mild zone: blocked when hot (> 650 faults/s) & respects 12s mild cooldown / 45s thrash cap!
        assert!(!should_trim_for_total_cap(
            125 * MB,
            TrimTier::Tier3ActiveTab,
            45 * MB,
            Some(70_000),
            false,
            700.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            125 * MB,
            TrimTier::Tier3ActiveTab,
            45 * MB,
            Some(11_999),
            false,
            50.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            125 * MB,
            TrimTier::Tier3ActiveTab,
            45 * MB,
            Some(45_000),
            false,
            50.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            115 * MB,
            TrimTier::Tier3ActiveTab,
            45 * MB,
            Some(44_999),
            false,
            50.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            115 * MB,
            TrimTier::Tier3ActiveTab,
            45 * MB,
            Some(45_000),
            false,
            50.0,
            180,
            false,
            false,
            None,
        ));

        // Active-input protection: guards Parent/Tab/GPU during input unless emergency > 180 MB
        assert!(is_protected_during_active_input(
            TrimTier::Tier3Parent,
            170 * MB,
            true,
            false
        ));
        assert!(is_protected_during_active_input(
            TrimTier::Tier2Gpu,
            180 * MB,
            true,
            false
        ));
        assert!(!is_protected_during_active_input(
            TrimTier::Tier1Background,
            170 * MB,
            true,
            false
        ));
        assert!(is_protected_during_active_input(
            TrimTier::Tier3ActiveTab,
            600 * MB,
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
            170 * MB,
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

        // Minimized does NOT immediately wake governor (750ms settle grace); Restored wakes & arms 1000ms watch
        let gov = MemoryGovernor::new();
        gov.state.lock().unwrap().started_at = Instant::now() - Duration::from_secs(30);
        assert!(!gov.update_context(BrowserContext {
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
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1000));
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

        // Non-audible stop target (64 MB) vs audible stop target (78 MB):
        // if Tier1Background trims bring projected_total <= stop_target, SKIP hot trim that tick!
        let bg_only = vec![
            (401, TrimTier::Tier1Background, 40 * MB),
            (402, TrimTier::Tier1Background, 20 * MB),
            (301, TrimTier::Tier2Gpu, 40 * MB),
        ];
        // 102 MB - 65% of 60 MB (39 MB) = 63 MB <= 64 MB -> spares GPU 301!
        let bg_victims = select_cap_guard_victims(&bg_only, 102 * MB, false, false);
        assert!(bg_victims.contains(&401));
        assert!(bg_victims.contains(&402));
        assert!(!bg_victims.contains(&301));

        // Audible mode uses 78 MB stop target: 116 MB - 39 MB = 77 MB <= 78 MB -> spares GPU 301!
        let audible_bg_victims = select_cap_guard_victims(&bg_only, 116 * MB, false, true);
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
        // Hard-spike (160..=200 MB) for Tier 3: protects active loads (> 1000 PF/s),
        // enforces 3s base / 25s max thrash floor; heavy bloat (200..=1024 MB) uses 5s/20s; > 1024 MB uses 8s bypass!
        assert!(!should_trim_for_total_cap(
            190 * MB,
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
            190 * MB,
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
            210 * MB,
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
            190 * MB,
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
            190 * MB,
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
            190 * MB,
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

        // Spike (135..=160 MB) for Tier 3: blocks faults > 750/s and enforces 5s..40s thrash floor!
        assert!(!should_trim_for_total_cap(
            150 * MB,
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
            150 * MB,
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
            150 * MB,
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
            150 * MB,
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
            150 * MB,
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

        // Restore watch (105..=160 MB) for Tier 3: blocks faults > 750/s and enforces 3_000 ms base (respects thrash!)
        assert!(!should_trim_for_total_cap(
            145 * MB,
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
            145 * MB,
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
            145 * MB,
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

        // Tier 2 GPU: 2s hard-spike (160..=200 MB, faults <= 800/s, respects 20s thrash cap), 3s spike/restore (faults <= 550/s, respects 35s thrash cap)
        assert!(!should_trim_for_total_cap(
            190 * MB,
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
            190 * MB,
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
            190 * MB,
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
            150 * MB,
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
            150 * MB,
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
            160 * MB,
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
        // Minimize transition sets last_minimize_at and returns wake_now = false
        let wake = gov.update_context(BrowserContext {
            focused: false,
            minimized: true,
            ..Default::default()
        });
        assert!(!wake, "minimize must NOT immediately wake governor");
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

        // Hard-spike (160..=200 MB) respects 3s base & 25s capped thrash backoff for Tier 3; > 1024 MB bypasses at 8s
        assert!(!should_trim_for_total_cap(
            190 * MB,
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
            190 * MB,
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
            190 * MB,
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
            190 * MB,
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
        };
        let full_snap = EngineMemorySnapshot {
            ok: true,
            engine: ENGINE_NAME,
            process_count: 1,
            private_ws_bytes: 32 * MB,
            working_set_bytes: 48 * MB,
            commit_bytes: 60 * MB,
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
        gov.state.lock().unwrap().last_classified = vec![crate::classifier::ClassifiedProcess {
            pid: 5678,
            ppid: 100,
            role: ProcessRole::Tab,
            sub_role: None,
        }];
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

        // Foreground hot trims: GPU, ActiveTab & Parent <= 1.5% CPU
        for tier in [TrimTier::Tier2Gpu, TrimTier::Tier3ActiveTab, TrimTier::Tier3Parent] {
            assert!(is_process_calm_for_hot_trim(tier, 1.5, 0, 2, 120 * MB, false, false));
            assert!(!is_process_calm_for_hot_trim(tier, 1.6, 0, 2, 120 * MB, false, false));
            assert!(!is_process_calm_for_hot_trim(tier, 2.5, 0, 5, 160 * MB, false, false));
        }
        // Audible ActiveTab allows calm audio CPU <= 2.5%, sample_count >= 2, mild delta <= 8 MB
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            2.5,
            0,
            1,
            120 * MB,
            false,
            true
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            2.5,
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

        // Hard spike (185..=1024 MB) requires samples >= 2, CPU <= 2.0%, delta <= 8 MB; > 1024 MB bypasses unconditionally
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            2.0,
            8 * MB as i64,
            2,
            195 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            2.1,
            0,
            5,
            195 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            1.4,
            80 * MB as i64,
            5,
            260 * MB,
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

        // Spike zone (148..=185 MB): allows steady growth <= 8 MB, blocks active bursts > 8 MB until settled
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            1.2,
            (8 * MB) as i64,
            2,
            155 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            1.2,
            (9 * MB) as i64,
            2,
            155 * MB,
            false,
            false
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier2Gpu,
            1.2,
            (8 * MB) as i64,
            2,
            155 * MB,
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
        // Below 14 MB cap threshold -> never cap-trimmed
        assert!(!should_trim_for_total_cap(
            180 * MB,
            TrimTier::Tier2Gpu,
            14 * MB,
            None,
            false,
            10.0,
            0,
            false,
            false,
            None,
        ));
        // Above 14 MB in spike zone (135..=160 MB) -> respects 3s base cooldown
        assert!(!should_trim_for_total_cap(
            150 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(2_999),
            false,
            10.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            150 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(3_000),
            false,
            10.0,
            0,
            false,
            false,
            None,
        ));
        // Thrash Backoff capped at 35s in spike, 45s in mild, 20s in hard-spike (160..=200 MB)
        assert!(!should_trim_for_total_cap(
            150 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(34_999),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            150 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(35_000),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            115 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(44_999),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            115 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(45_000),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(19_999),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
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
        assert_eq!(CAP_AUDIBLE_TAB_THRESHOLD_BYTES, 44 * MB);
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

        // Total browser cap stays calm up to 98 MB regular / 108 MB audible
        assert!(!should_trim_for_total_cap(
            98 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            None,
            false,
            10.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            108 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            None,
            false,
            10.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            109 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            None,
            false,
            10.0,
            0,
            false,
            true,
            None,
        ));

        // Low-CPU recommended_tick_interval: nav or >160 MB -> 500ms, >135 MB -> 1000ms, <=135 MB -> 2500ms
        let gov = MemoryGovernor::new();
        gov.state.lock().unwrap().started_at = Instant::now() - Duration::from_secs(30);
        gov.state.lock().unwrap().last_total_priv_ws = 115 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        gov.state.lock().unwrap().last_total_priv_ws = 135 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        gov.state.lock().unwrap().last_total_priv_ws = 150 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1000));
        gov.state.lock().unwrap().last_total_priv_ws = 170 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));
        gov.state.lock().unwrap().last_total_priv_ws = 80 * MB;
        gov.state.lock().unwrap().context.navigating = true;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));
    }

    #[test]
    fn test_v116_zero_dead_zone_invariant() {
        // Parent (46 MB) + ActiveTab (36 MB) + GPU (14 MB) = 96 MB < 98 MB TOTAL_BROWSER_CAP_BYTES -> ZERO dead zone!
        let sum_floors =
            CAP_PARENT_THRESHOLD_BYTES + CAP_TAB_THRESHOLD_BYTES + CAP_GPU_THRESHOLD_BYTES;
        assert_eq!(sum_floors, 96 * MB);
        assert!(
            sum_floors < TOTAL_BROWSER_CAP_BYTES,
            "Sum of per-process cap floors ({} MB) must be strictly below TOTAL_BROWSER_CAP_BYTES ({} MB)",
            sum_floors / MB,
            TOTAL_BROWSER_CAP_BYTES / MB
        );
        // Any 3-process combo totaling > 104 MB cap has at least one process above its floor!
        for (parent, tab, gpu) in [
            (38 * MB, 52 * MB, 24 * MB),
            (32 * MB, 56 * MB, 26 * MB),
            (30 * MB, 66 * MB, 18 * MB),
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
        // 1) Mild & Spike zones (<= 160 MB): hot_floor + cold_drift prevents sawtooth on active working set
        let tab_floor = Some(36 * MB);
        let mild_tab_thresh = effective_hot_threshold(
            TrimTier::Tier3ActiveTab,
            false,
            tab_floor,
            120 * MB,
            false,
        );
        // 36 MB + 4 MB cold drift = 40 MB
        assert_eq!(mild_tab_thresh, 40 * MB);
        assert!(!should_trim_for_total_cap(
            120 * MB,
            TrimTier::Tier3ActiveTab,
            40 * MB,
            Some(90_000),
            false,
            20.0,
            0,
            false,
            false,
            tab_floor,
        ));
        assert!(should_trim_for_total_cap(
            120 * MB,
            TrimTier::Tier3ActiveTab,
            41 * MB,
            Some(90_000),
            false,
            20.0,
            0,
            false,
            false,
            tab_floor,
        ));

        // 2) Clamped by hot_floor_max_bytes + cold_drift_margin_bytes up to 160 MB
        assert_eq!(
            effective_hot_threshold(
                TrimTier::Tier3ActiveTab,
                false,
                Some(500 * MB),
                155 * MB,
                false,
            ),
            HOT_FLOOR_MAX_TAB_BYTES + COLD_DRIFT_TAB_BYTES
        );
        assert_eq!(
            effective_hot_threshold(
                TrimTier::Tier3ActiveTab,
                true,
                Some(500 * MB),
                155 * MB,
                false,
            ),
            HOT_FLOOR_MAX_AUDIBLE_TAB_BYTES + COLD_DRIFT_AUDIBLE_TAB_BYTES
        );

        // 3) Hard spike (> 160 MB): ignores hot_floor_ws and returns base floor so heavy tabs NEVER bloat!
        assert_eq!(
            effective_hot_threshold(
                TrimTier::Tier3ActiveTab,
                false,
                Some(HOT_FLOOR_MAX_TAB_BYTES),
                170 * MB,
                false,
            ),
            CAP_TAB_THRESHOLD_BYTES
        );
        assert!(should_trim_for_total_cap(
            170 * MB,
            TrimTier::Tier3ActiveTab,
            45 * MB,
            Some(20_000),
            false,
            50.0,
            0,
            false,
            false,
            Some(36 * MB),
        ));

        // 4) Minimized uses minimized floor regardless of hot_floor_ws
        assert_eq!(
            effective_hot_threshold(TrimTier::Tier3Parent, false, Some(50 * MB), 40 * MB, true),
            16 * MB
        );

        // 5) Idle decay: -4 MB/min when cpu_pct < 0.8 && faults_per_sec < 120.0, clamped at cap_threshold_bytes (46 MB)
        assert_eq!(
            decay_hot_floor_bytes(54 * MB, TrimTier::Tier3Parent, 59, 0.2, 20.0),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(54 * MB, TrimTier::Tier3Parent, 60, 0.8, 20.0),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(54 * MB, TrimTier::Tier3Parent, 60, 0.2, 120.0),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(CAP_PARENT_THRESHOLD_BYTES, TrimTier::Tier3Parent, 60, 0.2, 20.0),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(54 * MB, TrimTier::Tier3Parent, 60, 0.2, 20.0),
            Some(50 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes(52 * MB, TrimTier::Tier3Parent, 120, 0.2, 20.0),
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
        // 1) Spares small audible tab <= 44 MB even at high total RAM
        assert!(!should_trim_audible_tab_fg(
            500 * MB,
            44 * MB,
            None,
            None,
            10.0,
            1.0,
            0
        ));

        // 2) Mild zone (<= 135 MB): respects hot_floor + 4 MB drift (max 46 MB),
        //    20s mild cooldown, and thrash_cooldown_secs.min(45) * 1000
        assert!(!should_trim_audible_tab_fg(
            125 * MB,
            46 * MB,
            Some(42 * MB), // effective_hot_threshold = 46 MB
            Some(20_000),
            200.0,
            2.5,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            125 * MB,
            52 * MB,
            Some(42 * MB),
            Some(19_999), // < 20s mild cooldown
            200.0,
            2.5,
            0
        ));
        assert!(should_trim_audible_tab_fg(
            125 * MB,
            52 * MB,
            Some(42 * MB),
            Some(20_000),
            200.0,
            2.5,
            0
        ));
        // Mild zone respects thrash_cooldown_secs up to 45s
        assert!(!should_trim_audible_tab_fg(
            125 * MB,
            52 * MB,
            Some(42 * MB),
            Some(44_999),
            200.0,
            2.5,
            120
        ));
        assert!(should_trim_audible_tab_fg(
            125 * MB,
            52 * MB,
            Some(42 * MB),
            Some(45_000),
            200.0,
            2.5,
            120
        ));
        assert!(!should_trim_audible_tab_fg(
            125 * MB,
            52 * MB,
            Some(42 * MB),
            Some(20_000),
            200.0,
            2.6, // exceeds 2.5% CPU gate
            0
        ));

        // 3) Spike zone (135..=160 MB): respects eff_thresh (46 MB), 12s cooldown (up to 30s with thrash), <= 2.5% CPU, <= 750 PF/s
        assert!(!should_trim_audible_tab_fg(
            150 * MB,
            46 * MB,
            Some(42 * MB),
            Some(12_000),
            500.0,
            2.5,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            150 * MB,
            52 * MB,
            Some(42 * MB),
            Some(11_999),
            500.0,
            2.5,
            0
        ));
        assert!(should_trim_audible_tab_fg(
            150 * MB,
            52 * MB,
            Some(42 * MB),
            Some(12_000),
            750.0,
            2.5,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            150 * MB,
            52 * MB,
            Some(42 * MB),
            Some(29_999),
            500.0,
            2.5,
            60
        ));
        assert!(should_trim_audible_tab_fg(
            150 * MB,
            52 * MB,
            Some(42 * MB),
            Some(30_000),
            500.0,
            2.5,
            60
        ));

        // 4) Hard-spike (160..=1024 MB): bypasses hot_floor (base 44 MB), 6s cooldown (up to 20s with thrash), <= 2.5% CPU, <= 1000 PF/s
        assert!(!should_trim_audible_tab_fg(
            210 * MB,
            60 * MB,
            Some(42 * MB),
            Some(5_999),
            600.0,
            2.5,
            0
        ));
        assert!(should_trim_audible_tab_fg(
            210 * MB,
            60 * MB,
            Some(42 * MB),
            Some(6_000),
            1000.0,
            2.5,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            210 * MB,
            60 * MB,
            Some(42 * MB),
            Some(19_999),
            600.0,
            2.5,
            60
        ));
        assert!(should_trim_audible_tab_fg(
            210 * MB,
            60 * MB,
            Some(42 * MB),
            Some(20_000),
            600.0,
            2.5,
            60
        ));
        assert!(!should_trim_audible_tab_fg(
            210 * MB,
            60 * MB,
            Some(42 * MB),
            Some(6_000),
            1001.0,
            2.5,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            210 * MB,
            60 * MB,
            Some(42 * MB),
            Some(6_000),
            600.0,
            2.6,
            0
        ));

        // 5) Hard OOM runaway breaker (> 1024 MB total): allows every >= 8s regardless of CPU/faults/floor/thrash
        assert!(!should_trim_audible_tab_fg(
            1050 * MB,
            120 * MB,
            Some(52 * MB),
            Some(7_999),
            15_000.0,
            35.0,
            120
        ));
        assert!(should_trim_audible_tab_fg(
            1050 * MB,
            120 * MB,
            Some(52 * MB),
            Some(8_000),
            15_000.0,
            35.0,
            120
        ));
    }

    #[test]
    fn test_v117_zero_sawtooth_regression_suite() {
        // 1) navigating == true protects ALL hot processes up to 260 MB NAV_GRACE_BYPASS_BYTES
        for tier in [
            TrimTier::Tier3Parent,
            TrimTier::Tier3ActiveTab,
            TrimTier::Tier2Gpu,
        ] {
            assert!(
                is_protected_during_nav_grace(tier, 200 * MB, true, false),
                "navigating must protect {tier:?} at 200 MB"
            );
            assert!(
                is_protected_during_nav_grace(tier, 260 * MB, true, false),
                "navigating must protect {tier:?} up to 260 MB"
            );
            assert!(
                !is_protected_during_nav_grace(tier, 261 * MB, true, false),
                "runaway > 260 MB bypasses nav protection for {tier:?}"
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

        // 3) Global hot-trim stagger (2.0s normal <= 135 MB / 1.0s spike > 135 MB / 0.5s hard surge > 200 MB)
        let now = Instant::now();
        assert!(!is_hot_trim_staggered(None, 120 * MB, false, now));
        assert!(is_hot_trim_staggered(
            Some(now - Duration::from_millis(1_999)),
            120 * MB,
            false,
            now
        ));
        assert!(!is_hot_trim_staggered(
            Some(now - Duration::from_millis(2_000)),
            120 * MB,
            false,
            now
        ));
        assert!(is_hot_trim_staggered(
            Some(now - Duration::from_millis(999)),
            150 * MB,
            false,
            now
        ));
        assert!(!is_hot_trim_staggered(
            Some(now - Duration::from_millis(1_000)),
            150 * MB,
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
        // Multi-role PulseLru surge interceptor (GPU + Tab + Parent): stops startup spikes & drift!
        assert!(!is_process_surging(125 * MB, TrimTier::Tier2Gpu, 36 * MB, Some(20 * MB), Some(5_000), false, false));
        assert!(is_process_surging(140 * MB, TrimTier::Tier2Gpu, 36 * MB, Some(20 * MB), Some(2_000), false, false));
        assert!(!is_process_surging(140 * MB, TrimTier::Tier2Gpu, 36 * MB, Some(20 * MB), Some(1_999), false, false));
        assert!(is_process_surging(120 * MB, TrimTier::Tier2Gpu, 50 * MB, Some(30 * MB), Some(1_000), false, false));
        assert!(!is_process_surging(120 * MB, TrimTier::Tier2Gpu, 50 * MB, Some(30 * MB), Some(999), false, false));
        assert!(is_process_surging(260 * MB, TrimTier::Tier2Gpu, 76 * MB, Some(74 * MB), Some(500), false, false));
        assert!(is_process_surging(160 * MB, TrimTier::Tier3ActiveTab, 68 * MB, Some(50 * MB), Some(2_000), false, false));
        assert!(!is_process_surging(160 * MB, TrimTier::Tier3ActiveTab, 68 * MB, Some(50 * MB), Some(2_000), true, false));
        assert!(is_process_surging(220 * MB, TrimTier::Tier3ActiveTab, 108 * MB, Some(70 * MB), Some(1_000), true, false));
        assert!(is_process_surging(160 * MB, TrimTier::Tier3Parent, 70 * MB, Some(50 * MB), Some(2_000), false, false));
        assert!(is_process_surging(260 * MB, TrimTier::Tier3Parent, 130 * MB, Some(125 * MB), Some(500), false, false));
        assert!(!is_process_surging(260 * MB, TrimTier::Protected, 150 * MB, None, Some(5_000), false, false));
        // Startup burst envelope (t < 16s): fast 150ms PulseLru catches GPU & holds Parent+Tab compact!
        assert!(is_process_surging_for_phase(100 * MB, TrimTier::Tier2Gpu, 22 * MB, None, None, false, false, true));
        assert!(is_process_surging_for_phase(85 * MB, TrimTier::Tier2Gpu, 32 * MB, Some(18 * MB), Some(200), false, false, true));
        assert!(!is_process_surging_for_phase(85 * MB, TrimTier::Tier2Gpu, 32 * MB, Some(18 * MB), Some(199), false, false, true));
        assert!(is_process_surging_for_phase(110 * MB, TrimTier::Tier3Parent, 64 * MB, Some(44 * MB), Some(250), false, false, true));
        assert!(!is_process_surging_for_phase(110 * MB, TrimTier::Tier3Parent, 46 * MB, Some(38 * MB), Some(400), false, false, true));
        assert!(is_process_surging_for_phase(110 * MB, TrimTier::Tier3ActiveTab, 48 * MB, Some(38 * MB), Some(450), false, false, true));
        assert_eq!(
            lru_pulse_target_priv_bytes_for_phase(TrimTier::Tier2Gpu, false, true, true),
            Some(LRU_STARTUP_GPU_TARGET_BYTES)
        );
        assert_eq!(
            lru_pulse_target_priv_bytes_for_phase(TrimTier::Tier3Parent, false, true, true),
            Some(LRU_STARTUP_PARENT_TARGET_BYTES)
        );
        // compute_lru_pulse_target_total_ws preserves 45% of shared DLLs and skips already-compact processes (deadzone = 3 MB)
        assert_eq!(
            compute_lru_pulse_target_total_ws(300 * MB, 200 * MB, 54 * MB),
            Some(45 * MB + 54 * MB)
        );
        assert_eq!(
            compute_lru_pulse_target_total_ws(120 * MB, 57 * MB, 54 * MB),
            None
        );
        // Minimized mode never staggers so tray minimize trims everything immediately
        assert!(!is_hot_trim_staggered(
            Some(now - Duration::from_millis(100)),
            150 * MB,
            true,
            now
        ));

        // 4) hot_floor_ws is preserved up to 160 MB and yields above 160 MB so active tabs never bloat!
        let floor = Some(35 * MB);
        let expected_tab = 35 * MB + COLD_DRIFT_TAB_BYTES; // 39 MB
        assert_eq!(
            effective_hot_threshold(TrimTier::Tier3ActiveTab, false, floor, 155 * MB, false),
            expected_tab
        );
        assert_eq!(
            effective_hot_threshold(TrimTier::Tier3ActiveTab, false, floor, 165 * MB, false),
            CAP_TAB_THRESHOLD_BYTES
        );

        // 5) recommended_tick_interval() is 150ms startup burst (< 16s) / 500ms startup watch (< 22s) / 2500ms calm / 1000ms >135 MB / 500ms >160 MB or nav
        let gov_tick = MemoryGovernor::new();
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(150));
        gov_tick.state.lock().unwrap().started_at = Instant::now() - Duration::from_secs(12);
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(150));
        gov_tick.state.lock().unwrap().started_at = Instant::now() - Duration::from_secs(18);
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(500));
        gov_tick.state.lock().unwrap().started_at = Instant::now() - Duration::from_secs(30);
        gov_tick.state.lock().unwrap().last_total_priv_ws = 115 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(2500));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 135 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(2500));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 150 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(1000));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 175 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(500));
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
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(1000));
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
        // Trims Parent > 20 MB, GPU > 12 MB, ActiveTab > 32 MB, Utility > 512 KB
        assert!(should_skip_startup_trim(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            20 * MB
        ));
        assert!(!should_skip_startup_trim(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            120 * MB
        ));
        assert!(should_skip_startup_trim(
            ProcessRole::Gpu,
            TrimTier::Tier2Gpu,
            12 * MB
        ));
        assert!(!should_skip_startup_trim(
            ProcessRole::Gpu,
            TrimTier::Tier2Gpu,
            64 * MB
        ));
        assert!(should_skip_startup_trim(
            ProcessRole::Tab,
            TrimTier::Tier3ActiveTab,
            32 * MB
        ));
        assert!(!should_skip_startup_trim(
            ProcessRole::Tab,
            TrimTier::Tier3ActiveTab,
            140 * MB
        ));
        assert!(!should_skip_startup_trim(
            ProcessRole::Utility,
            TrimTier::Tier1Background,
            8 * MB
        ));
    }

    #[test]
    fn test_audible_lru_pulse_preserves_75pct_shared_and_70pct_ws_floor() {
        // Shared = 100 MB, Private = 100 MB (Total = 200 MB), Target priv = 40 MB:
        // shared_keep (65%) = 65 MB -> 65 + 40 = 105 MB, clamped by 58% WS floor = 116 MB!
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                200 * MB,
                100 * MB,
                40 * MB,
                LRU_SHARED_KEEP_AUDIBLE_PCT,
                LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
            ),
            Some(116 * MB)
        );
        // When shared_keep (65%) + target_priv exceeds 58% WS floor:
        // Total = 200 MB, Priv = 60 MB -> Shared = 140 MB; 65% of 140 = 91 MB; 91 + 40 = 131 MB > 116 MB!
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                200 * MB,
                60 * MB,
                40 * MB,
                LRU_SHARED_KEEP_AUDIBLE_PCT,
                LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
            ),
            Some(131 * MB)
        );
        // Startup delegate keeps 45% shared with 0% WS floor (no regression!)
        assert_eq!(
            compute_lru_pulse_target_total_ws(200 * MB, 100 * MB, 42 * MB),
            Some(45 * MB + 42 * MB)
        );
        // Calm non-audible preserves 60% shared and 55% WS floor
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                200 * MB,
                100 * MB,
                40 * MB,
                LRU_SHARED_KEEP_CALM_PCT,
                LRU_MIN_TOTAL_WS_CALM_PCT,
            ),
            Some(110 * MB)
        );
        // Already compact (priv <= target + 3 MB deadzone) -> None
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                140 * MB,
                45 * MB,
                42 * MB,
                LRU_SHARED_KEEP_AUDIBLE_PCT,
                LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
            ),
            None
        );
        // Audible Parent respects audible floor cooldowns (15s mild / 8s spike / 5s hard) + 45s/30s/20s thrash cap,
        // while GPU is EXEMPT from audible cooldown floor (keeps 8s mild / 3s spike / 2s hard)!
        assert!(!should_trim_for_total_cap(
            125 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(14_999),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            125 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(15_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            150 * MB,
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
            150 * MB,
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
        assert!(!should_trim_for_total_cap(
            175 * MB,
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
            175 * MB,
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
        assert!(!should_trim_for_total_cap(
            175 * MB,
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
            175 * MB,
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
            // Not active when silent or minimized
            assert!(!is_active_audio_utility(
                ProcessRole::Utility,
                Some(sr),
                false,
                false
            ));
            assert!(!is_active_audio_utility(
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

        // PulseLru target for bloated active audio utility (> 10 MB) preserves 65% shared / 58% WS floor
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                30 * MB,
                16 * MB,
                ACTIVE_AUDIO_UTILITY_LRU_TARGET_BYTES,
                LRU_SHARED_KEEP_AUDIBLE_PCT,
                LRU_MIN_TOTAL_WS_AUDIBLE_PCT,
            ),
            Some((30 * MB * LRU_MIN_TOTAL_WS_AUDIBLE_PCT) / 100)
        );
        // Compact utility <= 9 MB (6 MB + 3 MB deadzone) yields None (never FullEmpty!)
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                24 * MB,
                9 * MB,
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
        // Blocked at or below trigger (28 MB default)
        assert!(!should_pulse_lru_gmp(
            28 * MB,
            None,
            None,
            0,
            0.2,
            10.0,
            0,
            2,
            false
        ));
        // Allowed when calm above 28 MB on first trim
        assert!(should_pulse_lru_gmp(
            30 * MB,
            None,
            None,
            0,
            1.2,
            119.0,
            (4 * MB) as i64,
            2,
            false
        ));
        // Respects hot_floor_ws + 4 MB when above 28 MB
        assert!(!should_pulse_lru_gmp(
            44 * MB,
            Some(40 * MB), // trigger = 44 MB
            Some(120),
            60,
            0.5,
            20.0,
            0,
            6,
            false
        ));
        assert!(should_pulse_lru_gmp(
            45 * MB,
            Some(40 * MB),
            Some(60),
            60,
            0.5,
            20.0,
            0,
            6,
            false
        ));
        // Respects 60s base cooldown and thrash_cooldown_secs backoff
        assert!(!should_pulse_lru_gmp(
            65 * MB,
            None,
            Some(59),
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
        // Guarded by CPU <= 1.2%, faults < 120/s, |delta| <= 4 MB
        assert!(!should_pulse_lru_gmp(
            65 * MB,
            None,
            Some(120),
            60,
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
            60,
            0.5,
            120.0,
            0,
            6,
            false
        ));
        assert!(!should_pulse_lru_gmp(
            65 * MB,
            None,
            Some(120),
            60,
            0.5,
            10.0,
            -((4 * MB + 1) as i64),
            6,
            false
        ));
        // GMP PulseLru keeps 80% shared DLLs and 40% WS floor (target priv = 18 MB)
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                100 * MB,
                65 * MB,
                GMP_LRU_TARGET_PRIV_BYTES,
                LRU_SHARED_KEEP_GMP_PCT,
                LRU_MIN_TOTAL_WS_GMP_PCT,
            ),
            Some(28 * MB + 18 * MB) // 80% of 35 MB = 28 MB; 28 + 18 = 46 MB > 40 MB floor
        );
        assert_eq!(
            compute_lru_pulse_target_total_ws_ex(
                100 * MB,
                90 * MB,
                GMP_LRU_TARGET_PRIV_BYTES,
                LRU_SHARED_KEEP_GMP_PCT,
                LRU_MIN_TOTAL_WS_GMP_PCT,
            ),
            Some(40 * MB) // 80% of 10 MB = 8 MB; 8 + 18 = 26 MB -> clamped to 40% floor (40 MB)
        );
    }

    #[test]
    fn test_recommended_tick_interval_calm_during_steady_audible() {
        let gov = MemoryGovernor::new();
        // During startup burst (< 16s) with audio playing and since_start >= 5s -> 250ms gentle burst!
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(6);
            g.context.audible_pids = vec![1234];
            g.last_total_priv_ws = 135 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(250));
        // Between 16s and STARTUP_FAST_WATCH_SECS (22s) -> 500ms watch
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(18);
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(40);
            g.context.audible_pids = vec![1234];
            g.last_total_priv_ws = 135 * MB;
        }
        // <= 135 MB steady audible -> 2500 ms
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));
        // 136..=220 MB steady audible -> calm 2000 ms (not 1000 ms / 500 ms!)
        gov.state.lock().unwrap().last_total_priv_ws = 155 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        gov.state.lock().unwrap().last_total_priv_ws = 220 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2000));
        // > 220 MB audible surge -> 500 ms
        gov.state.lock().unwrap().last_total_priv_ws = 221 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));
        // Post-cap vigilance -> 1000 ms even at 155 MB audible
        {
            let mut g = gov.state.lock().unwrap();
            g.last_total_priv_ws = 155 * MB;
            g.last_cap_trim_at = Some(Instant::now());
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1000));
        // Non-audible keeps 1000 ms (>135 MB) and 500 ms (>160 MB)
        {
            let mut g = gov.state.lock().unwrap();
            g.last_cap_trim_at = None;
            g.context.audible_pids.clear();
            g.last_total_priv_ws = 155 * MB;
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1000));
        gov.state.lock().unwrap().last_total_priv_ws = 170 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(500));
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
        // Mild zone (125 MB, audible): GPU keeps 8s cooldown (NOT stalled to 15s/20s audible floor!)
        assert!(!should_trim_for_total_cap(
            125 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(7_999),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            125 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(8_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        // Spike zone (150 MB, audible): GPU keeps 3s cooldown (while Parent enforces 8s audible floor)
        assert!(should_trim_for_total_cap(
            150 * MB,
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
        assert!(!should_trim_for_total_cap(
            150 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(7_999),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            150 * MB,
            TrimTier::Tier3Parent,
            60 * MB,
            Some(8_000),
            false,
            50.0,
            0,
            false,
            true,
            None,
        ));
        // Hard-spike (175 MB, audible): GPU keeps 2s cooldown (while Parent enforces 5s audible floor)
        assert!(should_trim_for_total_cap(
            175 * MB,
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
            175 * MB,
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
            175 * MB,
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
        // Decays -4 MB/min even when parked at/above the floor (cur_priv_ws veto removed!)
        assert_eq!(
            decay_hot_floor_bytes(54 * MB, TrimTier::Tier3Parent, 60, 0.3, 30.0),
            Some(50 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes(50 * MB, TrimTier::Tier3Parent, 60, 0.3, 30.0),
            Some(CAP_PARENT_THRESHOLD_BYTES)
        );
        // Stops decaying once at cap_threshold_bytes
        assert_eq!(
            decay_hot_floor_bytes(CAP_PARENT_THRESHOLD_BYTES, TrimTier::Tier3Parent, 120, 0.1, 10.0),
            None
        );
        // Blocked by elevated faults (>= 120/s) or CPU (>= 0.8%)
        assert_eq!(
            decay_hot_floor_bytes(54 * MB, TrimTier::Tier3Parent, 60, 0.3, 120.0),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(54 * MB, TrimTier::Tier3Parent, 60, 0.8, 10.0),
            None
        );
        // Calm audible tab (1.5% CPU -> scaled * 0.5 = 0.75% < 0.8%) still decays!
        assert_eq!(
            decay_hot_floor_bytes(42 * MB, TrimTier::Tier3ActiveTab, 60, 1.5 * 0.5, 40.0),
            Some(38 * MB)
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
            assert!(!g.startup_anchored);
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));

        // Browser spawns with parent_pid = 4000 -> re-anchors started_at to now & enters 150ms startup burst!
        gov.update_context(BrowserContext {
            parent_pid: Some(4000),
            ..Default::default()
        });
        {
            let g = gov.state.lock().unwrap();
            assert!(g.startup_anchored);
            assert!(g.started_at.elapsed() < Duration::from_secs(2));
        }
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(150));

        // Same parent_pid heartbeat later MUST NOT re-anchor started_at
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(30);
        }
        gov.update_context(BrowserContext {
            parent_pid: Some(4000),
            active_tab_pid: Some(4001),
            ..Default::default()
        });
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(2500));

        // Browser restarts with a NEW parent_pid = 5000 -> re-anchors started_at again!
        gov.update_context(BrowserContext {
            parent_pid: Some(5000),
            ..Default::default()
        });
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(150));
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
    fn test_startup_burst_covers_sec_10_to_15_spotify_hydration() {
        // Startup burst spans 0..16s (covering t=10..15s late SPA/Spotify hydration even while audible!)
        let gov = MemoryGovernor::new();
        {
            let mut g = gov.state.lock().unwrap();
            g.started_at = Instant::now() - Duration::from_secs(12);
            g.startup_anchored = true;
            g.context.audible_pids = vec![3000];
        }
        // At t=12s with audio playing -> still in startup burst at 250ms tick interval
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(250));
        // Startup surge detects Spotify audible tab hydration (> 50 MB mild / > 68 MB hard) at t=10..15s
        assert!(is_process_surging_for_phase(
            110 * MB,
            TrimTier::Tier3ActiveTab,
            56 * MB,
            None,
            None,
            true,
            false,
            true,
        ));
        assert!(is_process_surging_for_phase(
            90 * MB,
            TrimTier::Tier3ActiveTab,
            72 * MB,
            Some(50 * MB),
            Some(250),
            true,
            false,
            true,
        ));
        // Startup + audible PulseLru uses (65% shared, 55% min WS) and 40 MB audible tab target
        // Total = 160 MB, Priv = 80 MB -> Shared = 80 MB; 65% of 80 = 52 MB; 52 + 40 = 92 MB > 55% of 160 (88 MB)
        assert_eq!(
            plan_hot_pulse_lru(
                TrimTier::Tier3ActiveTab,
                true,
                true,
                true,
                true,
                160 * MB,
                80 * MB,
            ),
            Some(92 * MB)
        );
        // GMP is unblocked after GMP_STARTUP_GRACE_SECS (6s), well before 16s startup burst ends!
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
            false, // t=12s >= 6s -> in_gmp_startup_grace == false
        ));
    }
}
