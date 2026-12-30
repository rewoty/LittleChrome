#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Установщик LittleChrome для Windows x64 (`LittleChrome-Setup-x64.exe`).
//!
//! Возможности:
//! - Установка без прав администратора в `%LOCALAPPDATA%\Programs\LittleChrome\`.
//! - Разделение программы и данных пользователя: профиль, пароли и настройки хранятся в
//!   `%LOCALAPPDATA%\LittleChrome\UserData\` (маркер `.installed`), поэтому любые обновления
//!   устанавливаются поверх БЕЗ потери данных!
//! - Автоматическая регистрация LittleChrome в Windows (Браузер по умолчанию, протоколы http/https,
//!   .html/.pdf, Меню «Пуск» с AppUserModelID `LittleChrome.Browser`, ярлык на Рабочем столе и
//!   запись в «Установленные приложения»).
//! - Поддерживает режим самораспаковывающегося установщика (приклеенный ZIP-архив с 16-байтным
//!   подвалом `LCSETUP1` + `u64 offset`), режим установки из локальной папки, `--silent` и `--uninstall`.

use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;
#[cfg(target_os = "windows")]
const DETACHED_PROCESS: u32 = 0x0000_0008;
#[cfg(target_os = "windows")]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
#[cfg(target_os = "windows")]
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InstallerFlags {
    silent: bool,
    uninstall: bool,
    relaunch: bool,
}

fn parse_installer_flags(args: &[String]) -> InstallerFlags {
    InstallerFlags {
        silent: args.iter().any(|a| a == "--silent" || a == "/S" || a == "-s"),
        uninstall: args.iter().any(|a| a == "--uninstall" || a == "/uninstall"),
        relaunch: args.iter().any(|a| a == "--relaunch" || a == "/relaunch"),
    }
}

fn spawn_installed_browser_detached(exe_path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new(exe_path);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(
                CREATE_BREAKAWAY_FROM_JOB | CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS,
            );
        if cmd.spawn().is_ok() {
            return;
        }
        let mut fallback = Command::new(exe_path);
        fallback
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
        let _ = fallback.spawn();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = Command::new(exe_path).spawn();
    }
}

const PAYLOAD_MAGIC: &[u8; 8] = b"LCSETUP1";
const FOOTER_LEN: u64 = 16;

const AUTOCONFIG_JS_CONTENT: &str = concat!(
    "pref(\"general.config.filename\", \"littlechrome.cfg\");\n",
    "pref(\"general.config.obscure_value\", 0);\n",
);

const LITTLECHROME_CFG_CONTENT: &str = concat!(
    "// LittleChrome built-in default preferences (user choices in about:preferences persist)\n",
    "defaultPref(\"browser.launcherProcess.enabled\", false);\n",
    "defaultPref(\"dom.security.https_only_mode\", true);\n",
    "defaultPref(\"dom.security.https_only_mode.upgrade_local\", false);\n",
    "defaultPref(\"dom.security.https_only_mode_pbm\", false);\n",
    "defaultPref(\"dom.security.https_only_mode_ever_enabled\", true);\n",
    "defaultPref(\"dom.security.https_only_mode_ever_enabled_pbm\", false);\n",
    "defaultPref(\"signon.rememberSignons\", false);\n",
    "defaultPref(\"signon.autofillForms\", false);\n",
    "defaultPref(\"signon.generation.enabled\", false);\n",
    "defaultPref(\"signon.management.page.breach-alerts.enabled\", false);\n",
    "defaultPref(\"datareporting.healthreport.uploadEnabled\", false);\n",
    "defaultPref(\"datareporting.usage.uploadEnabled\", false);\n",
    "defaultPref(\"datareporting.policy.dataSubmissionEnabled\", false);\n",
    "defaultPref(\"datareporting.policy.dataSubmissionPolicyBypassNotification\", true);\n",
    "lockPref(\"telemetry.fog.init_on_shutdown\", false);\n",
    "defaultPref(\"toolkit.telemetry.enabled\", false);\n",
    "defaultPref(\"toolkit.telemetry.unified\", false);\n",
    "defaultPref(\"toolkit.telemetry.shutdownPingSender.enabled\", false);\n",
    "defaultPref(\"app.normandy.enabled\", false);\n",
    "defaultPref(\"app.shield.optoutstudies.enabled\", false);\n",
    "defaultPref(\"nimbus.rollouts.enabled\", false);\n",
    "lockPref(\"app.update.auto\", false);\n",
    "lockPref(\"app.update.url\", \"\");\n",
    "defaultPref(\"app.update.url.manual\", \"\");\n",
    "defaultPref(\"app.update.url.details\", \"\");\n",
    "defaultPref(\"app.update.background.enabled\", false);\n",
    "defaultPref(\"app.update.background.scheduling.enabled\", false);\n",
    "defaultPref(\"app.update.background.messaging.targeting.snapshot.intervalSec\", 2147483);\n",
    "defaultPref(\"browser.newtabpage.ping.enabled\", false);\n",
    "defaultPref(\"browser.newtabpage.activity-stream.newtabWallpapers.enabled\", false);\n",
    "defaultPref(\"browser.newtabpage.activity-stream.newtabWallpapers.customWallpaper.enabled\", false);\n",
);

#[cfg(target_os = "windows")]
mod win_ui {
    use std::ffi::c_void;

