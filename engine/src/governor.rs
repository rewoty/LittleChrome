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

use crate::classifier::{enumerate_processes, ProcessRole};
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
pub const TIER1_THRESHOLD_BYTES: u64 = 1536 * 1024; // 1.5 MB
pub const TIER1_MAX_FAULTS_PER_SEC: f64 = 120.0;
pub const TIER1_COOLDOWN_SECS: u64 = 9;
pub const TIER1_SPIKE_MIN_SECS: u64 = 3;
pub const TIER1_SPIKE_GROWTH_BYTES: u64 = 6 * MB;
pub const TIER1_SPIKE_MAX_FAULTS_PER_SEC: f64 = 60.0;

pub const TIER2_GPU_THRESHOLD_BYTES: u64 = 10 * MB;
pub const TIER2_GPU_MAX_FAULTS_PER_SEC: f64 = 250.0;
pub const TIER2_GPU_COOLDOWN_SECS: u64 = 45;
pub const TIER2_SPIKE_MIN_SECS: u64 = 6;
pub const TIER2_SPIKE_GROWTH_BYTES: u64 = 40 * MB;
pub const TIER2_SPIKE_MIN_PRIV_WS_BYTES: u64 = 40 * MB;
pub const TIER2_SPIKE_MAX_FAULTS_PER_SEC: f64 = 120.0;

pub const TIER3_ACTIVE_TAB_THRESHOLD_BYTES: u64 = 105 * MB;
pub const TIER3_PARENT_THRESHOLD_BYTES: u64 = 45 * MB;
pub const TIER3_SETTLE_DELTA_BYTES: u64 = 10 * MB;
pub const TIER3_MAX_FAULTS_PER_SEC: f64 = 400.0;
pub const TIER3_INITIAL_COOLDOWN_SECS: u64 = 45;
pub const TIER3_THRASH_FAULTS_PER_SEC: f64 = 1500.0;
pub const TIER3_THRASH_REBOUND_RATIO: f64 = 0.85;
pub const TIER3_SPIKE_MIN_SECS: u64 = 9;
pub const TIER3_SPIKE_GROWTH_BYTES: u64 = 80 * MB;
pub const TIER3_SPIKE_MAX_DELTA_BYTES: u64 = 12 * MB;
pub const TIER3_SPIKE_MAX_FAULTS_PER_SEC: f64 = 400.0;

pub const LATE_GC_MIN_SECS: u64 = 3;
pub const LATE_GC_MAX_SECS: u64 = 10;
pub const LATE_GC_DISARM_SECS: u64 = 12;
pub const LATE_GC_COMMIT_DROP_BYTES: u64 = 8 * MB;
pub const LATE_GC_MAX_FAULTS_PER_SEC: f64 = 300.0;

pub const FOCUS_REGAIN_GRACE_SECS: u64 = 3;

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
    pub processes: Vec<ProcMemInfo>,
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
    pub scanned: usize,
    pub prioritized: usize,
    pub trimmed_tier1: usize,
    pub trimmed_tier2: usize,
    pub trimmed_tier3: usize,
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

#[derive(Debug, Clone)]
struct PidHistory {
    last_fault_count: u32,
    last_sample_at: Instant,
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
    history: HashMap<u32, PidHistory>,
}

