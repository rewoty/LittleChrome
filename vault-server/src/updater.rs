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

#[cfg(target_os = "windows")]
mod explorer_com {
    use std::ffi::c_void;
    use std::path::Path;

    const CLSCTX_LOCAL_SERVER: u32 = 0x4;
    const SWC_DESKTOP: i32 = 8;
    const SWFO_NEEDDISPATCH: i32 = 1;
    const SVGIO_BACKGROUND: u32 = 0;
    const VT_EMPTY: u16 = 0;
    const VT_I4: u16 = 3;
    const VT_BSTR: u16 = 8;
    const SW_SHOWNORMAL: usize = 1;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct ComVariant {
        pub vt: u16,
        pub r1: u16,
        pub r2: u16,
        pub r3: u16,
        pub val1: usize,
        pub val2: usize,
    }

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IShellWindowsVtbl {
        unk: IUnknownVtbl,
        _disp: [*const c_void; 4],
        _methods: [*const c_void; 8],
        find_window_sw: unsafe extern "system" fn(
            *mut c_void,
            *mut ComVariant,
            *mut ComVariant,
            i32,
            *mut i32,
            i32,
            *mut *mut c_void,
        ) -> i32,
    }

    #[repr(C)]
    struct IServiceProviderVtbl {
        unk: IUnknownVtbl,
        query_service: unsafe extern "system" fn(
            *mut c_void,
            *const Guid,
            *const Guid,
            *mut *mut c_void,
        ) -> i32,
    }