    pub const MB_OK: u32 = 0x0000_0000;
    pub const MB_YESNO: u32 = 0x0000_0004;
    pub const MB_ICONERROR: u32 = 0x0000_0010;
    pub const MB_ICONQUESTION: u32 = 0x0000_0020;
    pub const MB_ICONINFORMATION: u32 = 0x0000_0040;
    pub const MB_DEFBUTTON2: u32 = 0x0000_0100;
    pub const IDYES: i32 = 6;

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            hwnd: *mut c_void,
            text: *const u16,
            caption: *const u16,
            flags: u32,
        ) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            operation: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show_cmd: i32,
        ) -> isize;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        let mut v: Vec<u16> = s.encode_utf16().collect();
        v.push(0);
        v
    }

    pub fn msg_box(title: &str, text: &str, flags: u32) -> i32 {
        let t = to_wide(title);
        let m = to_wide(text);
        unsafe { MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), flags) }
    }

    pub fn open_shell_uri(uri: &str) {
        let op = to_wide("open");
        let target = to_wide(uri);
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win_ui {
    pub const MB_OK: u32 = 0;
    pub const MB_YESNO: u32 = 4;
    pub const MB_ICONERROR: u32 = 16;
    pub const MB_ICONQUESTION: u32 = 32;
    pub const MB_ICONINFORMATION: u32 = 64;
    pub const MB_DEFBUTTON2: u32 = 256;
    pub const IDYES: i32 = 6;

    pub fn msg_box(_title: &str, _text: &str, _flags: u32) -> i32 {
        IDYES
    }
    pub fn open_shell_uri(_uri: &str) {}
}

fn default_install_dir() -> Result<PathBuf, String> {
    let local = std::env::var("LOCALAPPDATA")
        .map_err(|_| "Не найдена переменная среды LOCALAPPDATA".to_string())?;
    Ok(PathBuf::from(local).join("Programs").join("LittleChrome"))
}

fn default_user_data_dir() -> Result<PathBuf, String> {
    let local = std::env::var("LOCALAPPDATA")
        .map_err(|_| "Не найдена переменная среды LOCALAPPDATA".to_string())?;
    Ok(PathBuf::from(local).join("LittleChrome").join("UserData"))
}

/// Проверяет наличие приклеенного ZIP-архива в конце текущего exe-файла (`LCSETUP1` + `u64 offset`).
fn detect_embedded_payload_offset(exe_path: &Path) -> Option<u64> {
    let mut f = File::open(exe_path).ok()?;
    let total_len = f.metadata().ok()?.len();
    if total_len <= FOOTER_LEN + 64 {
        return None;
    }
    f.seek(SeekFrom::End(-(FOOTER_LEN as i64))).ok()?;
    let mut footer = [0u8; 16];
    f.read_exact(&mut footer).ok()?;
    if &footer[0..8] != PAYLOAD_MAGIC {
        return None;
    }
    let offset = u64::from_le_bytes(footer[8..16].try_into().ok()?);
    if offset > 1024 && offset < total_len - FOOTER_LEN {
        Some(offset)
    } else {
        None
    }
}

/// Копирует чистый бинарник установщика (БЕЗ 100+ МБ приклеенного ZIP) в `Uninstall.exe`.
fn write_clean_uninstaller_copy(self_exe: &Path, dst_uninstaller: &Path) -> Result<(), String> {
    let stub_len = detect_embedded_payload_offset(self_exe);
    let mut src = File::open(self_exe)
        .map_err(|e| format!("Не удалось открыть установщик для копирования Uninstall.exe: {e}"))?;
    let mut dst = File::create(dst_uninstaller)
        .map_err(|e| format!("Не удалось создать Uninstall.exe: {e}"))?;

    if let Some(limit) = stub_len {
        let mut limited = src.take(limit);
        std::io::copy(&mut limited, &mut dst)
            .map_err(|e| format!("Ошибка записи Uninstall.exe: {e}"))?;
    } else {
        std::io::copy(&mut src, &mut dst)
            .map_err(|e| format!("Ошибка копирования Uninstall.exe: {e}"))?;
    }
    let _ = dst.flush();
    Ok(())
}

/// Извлекает встроенный ZIP-архив из хвоста exe во временную папку и возвращает путь к корню пакета.
fn extract_embedded_payload(self_exe: &Path, offset: u64) -> Result<(PathBuf, PathBuf), String> {
    let temp_root = std::env::temp_dir().join(format!("LittleChrome-Setup-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp_root);
    fs::create_dir_all(&temp_root)
        .map_err(|e| format!("Не удалось создать временную папку распаковки: {e}"))?;

    let zip_path = temp_root.join("payload.zip");
    {
        let mut src = File::open(self_exe)
            .map_err(|e| format!("Не удалось открыть установщик: {e}"))?;
        let total = src.metadata().map_err(|e| e.to_string())?.len();
        let zip_len = total
            .checked_sub(offset + FOOTER_LEN)
            .ok_or_else(|| "Повреждённый архив установщика".to_string())?;
        src.seek(SeekFrom::Start(offset))
            .map_err(|e| e.to_string())?;
        let mut dst = File::create(&zip_path)
            .map_err(|e| format!("Не удалось создать временный ZIP: {e}"))?;
        let mut limited = src.take(zip_len);
        std::io::copy(&mut limited, &mut dst)
            .map_err(|e| format!("Ошибка извлечения архива: {e}"))?;
    }

    let extract_dir = temp_root.join("extracted");
    fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;

    // Windows 10/11 встроенный bsdtar (C:\Windows\System32\tar.exe) распаковывает ZIP в 5× быстрее Expand-Archive
    let mut tar_cmd = Command::new("tar.exe");
    tar_cmd
        .arg("-xf")
        .arg(&zip_path)
        .arg("-C")
        .arg(&extract_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    tar_cmd.creation_flags(CREATE_NO_WINDOW);

    let tar_ok = matches!(tar_cmd.status(), Ok(st) if st.success());
    if !tar_ok {
        let mut ps = Command::new("powershell.exe");
        ps.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                zip_path.display().to_string().replace('\'', "''"),
                extract_dir.display().to_string().replace('\'', "''"),
            ),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        ps.creation_flags(CREATE_NO_WINDOW);

        let st = ps
            .status()
            .map_err(|e| format!("Не удалось распаковать архив LittleChrome: {e}"))?;
        if !st.success() {
            return Err("Ошибка распаковки встроенного архива LittleChrome.".into());
        }
    }

    let _ = fs::remove_file(&zip_path);

    let payload_root = if extract_dir.join("LittleChrome").join("firefox-profile").is_dir() {
        extract_dir.join("LittleChrome")
    } else if extract_dir.join("firefox-profile").is_dir() {
        extract_dir
    } else {
        return Err("В архиве установщика не найдены файлы LittleChrome.".into());
    };

    Ok((temp_root, payload_root))
}

fn locate_adjacent_source(self_exe: &Path) -> Option<PathBuf> {
    let mut cur = self_exe.parent().map(Path::to_path_buf);
    while let Some(d) = cur {
        if d.join("firefox-profile").is_dir() && d.join("extension").is_dir() {
            return Some(d);
        }
        cur = d.parent().map(Path::to_path_buf);
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("firefox-profile").is_dir() && cwd.join("extension").is_dir() {
            return Some(cwd);
        }
    }
    None
}

fn normalize_install_dir_prefix(install_dir: &Path) -> String {
    let raw = install_dir.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let mut norm = stripped.replace('/', "\\").to_ascii_lowercase();
    while norm.ends_with('\\') {
        norm.pop();
    }
    if !norm.is_empty() {
        norm.push('\\');
    }
    norm
}

fn exe_matches_install_dir(exe_path: &str, normalized_prefix: &str) -> bool {
    if normalized_prefix.is_empty() {
        return false;
    }
    let trimmed = exe_path.trim();
    let stripped = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    let norm_exe = stripped.replace('/', "\\").to_ascii_lowercase();
    norm_exe.starts_with(normalized_prefix)
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    let hay_lc = haystack.to_ascii_lowercase();
    let needle_lc = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut pos = 0usize;
    while let Some(rel) = hay_lc[pos..].find(&needle_lc) {
        let abs = pos + rel;
        out.push_str(&haystack[pos..abs]);
        out.push_str(replacement);
        pos = abs + needle.len();
    }
    out.push_str(&haystack[pos..]);
    out
}

fn sanitize_error_message_with_envs(
    raw: &str,
    env_pairs: &[(&str, &str)],
    user_tokens: &[&str],
) -> String {
    let mut s = raw
        .chars()
        .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
        .collect::<String>();

    let mut sorted_envs: Vec<(&str, &str)> = env_pairs
        .iter()
        .copied()
        .filter(|(val, _)| !val.trim().is_empty())
        .collect();
    sorted_envs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    for (val, placeholder) in sorted_envs {
        let trimmed = val.trim().trim_end_matches(['\\', '/']);
        if !trimmed.is_empty() {
            s = replace_ascii_case_insensitive(&s, trimmed, placeholder);
            let fwd = trimmed.replace('\\', "/");
            if fwd != trimmed {
                s = replace_ascii_case_insensitive(&s, &fwd, placeholder);
            }
        }
    }

    // Redact any remaining \Users\<name> or /Users/<name> segments
    for marker in [r"\users\", "/users/"] {
        let mut out = String::with_capacity(s.len());
        let s_lc = s.to_ascii_lowercase();
        let mut pos = 0usize;
        while let Some(rel) = s_lc[pos..].find(marker) {
            let abs = pos + rel;
            out.push_str(&s[pos..abs]);
            out.push_str(&s[abs..abs + marker.len()]);
            let after = abs + marker.len();
            let seg_end = s[after..]
                .find(|c: char| matches!(c, '\\' | '/' | ' ' | '"' | '\'' | ':' | ';'))
                .map(|i| after + i)
                .unwrap_or(s.len());
            if seg_end > after {
                out.push_str("<user>");
            }
            pos = seg_end;
        }
        out.push_str(&s[pos..]);
        s = out;
    }

    for tok in user_tokens {
        let t = tok.trim();
        if t.len() >= 2 {
            s = replace_ascii_case_insensitive(&s, t, "<redacted>");
        }
    }

    let trimmed = s.trim();
    let mut out = String::with_capacity(trimmed.len().min(512));
    for ch in trimmed.chars().take(512) {
        out.push(ch);
    }
    out
}

fn sanitize_error_message(raw: &str) -> String {
    let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let app_data = std::env::var("APPDATA").unwrap_or_default();
    let user_prof = std::env::var("USERPROFILE").unwrap_or_default();
    let temp = std::env::var("TEMP").unwrap_or_default();
    let tmp = std::env::var("TMP").unwrap_or_default();
    let username = std::env::var("USERNAME").unwrap_or_default();
    let computer = std::env::var("COMPUTERNAME").unwrap_or_default();

    let env_pairs = [
        (local_app.as_str(), "%LOCALAPPDATA%"),
        (app_data.as_str(), "%APPDATA%"),
        (user_prof.as_str(), "%USERPROFILE%"),
        (temp.as_str(), "%TEMP%"),
        (tmp.as_str(), "%TEMP%"),
    ];
    let tokens = [username.as_str(), computer.as_str()];
    sanitize_error_message_with_envs(raw, &env_pairs, &tokens)
}

fn silent_error_log_path() -> PathBuf {
    std::env::temp_dir().join("LittleChrome-Update-error.log")
}

fn write_silent_error_log(stage: &str, err: &str) {
    let sanitized = sanitize_error_message(err);
    let line = format!("[littlechrome-installer] {stage}: {sanitized}\n");
    let _ = fs::write(silent_error_log_path(), line.as_bytes());
}

fn report_fatal_error(silent: bool, title: &str, stage: &str, err: &str) -> ! {
    if silent {
        write_silent_error_log(stage, err);
    } else {
        win_ui::msg_box(title, err, win_ui::MB_OK | win_ui::MB_ICONERROR);
    }
    std::process::exit(1);
}

/// Мягко завершает ТОЛЬКО процессы LittleChrome / Gecko, запущенные из `install_dir`
/// (никогда не трогает чужие окна Firefox в системе!).
fn stop_installed_processes(install_dir: &Path) {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        use std::time::{Duration, Instant};

        const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
        const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;
        const PROCESS_TERMINATE: u32 = 0x0001;
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const SYNCHRONIZE: u32 = 0x0010_0000;

        #[repr(C)]
        struct ProcessEntry32W {
            dw_size: u32,
            cnt_usage: u32,
            th32_process_id: u32,
            th32_default_heap_id: usize,
            th32_module_id: u32,
            cnt_threads: u32,
            th32_parent_process_id: u32,
            pc_pri_class_base: i32,
            dw_flags: u32,
            sz_exe_file: [u16; 260],
        }

        #[link(name = "kernel32")]
        extern "system" {
            fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
            fn Process32FirstW(h_snap: *mut c_void, pe: *mut ProcessEntry32W) -> i32;
            fn Process32NextW(h_snap: *mut c_void, pe: *mut ProcessEntry32W) -> i32;
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
            fn QueryFullProcessImageNameW(
                h_proc: *mut c_void,
                flags: u32,
                exe_name: *mut u16,
                size: *mut u32,
            ) -> i32;
            fn TerminateProcess(h_proc: *mut c_void, exit_code: u32) -> i32;
            fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
            fn CloseHandle(h_object: *mut c_void) -> i32;
        }

        let mut prefixes = vec![normalize_install_dir_prefix(install_dir)];
        if let Ok(canon) = fs::canonicalize(install_dir) {
            let cp = normalize_install_dir_prefix(&canon);
            if !cp.is_empty() && !prefixes.contains(&cp) {
                prefixes.push(cp);
            }
        }
        if prefixes.iter().all(|p| p.is_empty()) {
            return;
        }

        let current_pid = std::process::id();
        let mut terminated_handles: Vec<*mut c_void> = Vec::new();

        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap == INVALID_HANDLE_VALUE {
                return;
            }

            let mut pe = ProcessEntry32W {
                dw_size: std::mem::size_of::<ProcessEntry32W>() as u32,
                cnt_usage: 0,
                th32_process_id: 0,
                th32_default_heap_id: 0,
                th32_module_id: 0,
                cnt_threads: 0,
                th32_parent_process_id: 0,
                pc_pri_class_base: 0,
                dw_flags: 0,
                sz_exe_file: [0u16; 260],
            };

            if Process32FirstW(snap, &mut pe) != 0 {
                let mut path_buf = [0u16; 1024];
                loop {
                    let pid = pe.th32_process_id;
                    if pid != 0 && pid != current_pid {
                        let h_proc = OpenProcess(
                            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE,
                            0,
                            pid,
                        );
                        if !h_proc.is_null() {
                            let mut len = path_buf.len() as u32;
                            let ok = QueryFullProcessImageNameW(
                                h_proc,
                                0,
                                path_buf.as_mut_ptr(),
                                &mut len,
                            ) != 0;
                            let matched = if ok && len > 0 {
                                let exe_path =
                                    String::from_utf16_lossy(&path_buf[..len as usize]);
                                prefixes
                                    .iter()
                                    .any(|p| exe_matches_install_dir(&exe_path, p))
                            } else {
                                false
                            };
                            if matched && TerminateProcess(h_proc, 1) != 0 {
                                if terminated_handles.len() < 128 {
                                    terminated_handles.push(h_proc);
                                } else {
                                    let _ = WaitForSingleObject(h_proc, 500);
                                    let _ = CloseHandle(h_proc);
                                }
                            } else {
                                let _ = CloseHandle(h_proc);
                            }
                        }
                    }
                    if Process32NextW(snap, &mut pe) == 0 {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);

            let deadline = Instant::now() + Duration::from_millis(2500);
            for h in terminated_handles {
                let remaining_ms = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(2500) as u32;
                let _ = WaitForSingleObject(h, remaining_ms);
                let _ = CloseHandle(h);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = install_dir;
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst)
        .map_err(|e| format!("Не удалось создать папку {}: {e}", dst.display()))?;
    let entries = fs::read_dir(src)
        .map_err(|e| format!("Не удалось прочитать папку {}: {e}", src.display()))?;
    for entry in entries.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if from.is_file() {
            copy_file_with_retry(&from, &to)?;
        }
    }
    Ok(())
}

fn copy_file_with_retry(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    for attempt in 0..4 {
        match fs::copy(src, dst) {
            Ok(_) => return Ok(()),
            Err(e) => {
                if attempt == 3 {
                    // Запасной путь: переименовываем заблокированный файл в .old
                    let old = dst.with_extension("old");
                    let _ = fs::remove_file(&old);
                    if fs::rename(dst, &old).is_ok() {
                        fs::copy(src, dst).map_err(|e2| {
                            format!("Не удалось обновить файл {}: {e2}", dst.display())
                        })?;
                        return Ok(());
                    }
                    return Err(format!("Не удалось скопировать {}: {e}", dst.display()));
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GeckoVersionInfo {
    version: String,
    build_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum VersionSuffix {
    Alpha(u64),
    Beta(u64),
    Rc(u64),
    Other(String, u64),
    Final,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct VersionPart {
    num: u64,
    suffix: VersionSuffix,
}

fn parse_version_part(raw: &str) -> VersionPart {
    let s = raw.trim();
    let num_end = s
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(s.len());
    let num = s[..num_end].parse::<u64>().unwrap_or(0);
    let rest = s[num_end..].trim().to_ascii_lowercase();
    let suffix = if rest.is_empty() || rest == "esr" {
        VersionSuffix::Final
    } else if let Some(after) = rest.strip_prefix("rc") {
        VersionSuffix::Rc(after.parse::<u64>().unwrap_or(0))
    } else if let Some(after) = rest.strip_prefix('b') {
        VersionSuffix::Beta(after.parse::<u64>().unwrap_or(0))
    } else if let Some(after) = rest.strip_prefix('a') {
        VersionSuffix::Alpha(after.parse::<u64>().unwrap_or(0))
    } else {
        let digit_start = rest
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(rest.len());
        let label = rest[..digit_start].to_string();
        let tail_num = rest[digit_start..].parse::<u64>().unwrap_or(0);
        VersionSuffix::Other(label, tail_num)
    };
    VersionPart { num, suffix }
}

fn parse_application_ini(content: &str) -> Option<GeckoVersionInfo> {
    let mut in_app_section = false;
    let mut version: Option<String> = None;
    let mut build_id: Option<String> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            in_app_section = section.eq_ignore_ascii_case("App");
            continue;
        }
        if !in_app_section {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("Version") && !val.is_empty() {
                version = Some(val.to_string());
            } else if key.eq_ignore_ascii_case("BuildID") && !val.is_empty() {
                build_id = Some(val.to_string());
            }
        }
    }

    Some(GeckoVersionInfo {
        version: version?,
        build_id: build_id.unwrap_or_default(),
    })
}

fn read_runtime_version(runtime_dir: &Path) -> Option<GeckoVersionInfo> {
    let raw = fs::read_to_string(runtime_dir.join("application.ini")).ok()?;
    parse_application_ini(&raw)
}

fn compare_gecko_versions(a: &GeckoVersionInfo, b: &GeckoVersionInfo) -> Ordering {
    let parts_a: Vec<VersionPart> = a.version.split('.').map(parse_version_part).collect();
    let parts_b: Vec<VersionPart> = b.version.split('.').map(parse_version_part).collect();
    let default_part = VersionPart {
        num: 0,
        suffix: VersionSuffix::Final,
    };
    let max_len = parts_a.len().max(parts_b.len());
    for i in 0..max_len {
        let pa = parts_a.get(i).unwrap_or(&default_part);
        let pb = parts_b.get(i).unwrap_or(&default_part);
        let ord = pa.cmp(pb);
        if ord != Ordering::Equal {
            return ord;
        }
    }

    let id_a = a.build_id.trim();
    let id_b = b.build_id.trim();
    match (id_a.parse::<u64>(), id_b.parse::<u64>()) {
        (Ok(na), Ok(nb)) => na.cmp(&nb),
        _ => id_a.cmp(id_b),
    }
}

fn is_dev_or_beta_runtime(runtime_dir: &Path) -> bool {
    let Ok(ini) = fs::read_to_string(runtime_dir.join("application.ini")) else {
        return false;
    };
    let mut in_app = false;
    for raw in ini.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_app = line.eq_ignore_ascii_case("[App]");
            continue;
        }
        if !in_app {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim().to_ascii_lowercase();
            if key.eq_ignore_ascii_case("SourceRepository")
                && (val.contains("aurora") || val.contains("beta") || val.contains("central"))
            {
                return true;
            }
            if key.eq_ignore_ascii_case("RemotingName")
                && (val.contains("dev-edition") || val.contains("nightly") || val.contains("aurora"))
            {
                return true;
            }
            if key.eq_ignore_ascii_case("Version") && (val.contains('b') || val.contains('a')) {
                return true;
            }
        }
    }
    false
}

fn should_preserve_installed_gecko(runtime_src: &Path, runtime_dst: &Path) -> bool {
    if !runtime_dst.join("firefox.exe").is_file()
        || !runtime_dst.join("omni.ja").is_file()
        || !runtime_dst.join("application.ini").is_file()
    {
        return false;
    }
    // Никогда не сохраняем старую ветку Firefox Developer Edition / Beta поверх чистого Release-движка!
    if is_dev_or_beta_runtime(runtime_dst) && !is_dev_or_beta_runtime(runtime_src) {
        return false;
    }
    let Some(installed) = read_runtime_version(runtime_dst) else {
        return false;
    };
    let Some(payload) = read_runtime_version(runtime_src) else {
        return false;
    };
    compare_gecko_versions(&installed, &payload) == Ordering::Greater
}

/// Устанавливает или обновляет файлы программы в `install_dir`, НИКОГДА не трогая `user_data_dir`!
fn install_or_update_files(
    source_root: &Path,
    install_dir: &Path,
    user_data_dir: &Path,
    self_exe: &Path,
) -> Result<bool, String> {
    let is_update = install_dir.join("LittleChrome.exe").is_file();

    if is_update {
        stop_installed_processes(install_dir);
    }

    fs::create_dir_all(install_dir)
        .map_err(|e| format!("Не удалось создать папку установки: {e}"))?;
    fs::create_dir_all(install_dir.join("bin"))
        .map_err(|e| format!("Не удалось создать папку bin: {e}"))?;
    fs::create_dir_all(user_data_dir)
        .map_err(|e| format!("Не удалось создать папку данных пользователя: {e}"))?;

    // 1. Основные исполняемые файлы (LittleChrome.exe + bin/vault-server.exe)
    let launcher_src = if source_root.join("LittleChrome.exe").is_file() {
        source_root.join("LittleChrome.exe")
    } else if source_root.join("bin").join("littlechrome.exe").is_file() {
        source_root.join("bin").join("littlechrome.exe")
    } else {
        return Err("В источнике установки не найден LittleChrome.exe.".into());
    };
    let vault_src = source_root.join("bin").join("vault-server.exe");
    if !vault_src.is_file() {
        return Err("В источнике установки не найден bin/vault-server.exe.".into());
    }

    copy_file_with_retry(&launcher_src, &install_dir.join("LittleChrome.exe"))?;
    copy_file_with_retry(&vault_src, &install_dir.join("bin").join("vault-server.exe"))?;

    // 2. Ресурсы, шаблоны профиля и расширение (обновляются чисто, НЕ затрагивая UserData!)
    for dir_name in ["assets", "firefox-profile", "extension"] {
        let src_dir = source_root.join(dir_name);
        if src_dir.is_dir() {
            let dst_dir = install_dir.join(dir_name);
            if dir_name == "extension" && dst_dir.is_dir() {
                let _ = fs::remove_dir_all(&dst_dir);
            }
            copy_dir_recursive(&src_dir, &dst_dir)?;
        }
    }
    if source_root.join("README.md").is_file() {
        let _ = copy_file_with_retry(&source_root.join("README.md"), &install_dir.join("README.md"));
    }

    // 3. Встроенный подписанный движок Gecko + Tor (если входит в пакет)
    let runtime_src = source_root.join("runtime");
    let runtime_dst = install_dir.join("runtime");
    if runtime_src.is_dir() {
        if should_preserve_installed_gecko(&runtime_src, &runtime_dst) {
            // Установленный Gecko строго новее (например, после автообновления):
            // не откатываем файлы Gecko, обновляем только встроенный runtime/tor/.
            let tor_src = runtime_src.join("tor");
            if tor_src.is_dir() {
                copy_dir_recursive(&tor_src, &runtime_dst.join("tor"))?;
            }
        } else {
            copy_dir_recursive(&runtime_src, &runtime_dst)?;
        }
    }

    // Удаляем устаревший policies.json (если остался от старой установки),
    // чтобы в браузере не отображался баннер «Браузером управляет ваша организация».
    let dist_dir = install_dir.join("runtime").join("distribution");
    let stale_policies = dist_dir.join("policies.json");
    if stale_policies.exists() {
        let _ = fs::remove_file(&stale_policies);
    }
    if dist_dir.is_dir() {
        if fs::read_dir(&dist_dir).map_or(false, |mut d| d.next().is_none()) {
            let _ = fs::remove_dir(&dist_dir);
        }
    }
    let stale_profile_policies = install_dir.join("firefox-profile").join("policies.json");
    if stale_profile_policies.exists() {
        let _ = fs::remove_file(&stale_profile_policies);
    }
    // Удаляем телеметрический бинарник Mozilla default-browser-agent.exe (если остался от прошлой установки)
    let stale_dba = install_dir.join("runtime").join("default-browser-agent.exe");
    if stale_dba.exists() {
        let _ = fs::remove_file(&stale_dba);
    }
    // Всегда актуализируем встроенный AutoConfig (`autoconfig.js` + `littlechrome.cfg`, строго LF),
    // даже если движок Gecko был сохранён более новым.
    if runtime_dst.is_dir() {
        let pref_dir = runtime_dst.join("defaults").join("pref");
        let _ = fs::create_dir_all(&pref_dir);
        let _ = fs::write(
            pref_dir.join("autoconfig.js"),
            AUTOCONFIG_JS_CONTENT.as_bytes(),
        );
        let _ = fs::write(
            runtime_dst.join("littlechrome.cfg"),
            LITTLECHROME_CFG_CONTENT.as_bytes(),
        );
    }

    // 4. Маркер `.installed`: указывает LittleChrome.exe хранить профиль и пароли в `%LOCALAPPDATA%\LittleChrome\UserData`
    fs::write(
        install_dir.join(".installed"),
        "LittleChrome System Installation — user data stored in %LOCALAPPDATA%\\LittleChrome\\UserData\n",
    )
    .map_err(|e| format!("Не удалось записать маркер .installed: {e}"))?;

    // 5. Копируем чистый деинсталлятор (без приклеенного ZIP)
    let _ = write_clean_uninstaller_copy(self_exe, &install_dir.join("Uninstall.exe"));

    // 6. Однократная миграция из портативной папки `data/`, если UserData ещё пустая
    let portable_data = source_root.join("data");
    if !is_update && portable_data.is_dir() && !user_data_dir.join("vault.db").is_file() {
        for item in ["profile", "vault.db", "vault.db-wal", "vault.db-shm", "vault_session.bin", "theme.json"] {
            let p_src = portable_data.join(item);
            let p_dst = user_data_dir.join(item);
            if p_src.is_dir() && !p_dst.exists() {
                let _ = copy_dir_recursive(&p_src, &p_dst);
            } else if p_src.is_file() && !p_dst.exists() {
                let _ = fs::copy(&p_src, &p_dst);
            }
        }
    }

    Ok(is_update)
}

fn create_desktop_shortcut(install_dir: &Path) {
    #[cfg(target_os = "windows")]
    {
        let Ok(user_profile) = std::env::var("USERPROFILE") else {
            return;
        };
        let lnk = PathBuf::from(user_profile).join("Desktop").join("LittleChrome.lnk");
        let exe = install_dir.join("LittleChrome.exe");
        let ico = install_dir.join("assets").join("littlechrome.ico");
        let script = format!(
            "$ws = New-Object -ComObject WScript.Shell; \
             $sc = $ws.CreateShortcut('{}'); \
             $sc.TargetPath = '{}'; \
             $sc.WorkingDirectory = '{}'; \
             $sc.IconLocation = '{},0'; \
             $sc.Description = 'LittleChrome'; \
             $sc.Save()",
            lnk.display().to_string().replace('\'', "''"),
            exe.display().to_string().replace('\'', "''"),
            install_dir.display().to_string().replace('\'', "''"),
            ico.display().to_string().replace('\'', "''"),
        );
        let mut ps = Command::new("powershell.exe");
        ps.args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let _ = ps.status();
    }
    #[cfg(not(target_os = "windows"))]
    let _ = install_dir;
}

fn run_uninstall(silent: bool) {
    let Ok(install_dir) = default_install_dir() else {
        return;
    };
    let Ok(user_data_dir) = default_user_data_dir() else {
        return;
    };

    if !silent {
        let confirm = win_ui::msg_box(
            "Удаление LittleChrome",
            "Удалить программу LittleChrome из системы?\n\nВы сможете выбрать, сохранить ли ваши пароли и профиль.",
            win_ui::MB_YESNO | win_ui::MB_ICONQUESTION,
        );
        if confirm != win_ui::IDYES {
            return;
        }
    }

    let delete_data = if silent {
        false
    } else {
        win_ui::msg_box(
            "Сохранить данные пользователя?",
            &format!(
                "Удалить также ваш профиль, пароли и настройки в:\n{}\n\nНажмите «Нет», чтобы сохранить данные для будущей установки.",
                user_data_dir.display()
            ),
            win_ui::MB_YESNO | win_ui::MB_ICONQUESTION | win_ui::MB_DEFBUTTON2,
        ) == win_ui::IDYES
    };

    // 1. Отменяем регистрацию браузера по умолчанию и удаляем ярлык Меню «Пуск»
    let lc_exe = install_dir.join("LittleChrome.exe");
    if lc_exe.is_file() {
        let mut cmd = Command::new(&lc_exe);
        cmd.arg("--unregister-default-browser")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.status();
    }

    stop_installed_processes(&install_dir);

    if let Ok(up) = std::env::var("USERPROFILE") {
        let _ = fs::remove_file(PathBuf::from(up).join("Desktop").join("LittleChrome.lnk"));
    }

    if delete_data {
        let _ = fs::remove_dir_all(&user_data_dir);
    }

    // Планируем удаление папки установки через 1с (чтобы сам Uninstall.exe успел завершиться)
    #[cfg(target_os = "windows")]
    {
        let escaped = install_dir.display().to_string().replace('"', "");
        let mut cmd = Command::new("cmd.exe");
        cmd.args([
            "/C",
            &format!("ping 127.0.0.1 -n 2 >nul & rmdir /S /Q \"{escaped}\""),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.spawn();
    }

    if !silent {
        win_ui::msg_box(
            "LittleChrome удалён",
            if delete_data {
                "LittleChrome и все данные пользователя успешно удалены."
            } else {
                "LittleChrome удалён. Ваши пароли, профиль и настройки сохранены в UserData."
            },
            win_ui::MB_OK | win_ui::MB_ICONINFORMATION,
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flags = parse_installer_flags(&args);
    let silent = flags.silent;
    let uninstall = flags.uninstall;
    let relaunch = flags.relaunch;

    if uninstall {
        run_uninstall(silent);
        return;
    }

    let self_exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => report_fatal_error(silent, "Ошибка установщика LittleChrome", "current_exe", &e.to_string()),
    };

    let install_dir = match default_install_dir() {
        Ok(d) => d,
        Err(e) => report_fatal_error(silent, "Ошибка установщика LittleChrome", "install_dir", &e),
    };
    let user_data_dir = match default_user_data_dir() {
        Ok(d) => d,
        Err(e) => report_fatal_error(silent, "Ошибка установщика LittleChrome", "user_data_dir", &e),
    };

    let already_installed = install_dir.join("LittleChrome.exe").is_file();
    if !silent {
        let prompt = if already_installed {
            format!(
                "Обнаружена установленная версия LittleChrome.\n\n\
                 Обновить LittleChrome без потери данных?\n\n\
                 Папка программы: {}\n\
                 Ваши данные (пароли, вкладки, настройки — НЕ будут затронуты):\n{}",
                install_dir.display(),
                user_data_dir.display()
            )
        } else {
            format!(
                "Установить LittleChrome в систему?\n\n\
                 Папка программы: {}\n\
                 Данные пользователя (сохраняются при всех обновлениях):\n{}\n\n\
                 После установки LittleChrome появится в списке браузеров Windows по умолчанию.",
                install_dir.display(),
                user_data_dir.display()
            )
        };
        let title = if already_installed {
            "Обновление LittleChrome"
        } else {
            "Установка LittleChrome"
        };
        if win_ui::msg_box(title, &prompt, win_ui::MB_YESNO | win_ui::MB_ICONQUESTION) != win_ui::IDYES {
            return;
        }
    }

    let (temp_cleanup, source_root) = if let Some(offset) = detect_embedded_payload_offset(&self_exe) {
        match extract_embedded_payload(&self_exe, offset) {
            Ok((tmp, root)) => (Some(tmp), root),
            Err(e) => report_fatal_error(silent, "Ошибка распаковки LittleChrome", "extract_payload", &e),
        }
    } else if let Some(adj) = locate_adjacent_source(&self_exe) {
        (None, adj)
    } else {
        report_fatal_error(
            silent,
            "Ошибка установщика LittleChrome",
            "locate_source",
            "Не найден встроенный архив и не найдены файлы LittleChrome рядом с установщиком.",
        );
    };

    let result = install_or_update_files(&source_root, &install_dir, &user_data_dir, &self_exe);
    if let Some(tmp) = temp_cleanup {
        let _ = fs::remove_dir_all(tmp);
    }

    let is_update = match result {
        Ok(u) => u,
        Err(e) => report_fatal_error(silent, "Ошибка установки LittleChrome", "install_files", &e),
    };

    // Регистрируем LittleChrome как системный браузер Windows (Default Apps + Start Menu AUMID)
    let installed_exe = install_dir.join("LittleChrome.exe");
    let mut reg_cmd = Command::new(&installed_exe);
    reg_cmd
        .arg("--register-default-browser")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    reg_cmd.creation_flags(CREATE_NO_WINDOW);
    let _ = reg_cmd.status();

    create_desktop_shortcut(&install_dir);

    if !silent {
        let done_msg = if is_update {
            "LittleChrome успешно обновлён! Все ваши пароли, вкладки и настройки сохранены.\n\n\
             Открыть параметры Windows, чтобы проверить статус браузера по умолчанию?"
        } else {
            "LittleChrome успешно установлен в систему!\n\n\
             Открыть «Приложения по умолчанию» Windows, чтобы назначить LittleChrome основным браузером в 1 клик?"
        };
        let open_defaults = win_ui::msg_box(
            "Установка LittleChrome завершена",
            done_msg,
            win_ui::MB_YESNO | win_ui::MB_ICONINFORMATION,
        );
        if open_defaults == win_ui::IDYES {
            win_ui::open_shell_uri("ms-settings:defaultapps?registeredAppUser=LittleChrome");
        }
        spawn_installed_browser_detached(&installed_exe);
    } else if relaunch {
        spawn_installed_browser_detached(&installed_exe);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_embedded_payload_footer_detection_and_clean_strip() {
        let tmp = std::env::temp_dir().join(format!("lc_setup_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let fake_exe = tmp.join("setup.exe");
        let stub = vec![0x5Au8; 4096];
        let payload = b"PK\x03\x04fakezippayloaddata";
        {
            let mut f = File::create(&fake_exe).unwrap();
            f.write_all(&stub).unwrap();
            f.write_all(payload).unwrap();
            f.write_all(PAYLOAD_MAGIC).unwrap();
            f.write_all(&(stub.len() as u64).to_le_bytes()).unwrap();
        }

        assert_eq!(detect_embedded_payload_offset(&fake_exe), Some(4096));

        let uninst = tmp.join("Uninstall.exe");
        write_clean_uninstaller_copy(&fake_exe, &uninst).unwrap();
        assert_eq!(fs::metadata(&uninst).unwrap().len(), 4096);
        assert_eq!(detect_embedded_payload_offset(&uninst), None);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_update_preserves_user_data_untouched() {
        let tmp = std::env::temp_dir().join(format!("lc_update_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let src = tmp.join("src");
        let dst = tmp.join("installed");
        let user_data = tmp.join("UserData");

        fs::create_dir_all(src.join("bin")).unwrap();
        fs::create_dir_all(src.join("assets")).unwrap();
        fs::create_dir_all(src.join("firefox-profile")).unwrap();
        fs::create_dir_all(src.join("extension")).unwrap();
        fs::create_dir_all(&user_data).unwrap();

        fs::write(src.join("LittleChrome.exe"), b"v2-launcher").unwrap();
        fs::write(src.join("bin/vault-server.exe"), b"v2-server").unwrap();
        fs::write(src.join("firefox-profile/user.js"), b"// v2").unwrap();
        fs::write(user_data.join("vault.db"), b"precious-user-passwords").unwrap();

        let fake_self = tmp.join("self.exe");
        fs::write(&fake_self, b"installer-stub").unwrap();

        // First install
        let was_update_1 = install_or_update_files(&src, &dst, &user_data, &fake_self).unwrap();
        assert!(!was_update_1);
        assert!(dst.join(".installed").is_file());
        assert!(dst.join("Uninstall.exe").is_file());
        assert_eq!(fs::read(user_data.join("vault.db")).unwrap(), b"precious-user-passwords");

        // Second install (in-place update) — also verifies stale policies.json cleanup
        fs::create_dir_all(dst.join("runtime").join("distribution")).unwrap();
        fs::write(dst.join("runtime").join("distribution").join("policies.json"), b"{}").unwrap();
        fs::write(src.join("LittleChrome.exe"), b"v3-launcher").unwrap();
        let was_update_2 = install_or_update_files(&src, &dst, &user_data, &fake_self).unwrap();
        assert!(was_update_2);
        assert_eq!(fs::read(dst.join("LittleChrome.exe")).unwrap(), b"v3-launcher");
        assert_eq!(fs::read(user_data.join("vault.db")).unwrap(), b"precious-user-passwords");
        assert!(!dst.join("runtime").join("distribution").join("policies.json").exists());
        assert!(!dst.join("runtime").join("distribution").exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_gecko_version_parser_and_comparator() {
        let v163 = parse_application_ini(
            "[App]\nVendor=Mozilla\nVersion=163.0\nBuildID=20260415120000\n\n[Gecko]\nMinVersion=100.0\n",
        )
        .unwrap();
        let v162 = parse_application_ini(
            "[App]\nVersion=162.0.1\nBuildID=20260420120000\n",
        )
        .unwrap();
        assert_eq!(compare_gecko_versions(&v163, &v162), Ordering::Greater);
        assert_eq!(compare_gecko_versions(&v162, &v163), Ordering::Less);

        let b4 = GeckoVersionInfo {
            version: "163.0b4".to_string(),
            build_id: "20260410000000".to_string(),
        };
        let b3 = GeckoVersionInfo {
            version: "163.0b3".to_string(),
            build_id: "20260410000000".to_string(),
        };
        assert_eq!(compare_gecko_versions(&b4, &b3), Ordering::Greater);
        assert_eq!(compare_gecko_versions(&v163, &b4), Ordering::Greater);

        let same_newer_build = GeckoVersionInfo {
            version: "163.0".to_string(),
            build_id: "20260416000000".to_string(),
        };
        assert_eq!(
            compare_gecko_versions(&same_newer_build, &v163),
            Ordering::Greater
        );
        assert_eq!(compare_gecko_versions(&v163, &v163), Ordering::Equal);
    }

    #[test]
    fn test_update_preserves_strictly_newer_gecko_and_updates_tor() {
        let tmp = std::env::temp_dir().join(format!("lc_preserve_gecko_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let src = tmp.join("src");
        let dst = tmp.join("installed");
        let user_data = tmp.join("UserData");

        fs::create_dir_all(src.join("bin")).unwrap();
        fs::create_dir_all(src.join("runtime/tor")).unwrap();
        fs::create_dir_all(dst.join("runtime/tor")).unwrap();
        fs::create_dir_all(&user_data).unwrap();

        fs::write(src.join("LittleChrome.exe"), b"launcher-new").unwrap();
        fs::write(src.join("bin/vault-server.exe"), b"server-new").unwrap();
        fs::write(src.join("runtime/firefox.exe"), b"gecko-162-exe").unwrap();
        fs::write(src.join("runtime/omni.ja"), b"gecko-162-omni").unwrap();
        fs::write(
            src.join("runtime/application.ini"),
            "[App]\nVersion=162.0.1\nBuildID=20260401000000\n",
        )
        .unwrap();
        fs::write(src.join("runtime/tor/tor.exe"), b"tor-new-payload").unwrap();

        // Already installed Gecko is strictly newer (163.0 > 162.0.1)
        fs::write(dst.join("LittleChrome.exe"), b"launcher-old").unwrap();
        fs::write(dst.join("runtime/firefox.exe"), b"gecko-163-exe").unwrap();
        fs::write(dst.join("runtime/omni.ja"), b"gecko-163-omni").unwrap();
        fs::write(
            dst.join("runtime/application.ini"),
            "[App]\nVersion=163.0\nBuildID=20260415000000\n",
        )
        .unwrap();
        fs::write(dst.join("runtime/tor/tor.exe"), b"tor-old").unwrap();

        let fake_self = tmp.join("self.exe");
        fs::write(&fake_self, b"installer-stub").unwrap();

        let was_update = install_or_update_files(&src, &dst, &user_data, &fake_self).unwrap();
        assert!(was_update);
        assert_eq!(fs::read(dst.join("LittleChrome.exe")).unwrap(), b"launcher-new");
        // Gecko files must be preserved (NOT downgraded!)
        assert_eq!(fs::read(dst.join("runtime/firefox.exe")).unwrap(), b"gecko-163-exe");
        assert_eq!(fs::read(dst.join("runtime/omni.ja")).unwrap(), b"gecko-163-omni");
        assert!(
            fs::read_to_string(dst.join("runtime/application.ini"))
                .unwrap()
                .contains("Version=163.0")
        );
        // runtime/tor/ MUST still be updated!
        assert_eq!(fs::read(dst.join("runtime/tor/tor.exe")).unwrap(), b"tor-new-payload");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_update_upgrades_older_installed_gecko() {
        let tmp = std::env::temp_dir().join(format!("lc_upgrade_gecko_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let src = tmp.join("src");
        let dst = tmp.join("installed");
        let user_data = tmp.join("UserData");

        fs::create_dir_all(src.join("bin")).unwrap();
        fs::create_dir_all(src.join("runtime/tor")).unwrap();
        fs::create_dir_all(dst.join("runtime/tor")).unwrap();
        fs::create_dir_all(&user_data).unwrap();

        fs::write(src.join("LittleChrome.exe"), b"launcher-new").unwrap();
        fs::write(src.join("bin/vault-server.exe"), b"server-new").unwrap();
        fs::write(src.join("runtime/firefox.exe"), b"gecko-163-exe").unwrap();
        fs::write(src.join("runtime/omni.ja"), b"gecko-163-omni").unwrap();
        fs::write(
            src.join("runtime/application.ini"),
            "[App]\nVersion=163.0\nBuildID=20260415000000\n",
        )
        .unwrap();
        fs::write(src.join("runtime/tor/tor.exe"), b"tor-new").unwrap();

        // Already installed Gecko is older (162.0.1 < 163.0)
        fs::write(dst.join("LittleChrome.exe"), b"launcher-old").unwrap();
        fs::write(dst.join("runtime/firefox.exe"), b"gecko-162-exe").unwrap();
        fs::write(dst.join("runtime/omni.ja"), b"gecko-162-omni").unwrap();
        fs::write(
            dst.join("runtime/application.ini"),
            "[App]\nVersion=162.0.1\nBuildID=20260401000000\n",
        )
        .unwrap();
        fs::write(dst.join("runtime/tor/tor.exe"), b"tor-old").unwrap();

        let fake_self = tmp.join("self.exe");
        fs::write(&fake_self, b"installer-stub").unwrap();

        let was_update = install_or_update_files(&src, &dst, &user_data, &fake_self).unwrap();
        assert!(was_update);
        assert_eq!(fs::read(dst.join("runtime/firefox.exe")).unwrap(), b"gecko-163-exe");
        assert_eq!(fs::read(dst.join("runtime/omni.ja")).unwrap(), b"gecko-163-omni");
        assert!(
            fs::read_to_string(dst.join("runtime/application.ini"))
                .unwrap()
                .contains("Version=163.0")
        );
        assert_eq!(fs::read(dst.join("runtime/tor/tor.exe")).unwrap(), b"tor-new");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_parse_installer_flags_silent_relaunch_and_uninstall() {
        let f1 = parse_installer_flags(&["--silent".into(), "--relaunch".into()]);
        assert!(f1.silent);
        assert!(f1.relaunch);
        assert!(!f1.uninstall);

        let f2 = parse_installer_flags(&["/S".into(), "/relaunch".into()]);
        assert!(f2.silent);
        assert!(f2.relaunch);

        let f3 = parse_installer_flags(&["--uninstall".into()]);
        assert!(!f3.silent);
        assert!(!f3.relaunch);
        assert!(f3.uninstall);
    }

    #[test]
    fn test_update_replaces_developer_edition_even_if_higher_beta_version() {
        let tmp = std::env::temp_dir().join(format!("lc_replace_deved_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let src = tmp.join("src");
        let dst = tmp.join("install");
        let ud = tmp.join("userdata");
        fs::create_dir_all(src.join("bin")).unwrap();
        fs::create_dir_all(src.join("runtime")).unwrap();
        fs::create_dir_all(dst.join("runtime")).unwrap();
        fs::write(src.join("LittleChrome.exe"), b"lc").unwrap();
        fs::write(src.join("bin/vault-server.exe"), b"vs").unwrap();
        fs::write(src.join("runtime/firefox.exe"), b"release-162").unwrap();
        fs::write(src.join("runtime/omni.ja"), b"release-omni").unwrap();
        fs::write(
            src.join("runtime/application.ini"),
            "[App]\nName=Firefox\nRemotingName=firefox\nVersion=162.0.1\nBuildID=20261214154921\nSourceRepository=https://hg.mozilla.org/releases/mozilla-release\n",
        )
        .unwrap();

        // Previously installed runtime is Firefox Developer Edition 163.0b4
        fs::write(dst.join("LittleChrome.exe"), b"old-lc").unwrap();
        fs::write(dst.join("runtime/firefox.exe"), b"deved-163b4").unwrap();
        fs::write(dst.join("runtime/omni.ja"), b"deved-omni").unwrap();
        fs::write(
            dst.join("runtime/application.ini"),
            "[App]\nName=Firefox\nRemotingName=firefox-dev-edition\nVersion=163.0b4\nBuildID=20261215000000\nSourceRepository=https://hg.mozilla.org/releases/mozilla-beta\n",
        )
        .unwrap();

        let self_exe = tmp.join("setup.exe");
        fs::write(&self_exe, b"setup").unwrap();
        install_or_update_files(&src, &dst, &ud, &self_exe).unwrap();

        assert_eq!(fs::read(dst.join("runtime/firefox.exe")).unwrap(), b"release-162");
        assert_eq!(fs::read(dst.join("runtime/omni.ja")).unwrap(), b"release-omni");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_install_dir_prefix_matching_excludes_sibling_dirs() {
        let prefix = normalize_install_dir_prefix(Path::new(
            r"\\?\C:\Users\Demo\AppData\Local\Programs\LittleChrome\",
        ));
        assert_eq!(
            prefix,
            r"c:\users\demo\appdata\local\programs\littlechrome\"
        );

        assert!(exe_matches_install_dir(
            r"C:\Users\Demo\AppData\Local\Programs\LittleChrome\LittleChrome.exe",
            &prefix
        ));
        assert!(exe_matches_install_dir(
            r"\\?\C:\USERS\DEMO\APPDATA\LOCAL\PROGRAMS\LITTLECHROME\runtime\firefox.exe",
            &prefix
        ));
        assert!(exe_matches_install_dir(
            r"C:/Users/Demo/AppData/Local/Programs/LittleChrome/bin/vault-server.exe",
            &prefix
        ));

        // Sibling directories or similarly prefixed names MUST NOT match!
        assert!(!exe_matches_install_dir(
            r"C:\Users\Demo\AppData\Local\Programs\LittleChrome_old\LittleChrome.exe",
            &prefix
        ));
        assert!(!exe_matches_install_dir(
            r"C:\Users\Demo\AppData\Local\Programs\LittleChrome 2\runtime\firefox.exe",
            &prefix
        ));
        assert!(!exe_matches_install_dir(
            r"C:\Users\Demo\AppData\Local\Programs\LittleChrome",
            &prefix
        ));
        assert!(!exe_matches_install_dir(
            r"C:\Program Files\Mozilla Firefox\firefox.exe",
            &prefix
        ));
    }

    #[test]
    fn test_sanitize_error_message_strips_user_and_pc_data() {
        let envs = [
            (r"C:\Users\SampleUser\AppData\Local", "%LOCALAPPDATA%"),
            (r"C:\Users\SampleUser\AppData\Roaming", "%APPDATA%"),
            (r"C:\Users\SampleUser", "%USERPROFILE%"),
            (r"C:\Users\SampleUser\AppData\Local\Temp", "%TEMP%"),
        ];
        let tokens = ["SampleUser", "WORKSTATION-42"];

        let msg1 = r"Не удалось обновить файл C:\Users\SampleUser\AppData\Local\Programs\LittleChrome\LittleChrome.exe on WORKSTATION-42";
        let clean1 = sanitize_error_message_with_envs(msg1, &envs, &tokens);
        assert!(!clean1.contains("SampleUser"));
        assert!(!clean1.contains("WORKSTATION-42"));
        assert!(clean1.contains(r"%LOCALAPPDATA%\Programs\LittleChrome\LittleChrome.exe"));

        let msg2 = "Failed copying D:/Users/AnotherPerson/file.bin\nline2";
        let clean2 = sanitize_error_message_with_envs(msg2, &envs, &tokens);
        assert!(!clean2.contains("AnotherPerson"));
        assert!(clean2.contains("D:/Users/<user>/file.bin"));
        assert!(!clean2.contains('\n'));
    }

    #[test]
    fn test_bundled_autoconfig_and_cfg_content_lf_and_zero_telemetry() {
        assert!(!AUTOCONFIG_JS_CONTENT.as_bytes().contains(&b'\r'));
        assert!(!LITTLECHROME_CFG_CONTENT.as_bytes().contains(&b'\r'));
        assert!(LITTLECHROME_CFG_CONTENT.starts_with("//"));
        assert!(LITTLECHROME_CFG_CONTENT.ends_with('\n'));

        for expected in [
            "defaultPref(\"browser.launcherProcess.enabled\", false);",
            "defaultPref(\"dom.security.https_only_mode\", true);",
            "defaultPref(\"dom.security.https_only_mode.upgrade_local\", false);",
            "defaultPref(\"dom.security.https_only_mode_pbm\", false);",
            "defaultPref(\"dom.security.https_only_mode_ever_enabled\", true);",
            "defaultPref(\"dom.security.https_only_mode_ever_enabled_pbm\", false);",
            "defaultPref(\"signon.rememberSignons\", false);",
            "defaultPref(\"signon.autofillForms\", false);",
            "defaultPref(\"signon.generation.enabled\", false);",
            "defaultPref(\"signon.management.page.breach-alerts.enabled\", false);",
            "defaultPref(\"datareporting.healthreport.uploadEnabled\", false);",
            "defaultPref(\"datareporting.usage.uploadEnabled\", false);",
            "defaultPref(\"datareporting.policy.dataSubmissionEnabled\", false);",
            "defaultPref(\"datareporting.policy.dataSubmissionPolicyBypassNotification\", true);",
            "lockPref(\"telemetry.fog.init_on_shutdown\", false);",
            "defaultPref(\"toolkit.telemetry.enabled\", false);",
            "defaultPref(\"toolkit.telemetry.unified\", false);",
            "defaultPref(\"toolkit.telemetry.shutdownPingSender.enabled\", false);",
            "defaultPref(\"app.normandy.enabled\", false);",
            "defaultPref(\"app.shield.optoutstudies.enabled\", false);",
            "defaultPref(\"nimbus.rollouts.enabled\", false);",
            "lockPref(\"app.update.auto\", false);",
            "lockPref(\"app.update.url\", \"\");",
            "defaultPref(\"app.update.url.manual\", \"\");",
            "defaultPref(\"app.update.url.details\", \"\");",
            "defaultPref(\"app.update.background.enabled\", false);",
            "defaultPref(\"app.update.background.scheduling.enabled\", false);",
            "defaultPref(\"app.update.background.messaging.targeting.snapshot.intervalSec\", 2147483);",
            "defaultPref(\"browser.newtabpage.ping.enabled\", false);",
            "defaultPref(\"browser.newtabpage.activity-stream.newtabWallpapers.enabled\", false);",
            "defaultPref(\"browser.newtabpage.activity-stream.newtabWallpapers.customWallpaper.enabled\", false);",
        ] {
            assert!(
                LITTLECHROME_CFG_CONTENT.contains(expected),
                "missing expected pref in littlechrome.cfg: {expected}"
            );
        }
        assert!(
            !LITTLECHROME_CFG_CONTENT.contains("intervalSec\", 0)"),
            "targeting.snapshot.intervalSec must NEVER be 0"
        );
        assert!(
            !LITTLECHROME_CFG_CONTENT.contains("defaultPref(\"telemetry.fog.init_on_shutdown\""),
            "telemetry.fog.init_on_shutdown must be lockPref, not defaultPref"
        );

        let tmp = std::env::temp_dir().join(format!("lc_installer_cfg_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let src = tmp.join("src");
        let dst = tmp.join("dst");
        let ud = tmp.join("userdata");
        fs::create_dir_all(src.join("bin")).unwrap();
        fs::create_dir_all(src.join("runtime")).unwrap();
        fs::write(src.join("LittleChrome.exe"), b"lc").unwrap();
        fs::write(src.join("bin/vault-server.exe"), b"vs").unwrap();
        fs::write(src.join("runtime/firefox.exe"), b"ff").unwrap();
        fs::write(src.join("runtime/default-browser-agent.exe"), b"dba").unwrap();

        let self_exe = tmp.join("setup.exe");
        fs::write(&self_exe, b"setup").unwrap();

        install_or_update_files(&src, &dst, &ud, &self_exe).unwrap();

        let ac_bytes = fs::read(dst.join("runtime/defaults/pref/autoconfig.js")).unwrap();
        let cfg_bytes = fs::read(dst.join("runtime/littlechrome.cfg")).unwrap();
        assert_eq!(ac_bytes, AUTOCONFIG_JS_CONTENT.as_bytes());
        assert_eq!(cfg_bytes, LITTLECHROME_CFG_CONTENT.as_bytes());
        assert!(!dst.join("runtime/default-browser-agent.exe").exists());
        assert!(!dst.join("runtime/distribution/policies.json").exists());

        let _ = fs::remove_dir_all(&tmp);
    }
}
