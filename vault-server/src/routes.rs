use crate::auth::{
    generate_session_token, hash_auth_secret, hash_session_token, normalize_email,
    verify_auth_secret,
};
use crate::db::{Database, DbError, UserRecord, VaultRecord};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use tokio::sync::{watch, Notify};
use uuid::Uuid;

const SESSION_TTL_DAYS: i64 = 365;
const MAX_CIPHERTEXT_LEN: usize = 16 * 1024 * 1024; // 16 MB
const COMMAND_QUEUE_CAP: usize = 32;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BrowserCommand {
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub arg: String,
}

#[derive(Debug, Default)]
struct BrowserCommandQueueInner {
    next_seq: u64,
    queue: VecDeque<BrowserCommand>,
}

#[derive(Clone, Default)]
pub struct BrowserCommandQueue {
    inner: Arc<std::sync::Mutex<BrowserCommandQueueInner>>,
    notify: Arc<Notify>,
}

impl BrowserCommandQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, action: impl Into<String>, arg: impl Into<String>) -> BrowserCommand {
        let cmd = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.next_seq = guard.next_seq.saturating_add(1);
            let cmd = BrowserCommand {
                seq: guard.next_seq,
                action: action.into(),
                arg: arg.into(),
            };
            if guard.queue.len() >= COMMAND_QUEUE_CAP {
                guard.queue.pop_front();
            }
            guard.queue.push_back(cmd.clone());
            cmd
        };
        self.notify.notify_waiters();
        cmd
    }

    pub fn latest_or_default(&self) -> BrowserCommand {
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        guard.queue.back().cloned().unwrap_or_default()
    }

    pub fn next_after(&self, known_seq: u64) -> Option<BrowserCommand> {
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let front = guard.queue.front()?;
        // If `known_seq` fell behind the bounded ring buffer, return the latest queued command.
        if front.seq > known_seq.saturating_add(1) {
            return guard.queue.back().cloned();
        }
        guard.queue.iter().find(|c| c.seq > known_seq).cloned()
    }

    pub fn notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.notify.notified()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalVaultSession {
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub key_b64: String,
    #[serde(default)]
    pub server_url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UrlbarTheme {
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub urlbar_bg: String,
    #[serde(default)]
    pub urlbar_border: String,
    #[serde(default)]
    pub urlbar_text: String,
    #[serde(default)]
    pub browser_theme: String,
}

#[derive(Debug, Clone)]
pub struct AutoCleanRuntimeState {
    pub config: engine::bootstrap_core::AutoCleanConfig,
    pub next_run_ms: u64,
    pub last_summary: String,
    pub persist_path: PathBuf,
}

impl AutoCleanRuntimeState {
    pub fn load(persist_path: PathBuf) -> Self {
        let config = std::fs::read_to_string(&persist_path)
            .ok()
            .and_then(|s| serde_json::from_str::<engine::bootstrap_core::AutoCleanConfig>(&s).ok())
            .map(|c| c.normalized())
            .unwrap_or_default();
        let next_run_ms = if config.enabled {
            now_epoch_ms().saturating_add(config.interval_seconds.saturating_mul(1000))
        } else {
            0
        };
        Self {
            config,
            next_run_ms,
            last_summary: String::new(),
            persist_path,
        }
    }

    pub fn save_config(&self) {
        if let Some(parent) = self.persist_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json_str) = serde_json::to_string_pretty(&self.config) {
            let _ = std::fs::write(&self.persist_path, json_str);
        }
    }
}

pub fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub const MONITOR_HZ_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Debug, Default, Clone)]
pub struct MonitorHzCache {
    pub hz: u32,
    pub parent_pid: Option<u32>,
    pub refreshed_at: Option<std::time::Instant>,
    pub refresh_count: u64,
}

#[derive(Clone)]
pub struct AppState {
    pub db: Database,
    pub theme_path: PathBuf,
    pub session_path: PathBuf,
    pub theme_tx: watch::Sender<UrlbarTheme>,
    pub _theme_rx: watch::Receiver<UrlbarTheme>,
    pub cmd_queue: BrowserCommandQueue,
    pub governor: engine::MemoryGovernor,
    pub governor_wake: Arc<Notify>,
    pub last_monitor_hz: Arc<AtomicU32>,
    pub monitor_hz_cache: Arc<std::sync::Mutex<MonitorHzCache>>,
    pub tor: crate::tor::TorManager,
    pub updater: crate::updater::UpdateManager,
    pub autoclean: Arc<std::sync::Mutex<AutoCleanRuntimeState>>,
    pub autoclean_wake: Arc<Notify>,
    pub translator: Arc<engine::translator::TranslateEngine>,
}

pub fn load_theme_from_disk(path: &std::path::Path) -> UrlbarTheme {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<UrlbarTheme>(&s).ok())
        .unwrap_or_default()
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
    message: String,
}

#[derive(Serialize)]
struct ConflictBody {
    error: String,
    message: String,
    latest: VaultRecord,
}

fn json_error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (
        status,
        Json(ErrorBody {
            error: code.to_string(),
            message: message.into(),
        }),
    )
        .into_response()
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let token = value.strip_prefix("Bearer ")?.trim();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

fn require_auth(state: &AppState, headers: &HeaderMap) -> Result<(UserRecord, String), Response> {
    let token = extract_bearer(headers).ok_or_else(|| {
        json_error(
            StatusCode::UNAUTHORIZED,
            "missing_token",
            "Требуется авторизация",
        )
    })?;
    let token_hash = hash_session_token(token);
    let user = state
        .db
        .find_user_by_session(&token_hash)
        .map_err(|_| json_error(StatusCode::INTERNAL_SERVER_ERROR, "db_error", "Ошибка БД"))?
        .ok_or_else(|| {
            json_error(
                StatusCode::UNAUTHORIZED,
                "invalid_session",
                "Сессия истекла или недействительна",
            )
        })?;
    Ok((user, token_hash))
}

pub async fn health() -> impl IntoResponse {
    Json(serde_json::json!({
        "status": "ok",
        "service": "littlechrome-vault",
        "version": env!("CARGO_PKG_VERSION")
    }))
}

#[derive(Deserialize)]
pub struct TrimMemoryRequest {
    pub pids: Vec<u32>,
}

/// Мягко возвращает ОС неиспользуемые страницы Working Set для процессов LittleChrome (только firefox.exe)
/// и возвращает точный объём освобождённого Working Set по данным Windows.
pub async fn trim_memory(Json(req): Json<TrimMemoryRequest>) -> impl IntoResponse {
    let stats = inspect_or_trim_firefox_processes(&req.pids, true);
    Json(serde_json::json!({
        "ok": true,
        "trimmed": stats.trimmed,
        "before_ws_bytes": stats.before_ws_bytes,
        "after_ws_bytes": stats.after_ws_bytes,
        "freed_ws_bytes": stats.before_ws_bytes.saturating_sub(stats.after_ws_bytes)
    }))
}

/// Читает реальный Windows Working Set (как в Диспетчере задач) для процессов LittleChrome без сброса.
pub async fn memory_stats(Json(req): Json<TrimMemoryRequest>) -> impl IntoResponse {
    let stats = inspect_or_trim_firefox_processes(&req.pids, false);
    Json(serde_json::json!({
        "ok": true,
        "working_set_bytes": stats.before_ws_bytes
    }))
}

#[derive(Deserialize, Default)]
pub struct EngineMemoryQuery {
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub fresh: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct EnginePurgeRequest {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub exclude_pids: Vec<u32>,
}

/// Нативное Rust-сканирование дерева процессов Gecko (PrivateWorkingSetSize = Task Manager RAM).
/// Поддерживает `?summary=1` (опускает массив `processes` для лёгкого опроса) и `?fresh=1` (обход кэша).
pub async fn engine_memory(
    State(state): State<AppState>,
    Query(query): Query<EngineMemoryQuery>,
) -> impl IntoResponse {
    let summary_only = matches!(
        query.summary.as_deref(),
        Some("1") | Some("true") | Some("yes")
    );
    let force_fresh = matches!(
        query.fresh.as_deref(),
        Some("1") | Some("true") | Some("yes")
    );
    if !force_fresh {
        if let Some(cached) = state.governor.try_cached_memory(!summary_only) {
            return ([(header::CACHE_CONTROL, "no-store")], Json(cached));
        }
    }
    let gov = state.governor.clone();
    let snap = tokio::task::spawn_blocking(move || {
        if summary_only {
            gov.scan_memory_summary()
        } else {
            gov.scan_memory()
        }
    })
    .await
    .unwrap_or_else(|_| {
        if summary_only {
            state.governor.scan_memory_summary()
        } else {
            state.governor.scan_memory()
        }
    });
    ([(header::CACHE_CONTROL, "no-store")], Json(snap))
}

/// Статус динамического контроллера `JobObjectCpuRateControlInformation` и Rust-губернатора.
pub async fn engine_status(State(state): State<AppState>) -> impl IntoResponse {
    let status = state.governor.status();
    ([(header::CACHE_CONTROL, "no-store")], Json(status))
}

/// Нативное Rust-сжатие памяти Gecko (ProcessMemoryPriority + EcoQoS + K32EmptyWorkingSet).
/// Поддерживает режимы `all`, `background`, `post_load`, `startup`, `tray_minimize`, `tray_restore`, `minimized_audible`.
pub fn parse_purge_mode(raw: &str) -> engine::PurgeMode {
    match raw.trim().to_ascii_lowercase().as_str() {
        "post_load" | "post-load" => engine::PurgeMode::PostLoad,
        "startup" => engine::PurgeMode::Startup,
        "tray_minimize" | "tray-minimize" => engine::PurgeMode::TrayMinimize,
        "tray_restore" | "tray-restore" => engine::PurgeMode::TrayRestore,
        "minimized_audible" | "minimized-audible" => engine::PurgeMode::MinimizedAudible,
        "background" | "no-gpu" => engine::PurgeMode::Background,
        _ => engine::PurgeMode::All,
    }
}

pub async fn engine_purge(
    State(state): State<AppState>,
    payload: Option<Json<EnginePurgeRequest>>,
) -> impl IntoResponse {
    let req = payload.map(|j| j.0).unwrap_or_default();
    let mode = parse_purge_mode(&req.mode);
    if matches!(
        mode,
        engine::PurgeMode::TrayRestore | engine::PurgeMode::All
    ) {
        let _ = state.governor.resume_all_suspended_processes_for_restore(false);
    }
    let exclude_pids = req.exclude_pids;
    let gov = state.governor.clone();
    let res = tokio::task::spawn_blocking(move || gov.purge_with_mode(mode, &exclude_pids))
        .await
        .unwrap_or_else(|_| state.governor.purge_with_mode(mode, &[]));
    ([(header::CACHE_CONTROL, "no-store")], Json(res))
}

/// Синхронно возобновляет все приостановленные процессы Gecko (`NtResumeProcess`).
pub async fn engine_resume(State(state): State<AppState>) -> impl IntoResponse {
    let resumed = state
        .governor
        .resume_all_suspended_processes_for_restore(false);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "ok": true,
            "resumed": resumed,
        })),
    )
}

