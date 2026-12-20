//! Самообновление LittleChrome для Windows через GitHub Releases (`rewoty/LittleChrome`).
//!
//! Использует чистый Win32 `winhttp.dll` (системный TLS + системный прокси Windows, без новых крейтов),
//! кэширует проверку обновлений на 30 минут, скачивает `LittleChrome-Setup-x64.exe` в `%TEMP%`
//! с отслеживанием прогресса (0..=100%), проверяет заголовок PE (`MZ`) и размер (> 5 МБ),
//! и запускает установщик отвязанным процессом с `--silent --relaunch`.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/rewoty/LittleChrome/releases/latest";
pub const SETUP_ASSET_NAME: &str = "LittleChrome-Setup-x64.exe";
pub const CHECK_CACHE_TTL: Duration = Duration::from_secs(30 * 60);
pub const MIN_INSTALLER_SIZE_BYTES: u64 = 5_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReleaseInfo {
    pub latest_version: String,
    pub release_url: String,
    pub download_url: String,
    pub asset_size: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateCheckResponse {
    pub ok: bool,
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub download_url: String,
    pub release_url: String,
    pub asset_size: u64,
    pub status: String,
    pub progress_pct: u8,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatusResponse {
    pub ok: bool,
    pub status: String,
    pub progress_pct: u8,
    pub latest_version: String,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubReleasePayload {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GitHubAssetPayload>,
}

#[derive(Debug, Deserialize)]
struct GitHubAssetPayload {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedHttpsUrl {
    host: String,
    port: u16,
    path_and_query: String,
    secure: bool,
}

fn parse_url(raw: &str) -> Result<ParsedHttpsUrl, String> {
    let trimmed = raw.trim();
    let (secure, default_port, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, 443u16, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, 80u16, r)
    } else {
        return Err(format!("Неподдерживаемая схема URL: {trimmed}"));
    };
    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => match rest.find('?') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        },
    };
    if authority.is_empty() {
        return Err("Пустой хост в URL".to_string());
    }
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        if let Ok(port_num) = p.parse::<u16>() {
            (h.to_string(), port_num)
        } else {
            (authority.to_string(), default_port)
        }
    } else {
        (authority.to_string(), default_port)
    };
    let path = if path_and_query.starts_with('/') {
        path_and_query.to_string()
    } else {
        format!("/{path_and_query}")
    };
    Ok(ParsedHttpsUrl {
        host,
        port,
        path_and_query: path,
        secure,
    })
}

/// Сравнивает две версии SemVer (допускает опциональный префикс `v`/`V` и суффикс `-prerelease`).
/// Например: `"v1.1.8" > "1.1.7"`, `"1.1.7-beta.1" < "1.1.7"`, `"v1.1.7" == "1.1.7"`.
pub fn compare_semver(a: &str, b: &str) -> Ordering {
    let split_ver = |raw: &str| -> (Vec<u64>, Option<String>) {
        let s = raw
            .trim()
            .strip_prefix('v')
            .or_else(|| raw.trim().strip_prefix('V'))
            .unwrap_or(raw.trim());
        let no_build = s.split('+').next().unwrap_or(s);
        let (core, pre) = match no_build.split_once('-') {
            Some((c, p)) if !p.trim().is_empty() => (c, Some(p.trim().to_ascii_lowercase())),
            _ => (no_build, None),
        };
        let nums: Vec<u64> = core
            .split('.')
            .map(|part| {
                let digits_end = part
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(part.len());
                part[..digits_end].parse::<u64>().unwrap_or(0)
            })
            .collect();
        (nums, pre)
    };

    let (nums_a, pre_a) = split_ver(a);
    let (nums_b, pre_b) = split_ver(b);
    let max_len = nums_a.len().max(nums_b.len());
    for i in 0..max_len {
        let va = *nums_a.get(i).unwrap_or(&0);
        let vb = *nums_b.get(i).unwrap_or(&0);
        let ord = va.cmp(&vb);
        if ord != Ordering::Equal {
            return ord;
        }
    }

    match (pre_a, pre_b) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(pa), Some(pb)) => pa.cmp(&pb),
    }
}

