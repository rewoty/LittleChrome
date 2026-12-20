//! Адаптивный нативный Rust-губернатор памяти процессов Gecko.
//!
//! Возможности:
//! - Точные константы `MEMORY_PRIORITY_*` (1..5) и `ProcessPowerThrottling` (EcoQoS)
//!   через Win32 `SetProcessInformation`.
//! - Контекст браузера (`parent_pid`, `active_tab_pid`, `audible_pids`, `dragging`, `focused`),
//!   получаемый из `littlechrome-bootstrap.js` через `POST /api/engine/context`.
//! - 3-секундный адаптивный цикл `tick()` с защитой 165 Гц перетаскивания вкладок,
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
pub const TIER3_PARENT_THRESHOLD_BYTES: u64 = 24 * MB;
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

pub const POST_LOAD_RECENT_TRIM_SECS: u64 = 10;
pub const POST_LOAD_TAB_THRESHOLD_BYTES: u64 = 28 * MB;
pub const POST_LOAD_PARENT_THRESHOLD_BYTES: u64 = 24 * MB;
pub const POST_LOAD_GPU_THRESHOLD_BYTES: u64 = 14 * MB;
pub const POST_LOAD_CALM_CAP_BYTES: u64 = 56 * MB;
pub const POST_LOAD_AUDIBLE_TAB_THRESHOLD_BYTES: u64 = 52 * MB;
pub const POST_LOAD_MAX_FAULTS_PER_SEC: f64 = 900.0;
pub const FOCUS_REGAIN_GRACE_SECS: u64 = 3;
pub const NAV_TRANSITION_GRACE_SECS: u64 = 2;
pub const NAV_MAX_LOADING_GRACE_SECS: u64 = 6;
pub const NAV_GRACE_BYPASS_BYTES: u64 = 160 * MB;

// Сбалансированные гейты CPU (v1.1.7 — без 4–7% CPU-пиков при прослушивании Spotify):
// позволяют плавно сжимать спокойные процессы (<= 3.0% CPU), но НИКОГДА не сталкиваются с активным GC или рендером!
pub const HOT_TRIM_MAX_CPU_PCT: f64 = 3.0;
pub const HOT_TRIM_PARENT_MAX_CPU_PCT: f64 = 3.0;
pub const HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT: f64 = 3.0;
pub const HOT_TRIM_STAGGER_MS: u64 = 6_000;
pub const HOT_TRIM_EMERGENCY_STAGGER_MS: u64 = 2_500;
pub const DEAD_IDLE_MAX_CPU_PCT: f64 = 0.20;
pub const DEAD_IDLE_MAX_FAULTS_PER_SEC: f64 = 60.0;
pub const DEAD_IDLE_MAX_DELTA_BYTES: u64 = 2 * MB;
pub const DEAD_IDLE_COOLDOWN_MS: u64 = 90_000;
pub const DEAD_IDLE_MIN_EXCESS_BYTES: u64 = 24 * MB;
pub const MINIMIZED_TRIM_MAX_CPU_PCT: f64 = 1.5;
pub const MINIMIZED_AUDIBLE_MAX_CPU_PCT: f64 = 0.8;
pub const HARD_OOM_TRIM_MAX_CPU_PCT: f64 = 4.0;
pub const HARD_OOM_BYPASS_BYTES: u64 = 550 * MB;
pub const CAP_MAX_GROWTH_DELTA_TIER3_BYTES: u64 = 14 * MB;
pub const CAP_MAX_GROWTH_DELTA_GPU_BYTES: u64 = 10 * MB;
pub const CAP_MAX_GROWTH_DELTA_HARD_SPIKE_BYTES: u64 = 24 * MB;
pub const CAP_AUDIBLE_MILD_COOLDOWN_MS: u64 = 45_000;
pub const CAP_AUDIBLE_SPIKE_COOLDOWN_MS: u64 = 35_000;
pub const CAP_AUDIBLE_HARD_COOLDOWN_MS: u64 = 25_000;

// Адаптивный пол рабочего набора (`hot_floor_ws`):
// 46 (Parent) + 20 (GPU) + 68 (Audible Tab) = 134 МБ (исключает 20-секундную пилу рефолтов Parent `40 -> 4 -> 40 МБ`!).
pub const HOT_FLOOR_MAX_PARENT_BYTES: u64 = 40 * MB;
pub const HOT_FLOOR_MAX_GPU_BYTES: u64 = 16 * MB;
pub const HOT_FLOOR_MAX_TAB_BYTES: u64 = 42 * MB;
pub const HOT_FLOOR_MAX_AUDIBLE_TAB_BYTES: u64 = 56 * MB;
pub const COLD_DRIFT_PARENT_BYTES: u64 = 6 * MB;
pub const COLD_DRIFT_GPU_BYTES: u64 = 4 * MB;
pub const COLD_DRIFT_TAB_BYTES: u64 = 8 * MB;
pub const COLD_DRIFT_AUDIBLE_TAB_BYTES: u64 = 12 * MB;
pub const HOT_FLOOR_DECAY_PER_MIN_BYTES: u64 = 4 * MB;

// Защита от инпут-лага на 165 Гц (как в v1.1.3): не вызываем K32EmptyWorkingSet на активных Parent/Tab/GPU
// в течение 750 мс после ввода мыши/клавиатуры (кроме спайка сжимаемой памяти > 160 МБ).
pub const ACTIVE_INPUT_GRACE_MS: u64 = 750;
pub const ACTIVE_INPUT_EMERGENCY_CAP_BYTES: u64 = 160 * MB;

// Сбалансированные потолки v1.1.7 по СЖИМАЕМОЙ памяти (`trimmable_priv_ws`, БЕЗ защищённого Widevine DRM `gmp`):
// обычные вкладки на 90–110 МБ остаются в полном покое (0% CPU, без пилы тримов!),
// а разнесение горячих тримов на 2.5с (`HOT_TRIM_STAGGER_MS`) полностью исключает 20% CPU-скачки!
pub const TOTAL_BROWSER_CAP_BYTES: u64 = 112 * MB;
pub const TOTAL_BROWSER_AUDIBLE_CAP_BYTES: u64 = 112 * MB;
pub const TOTAL_BROWSER_SPIKE_CAP_BYTES: u64 = 148 * MB;
pub const TOTAL_BROWSER_HARD_SPIKE_BYTES: u64 = 185 * MB;
pub const TOTAL_BROWSER_MINIMIZED_CAP_BYTES: u64 = 28 * MB;
pub const TOTAL_BROWSER_FAST_POLL_BYTES: u64 = 185 * MB;
pub const CAP_COOLDOWN_MS: u64 = 3_000;
pub const CAP_GPU_MILD_COOLDOWN_MS: u64 = 45_000;
pub const CAP_GPU_SPIKE_COOLDOWN_MS: u64 = 30_000;
pub const CAP_GPU_HARD_SPIKE_COOLDOWN_MS: u64 = 20_000;
pub const CAP_TIER3_MILD_COOLDOWN_MS: u64 = 45_000;
pub const CAP_TIER3_RESTORE_COOLDOWN_MS: u64 = 4_000;
pub const CAP_TIER3_SPIKE_COOLDOWN_MS: u64 = 30_000;
pub const CAP_TIER3_HARD_SPIKE_COOLDOWN_MS: u64 = 20_000;
pub const SOFT_GC_COOLDOWN_SECS: u64 = 45;
pub const SOFT_GC_SETTLE_MS: u64 = 1500;
pub const CAP_MILD_TIER3_MAX_FAULTS_PER_SEC: f64 = 650.0;
pub const CAP_MILD_GPU_MAX_FAULTS_PER_SEC: f64 = 350.0;
pub const CAP_RESTORE_TIER3_MAX_FAULTS_PER_SEC: f64 = 750.0;
pub const CAP_SPIKE_TIER3_MAX_FAULTS_PER_SEC: f64 = 650.0;
pub const CAP_HARD_SPIKE_TIER3_MAX_FAULTS_PER_SEC: f64 = 900.0;
pub const CAP_SPIKE_GPU_MAX_FAULTS_PER_SEC: f64 = 500.0;
pub const CAP_HARD_SPIKE_GPU_MAX_FAULTS_PER_SEC: f64 = 650.0;
pub const CAP_RESTORE_COOLDOWN_MS: u64 = 500;
pub const CAP_SPIKE_COOLDOWN_MS: u64 = 500;
pub const CAP_HARD_SPIKE_COOLDOWN_MS: u64 = 250;
pub const CAP_STOP_TARGET_BYTES: u64 = 72 * MB;
pub const CAP_AUDIBLE_STOP_TARGET_BYTES: u64 = 88 * MB;
pub const CAP_MINIMIZED_STOP_TARGET_BYTES: u64 = 20 * MB;
pub const MINIMIZE_SETTLE_GRACE_MS: u64 = 750;
pub const SETTLE_TICK_MIN_INTERVAL_MS: u64 = 1500;
const TOPOLOGY_CACHE_TICK_CALM_TTL_MS: u64 = 30_000;
const TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS: u64 = 15_000;
const TOPOLOGY_CACHE_SCAN_TTL_MS: u64 = 15_000;
const SNAPSHOT_CACHE_TTL_MS: u64 = 1_000;
const SELF_TRIM_INTERVAL_SECS: u64 = 120;
const SELF_TRIM_THRESHOLD_BYTES: u64 = 8 * MB;
pub const RESTORE_WATCH_SECS: u64 = 6;
pub const POST_CAP_VIGILANCE_SECS: u64 = 6;
pub const CAP_GPU_THRESHOLD_BYTES: u64 = 14 * MB;
pub const CAP_PARENT_THRESHOLD_BYTES: u64 = 24 * MB;
pub const CAP_TAB_THRESHOLD_BYTES: u64 = 40 * MB;
pub const CAP_AUDIBLE_TAB_THRESHOLD_BYTES: u64 = 46 * MB;
pub const CAP_BG_THRESHOLD_BYTES: u64 = 512 * 1024;