/// Определение частоты обновления (Hz) активного монитора и целевого FPS для Gecko `layout.frame_rate`.
pub async fn system_display_hz(State(state): State<AppState>) -> impl IntoResponse {
    let ctx = state.governor.context_snapshot();
    let parent_pid = ctx.parent_pid;
    let fallback_hz = state.last_monitor_hz.load(Ordering::Relaxed);
    let monitor_hz =
        tokio::task::spawn_blocking(move || engine::detect_active_monitor_hz(parent_pid))
            .await
            .unwrap_or(fallback_hz);
    state.last_monitor_hz.store(monitor_hz, Ordering::Relaxed);
    if let Ok(mut cache) = state.monitor_hz_cache.lock() {
        cache.hz = monitor_hz;
        cache.parent_pid = parent_pid;
        cache.refreshed_at = Some(std::time::Instant::now());
        cache.refresh_count = cache.refresh_count.saturating_add(1);
    }
    state.governor.set_monitor_hz(monitor_hz);
    let user_idle_ms = state.governor.effective_user_idle_ms();
    let (target_fps, power_mode) = engine::display::compute_smart_target_fps(
        monitor_hz,
        ctx.minimized,
        ctx.focused,
        !ctx.audible_pids.is_empty(),
        ctx.navigating,
        user_idle_ms,
        ctx.has_active_video,
    );
    state.governor.sync_smart_target_fps(target_fps);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "ok": true,
            "monitor_hz": monitor_hz,
            "target_fps": target_fps,
            "power_mode": power_mode,
        })),
    )
}

/// Приём контекста браузера (parent_pid, active_tab_pid, audible_pids, dragging, focused, minimized, just_restored)
/// от `littlechrome-bootstrap.js` для адаптивного губернатора памяти и динамического FPS-регулятора.
pub async fn engine_context(
    State(state): State<AppState>,
    Json(ctx): Json<engine::BrowserContext>,
) -> impl IntoResponse {
    let parent_pid = ctx.parent_pid;
    let minimized = ctx.minimized;
    let focused = ctx.focused;
    let just_restored = ctx.just_restored;
    let has_audible = !ctx.audible_pids.is_empty();
    let navigating = ctx.navigating;
    let has_active_video = ctx.has_active_video;
    let not_minimized = !minimized;
    let lifted_restore = not_minimized && (just_restored || focused);
    let wake_now = state.governor.update_context(ctx);
    let user_idle_ms = state.governor.effective_user_idle_ms();
    if not_minimized {
        let _ = state.governor.lift_cpu_cap_if_active_input();
    }

    let (monitor_hz, target_fps, power_mode) = if minimized {
        if wake_now {
            state.governor_wake.notify_one();
        }
        let cached_hz = state.last_monitor_hz.load(Ordering::Relaxed);
        state.governor.set_monitor_hz(cached_hz);
        let (fps, mode) = engine::display::compute_smart_target_fps(
            cached_hz,
            true,
            focused,
            has_audible,
            navigating,
            user_idle_ms,
            has_active_video,
        );
        (cached_hz, fps, mode)
    } else {
        let gov = state.governor.clone();
        let should_lift = wake_now && lifted_restore;
        let fallback_hz = state.last_monitor_hz.load(Ordering::Relaxed);
        let cached_valid_hz = if just_restored {
            None
        } else {
            state.monitor_hz_cache.lock().ok().and_then(|cache| {
                let ts = cache.refreshed_at?;
                if cache.parent_pid == parent_pid && ts.elapsed() < MONITOR_HZ_CACHE_TTL {
                    Some(cache.hz)
                } else {
                    None
                }
            })
        };
        let hz = if let Some(cached_hz) = cached_valid_hz {
            if should_lift {
                let _ = tokio::task::spawn_blocking(move || {
                    gov.lift_foreground_controls();
                })
                .await;
            }
            cached_hz
        } else {
            let detected = tokio::task::spawn_blocking(move || {
                if should_lift {
                    gov.lift_foreground_controls();
                }
                engine::detect_active_monitor_hz(parent_pid)
            })
            .await
            .unwrap_or(fallback_hz);
            state.last_monitor_hz.store(detected, Ordering::Relaxed);
            if let Ok(mut cache) = state.monitor_hz_cache.lock() {
                cache.hz = detected;
                cache.parent_pid = parent_pid;
                cache.refreshed_at = Some(std::time::Instant::now());
                cache.refresh_count = cache.refresh_count.saturating_add(1);
            }
            detected
        };
        state.governor.set_monitor_hz(hz);
        if wake_now {
            state.governor_wake.notify_one();
        }
        let (fps, mode) = engine::display::compute_smart_target_fps(
            hz,
            false,
            focused,
            has_audible,
            navigating,
            user_idle_ms,
            has_active_video,
        );
        (hz, fps, mode)
    };
    state.governor.sync_smart_target_fps(target_fps);

    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "ok": true,
            "monitor_hz": monitor_hz,
            "target_fps": target_fps,
            "power_mode": power_mode,
        })),
    )
}

#[derive(Deserialize)]
pub struct ThemeWaitQuery {
    pub v: Option<u64>,
}

pub async fn get_theme(State(state): State<AppState>) -> impl IntoResponse {
    let cur = state.theme_tx.borrow().clone();
    Json(cur)
}

pub async fn wait_theme(
    State(state): State<AppState>,
    Query(q): Query<ThemeWaitQuery>,
) -> impl IntoResponse {
    let known = q.v.unwrap_or(0);
    let mut rx = state.theme_tx.subscribe();
    {
        let cur = rx.borrow().clone();
        if cur.version > known {
            return Json(cur);
        }
    }
    let _ = tokio::time::timeout(std::time::Duration::from_secs(300), rx.changed()).await;
    let cur = rx.borrow().clone();
    Json(cur)
}

#[derive(Deserialize)]
pub struct SetThemeRequest {
    #[serde(default)]
    pub urlbar_bg: Option<String>,
    #[serde(default)]
    pub urlbar_border: Option<String>,
    #[serde(default)]
    pub urlbar_text: Option<String>,
    #[serde(default)]
    pub browser_theme: Option<String>,
}

fn sanitize_browser_theme(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "system" | "dark" | "light" | "amoled" | "midnight" | "emerald" => {
            raw.trim().to_ascii_lowercase()
        }
        _ => String::new(),
    }
}

fn sanitize_css_color(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    if s.len() <= 32
        && s.starts_with('#')
        && s[1..].chars().all(|c| c.is_ascii_hexdigit())
        && matches!(s.len(), 4 | 7 | 9)
    {
        return s.to_string();
    }
    String::new()
}

pub async fn set_theme(
    State(state): State<AppState>,
    Json(req): Json<SetThemeRequest>,
) -> impl IntoResponse {
    let prev = state.theme_tx.borrow().clone();
    let next = UrlbarTheme {
        version: prev.version.saturating_add(1),
        urlbar_bg: match req.urlbar_bg {
            Some(v) => sanitize_css_color(&v),
            None => prev.urlbar_bg,
        },
        urlbar_border: match req.urlbar_border {
            Some(v) => sanitize_css_color(&v),
            None => prev.urlbar_border,
        },
        urlbar_text: match req.urlbar_text {
            Some(v) => sanitize_css_color(&v),
            None => prev.urlbar_text,
        },
        browser_theme: match req.browser_theme {
            Some(v) => sanitize_browser_theme(&v),
            None => prev.browser_theme,
        },
    };
    if let Some(parent) = state.theme_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json_str) = serde_json::to_string_pretty(&next) {
        let _ = std::fs::write(&state.theme_path, json_str);
    }
    state.theme_tx.send_replace(next.clone());
    Json(next)
}

struct TrimStats {
    trimmed: usize,
    before_ws_bytes: u64,
    after_ws_bytes: u64,
}