/// Извлекает версию, ссылку на релиз и ассет `LittleChrome-Setup-x64.exe` из ответа GitHub Releases API.
pub fn parse_github_release_json(raw: &str) -> Result<ReleaseInfo, String> {
    let payload: GitHubReleasePayload =
        serde_json::from_str(raw).map_err(|e| format!("Некорректный JSON ответа GitHub: {e}"))?;
    let latest_version = payload
        .tag_name
        .trim()
        .strip_prefix('v')
        .or_else(|| payload.tag_name.trim().strip_prefix('V'))
        .unwrap_or(payload.tag_name.trim())
        .to_string();
    if latest_version.is_empty() {
        return Err("В ответе GitHub Releases отсутствует tag_name".to_string());
    }
    let asset = payload
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(SETUP_ASSET_NAME));
    let (download_url, asset_size) = match asset {
        Some(a) => (a.browser_download_url.trim().to_string(), a.size),
        None => (String::new(), 0),
    };
    Ok(ReleaseInfo {
        latest_version,
        release_url: payload.html_url.trim().to_string(),
        download_url,
        asset_size,
    })
}

/// Проверяет, что скачанный файл — валидный Windows PE (`MZ`) и его размер строго больше `MIN_INSTALLER_SIZE_BYTES`.
pub fn verify_downloaded_installer(path: &Path) -> Result<u64, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("Не удалось прочитать метаданные файла обновления: {e}"))?;
    let size = meta.len();
    if size <= MIN_INSTALLER_SIZE_BYTES {
        return Err(format!(
            "Файл обновления слишком мал ({size} байт <= {MIN_INSTALLER_SIZE_BYTES} байт)"
        ));
    }
    let mut file = File::open(path)
        .map_err(|e| format!("Не удалось открыть файл обновления для проверки: {e}"))?;
    let mut magic = [0u8; 2];
    file.read_exact(&mut magic)
        .map_err(|e| format!("Не удалось прочитать заголовок PE: {e}"))?;
    if &magic != b"MZ" {
        return Err("Скачанный файл не является корректным Windows EXE (нет заголовка MZ)".into());
    }
    Ok(size)
}

fn sanitize_version_for_filename(ver: &str) -> String {
    let cleaned: String = ver
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(32)
        .collect();
    if cleaned.is_empty() {
        "latest".to_string()
    } else {
        cleaned
    }
}

#[cfg(target_os = "windows")]
mod winhttp_client {
    use super::{parse_url, CURRENT_VERSION};
    use std::ffi::c_void;

    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
    const WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP: u32 = 1;
    const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(
            psz_agent_w: *const u16,
            dw_access_type: u32,
            psz_proxy_w: *const u16,
            psz_proxy_bypass_w: *const u16,
            dw_flags: u32,
        ) -> *mut c_void;
        fn WinHttpSetTimeouts(
            h_internet: *mut c_void,
            n_resolve_timeout: i32,
            n_connect_timeout: i32,
            n_send_timeout: i32,
            n_receive_timeout: i32,
        ) -> i32;
        fn WinHttpConnect(
            h_session: *mut c_void,
            pswz_server_name: *const u16,
            n_server_port: u16,
            dw_reserved: u32,
        ) -> *mut c_void;
        fn WinHttpOpenRequest(
            h_connect: *mut c_void,
            pwsz_verb: *const u16,
            pwsz_object_name: *const u16,
            pwsz_version: *const u16,
            pwsz_referrer: *const u16,
            ppwsz_accept_types: *const *const u16,
            dw_flags: u32,
        ) -> *mut c_void;
        fn WinHttpSetOption(
            h_internet: *mut c_void,
            dw_option: u32,
            lp_buffer: *const c_void,
            dw_buffer_length: u32,
        ) -> i32;
        fn WinHttpSendRequest(
            h_request: *mut c_void,
            lpsz_headers: *const u16,
            dw_headers_length: u32,
            lp_optional: *mut c_void,
            dw_optional_length: u32,
            dw_total_length: u32,
            dw_context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(h_request: *mut c_void, lp_reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            h_request: *mut c_void,
            dw_info_level: u32,
            pwsz_name: *const u16,
            lp_buffer: *mut c_void,
            lpdw_buffer_length: *mut u32,
            lpdw_index: *mut u32,
        ) -> i32;
        fn WinHttpQueryDataAvailable(
            h_request: *mut c_void,
            lpdw_number_of_bytes_available: *mut u32,
        ) -> i32;
        fn WinHttpReadData(
            h_request: *mut c_void,
            lp_buffer: *mut c_void,
            dw_number_of_bytes_to_read: u32,
            lpdw_number_of_bytes_read: *mut u32,
        ) -> i32;
        fn WinHttpCloseHandle(h_internet: *mut c_void) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLastError() -> u32;
    }

    struct HInternet(*mut c_void);

