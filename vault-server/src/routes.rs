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
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{watch, Notify};
use uuid::Uuid;

const SESSION_TTL_DAYS: i64 = 365;
const MAX_CIPHERTEXT_LEN: usize = 16 * 1024 * 1024; // 16 MB

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BrowserCommand {
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub arg: String,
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

#[derive(Clone)]
pub struct AppState {
    pub db: Database,
    pub theme_path: PathBuf,
    pub session_path: PathBuf,
    pub theme_tx: watch::Sender<UrlbarTheme>,
    pub _theme_rx: watch::Receiver<UrlbarTheme>,
    pub cmd_tx: watch::Sender<BrowserCommand>,
    pub _cmd_rx: watch::Receiver<BrowserCommand>,
    pub governor: engine::MemoryGovernor,
    pub governor_wake: Arc<Notify>,
    pub tor: crate::tor::TorManager,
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

/// Нативное Rust-сжатие памяти Gecko (ProcessMemoryPriority + EcoQoS + K32EmptyWorkingSet).
/// Поддерживает режимы `all`, `background`, `post_load`, `tray_minimize`, `tray_restore`.
pub async fn engine_purge(
    State(state): State<AppState>,
    payload: Option<Json<EnginePurgeRequest>>,
) -> impl IntoResponse {
    let req = payload.map(|j| j.0).unwrap_or_default();
    let mode = match req.mode.trim().to_ascii_lowercase().as_str() {
        "post_load" | "post-load" => engine::PurgeMode::PostLoad,
        "tray_minimize" | "tray-minimize" => engine::PurgeMode::TrayMinimize,
        "tray_restore" | "tray-restore" => engine::PurgeMode::TrayRestore,
        "background" | "no-gpu" => engine::PurgeMode::Background,
        _ => engine::PurgeMode::All,
    };
    let exclude_pids = req.exclude_pids;
    let gov = state.governor.clone();
    let res = tokio::task::spawn_blocking(move || gov.purge_with_mode(mode, &exclude_pids))
        .await
        .unwrap_or_else(|_| state.governor.purge_with_mode(mode, &[]));
    ([(header::CACHE_CONTROL, "no-store")], Json(res))
}

/// Приём контекста браузера (parent_pid, active_tab_pid, audible_pids, dragging, focused, minimized, just_restored)
/// от `littlechrome-bootstrap.js` для адаптивного губернатора памяти.
pub async fn engine_context(
    State(state): State<AppState>,
    Json(ctx): Json<engine::BrowserContext>,
) -> impl IntoResponse {
    let lifted_restore = !ctx.minimized && (ctx.just_restored || ctx.focused);
    if state.governor.update_context(ctx) {
        if lifted_restore {
            let gov = state.governor.clone();
            let _ = tokio::task::spawn_blocking(move || gov.lift_foreground_controls()).await;
        }
        state.governor_wake.notify_one();
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "ok": true })),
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
    let prev = state.cmd_tx.borrow().clone();
    let arg_val = if !req.arg.trim().is_empty() {
        req.arg.trim().to_string()
    } else {
        req.url.unwrap_or_default().trim().to_string()
    };
    let next = BrowserCommand {
        seq: prev.seq.saturating_add(1),
        action: req.action.trim().to_string(),
        arg: arg_val,
    };
    let _ = state.cmd_tx.send(next.clone());
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "ok": true, "seq": next.seq })),
    )
}

fn json_utf8_no_store<T: Serialize>(value: &T) -> Response {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    (
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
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
            let next_seq = state.cmd_tx.borrow().seq.saturating_add(1);
            let _ = state.cmd_tx.send(BrowserCommand {
                seq: next_seq,
                action: "icon_updated".to_string(),
                arg: report.preview_data_url.clone(),
            });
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
            let next_seq = state.cmd_tx.borrow().seq.saturating_add(1);
            let _ = state.cmd_tx.send(BrowserCommand {
                seq: next_seq,
                action: "icon_updated".to_string(),
                arg: String::new(),
            });
            json_utf8_no_store(&report)
        }
        Err(err) => json_utf8_no_store(&serde_json::json!({
            "ok": false,
            "error": err,
        })),
    }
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
    let mut rx = state.cmd_tx.subscribe();
    let Some(known) = q.seq else {
        let cur = rx.borrow().clone();
        return ([(header::CACHE_CONTROL, "no-store")], Json(cur));
    };
    {
        let cur = rx.borrow().clone();
        if cur.seq > known {
            return ([(header::CACHE_CONTROL, "no-store")], Json(cur));
        }
    }
    let _ = tokio::time::timeout(std::time::Duration::from_secs(240), rx.changed()).await;
    let cur = rx.borrow().clone();
    ([(header::CACHE_CONTROL, "no-store")], Json(cur))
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