#[cfg(target_os = "windows")]
fn inspect_or_trim_firefox_processes(pids: &[u32], do_trim: bool) -> TrimStats {
    use std::ffi::c_void;

    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn QueryFullProcessImageNameW(
            h_proc: *mut c_void,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn SetProcessWorkingSetSize(h_proc: *mut c_void, min_size: usize, max_size: usize) -> i32;
        fn K32GetProcessMemoryInfo(
            h_proc: *mut c_void,
            pmc: *mut ProcessMemoryCountersEx,
            cb: u32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    let mut stats = TrimStats {
        trimmed: 0,
        before_ws_bytes: 0,
        after_ws_bytes: 0,
    };

    let access = if do_trim {
        PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION
    } else {
        PROCESS_QUERY_LIMITED_INFORMATION
    };

    for &pid in pids.iter().take(64) {
        unsafe {
            let h = OpenProcess(access, 0, pid);
            if h.is_null() {
                continue;
            }
            let mut buf = [0u16; 520];
            let mut len = buf.len() as u32;
            let ok_name = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
            if ok_name {
                let path = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
                if path.ends_with("\\firefox.exe")
                    || path.ends_with("\\littlechrome.exe")
                    || path.ends_with("\\librewolf.exe")
                    || path.ends_with("\\waterfox.exe")
                {
                    let mut before_pmc = ProcessMemoryCountersEx {
                        cb: std::mem::size_of::<ProcessMemoryCountersEx>() as u32,
                        ..Default::default()
                    };
                    if K32GetProcessMemoryInfo(h, &mut before_pmc, before_pmc.cb) != 0 {
                        stats.before_ws_bytes += before_pmc.working_set_size as u64;
                    }

                    if do_trim {
                        if SetProcessWorkingSetSize(h, usize::MAX, usize::MAX) != 0 {
                            stats.trimmed += 1;
                        }

                        let mut after_pmc = ProcessMemoryCountersEx {
                            cb: std::mem::size_of::<ProcessMemoryCountersEx>() as u32,
                            ..Default::default()
                        };
                        if K32GetProcessMemoryInfo(h, &mut after_pmc, after_pmc.cb) != 0 {
                            stats.after_ws_bytes += after_pmc.working_set_size as u64;
                        }
                    } else {
                        stats.after_ws_bytes = stats.before_ws_bytes;
                    }
                }
            }
            CloseHandle(h);
        }
    }
    stats
}

#[cfg(not(target_os = "windows"))]
fn inspect_or_trim_firefox_processes(_pids: &[u32], _do_trim: bool) -> TrimStats {
    TrimStats {
        trimmed: 0,
        before_ws_bytes: 0,
        after_ws_bytes: 0,
    }
}

/// Аппаратная позиция курсора (физические пиксели экрана) и состояние ЛКМ.
/// Нужна для перетаскивания вкладок, когда курсор ушёл за пределы окна браузера
/// и Gecko перестал присылать pointermove.
#[derive(Serialize)]
pub struct CursorResponse {
    pub ok: bool,
    pub x: i32,
    pub y: i32,
    pub lmb: bool,
}

pub async fn cursor_pos() -> impl IntoResponse {
    let (ok, x, y, lmb) = read_hw_cursor();
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(CursorResponse { ok, x, y, lmb }),
    )
}

#[cfg(target_os = "windows")]
fn read_hw_cursor() -> (bool, i32, i32, bool) {
    #[repr(C)]
    #[derive(Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetCursorPos(pt: *mut Point) -> i32;
        fn GetAsyncKeyState(vkey: i32) -> i16;
        fn GetSystemMetrics(index: i32) -> i32;
        fn SetThreadDpiAwarenessContext(ctx: isize) -> isize;
    }

    // PER_MONITOR_AWARE_V2: координаты в физических пикселях, как у самого Gecko
    const DPI_PER_MONITOR_V2: isize = -4;

    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    const SM_SWAPBUTTON: i32 = 23;

    unsafe {
        let prev_ctx = SetThreadDpiAwarenessContext(DPI_PER_MONITOR_V2);
        let mut pt = Point::default();
        let ok = GetCursorPos(&mut pt) != 0;
        if prev_ctx != 0 {
            SetThreadDpiAwarenessContext(prev_ctx);
        }
        // GetAsyncKeyState работает с физическими кнопками: учитываем «левшу»
        let vk = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        let lmb = GetAsyncKeyState(vk) < 0;
        (ok, pt.x, pt.y, lmb)
    }
}

#[cfg(not(target_os = "windows"))]
fn read_hw_cursor() -> (bool, i32, i32, bool) {
    (false, 0, 0, false)
}

#[derive(Deserialize)]
pub struct RegisterRequest {
    pub email: String,
    pub auth_hash: String,
    pub initial_iv: String,
    pub initial_ciphertext: String,
}

#[derive(Serialize)]
pub struct AuthResponse {
    pub token: String,
    pub user_id: String,
    pub email: String,
}

pub async fn register(
    State(state): State<AppState>,
    Json(req): Json<RegisterRequest>,
) -> Response {
    let Some(email) = normalize_email(&req.email) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_email",
            "Введите корректный email",
        );
    };
    if req.auth_hash.len() < 16 || req.auth_hash.len() > 256 {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_auth_hash",
            "Некорректный формат ключа аутентификации",
        );
    }
    if req.initial_iv.is_empty()
        || req.initial_ciphertext.is_empty()
        || req.initial_ciphertext.len() > MAX_CIPHERTEXT_LEN
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_vault",
            "Некорректный начальный контейнер хранилища",
        );
    }

    let verifier = match hash_auth_secret(&req.auth_hash) {
        Ok(v) => v,
        Err(_) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "hash_error",
                "Ошибка обработки ключа",
            )
        }
    };

    let user_id = Uuid::new_v4().to_string();
    match state.db.create_user_with_vault(
        &user_id,
        &email,
        &verifier,
        &req.initial_iv,
        &req.initial_ciphertext,
    ) {
        Ok(()) => {}
        Err(DbError::EmailExists) => {
            return json_error(
                StatusCode::CONFLICT,
                "email_exists",
                "Аккаунт с этим email уже зарегистрирован",
            );
        }
        Err(_) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "db_error",
                "Не удалось создать аккаунт",
            );
        }
    }

    let token = generate_session_token();
    let token_hash = hash_session_token(&token);
    if state
        .db
        .create_session(&token_hash, &user_id, SESSION_TTL_DAYS)
        .is_err()
    {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "session_error",
            "Не удалось создать сессию",
        );
    }

    (
        StatusCode::CREATED,
        Json(AuthResponse {
            token,
            user_id,
            email,
        }),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub auth_hash: String,
}

pub async fn login(State(state): State<AppState>, Json(req): Json<LoginRequest>) -> Response {
    let Some(email) = normalize_email(&req.email) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_email",
            "Введите корректный email",
        );
    };

    let user = match state.db.find_user_by_email(&email) {
        Ok(Some(u)) => u,
        Ok(None) => {
            return json_error(
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
                "Неверный email или мастер-пароль",
            );
        }
        Err(_) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "db_error",
                "Ошибка проверки учётных данных",
            );
        }
    };

    if !verify_auth_secret(&req.auth_hash, &user.auth_verifier) {
        return json_error(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "Неверный email или мастер-пароль",
        );
    }

    let token = generate_session_token();
    let token_hash = hash_session_token(&token);
    if state
        .db
        .create_session(&token_hash, &user.id, SESSION_TTL_DAYS)
        .is_err()
    {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "session_error",
            "Не удалось создать сессию",
        );
    }

    (
        StatusCode::OK,
        Json(AuthResponse {
            token,
            user_id: user.id,
            email: user.email,
        }),
    )
        .into_response()
}

pub async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(token) = extract_bearer(&headers) {
        let token_hash = hash_session_token(token);
        let _ = state.db.delete_session(&token_hash);
    }
    let _ = std::fs::remove_file(&state.session_path);
    (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response()
}

pub async fn has_users(State(state): State<AppState>) -> impl IntoResponse {
    let exists = state.db.has_any_users().unwrap_or(false);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "has_users": exists })),
    )
}

#[cfg(target_os = "windows")]
fn protect_local_bytes(plain: &[u8]) -> Option<Vec<u8>> {
    use std::ffi::c_void;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            data_in: *const DataBlob,
            desc: *const u16,
            entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;
    let in_blob = DataBlob {
        cb_data: plain.len() as u32,
        pb_data: plain.as_ptr() as *mut u8,
    };
    let mut out_blob = DataBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    unsafe {
        if CryptProtectData(
            &in_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        ) == 0
            || out_blob.pb_data.is_null()
        {
            return None;
        }
        let slice = std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize);
        let mut res = Vec::with_capacity(4 + slice.len());
        res.extend_from_slice(b"LCDP");
        res.extend_from_slice(slice);
        LocalFree(out_blob.pb_data as *mut c_void);
        Some(res)
    }
}

#[cfg(target_os = "windows")]
fn unprotect_local_bytes(blob: &[u8]) -> Option<Vec<u8>> {
    use std::ffi::c_void;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptUnprotectData(
            data_in: *const DataBlob,
            desc: *mut *mut u16,
            entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;
    let raw = blob.strip_prefix(b"LCDP")?;
    let in_blob = DataBlob {
        cb_data: raw.len() as u32,
        pb_data: raw.as_ptr() as *mut u8,
    };
    let mut out_blob = DataBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    unsafe {
        if CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        ) == 0
            || out_blob.pb_data.is_null()
        {
            return None;
        }
        let res =
            std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec();
        LocalFree(out_blob.pb_data as *mut c_void);
        Some(res)
    }
}