    impl Drop for HInternet {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        let mut out: Vec<u16> = s.encode_utf16().collect();
        out.push(0);
        out
    }

    pub fn https_get_stream<F>(
        url: &str,
        extra_headers: Option<&str>,
        receive_timeout_ms: i32,
        mut on_chunk: F,
    ) -> Result<Option<u64>, String>
    where
        F: FnMut(&[u8], Option<u64>) -> Result<(), String>,
    {
        let parsed = parse_url(url)?;
        if !parsed.secure {
            return Err("Разрешены только HTTPS-запросы обновлений".to_string());
        }

        let ua = to_wide(&format!("LittleChrome/{CURRENT_VERSION}"));
        let session = unsafe {
            let mut h = WinHttpOpen(
                ua.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            );
            if h.is_null() {
                h = WinHttpOpen(
                    ua.as_ptr(),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                );
            }
            if h.is_null() {
                return Err(format!("WinHttpOpen error {}", GetLastError()));
            }
            let _ = WinHttpSetTimeouts(h, 10_000, 15_000, 15_000, receive_timeout_ms);
            HInternet(h)
        };

        let w_host = to_wide(&parsed.host);
        let connect = unsafe {
            let h = WinHttpConnect(session.0, w_host.as_ptr(), parsed.port, 0);
            if h.is_null() {
                return Err(format!("WinHttpConnect error {}", GetLastError()));
            }
            HInternet(h)
        };

        let w_verb = to_wide("GET");
        let w_path = to_wide(&parsed.path_and_query);
        let request = unsafe {
            let h = WinHttpOpenRequest(
                connect.0,
                w_verb.as_ptr(),
                w_path.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            );
            if h.is_null() {
                return Err(format!("WinHttpOpenRequest error {}", GetLastError()));
            }
            let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
            let _ = WinHttpSetOption(
                h,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&policy as *const u32) as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
            HInternet(h)
        };

        let w_headers = extra_headers.map(to_wide);
        unsafe {
            let (hdr_ptr, hdr_len) = match w_headers {
                Some(ref h) => (h.as_ptr(), (h.len().saturating_sub(1)) as u32),
                None => (std::ptr::null(), 0),
            };
            if WinHttpSendRequest(
                request.0,
                hdr_ptr,
                hdr_len,
                std::ptr::null_mut(),
                0,
                0,
                0,
            ) == 0
            {
                return Err(format!("WinHttpSendRequest error {}", GetLastError()));
            }
            if WinHttpReceiveResponse(request.0, std::ptr::null_mut()) == 0 {
                return Err(format!("WinHttpReceiveResponse error {}", GetLastError()));
            }

            let mut status_code: u32 = 0;
            let mut status_len: u32 = std::mem::size_of::<u32>() as u32;
            if WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&mut status_code as *mut u32) as *mut c_void,
                &mut status_len,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(format!("WinHttpQueryHeaders(status) error {}", GetLastError()));
            }
            if !(200..300).contains(&status_code) {
                return Err(format!("HTTP {status_code} от сервера обновлений"));
            }

            let mut cl_buf = [0u16; 64];
            let mut cl_bytes = (cl_buf.len() * 2) as u32;
            let content_length: Option<u64> = if WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_CONTENT_LENGTH,
                std::ptr::null(),
                cl_buf.as_mut_ptr() as *mut c_void,
                &mut cl_bytes,
                std::ptr::null_mut(),
            ) != 0
                && cl_bytes >= 2
            {
                let units = (cl_bytes as usize / 2).min(cl_buf.len());
                let trimmed = cl_buf[..units]
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(units);
                String::from_utf16_lossy(&cl_buf[..trimmed])
                    .trim()
                    .parse::<u64>()
                    .ok()
            } else {
                None
            };

            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let mut avail: u32 = 0;
                if WinHttpQueryDataAvailable(request.0, &mut avail) == 0 {
                    return Err(format!("WinHttpQueryDataAvailable error {}", GetLastError()));
                }
                if avail == 0 {
                    break;
                }
                let to_read = (avail as usize).min(buf.len()) as u32;
                let mut read_now: u32 = 0;
                if WinHttpReadData(
                    request.0,
                    buf.as_mut_ptr() as *mut c_void,
                    to_read,
                    &mut read_now,
                ) == 0
                {
                    return Err(format!("WinHttpReadData error {}", GetLastError()));
                }
                if read_now == 0 {
                    break;
                }
                on_chunk(&buf[..read_now as usize], content_length)?;
            }

            Ok(content_length)
        }
    }

    pub fn https_get_string(url: &str, extra_headers: Option<&str>) -> Result<String, String> {
        let mut out = Vec::with_capacity(16 * 1024);
        https_get_stream(url, extra_headers, 20_000, |chunk, _| {
            if out.len().saturating_add(chunk.len()) > 4 * 1024 * 1024 {
                return Err("Слишком большой ответ API обновлений".to_string());
            }
            out.extend_from_slice(chunk);
            Ok(())
        })?;
        String::from_utf8(out).map_err(|e| format!("Некорректная UTF-8 кодировка ответа: {e}"))
    }
}

