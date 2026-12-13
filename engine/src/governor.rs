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
//!   `QUOTA_LIMITS_HARDWS_MAX_ENABLE`!), Post-Purge Late Commit-Drop Catchup,
//!   leaky-bucket `settle_ticks` и Thrash Circuit-Breaker (`45s -> 90s -> 180s -> 300s`).

use crate::classifier::{enumerate_processes_cached, CachedPidMeta, ProcessRole};
use crate::metrics::{read_process_memory, ProcessMemoryMetrics};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const ENGINE_NAME: &str = "littlechrome-rust-engine";

// Точные константы Win32 MEMORY_PRIORITY_* (processthreadsapi.h)
pub const MEMORY_PRIORITY_VERY_LOW: u32 = 1;
pub const MEMORY_PRIORITY_LOW: u32 = 2;
pub const MEMORY_PRIORITY_MEDIUM: u32 = 3;
pub const MEMORY_PRIORITY_BELOW_NORMAL: u32 = 4;
pub const MEMORY_PRIORITY_NORMAL: u32 = 5;

const MB: u64 = 1024 * 1024;
pub const TIER1_THRESHOLD_BYTES: u64 = 384 * 1024; // 384 KB
pub const TIER1_MAX_FAULTS_PER_SEC: f64 = 120.0;
pub const TIER1_COOLDOWN_SECS: u64 = 6;
pub const TIER1_SPIKE_MIN_SECS: u64 = 3;
pub const TIER1_SPIKE_GROWTH_BYTES: u64 = 4 * MB;
pub const TIER1_SPIKE_MAX_FAULTS_PER_SEC: f64 = 60.0;

pub const TIER2_GPU_THRESHOLD_BYTES: u64 = 8 * MB;
pub const TIER2_GPU_SETTLE_DELTA_BYTES: u64 = 4 * MB;
pub const TIER2_GPU_MAX_FAULTS_PER_SEC: f64 = 300.0;
pub const TIER2_GPU_COOLDOWN_SECS: u64 = 45;
pub const TIER2_SPIKE_MIN_SECS: u64 = 6;
pub const TIER2_SPIKE_GROWTH_BYTES: u64 = 24 * MB;
pub const TIER2_SPIKE_MIN_PRIV_WS_BYTES: u64 = 28 * MB;
pub const TIER2_SPIKE_MAX_FAULTS_PER_SEC: f64 = 300.0;
pub const TIER2_GPU_EMERGENCY_BYTES: u64 = 75 * MB;

pub const EMERGENCY_MIN_SECS: u64 = 12;
pub const EMERGENCY_MAX_FAULTS_PER_SEC: f64 = 700.0;
pub const EMERGENCY_MAX_DELTA_BYTES: u64 = 16 * MB;

pub const TIER3_ACTIVE_TAB_THRESHOLD_BYTES: u64 = 40 * MB;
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
pub const TIER3_TAB_EMERGENCY_BYTES: u64 = 140 * MB;
pub const TIER3_PARENT_EMERGENCY_BYTES: u64 = 75 * MB;

pub const LATE_GC_MIN_SECS: u64 = 3;
pub const LATE_GC_MAX_SECS: u64 = 15;
pub const LATE_GC_DISARM_SECS: u64 = 18;
pub const LATE_GC_COMMIT_DROP_BYTES: u64 = 16 * MB;
pub const LATE_GC_MAX_FAULTS_PER_SEC: f64 = 250.0;
pub const LATE_GC_PARENT_ARM_MIN_BYTES: u64 = 45 * MB;

pub const POST_LOAD_RECENT_TRIM_SECS: u64 = 10;
pub const POST_LOAD_TAB_THRESHOLD_BYTES: u64 = 16 * MB;
pub const POST_LOAD_PARENT_THRESHOLD_BYTES: u64 = 20 * MB;
pub const POST_LOAD_GPU_THRESHOLD_BYTES: u64 = 8 * MB;
pub const FOCUS_REGAIN_GRACE_SECS: u64 = 3;

// Защита от инпут-лага на 165 Гц: не вызываем K32EmptyWorkingSet на активных Parent/Tab/GPU
// в течение 750 мс после любого движения мыши, клика, прокрутки или нажатия клавиши
// (кроме аварийного потолка > 148 МБ или спайка при разворачивании из трея > 118 МБ).
pub const ACTIVE_INPUT_GRACE_MS: u64 = 750;
pub const ACTIVE_INPUT_EMERGENCY_CAP_BYTES: u64 = 148 * MB;