#[cfg(not(target_os = "windows"))]
fn protect_local_bytes(plain: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(4 + plain.len());
    out.extend_from_slice(b"LCPL");
    out.extend_from_slice(plain);
    Some(out)
}

#[cfg(not(target_os = "windows"))]
fn unprotect_local_bytes(blob: &[u8]) -> Option<Vec<u8>> {
    blob.strip_prefix(b"LCPL").map(|s| s.to_vec())
}

pub async fn get_local_session(State(state): State<AppState>) -> impl IntoResponse {
    let raw = match std::fs::read(&state.session_path) {
        Ok(b) => b,
        Err(_) => {
            return (
                [(header::CACHE_CONTROL, "no-store")],
                Json(serde_json::json!({ "active": false })),
            );
        }
    };
    let plain = match unprotect_local_bytes(&raw) {
        Some(p) => p,
        None => {
            return (
                [(header::CACHE_CONTROL, "no-store")],
                Json(serde_json::json!({ "active": false })),
            );
        }
    };
    let session: LocalVaultSession = match serde_json::from_slice(&plain) {
        Ok(s) => s,
        Err(_) => {
            return (
                [(header::CACHE_CONTROL, "no-store")],
                Json(serde_json::json!({ "active": false })),
            );
        }
    };
    if session.token.is_empty() || session.key_b64.is_empty() || session.email.is_empty() {
        return (
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({ "active": false })),
        );
    }
    // Проверяем, что токен ещё действителен в локальной SQLite БД
    let token_hash = hash_session_token(&session.token);
    let valid_user = state
        .db
        .find_user_by_session(&token_hash)
        .ok()
        .flatten();
    if valid_user.is_none() {
        let _ = std::fs::remove_file(&state.session_path);
        return (
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({ "active": false })),
        );
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "active": true,
            "email": session.email,
            "token": session.token,
            "key_b64": session.key_b64,
            "server_url": session.server_url,
        })),
    )
}

pub async fn save_local_session(
    State(state): State<AppState>,
    Json(req): Json<LocalVaultSession>,
) -> Response {
    if req.email.trim().is_empty() || req.token.trim().is_empty() || req.key_b64.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "invalid_session", "Неполные данные сессии");
    }
    let token_hash = hash_session_token(&req.token);
    if state.db.find_user_by_session(&token_hash).ok().flatten().is_none() {
        return json_error(StatusCode::UNAUTHORIZED, "invalid_session", "Недействительный токен");
    }
    let Ok(plain) = serde_json::to_vec(&req) else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "encode_error", "Ошибка кодирования");
    };
    let Some(protected) = protect_local_bytes(&plain) else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "protect_error", "Ошибка шифрования сессии");
    };
    if let Some(parent) = state.session_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::write(&state.session_path, protected).is_err() {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "io_error", "Не удалось сохранить сессию");
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response()
}

pub async fn delete_local_session(State(state): State<AppState>) -> impl IntoResponse {
    let _ = std::fs::remove_file(&state.session_path);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "ok": true })),
    )
}

#[derive(Deserialize)]
pub struct CommandPostRequest {
    pub action: String,
    #[serde(default)]
    pub arg: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Deserialize)]
pub struct CommandWaitQuery {
    pub seq: Option<u64>,
}

pub async fn post_system_command(
    State(state): State<AppState>,
    Json(req): Json<CommandPostRequest>,
) -> impl IntoResponse {
    let action_trimmed = req.action.trim();
    match action_trimmed.to_ascii_lowercase().as_str() {
        "open_url" => {
            let _ = state.governor.resume_if_minimized_or_suspended();
            state.governor.notify_open_url_command();
            state.governor_wake.notify_one();
            let gov = state.governor.clone();
            tokio::spawn(async move {
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = gov.focus_browser_window_for_command();
                })
                .await;
            });
        }
        "tray_restore" | "resume" => {
            let _ = state
                .governor
                .resume_all_suspended_processes_for_restore(false);
            if action_trimmed.eq_ignore_ascii_case("tray_restore") {
                let gov = state.governor.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = gov.focus_browser_window_for_command();
                })
                .await;
            }
        }
        "quit" | "shutdown" => {
            let _ = state
                .governor
                .resume_all_suspended_processes_for_restore(true);
        }
        _ => {}
    }
    let arg_val = if !req.arg.trim().is_empty() {
        req.arg.trim().to_string()
    } else {
        req.url.unwrap_or_default().trim().to_string()
    };
    let next = state
        .cmd_queue
        .push(action_trimmed.to_string(), arg_val);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "ok": true, "seq": next.seq })),
    )
}

fn json_utf8_no_store<T: Serialize>(value: &T) -> Response {
    json_utf8_status_no_store(StatusCode::OK, value)
}

fn json_utf8_status_no_store<T: Serialize>(status: StatusCode, value: &T) -> Response {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

fn is_loopback_host_header(headers: &HeaderMap) -> bool {
    let Some(raw) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return false;
    }
    let host = if let Some(rest) = trimmed.strip_prefix('[') {
        match rest.find(']') {
            Some(end) => &trimmed[..=end + 1],
            None => return false,
        }
    } else {
        trimmed.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

fn require_loopback_host(headers: &HeaderMap) -> Result<(), Response> {
    if is_loopback_host_header(headers) {
        Ok(())
    } else {
        Err(json_utf8_status_no_store(
            StatusCode::FORBIDDEN,
            &serde_json::json!({
                "ok": false,
                "error": "loopback_only",
                "message": "Криптографические маршруты доступны только с локального адреса (127.0.0.1 / localhost)"
            }),
        ))
    }
}

pub async fn tor_status(State(state): State<AppState>) -> impl IntoResponse {
    let tor = state.tor.clone();
    let st = tokio::task::spawn_blocking(move || tor.status())
        .await
        .unwrap_or_else(|_| state.tor.status());
    json_utf8_no_store(&st)
}

pub async fn tor_ensure(State(state): State<AppState>) -> impl IntoResponse {
    let tor = state.tor.clone();
    let st = tokio::task::spawn_blocking(move || tor.ensure_started())
        .await
        .unwrap_or_else(|_| state.tor.status());
    json_utf8_no_store(&st)
}

pub async fn tor_stop(State(state): State<AppState>) -> impl IntoResponse {
    let tor = state.tor.clone();
    let st = tokio::task::spawn_blocking(move || tor.stop())
        .await
        .unwrap_or_else(|_| state.tor.status());
    json_utf8_no_store(&st)
}

pub async fn tor_get_bridges(State(state): State<AppState>) -> impl IntoResponse {
    let tor = state.tor.clone();
    let (raw, parsed) = tokio::task::spawn_blocking(move || tor.get_custom_bridges())
        .await
        .unwrap_or_else(|_| state.tor.get_custom_bridges());
    let active_count = parsed.len();
    let mode = if active_count > 0 { "custom" } else { "auto" };
    json_utf8_no_store(&serde_json::json!({
        "ok": true,
        "bridges": raw,
        "active_count": active_count,
        "mode": mode,
        "hint_bot": "@GetBridgesBot",
    }))
}

#[derive(Deserialize)]
pub struct TorSetBridgesRequest {
    #[serde(default)]
    pub bridges: String,
}

pub async fn tor_set_bridges(
    State(state): State<AppState>,
    Json(req): Json<TorSetBridgesRequest>,
) -> Response {
    let tor = state.tor.clone();
    let raw = req.bridges;
    let res = tokio::task::spawn_blocking(move || {
        let count = tor.set_custom_bridges(&raw)?;
        let st = tor.status();
        Ok::<(usize, crate::tor::TorStatus), String>((count, st))
    })
    .await
    .unwrap_or_else(|e| Err(format!("Ошибка потока сохранения мостов Tor: {e}")));

    match res {
        Ok((active_count, st)) => {
            let mode = if active_count > 0 { "custom" } else { "auto" };
            json_utf8_no_store(&serde_json::json!({
                "ok": true,
                "active_count": active_count,
                "mode": mode,
                "status": st,
            }))
        }
        Err(msg) => json_utf8_status_no_store(
            StatusCode::BAD_REQUEST,
            &serde_json::json!({
                "ok": false,
                "error": "invalid_bridges",
                "message": msg,
            }),
        ),
    }
}

#[derive(Deserialize, Default)]
pub struct UpdateCheckQuery {
    #[serde(default)]
    pub force: Option<String>,
}

pub async fn update_check(
    State(state): State<AppState>,
    Query(query): Query<UpdateCheckQuery>,
) -> impl IntoResponse {
    let force = matches!(
        query.force.as_deref(),
        Some("1") | Some("true") | Some("yes")
    );
    let updater = state.updater.clone();
    let res = tokio::task::spawn_blocking(move || updater.check_for_updates(force))
        .await
        .unwrap_or_else(|_| state.updater.check_for_updates(force));
    json_utf8_no_store(&res)
}

pub async fn update_install(State(state): State<AppState>) -> impl IntoResponse {
    let updater = state.updater.clone();
    let res = tokio::task::spawn_blocking(move || updater.start_install())
        .await
        .unwrap_or_else(|_| state.updater.current_status());
    json_utf8_no_store(&res)
}

pub async fn update_status(State(state): State<AppState>) -> impl IntoResponse {
    let st = state.updater.current_status();
    json_utf8_no_store(&st)
}

pub async fn get_custom_icon(State(state): State<AppState>) -> impl IntoResponse {
    let data_dir = state
        .theme_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("data"));
    let saved = crate::icon::load_saved_icon_state(&data_dir);
    json_utf8_no_store(&serde_json::json!({
        "ok": true,
        "icon_id": saved.icon_id,
        "label": saved.label,
        "preview_data_url": saved.preview_data_url,
        "version": saved.version,
    }))
}

pub async fn set_custom_icon(
    State(state): State<AppState>,
    Json(req): Json<crate::icon::ApplyIconRequest>,
) -> impl IntoResponse {
    let data_dir = state
        .theme_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("data"));
    let res = tokio::task::spawn_blocking(move || crate::icon::apply_custom_icon(&data_dir, &req))
        .await
        .unwrap_or_else(|e| Err(format!("Ошибка потока применения иконки: {e}")));
    match res {
        Ok(report) => {
            state
                .cmd_queue
                .push("icon_updated", report.preview_data_url.clone());
            json_utf8_no_store(&report)
        }
        Err(err) => json_utf8_no_store(&serde_json::json!({
            "ok": false,
            "error": err,
        })),
    }
}