#[cfg(not(target_os = "windows"))]
mod winhttp_client {
    pub fn https_get_stream<F>(
        _url: &str,
        _extra_headers: Option<&str>,
        _receive_timeout_ms: i32,
        _on_chunk: F,
    ) -> Result<Option<u64>, String>
    where
        F: FnMut(&[u8], Option<u64>) -> Result<(), String>,
    {
        Err("Самообновление поддерживается только на Windows".to_string())
    }

    pub fn https_get_string(_url: &str, _extra_headers: Option<&str>) -> Result<String, String> {
        Err("Самообновление поддерживается только на Windows".to_string())
    }
}

fn spawn_installer_detached(installer_path: &Path) -> Result<(), String> {
    use std::process::{Command, Stdio};

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

        let mut cmd = Command::new(installer_path);
        cmd.arg("--silent")
            .arg("--relaunch")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(
                CREATE_BREAKAWAY_FROM_JOB | CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS,
            );

        if cmd.spawn().is_ok() {
            return Ok(());
        }

        // Fallback, если текущий Job Object запрещает breakaway
        let mut fallback = Command::new(installer_path);
        fallback
            .arg("--silent")
            .arg("--relaunch")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
        fallback
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Не удалось запустить установщик обновления: {e}"))
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = installer_path;
        Err("Запуск установщика поддерживается только на Windows".to_string())
    }
}

struct UpdaterInner {
    cached_release: Option<(Instant, ReleaseInfo)>,
    status: String,
    latest_version: String,
    error: Option<String>,
}

#[derive(Clone)]
pub struct UpdateManager {
    inner: Arc<Mutex<UpdaterInner>>,
    progress_pct: Arc<AtomicU8>,
}