    #[repr(C)]
    struct IShellBrowserVtbl {
        unk: IUnknownVtbl,
        _ole_win: [*const c_void; 2],
        _methods: [*const c_void; 10],
        query_active_shell_view: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct IShellViewVtbl {
        unk: IUnknownVtbl,
        _ole_win: [*const c_void; 2],
        _methods: [*const c_void; 10],
        get_item_object:
            unsafe extern "system" fn(*mut c_void, u32, *const Guid, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct IShellFolderViewDualVtbl {
        unk: IUnknownVtbl,
        _disp: [*const c_void; 4],
        get_application: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct IShellDispatch2Vtbl {
        unk: IUnknownVtbl,
        _disp: [*const c_void; 4],
        _shell_disp: [*const c_void; 23],
        _is_restricted: *const c_void,
        shell_execute: unsafe extern "system" fn(
            *mut c_void,
            *mut u16,
            ComVariant,
            ComVariant,
            ComVariant,
            ComVariant,
        ) -> i32,
    }

    // CLSID_ShellWindows = {9BA05972-F6A8-11CF-A442-00A0C90A8F39}
    const CLSID_SHELL_WINDOWS: Guid = Guid {
        data1: 0x9BA0_5972,
        data2: 0xF6A8,
        data3: 0x11CF,
        data4: [0xA4, 0x42, 0x00, 0xA0, 0xC9, 0x0A, 0x8F, 0x39],
    };
    // IID_IShellWindows = {85CB6900-4D95-11CF-960C-0080C7F4EE85}
    const IID_SHELL_WINDOWS: Guid = Guid {
        data1: 0x85CB_6900,
        data2: 0x4D95,
        data3: 0x11CF,
        data4: [0x96, 0x0C, 0x00, 0x80, 0xC7, 0xF4, 0xEE, 0x85],
    };
    // IID_IDispatch = {00020400-0000-0000-C000-000000000046}
    const IID_IDISPATCH: Guid = Guid {
        data1: 0x0002_0400,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    // IID_IServiceProvider = {6D5140C1-7436-11CE-8034-00AA006009FA}
    const IID_SERVICE_PROVIDER: Guid = Guid {
        data1: 0x6D51_40C1,
        data2: 0x7436,
        data3: 0x11CE,
        data4: [0x80, 0x34, 0x00, 0xAA, 0x00, 0x60, 0x09, 0xFA],
    };
    // SID_STopLevelBrowser = {4C96BE40-915C-11CF-99D3-00AA004AE837}
    const SID_TOP_LEVEL_BROWSER: Guid = Guid {
        data1: 0x4C96_BE40,
        data2: 0x915C,
        data3: 0x11CF,
        data4: [0x99, 0xD3, 0x00, 0xAA, 0x00, 0x4A, 0xE8, 0x37],
    };
    // IID_IShellBrowser = {000214E2-0000-0000-C000-000000000046}
    const IID_SHELL_BROWSER: Guid = Guid {
        data1: 0x0002_14E2,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    // IID_IShellFolderViewDual = {E7A1AF80-4D96-11CF-960C-0080C7F4EE85}
    const IID_SHELL_FOLDER_VIEW_DUAL: Guid = Guid {
        data1: 0xE7A1_AF80,
        data2: 0x4D96,
        data3: 0x11CF,
        data4: [0x96, 0x0C, 0x00, 0x80, 0xC7, 0xF4, 0xEE, 0x85],
    };
    // IID_IShellDispatch2 = {A4C6892C-3BA9-11D2-9DEA-00C04FB16162}
    const IID_SHELL_DISPATCH2: Guid = Guid {
        data1: 0xA4C6_892C,
        data2: 0x3BA9,
        data3: 0x11D2,
        data4: [0x9D, 0xEA, 0x00, 0xC0, 0x4F, 0xB1, 0x61, 0x62],
    };

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, co_init: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    #[link(name = "oleaut32")]
    extern "system" {
        fn SysAllocString(psz: *const u16) -> *mut u16;
        fn SysFreeString(bstr: *mut u16);
    }

    struct ComInitGuard(bool);
    impl Drop for ComInitGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    unsafe fn release_com(ptr: *mut c_void) {
        if !ptr.is_null() {
            let vtbl = *(ptr as *const *const IUnknownVtbl);
            let _ = ((*vtbl).release)(ptr);
        }
    }

    fn alloc_bstr(s: &str) -> *mut u16 {
        let mut wide: Vec<u16> = s.encode_utf16().collect();
        wide.push(0);
        unsafe { SysAllocString(wide.as_ptr()) }
    }

    pub fn try_shell_execute(exe_path: &Path, args_str: &str) -> bool {
        let raw_file = exe_path.to_string_lossy();
        let file_str = raw_file.strip_prefix(r"\\?\").unwrap_or(&raw_file).to_string();
        let dir_str = exe_path
            .parent()
            .map(|p| {
                let raw = p.to_string_lossy();
                raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
            })
            .unwrap_or_default();

        unsafe {
            let hr_co = CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED);
            let _com_guard = ComInitGuard(hr_co == 0 || hr_co == 1);

            let mut p_shell_windows: *mut c_void = std::ptr::null_mut();
            let hr = CoCreateInstance(
                &CLSID_SHELL_WINDOWS,
                std::ptr::null_mut(),
                CLSCTX_LOCAL_SERVER,
                &IID_SHELL_WINDOWS,
                &mut p_shell_windows,
            );
            if hr < 0 || p_shell_windows.is_null() {
                return false;
            }

            let mut v_empty1 = ComVariant {
                vt: VT_EMPTY,
                ..Default::default()
            };
            let mut v_empty2 = ComVariant {
                vt: VT_EMPTY,
                ..Default::default()
            };
            let mut hwnd: i32 = 0;
            let mut p_disp_browser: *mut c_void = std::ptr::null_mut();
            let sw_vtbl = *(p_shell_windows as *const *const IShellWindowsVtbl);
            let hr_find = ((*sw_vtbl).find_window_sw)(
                p_shell_windows,
                &mut v_empty1,
                &mut v_empty2,
                SWC_DESKTOP,
                &mut hwnd,
                SWFO_NEEDDISPATCH,
                &mut p_disp_browser,
            );
            release_com(p_shell_windows);
            if hr_find < 0 || p_disp_browser.is_null() {
                return false;
            }

            let mut p_sp: *mut c_void = std::ptr::null_mut();
            let disp_vtbl = *(p_disp_browser as *const *const IUnknownVtbl);
            let hr_sp = ((*disp_vtbl).query_interface)(
                p_disp_browser,
                &IID_SERVICE_PROVIDER,
                &mut p_sp,
            );
            release_com(p_disp_browser);
            if hr_sp < 0 || p_sp.is_null() {
                return false;
            }

            let mut p_browser: *mut c_void = std::ptr::null_mut();
            let sp_vtbl = *(p_sp as *const *const IServiceProviderVtbl);
            let hr_sb = ((*sp_vtbl).query_service)(
                p_sp,
                &SID_TOP_LEVEL_BROWSER,
                &IID_SHELL_BROWSER,
                &mut p_browser,
            );
            release_com(p_sp);
            if hr_sb < 0 || p_browser.is_null() {
                return false;
            }

            let mut p_view: *mut c_void = std::ptr::null_mut();
            let sb_vtbl = *(p_browser as *const *const IShellBrowserVtbl);
            let hr_sv = ((*sb_vtbl).query_active_shell_view)(p_browser, &mut p_view);
            release_com(p_browser);
            if hr_sv < 0 || p_view.is_null() {
                return false;
            }

            let mut p_disp_view: *mut c_void = std::ptr::null_mut();
            let sv_vtbl = *(p_view as *const *const IShellViewVtbl);
            let hr_item = ((*sv_vtbl).get_item_object)(
                p_view,
                SVGIO_BACKGROUND,
                &IID_IDISPATCH,
                &mut p_disp_view,
            );
            release_com(p_view);
            if hr_item < 0 || p_disp_view.is_null() {
                return false;
            }

            let mut p_folder_view: *mut c_void = std::ptr::null_mut();
            let dv_vtbl = *(p_disp_view as *const *const IUnknownVtbl);
            let hr_fv = ((*dv_vtbl).query_interface)(
                p_disp_view,
                &IID_SHELL_FOLDER_VIEW_DUAL,
                &mut p_folder_view,
            );
            release_com(p_disp_view);
            if hr_fv < 0 || p_folder_view.is_null() {
                return false;
            }

            let mut p_disp_app: *mut c_void = std::ptr::null_mut();
            let fv_vtbl = *(p_folder_view as *const *const IShellFolderViewDualVtbl);
            let hr_app = ((*fv_vtbl).get_application)(p_folder_view, &mut p_disp_app);
            release_com(p_folder_view);
            if hr_app < 0 || p_disp_app.is_null() {
                return false;
            }

            let mut p_dispatch2: *mut c_void = std::ptr::null_mut();
            let da_vtbl = *(p_disp_app as *const *const IUnknownVtbl);
            let hr_d2 = ((*da_vtbl).query_interface)(
                p_disp_app,
                &IID_SHELL_DISPATCH2,
                &mut p_dispatch2,
            );
            release_com(p_disp_app);
            if hr_d2 < 0 || p_dispatch2.is_null() {
                return false;
            }

            let bstr_file = alloc_bstr(&file_str);
            let bstr_args = alloc_bstr(args_str);
            let bstr_dir = alloc_bstr(&dir_str);
            let bstr_op = alloc_bstr("open");

            let v_args = ComVariant {
                vt: VT_BSTR,
                val1: bstr_args as usize,
                ..Default::default()
            };
            let v_dir = ComVariant {
                vt: VT_BSTR,
                val1: bstr_dir as usize,
                ..Default::default()
            };
            let v_op = ComVariant {
                vt: VT_BSTR,
                val1: bstr_op as usize,
                ..Default::default()
            };
            let v_show = ComVariant {
                vt: VT_I4,
                val1: SW_SHOWNORMAL,
                ..Default::default()
            };

            let d2_vtbl = *(p_dispatch2 as *const *const IShellDispatch2Vtbl);
            let hr_exec =
                ((*d2_vtbl).shell_execute)(p_dispatch2, bstr_file, v_args, v_dir, v_op, v_show);

            if !bstr_file.is_null() {
                SysFreeString(bstr_file);
            }
            if !bstr_args.is_null() {
                SysFreeString(bstr_args);
            }
            if !bstr_dir.is_null() {
                SysFreeString(bstr_dir);
            }
            if !bstr_op.is_null() {
                SysFreeString(bstr_op);
            }
            release_com(p_dispatch2);

            hr_exec >= 0
        }
    }
}

fn watch_spawned_child_briefly(
    mut child: std::process::Child,
    max_wait: Duration,
) -> Result<(), String> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                return Err(format!(
                    "Установщик обновления завершился с ошибкой (код {:?})",
                    status.code()
                ));
            }
            Ok(None) => {
                if start.elapsed() >= max_wait {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return Ok(()),
        }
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
        const WATCH_WINDOW: Duration = Duration::from_millis(500);

        // 1. Основной путь: отвязанный процесс с breakaway из Job Object vault-server
        let mut cmd = Command::new(installer_path);
        cmd.arg("--silent")
            .arg("--relaunch")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(
                CREATE_BREAKAWAY_FROM_JOB | CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS,
            );

        if let Ok(child) = cmd.spawn() {
            return watch_spawned_child_briefly(child, WATCH_WINDOW);
        }

        // 2. Если родительский Job Object запрещает breakaway — делегируем запуск Explorer COM
        //    (IShellDispatch2::ShellExecute), чтобы установщик жил под explorer.exe вне нашего Job Object!
        if explorer_com::try_shell_execute(installer_path, "--silent --relaunch") {
            return Ok(());
        }

        // 3. Последний резервный путь (если Explorer COM недоступен)
        let mut fallback = Command::new(installer_path);
        fallback
            .arg("--silent")
            .arg("--relaunch")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
        let child = fallback
            .spawn()
            .map_err(|e| format!("Не удалось запустить установщик обновления: {e}"))?;
        watch_spawned_child_briefly(child, WATCH_WINDOW)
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
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let pct = self.progress_pct.load(AtomicOrdering::Acquire);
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
                let pct = self.progress_pct.load(AtomicOrdering::Acquire);
                guard.cached_release.as_ref().and_then(|(ts, rel)| {
                    if ts.elapsed() < CHECK_CACHE_TTL {
                        Some((rel.clone(), guard.status.clone(), guard.error.clone(), pct))
                    } else {
                        None
                    }
                })
            };
            if let Some((rel, status, err, pct)) = cached {
                return self.build_check_response(Ok(rel), status, err, pct);
            }
        }

        let fetched = winhttp_client::https_get_string(
            GITHUB_LATEST_RELEASE_URL,
            Some("Accept: application/vnd.github+json\r\n"),
        )
        .and_then(|body| parse_github_release_json(&body));

        let (status, err, pct) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if let Ok(ref rel) = fetched {
                guard.cached_release = Some((Instant::now(), rel.clone()));
                guard.latest_version = rel.latest_version.clone();
            }
            let pct = self.progress_pct.load(AtomicOrdering::Acquire);
            (guard.status.clone(), guard.error.clone(), pct)
        };

        self.build_check_response(fetched, status, err, pct)
    }