pub async fn reset_custom_icon(State(state): State<AppState>) -> impl IntoResponse {
    let data_dir = state
        .theme_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("data"));
    let res = tokio::task::spawn_blocking(move || crate::icon::reset_to_default_icon(&data_dir))
        .await
        .unwrap_or_else(|e| Err(format!("Ошибка сброса иконки: {e}")));
    match res {
        Ok(report) => {
            state.cmd_queue.push("icon_updated", "");
            json_utf8_no_store(&report)
        }
        Err(err) => json_utf8_no_store(&serde_json::json!({
            "ok": false,
            "error": err,
        })),
    }
}

pub async fn get_icon_presets() -> impl IntoResponse {
    let presets = tokio::task::spawn_blocking(engine::bootstrap_core::list_icon_presets_with_previews)
        .await
        .unwrap_or_else(|_| engine::bootstrap_core::list_icon_presets_with_previews());
    json_utf8_no_store(&serde_json::json!({
        "ok": true,
        "presets": presets,
    }))
}

#[derive(Deserialize)]
pub struct ApplyIconPresetRequest {
    pub preset_id: String,
}

pub async fn set_icon_preset(
    State(state): State<AppState>,
    Json(req): Json<ApplyIconPresetRequest>,
) -> Response {
    let preset_id = req.preset_id.trim().to_string();
    if preset_id.eq_ignore_ascii_case("default") {
        return reset_custom_icon(State(state)).await.into_response();
    }

    let data_dir = state
        .theme_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("data"));

    let preset_for_worker = preset_id.clone();
    let rendered = tokio::task::spawn_blocking(move || {
        let payload = engine::bootstrap_core::build_preset_frames(&preset_for_worker)
            .ok_or_else(|| (true, format!("Неизвестный пресет значка: {preset_for_worker}")))?;
        crate::icon::apply_preset_icon(&data_dir, &payload).map_err(|e| (false, e))
    })
    .await
    .unwrap_or_else(|e| Err((false, format!("Ошибка потока применения пресета: {e}"))));

    match rendered {
        Ok(report) => {
            state
                .cmd_queue
                .push("icon_updated", report.preview_data_url.clone());
            json_utf8_no_store(&report)
        }
        Err((is_bad_request, err)) => {
            let status = if is_bad_request {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::OK
            };
            json_utf8_status_no_store(
                status,
                &serde_json::json!({
                    "ok": false,
                    "error": err,
                }),
            )
        }
    }
}

#[derive(Deserialize, Default)]
pub struct PostAutoCleanRequest {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub interval_seconds: Option<i64>,
    #[serde(default)]
    pub last_summary: Option<String>,
}

pub async fn get_autoclean(State(state): State<AppState>) -> Response {
    let now = now_epoch_ms();
    let status = {
        let guard = match state.autoclean.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        engine::bootstrap_core::AutoCleanStatus::from_state(
            &guard.config,
            guard.next_run_ms,
            now,
            guard.last_summary.clone(),
        )
    };
    json_utf8_no_store(&status)
}

pub async fn set_autoclean(
    State(state): State<AppState>,
    Json(req): Json<PostAutoCleanRequest>,
) -> Response {
    let now = now_epoch_ms();
    let (status, should_wake) = {
        let mut guard = match state.autoclean.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let mut schedule_changed = false;
        if let Some(raw_secs) = req.interval_seconds {
            guard.config.interval_seconds =
                engine::bootstrap_core::clamp_autoclean_interval_secs(raw_secs);
            schedule_changed = true;
        }
        if let Some(enabled) = req.enabled {
            guard.config.enabled = enabled;
            schedule_changed = true;
        }
        if let Some(summary) = req.last_summary {
            guard.last_summary = summary;
        }
        if schedule_changed {
            if guard.config.enabled {
                guard.next_run_ms =
                    now.saturating_add(guard.config.interval_seconds.saturating_mul(1000));
            } else {
                guard.next_run_ms = 0;
            }
            guard.save_config();
        }
        let st = engine::bootstrap_core::AutoCleanStatus::from_state(
            &guard.config,
            guard.next_run_ms,
            now,
            guard.last_summary.clone(),
        );
        (st, schedule_changed)
    };
    if should_wake {
        state.autoclean_wake.notify_one();
    }
    json_utf8_no_store(&status)
}

// ============================================================================
// Rust Translator Batching & LRU Cache API
// ============================================================================

#[derive(Deserialize)]
pub struct TranslatePlanRequest {
    pub texts: Vec<String>,
    pub target_lang: String,
    #[serde(default)]
    pub max_items: Option<usize>,
    #[serde(default)]
    pub max_chars: Option<usize>,
}

pub async fn translate_plan(
    State(state): State<AppState>,
    Json(req): Json<TranslatePlanRequest>,
) -> Response {
    let max_items = req
        .max_items
        .filter(|&v| v > 0)
        .unwrap_or(engine::translator::DEFAULT_BATCH_MAX_ITEMS);
    let max_chars = req
        .max_chars
        .filter(|&v| v > 0)
        .unwrap_or(engine::translator::DEFAULT_BATCH_MAX_CHARS);
    let plan = state
        .translator
        .plan_batch(&req.texts, &req.target_lang, max_items, max_chars);
    json_utf8_no_store(&serde_json::json!({
        "ok": true,
        "resolved": plan.resolved,
        "chunks": plan.chunks,
    }))
}

#[derive(Deserialize)]
pub struct TranslateCommitRequest {
    pub target_lang: String,
    pub pairs: Vec<(String, String)>,
}

pub async fn translate_commit(
    State(state): State<AppState>,
    Json(req): Json<TranslateCommitRequest>,
) -> Response {
    let cached = state
        .translator
        .commit_results(&req.target_lang, &req.pairs);
    json_utf8_no_store(&serde_json::json!({
        "ok": true,
        "cached": cached,
    }))
}

#[derive(Deserialize)]
pub struct TranslateParseClients5Request {
    pub raw_json: String,
    pub expected_len: usize,
}

pub async fn translate_parse_clients5(Json(req): Json<TranslateParseClients5Request>) -> Response {
    let parsed = engine::translator::parse_clients5_response(&req.raw_json, req.expected_len);
    json_utf8_no_store(&serde_json::json!({
        "ok": true,
        "parsed": parsed,
    }))
}

pub async fn translate_stats(State(state): State<AppState>) -> Response {
    let stats = state.translator.stats();
    json_utf8_no_store(&serde_json::json!({
        "ok": true,
        "entries": stats.entries,
        "max_entries": stats.max_entries,
        "hits": stats.hits,
        "misses": stats.misses,
    }))
}

pub async fn translate_clear(State(state): State<AppState>) -> Response {
    state.translator.clear();
    json_utf8_no_store(&serde_json::json!({ "ok": true }))
}

// ============================================================================
// Rust Vault CSV Import/Export API
// ============================================================================

#[derive(Deserialize)]
pub struct VaultCsvParseRequest {
    pub text: String,
}

pub async fn vault_csv_parse(Json(req): Json<VaultCsvParseRequest>) -> Response {
    let now = now_epoch_ms();
    match engine::vault_csv::parse_chrome_passwords_csv(&req.text, now) {
        Ok(items) => json_utf8_no_store(&serde_json::json!({
            "ok": true,
            "items": items,
        })),
        Err(msg) => json_utf8_status_no_store(
            StatusCode::BAD_REQUEST,
            &serde_json::json!({
                "ok": false,
                "error": "invalid_csv",
                "message": msg,
            }),
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvExportItemInput {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default, alias = "notes")]
    pub note: String,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(default)]
    pub deleted: bool,
}

impl From<CsvExportItemInput> for engine::vault_csv::CsvVaultItem {
    fn from(v: CsvExportItemInput) -> Self {
        Self {
            id: v.id,
            name: v.name,
            url: v.url,
            username: v.username,
            password: v.password,
            note: v.note,
            created_at: v.created_at,
            updated_at: v.updated_at,
            deleted: v.deleted,
        }
    }
}

#[derive(Deserialize)]
pub struct VaultCsvExportRequest {
    pub items: Vec<CsvExportItemInput>,
}