/// Вычисляет следующую ступень экспоненциального отката cooldown для Tier 3:
/// `45s -> 90s -> 180s -> 300s`.
pub(crate) fn next_thrash_cooldown_secs(current: u64) -> u64 {
    match current {
        0..=44 => 45,
        45..=89 => 90,
        90..=179 => 180,
        _ => 300,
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

/// Проверяет срабатывание одноразового Post-Purge Late Commit-Drop Catchup
/// (когда асинхронный GC/CC в дочернем процессе завершился через 3–10с после purge и уронил commit > 8 МБ).
pub(crate) fn evaluate_late_gc_catchup(
    armed: bool,
    since_trim_secs: Option<u64>,
    commit_at_trim: Option<u64>,
    cur_commit_bytes: u64,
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
            if prev_commit.saturating_sub(cur_commit_bytes) > LATE_GC_COMMIT_DROP_BYTES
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

/// Решение о мягком trim для Tier 1 (обычный 9с cooldown ИЛИ рост-спайк bypass >= 3с и +6 МБ).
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

/// Решение о мягком trim для Tier 2 GPU (45с cooldown ИЛИ пост-гидрационный спайк >= 6с и +40 МБ).
pub(crate) fn should_trim_tier2(
    focus_grace: bool,
    cur_priv_ws: u64,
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
        && settle_ticks >= 1
        && since_trim_secs.map_or(true, |s| s >= TIER2_GPU_COOLDOWN_SECS);
    if normal_ok {
        return true;
    }
    let spike_bypass = since_trim_secs.map_or(false, |s| s >= TIER2_SPIKE_MIN_SECS)
        && ws_after_trim.map_or(false, |w| cur_priv_ws > w.saturating_add(TIER2_SPIKE_GROWTH_BYTES))
        && cur_priv_ws > TIER2_SPIKE_MIN_PRIV_WS_BYTES
        && faults_per_sec < TIER2_SPIKE_MAX_FAULTS_PER_SEC;
    spike_bypass
}

/// Решение о мягком trim для Tier 3 (сохраняет Thrash Circuit-Breaker 45..300с для обычных отскоков,
/// но обходит cooldown для свежего пост-гидрационного скачка > +80 МБ через >= 9с).
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trim_tier3(
    focus_grace: bool,
    cur_priv_ws: u64,
    threshold_bytes: u64,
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
    let normal_ok = cur_priv_ws > threshold_bytes
        && settle_ticks >= 2
        && since_trim_secs.map_or(true, |s| s >= eff_cooldown_secs);
    if normal_ok {
        return true;
    }
    let spike_bypass = since_trim_secs.map_or(false, |s| s >= TIER3_SPIKE_MIN_SECS)
        && ws_after_trim.map_or(false, |w| cur_priv_ws > w.saturating_add(TIER3_SPIKE_GROWTH_BYTES))
        && delta_ws_bytes < TIER3_SPIKE_MAX_DELTA_BYTES
        && faults_per_sec < TIER3_SPIKE_MAX_FAULTS_PER_SEC
        && settle_ticks >= 1;
    spike_bypass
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
            // Пока контекст ещё не пришёл от bootstrap.js, считаем вкладки активными (безопасный режим)
            let context_uninitialized = ctx.parent_pid.is_none() && ctx.active_tab_pid.is_none();
            if is_active || is_audible || context_uninitialized {
                // Фокус-зависимый приоритет памяти, но НИКОГДА EcoQoS на активной/звучащей вкладке!
                let mem_priority = if ctx.focused {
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
            mem_priority: MEMORY_PRIORITY_BELOW_NORMAL,
            eco_qos: false,
            tier: TrimTier::Tier2Gpu,
        },
        ProcessRole::Socket => ProcessPolicy {
            mem_priority: MEMORY_PRIORITY_BELOW_NORMAL,
            eco_qos: false,
            tier: TrimTier::Protected,
        },
        ProcessRole::Parent => ProcessPolicy {
            mem_priority: if ctx.focused {
                MEMORY_PRIORITY_NORMAL
            } else {
                MEMORY_PRIORITY_BELOW_NORMAL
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
                history: HashMap::new(),
            })),
        }
    }

    /// Обновляет контекст активного окна/вкладок/перетаскивания от `littlechrome-bootstrap.js`.
    /// При переходе `focused: false -> true` включает 3-секундный grace-период для Tier 2 / Tier 3.
    pub fn update_context(&self, mut next: BrowserContext) {
        if let Ok(mut guard) = self.state.lock() {
            let was_focused = guard.context.focused;
            if next.extension_pids.is_empty() && next.parent_pid == guard.context.parent_pid {
                next.extension_pids = guard.context.extension_pids.clone();
            }
            if !was_focused && next.focused {
                guard.last_focus_gain_at = Some(Instant::now());
            }
            guard.context = next;
        }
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
        #[cfg(not(target_os = "windows"))]
        {
            return EngineMemorySnapshot {
                ok: false,
                engine: ENGINE_NAME,
                process_count: 0,
                private_ws_bytes: 0,
                working_set_bytes: 0,
                commit_bytes: 0,
                processes: Vec::new(),
            };
        }

        #[cfg(target_os = "windows")]
        {
            let ctx = self.context_snapshot();
            let classified = enumerate_processes(ctx.parent_pid, &ctx.extension_pids);
            let faults_map: HashMap<u32, f64> = self
                .state
                .lock()
                .map(|g| {
                    g.history
                        .iter()
                        .map(|(&pid, h)| (pid, h.faults_per_sec))
                        .collect()
                })
                .unwrap_or_default();

            let mut procs = Vec::new();
            let mut total_priv_ws = 0u64;
            let mut total_ws = 0u64;
            let mut total_commit = 0u64;

            for cp in classified {
                if !cp.role.is_gecko() {
                    continue;
                }
                if let Some(m) = read_process_memory(cp.pid) {
                    total_priv_ws = total_priv_ws.saturating_add(m.private_ws_bytes);
                    total_ws = total_ws.saturating_add(m.working_set_bytes);
                    total_commit = total_commit.saturating_add(m.commit_bytes);
                    let fps = faults_map.get(&cp.pid).copied().unwrap_or(0.0);
                    procs.push(ProcMemInfo {
                        pid: cp.pid,
                        ppid: cp.ppid,
                        role: cp.role,
                        sub_role: cp.sub_role,
                        is_parent: cp.role == ProcessRole::Parent,
                        private_ws_bytes: m.private_ws_bytes,
                        ws_bytes: m.working_set_bytes,
                        commit_bytes: m.commit_bytes,
                        page_fault_count: m.page_fault_count,
                        faults_per_sec: (fps * 10.0).round() / 10.0,
                    });
                }
            }

            EngineMemorySnapshot {
                ok: true,
                engine: ENGINE_NAME,
                process_count: procs.len(),
                private_ws_bytes: total_priv_ws,
                working_set_bytes: total_ws,
                commit_bytes: total_commit,
                processes: procs,
            }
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

            let classified = enumerate_processes(ctx.parent_pid, &ctx.extension_pids);
            let now = Instant::now();
            let alive_pids: HashSet<u32> = classified.iter().map(|c| c.pid).collect();

            // (pid, policy, apply_mem_prio, apply_eco_qos, do_trim)
            let mut actions: Vec<(u32, ProcessPolicy, bool, bool, bool)> = Vec::new();

            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(_) => return report,
            };

            guard.history.retain(|pid, _| alive_pids.contains(pid));

            if guard.context.dragging {
                report.skipped_dragging = true;
                return report;
            }
            let live_ctx = guard.context.clone();
            let focus_grace = is_in_focus_grace(guard.last_focus_gain_at, now);
            report.focus_grace_active = focus_grace;

            for cp in &classified {
                let Some(metrics) = read_process_memory(cp.pid) else {
                    continue;
                };
                report.scanned += 1;

                let policy = resolve_policy(cp.pid, cp.role, &live_ctx);
                let hist = guard
                    .history
                    .entry(cp.pid)
                    .or_insert_with(|| PidHistory::new(now, metrics));

                let dt_secs = now.duration_since(hist.last_sample_at).as_secs_f64();
                let mut delta_ws = 0u64;
                if dt_secs >= 0.5 {
                    let dfaults = metrics.page_fault_count.wrapping_sub(hist.last_fault_count);
                    hist.faults_per_sec = (dfaults as f64) / dt_secs;
                    delta_ws = metrics.private_ws_bytes.abs_diff(hist.last_private_ws);
                    hist.last_fault_count = metrics.page_fault_count;
                    hist.last_sample_at = now;
                    hist.last_private_ws = metrics.private_ws_bytes;
                    hist.sample_count = hist.sample_count.saturating_add(1);
                }

                // Проверка Thrash Circuit-Breaker для Tier 3 после недавнего trim
                if hist.pending_thrash_check {
                    if let (Some(trim_at), Some(ws_before)) = (hist.last_trim_at, hist.ws_before_trim)
                    {
                        let since_trim = now.duration_since(trim_at).as_secs();
                        if hist.faults_per_sec > TIER3_THRASH_FAULTS_PER_SEC {
                            hist.cooldown_secs = next_thrash_cooldown_secs(hist.cooldown_secs);
                            hist.pending_thrash_check = false;
                            report.thrash_backoffs += 1;
                        } else if since_trim >= 10 {
                            let rebound_limit =
                                (ws_before as f64 * TIER3_THRASH_REBOUND_RATIO) as u64;
                            if metrics.private_ws_bytes > rebound_limit {
                                hist.cooldown_secs = next_thrash_cooldown_secs(hist.cooldown_secs);
                                report.thrash_backoffs += 1;
                            } else {
                                hist.cooldown_secs = TIER3_INITIAL_COOLDOWN_SECS;
                            }
                            hist.pending_thrash_check = false;
                        }
                    } else {
                        hist.pending_thrash_check = false;
                    }
                }

                let need_mem_prio = hist.applied_mem_priority != Some(policy.mem_priority);
                let need_eco_qos = hist.applied_eco_qos != Some(policy.eco_qos);

                // Post-Purge Late Commit-Drop Catchup (догоняющий trim после позднего GC/CC)
                let mut do_trim = false;
                let since_trim_secs = hist.last_trim_at.map(|t| now.duration_since(t).as_secs());
                match evaluate_late_gc_catchup(
                    hist.late_gc_catchup_armed,
                    since_trim_secs,
                    hist.commit_at_trim,
                    metrics.commit_bytes,
                    hist.faults_per_sec,
                ) {
                    LateCatchupDecision::Trigger => {
                        do_trim = true;
                        hist.late_gc_catchup_armed = false;
                        hist.last_trim_at = Some(now);
                        hist.commit_at_trim = Some(metrics.commit_bytes);
                        report.trimmed_late_catchup += 1;
                    }
                    LateCatchupDecision::Disarm => {
                        hist.late_gc_catchup_armed = false;
                    }
                    LateCatchupDecision::Wait => {}
                }

                // Принимаем решение о мягком trim по уровням (Tier 1 / Tier 2 / Tier 3)
                if !do_trim && hist.sample_count >= 1 {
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
                        TrimTier::Tier2Gpu => {
                            if metrics.private_ws_bytes > TIER2_GPU_THRESHOLD_BYTES
                                && hist.faults_per_sec < TIER2_GPU_MAX_FAULTS_PER_SEC
                            {
                                hist.settle_ticks = hist.settle_ticks.saturating_add(1);
                            } else {
                                hist.settle_ticks = 0;
                            }
                            if should_trim_tier2(
                                focus_grace,
                                metrics.private_ws_bytes,
                                hist.faults_per_sec,
                                hist.settle_ticks,
                                since_trim_secs,
                                hist.ws_after_trim,
                            ) {
                                do_trim = true;
                                hist.last_trim_at = Some(now);
                                hist.cooldown_secs = TIER2_GPU_COOLDOWN_SECS;
                                hist.settle_ticks = 0;
                                report.trimmed_tier2 += 1;
                            }
                        }
                        TrimTier::Tier3ActiveTab | TrimTier::Tier3Parent => {
                            let threshold = if policy.tier == TrimTier::Tier3ActiveTab {
                                TIER3_ACTIVE_TAB_THRESHOLD_BYTES
                            } else {
                                TIER3_PARENT_THRESHOLD_BYTES
                            };
                            hist.settle_ticks = update_tier3_settle_ticks(
                                hist.settle_ticks,
                                metrics.private_ws_bytes,
                                threshold,
                                delta_ws,
                                hist.faults_per_sec,
                            );
                            let eff_cooldown = if hist.cooldown_secs == 0 {
                                TIER3_INITIAL_COOLDOWN_SECS
                            } else {
                                hist.cooldown_secs
                            };
                            if should_trim_tier3(
                                focus_grace,
                                metrics.private_ws_bytes,
                                threshold,
                                delta_ws,
                                hist.faults_per_sec,
                                hist.settle_ticks,
                                since_trim_secs,
                                eff_cooldown,
                                hist.ws_after_trim,
                            ) {
                                do_trim = true;
                                hist.ws_before_trim = Some(metrics.private_ws_bytes);
                                hist.last_trim_at = Some(now);
                                if hist.cooldown_secs == 0 {
                                    hist.cooldown_secs = TIER3_INITIAL_COOLDOWN_SECS;
                                }
                                hist.pending_thrash_check = true;
                                hist.settle_ticks = 0;
                                report.trimmed_tier3 += 1;
                            }
                        }
                        TrimTier::Protected => {
                            hist.settle_ticks = 0;
                        }
                    }
                }

                if need_mem_prio || need_eco_qos || do_trim {
                    actions.push((cp.pid, policy, need_mem_prio, need_eco_qos, do_trim));
                }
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
                    for (pid, prio, eco, post_trim) in applied_updates {
                        if let Some(h) = guard.history.get_mut(&pid) {
                            if let Some(p) = prio {
                                h.applied_mem_priority = Some(p);
                            }
                            if let Some(e) = eco {
                                h.applied_eco_qos = Some(e);
                            }
                            if let Some(m_after) = post_trim {
                                h.ws_after_trim = Some(m_after.private_ws_bytes);
                                h.last_private_ws = m_after.private_ws_bytes;
                                h.last_fault_count = m_after.page_fault_count;
                                h.last_sample_at = Instant::now();
                            }
                        }
                    }
                }
            }

            // Мягко держим сам процесс vault-server компактным (VERY_LOW + EcoQoS + trim если > 1.5 МБ)
            win_os::keep_current_process_lean();

            report
        }
    }

    /// Явная очистка памяти (для кнопки Memory Saver, post-load shed и автоочистки).
    /// После trim взводит `late_gc_catchup_armed` для дочерних процессов на случай позднего падения commit.
    pub fn purge(&self, include_all: bool, exclude_pids: &[u32]) -> EnginePurgeResult {
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (include_all, exclude_pids);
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
            let classified = enumerate_processes(ctx.parent_pid, &ctx.extension_pids);
            let excluded: HashSet<u32> = exclude_pids.iter().copied().collect();
            let now = Instant::now();

            let mut before_priv_ws = 0u64;
            let mut after_priv_ws = 0u64;
            let mut before_ws = 0u64;
            let mut after_ws = 0u64;
            let mut trimmed = 0usize;
            let mut prioritized = 0usize;
            let mut catchup_records: Vec<(u32, ProcessMemoryMetrics, ProcessPolicy, bool, bool)> =
                Vec::new();

            for cp in classified {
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

                // В режиме "background" не трогаем Parent и GMP (Widevine DRM)
                if !include_all && matches!(cp.role, ProcessRole::Parent | ProcessRole::Gmp) {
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
                    catchup_records.push((cp.pid, m_after, policy, ok_prio, ok_eco));
                }
            }

            if !catchup_records.is_empty() {
                if let Ok(mut guard) = self.state.lock() {
                    for (pid, m_after, policy, ok_prio, ok_eco) in catchup_records {
                        let hist = guard
                            .history
                            .entry(pid)
                            .or_insert_with(|| PidHistory::new(now, m_after));
                        hist.last_trim_at = Some(now);
                        hist.ws_after_trim = Some(m_after.private_ws_bytes);
                        hist.commit_at_trim = Some(m_after.commit_bytes);
                        hist.late_gc_catchup_armed = true;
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

            win_os::trim_current_process_now();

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

#[cfg(target_os = "windows")]
mod win_os {
    use super::{MEMORY_PRIORITY_VERY_LOW, TIER1_THRESHOLD_BYTES};
    use crate::metrics::read_process_memory_by_handle;
    use std::ffi::c_void;

    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_SET_INFORMATION: u32 = 0x0200;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    // PROCESS_INFORMATION_CLASS
    const PROCESS_MEMORY_PRIORITY: i32 = 0;
    const PROCESS_POWER_THROTTLING: i32 = 4;

    const PROCESS_POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
    const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;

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

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn K32EmptyWorkingSet(h_proc: *mut c_void) -> i32;
        fn SetProcessWorkingSetSize(h_proc: *mut c_void, min_size: usize, max_size: usize) -> i32;
        fn SetProcessInformation(
            h_proc: *mut c_void,
            info_class: i32,
            info: *const c_void,
            info_size: u32,
        ) -> i32;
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

    /// Мягкий сброс неактивных страниц Working Set (БЕЗ QUOTA_LIMITS_HARDWS_MAX_ENABLE!).
    unsafe fn empty_ws_soft(h: *mut c_void) -> bool {
        if K32EmptyWorkingSet(h) != 0 {
            true
        } else {
            SetProcessWorkingSetSize(h, usize::MAX, usize::MAX) != 0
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
            let _ = set_mem_priority(cur, MEMORY_PRIORITY_VERY_LOW);
            let _ = set_eco_qos(cur, true);
            if let Some(m) = read_process_memory_by_handle(cur) {
                if m.private_ws_bytes > TIER1_THRESHOLD_BYTES {
                    let _ = empty_ws_soft(cur);
                }
            }
        }
    }

    pub(crate) fn trim_current_process_now() {
        unsafe {
            let cur = GetCurrentProcess();
            let _ = set_mem_priority(cur, MEMORY_PRIORITY_VERY_LOW);
            let _ = set_eco_qos(cur, true);
            let _ = empty_ws_soft(cur);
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
        assert_eq!(TIER1_COOLDOWN_SECS, 9);
        assert_eq!(TIER2_GPU_THRESHOLD_BYTES, 10 * MB);
        assert_eq!(TIER2_GPU_COOLDOWN_SECS, 45);
        assert_eq!(TIER3_ACTIVE_TAB_THRESHOLD_BYTES, 105 * MB);
        assert_eq!(TIER3_PARENT_THRESHOLD_BYTES, 45 * MB);
    }

    #[test]
    fn test_growth_spike_cooldown_bypass_all_tiers() {
        // Tier 1: normal cooldown 9s; bypass at >= 3s if growth > 6 MB and faults < 60/s
        assert!(!should_trim_tier1(5 * MB, 20.0, Some(5), Some(1 * MB))); // growth 4 MB <= 6 MB, still in 9s cooldown
        assert!(should_trim_tier1(5 * MB, 20.0, Some(9), Some(1 * MB))); // 9s elapsed -> normal trim
        assert!(should_trim_tier1(8 * MB, 30.0, Some(3), Some(1 * MB))); // +7 MB > 6 MB at 3s -> bypass!
        assert!(!should_trim_tier1(8 * MB, 75.0, Some(3), Some(1 * MB))); // faults >= 60 -> no bypass
        assert!(!should_trim_tier1(8 * MB, 30.0, Some(2), Some(1 * MB))); // < 3s -> no bypass

        // Tier 2 (GPU): normal cooldown 45s; bypass at >= 6s if growth > 40 MB, priv > 40 MB, faults < 120/s, !focus_grace
        assert!(!should_trim_tier2(false, 25 * MB, 40.0, 1, Some(10), Some(10 * MB))); // +15 MB, still in 45s cooldown
        assert!(should_trim_tier2(false, 25 * MB, 40.0, 1, Some(45), Some(10 * MB))); // 45s elapsed -> normal trim
        assert!(should_trim_tier2(false, 52 * MB, 80.0, 0, Some(6), Some(10 * MB))); // +42 MB > 40 MB at 6s -> bypass!
        assert!(!should_trim_tier2(true, 52 * MB, 80.0, 1, Some(6), Some(10 * MB))); // focus_grace blocks GPU bypass
        assert!(!should_trim_tier2(false, 52 * MB, 130.0, 1, Some(6), Some(10 * MB))); // faults >= 120 blocks bypass

        // Tier 3 (Tab / Parent): normal Thrash Circuit-Breaker (e.g. 90s/180s) stays intact for normal rebounds (<= 80 MB),
        // while a fresh post-hydration burst (> +80 MB, >= 9s, delta < 12 MB, faults < 400, settle >= 1, !focus_grace) bypasses!
        let tab_thresh = TIER3_ACTIVE_TAB_THRESHOLD_BYTES;
        // Normal rebound: 60 MB -> 115 MB (+55 MB <= 80 MB) during 90s backed-off cooldown -> MUST stay blocked!
        assert!(!should_trim_tier3(
            false,
            115 * MB,
            tab_thresh,
            3 * MB,
            120.0,
            2,
            Some(30),
            90,
            Some(60 * MB),
        ));
        // Same rebound once 90s cooldown expires -> allowed
        assert!(should_trim_tier3(
            false,
            115 * MB,
            tab_thresh,
            3 * MB,
            120.0,
            2,
            Some(90),
            90,
            Some(60 * MB),
        ));
        // Fresh post-hydration burst: 60 MB -> 150 MB (+90 MB > 80 MB) at 9s -> BYPASSES 180s cooldown!
        assert!(should_trim_tier3(
            false,
            150 * MB,
            tab_thresh,
            11 * MB,
            250.0,
            1,
            Some(9),
            180,
            Some(60 * MB),
        ));
        // Blocked by focus_grace, or delta >= 12 MB, or since < 9s, or settle_ticks == 0
        assert!(!should_trim_tier3(
            true,
            150 * MB,
            tab_thresh,
            5 * MB,
            100.0,
            1,
            Some(9),
            180,
            Some(60 * MB),
        ));
        assert!(!should_trim_tier3(
            false,
            150 * MB,
            tab_thresh,
            14 * MB,
            100.0,
            1,
            Some(9),
            180,
            Some(60 * MB),
        ));
        assert!(!should_trim_tier3(
            false,
            150 * MB,
            tab_thresh,
            5 * MB,
            100.0,
            1,
            Some(8),
            180,
            Some(60 * MB),
        ));
        assert!(!should_trim_tier3(
            false,
            150 * MB,
            tab_thresh,
            5 * MB,
            100.0,
            0,
            Some(9),
            180,
            Some(60 * MB),
        ));
    }

    #[test]
    fn test_thrash_cooldown_exponential_backoff() {
        assert_eq!(next_thrash_cooldown_secs(0), 45);
        assert_eq!(next_thrash_cooldown_secs(45), 90);
        assert_eq!(next_thrash_cooldown_secs(90), 180);
        assert_eq!(next_thrash_cooldown_secs(180), 300);
        assert_eq!(next_thrash_cooldown_secs(300), 300);
    }

    #[test]
    fn test_tier3_leaky_bucket_settle_ticks() {
        let threshold = TIER3_ACTIVE_TAB_THRESHOLD_BYTES;
        // Stable above threshold increments settle ticks
        let t1 = update_tier3_settle_ticks(0, threshold + 5 * MB, threshold, 2 * MB, 120.0);
        assert_eq!(t1, 1);
        let t2 = update_tier3_settle_ticks(t1, threshold + 5 * MB, threshold, 3 * MB, 200.0);
        assert_eq!(t2, 2);

        // Transient fault spike above threshold decrements by 1 (leaky bucket), NOT hard reset to 0
        let t3 = update_tier3_settle_ticks(t2, threshold + 5 * MB, threshold, 2 * MB, 650.0);
        assert_eq!(t3, 1);

        // Transient WS delta spike above threshold also decrements by 1
        let t4 = update_tier3_settle_ticks(t3, threshold + 20 * MB, threshold, 15 * MB, 100.0);
        assert_eq!(t4, 0);

        // Dropping at or below threshold hard-resets to 0
        let t5 = update_tier3_settle_ticks(2, threshold, threshold, 1 * MB, 10.0);
        assert_eq!(t5, 0);
    }

    #[test]
    fn test_late_gc_catchup_logic() {
        // Before 3s window -> wait
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(2), Some(200 * MB), 150 * MB, 50.0),
            LateCatchupDecision::Wait
        );
        // Inside 3..=10s window, commit dropped > 8 MB, faults < 300/s -> trigger
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(5), Some(200 * MB), 185 * MB, 120.0),
            LateCatchupDecision::Trigger
        );
        // Inside 3..=10s window, commit drop too small (<= 8 MB) -> wait
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(6), Some(200 * MB), 194 * MB, 50.0),
            LateCatchupDecision::Wait
        );
        // Inside 3..=10s window, faults too high (>= 300/s) -> wait
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(6), Some(200 * MB), 160 * MB, 350.0),
            LateCatchupDecision::Wait
        );
        // After 12s -> disarm
        assert_eq!(
            evaluate_late_gc_catchup(true, Some(13), Some(200 * MB), 199 * MB, 10.0),
            LateCatchupDecision::Disarm
        );
        // Disarmed -> wait
        assert_eq!(
            evaluate_late_gc_catchup(false, Some(5), Some(200 * MB), 100 * MB, 10.0),
            LateCatchupDecision::Wait
        );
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

        // Focused ActiveTab & AudibleTab -> MEDIUM (3) + EcoQoS OFF
        let active_f = resolve_policy(200, ProcessRole::Tab, &focused_ctx);
        assert_eq!(active_f.mem_priority, MEMORY_PRIORITY_MEDIUM);
        assert!(!active_f.eco_qos);
        assert_eq!(active_f.tier, TrimTier::Tier3ActiveTab);

        let audible_f = resolve_policy(201, ProcessRole::Tab, &focused_ctx);
        assert_eq!(audible_f.mem_priority, MEMORY_PRIORITY_MEDIUM);
        assert!(!audible_f.eco_qos);

        // Focused Parent -> NORMAL (5) + EcoQoS OFF
        let parent_f = resolve_policy(100, ProcessRole::Parent, &focused_ctx);
        assert_eq!(parent_f.mem_priority, MEMORY_PRIORITY_NORMAL);
        assert!(!parent_f.eco_qos);
        assert_eq!(parent_f.tier, TrimTier::Tier3Parent);

        // Unfocused context: ActiveTab -> LOW (2) + EcoQoS OFF, Parent -> BELOW_NORMAL (4) + EcoQoS OFF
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
        assert_eq!(parent_u.mem_priority, MEMORY_PRIORITY_BELOW_NORMAL);
        assert!(!parent_u.eco_qos);

        // GPU -> BELOW_NORMAL (4) + EcoQoS OFF + Tier2Gpu
        let gpu = resolve_policy(150, ProcessRole::Gpu, &unfocused_ctx);
        assert_eq!(gpu.mem_priority, MEMORY_PRIORITY_BELOW_NORMAL);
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
}