pub const STARTUP_HOT_TRIM_SLEEP_MS: u64 = 180;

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

/// Межпроцессное разнесение горячих тримов в открытом окне (`2.5с`, при аварийном спайке > 240 МБ — `1.2с`):
/// не даёт сбрасывать `Parent`, `Tab` и `GPU` вплотную друг за другом, полностью убирая 15–20% 1с CPU-пики!
pub(crate) fn is_hot_trim_staggered(
    last_hot_trim_at: Option<Instant>,
    trimmable_priv_ws: u64,
    minimized: bool,
    now: Instant,
) -> bool {
    if minimized {
        return false;
    }
    let stagger_ms = if trimmable_priv_ws > HARD_OOM_BYPASS_BYTES {
        HOT_TRIM_EMERGENCY_STAGGER_MS
    } else {
        HOT_TRIM_STAGGER_MS
    };
    last_hot_trim_at.map_or(false, |t| {
        now.saturating_duration_since(t) < Duration::from_millis(stagger_ms)
    })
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
/// Чтобы SPA вроде Spotify (где `isLoadingDocument` может залипнуть в `true` надолго)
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

/// Медленный спад `hot_floor_ws` (`-4 МБ/мин`) при простое (`cpu_pct < 0.8%` и `cur_priv_ws < hot_floor_ws`),
/// ограниченный снизу базовым `cap_threshold_bytes(tier)`.
pub(crate) fn decay_hot_floor_bytes(
    hot_floor_ws: u64,
    tier: TrimTier,
    elapsed_secs: u64,
    cpu_pct: f64,
    cur_priv_ws: u64,
) -> Option<u64> {
    if elapsed_secs < 60 || cpu_pct >= 0.8 || cur_priv_ws >= hot_floor_ws {
        return None;
    }
    let steps = elapsed_secs / 60;
    let decay = HOT_FLOOR_DECAY_PER_MIN_BYTES.saturating_mul(steps);
    let min_floor = cap_threshold_bytes(tier);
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
        return since_audible_trim_ms.map_or(true, |ms| ms >= 10_000);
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
            .max(thrash_cooldown_secs.min(45).saturating_mul(1000));
        return since_audible_trim_ms.map_or(true, |ms| ms >= min_ms)
            && cpu_pct <= HARD_OOM_TRIM_MAX_CPU_PCT
            && faults_per_sec <= 900.0;
    }
    if trimmable_priv_ws > TOTAL_BROWSER_SPIKE_CAP_BYTES {
        let min_ms = CAP_AUDIBLE_SPIKE_COOLDOWN_MS
            .max(thrash_cooldown_secs.min(60).saturating_mul(1000));
        return since_audible_trim_ms.map_or(true, |ms| ms >= min_ms)
            && cpu_pct <= HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT
            && faults_per_sec <= 650.0;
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

    for (pid, tier, priv_ws) in ordered {
        let allow = match tier {
            TrimTier::Tier1Background => true,
            TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent => {
                if !minimized && trimmed_hot_this_tick {
                    // В открытом окне строго не более 1 горячего процесса (GPU/Tab/Parent) за тик!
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
    let is_hard_spike = trimmable_priv_ws > TOTAL_BROWSER_HARD_SPIKE_BYTES;
    let is_spike = trimmable_priv_ws > TOTAL_BROWSER_SPIKE_CAP_BYTES;

    let min_ms = match tier {
        TrimTier::Tier3Parent | TrimTier::Tier3ActiveTab => {
            if is_hard_oom {
                CAP_TIER3_HARD_SPIKE_COOLDOWN_MS
            } else if is_hard_spike {
                if faults_per_sec > CAP_HARD_SPIKE_TIER3_MAX_FAULTS_PER_SEC {
                    return false;
                }
                CAP_TIER3_HARD_SPIKE_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(45).saturating_mul(1000))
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
                    .max(thrash_cooldown_secs.min(60).saturating_mul(1000))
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
                CAP_GPU_HARD_SPIKE_COOLDOWN_MS
            } else if is_hard_spike {
                if faults_per_sec > CAP_HARD_SPIKE_GPU_MAX_FAULTS_PER_SEC {
                    return false;
                }
                CAP_GPU_HARD_SPIKE_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(45).saturating_mul(1000))
            } else if is_spike || in_restore_watch {
                if faults_per_sec > CAP_SPIKE_GPU_MAX_FAULTS_PER_SEC {
                    return false;
                }
                CAP_GPU_SPIKE_COOLDOWN_MS
                    .max(thrash_cooldown_secs.min(60).saturating_mul(1000))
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
///   гарантированно сбивает всплески гидрации (например 500 МБ на Spotify).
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

fn is_audio_or_media_utility(sub_role: Option<&str>) -> bool {
    let Some(sr) = sub_role else {
        return false;
    };
    sr == "rdd"
        || sr == "utility"
        || sr.contains("audio")
        || sr.contains("media")
        || sr.contains("sandboxingkind=1")
        || sr.contains("sandboxingKind=1")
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
                    // Играющая музыка (Spotify) на фоне при просмотре Диспетчера задач/других окон:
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
            if next.active_tab_pid != guard.context.active_tab_pid
                || (!was_navigating && next.navigating)
                || (was_navigating && !next.navigating)
            {
                guard.last_nav_or_tab_change_at = Some(now);
            }
            if restored {
                guard.last_restore_at = Some(now);
                guard.last_minimize_at = None;
                // При разворачивании из трея не блокируем cap-защиту focus_grace!
                guard.last_focus_gain_at = None;
                wake_now = true;
            } else if tab_pid_changed && !next.minimized {
                // Мгновенно (< 5 мс) обновляем приоритеты памяти и EcoQoS для нового активного контент-процесса вкладки
                wake_now = true;
            } else if !was_focused && next.focused && !next.minimized {
                guard.last_focus_gain_at = Some(now);
            }
            if !was_minimized && next.minimized {
                guard.last_minimize_at = Some(now);
            } else if !next.minimized {
                guard.last_minimize_at = None;
            }
            if next.minimized || restored || tab_pid_changed {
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

    /// Адаптивный интервал следующего тика (v1.1.7 — низкий CPU `vault-server.exe`, всегда >= 1000 мс):
    /// - 1000 мс в течение 5с после разворачивания из трея;
    /// - 5000 мс в свёрнутом (трей) или спокойном состоянии (<= 128 МБ);
    /// - 1500 мс при сжимаемом Private WS > 450 МБ;
    /// - 2000 мс при сжимаемом Private WS > 300 МБ;
    /// - 3000 мс в пост-контроле (4с) или при сжимаемом Private WS > 128 МБ.
    pub fn recommended_tick_interval(&self) -> Duration {
        let now = Instant::now();
        if let Ok(guard) = self.state.lock() {
            let in_restore = is_in_restore_watch(guard.last_restore_at, now);
            if in_restore {
                return Duration::from_millis(1000);
            }
            if guard.context.minimized {
                if guard.last_total_priv_ws > TOTAL_BROWSER_MINIMIZED_CAP_BYTES {
                    return Duration::from_millis(2500);
                }
                return Duration::from_millis(5000);
            }
            if guard.last_total_priv_ws > TOTAL_BROWSER_HARD_SPIKE_BYTES {
                return Duration::from_millis(1000);
            }
            if guard.last_total_priv_ws > TOTAL_BROWSER_SPIKE_CAP_BYTES {
                return Duration::from_millis(1200);
            }
            if is_in_post_cap_vigilance(guard.last_cap_trim_at, now)
                || guard.last_total_priv_ws > TOTAL_BROWSER_FAST_POLL_BYTES
            {
                return Duration::from_millis(1500);
            }
        }
        Duration::from_millis(3000)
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
    /// Мгновенно пропускается при `dragging == true` для плавных 165 Гц.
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
                let ttl = if guard.last_total_priv_ws <= TOTAL_BROWSER_FAST_POLL_BYTES && !in_restore {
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
            // чтобы 65 МБ Widevine в Spotify никогда не провоцировали бесконечную пилу сбросов остального браузера!)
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

            // (pid, policy, apply_mem_prio, apply_eco_qos, do_trim)
            let mut actions: Vec<(u32, ProcessPolicy, bool, bool, bool)> = Vec::new();

            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(_) => return report,
            };

            guard.history.retain(|pid, _| alive_pids.contains(pid));
            guard.last_total_priv_ws = trimmable_priv_ws;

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
                            let floor_cap = hot_floor_max_bytes(policy.tier, is_audible_proc);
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
                        if let Some(decayed) = decay_hot_floor_bytes(
                            floor,
                            policy.tier,
                            elapsed,
                            hist.cpu_pct,
                            metrics.private_ws_bytes,
                        ) {
                            hist.hot_floor_ws = Some(decayed);
                            hist.hot_floor_updated_at = Some(now);
                        }
                    }
                }

                // Проверка Thrash Circuit-Breaker для Tier 2 GPU и Tier 3 после недавнего trim
                if sample_updated && hist.pending_thrash_check {
                    if let (Some(trim_at), Some(ws_before)) = (hist.last_trim_at, hist.ws_before_trim)
                    {
                        let since_trim = now.saturating_duration_since(trim_at).as_secs();
                        match evaluate_thrash_check(
                            since_trim,
                            hist.faults_per_sec,
                            ws_before,
                            metrics.private_ws_bytes,
                        ) {
                            ThrashCheckDecision::Backoff => {
                                hist.cooldown_secs = next_thrash_cooldown_secs(hist.cooldown_secs);
                                hist.pending_thrash_check = false;
                                report.thrash_backoffs += 1;
                            }
                            ThrashCheckDecision::ResetNormal => {
                                hist.cooldown_secs = TIER3_INITIAL_COOLDOWN_SECS;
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
            // Tier-first бюджетируемый отбор жертв по сжимаемой памяти (`trimmable_priv_ws`),
            // с адаптивным полом `hot_floor_ws`, ступенчатым контролем звучащих вкладок и 2.5с разнесением горячих тримов.
            let mut cap_victims: HashSet<u32> = if cap_guard_active {
                let mut cap_candidates: Vec<(u32, TrimTier, u64)> = Vec::new();
                for (m_idx, &(idx, metrics)) in measured.iter().enumerate() {
                    let cp = &classified[idx];
                    if !cp.role.is_gecko() || cp.pid == self_pid {
                        continue;
                    }
                    let policy = resolve_policy_with_sub_role(cp.pid, cp.role, cp.sub_role.as_deref(), &live_ctx);
                    let is_hot = matches!(
                        policy.tier,
                        TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                    );
                    if is_hot && hot_stagger_active {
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
                    let is_audible_proc = live_ctx.audible_pids.contains(&cp.pid);
                    let (_, _, effective_fps, live_cpu_pct, live_delta_signed) =
                        sampled_stats[m_idx];
                    let (
                        since_trim_ms,
                        since_audible_trim_ms,
                        hist_cd_secs,
                        hist_samples,
                        hist_hot_floor_ws,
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
                            )
                        })
                        .unwrap_or((None, None, 0, 0, None));
                    // Ступенчатый контроль звучащей вкладки (Spotify / WebAudio) БЕЗ 180с слепой блокировки:
                    // бережём <= 68 МБ, работаем на реальном CPU 2–6%, безусловно рвём утечки > 180 / > 240 МБ за 10с!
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
            // открытой вкладке (в Spotify это давало +190 МБ всплеск кучи и 12–14% CPU при фокусе).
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
                let (sample_updated, delta_ws, live_fps, live_cpu_pct, live_delta_signed) =
                    sampled_stats[m_idx];
                let hist = guard
                    .history
                    .entry(cp.pid)
                    .or_insert_with(|| PidHistory::new(now, metrics));

                let need_mem_prio = hist.applied_mem_priority != Some(policy.mem_priority);
                let need_eco_qos = hist.applied_eco_qos != Some(policy.eco_qos);

                // Потолок сжимаемой памяти браузера (мягкий K32EmptyWorkingSet)
                let mut do_trim = false;
                let since_trim_ms = hist
                    .last_trim_at
                    .map(|t| now.saturating_duration_since(t).as_millis() as u64);
                let since_trim_secs = since_trim_ms.map(|ms| ms / 1000);

                let is_hot_tier = matches!(
                    policy.tier,
                    TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                );
                if cap_guard_active && cap_victims.contains(&cp.pid) {
                    do_trim = true;
                    if is_hot_tier && hist.pending_thrash_check {
                        hist.cooldown_secs = next_thrash_cooldown_secs(hist.cooldown_secs);
                        report.thrash_backoffs += 1;
                    }
                    hist.ws_before_trim = Some(metrics.private_ws_bytes);
                    hist.commit_at_trim = Some(metrics.commit_bytes);
                    hist.late_gc_catchup_armed =
                        should_arm_late_gc(cp.role, metrics.private_ws_bytes);
                    hist.last_trim_at = Some(now);
                    hist.last_settle_at = now;
                    // Взводим Thrash Circuit-Breaker (30 -> 60 -> 120с) и измерение `hot_floor_ws`
                    if is_hot_tier {
                        did_trim_hot_now = true;
                        if !live_ctx.minimized {
                            hist.hot_floor_pending = true;
                            if is_audible_proc {
                                hist.last_audible_trim_at = Some(now);
                            }
                        }
                        if hist.cooldown_secs == 0 {
                            hist.cooldown_secs = TIER3_INITIAL_COOLDOWN_SECS;
                        }
                        hist.pending_thrash_check = true;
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
                            if should_trim_tier1(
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
                                ) {
                                    do_trim = true;
                                    if !live_ctx.minimized {
                                        hot_trimmed_this_tick = true;
                                        hist.hot_floor_pending = true;
                                    }
                                    hist.ws_before_trim = Some(metrics.private_ws_bytes);
                                    hist.commit_at_trim = Some(metrics.commit_bytes);
                                    hist.late_gc_catchup_armed =
                                        should_arm_late_gc(cp.role, metrics.private_ws_bytes);
                                    hist.last_trim_at = Some(now);
                                    hist.last_settle_at = now;
                                    if hist.cooldown_secs == 0 {
                                        hist.cooldown_secs = TIER2_GPU_COOLDOWN_SECS;
                                    }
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
                            ) {
                                do_trim = true;
                                hist.ws_before_trim = Some(metrics.private_ws_bytes);
                                hist.commit_at_trim = Some(metrics.commit_bytes);
                                hist.late_gc_catchup_armed =
                                    should_arm_late_gc(cp.role, metrics.private_ws_bytes);
                                hist.last_trim_at = Some(now);
                                hist.last_settle_at = now;
                                if !live_ctx.minimized {
                                    hot_trimmed_this_tick = true;
                                    hist.hot_floor_pending = true;
                                    if is_audible_tab {
                                        hist.last_audible_trim_at = Some(now);
                                    }
                                }
                                if hist.cooldown_secs == 0 {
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
                        }
                    }
                }

                if need_mem_prio || need_eco_qos || do_trim {
                    actions.push((
                        cp.pid,
                        policy,
                        need_mem_prio,
                        need_eco_qos,
                        do_trim,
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
            for (pid, policy, need_mem_prio, need_eco_qos, do_trim) in actions {
                if do_trim && self.context_snapshot().dragging {
                    break;
                }
                let (ok_prio, ok_eco, _ok_trim, post_trim_metrics) =
                    win_os::apply_process_controls(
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
                        do_trim,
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

            // В режимах PostLoad / TrayRestore в открытом окне сжимаем МАКСИМУМ 1 горячий процесс
            // (самый крупный из Parent/Tab/GPU), чтобы НИКОГДА не вызывать одновременный сброс 3 процессов и 20% CPU-пик!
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

                let skip_trim = if !live_ctx.minimized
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
                        if policy.tier == TrimTier::Protected {
                            true
                        } else if nav_grace_active && is_tier2_or_3 {
                            // Не режем горячие процессы (Parent/Tab/GPU) во время активной загрузки страницы (до 8с тайм-аута)!
                            true
                        } else if !live_ctx.minimized && live_ctx.audible_pids.contains(&cp.pid) {
                            let (since_trim_secs, hist_fps, _hist_cd_secs, hist_cpu_pct) =
                                hist_snap_map
                                    .get(&cp.pid)
                                    .copied()
                                    .unwrap_or((None, 0.0, 0, 0.0));
                            let above_audible_postload = m_before.private_ws_bytes
                                > POST_LOAD_AUDIBLE_TAB_THRESHOLD_BYTES;
                            let cooldown_ok = since_trim_secs.map_or(true, |s| s >= 45);
                            let fps_ok = hist_fps <= 450.0;
                            let cpu_ok = hist_cpu_pct <= HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT;
                            !(above_audible_postload && cooldown_ok && fps_ok && cpu_ok)
                        } else {
                            let user_active_now = !live_ctx.minimized
                                && live_ctx.focused
                                && win_os::user_idle_ms() < ACTIVE_INPUT_GRACE_MS;
                            let (since_trim_secs, hist_fps, hist_cd_secs, hist_cpu_pct) =
                                hist_snap_map
                                    .get(&cp.pid)
                                    .copied()
                                    .unwrap_or((None, 0.0, 0, 0.0));
                            let min_recent = POST_LOAD_RECENT_TRIM_SECS.max(hist_cd_secs);
                            let threshold = post_load_threshold_bytes(policy.tier);
                            let emergency = tier_emergency_bytes(policy.tier);
                            let above_threshold = m_before.private_ws_bytes > threshold;
                            let calm_under_cap =
                                is_tier3 && trimmable_before_priv_ws <= POST_LOAD_CALM_CAP_BYTES;
                            let recently_trimmed = is_tier2_or_3
                                && since_trim_secs.map_or(false, |s| s < min_recent)
                                && m_before.private_ws_bytes <= emergency;
                            let defer_for_input = is_tier2_or_3
                                && user_active_now
                                && m_before.private_ws_bytes <= emergency;
                            let hot_faulting = is_tier2_or_3
                                && hist_fps > POST_LOAD_MAX_FAULTS_PER_SEC
                                && m_before.private_ws_bytes <= emergency.saturating_mul(2);
                            let max_postload_cpu = if policy.tier == TrimTier::Tier3Parent {
                                HOT_TRIM_PARENT_MAX_CPU_PCT
                            } else {
                                HOT_TRIM_MAX_CPU_PCT
                            };
                            let hot_cpu = is_tier2_or_3
                                && hist_cpu_pct > max_postload_cpu
                                && trimmable_before_priv_ws <= TOTAL_BROWSER_HARD_SPIKE_BYTES;
                            !above_threshold
                                || calm_under_cap
                                || recently_trimmed
                                || defer_for_input
                                || hot_faulting
                                || hot_cpu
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
                if mode == PurgeMode::Startup && is_hot_proc {
                    if startup_hot_trimmed > 0 {
                        std::thread::sleep(Duration::from_millis(STARTUP_HOT_TRIM_SLEEP_MS));
                    }
                    startup_hot_trimmed += 1;
                }

                let (ok_prio, ok_eco, ok_trim, post_trim_metrics) =
                    win_os::apply_process_controls(
                        cp.pid,
                        Some(policy.mem_priority),
                        Some(policy.eco_qos),
                        true,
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
                        if is_hot && !matches!(mode, PurgeMode::TrayMinimize) && !live_ctx.minimized
                        {
                            hist.hot_floor_pending = true;
                        }
                        if !live_ctx.minimized && live_ctx.audible_pids.contains(&pid) {
                            hist.last_audible_trim_at = Some(now);
                        }
                        if is_hot && hist.cooldown_secs == 0 {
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
    use super::{MEMORY_PRIORITY_VERY_LOW, SELF_TRIM_THRESHOLD_BYTES};
    use crate::metrics::read_process_memory_by_handle;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_SET_INFORMATION: u32 = 0x0200;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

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

    /// Мягкий сброс неактивных страниц Working Set (для ручной очистки, потолка и сворачивания в трей).
    unsafe fn empty_ws_soft(h: *mut c_void) -> bool {
        if K32EmptyWorkingSet(h) != 0 {
            true
        } else {
            SetProcessWorkingSetSizeEx(h, usize::MAX, usize::MAX, 0) != 0
        }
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
        let mut access = PROCESS_QUERY_LIMITED_INFORMATION;
        if mem_priority.is_some() || eco_qos.is_some() {
            access |= PROCESS_SET_INFORMATION;
        }
        if do_trim {
            access |= PROCESS_SET_QUOTA;
        }

        unsafe {
            let h = OpenProcess(access, 0, pid);
            if h.is_null() {
                return (false, false, false, None);
            }
            let ok_prio = mem_priority.map_or(false, |p| set_mem_priority(h, p));
            let ok_eco = eco_qos.map_or(false, |e| set_eco_qos(h, e));
            let ok_trim = if do_trim { empty_ws_soft(h) } else { false };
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
        assert_eq!(TIER3_PARENT_THRESHOLD_BYTES, 24 * MB);
        assert_eq!(TIER3_INITIAL_COOLDOWN_SECS, 30);
        assert_eq!(TIER3_TAB_EMERGENCY_BYTES, 120 * MB);
        assert_eq!(TIER3_PARENT_EMERGENCY_BYTES, 75 * MB);
        assert_eq!(LATE_GC_MIN_SECS, 6);
        assert_eq!(LATE_GC_MAX_FAULTS_PER_SEC, 180.0);
        assert_eq!(LATE_GC_COMMIT_DROP_BYTES, 24 * MB);
        assert_eq!(LATE_GC_PARENT_ARM_MIN_BYTES, 75 * MB);
        assert_eq!(POST_LOAD_RECENT_TRIM_SECS, 10);
        assert_eq!(POST_LOAD_CALM_CAP_BYTES, 56 * MB);
        assert_eq!(POST_LOAD_AUDIBLE_TAB_THRESHOLD_BYTES, 52 * MB);
        assert_eq!(POST_LOAD_MAX_FAULTS_PER_SEC, 900.0);
        assert_eq!(NAV_TRANSITION_GRACE_SECS, 2);
        assert_eq!(NAV_MAX_LOADING_GRACE_SECS, 6);
        assert_eq!(NAV_GRACE_BYPASS_BYTES, 160 * MB);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier3ActiveTab), 28 * MB);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier3Parent), 24 * MB);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier2Gpu), 14 * MB);
        assert_eq!(CAP_BG_THRESHOLD_BYTES, 512 * 1024);
        assert_eq!(CAP_GPU_THRESHOLD_BYTES, 14 * MB);
        assert_eq!(CAP_GPU_MILD_COOLDOWN_MS, 45_000);
        assert_eq!(CAP_GPU_SPIKE_COOLDOWN_MS, 30_000);
        assert_eq!(CAP_GPU_HARD_SPIKE_COOLDOWN_MS, 20_000);
        assert_eq!(CAP_MILD_GPU_MAX_FAULTS_PER_SEC, 350.0);
        assert_eq!(CAP_SPIKE_GPU_MAX_FAULTS_PER_SEC, 500.0);
        assert_eq!(CAP_HARD_SPIKE_GPU_MAX_FAULTS_PER_SEC, 650.0);
        assert_eq!(CAP_PARENT_THRESHOLD_BYTES, 24 * MB);
        assert_eq!(CAP_TAB_THRESHOLD_BYTES, 40 * MB);
        assert_eq!(CAP_TIER3_MILD_COOLDOWN_MS, 45_000);
        assert_eq!(CAP_TIER3_SPIKE_COOLDOWN_MS, 30_000);
        assert_eq!(CAP_TIER3_HARD_SPIKE_COOLDOWN_MS, 20_000);
        assert_eq!(CAP_HARD_SPIKE_TIER3_MAX_FAULTS_PER_SEC, 900.0);
        assert_eq!(SOFT_GC_COOLDOWN_SECS, 45);
        assert_eq!(SOFT_GC_SETTLE_MS, 1500);
        assert_eq!(TOTAL_BROWSER_CAP_BYTES, 112 * MB);
        assert_eq!(TOTAL_BROWSER_AUDIBLE_CAP_BYTES, 112 * MB);
        assert_eq!(TOTAL_BROWSER_SPIKE_CAP_BYTES, 148 * MB);
        assert_eq!(TOTAL_BROWSER_HARD_SPIKE_BYTES, 185 * MB);
        assert_eq!(TOTAL_BROWSER_MINIMIZED_CAP_BYTES, 28 * MB);
        assert_eq!(TOTAL_BROWSER_FAST_POLL_BYTES, 185 * MB);
        assert_eq!(ACTIVE_INPUT_EMERGENCY_CAP_BYTES, 160 * MB);
        assert_eq!(CAP_STOP_TARGET_BYTES, 72 * MB);
        assert_eq!(CAP_AUDIBLE_STOP_TARGET_BYTES, 88 * MB);
        assert_eq!(CAP_MINIMIZED_STOP_TARGET_BYTES, 20 * MB);
        assert_eq!(CAP_AUDIBLE_TAB_THRESHOLD_BYTES, 46 * MB);
        assert_eq!(HOT_TRIM_MAX_CPU_PCT, 3.0);
        assert_eq!(HOT_TRIM_PARENT_MAX_CPU_PCT, 3.0);
        assert_eq!(HOT_TRIM_AUDIBLE_TAB_MAX_CPU_PCT, 3.0);
        assert_eq!(HOT_TRIM_STAGGER_MS, 6_000);
        assert_eq!(HOT_TRIM_EMERGENCY_STAGGER_MS, 2_500);
        assert_eq!(CAP_AUDIBLE_MILD_COOLDOWN_MS, 45_000);
        assert_eq!(CAP_AUDIBLE_SPIKE_COOLDOWN_MS, 35_000);
        assert_eq!(CAP_AUDIBLE_HARD_COOLDOWN_MS, 25_000);
        assert_eq!(HOT_FLOOR_MAX_PARENT_BYTES, 40 * MB);
        assert_eq!(HOT_FLOOR_MAX_GPU_BYTES, 16 * MB);
        assert_eq!(HOT_FLOOR_MAX_TAB_BYTES, 42 * MB);
        assert_eq!(HOT_FLOOR_MAX_AUDIBLE_TAB_BYTES, 56 * MB);
        assert_eq!(COLD_DRIFT_PARENT_BYTES, 6 * MB);
        assert_eq!(COLD_DRIFT_GPU_BYTES, 4 * MB);
        assert_eq!(COLD_DRIFT_TAB_BYTES, 8 * MB);
        assert_eq!(COLD_DRIFT_AUDIBLE_TAB_BYTES, 12 * MB);
        assert_eq!(MINIMIZED_TRIM_MAX_CPU_PCT, 1.5);
        assert_eq!(MINIMIZED_AUDIBLE_MAX_CPU_PCT, 0.8);
        assert_eq!(HARD_OOM_TRIM_MAX_CPU_PCT, 4.0);
        assert_eq!(HARD_OOM_BYPASS_BYTES, 550 * MB);
        assert_eq!(CAP_MAX_GROWTH_DELTA_TIER3_BYTES, 14 * MB);
        assert_eq!(CAP_MAX_GROWTH_DELTA_GPU_BYTES, 10 * MB);
        assert_eq!(CAP_MAX_GROWTH_DELTA_HARD_SPIKE_BYTES, 24 * MB);
        assert_eq!(TOPOLOGY_CACHE_TICK_CALM_TTL_MS, 30_000);
        assert_eq!(TOPOLOGY_CACHE_TICK_ACTIVE_TTL_MS, 15_000);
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
        // Parent stays at 24 MB
        assert_eq!(
            effective_tier3_threshold(TrimTier::Tier3Parent, 0, 2.0),
            24 * MB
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

        // Focused ActiveTab & AudibleTab -> NORMAL (5) + EcoQoS OFF (zero page-fault input lag at 165 Hz)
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
        // Below 108 MB audible trimmable cap (Spotify!) -> never cap-trims!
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
        // Above trimmable cap: GPU > 14 MB, Parent > 26 MB, Tab > 36 MB
        assert!(!should_trim_for_total_cap(
            260 * MB,
            TrimTier::Tier2Gpu,
            14 * MB,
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
            18 * MB,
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
            34 * MB,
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
        // Tier1Background fast cooldowns: 250ms hard-spike (>450 MB), 500ms spike (>300 MB) or restore, 3000ms mild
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
            125 * MB,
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
            125 * MB,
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
        // Mild zone (112..=148 MB, outside restore_watch): GPU > 14 MB respects 45s mild cooldown, <= 350 PF/s & 45s thrash cap!
        assert!(!should_trim_for_total_cap(
            125 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(44_999),
            false,
            50.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            125 * MB,
            TrimTier::Tier2Gpu,
            24 * MB,
            Some(45_000),
            false,
            50.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            125 * MB,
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
        // Tier3 mild zone: blocked when hot (> 650 faults/s) & respects 45s mild cooldown!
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
            Some(44_999),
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
            125 * MB,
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
            125 * MB,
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

        // Minimized does NOT immediately wake governor (750ms settle grace); Restored wakes & arms 1000ms watch
        let gov = MemoryGovernor::new();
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
        // Foreground (180 MB): trims Tier1Background cold processes + AT MOST ONE hot process (largest priv_ws)!
        let candidates = vec![
            (100, TrimTier::Tier3Parent, 70 * MB),
            (200, TrimTier::Tier3ActiveTab, 80 * MB),
            (300, TrimTier::Tier2Gpu, 40 * MB),
            (400, TrimTier::Tier1Background, 12 * MB),
            (500, TrimTier::Protected, 80 * MB),
        ];
        // 180 MB - 65% of 12 MB (7.8 MB) = 172.2 MB > 88 MB -> picks Tier1 (400) + single largest hot (200), spares 100 & 300!
        let mild_victims = select_cap_guard_victims(&candidates, 180 * MB, false, false);
        assert!(mild_victims.contains(&400), "Tier1Background always allowed");
        assert!(mild_victims.contains(&200), "Largest hot process selected");
        assert!(
            !mild_victims.contains(&100) && !mild_victims.contains(&300),
            "NEVER wipe multiple hot processes in the same foreground tick"
        );
        assert!(!mild_victims.contains(&500), "Protected must never be selected");

        // Even at 480 MB (> 450 MB hard-spike!), foreground MUST STILL select AT MOST ONE hot process!
        let hard_victims = select_cap_guard_victims(&candidates, 480 * MB, false, false);
        assert!(hard_victims.contains(&400));
        assert!(hard_victims.contains(&200));
        assert!(!hard_victims.contains(&100));
        assert!(!hard_victims.contains(&300));
        assert!(!hard_victims.contains(&500));

        // Only hot candidates: trims AT MOST ONE (the largest) per tick!
        let tier3_only = vec![
            (100, TrimTier::Tier3Parent, 70 * MB),
            (200, TrimTier::Tier3ActiveTab, 80 * MB),
        ];
        let t3_victims = select_cap_guard_victims(&tier3_only, 350 * MB, false, false);
        assert!(t3_victims.contains(&200));
        assert!(!t3_victims.contains(&100), "Never wipe Parent + Tab simultaneously");

        // Non-audible stop target (64 MB) vs audible stop target (82 MB):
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

        // Audible mode uses 82 MB stop target: 120 MB - 39 MB = 81 MB <= 82 MB -> spares GPU 301!
        let audible_bg_victims = select_cap_guard_victims(&bg_only, 120 * MB, false, true);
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
        // Hard-spike (185..=550 MB) for Tier 3: protects active loads (> 900 PF/s),
        // enforces 20s base / 45s max thrash floor, and bypasses fault/thrash above 550 MB!
        assert!(!should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(19_999),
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
            901.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            200 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(30_000),
            true,
            15000.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(20_000),
            true,
            900.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            560 * MB,
            TrimTier::Tier3ActiveTab,
            90 * MB,
            Some(20_000),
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
            Some(44_999),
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
            Some(45_000),
            true,
            850.0,
            180,
            false,
            false,
            None,
        ));

        // Spike (148..=185 MB) for Tier 3: blocks faults > 650/s and enforces 30s..60s thrash floor!
        assert!(!should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier3Parent,
            75 * MB,
            Some(60_000),
            false,
            651.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier3Parent,
            75 * MB,
            Some(29_999),
            false,
            200.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier3Parent,
            75 * MB,
            Some(30_000),
            false,
            650.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier3Parent,
            75 * MB,
            Some(59_999),
            false,
            200.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier3Parent,
            75 * MB,
            Some(60_000),
            false,
            200.0,
            180,
            false,
            false,
            None,
        ));

        // Restore watch (96..=160 MB) for Tier 3: blocks faults > 750/s and enforces 4_000 ms base (respects thrash!)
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
            Some(3_999),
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
            Some(4_000),
            true,
            700.0,
            0,
            false,
            false,
            None,
        ));

        // Tier 2 GPU: 20s hard-spike (185..=550 MB, faults <= 650/s, respects 45s thrash cap), 30s spike/restore (faults <= 500/s, respects 60s thrash cap)
        assert!(!should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier2Gpu,
            25 * MB,
            Some(19_999),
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
            651.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier2Gpu,
            25 * MB,
            Some(20_000),
            true,
            650.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier2Gpu,
            25 * MB,
            Some(29_999),
            false,
            200.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier2Gpu,
            25 * MB,
            Some(50_000),
            false,
            501.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier2Gpu,
            25 * MB,
            Some(30_000),
            false,
            480.0,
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

        // Hard-spike (185..=550 MB) respects 20s base & 45s capped thrash backoff for Tier 3
        assert!(!should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier3Parent,
            95 * MB,
            Some(19_999),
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
            Some(20_000),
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
            Some(44_999),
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
            Some(45_000),
            false,
            100.0,
            90,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            560 * MB,
            TrimTier::Tier3Parent,
            95 * MB,
            Some(20_000),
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

        // Protects Tier3Parent, Tier3ActiveTab, Tier2Gpu during nav grace up to NAV_GRACE_BYPASS_BYTES (180 MB)
        for tier in [
            TrimTier::Tier3Parent,
            TrimTier::Tier3ActiveTab,
            TrimTier::Tier2Gpu,
        ] {
            assert!(is_protected_during_nav_grace(tier, 150 * MB, true, false));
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
            assert!(!is_protected_during_nav_grace(tier, 150 * MB, false, false));
            assert!(!is_protected_during_nav_grace(tier, 150 * MB, true, true));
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

        // Foreground hot trims: GPU, Parent & ActiveTab <= 3.0% CPU
        for tier in [TrimTier::Tier2Gpu, TrimTier::Tier3ActiveTab] {
            assert!(is_process_calm_for_hot_trim(tier, 3.0, 0, 2, 120 * MB, false, false));
            assert!(!is_process_calm_for_hot_trim(tier, 3.1, 0, 2, 120 * MB, false, false));
            assert!(!is_process_calm_for_hot_trim(tier, 4.5, 0, 5, 145 * MB, false, false));
        }
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3Parent,
            3.0,
            0,
            2,
            120 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3Parent,
            3.1,
            0,
            2,
            120 * MB,
            false,
            false
        ));
        // Audible ActiveTab allows calm Spotify CPU <= 3.0%, sample_count >= 2, mild delta <= 14 MB
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            3.0,
            0,
            1,
            120 * MB,
            false,
            true
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            3.0,
            (14 * MB) as i64,
            2,
            120 * MB,
            false,
            true
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            3.0,
            (14 * MB + 1) as i64,
            2,
            120 * MB,
            false,
            true
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            3.1,
            0,
            5,
            120 * MB,
            false,
            true
        ));
        // Dead-idle backoff release unsticks cold idle Parent/Tab/GPU after startup backoff, never audible or active GPU
        assert!(is_dead_idle_for_backoff_release(
            TrimTier::Tier3Parent,
            0.0,
            5.0,
            0,
            2,
            false
        ));
        assert!(!is_dead_idle_for_backoff_release(
            TrimTier::Tier3Parent,
            0.25,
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
            0.0,
            5.0,
            0,
            2,
            false
        ));
        assert!(!is_dead_idle_for_backoff_release(
            TrimTier::Tier2Gpu,
            0.25,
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

        // Hard spike (185..=550 MB) requires samples >= 2, CPU <= 4.0%, delta <= 24 MB; > 550 MB bypasses unconditionally
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            4.0,
            24 * MB as i64,
            2,
            190 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            4.1,
            0,
            5,
            190 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            1.4,
            272 * MB as i64, // sudden GC walk burst (+272 MB) must wait 1-2s to settle!
            5,
            436 * MB,
            false,
            true
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            25.0,
            50 * MB as i64,
            0,
            555 * MB,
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

        // Mild zone (<= 128 MB): Tier3 blocks positive growth > 14 MB, allows <= 14 MB and negative deltas
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            0.5,
            (14 * MB) as i64,
            3,
            128 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            0.5,
            (14 * MB + 1) as i64,
            3,
            128 * MB,
            false,
            false
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3Parent,
            0.5,
            -(14 * MB as i64),
            3,
            120 * MB,
            false,
            false
        ));

        // Mild zone (<= 128 MB): Tier2Gpu blocks positive growth > 10 MB, allows <= 10 MB
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier2Gpu,
            0.5,
            (10 * MB) as i64,
            2,
            120 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier2Gpu,
            0.5,
            (10 * MB + 1) as i64,
            2,
            120 * MB,
            false,
            false
        ));

        // Spike zone (148..=185 MB): allows steady growth <= 24 MB, blocks huge bursts > 24 MB until settled
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            1.2,
            (24 * MB) as i64,
            2,
            155 * MB,
            false,
            false
        ));
        assert!(!is_process_calm_for_hot_trim(
            TrimTier::Tier3ActiveTab,
            1.2,
            (40 * MB) as i64,
            2,
            155 * MB,
            false,
            false
        ));
        assert!(is_process_calm_for_hot_trim(
            TrimTier::Tier2Gpu,
            1.2,
            (20 * MB) as i64,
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
        // Above 14 MB in spike zone (148..=185 MB) -> respects 30s base cooldown
        assert!(!should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(29_999),
            false,
            10.0,
            0,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(30_000),
            false,
            10.0,
            0,
            false,
            false,
            None,
        ));
        // Thrash Backoff capped at 60s in spike, 45s in mild, 45s in hard-spike (185..=550 MB)
        assert!(!should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(59_999),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(should_trim_for_total_cap(
            160 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(60_000),
            false,
            10.0,
            180,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            125 * MB,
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
            125 * MB,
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
            Some(44_999),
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
            Some(45_000),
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
        assert_eq!(CAP_AUDIBLE_TAB_THRESHOLD_BYTES, 46 * MB);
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

        // Total browser cap stays calm up to 112 MB for both regular & audible tabs (zero trim-refault churn!)
        assert!(!should_trim_for_total_cap(
            110 * MB,
            TrimTier::Tier3Parent,
            40 * MB,
            None,
            false,
            10.0,
            0,
            false,
            false,
            None,
        ));
        assert!(!should_trim_for_total_cap(
            112 * MB,
            TrimTier::Tier3Parent,
            40 * MB,
            None,
            false,
            10.0,
            0,
            false,
            true,
            None,
        ));
        assert!(should_trim_for_total_cap(
            113 * MB,
            TrimTier::Tier3Parent,
            40 * MB,
            None,
            false,
            10.0,
            0,
            false,
            true,
            None,
        ));

        // Low-CPU recommended_tick_interval: >185 MB -> 1000ms, >148 MB -> 1200ms, <=148 MB -> calm 3000ms
        let gov = MemoryGovernor::new();
        gov.state.lock().unwrap().last_total_priv_ws = 135 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(3000));
        gov.state.lock().unwrap().last_total_priv_ws = 148 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(3000));
        gov.state.lock().unwrap().last_total_priv_ws = 149 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1200));
        gov.state.lock().unwrap().last_total_priv_ws = 186 * MB;
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(1000));
    }

    #[test]
    fn test_v116_zero_dead_zone_invariant() {
        // Parent (24 MB) + ActiveTab (40 MB) + GPU (14 MB) = 78 MB < 112 MB TOTAL_BROWSER_CAP_BYTES -> ZERO dead zone!
        let sum_floors =
            CAP_PARENT_THRESHOLD_BYTES + CAP_TAB_THRESHOLD_BYTES + CAP_GPU_THRESHOLD_BYTES;
        assert_eq!(sum_floors, 78 * MB);
        assert!(
            sum_floors < TOTAL_BROWSER_CAP_BYTES,
            "Sum of per-process cap floors ({} MB) must be strictly below TOTAL_BROWSER_CAP_BYTES ({} MB)",
            sum_floors / MB,
            TOTAL_BROWSER_CAP_BYTES / MB
        );
        // Any 3-process combo totaling > 112 MB cap has at least one process above its floor!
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
        let tab_floor = Some(40 * MB);
        let mild_tab_thresh = effective_hot_threshold(
            TrimTier::Tier3ActiveTab,
            false,
            tab_floor,
            120 * MB,
            false,
        );
        // 40 MB + 8 MB cold drift = 48 MB
        assert_eq!(mild_tab_thresh, 48 * MB);
        assert!(!should_trim_for_total_cap(
            120 * MB,
            TrimTier::Tier3ActiveTab,
            48 * MB,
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
            49 * MB,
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

        // 3) Hard spike (> 185 MB): ignores hot_floor_ws and returns base floor so Spotify NEVER bloats to 250-400 MB!
        assert_eq!(
            effective_hot_threshold(
                TrimTier::Tier3ActiveTab,
                false,
                Some(HOT_FLOOR_MAX_TAB_BYTES),
                190 * MB,
                false,
            ),
            CAP_TAB_THRESHOLD_BYTES
        );
        assert!(should_trim_for_total_cap(
            190 * MB,
            TrimTier::Tier3ActiveTab,
            45 * MB,
            Some(20_000),
            false,
            50.0,
            0,
            false,
            false,
            Some(40 * MB),
        ));

        // 4) Minimized uses minimized floor regardless of hot_floor_ws
        assert_eq!(
            effective_hot_threshold(TrimTier::Tier3Parent, false, Some(50 * MB), 40 * MB, true),
            16 * MB
        );

        // 5) Idle decay: -4 MB/min when cpu_pct < 0.8 && cur_priv_ws < floor, clamped at cap_threshold_bytes
        assert_eq!(
            decay_hot_floor_bytes(34 * MB, TrimTier::Tier3Parent, 59, 0.2, 28 * MB),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(34 * MB, TrimTier::Tier3Parent, 60, 0.8, 28 * MB),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(34 * MB, TrimTier::Tier3Parent, 60, 0.2, 34 * MB),
            None
        );
        assert_eq!(
            decay_hot_floor_bytes(34 * MB, TrimTier::Tier3Parent, 60, 0.2, 28 * MB),
            Some(30 * MB)
        );
        assert_eq!(
            decay_hot_floor_bytes(28 * MB, TrimTier::Tier3Parent, 120, 0.2, 24 * MB),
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
    fn test_v116_bounded_audible_spotify_control_no_180s_blindfold() {
        // 1) Spares small audible tab <= 46 MB even at high total RAM
        assert!(!should_trim_audible_tab_fg(
            500 * MB,
            46 * MB,
            None,
            None,
            10.0,
            1.0,
            0
        ));

        // 2) Mild zone (<= 148 MB): respects hot_floor + 12 MB drift (max 68 MB),
        //    45s mild cooldown, and thrash_cooldown_secs.min(45) * 1000
        assert!(!should_trim_audible_tab_fg(
            125 * MB,
            68 * MB,
            Some(56 * MB), // effective_hot_threshold = 68 MB
            Some(45_000),
            200.0,
            4.2,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            125 * MB,
            72 * MB,
            Some(56 * MB),
            Some(44_999), // < 45s mild cooldown
            200.0,
            4.2,
            0
        ));
        assert!(should_trim_audible_tab_fg(
            125 * MB,
            72 * MB,
            Some(56 * MB),
            Some(45_000),
            200.0,
            3.0,
            0
        ));
        // Mild zone respects thrash_cooldown_secs up to 45s
        assert!(!should_trim_audible_tab_fg(
            125 * MB,
            72 * MB,
            Some(56 * MB),
            Some(44_999),
            200.0,
            3.0,
            120
        ));
        assert!(should_trim_audible_tab_fg(
            125 * MB,
            72 * MB,
            Some(56 * MB),
            Some(45_000),
            200.0,
            3.0,
            120
        ));
        assert!(!should_trim_audible_tab_fg(
            125 * MB,
            72 * MB,
            Some(56 * MB),
            Some(45_000),
            200.0,
            3.1, // exceeds 3.0% CPU gate
            0
        ));

        // 3) Spike zone (148..=185 MB): respects eff_thresh, 35s cooldown (up to 60s with thrash), <= 3.0% CPU, <= 650 PF/s
        assert!(!should_trim_audible_tab_fg(
            160 * MB,
            68 * MB,
            Some(56 * MB), // eff_thresh = 68 MB
            Some(35_000),
            500.0,
            3.0,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            160 * MB,
            72 * MB,
            Some(56 * MB),
            Some(34_999),
            500.0,
            3.0,
            0
        ));
        assert!(should_trim_audible_tab_fg(
            160 * MB,
            72 * MB,
            Some(56 * MB),
            Some(35_000),
            650.0,
            3.0,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            160 * MB,
            72 * MB,
            Some(56 * MB),
            Some(59_999),
            500.0,
            3.0,
            60
        ));
        assert!(should_trim_audible_tab_fg(
            160 * MB,
            72 * MB,
            Some(56 * MB),
            Some(60_000),
            500.0,
            3.0,
            60
        ));

        // 4) Hard-spike (185..=550 MB): bypasses hot_floor (base 46 MB), 25s cooldown (up to 45s with thrash), <= 4.0% CPU, <= 900 PF/s
        assert!(!should_trim_audible_tab_fg(
            190 * MB,
            60 * MB,
            Some(56 * MB),
            Some(24_999),
            600.0,
            3.0,
            0
        ));
        assert!(should_trim_audible_tab_fg(
            190 * MB,
            60 * MB,
            Some(56 * MB),
            Some(25_000),
            900.0,
            4.0,
            0
        ));
        assert!(!should_trim_audible_tab_fg(
            190 * MB,
            60 * MB,
            Some(56 * MB),
            Some(44_999),
            600.0,
            3.0,
            60
        ));
        assert!(should_trim_audible_tab_fg(
            190 * MB,
            60 * MB,
            Some(56 * MB),
            Some(45_000),
            600.0,
            3.0,
            60
        ));
        assert!(!should_trim_audible_tab_fg(
            190 * MB,
            60 * MB,
            Some(56 * MB),
            Some(25_000),
            901.0,
            3.0,
            0
        ));

        // 5) Hard OOM runaway breaker (> 550 MB total): allows every >= 10s regardless of CPU/faults/floor/thrash
        assert!(!should_trim_audible_tab_fg(
            560 * MB,
            120 * MB,
            Some(56 * MB),
            Some(9_999),
            15_000.0,
            35.0,
            120
        ));
        assert!(should_trim_audible_tab_fg(
            560 * MB,
            120 * MB,
            Some(56 * MB),
            Some(10_000),
            15_000.0,
            35.0,
            120
        ));
    }

    #[test]
    fn test_v117_zero_sawtooth_regression_suite() {
        // 1) navigating == true protects ALL hot processes up to 160 MB NAV_GRACE_BYPASS_BYTES
        for tier in [
            TrimTier::Tier3Parent,
            TrimTier::Tier3ActiveTab,
            TrimTier::Tier2Gpu,
        ] {
            assert!(
                is_protected_during_nav_grace(tier, 140 * MB, true, false),
                "navigating must protect {tier:?} at 140 MB"
            );
            assert!(
                is_protected_during_nav_grace(tier, 160 * MB, true, false),
                "navigating must protect {tier:?} up to 160 MB"
            );
            assert!(
                !is_protected_during_nav_grace(tier, 161 * MB, true, false),
                "runaway > 160 MB bypasses nav protection for {tier:?}"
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

        // 2) select_cap_guard_victims in foreground selects AT MOST 1 hot process per tick even at 480 MB!
        let heavy_candidates = vec![
            (10, TrimTier::Tier3Parent, 140 * MB),
            (20, TrimTier::Tier3ActiveTab, 220 * MB),
            (30, TrimTier::Tier2Gpu, 110 * MB),
            (40, TrimTier::Tier1Background, 10 * MB),
        ];
        let fg_victims = select_cap_guard_victims(&heavy_candidates, 480 * MB, false, false);
        let hot_selected_count = [10u32, 20, 30]
            .iter()
            .filter(|pid| fg_victims.contains(pid))
            .count();
        assert_eq!(
            hot_selected_count, 1,
            "Foreground MUST NEVER trim > 1 hot process per tick (got {fg_victims:?})"
        );
        assert!(
            fg_victims.contains(&20),
            "Must pick largest hot process (ActiveTab 220 MB)"
        );
        assert!(
            fg_victims.contains(&40),
            "Cold Tier1Background still allowed"
        );

        // 3) Global hot-trim stagger (6.0s normal / 2.5s emergency) prevents back-to-back CPU refault spikes!
        let now = Instant::now();
        assert!(!is_hot_trim_staggered(None, 150 * MB, false, now));
        assert!(is_hot_trim_staggered(
            Some(now - Duration::from_millis(5_999)),
            150 * MB,
            false,
            now
        ));
        assert!(!is_hot_trim_staggered(
            Some(now - Duration::from_millis(6_000)),
            150 * MB,
            false,
            now
        ));
        assert!(is_hot_trim_staggered(
            Some(now - Duration::from_millis(2_499)),
            560 * MB,
            false,
            now
        ));
        assert!(!is_hot_trim_staggered(
            Some(now - Duration::from_millis(2_500)),
            560 * MB,
            false,
            now
        ));
        // Minimized mode never staggers so tray minimize trims everything immediately
        assert!(!is_hot_trim_staggered(
            Some(now - Duration::from_millis(100)),
            150 * MB,
            true,
            now
        ));

        // 4) hot_floor_ws is preserved up to 185 MB and yields above 185 MB so Spotify never bloats!
        let floor = Some(40 * MB);
        let expected_tab = 40 * MB + COLD_DRIFT_TAB_BYTES; // 48 MB
        assert_eq!(
            effective_hot_threshold(TrimTier::Tier3ActiveTab, false, floor, 160 * MB, false),
            expected_tab
        );
        assert_eq!(
            effective_hot_threshold(TrimTier::Tier3ActiveTab, false, floor, 186 * MB, false),
            CAP_TAB_THRESHOLD_BYTES
        );

        // 5) recommended_tick_interval() is ALWAYS >= 1000 ms across EVERY state!
        let gov_tick = MemoryGovernor::new();
        gov_tick.state.lock().unwrap().last_total_priv_ws = 130 * MB;
        assert!(gov_tick.recommended_tick_interval() >= Duration::from_millis(1000));
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(3000));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 140 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(3000));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 160 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(1200));
        gov_tick.state.lock().unwrap().last_total_priv_ws = 190 * MB;
        assert_eq!(gov_tick.recommended_tick_interval(), Duration::from_millis(1000));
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
        // Trims Parent > 24 MB, GPU > 14 MB, ActiveTab > 40 MB, Utility > 512 KB
        assert!(should_skip_startup_trim(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            24 * MB
        ));
        assert!(!should_skip_startup_trim(
            ProcessRole::Parent,
            TrimTier::Tier3Parent,
            120 * MB
        ));
        assert!(should_skip_startup_trim(
            ProcessRole::Gpu,
            TrimTier::Tier2Gpu,
            14 * MB
        ));
        assert!(!should_skip_startup_trim(
            ProcessRole::Gpu,
            TrimTier::Tier2Gpu,
            64 * MB
        ));
        assert!(should_skip_startup_trim(
            ProcessRole::Tab,
            TrimTier::Tier3ActiveTab,
            40 * MB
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
}