pub async fn vault_csv_export(Json(req): Json<VaultCsvExportRequest>) -> Response {
    let items: Vec<engine::vault_csv::CsvVaultItem> =
        req.items.into_iter().map(Into::into).collect();
    let csv = engine::vault_csv::export_chrome_passwords_csv(&items);
    json_utf8_no_store(&serde_json::json!({
        "ok": true,
        "csv": csv,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultDomainMatchRequest {
    #[serde(default)]
    pub items: Vec<engine::vault_domain::DomainMatchItem>,
    #[serde(default, alias = "page_url")]
    pub page_url: String,
}

/// Matches stripped credential metadata (`id`, `url`, `updatedAt`, `deleted`) against `pageUrl`
/// via `engine::vault_domain` and returns ordered matched IDs (never touches plaintext secrets).
pub async fn vault_domain_match(
    headers: HeaderMap,
    Json(req): Json<VaultDomainMatchRequest>,
) -> Response {
    if let Err(resp) = require_loopback_host(&headers) {
        return resp;
    }
    let ids = engine::vault_domain::match_items(&req.items, &req.page_url);
    json_utf8_no_store(&serde_json::json!({
        "ok": true,
        "ids": ids,
    }))
}

// ============================================================================
// Localhost-Only Rust E2E Vault Cryptography API
// ============================================================================

#[derive(Deserialize)]
pub struct VaultCryptoDeriveRequest {
    pub email: String,
    pub master_password: String,
}

pub async fn vault_crypto_derive(
    headers: HeaderMap,
    Json(req): Json<VaultCryptoDeriveRequest>,
) -> Response {
    if let Err(resp) = require_loopback_host(&headers) {
        return resp;
    }
    let email = req.email;
    let master_password = req.master_password;
    let derived = tokio::task::spawn_blocking(move || {
        engine::vault_crypto::derive_keys(&email, &master_password)
    })
    .await;
    match derived {
        Ok(keys) => json_utf8_no_store(&serde_json::json!({
            "ok": true,
            "encryption_key_b64": keys.encryption_key_b64,
            "auth_hash": keys.auth_hash,
        })),
        Err(e) => json_utf8_status_no_store(
            StatusCode::INTERNAL_SERVER_ERROR,
            &serde_json::json!({
                "ok": false,
                "error": "derive_error",
                "message": format!("Ошибка вывода ключей: {e}"),
            }),
        ),
    }
}

#[derive(Deserialize)]
pub struct VaultCryptoEncryptRequest {
    pub encryption_key_b64: String,
    pub plaintext_json: String,
}

pub async fn vault_crypto_encrypt(
    headers: HeaderMap,
    Json(req): Json<VaultCryptoEncryptRequest>,
) -> Response {
    if let Err(resp) = require_loopback_host(&headers) {
        return resp;
    }
    match engine::vault_crypto::encrypt_json(&req.encryption_key_b64, &req.plaintext_json) {
        Ok(enc) => json_utf8_no_store(&serde_json::json!({
            "ok": true,
            "iv": enc.iv,
            "ciphertext": enc.ciphertext,
        })),
        Err(msg) => json_utf8_status_no_store(
            StatusCode::BAD_REQUEST,
            &serde_json::json!({
                "ok": false,
                "error": "encrypt_error",
                "message": msg,
            }),
        ),
    }
}

#[derive(Deserialize)]
pub struct VaultCryptoDecryptRequest {
    pub encryption_key_b64: String,
    pub iv: String,
    pub ciphertext: String,
}

pub async fn vault_crypto_decrypt(
    headers: HeaderMap,
    Json(req): Json<VaultCryptoDecryptRequest>,
) -> Response {
    if let Err(resp) = require_loopback_host(&headers) {
        return resp;
    }
    match engine::vault_crypto::decrypt_json(&req.encryption_key_b64, &req.iv, &req.ciphertext) {
        Ok(plaintext_json) => json_utf8_no_store(&serde_json::json!({
            "ok": true,
            "plaintext_json": plaintext_json,
        })),
        Err(msg) => json_utf8_status_no_store(
            StatusCode::BAD_REQUEST,
            &serde_json::json!({
                "ok": false,
                "error": "decrypt_error",
                "message": msg,
            }),
        ),
    }
}

#[derive(Deserialize)]
pub struct VaultCryptoMergeRequest {
    pub local_json: String,
    pub remote_json: String,
}

pub async fn vault_crypto_merge(
    headers: HeaderMap,
    Json(req): Json<VaultCryptoMergeRequest>,
) -> Response {
    if let Err(resp) = require_loopback_host(&headers) {
        return resp;
    }
    match engine::vault_crypto::merge_vaults(&req.local_json, &req.remote_json) {
        Ok(merged_json) => json_utf8_no_store(&serde_json::json!({
            "ok": true,
            "merged_json": merged_json,
        })),
        Err(msg) => json_utf8_status_no_store(
            StatusCode::BAD_REQUEST,
            &serde_json::json!({
                "ok": false,
                "error": "merge_error",
                "message": msg,
            }),
        ),
    }
}

fn default_true() -> bool {
    true
}

fn default_pw_len() -> usize {
    18
}

#[derive(Deserialize)]
pub struct VaultCryptoGenerateRequest {
    #[serde(default = "default_pw_len")]
    pub length: usize,
    #[serde(default = "default_true")]
    pub upper: bool,
    #[serde(default = "default_true")]
    pub lower: bool,
    #[serde(default = "default_true")]
    pub digits: bool,
    #[serde(default = "default_true")]
    pub symbols: bool,
}

pub async fn vault_crypto_generate(
    headers: HeaderMap,
    Json(req): Json<VaultCryptoGenerateRequest>,
) -> Response {
    if let Err(resp) = require_loopback_host(&headers) {
        return resp;
    }
    let password = engine::vault_crypto::generate_password(
        req.length,
        req.upper,
        req.lower,
        req.digits,
        req.symbols,
    );
    json_utf8_no_store(&serde_json::json!({
        "ok": true,
        "password": password,
    }))
}

#[derive(Deserialize)]
pub struct VaultCryptoStrengthRequest {
    pub password: String,
}

pub async fn vault_crypto_strength(
    headers: HeaderMap,
    Json(req): Json<VaultCryptoStrengthRequest>,
) -> Response {
    if let Err(resp) = require_loopback_host(&headers) {
        return resp;
    }
    let st = engine::vault_crypto::evaluate_strength(&req.password);
    json_utf8_no_store(&serde_json::json!({
        "ok": true,
        "score": st.score,
        "label": st.label,
        "level": st.level,
    }))
}

#[derive(Deserialize, Default)]
pub struct TorSearchQuery {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub engine: String,
}

pub async fn tor_search_gateway(Query(q): Query<TorSearchQuery>) -> impl IntoResponse {
    let html = crate::tor::render_tor_gateway_html(&q.q, &q.engine);
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        html,
    )
}

#[derive(Serialize)]
pub struct DefaultBrowserStatus {
    pub ok: bool,
    pub is_default: bool,
    pub http_prog_id: String,
    pub https_prog_id: String,
}

#[cfg(target_os = "windows")]
fn read_hkcu_reg_sz(subkey: &str, value_name: &str) -> Option<String> {
    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as isize;
    const KEY_READ: u32 = 0x20019;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            h_key: isize,
            sub_key: *const u16,
            options: u32,
            sam_desired: u32,
            phk_result: *mut isize,
        ) -> i32;
        fn RegGetValueW(
            h_key: isize,
            sub_key: *const u16,
            value: *const u16,
            flags: u32,
            out_type: *mut u32,
            data: *mut u8,
            cb_data: *mut u32,
        ) -> i32;
        fn RegCloseKey(h_key: isize) -> i32;
    }

    let mut w_sub: Vec<u16> = subkey.encode_utf16().collect();
    w_sub.push(0);
    let mut w_val: Vec<u16> = value_name.encode_utf16().collect();
    w_val.push(0);

    unsafe {
        let mut hkey: isize = 0;
        if RegOpenKeyExW(HKEY_CURRENT_USER, w_sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let mut buf = [0u16; 260];
        let mut cb_bytes = (buf.len() * 2) as u32;
        let rc = RegGetValueW(
            hkey,
            std::ptr::null(),
            w_val.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut u8,
            &mut cb_bytes,
        );
        RegCloseKey(hkey);
        if rc != 0 || cb_bytes < 2 {
            return None;
        }
        let units = (cb_bytes as usize / 2).min(buf.len());
        let trimmed_len = buf[..units].iter().position(|&c| c == 0).unwrap_or(units);
        Some(String::from_utf16_lossy(&buf[..trimmed_len]))
    }
}

#[cfg(target_os = "windows")]
fn query_protocol_prog_id(proto: &str) -> String {
    // Windows 11 24H2/25H2 сохраняет реальный выбор пользователя в `UserChoiceLatest\ProgId`,
    // а более ранние Windows 10/11 — в `UserChoice`.
    let latest_key = format!(
        r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{proto}\UserChoiceLatest\ProgId"
    );
    if let Some(p) = read_hkcu_reg_sz(&latest_key, "ProgId") {
        if !p.trim().is_empty() {
            return p.trim().to_string();
        }
    }
    let legacy_key = format!(
        r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{proto}\UserChoice"
    );
    read_hkcu_reg_sz(&legacy_key, "ProgId")
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Проверяет, установлен ли `LittleChrome` браузером по умолчанию в Windows (учитывая `UserChoiceLatest\ProgId` в Windows 11).
pub async fn default_browser_status() -> impl IntoResponse {
    #[cfg(target_os = "windows")]
    let status = {
        let http_prog_id = query_protocol_prog_id("http");
        let https_prog_id = query_protocol_prog_id("https");
        let is_lc = |s: &str| s.to_ascii_lowercase().starts_with("littlechrome");
        DefaultBrowserStatus {
            ok: true,
            is_default: is_lc(&http_prog_id) || is_lc(&https_prog_id),
            http_prog_id,
            https_prog_id,
        }
    };
    #[cfg(not(target_os = "windows"))]
    let status = DefaultBrowserStatus {
        ok: true,
        is_default: false,
        http_prog_id: String::new(),
        https_prog_id: String::new(),
    };
    json_utf8_no_store(&status)
}

/// Открывает «Приложения по умолчанию» Windows прямо на карточке LittleChrome.
pub async fn open_default_browser_settings() -> impl IntoResponse {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "shell32")]
        extern "system" {
            fn ShellExecuteW(
                hwnd: *mut std::ffi::c_void,
                operation: *const u16,
                file: *const u16,
                params: *const u16,
                dir: *const u16,
                show_cmd: i32,
            ) -> isize;
        }
        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let uri: Vec<u16> = "ms-settings:defaultapps?registeredAppUser=LittleChrome\0"
            .encode_utf16()
            .collect();
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                uri.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            );
        }
    }
    json_utf8_no_store(&serde_json::json!({ "ok": true }))
}