    fn build_check_response(
        &self,
        res: Result<ReleaseInfo, String>,
        status: String,
        state_err: Option<String>,
        progress_pct: u8,
    ) -> UpdateCheckResponse {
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

        self.set_downloading(&release.latest_version);

        let mgr = self.clone();
        std::thread::spawn(move || {
            mgr.run_download_and_install(release);
        });

        self.current_status()
    }

    fn set_downloading(&self, latest_version: &str) {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        guard.status = "downloading".to_string();
        guard.latest_version = latest_version.to_string();
        guard.error = None;
        self.progress_pct.store(0, AtomicOrdering::Release);
    }

    fn set_installing(&self) {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        guard.status = "installing".to_string();
        guard.error = None;
        self.progress_pct.store(100, AtomicOrdering::Release);
    }

    fn set_error(&self, msg: String) {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        guard.status = "error".to_string();
        guard.error = Some(msg);
        self.progress_pct.store(0, AtomicOrdering::Release);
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

        self.set_installing();

        if let Err(e) = spawn_installer_detached(&dest_path) {
            let _ = std::fs::remove_file(&dest_path);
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

    #[test]
    fn test_update_manager_state_transitions_atomic_and_error_resets_progress() {
        let mgr = UpdateManager::new();

        let s0 = mgr.current_status();
        assert!(s0.ok);
        assert_eq!(s0.status, "idle");
        assert_eq!(s0.progress_pct, 0);
        assert!(s0.error.is_none());

        mgr.set_downloading("1.2.0");
        let s1 = mgr.current_status();
        assert!(s1.ok);
        assert_eq!(s1.status, "downloading");
        assert_eq!(s1.progress_pct, 0);
        assert_eq!(s1.latest_version, "1.2.0");

        mgr.progress_pct.store(99, AtomicOrdering::Relaxed);
        let s2 = mgr.current_status();
        assert_eq!(s2.status, "downloading");
        assert_eq!(s2.progress_pct, 99);

        mgr.set_installing();
        let s3 = mgr.current_status();
        assert!(s3.ok);
        assert_eq!(s3.status, "installing");
        assert_eq!(s3.progress_pct, 100);
        assert!(s3.error.is_none());

        mgr.set_error("Не удалось запустить установщик".to_string());
        let s4 = mgr.current_status();
        assert!(!s4.ok);
        assert_eq!(s4.status, "error");
        assert_eq!(s4.progress_pct, 0);
        assert_eq!(
            s4.error.as_deref(),
            Some("Не удалось запустить установщик")
        );
    }

    #[test]
    fn test_update_manager_never_exposes_downloading_100_under_concurrent_polling() {
        use std::sync::atomic::AtomicBool;

        let mgr = UpdateManager::new();
        let stop = Arc::new(AtomicBool::new(false));
        let mgr_reader = mgr.clone();
        let stop_reader = Arc::clone(&stop);

        let reader = std::thread::spawn(move || {
            while !stop_reader.load(AtomicOrdering::Relaxed) {
                let st = mgr_reader.current_status();
                assert!(
                    !(st.status == "downloading" && st.progress_pct == 100),
                    "current_status() must never return downloading with progress_pct == 100"
                );
                assert!(
                    !(st.status == "installing" && st.progress_pct != 100),
                    "current_status() must expose progress_pct == 100 once installing"
                );
                assert!(
                    !(st.status == "error" && st.progress_pct != 0),
                    "current_status() must reset progress_pct == 0 in error state"
                );
            }
        });

        for _ in 0..500 {
            mgr.set_downloading("1.2.0");
            mgr.progress_pct.store(99, AtomicOrdering::Relaxed);
            mgr.set_installing();
            mgr.set_error("err".to_string());
        }

        stop.store(true, AtomicOrdering::Relaxed);
        reader.join().unwrap();
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_watch_spawned_child_briefly_detects_immediate_crash_and_running_child() {
        // Immediate non-zero exit must be reported as Err
        let mut fail_cmd = std::process::Command::new("cmd.exe");
        fail_cmd.args(["/C", "exit 7"]);
        let fail_child = fail_cmd.spawn().unwrap();
        let fail_res = watch_spawned_child_briefly(fail_child, Duration::from_millis(500));
        assert!(fail_res.is_err());

        // Long-running process stays alive across watch window -> Ok(())
        let mut run_cmd = std::process::Command::new("sort.exe");
        run_cmd
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let mut run_child = run_cmd.spawn().unwrap();
        let pid = run_child.id();
        let run_res = watch_spawned_child_briefly(
            std::mem::replace(&mut run_child, std::process::Command::new("cmd.exe").args(["/C", "exit 0"]).spawn().unwrap()),
            Duration::from_millis(120),
        );
        // Clean up the dummy cmd child and real sort.exe child
        let _ = run_child.wait();
        assert!(run_res.is_ok());

        // Terminate the still-running sort.exe by PID via taskkill/OpenProcess
        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
            fn TerminateProcess(h: *mut std::ffi::c_void, code: u32) -> i32;
            fn WaitForSingleObject(h: *mut std::ffi::c_void, ms: u32) -> u32;
            fn CloseHandle(h: *mut std::ffi::c_void) -> i32;
        }
        unsafe {
            let h = OpenProcess(0x0001 | 0x0010_0000, 0, pid);
            if !h.is_null() {
                let _ = TerminateProcess(h, 0);
                let _ = WaitForSingleObject(h, 2000);
                let _ = CloseHandle(h);
            }
        }
    }
}