impl Default for UpdateManager {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(UpdaterInner {
                cached_release: None,
                status: "idle".to_string(),
                latest_version: String::new(),
                error: None,
            })),
            progress_pct: Arc::new(AtomicU8::new(0)),
        }
    }

    pub fn current_status(&self) -> UpdateStatusResponse {
        let pct = self.progress_pct.load(AtomicOrdering::Relaxed);
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        UpdateStatusResponse {
            ok: guard.status != "error",
            status: guard.status.clone(),
            progress_pct: pct,
            latest_version: guard.latest_version.clone(),
            error: guard.error.clone(),
        }
    }

    pub fn check_for_updates(&self, force: bool) -> UpdateCheckResponse {
        if !force {
            let cached = {
                let guard = match self.inner.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                guard.cached_release.as_ref().and_then(|(ts, rel)| {
                    if ts.elapsed() < CHECK_CACHE_TTL {
                        Some((rel.clone(), guard.status.clone(), guard.error.clone()))
                    } else {
                        None
                    }
                })
            };
            if let Some((rel, status, err)) = cached {
                return self.build_check_response(Ok(rel), status, err);
            }
        }

        let fetched = winhttp_client::https_get_string(
            GITHUB_LATEST_RELEASE_URL,
            Some("Accept: application/vnd.github+json\r\n"),
        )
        .and_then(|body| parse_github_release_json(&body));

        let (status, err) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if let Ok(ref rel) = fetched {
                guard.cached_release = Some((Instant::now(), rel.clone()));
                guard.latest_version = rel.latest_version.clone();
            }
            (guard.status.clone(), guard.error.clone())
        };

        self.build_check_response(fetched, status, err)
    }

    fn build_check_response(
        &self,
        res: Result<ReleaseInfo, String>,
        status: String,
        state_err: Option<String>,
    ) -> UpdateCheckResponse {
        let progress_pct = self.progress_pct.load(AtomicOrdering::Relaxed);
        match res {
            Ok(rel) => {
                let update_available =
                    compare_semver(&rel.latest_version, CURRENT_VERSION) == Ordering::Greater
                        && !rel.download_url.is_empty();
                UpdateCheckResponse {
                    ok: true,
                    current_version: CURRENT_VERSION.to_string(),
                    latest_version: rel.latest_version,
                    update_available,
                    download_url: rel.download_url,
                    release_url: rel.release_url,
                    asset_size: rel.asset_size,
                    status,
                    progress_pct,
                    error: state_err,
                }
            }
            Err(fetch_err) => UpdateCheckResponse {
                ok: false,
                current_version: CURRENT_VERSION.to_string(),
                latest_version: String::new(),
                update_available: false,
                download_url: String::new(),
                release_url: String::new(),
                asset_size: 0,
                status,
                progress_pct,
                error: Some(fetch_err),
            },
        }
    }

    pub fn start_install(&self) -> UpdateStatusResponse {
        // Если уже скачивается или устанавливается — не запускаем дубликат
        {
            let guard = match self.inner.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if guard.status == "downloading" || guard.status == "installing" {
                return UpdateStatusResponse {
                    ok: true,
                    status: guard.status.clone(),
                    progress_pct: self.progress_pct.load(AtomicOrdering::Relaxed),
                    latest_version: guard.latest_version.clone(),
                    error: guard.error.clone(),
                };
            }
        }

        // Берём кэшированный релиз или делаем свежую проверку
        let rel_opt = {
            let guard = match self.inner.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.cached_release.as_ref().map(|(_, r)| r.clone())
        };
        let release = match rel_opt {
            Some(r) if !r.download_url.is_empty() => r,
            _ => {
                let check = self.check_for_updates(true);
                if !check.ok || check.download_url.is_empty() {
                    let msg = check
                        .error
                        .unwrap_or_else(|| "Не найдена ссылка для скачивания установщика".into());
                    let mut guard = match self.inner.lock() {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                    guard.status = "error".to_string();
                    guard.error = Some(msg.clone());
                    self.progress_pct.store(0, AtomicOrdering::Relaxed);
                    return UpdateStatusResponse {
                        ok: false,
                        status: "error".to_string(),
                        progress_pct: 0,
                        latest_version: guard.latest_version.clone(),
                        error: Some(msg),
                    };
                }
                ReleaseInfo {
                    latest_version: check.latest_version,
                    release_url: check.release_url,
                    download_url: check.download_url,
                    asset_size: check.asset_size,
                }
            }
        };

        if !release.download_url.starts_with("https://") {
            let msg = "Ссылка загрузки обновления должна использовать HTTPS".to_string();
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.status = "error".to_string();
            guard.error = Some(msg.clone());
            self.progress_pct.store(0, AtomicOrdering::Relaxed);
            return UpdateStatusResponse {
                ok: false,
                status: "error".to_string(),
                progress_pct: 0,
                latest_version: release.latest_version,
                error: Some(msg),
            };
        }

        {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.status = "downloading".to_string();
            guard.latest_version = release.latest_version.clone();
            guard.error = None;
        }
        self.progress_pct.store(0, AtomicOrdering::Relaxed);

        let mgr = self.clone();
        std::thread::spawn(move || {
            mgr.run_download_and_install(release);
        });

        self.current_status()
    }

    fn set_error(&self, msg: String) {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        guard.status = "error".to_string();
        guard.error = Some(msg);
    }

    fn run_download_and_install(&self, release: ReleaseInfo) {
        let safe_ver = sanitize_version_for_filename(&release.latest_version);
        let dest_path: PathBuf =
            std::env::temp_dir().join(format!("LittleChrome-Update-{safe_ver}.exe"));
        let _ = std::fs::remove_file(&dest_path);

        let mut file = match File::create(&dest_path) {
            Ok(f) => f,
            Err(e) => {
                self.set_error(format!("Не удалось создать временный файл обновления: {e}"));
                return;
            }
        };

        let mut downloaded: u64 = 0;
        let expected_fallback = release.asset_size;
        let progress = Arc::clone(&self.progress_pct);

        let dl_res = winhttp_client::https_get_stream(
            &release.download_url,
            None,
            120_000,
            |chunk, content_len| {
                file.write_all(chunk)
                    .map_err(|e| format!("Ошибка записи установщика на диск: {e}"))?;
                downloaded = downloaded.saturating_add(chunk.len() as u64);
                let total = content_len.unwrap_or(expected_fallback);
                if total > 0 {
                    let pct = ((downloaded.saturating_mul(99)) / total).min(99) as u8;
                    progress.store(pct, AtomicOrdering::Relaxed);
                }
                Ok(())
            },
        );

        let _ = file.flush();
        drop(file);

        if let Err(e) = dl_res {
            let _ = std::fs::remove_file(&dest_path);
            self.set_error(format!("Ошибка загрузки обновления: {e}"));
            return;
        }

        if let Err(e) = verify_downloaded_installer(&dest_path) {
            let _ = std::fs::remove_file(&dest_path);
            self.set_error(e);
            return;
        }

        self.progress_pct.store(100, AtomicOrdering::Relaxed);
        {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.status = "installing".to_string();
            guard.error = None;
        }

        if let Err(e) = spawn_installer_detached(&dest_path) {
            self.set_error(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compare_semver_basic_and_prefixes() {
        assert_eq!(compare_semver("v1.1.8", "1.1.7"), Ordering::Greater);
        assert_eq!(compare_semver("1.1.7", "v1.1.8"), Ordering::Less);
        assert_eq!(compare_semver("v1.1.7", "1.1.7"), Ordering::Equal);
        assert_eq!(compare_semver("V1.2.0", "1.1.9"), Ordering::Greater);
        assert_eq!(compare_semver("1.1.10", "1.1.7"), Ordering::Greater);
        assert_eq!(compare_semver("2.0.0", "1.99.99"), Ordering::Greater);
        assert_eq!(compare_semver("1.1.7.0", "v1.1.7"), Ordering::Equal);
        assert_eq!(compare_semver("1.1.7-beta.1", "1.1.7"), Ordering::Less);
        assert_eq!(compare_semver("1.1.7", "1.1.7-rc.1"), Ordering::Greater);
    }

    #[test]
    fn test_parse_github_release_json() {
        let sample = r#"{
            "tag_name": "v1.2.0",
            "html_url": "https://github.com/rewoty/LittleChrome/releases/tag/v1.2.0",
            "assets": [
                {
                    "name": "LittleChrome-windows-x64.zip",
                    "browser_download_url": "https://github.com/rewoty/LittleChrome/releases/download/v1.2.0/LittleChrome-windows-x64.zip",
                    "size": 95000000
                },
                {
                    "name": "LittleChrome-Setup-x64.exe",
                    "browser_download_url": "https://github.com/rewoty/LittleChrome/releases/download/v1.2.0/LittleChrome-Setup-x64.exe",
                    "size": 96123456
                }
            ]
        }"#;
        let info = parse_github_release_json(sample).unwrap();
        assert_eq!(info.latest_version, "1.2.0");
        assert_eq!(
            info.release_url,
            "https://github.com/rewoty/LittleChrome/releases/tag/v1.2.0"
        );
        assert_eq!(
            info.download_url,
            "https://github.com/rewoty/LittleChrome/releases/download/v1.2.0/LittleChrome-Setup-x64.exe"
        );
        assert_eq!(info.asset_size, 96_123_456);

        // Missing setup asset still parses release cleanly with empty download_url
        let no_asset = r#"{ "tag_name": "v1.2.1", "html_url": "https://github.com/rewoty/LittleChrome/releases/tag/v1.2.1", "assets": [] }"#;
        let info2 = parse_github_release_json(no_asset).unwrap();
        assert_eq!(info2.latest_version, "1.2.1");
        assert!(info2.download_url.is_empty());
        assert_eq!(info2.asset_size, 0);
    }

    #[test]
    fn test_parse_url_and_verify_installer() {
        let p = parse_url(GITHUB_LATEST_RELEASE_URL).unwrap();
        assert!(p.secure);
        assert_eq!(p.host, "api.github.com");
        assert_eq!(p.port, 443);
        assert_eq!(p.path_and_query, "/repos/rewoty/LittleChrome/releases/latest");

        let tmp = std::env::temp_dir().join(format!("lc_upd_verify_{}.exe", std::process::id()));
        // Too small fails
        std::fs::write(&tmp, b"MZshort").unwrap();
        assert!(verify_downloaded_installer(&tmp).is_err());

        // Wrong magic fails even if large
        {
            let mut f = File::create(&tmp).unwrap();
            f.write_all(&vec![0x00u8; 5_000_064]).unwrap();
        }
        assert!(verify_downloaded_installer(&tmp).is_err());

        // Valid MZ + >5MB passes
        {
            let mut f = File::create(&tmp).unwrap();
            f.write_all(b"MZ").unwrap();
            f.write_all(&vec![0x90u8; 5_000_064]).unwrap();
        }
        assert!(verify_downloaded_installer(&tmp).is_ok());

        let _ = std::fs::remove_file(&tmp);
    }
}