pub async fn wait_system_command(
    State(state): State<AppState>,
    Query(q): Query<CommandWaitQuery>,
) -> impl IntoResponse {
    let Some(known) = q.seq else {
        let cur = state.cmd_queue.latest_or_default();
        return ([(header::CACHE_CONTROL, "no-store")], Json(cur));
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(240);
    loop {
        let notified = state.cmd_queue.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if let Some(cmd) = state.cmd_queue.next_after(known) {
            return ([(header::CACHE_CONTROL, "no-store")], Json(cmd));
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return (
                [(header::CACHE_CONTROL, "no-store")],
                Json(state.cmd_queue.latest_or_default()),
            );
        }
        let _ = tokio::time::timeout(deadline.saturating_duration_since(now), notified).await;
    }
}

pub async fn me(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let (user, _) = match require_auth(&state, &headers) {
        Ok(res) => res,
        Err(resp) => return resp,
    };
    Json(serde_json::json!({
        "user_id": user.id,
        "email": user.email,
        "created_at": user.created_at
    }))
    .into_response()
}

pub async fn get_vault(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let (user, _) = match require_auth(&state, &headers) {
        Ok(res) => res,
        Err(resp) => return resp,
    };

    match state.db.get_vault(&user.id) {
        Ok(vault) => Json(vault).into_response(),
        Err(DbError::NotFound) => json_error(
            StatusCode::NOT_FOUND,
            "vault_not_found",
            "Хранилище не найдено",
        ),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "db_error",
            "Ошибка чтения хранилища",
        ),
    }
}

#[derive(Deserialize)]
pub struct UpdateVaultRequest {
    pub expected_version: i64,
    pub iv: String,
    pub ciphertext: String,
}

pub async fn put_vault(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdateVaultRequest>,
) -> Response {
    let (user, _) = match require_auth(&state, &headers) {
        Ok(res) => res,
        Err(resp) => return resp,
    };

    if req.iv.is_empty()
        || req.ciphertext.is_empty()
        || req.ciphertext.len() > MAX_CIPHERTEXT_LEN
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_vault",
            "Некорректный формат зашифрованного хранилища",
        );
    }

    match state
        .db
        .update_vault(&user.id, req.expected_version, &req.iv, &req.ciphertext)
    {
        Ok(updated) => Json(updated).into_response(),
        Err(DbError::VersionConflict(latest)) => (
            StatusCode::CONFLICT,
            Json(ConflictBody {
                error: "version_conflict".into(),
                message: "Хранилище было изменено на другом устройстве или вкладке".into(),
                latest,
            }),
        )
            .into_response(),
        Err(DbError::NotFound) => json_error(
            StatusCode::NOT_FOUND,
            "vault_not_found",
            "Хранилище не найдено",
        ),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "db_error",
            "Ошибка сохранения хранилища",
        ),
    }
}

#[derive(Deserialize)]
pub struct ChangePasswordRequest {
    pub current_auth_hash: String,
    pub new_auth_hash: String,
    pub expected_version: i64,
    pub iv: String,
    pub ciphertext: String,
}