// Сбалансированный жёсткий потолок суммарного Private WS браузера:
// достаточно «воздуха» для плавных 165 Гц и быстрой загрузки картинок, но строго <= v1.1.1 (112 МБ).
pub const TOTAL_BROWSER_CAP_BYTES: u64 = 104 * MB;
pub const TOTAL_BROWSER_SPIKE_CAP_BYTES: u64 = 118 * MB;
pub const TOTAL_BROWSER_HARD_SPIKE_BYTES: u64 = 134 * MB;
pub const TOTAL_BROWSER_MINIMIZED_CAP_BYTES: u64 = 28 * MB;
pub const TOTAL_BROWSER_FAST_POLL_BYTES: u64 = 90 * MB;
pub const CAP_COOLDOWN_MS: u64 = 700;
pub const CAP_TIER3_MILD_COOLDOWN_MS: u64 = 2500;
pub const CAP_RESTORE_COOLDOWN_MS: u64 = 240;
pub const CAP_SPIKE_COOLDOWN_MS: u64 = 140;
pub const CAP_HARD_SPIKE_COOLDOWN_MS: u64 = 70;
pub const CAP_STOP_TARGET_BYTES: u64 = 76 * MB;
pub const CAP_MINIMIZED_STOP_TARGET_BYTES: u64 = 20 * MB;
pub const SETTLE_TICK_MIN_INTERVAL_MS: u64 = 1500;
const TOPOLOGY_CACHE_TICK_TTL_MS: u64 = 750;
const TOPOLOGY_CACHE_SCAN_TTL_MS: u64 = 1500;
const SNAPSHOT_CACHE_TTL_MS: u64 = 250;
const SELF_TRIM_INTERVAL_SECS: u64 = 10;
pub const RESTORE_WATCH_SECS: u64 = 10;
pub const POST_CAP_VIGILANCE_SECS: u64 = 8;
pub const CAP_GPU_THRESHOLD_BYTES: u64 = 14 * MB;
pub const CAP_PARENT_THRESHOLD_BYTES: u64 = 24 * MB;
pub const CAP_TAB_THRESHOLD_BYTES: u64 = 42 * MB;
pub const CAP_BG_THRESHOLD_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeMode {
    All,
    Background,
    PostLoad,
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

#[derive(Debug, Clone)]
struct PidHistory {
    last_fault_count: u32,
    last_sample_at: Instant,
    last_settle_at: Instant,
    last_private_ws: u64,
    faults_per_sec: f64,
    sample_count: u32,
    last_trim_at: Option<Instant>,
    cooldown_secs: u64,
    ws_before_trim: Option<u64>,
    ws_after_trim: Option<u64>,
    commit_at_trim: Option<u64>,
    late_gc_catchup_armed: bool,
    pending_thrash_check: bool,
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
            faults_per_sec: 0.0,
            sample_count: 0,
            last_trim_at: None,
            cooldown_secs: 0,
            ws_before_trim: None,
            ws_after_trim: None,
            commit_at_trim: None,
            late_gc_catchup_armed: false,
            pending_thrash_check: false,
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
    last_cap_trim_at: Option<Instant>,
    last_total_priv_ws: u64,
    history: HashMap<u32, PidHistory>,
    last_classified: Vec<crate::classifier::ClassifiedProcess>,
    last_classified_at: Option<Instant>,
    last_classified_parent: Option<u32>,
    last_classified_ext_len: usize,
    last_snapshot: Option<(Instant, EngineMemorySnapshot)>,
    last_self_trim_at: Option<Instant>,
}

/// Вычисляет следующую ступень экспоненциального отката cooldown для Tier 3:
/// `30s -> 60s -> 120s -> 240s`.
pub(crate) fn next_thrash_cooldown_secs(current: u64) -> u64 {
    match current {
        0..=29 => 30,
        30..=59 => 60,
        60..=119 => 120,
        _ => 240,
    }
}

/// Оценка Thrash Circuit-Breaker для Tier 3 после недавнего trim:
/// - в первые 0..5с после `K32EmptyWorkingSet` мягкие re-faults — это норма, поэтому
///   проверка `faults_per_sec > 1800` активна ТОЛЬКО при `since_trim >= 6`;
/// - при `since_trim >= 10` проверяется отскок `> 85%` от `ws_before`.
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

/// Порог Private WS конкретного процесса при срабатывании общего потолка браузера (> 135 МБ).
pub(crate) fn cap_threshold_bytes(tier: TrimTier) -> u64 {
    match tier {
        TrimTier::Tier1Background => CAP_BG_THRESHOLD_BYTES,
        TrimTier::Tier2Gpu => CAP_GPU_THRESHOLD_BYTES,
        TrimTier::Tier3Parent => CAP_PARENT_THRESHOLD_BYTES,
        TrimTier::Tier3ActiveTab => CAP_TAB_THRESHOLD_BYTES,
        TrimTier::Protected => u64::MAX,
    }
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

/// Ранг «холодности» уровня для бюджетируемого cap-guard (от холодных к горячим):
/// `Tier1Background (0) -> Tier2Gpu (1) -> Tier3ActiveTab/Tier3Parent (2)`.
pub(crate) fn cap_tier_coldness_rank(tier: TrimTier) -> u8 {
    match tier {
        TrimTier::Tier1Background => 0,
        TrimTier::Tier2Gpu => 1,
        TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent => 2,
        TrimTier::Protected => 3,
    }
}

/// Отбирает кандидатов для cap-guard в порядке от холодных к горячим (`Tier1 -> Tier2 -> Tier3`,
/// внутри уровня — по убыванию `private_ws_bytes`) с бюджетом остановки `cap_stop_target`
/// (`90 МБ` обычно / `58 МБ` в трее), чтобы не сбрасывать одновременно Parent и ActiveTab.
pub(crate) fn select_cap_guard_victims(
    candidates: &[(u32, TrimTier, u64)],
    total_gecko_priv_ws: u64,
    minimized: bool,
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
    } else {
        CAP_STOP_TARGET_BYTES
    };
    let hard_emergency = total_gecko_priv_ws > TOTAL_BROWSER_HARD_SPIKE_BYTES;
    let mut projected_total = total_gecko_priv_ws;
    let mut selected = HashSet::with_capacity(ordered.len());

    for (pid, tier, priv_ws) in ordered {
        let allow = match tier {
            TrimTier::Tier1Background => true,
            TrimTier::Tier2Gpu | TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent => {
                hard_emergency || projected_total > cap_stop_target
            }
            TrimTier::Protected => false,
        };
        if allow {
            selected.insert(pid);
            let est_saved = (priv_ws.saturating_mul(65)) / 100;
            projected_total = projected_total.saturating_sub(est_saved);
        }
    }

    selected
}

/// Защита от инпут-лага: пока пользователь активно двигает мышью, печатает или скроллит
/// (`idle_ms < 750 мс`), НЕ трогаем горячие `Parent` / `ActiveTab` / `GPU` (если нет
/// аварийного спайка > 148 МБ или спайка > 118 МБ при разворачивании из трея).
pub(crate) fn is_protected_during_active_input(
    tier: TrimTier,
    total_priv_ws: u64,
    user_active_input: bool,
    in_restore_watch: bool,
) -> bool {
    if !user_active_input {
        return false;
    }
    if matches!(tier, TrimTier::Tier1Background) {
        return false;
    }
    if in_restore_watch && total_priv_ws > TOTAL_BROWSER_SPIKE_CAP_BYTES {
        return false;
    }
    if total_priv_ws > ACTIVE_INPUT_EMERGENCY_CAP_BYTES {
        return false;
    }
    true
}

/// Решение о немедленном мягком trim при превышении суммарного потолка браузера (> 104 МБ):
/// обходит `focus_grace` и блокировки по `faults_per_sec`/`delta_ws`, но НИКОГДА не трогает
/// `Protected` (Widevine DRM / Socket) и масштабирует cooldown по скорости спайка:
/// - `70 мс` при жёстком спайке > 136 МБ,
/// - `140 мс` при спайке > 124 МБ,
/// - `240 мс` в окне разворачивания из трея,
/// - `700 мс` для `Tier1Background` / `Tier2Gpu`,
/// - `1800 мс` для `Tier3Parent` / `Tier3ActiveTab` при мягком превышении (<= 124 МБ вне restore_watch).
pub(crate) fn should_trim_for_total_cap(
    total_priv_ws: u64,
    tier: TrimTier,
    cur_priv_ws: u64,
    since_trim_ms: Option<u64>,
    in_restore_watch: bool,
) -> bool {
    if total_priv_ws <= TOTAL_BROWSER_CAP_BYTES || tier == TrimTier::Protected {
        return false;
    }
    if cur_priv_ws <= cap_threshold_bytes(tier) {
        return false;
    }
    let min_ms = if total_priv_ws > TOTAL_BROWSER_HARD_SPIKE_BYTES {
        CAP_HARD_SPIKE_COOLDOWN_MS
    } else if total_priv_ws > TOTAL_BROWSER_SPIKE_CAP_BYTES {
        CAP_SPIKE_COOLDOWN_MS
    } else if in_restore_watch {
        CAP_RESTORE_COOLDOWN_MS
    } else if matches!(tier, TrimTier::Tier3Parent | TrimTier::Tier3ActiveTab) {
        CAP_TIER3_MILD_COOLDOWN_MS
    } else {
        CAP_COOLDOWN_MS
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
/// - обычный режим: > 8 МБ, 45с cooldown, 2 стабильных тика (leaky-bucket), faults < 300/с;
/// - спайк-обход: >= 6с, +24 МБ после trim, > 28 МБ, faults < 300/с;
/// - аварийный обход: > 75 МБ, delta < 16 МБ, faults < 700/с, >= 12с с прошлого trim.
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trim_tier2(
    focus_grace: bool,
    cur_priv_ws: u64,
    delta_ws_bytes: u64,
    faults_per_sec: f64,
    settle_ticks: u32,
    since_trim_secs: Option<u64>,
    ws_after_trim: Option<u64>,
) -> bool {
    if focus_grace {
        return false;
    }
    let normal_ok = cur_priv_ws > TIER2_GPU_THRESHOLD_BYTES
        && faults_per_sec < TIER2_GPU_MAX_FAULTS_PER_SEC
        && settle_ticks >= 2
        && since_trim_secs.map_or(true, |s| s >= TIER2_GPU_COOLDOWN_SECS);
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

/// Определяет политику памяти, EcoQoS и уровень адаптивного trim по роли и контексту браузера.
pub(crate) fn resolve_policy(
    pid: u32,
    role: ProcessRole,
    ctx: &BrowserContext,
) -> ProcessPolicy {
    match role {
        ProcessRole::Utility
        | ProcessRole::Extension
        | ProcessRole::Launcher
        | ProcessRole::RustHelper => ProcessPolicy {
            mem_priority: MEMORY_PRIORITY_VERY_LOW,
            eco_qos: true,
            tier: TrimTier::Tier1Background,
        },
        ProcessRole::Tab => {
            let is_active = ctx.active_tab_pid == Some(pid);
            let is_audible = ctx.audible_pids.contains(&pid);
            // Если активный PID ещё не определён (старт, about:home или переключение процесса при навигации)
            // и окно активно в фокусе, НЕ загоняем единственный контент-процесс в EcoQoS + Tier1Background!
            let foreground_unknown = ctx.active_tab_pid.is_none()
                && (ctx.parent_pid.is_none() || (ctx.focused && !ctx.minimized));
            if is_active || is_audible || foreground_unknown {
                // Полный приоритет памяти в фокусе (ноль page-fault инпут-лага на 165 Гц!),
                // и НИКОГДА EcoQoS на активной/звучащей/загружающейся вкладке!
                let mem_priority = if ctx.focused && !ctx.minimized {
                    MEMORY_PRIORITY_NORMAL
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
            } else {
                MEMORY_PRIORITY_LOW
            },
            eco_qos: false,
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
                last_cap_trim_at: None,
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

    /// Обновляет контекст активного окна/вкладок/перетаскивания от `littlechrome-bootstrap.js`.
    /// Возвращает `true`, если нужно немедленно разбудить цикл губернатора (разворачивание из трея или сворачивание).
    pub fn update_context(&self, mut next: BrowserContext) -> bool {
        let mut wake_now = false;
        if let Ok(mut guard) = self.state.lock() {
            let was_focused = guard.context.focused;
            let was_minimized = guard.context.minimized;
            if next.extension_pids.is_empty() && next.parent_pid == guard.context.parent_pid {
                next.extension_pids = guard.context.extension_pids.clone();
            }
            let restored = (was_minimized && !next.minimized) || next.just_restored;
            let invalidate_caches = next.parent_pid != guard.context.parent_pid
                || next.active_tab_pid != guard.context.active_tab_pid
                || next.extension_pids != guard.context.extension_pids
                || restored;
            let now = Instant::now();
            if restored {
                guard.last_restore_at = Some(now);
                // При разворачивании из трея не блокируем cap-защиту focus_grace!
                guard.last_focus_gain_at = None;
                wake_now = true;
            } else if !was_focused && next.focused && !next.minimized {
                guard.last_focus_gain_at = Some(now);
            }
            if !was_minimized && next.minimized {
                wake_now = true;
            }
            if invalidate_caches {
                guard.last_classified_at = None;
                guard.last_snapshot = None;
            }
            next.just_restored = false;
            guard.context = next;
        }
        wake_now
    }

    /// Адаптивный интервал следующего тика:
    /// - 60 мс в течение 10с после разворачивания из трея, 8с после срабатывания потолка,
    ///   ИЛИ при суммарном Private WS > 112 МБ (режет всплеск 500 МБ/с до 150 МБ!);
    /// - 250 мс если суммарный Private WS > 95 МБ;
    /// - 2000 мс в спокойном состоянии (околонулевой CPU).
    pub fn recommended_tick_interval(&self) -> Duration {
        let now = Instant::now();
        if let Ok(guard) = self.state.lock() {
            let in_restore = is_in_restore_watch(guard.last_restore_at, now);
            #[cfg(target_os = "windows")]
            let active_input = !guard.context.minimized
                && guard.context.focused
                && win_os::user_idle_ms() < ACTIVE_INPUT_GRACE_MS;
            #[cfg(not(target_os = "windows"))]
            let active_input = false;

            if in_restore
                || guard.last_total_priv_ws > ACTIVE_INPUT_EMERGENCY_CAP_BYTES
            {
                return Duration::from_millis(60);
            }
            if active_input {
                // Во время активного движения мыши/печати не будим губернатор каждые 60 мс
                return Duration::from_millis(350);
            }
            if is_in_post_cap_vigilance(guard.last_cap_trim_at, now)
                || guard.last_total_priv_ws > TOTAL_BROWSER_CAP_BYTES
            {
                return Duration::from_millis(60);
            }
            if guard.last_total_priv_ws > TOTAL_BROWSER_FAST_POLL_BYTES {
                return Duration::from_millis(250);
            }
        }
        Duration::from_secs(2)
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
            let ctx = self.context_snapshot();
            if ctx.dragging {
                report.skipped_dragging = true;
                return report;
            }

            let (classified, measured) = self.measure_with_topology_cache(
                &ctx,
                Duration::from_millis(TOPOLOGY_CACHE_TICK_TTL_MS),
                false,
            );
            let now = Instant::now();
            let self_pid = std::process::id();
            let alive_pids: HashSet<u32> = classified.iter().map(|c| c.pid).collect();

            // Суммируем Private WS всех живых процессов Gecko до принятия решений
            let mut total_gecko_priv_ws = 0u64;
            for &(idx, metrics) in &measured {
                if classified[idx].role.is_gecko() {
                    total_gecko_priv_ws =
                        total_gecko_priv_ws.saturating_add(metrics.private_ws_bytes);
                }
            }

            // (pid, policy, apply_mem_prio, apply_eco_qos, do_trim)
            let mut actions: Vec<(u32, ProcessPolicy, bool, bool, bool)> = Vec::new();

            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(_) => return report,
            };

            guard.history.retain(|pid, _| alive_pids.contains(pid));
            guard.last_total_priv_ws = total_gecko_priv_ws;

            if guard.context.dragging {
                report.skipped_dragging = true;
                return report;
            }
            let live_ctx = guard.context.clone();
            let in_restore_watch = is_in_restore_watch(guard.last_restore_at, now);
            let user_active_input = !live_ctx.minimized
                && live_ctx.focused
                && win_os::user_idle_ms() < ACTIVE_INPUT_GRACE_MS;
            let effective_cap = if live_ctx.minimized {
                TOTAL_BROWSER_MINIMIZED_CAP_BYTES
            } else {
                TOTAL_BROWSER_CAP_BYTES
            };
            let cap_guard_active = total_gecko_priv_ws > effective_cap;
            let focus_grace =
                !cap_guard_active && !live_ctx.minimized && is_in_focus_grace(guard.last_focus_gain_at, now);
            report.focus_grace_active = focus_grace;
            report.cap_guard_active = cap_guard_active;

            // Tier-first бюджетируемый отбор жертв для cap-guard: Tier1 -> Tier2 -> Tier3,
            // с защитой от инпут-лага при активном вводе пользователя (`GetLastInputInfo`).
            let cap_victims: HashSet<u32> = if cap_guard_active {
                let effective_total_for_cap = if live_ctx.minimized {
                    total_gecko_priv_ws.max(TOTAL_BROWSER_CAP_BYTES + 1)
                } else {
                    total_gecko_priv_ws
                };
                let mut cap_candidates: Vec<(u32, TrimTier, u64)> = Vec::new();
                for &(idx, metrics) in &measured {
                    let cp = &classified[idx];
                    if !cp.role.is_gecko() || cp.pid == self_pid {
                        continue;
                    }
                    let policy = resolve_policy(cp.pid, cp.role, &live_ctx);
                    if is_protected_during_active_input(
                        policy.tier,
                        total_gecko_priv_ws,
                        user_active_input,
                        in_restore_watch,
                    ) {
                        continue;
                    }
                    let since_trim_ms = guard
                        .history
                        .get(&cp.pid)
                        .and_then(|h| h.last_trim_at)
                        .map(|t| now.duration_since(t).as_millis() as u64);
                    if should_trim_for_total_cap(
                        effective_total_for_cap,
                        policy.tier,
                        metrics.private_ws_bytes,
                        since_trim_ms,
                        in_restore_watch,
                    ) {
                        cap_candidates.push((cp.pid, policy.tier, metrics.private_ws_bytes));
                    }
                }
                select_cap_guard_victims(&cap_candidates, total_gecko_priv_ws, live_ctx.minimized)
            } else {
                HashSet::new()
            };

            for &(idx, metrics) in &measured {
                let cp = &classified[idx];
                report.scanned += 1;

                let policy = resolve_policy(cp.pid, cp.role, &live_ctx);
                let hist = guard
                    .history
                    .entry(cp.pid)
                    .or_insert_with(|| PidHistory::new(now, metrics));

                let dt_secs = now.duration_since(hist.last_sample_at).as_secs_f64();
                let sample_updated = dt_secs >= 0.5;
                let mut delta_ws = 0u64;
                if sample_updated {
                    let dfaults = metrics.page_fault_count.wrapping_sub(hist.last_fault_count);
                    hist.faults_per_sec = (dfaults as f64) / dt_secs;
                    delta_ws = metrics.private_ws_bytes.abs_diff(hist.last_private_ws);
                    hist.last_fault_count = metrics.page_fault_count;
                    hist.last_sample_at = now;
                    hist.last_private_ws = metrics.private_ws_bytes;
                    hist.sample_count = hist.sample_count.saturating_add(1);
                }

                // Проверка Thrash Circuit-Breaker для Tier 3 после недавнего trim (высокие faults только при since_trim >= 6с!)
                if sample_updated && hist.pending_thrash_check {
                    if let (Some(trim_at), Some(ws_before)) = (hist.last_trim_at, hist.ws_before_trim)
                    {
                        let since_trim = now.duration_since(trim_at).as_secs();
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

                let need_mem_prio = hist.applied_mem_priority != Some(policy.mem_priority);
                let need_eco_qos = hist.applied_eco_qos != Some(policy.eco_qos);

                // Жёсткий потолок браузера (> 112 МБ): режет всплеск в порядке Tier1 -> Tier2 -> Tier3
                // с бюджетом остановки, не затрагивая Widevine DRM (ProcessRole::Gmp) и Socket.
                let mut do_trim = false;
                let since_trim_ms = hist
                    .last_trim_at
                    .map(|t| now.duration_since(t).as_millis() as u64);
                let since_trim_secs = since_trim_ms.map(|ms| ms / 1000);

                if cap_guard_active && cap_victims.contains(&cp.pid) {
                    do_trim = true;
                    hist.ws_before_trim = Some(metrics.private_ws_bytes);
                    hist.commit_at_trim = Some(metrics.commit_bytes);
                    hist.late_gc_catchup_armed =
                        should_arm_late_gc(cp.role, metrics.private_ws_bytes);
                    hist.last_trim_at = Some(now);
                    hist.last_settle_at = now;
                    hist.pending_thrash_check = false;
                    hist.settle_ticks = 0;
                    report.trimmed_cap += 1;
                }

                // Post-Purge / Post-Tier3 Late Commit-Drop Catchup (догоняющий trim после позднего GC/CC)
                if !do_trim
                    && !focus_grace
                    && sample_updated
                    && cp.pid != self_pid
                    && !is_protected_during_active_input(
                        policy.tier,
                        total_gecko_priv_ws,
                        user_active_input,
                        in_restore_watch,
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
                // Tier 1 работает на полной скорости (в т.ч. 60мс), а Tier 2 / Tier 3 — только при
                // реальном обновлении сэмпла (`dt_secs >= 0.5`) и шаге `settle_ticks` >= 1500 мс.
                if !do_trim && hist.sample_count >= 1 && cp.pid != self_pid {
                    match policy.tier {
                        TrimTier::Tier1Background => {
                            if should_trim_tier1(
                                metrics.private_ws_bytes,
                                hist.faults_per_sec,
                                since_trim_secs,
                                hist.ws_after_trim,
                            ) {
                                do_trim = true;
                                hist.last_trim_at = Some(now);
                                hist.cooldown_secs = TIER1_COOLDOWN_SECS;
                                report.trimmed_tier1 += 1;
                            }
                        }
                        TrimTier::Tier2Gpu if sample_updated && !user_active_input => {
                            if can_advance_settle_ticks(sample_updated, hist.last_settle_at, now) {
                                hist.settle_ticks = update_tier2_settle_ticks(
                                    hist.settle_ticks,
                                    metrics.private_ws_bytes,
                                    delta_ws,
                                    hist.faults_per_sec,
                                );
                                hist.last_settle_at = now;
                            }
                            if should_trim_tier2(
                                focus_grace,
                                metrics.private_ws_bytes,
                                delta_ws,
                                hist.faults_per_sec,
                                hist.settle_ticks,
                                since_trim_secs,
                                hist.ws_after_trim,
                            ) {
                                do_trim = true;
                                hist.ws_before_trim = Some(metrics.private_ws_bytes);
                                hist.commit_at_trim = Some(metrics.commit_bytes);
                                hist.late_gc_catchup_armed =
                                    should_arm_late_gc(cp.role, metrics.private_ws_bytes);
                                hist.last_trim_at = Some(now);
                                hist.last_settle_at = now;
                                hist.cooldown_secs = TIER2_GPU_COOLDOWN_SECS;
                                hist.settle_ticks = 0;
                                report.trimmed_tier2 += 1;
                            }
                        }
                        TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                            if sample_updated && !user_active_input =>
                        {
                            let threshold = effective_tier3_threshold(
                                policy.tier,
                                delta_ws,
                                hist.faults_per_sec,
                            );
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
                    actions.push((cp.pid, policy, need_mem_prio, need_eco_qos, do_trim));
                }
            }

            if report.trimmed_cap > 0 {
                guard.last_cap_trim_at = Some(now);
            }

            let trimmed_any = report.trimmed_cap > 0
                || report.trimmed_tier1 > 0
                || report.trimmed_tier2 > 0
                || report.trimmed_tier3 > 0
                || report.trimmed_late_catchup > 0;
            if trimmed_any {
                guard.last_snapshot = None;
            } else {
                let mut procs = Vec::with_capacity(measured.len());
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
                    let fps = guard
                        .history
                        .get(&cp.pid)
                        .map(|h| h.faults_per_sec)
                        .unwrap_or(0.0);
                    procs.push(ProcMemInfo {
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
                guard.last_snapshot = Some((
                    now,
                    EngineMemorySnapshot {
                        ok: true,
                        engine: ENGINE_NAME,
                        process_count: proc_count,
                        private_ws_bytes: total_gecko_priv_ws,
                        working_set_bytes: total_ws,
                        commit_bytes: total_commit,
                        processes: Some(procs),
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
            let mut applied_updates: Vec<(u32, Option<u32>, Option<bool>, Option<ProcessMemoryMetrics>)> =
                Vec::new();
            for (pid, policy, need_mem_prio, need_eco_qos, do_trim) in actions {
                if do_trim && self.context_snapshot().dragging {
                    break;
                }
                let (ok_prio, ok_eco, _ok_trim, post_trim_metrics) = win_os::apply_process_controls(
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

            // Мягко держим сам процесс vault-server компактным не чаще 1 раза в 10с (исключает 16x/с self-thrash в 60мс режиме)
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
            let ctx = self.context_snapshot();
            let classified = self.enumerate_cached(&ctx);
            let excluded: HashSet<u32> = exclude_pids.iter().copied().collect();
            let now = Instant::now();

            // Снимок времён последнего trim для координации режима `PostLoad` с 3с тиком губернатора
            let recent_trim_map: HashMap<u32, u64> = if mode == PurgeMode::PostLoad {
                self.state
                    .lock()
                    .map(|g| {
                        g.history
                            .iter()
                            .filter_map(|(&pid, h)| {
                                h.last_trim_at
                                    .map(|t| (pid, now.duration_since(t).as_secs()))
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                HashMap::new()
            };

            let mut before_priv_ws = 0u64;
            let mut after_priv_ws = 0u64;
            let mut before_ws = 0u64;
            let mut after_ws = 0u64;
            let mut trimmed = 0usize;
            let mut prioritized = 0usize;
            let mut catchup_records: Vec<(
                u32,
                ProcessRole,
                ProcessMemoryMetrics,
                ProcessMemoryMetrics,
                ProcessPolicy,
                bool,
                bool,
            )> = Vec::new();

            for cp in &classified {
                let policy = resolve_policy(cp.pid, cp.role, &ctx);

                if !cp.role.is_gecko() {
                    let _ = win_os::apply_process_controls(
                        cp.pid,
                        Some(policy.mem_priority),
                        Some(policy.eco_qos),
                        true,
                    );
                    continue;
                }

                if excluded.contains(&cp.pid) {
                    continue;
                }

                let Some(m_before) = read_process_memory(cp.pid) else {
                    continue;
                };
                before_priv_ws = before_priv_ws.saturating_add(m_before.private_ws_bytes);
                before_ws = before_ws.saturating_add(m_before.working_set_bytes);

                let skip_trim = match mode {
                    PurgeMode::All => matches!(cp.role, ProcessRole::Gmp),
                    PurgeMode::Background => {
                        matches!(cp.role, ProcessRole::Parent | ProcessRole::Gmp)
                    }
                    PurgeMode::TrayMinimize => {
                        matches!(cp.role, ProcessRole::Gmp | ProcessRole::Socket)
                    }
                    PurgeMode::TrayRestore => {
                        if policy.tier == TrimTier::Protected {
                            true
                        } else {
                            m_before.private_ws_bytes <= cap_threshold_bytes(policy.tier)
                        }
                    }
                    PurgeMode::PostLoad => {
                        if policy.tier == TrimTier::Protected {
                            true
                        } else {
                            let is_tier2_or_3 = matches!(
                                policy.tier,
                                TrimTier::Tier2Gpu
                                    | TrimTier::Tier3ActiveTab
                                    | TrimTier::Tier3Parent
                            );
                            let user_active_now = !ctx.minimized
                                && ctx.focused
                                && win_os::user_idle_ms() < ACTIVE_INPUT_GRACE_MS;
                            let threshold = post_load_threshold_bytes(policy.tier);
                            let emergency = tier_emergency_bytes(policy.tier);
                            let above_threshold = m_before.private_ws_bytes > threshold;
                            let recently_trimmed = is_tier2_or_3
                                && recent_trim_map
                                    .get(&cp.pid)
                                    .map_or(false, |&s| s < POST_LOAD_RECENT_TRIM_SECS)
                                && m_before.private_ws_bytes <= emergency;
                            let defer_for_input = is_tier2_or_3
                                && user_active_now
                                && m_before.private_ws_bytes <= emergency;
                            !above_threshold || recently_trimmed || defer_for_input
                        }
                    }
                };

                if skip_trim {
                    after_priv_ws = after_priv_ws.saturating_add(m_before.private_ws_bytes);
                    after_ws = after_ws.saturating_add(m_before.working_set_bytes);
                    continue;
                }

                let (ok_prio, ok_eco, ok_trim, post_trim_metrics) = win_os::apply_process_controls(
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
                        let is_tier3 = matches!(
                            policy.tier,
                            TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent
                        );
                        hist.pending_thrash_check = is_tier3
                            && !matches!(
                                mode,
                                PurgeMode::PostLoad
                                    | PurgeMode::TrayMinimize
                                    | PurgeMode::TrayRestore
                            );
                        if is_tier3 && hist.cooldown_secs == 0 {
                            hist.cooldown_secs = TIER3_INITIAL_COOLDOWN_SECS;
                        }
                        hist.settle_ticks = 0;
                        hist.last_settle_at = now;
                        hist.last_private_ws = m_after.private_ws_bytes;
                        hist.last_fault_count = m_after.page_fault_count;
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
                guard.last_total_priv_ws = after_priv_ws;
                guard.last_snapshot = None;
                guard.last_classified = classified;
                guard.last_classified_at = Some(now);
                guard.last_classified_parent = ctx.parent_pid;
                guard.last_classified_ext_len = ctx.extension_pids.len();
                if matches!(mode, PurgeMode::TrayRestore) && trimmed > 0 {
                    guard.last_cap_trim_at = Some(now);
                }
            }

            let _ = win_os::trim_current_process_now();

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
/// и выставляет `MEMORY_PRIORITY_VERY_LOW` + EcoQoS. Никогда не ставит жёсткие квоты памяти.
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
    use super::{MEMORY_PRIORITY_VERY_LOW, TIER1_THRESHOLD_BYTES};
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

    /// Мягкий сброс неактивных страниц Working Set (БЕЗ QUOTA_LIMITS_HARDWS_MAX_ENABLE — `flags = 0`!).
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
            let _ = set_eco_qos(cur, true);
        }
    }

    pub(crate) fn apply_process_controls(
        pid: u32,
        mem_priority: Option<u32>,
        eco_qos: Option<bool>,
        do_trim: bool,
    ) -> (bool, bool, bool, Option<crate::metrics::ProcessMemoryMetrics>) {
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
                if m.private_ws_bytes > TIER1_THRESHOLD_BYTES {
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

        assert_eq!(TIER1_THRESHOLD_BYTES, 384 * 1024);
        assert_eq!(TIER1_COOLDOWN_SECS, 6);
        assert_eq!(TIER2_GPU_THRESHOLD_BYTES, 8 * MB);
        assert_eq!(TIER2_GPU_COOLDOWN_SECS, 45);
        assert_eq!(TIER2_GPU_EMERGENCY_BYTES, 75 * MB);
        assert_eq!(TIER3_ACTIVE_TAB_THRESHOLD_BYTES, 40 * MB);
        assert_eq!(TIER3_IDLE_TAB_THRESHOLD_BYTES, 18 * MB);
        assert_eq!(TIER3_PARENT_THRESHOLD_BYTES, 24 * MB);
        assert_eq!(TIER3_TAB_EMERGENCY_BYTES, 140 * MB);
        assert_eq!(TIER3_PARENT_EMERGENCY_BYTES, 75 * MB);
        assert_eq!(LATE_GC_COMMIT_DROP_BYTES, 16 * MB);
        assert_eq!(POST_LOAD_RECENT_TRIM_SECS, 10);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier3ActiveTab), 16 * MB);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier3Parent), 20 * MB);
        assert_eq!(post_load_threshold_bytes(TrimTier::Tier2Gpu), 8 * MB);
    }

    #[test]
    fn test_growth_spike_cooldown_bypass_and_emergency_all_tiers() {
        // Tier 1: normal cooldown 6s, threshold 384 KB; bypass at >= 3s if growth > 4 MB and faults < 60/s
        assert!(should_trim_tier1(850 * 1024, 15.0, None, None));
        assert!(!should_trim_tier1(4 * MB, 20.0, Some(4), Some(1 * MB)));
        assert!(should_trim_tier1(4 * MB, 20.0, Some(6), Some(1 * MB)));
        assert!(should_trim_tier1(6 * MB, 30.0, Some(3), Some(1 * MB)));
        assert!(!should_trim_tier1(6 * MB, 75.0, Some(3), Some(1 * MB)));
        assert!(!should_trim_tier1(6 * MB, 30.0, Some(2), Some(1 * MB)));

        // Tier 2 (GPU): leaky-bucket settle ticks
        let g1 = update_tier2_settle_ticks(0, 20 * MB, 2 * MB, 120.0);
        assert_eq!(g1, 1);
        let g2 = update_tier2_settle_ticks(g1, 20 * MB, 2 * MB, 240.0);
        assert_eq!(g2, 2);
        let g3 = update_tier2_settle_ticks(g2, 20 * MB, 2 * MB, 450.0);
        assert_eq!(g3, 1);
        assert_eq!(update_tier2_settle_ticks(g3, 8 * MB, 1 * MB, 10.0), 0);

        // Tier 2 (GPU): normal cooldown 45s + settle_ticks >= 2; spike bypass; emergency bypass (> 75 MB, >= 12s, faults < 700)
        assert!(!should_trim_tier2(false, 20 * MB, 2 * MB, 100.0, 1, Some(45), Some(8 * MB)));
        assert!(!should_trim_tier2(false, 20 * MB, 2 * MB, 100.0, 2, Some(10), Some(8 * MB)));
        assert!(should_trim_tier2(false, 20 * MB, 2 * MB, 250.0, 2, Some(45), Some(8 * MB)));
        assert!(should_trim_tier2(false, 35 * MB, 2 * MB, 250.0, 0, Some(6), Some(8 * MB)));
        assert!(!should_trim_tier2(true, 90 * MB, 2 * MB, 100.0, 2, Some(15), Some(8 * MB)));
        assert!(should_trim_tier2(false, 80 * MB, 10 * MB, 550.0, 0, Some(12), Some(60 * MB)));
        assert!(!should_trim_tier2(false, 80 * MB, 10 * MB, 720.0, 0, Some(12), Some(60 * MB)));
        assert!(!should_trim_tier2(false, 80 * MB, 10 * MB, 550.0, 0, Some(11), Some(60 * MB)));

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
            90,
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
            Some(90),
            90,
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
            180,
            Some(60 * MB),
            Some(25 * MB),
        ));
        // Hydration emergency spike (> 140 MB, delta < 16 MB, faults < 700, >= 12s) bypasses 300s cooldown
        assert!(should_trim_tier3(
            false,
            180 * MB,
            tab_thresh,
            tab_emerg,
            12 * MB,
            620.0,
            0,
            Some(12),
            300,
            Some(170 * MB),
            Some(130 * MB),
        ));
        assert!(!should_trim_tier3(
            true,
            180 * MB,
            tab_thresh,
            tab_emerg,
            8 * MB,
            200.0,
            2,
            Some(15),
            300,
            Some(170 * MB),
            Some(130 * MB),
        ));
        assert!(!should_trim_tier3(
            false,
            180 * MB,
            tab_thresh,
            tab_emerg,
            18 * MB,
            200.0,
            0,
            Some(15),
            300,
            Some(170 * MB),
            Some(130 * MB),
        ));
        assert!(!should_trim_tier3(
            false,
            180 * MB,
            tab_thresh,
            tab_emerg,
            8 * MB,
            750.0,
            0,
            Some(15),
            300,
            Some(170 * MB),
            Some(130 * MB),
        ));
        assert!(!should_trim_tier3(
            false,
            180 * MB,
            tab_thresh,
            tab_emerg,
            8 * MB,
            200.0,
            0,
            Some(11),
            300,
            Some(170 * MB),
            Some(130 * MB),
        ));
    }

    #[test]
    fn test_thrash_cooldown_exponential_backoff_and_grace_guard() {
        assert_eq!(next_thrash_cooldown_secs(0), 30);
        assert_eq!(next_thrash_cooldown_secs(30), 60);
        assert_eq!(next_thrash_cooldown_secs(60), 120);
        assert_eq!(next_thrash_cooldown_secs(120), 240);
        assert_eq!(next_thrash_cooldown_secs(240), 240);

        // Normal 0..5s post-K32EmptyWorkingSet reload bursts MUST NOT false-trigger Thrash Backoff!
        assert_eq!(
            evaluate_thrash_check(3, 3200.0, 80 * MB, 45 * MB),
            ThrashCheckDecision::Wait
        );
        assert_eq!(
            evaluate_thrash_check(5, 2500.0, 80 * MB, 45 * MB),
            ThrashCheckDecision::Wait
        );
        // At >= 6s, sustained faults > 1800/s DO trigger Backoff
        assert_eq!(
            evaluate_thrash_check(6, 1850.0, 80 * MB, 45 * MB),
            ThrashCheckDecision::Backoff
        );
        // At >= 6s, moderate faults <= 1800/s wait until 10s rebound check
        assert_eq!(
            evaluate_thrash_check(6, 1200.0, 80 * MB, 45 * MB),
            ThrashCheckDecision::Wait
        );
        // At >= 10s, rebound > 85% triggers Backoff; staying low resets to normal cooldown
        assert_eq!(
            evaluate_thrash_check(10, 200.0, 100 * MB, 90 * MB),
            ThrashCheckDecision::Backoff
        );
        assert_eq!(
            evaluate_thrash_check(10, 200.0, 100 * MB, 55 * MB),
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
        assert!(!should_arm_late_gc(ProcessRole::Parent, 30 * MB));
        assert!(should_arm_late_gc(ProcessRole::Parent, 50 * MB));
        assert!(!should_arm_late_gc(ProcessRole::Utility, 10 * MB));

        assert_eq!(
            evaluate_late_gc_catchup(true, Some(2), Some(200 * MB), 150 * MB, 60 * MB, tab_thresh, 50.0),
            LateCatchupDecision::Wait
        );
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(12), Some(200 * MB), 180 * MB, 60 * MB, tab_thresh, 120.0),
            LateCatchupDecision::Trigger
        );
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(12), Some(200 * MB), 180 * MB, 30 * MB, tab_thresh, 120.0),
            LateCatchupDecision::Wait
        );
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(6), Some(200 * MB), 188 * MB, 60 * MB, tab_thresh, 50.0),
            LateCatchupDecision::Wait
        );
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(6), Some(200 * MB), 160 * MB, 60 * MB, tab_thresh, 260.0),
            LateCatchupDecision::Wait
        );
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(19), Some(200 * MB), 199 * MB, 60 * MB, tab_thresh, 10.0),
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
        assert_eq!(audible_u.mem_priority, MEMORY_PRIORITY_LOW);
        assert!(!audible_u.eco_qos);

        let parent_u = resolve_policy(100, ProcessRole::Parent, &unfocused_ctx);
        assert_eq!(parent_u.mem_priority, MEMORY_PRIORITY_MEDIUM);
        assert!(!parent_u.eco_qos);

        // Unfocused GPU -> LOW (2) + EcoQoS OFF + Tier2Gpu
        let gpu = resolve_policy(150, ProcessRole::Gpu, &unfocused_ctx);
        assert_eq!(gpu.mem_priority, MEMORY_PRIORITY_LOW);
        assert!(!gpu.eco_qos);
        assert_eq!(gpu.tier, TrimTier::Tier2Gpu);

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
        // Below 104 MB cap -> never cap-trims
        assert!(!should_trim_for_total_cap(
            100 * MB,
            TrimTier::Tier3ActiveTab,
            60 * MB,
            None,
            true
        ));
        // Protected (Widevine DRM / Socket) -> NEVER trimmed even at 500 MB!
        assert!(!should_trim_for_total_cap(
            500 * MB,
            TrimTier::Protected,
            200 * MB,
            None,
            true
        ));
        // Above 104 MB cap: GPU > 14 MB, Parent > 24 MB, Tab > 42 MB trim immediately!
        assert!(should_trim_for_total_cap(
            140 * MB,
            TrimTier::Tier2Gpu,
            16 * MB,
            None,
            true
        ));
        assert!(should_trim_for_total_cap(
            140 * MB,
            TrimTier::Tier3Parent,
            28 * MB,
            None,
            true
        ));
        assert!(should_trim_for_total_cap(
            140 * MB,
            TrimTier::Tier3ActiveTab,
            48 * MB,
            None,
            true
        ));
        // 70ms hard-spike (>134 MB), 140ms spike (>118 MB), 240ms restore watch, 700ms GPU / 2500ms Tier3 mild
        assert!(!should_trim_for_total_cap(
            140 * MB,
            TrimTier::Tier3ActiveTab,
            50 * MB,
            Some(50),
            true
        ));
        assert!(should_trim_for_total_cap(
            140 * MB,
            TrimTier::Tier3ActiveTab,
            50 * MB,
            Some(70),
            true
        ));
        assert!(!should_trim_for_total_cap(
            124 * MB,
            TrimTier::Tier3ActiveTab,
            50 * MB,
            Some(100),
            true
        ));
        assert!(should_trim_for_total_cap(
            124 * MB,
            TrimTier::Tier3ActiveTab,
            50 * MB,
            Some(140),
            true
        ));
        assert!(!should_trim_for_total_cap(
            110 * MB,
            TrimTier::Tier3ActiveTab,
            50 * MB,
            Some(180),
            true
        ));
        assert!(should_trim_for_total_cap(
            110 * MB,
            TrimTier::Tier3ActiveTab,
            50 * MB,
            Some(240),
            true
        ));
        assert!(!should_trim_for_total_cap(
            110 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(500),
            false
        ));
        assert!(should_trim_for_total_cap(
            110 * MB,
            TrimTier::Tier2Gpu,
            18 * MB,
            Some(700),
            false
        ));
        assert!(!should_trim_for_total_cap(
            110 * MB,
            TrimTier::Tier3ActiveTab,
            50 * MB,
            Some(1800),
            false
        ));
        assert!(!should_trim_for_total_cap(
            110 * MB,
            TrimTier::Tier3ActiveTab,
            50 * MB,
            Some(2499),
            false
        ));
        assert!(should_trim_for_total_cap(
            110 * MB,
            TrimTier::Tier3ActiveTab,
            50 * MB,
            Some(2500),
            false
        ));
        assert!(!should_trim_for_total_cap(
            110 * MB,
            TrimTier::Tier3Parent,
            30 * MB,
            Some(2499),
            false
        ));
        assert!(should_trim_for_total_cap(
            110 * MB,
            TrimTier::Tier3Parent,
            30 * MB,
            Some(2500),
            false
        ));

        // Active-input protection: guards Parent/Tab/GPU during input unless emergency > 148 MB or restore spike > 118 MB
        assert!(is_protected_during_active_input(
            TrimTier::Tier3Parent,
            120 * MB,
            true,
            false
        ));
        assert!(is_protected_during_active_input(
            TrimTier::Tier2Gpu,
            120 * MB,
            true,
            false
        ));
        assert!(!is_protected_during_active_input(
            TrimTier::Tier1Background,
            120 * MB,
            true,
            false
        ));
        assert!(!is_protected_during_active_input(
            TrimTier::Tier3ActiveTab,
            155 * MB,
            true,
            false
        ));
        assert!(!is_protected_during_active_input(
            TrimTier::Tier3ActiveTab,
            124 * MB,
            true,
            true
        ));
        assert!(!is_protected_during_active_input(
            TrimTier::Tier3Parent,
            120 * MB,
            false,
            false
        ));

        // Minimized -> Restored transition wakes governor & arms 60ms adaptive watch
        let gov = MemoryGovernor::new();
        assert!(gov.update_context(BrowserContext {
            focused: false,
            minimized: true,
            ..Default::default()
        }));
        assert_eq!(gov.recommended_tick_interval(), Duration::from_secs(2));
        assert!(gov.update_context(BrowserContext {
            focused: true,
            minimized: false,
            just_restored: true,
            ..Default::default()
        }));
        assert_eq!(gov.recommended_tick_interval(), Duration::from_millis(60));
    }

    #[test]
    fn test_tier_first_budgeted_cap_guard() {
        // Total = 112 MB (> 104 MB), not minimized (stop target = 76 MB):
        // Tier1 (10 MB) -> est_saved 6.5 MB -> projected 105.5 MB
        // Tier2 GPU (18 MB) -> est_saved 11.7 MB -> projected 93.8 MB (> 76 MB)
        // Tier3 ActiveTab (46 MB) -> est_saved 29.9 MB -> projected 63.9 MB (<= 76 MB)
        // Tier3 Parent (38 MB) -> SPARED! (no simultaneous Parent+ActiveTab wipe)
        let candidates = vec![
            (100, TrimTier::Tier3Parent, 38 * MB),
            (200, TrimTier::Tier3ActiveTab, 46 * MB),
            (300, TrimTier::Tier2Gpu, 18 * MB),
            (400, TrimTier::Tier1Background, 10 * MB),
            (500, TrimTier::Protected, 80 * MB),
        ];
        let victims = select_cap_guard_victims(&candidates, 112 * MB, false);
        assert!(victims.contains(&400), "Tier1Background always allowed");
        assert!(victims.contains(&300), "Tier2Gpu trimmed before Tier3");
        assert!(victims.contains(&200), "Largest Tier3 trimmed to reach <= 76 MB");
        assert!(
            !victims.contains(&100),
            "Second Tier3 process must be spared once projected_total <= 76 MB"
        );
        assert!(!victims.contains(&500), "Protected must never be selected");

        let bg_only = vec![
            (401, TrimTier::Tier1Background, 35 * MB),
            (402, TrimTier::Tier1Background, 20 * MB),
            (301, TrimTier::Tier2Gpu, 16 * MB),
        ];
        let bg_victims = select_cap_guard_victims(&bg_only, 108 * MB, false);
        assert!(bg_victims.contains(&401));
        assert!(bg_victims.contains(&402));
        assert!(!bg_victims.contains(&301));

        // Minimized mode uses stricter 20 MB stop target
        let min_candidates = vec![
            (100, TrimTier::Tier3Parent, 20 * MB),
            (200, TrimTier::Tier3ActiveTab, 18 * MB),
        ];
        let min_victims = select_cap_guard_victims(&min_candidates, 38 * MB, true);
        assert!(min_victims.contains(&100));
        assert!(min_victims.contains(&200));

        // Hard emergency (> 134 MB): trims all non-protected candidates
        let emerg_victims = select_cap_guard_victims(&candidates, 140 * MB, false);
        assert!(emerg_victims.contains(&400));
        assert!(emerg_victims.contains(&300));
        assert!(emerg_victims.contains(&200));
        assert!(emerg_victims.contains(&100));
        assert!(!emerg_victims.contains(&500));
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
}