pub async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ChangePasswordRequest>,
) -> Response {
    let (user, token_hash) = match require_auth(&state, &headers) {
        Ok(res) => res,
        Err(resp) => return resp,
    };

    let fresh_user = match state.db.find_user_by_id(&user.id) {
        Ok(Some(u)) => u,
        _ => {
            return json_error(
                StatusCode::UNAUTHORIZED,
                "invalid_session",
                "Пользователь не найден",
            )
        }
    };

    if !verify_auth_secret(&req.current_auth_hash, &fresh_user.auth_verifier) {
        return json_error(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "Текущий мастер-пароль указан неверно",
        );
    }

    if req.new_auth_hash.len() < 16 || req.new_auth_hash.len() > 256 {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_auth_hash",
            "Некорректный формат нового ключа",
        );
    }

    let new_verifier = match hash_auth_secret(&req.new_auth_hash) {
        Ok(v) => v,
        Err(_) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "hash_error",
                "Ошибка хеширования нового ключа",
            )
        }
    };

    match state.db.change_password_and_vault(
        &user.id,
        &new_verifier,
        req.expected_version,
        &req.iv,
        &req.ciphertext,
        &token_hash,
    ) {
        Ok(updated) => Json(updated).into_response(),
        Err(DbError::VersionConflict(latest)) => (
            StatusCode::CONFLICT,
            Json(ConflictBody {
                error: "version_conflict".into(),
                message: "Хранилище изменилось, повторите попытку".into(),
                latest,
            }),
        )
            .into_response(),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "db_error",
            "Ошибка смены мастер-пароля",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_vault_domain_match_orders_ids_and_ignores_deleted() {
        let req = VaultDomainMatchRequest {
            items: vec![
                engine::vault_domain::DomainMatchItem {
                    id: "sub".to_string(),
                    url: "https://mail.bbc.co.uk/login".to_string(),
                    updated_at: 500,
                    deleted: false,
                },
                engine::vault_domain::DomainMatchItem {
                    id: "exact".to_string(),
                    url: "https://www.bbc.co.uk/account".to_string(),
                    updated_at: 100,
                    deleted: false,
                },
                engine::vault_domain::DomainMatchItem {
                    id: "gone".to_string(),
                    url: "https://bbc.co.uk/".to_string(),
                    updated_at: 9999,
                    deleted: true,
                },
                engine::vault_domain::DomainMatchItem {
                    id: "other".to_string(),
                    url: "https://example.co.uk/".to_string(),
                    updated_at: 9999,
                    deleted: false,
                },
            ],
            page_url: "https://bbc.co.uk/signin".to_string(),
        };
        let mut bad_headers = HeaderMap::new();
        bad_headers.insert(header::HOST, "evil.example.com:8765".parse().unwrap());
        let forbidden = vault_domain_match(
            bad_headers,
            Json(VaultDomainMatchRequest {
                items: vec![],
                page_url: "https://bbc.co.uk/".to_string(),
            }),
        )
        .await;
        assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "127.0.0.1:8765".parse().unwrap());
        let resp = vault_domain_match(headers, Json(req)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["ok"], true);
        assert_eq!(json["ids"], serde_json::json!(["exact", "sub"]));
    }

    #[test]
    fn test_parse_purge_mode_supports_minimized_audible_and_all_variants() {
        assert_eq!(
            parse_purge_mode("minimized_audible"),
            engine::PurgeMode::MinimizedAudible
        );
        assert_eq!(
            parse_purge_mode("minimized-audible"),
            engine::PurgeMode::MinimizedAudible
        );
        assert_eq!(
            parse_purge_mode("  MINIMIZED_AUDIBLE  "),
            engine::PurgeMode::MinimizedAudible
        );
        assert_eq!(parse_purge_mode("tray_minimize"), engine::PurgeMode::TrayMinimize);
        assert_eq!(parse_purge_mode("tray-minimize"), engine::PurgeMode::TrayMinimize);
        assert_eq!(parse_purge_mode("tray_restore"), engine::PurgeMode::TrayRestore);
        assert_eq!(parse_purge_mode("tray-restore"), engine::PurgeMode::TrayRestore);
        assert_eq!(parse_purge_mode("post_load"), engine::PurgeMode::PostLoad);
        assert_eq!(parse_purge_mode("post-load"), engine::PurgeMode::PostLoad);
        assert_eq!(parse_purge_mode("startup"), engine::PurgeMode::Startup);
        assert_eq!(parse_purge_mode("background"), engine::PurgeMode::Background);
        assert_eq!(parse_purge_mode("no-gpu"), engine::PurgeMode::Background);
        assert_eq!(parse_purge_mode("all"), engine::PurgeMode::All);
        assert_eq!(parse_purge_mode(""), engine::PurgeMode::All);
        assert_eq!(parse_purge_mode("unknown"), engine::PurgeMode::All);
    }

    #[tokio::test]
    async fn test_engine_purge_accepts_minimized_audible_mode() {
        let dir = std::env::temp_dir().join(format!("lc_routes_purge_test_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open_in_memory().unwrap();
        let theme_path = dir.join("theme.json");
        let session_path = dir.join("session.bin");
        let (theme_tx, _theme_rx) = watch::channel(UrlbarTheme::default());
        let autoclean = Arc::new(std::sync::Mutex::new(AutoCleanRuntimeState::load(
            dir.join("autoclean.json"),
        )));
        let state = AppState {
            db,
            theme_path,
            session_path,
            theme_tx,
            _theme_rx,
            cmd_queue: BrowserCommandQueue::new(),
            governor: engine::MemoryGovernor::new(),
            governor_wake: Arc::new(Notify::new()),
            last_monitor_hz: Arc::new(AtomicU32::new(60)),
            monitor_hz_cache: Arc::new(std::sync::Mutex::new(MonitorHzCache::default())),
            tor: crate::tor::TorManager::new(dir.clone()),
            updater: crate::updater::UpdateManager::new(),
            autoclean,
            autoclean_wake: Arc::new(Notify::new()),
            translator: Arc::new(engine::translator::TranslateEngine::default()),
        };

        for mode_str in ["minimized_audible", "minimized-audible"] {
            let resp = engine_purge(
                State(state.clone()),
                Some(Json(EnginePurgeRequest {
                    mode: mode_str.to_string(),
                    exclude_pids: vec![],
                })),
            )
            .await
            .into_response();
            assert_eq!(resp.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
                .await
                .unwrap();
            let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(json["ok"], true);
            assert_eq!(json["engine"], engine::governor::ENGINE_NAME);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_engine_context_wires_m2_fields_and_monitor_hz() {
        let dir = std::env::temp_dir().join(format!("lc_routes_m2_ctx_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open_in_memory().unwrap();
        let (theme_tx, _theme_rx) = watch::channel(UrlbarTheme::default());
        let autoclean = Arc::new(std::sync::Mutex::new(AutoCleanRuntimeState::load(
            dir.join("autoclean.json"),
        )));
        let governor = engine::MemoryGovernor::new();
        let state = AppState {
            db,
            theme_path: dir.join("theme.json"),
            session_path: dir.join("session.bin"),
            theme_tx,
            _theme_rx,
            cmd_queue: BrowserCommandQueue::new(),
            governor: governor.clone(),
            governor_wake: Arc::new(Notify::new()),
            last_monitor_hz: Arc::new(AtomicU32::new(60)),
            monitor_hz_cache: Arc::new(std::sync::Mutex::new(MonitorHzCache::default())),
            tor: crate::tor::TorManager::new(dir.clone()),
            updater: crate::updater::UpdateManager::new(),
            autoclean,
            autoclean_wake: Arc::new(Notify::new()),
            translator: Arc::new(engine::translator::TranslateEngine::default()),
        };

        let hz_resp = system_display_hz(State(state.clone())).await.into_response();
        assert_eq!(hz_resp.status(), StatusCode::OK);
        let expected_hz = state.last_monitor_hz.load(Ordering::Relaxed);
        assert_eq!(governor.monitor_hz(), expected_hz);

        // Prime cache for parent_pid=1000
        let ctx_req = engine::BrowserContext {
            parent_pid: Some(1000),
            active_tab_pid: Some(2000),
            audible_pids: vec![],
            extension_pids: vec![],
            dragging: false,
            focused: true,
            minimized: false,
            just_restored: false,
            navigating: false,
            has_active_video: true,
            user_idle_ms: Some(400),
            active_tab_url_hash: Some(0xDEAD_BEEF_CAFE_BABEu64),
        };
        let ctx_resp = engine_context(State(state.clone()), Json(ctx_req.clone()))
            .await
            .into_response();
        assert_eq!(ctx_resp.status(), StatusCode::OK);
        let snap = governor.context_snapshot();
        assert!(snap.has_active_video);
        assert_eq!(snap.user_idle_ms, Some(400));
        assert_eq!(snap.active_tab_url_hash, Some(0xDEAD_BEEF_CAFE_BABEu64));
        assert_eq!(governor.monitor_hz(), state.last_monitor_hz.load(Ordering::Relaxed));
        assert_eq!(
            governor.smart_target_fps(),
            Some(state.last_monitor_hz.load(Ordering::Relaxed) as i32)
        );

        // Subsequent context POST within 15s TTL with same parent_pid and just_restored=false MUST reuse cache
        let refreshes_before = state.monitor_hz_cache.lock().unwrap().refresh_count;
        let ctx_resp2 = engine_context(State(state.clone()), Json(ctx_req.clone()))
            .await
            .into_response();
        assert_eq!(ctx_resp2.status(), StatusCode::OK);
        assert_eq!(
            state.monitor_hz_cache.lock().unwrap().refresh_count,
            refreshes_before,
            "monitor_hz must be cached within 15s TTL when parent_pid and just_restored are unchanged"
        );

        // just_restored=true MUST bypass cache and refresh monitor_hz
        let mut restored_req = ctx_req.clone();
        restored_req.just_restored = true;
        let _ = engine_context(State(state.clone()), Json(restored_req))
            .await
            .into_response();
        assert_eq!(
            state.monitor_hz_cache.lock().unwrap().refresh_count,
            refreshes_before + 1
        );

        // parent_pid change MUST bypass cache and refresh monitor_hz
        let mut pid_changed_req = ctx_req.clone();
        pid_changed_req.parent_pid = Some(1001);
        let _ = engine_context(State(state.clone()), Json(pid_changed_req))
            .await
            .into_response();
        assert_eq!(
            state.monitor_hz_cache.lock().unwrap().refresh_count,
            refreshes_before + 2
        );

        // Expired TTL (>= 15s) MUST refresh monitor_hz
        {
            let mut cache = state.monitor_hz_cache.lock().unwrap();
            cache.refreshed_at =
                Some(std::time::Instant::now() - (MONITOR_HZ_CACHE_TTL + std::time::Duration::from_secs(1)));
        }
        let mut expired_req = ctx_req;
        expired_req.parent_pid = Some(1001);
        let _ = engine_context(State(state.clone()), Json(expired_req))
            .await
            .into_response();
        assert_eq!(
            state.monitor_hz_cache.lock().unwrap().refresh_count,
            refreshes_before + 3
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_browser_command_queue_fifo_and_overflow_fallback() {
        let q = BrowserCommandQueue::new();
        let c1 = q.push("set_fps", "48");
        let c2 = q.push("soft_gc", "");
        let c3 = q.push("auto_clean", "");
        assert_eq!((c1.seq, c2.seq, c3.seq), (1, 2, 3));

        // Strict FIFO delivery for ?seq=0 -> 1 -> 2 -> 3
        assert_eq!(q.next_after(0).unwrap(), c1);
        assert_eq!(q.next_after(1).unwrap(), c2);
        assert_eq!(q.next_after(2).unwrap(), c3);
        assert_eq!(q.next_after(3), None);

        // Overflow past COMMAND_QUEUE_CAP (32): push 35 more -> queue holds 7..=38
        for i in 0..35 {
            q.push("set_fps", format!("{}", 60 + i));
        }
        // seq=0 fell behind ring buffer (front=7 > 0+1) -> falls back to latest (seq=38)
        let fallback = q.next_after(0).unwrap();
        assert_eq!(fallback.seq, 38);
        assert_eq!(fallback.arg, "94");
        // seq=6 is adjacent to front=7 -> resumes FIFO at 7
        assert_eq!(q.next_after(6).unwrap().seq, 7);
    }

    #[tokio::test]
    async fn test_engine_resume_and_open_url_command_endpoint() {
        let dir = std::env::temp_dir().join(format!("lc_routes_resume_test_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open_in_memory().unwrap();
        let (theme_tx, _theme_rx) = watch::channel(UrlbarTheme::default());
        let autoclean = Arc::new(std::sync::Mutex::new(AutoCleanRuntimeState::load(
            dir.join("autoclean.json"),
        )));
        let governor = engine::MemoryGovernor::new();
        let state = AppState {
            db,
            theme_path: dir.join("theme.json"),
            session_path: dir.join("session.bin"),
            theme_tx,
            _theme_rx,
            cmd_queue: BrowserCommandQueue::new(),
            governor: governor.clone(),
            governor_wake: Arc::new(Notify::new()),
            last_monitor_hz: Arc::new(AtomicU32::new(60)),
            monitor_hz_cache: Arc::new(std::sync::Mutex::new(MonitorHzCache::default())),
            tor: crate::tor::TorManager::new(dir.clone()),
            updater: crate::updater::UpdateManager::new(),
            autoclean,
            autoclean_wake: Arc::new(Notify::new()),
            translator: Arc::new(engine::translator::TranslateEngine::default()),
        };

        let resp = engine_resume(State(state.clone())).await.into_response();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["ok"], true);
        assert_eq!(json["resumed"], 0);

        let cmd_resp = post_system_command(
            State(state.clone()),
            Json(CommandPostRequest {
                action: "open_url".to_string(),
                arg: String::new(),
                url: Some("https://example.com".to_string()),
            }),
        )
        .await
        .into_response();
        assert_eq!(cmd_resp.status(), StatusCode::OK);
        let cmd = state.cmd_queue.latest_or_default();
        assert_eq!(cmd.action, "open_url");
        assert_eq!(cmd.arg, "https://example.com");
        assert!(!state.governor.context_snapshot().minimized);
        // open_url on an already-visible window MUST be a no-op on CPU restore state
        assert!(!state.governor.has_recent_restore_for_test());

        let quit_resp = post_system_command(
            State(state.clone()),
            Json(CommandPostRequest {
                action: "quit".to_string(),
                arg: String::new(),
                url: None,
            }),
        )
        .await
        .into_response();
        assert_eq!(quit_resp.status(), StatusCode::OK);
        assert_eq!(state.cmd_queue.latest_or_default().action, "quit");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
