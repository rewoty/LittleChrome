#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod firefox;
mod rdp;
mod win_brand;

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::os::windows::io::AsRawHandle;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;
#[cfg(target_os = "windows")]
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

fn spawn_with_optional_breakaway(cmd: &mut Command, base_flags: u32) -> std::io::Result<Child> {
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(base_flags | CREATE_BREAKAWAY_FROM_JOB);
        match cmd.spawn() {
            Ok(c) => Ok(c),
            Err(_) => {
                cmd.creation_flags(base_flags);
                cmd.spawn()
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = base_flags;
        cmd.spawn()
    }
}

/// Лёгкий Win32 Job Object БЕЗ жёстких ограничений — отслеживает жизненный цикл дерева процессов
/// Gecko (`handle`) и локального `vault-server.exe` (`vault_handle`), не смешивая счётчик
/// активных процессов Firefox с фоновым `vault-server`/`tor`.
struct BrowserJob {
    #[cfg(target_os = "windows")]
    handle: *mut std::ffi::c_void,
    #[cfg(target_os = "windows")]
    vault_handle: *mut std::ffi::c_void,
    attached: bool,
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Default)]
struct JobObjectBasicAccountingInformation {
    total_user_time: i64,
    total_kernel_time: i64,
    this_period_total_user_time: i64,
    this_period_total_kernel_time: i64,
    total_page_fault_count: u32,
    total_processes: u32,
    active_processes: u32,
    total_terminated_processes: u32,
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Default)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Default)]
struct JobIoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Default)]
struct JobObjectExtendedLimitInformation {
    basic_limit_information: JobObjectBasicLimitInformation,
    io_info: JobIoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Default)]
struct JobObjectCpuRateControlInformation {
    control_flags: u32,
    cpu_rate: u32,
}

#[cfg(target_os = "windows")]
mod win_job {
    use std::ffi::c_void;

    pub const JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION: u32 = 1;
    pub const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
    pub const JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION: u32 = 15;
    pub const JOB_OBJECT_LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;
    pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    pub const JOB_OBJECT_CPU_RATE_CONTROL_ENABLE: u32 = 0x0000_0001;
    pub const JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP: u32 = 0x0000_0004;

    #[link(name = "kernel32")]
    extern "system" {
        pub fn CreateJobObjectW(security_attrs: *mut c_void, name: *const u16) -> *mut c_void;
        pub fn SetInformationJobObject(
            h_job: *mut c_void,
            info_class: u32,
            info: *const c_void,
            info_len: u32,
        ) -> i32;
        pub fn AssignProcessToJobObject(h_job: *mut c_void, h_process: *mut c_void) -> i32;
        pub fn QueryInformationJobObject(
            h_job: *mut c_void,
            info_class: u32,
            info: *mut c_void,
            info_len: u32,
            ret_len: *mut u32,
        ) -> i32;
        pub fn CloseHandle(handle: *mut c_void) -> i32;
        pub fn GetLastError() -> u32;
    }
}

/// Вычисляет стартовый потолок `CpuRate` (в сотых долях процента, 1..=10000) для вложенного Win32 Job Object.
/// По умолчанию возвращает `10_000` (100% — БЕЗ троттлинга холодного старта, мгновенный нативный запуск!),
/// а `engine::governor` динамически снижает потолок только в настоящем простое/трее.
fn compute_initial_startup_cpu_rate(_logical_cpus: u32) -> u32 {
    10_000
}

fn is_strict_1pct_cpu_env() -> bool {
    std::env::var("LITTLECHROME_STRICT_1PCT_CPU")
        .ok()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

/// Именованный вложенный Win32 Job Object (`Local\LittleChromeCpuCap_<launcher_pid>`)
/// исключительно для аппаратного `JobObjectCpuRateControlInformation` (НИКОГДА не ставит `KILL_ON_JOB_CLOSE`!).
/// Создаётся ДО запуска `vault-server.exe` и привязывается к `firefox.exe` в `t = 0 мс` без гонки с песочницей Gecko.
struct WinCpuCapJob {
    #[cfg(target_os = "windows")]
    handle: *mut std::ffi::c_void,
    name: Option<String>,
    initial_rate: u32,
}

impl WinCpuCapJob {
    fn new(logger: Option<&Logger>) -> Self {
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(4)
            .max(1);
        let initial_rate = if is_strict_1pct_cpu_env() {
            85
        } else {
            compute_initial_startup_cpu_rate(cpus)
        };
        #[cfg(target_os = "windows")]
        {
            let job_name = format!("Local\\LittleChromeCpuCap_{}", std::process::id());
            let mut wide: Vec<u16> = job_name.encode_utf16().collect();
            wide.push(0);
            let handle = unsafe { win_job::CreateJobObjectW(std::ptr::null_mut(), wide.as_ptr()) };
            if handle.is_null() {
                let err = unsafe { win_job::GetLastError() };
                if let Some(l) = logger {
                    l.log(&format!(
                        "[предупреждение] Не удалось создать cpu_cap_job ({job_name}), Win32 err={err}"
                    ));
                }
                return Self {
                    handle: std::ptr::null_mut(),
                    name: None,
                    initial_rate,
                };
            }
            let info = JobObjectCpuRateControlInformation {
                control_flags: win_job::JOB_OBJECT_CPU_RATE_CONTROL_ENABLE
                    | win_job::JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                cpu_rate: initial_rate,
            };
            let ok = unsafe {
                win_job::SetInformationJobObject(
                    handle,
                    win_job::JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                    (&info as *const JobObjectCpuRateControlInformation)
                        as *const std::ffi::c_void,
                    std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                ) != 0
            };
            if !ok {
                let err = unsafe { win_job::GetLastError() };
                unsafe {
                    win_job::CloseHandle(handle);
                }
                if let Some(l) = logger {
                    l.log(&format!(
                        "[предупреждение] SetInformationJobObject(CpuRateControl) не поддерживается (err={err}) — продолжаем без CPU cap"
                    ));
                }
                return Self {
                    handle: std::ptr::null_mut(),
                    name: None,
                    initial_rate,
                };
            }
            Self {
                handle,
                name: Some(job_name),
                initial_rate,
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = logger;
            Self {
                name: None,
                initial_rate,
            }
        }
    }

    fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    fn initial_rate(&self) -> u32 {
        self.initial_rate
    }

    fn attach_child(&self, child: &Child) -> bool {
        #[cfg(target_os = "windows")]
        {
            if self.handle.is_null() {
                return false;
            }
            let h_proc = child.as_raw_handle() as *mut std::ffi::c_void;
            unsafe { win_job::AssignProcessToJobObject(self.handle, h_proc) != 0 }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = child;
            false
        }
    }

    #[cfg(test)]
    fn active_processes(&self) -> u32 {
        #[cfg(target_os = "windows")]
        {
            if self.handle.is_null() {
                return 0;
            }
            let mut info = JobObjectBasicAccountingInformation::default();
            let mut ret_len = 0u32;
            let ok = unsafe {
                win_job::QueryInformationJobObject(
                    self.handle,
                    win_job::JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION,
                    (&mut info as *mut JobObjectBasicAccountingInformation)
                        as *mut std::ffi::c_void,
                    std::mem::size_of::<JobObjectBasicAccountingInformation>() as u32,
                    &mut ret_len,
                ) != 0
            };
            if ok {
                info.active_processes
            } else {
                0
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            0
        }
    }
}

impl Drop for WinCpuCapJob {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        {
            if !self.handle.is_null() {
                unsafe {
                    win_job::CloseHandle(self.handle);
                }
                self.handle = std::ptr::null_mut();
            }
        }
    }
}

impl BrowserJob {
    fn new() -> Self {
        #[cfg(target_os = "windows")]
        {
            let handle = unsafe { win_job::CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
            let vault_handle =
                unsafe { win_job::CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
            Self {
                handle,
                vault_handle,
                attached: false,
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            Self { attached: false }
        }
    }

    fn attach_child(&mut self, child: &Child) -> bool {
        #[cfg(target_os = "windows")]
        {
            if self.handle.is_null() {
                return false;
            }
            let h_proc = child.as_raw_handle() as *mut std::ffi::c_void;
            let ok = unsafe { win_job::AssignProcessToJobObject(self.handle, h_proc) != 0 };
            self.attached = ok;
            ok
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = child;
            false
        }
    }

    fn attach_vault(&mut self, child: &Child, kill_on_close: bool) -> bool {
        #[cfg(target_os = "windows")]
        {
            if self.vault_handle.is_null() {
                return false;
            }
            let mut info = JobObjectExtendedLimitInformation::default();
            info.basic_limit_information.limit_flags = win_job::JOB_OBJECT_LIMIT_BREAKAWAY_OK
                | if kill_on_close {
                    win_job::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                } else {
                    0
                };
            let _ = unsafe {
                win_job::SetInformationJobObject(
                    self.vault_handle,
                    win_job::JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&info as *const JobObjectExtendedLimitInformation)
                        as *const std::ffi::c_void,
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                )
            };
            let h_proc = child.as_raw_handle() as *mut std::ffi::c_void;
            unsafe { win_job::AssignProcessToJobObject(self.vault_handle, h_proc) != 0 }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (child, kill_on_close);
            false
        }
    }

    fn is_attached(&self) -> bool {
        self.attached
    }

    #[cfg(test)]
    fn vault_limit_flags(&self) -> Option<u32> {
        #[cfg(target_os = "windows")]
        {
            if self.vault_handle.is_null() {
                return None;
            }
            let mut info = JobObjectExtendedLimitInformation::default();
            let mut ret_len = 0u32;
            let ok = unsafe {
                win_job::QueryInformationJobObject(
                    self.vault_handle,
                    win_job::JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&mut info as *mut JobObjectExtendedLimitInformation)
                        as *mut std::ffi::c_void,
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                    &mut ret_len,
                ) != 0
            };
            if ok {
                Some(info.basic_limit_information.limit_flags)
            } else {
                None
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    #[cfg(test)]
    fn vault_active_processes(&self) -> u32 {
        #[cfg(target_os = "windows")]
        {
            if self.vault_handle.is_null() {
                return 0;
            }
            let mut info = JobObjectBasicAccountingInformation::default();
            let mut ret_len = 0u32;
            let ok = unsafe {
                win_job::QueryInformationJobObject(
                    self.vault_handle,
                    win_job::JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION,
                    (&mut info as *mut JobObjectBasicAccountingInformation)
                        as *mut std::ffi::c_void,
                    std::mem::size_of::<JobObjectBasicAccountingInformation>() as u32,
                    &mut ret_len,
                ) != 0
            };
            if ok {
                info.active_processes
            } else {
                0
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            0
        }
    }

    fn active_processes(&self) -> u32 {
        #[cfg(target_os = "windows")]
        {
            if !self.attached || self.handle.is_null() {
                return 0;
            }
            let mut info = JobObjectBasicAccountingInformation::default();
            let mut ret_len = 0u32;
            let ok = unsafe {
                win_job::QueryInformationJobObject(
                    self.handle,
                    win_job::JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION,
                    (&mut info as *mut JobObjectBasicAccountingInformation)
                        as *mut std::ffi::c_void,
                    std::mem::size_of::<JobObjectBasicAccountingInformation>() as u32,
                    &mut ret_len,
                ) != 0
            };
            if ok {
                info.active_processes
            } else {
                0
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            0
        }
    }
}

impl Drop for BrowserJob {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        {
            if !self.handle.is_null() {
                unsafe {
                    win_job::CloseHandle(self.handle);
                }
                self.handle = std::ptr::null_mut();
            }
            if !self.vault_handle.is_null() {
                unsafe {
                    win_job::CloseHandle(self.vault_handle);
                }
                self.vault_handle = std::ptr::null_mut();
            }
        }
    }
}

#[derive(Clone)]
struct Logger {
    file: Arc<Mutex<Option<File>>>,
}

impl Logger {
    fn open(path: &Path) -> Self {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)
            .ok();
        Self {
            file: Arc::new(Mutex::new(file)),
        }
    }

    fn log(&self, line: &str) {
        if let Ok(mut guard) = self.file.lock() {
            if let Some(ref mut f) = *guard {
                let _ = writeln!(f, "{line}");
                let _ = f.flush();
            }
        }
        #[cfg(debug_assertions)]
        println!("{line}");
    }
}

struct CliOptions {
    firefox_path: Option<String>,
    profile_dir: Option<String>,
    server_bind: String,
    rdp_port: Option<u16>,
    perf_log: Option<String>,
    no_server: bool,
    keep_server: bool,
    open_vault: bool,
    register_default_browser: bool,
    unregister_default_browser: bool,
    detached: bool,
    urls: Vec<String>,
}

fn encode_file_uri_path(path_with_forward_slashes: &str) -> String {
    let mut out = String::with_capacity(path_with_forward_slashes.len() + 16);
    for ch in path_with_forward_slashes.chars() {
        match ch {
            '%' => out.push_str("%25"),
            ' ' => out.push_str("%20"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            '[' => out.push_str("%5B"),
            ']' => out.push_str("%5D"),
            _ => out.push(ch),
        }
    }
    out
}

fn has_url_scheme(s: &str) -> bool {
    let Some(colon) = s.find(':') else {
        return false;
    };
    if colon < 2 {
        return false;
    }
    let scheme = &s[..colon];
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn windows_path_to_file_uri(raw: &str) -> Option<String> {
    let stripped = if let Some(unc_rest) = raw.strip_prefix(r"\\?\UNC\") {
        let forward = unc_rest.replace('\\', "/");
        return Some(format!("file://{}", encode_file_uri_path(&forward)));
    } else if let Some(v) = raw.strip_prefix(r"\\?\") {
        v
    } else {
        raw
    };

    if let Some(unc) = stripped.strip_prefix(r"\\") {
        if !unc.is_empty() {
            let forward = unc.replace('\\', "/");
            return Some(format!("file://{}", encode_file_uri_path(&forward)));
        }
    }

    let bytes = stripped.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        let forward = stripped.replace('\\', "/");
        return Some(format!("file:///{}", encode_file_uri_path(&forward)));
    }

    None
}

/// Нормализует CLI-аргумент (URL или локальный путь Windows `C:\...` / `\\server\...` / существующий файл)
/// в корректный URI (`file:///C:/...` с экранированием `%`, пробела, `#`, `?`, `[`, `]`).
fn normalize_cli_target_to_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if has_url_scheme(trimmed) {
        return trimmed.to_string();
    }
    if let Some(uri) = windows_path_to_file_uri(trimmed) {
        return uri;
    }
    let p = Path::new(trimmed);
    if p.exists() {
        let abs = std::fs::canonicalize(p).unwrap_or_else(|_| {
            std::env::current_dir()
                .map(|cwd| cwd.join(p))
                .unwrap_or_else(|_| p.to_path_buf())
        });
        let abs_str = abs.to_string_lossy();
        if let Some(uri) = windows_path_to_file_uri(&abs_str) {
            return uri;
        }
        let forward = abs_str.replace('\\', "/");
        let trimmed_lead = forward.trim_start_matches('/');
        return format!("file:///{}", encode_file_uri_path(trimmed_lead));
    }
    trimmed.to_string()
}

fn parse_cli() -> CliOptions {
    let mut opts = CliOptions {
        firefox_path: None,
        profile_dir: None,
        server_bind: std::env::var("VAULT_BIND").unwrap_or_else(|_| "127.0.0.1:8765".to_string()),
        rdp_port: None,
        perf_log: std::env::var("LITTLECHROME_PERF_LOG").ok().filter(|s| !s.trim().is_empty()),
        no_server: false,
        keep_server: false,
        open_vault: false,
        register_default_browser: false,
        unregister_default_browser: false,
        detached: false,
        urls: Vec::new(),
    };

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--firefox" => {
                opts.firefox_path = args.next();
            }
            "--profile" => {
                opts.profile_dir = args.next();
            }
            "--server" => {
                if let Some(v) = args.next() {
                    opts.server_bind = v;
                }
            }
            "--rdp-port" => {
                if let Some(v) = args.next() {
                    opts.rdp_port = v.parse().ok();
                }
            }
            "--perf-log" => {
                opts.perf_log = args.next();
            }
            "--no-server" => opts.no_server = true,
            "--keep-server" => opts.keep_server = true,
            "--open-vault" => opts.open_vault = true,
            "--register-default-browser" => opts.register_default_browser = true,
            "--unregister-default-browser" => opts.unregister_default_browser = true,
            "--lc-detached" => opts.detached = true,
            "--help" | "-h" => {
                win_brand::show_error_dialog(
                    "LittleChrome — Справка",
                    "Использование: littlechrome.exe [опции] [URL...]\n\n\
                     --firefox <путь>            Явный путь к движку браузера\n\
                     --server <host:p>           Адрес vault-server (по умолчанию 127.0.0.1:8765)\n\
                     --perf-log <путь.csv>       Тестовый лог ОЗУ/ЦП каждые 250 мс\n\
                     --open-vault                Сразу открыть веб-менеджер паролей\n\
                     --register-default-browser  Зарегистрировать LittleChrome в Windows\n\
                     --no-server                 Не запускать локальный vault-server\n\
                     --keep-server               Не останавливать vault-server после выхода",
                );
                std::process::exit(0);
            }
            other => {
                let norm = normalize_cli_target_to_url(other);
                if !norm.is_empty() {
                    opts.urls.push(norm);
                }
            }
        }
    }
    opts
}

/// Определяет директорию пользовательских данных (профиль + vault.db + логи):
/// - В установленной версии (`<root>/.installed`): `%LOCALAPPDATA%\LittleChrome\UserData`
///   (обновления установщиком НИКОГДА не удаляют и не перезаписывают данные пользователя!).
/// - В портативной / dev-папке: `<root>/data`.
fn resolve_user_data_dir(project_root: &Path) -> PathBuf {
    if project_root.join(".installed").is_file() {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local_app_data)
                .join("LittleChrome")
                .join("UserData");
        }
    }
    project_root.join("data")
}

/// Передаёт URL в уже запущенное окно LittleChrome через локальный `vault-server` (`/api/system/command`),
/// чтобы клики по ссылкам в других приложениях (когда LittleChrome — браузер по умолчанию) мгновенно
/// открывались в новой вкладке без конфликта профиля.
fn try_handoff_urls_to_running_instance(bind: &str, urls: &[String]) -> bool {
    use std::io::Read;
    use std::net::TcpStream;

    if urls.is_empty() {
        return false;
    }
    let Ok(sock) = bind.parse::<SocketAddr>() else {
        return false;
    };

    let mut sent_any = false;
    for url in urls {
        let escaped = url.replace('\\', "\\\\").replace('"', "\\\"");
        let body = format!("{{\"action\":\"open_url\",\"url\":\"{escaped}\"}}");
        let req = format!(
            "POST /api/system/command HTTP/1.1\r\nHost: {bind}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        if let Ok(mut stream) = TcpStream::connect_timeout(&sock, Duration::from_millis(400)) {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
            if stream.write_all(req.as_bytes()).is_ok() {
                let mut resp = [0u8; 64];
                if let Ok(n) = stream.read(&mut resp) {
                    let head = String::from_utf8_lossy(&resp[..n]);
                    if head.contains(" 200 ") {
                        sent_any = true;
                    }
                }
            }
        }
    }
    sent_any
}

/// Определяет корень проекта (где лежат папки `firefox-profile` и `extension`).
fn locate_project_root() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        while let Some(d) = dir {
            if d.join("firefox-profile").is_dir() && d.join("extension").is_dir() {
                return Ok(d);
            }
            dir = d.parent().map(Path::to_path_buf);
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("firefox-profile").is_dir() && cwd.join("extension").is_dir() {
            return Ok(cwd);
        }
    }

    Err("Не найдены папки firefox-profile/ и extension/ рядом с littlechrome.exe.".into())
}

fn find_vault_server_binary(project_root: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let bin_name = "vault-server.exe";
    #[cfg(not(target_os = "windows"))]
    let bin_name = "vault-server";

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(bin_name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }

    let candidates = [
        project_root.join("bin").join(bin_name),
        project_root.join("target/release").join(bin_name),
        project_root.join("target/debug").join(bin_name),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

fn is_port_open(addr: &str) -> bool {
    let Ok(sock) = addr.parse::<SocketAddr>() else {
        return false;
    };
    match TcpListener::bind(sock) {
        Ok(_listener) => false,
        Err(err) => err.kind() == std::io::ErrorKind::AddrInUse,
    }
}

fn wait_for_port(addr: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if is_port_open(addr) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

fn pick_free_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Не удалось подобрать свободный порт для RDP: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Не удалось получить порт: {e}"))?
        .port();
    Ok(port)
}

fn spawn_vault_server(
    project_root: &Path,
    data_dir: &Path,
    bind: &str,
    perf_log: Option<&str>,
    cpu_cap_job_name: Option<&str>,
    logger: &Logger,
) -> Result<Option<Child>, String> {
    if is_port_open(bind) {
        logger.log(&format!(
            "[littlechrome] Веб-менеджер паролей уже запущен на http://{bind}"
        ));
        return Ok(None);
    }

    let Some(server_bin) = find_vault_server_binary(project_root) else {
        return Err("Не найден бинарник vault-server.exe. Выполните сборку через setup.ps1.".into());
    };

    let db_path = data_dir.join("vault.db");
    logger.log(&format!(
        "[littlechrome] Запуск vault-server ({}) на http://{bind}",
        server_bin.display()
    ));

    let mut cmd = Command::new(&server_bin);
    cmd.arg("--bind")
        .arg(bind)
        .arg("--db")
        .arg(&db_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    if let Some(pl) = perf_log {
        cmd.arg("--perf-log").arg(pl);
    }
    if let Some(job_name) = cpu_cap_job_name {
        cmd.env("LITTLECHROME_CPU_CAP_JOB", job_name);
    }

    #[cfg(target_os = "windows")]
    let base_flags = CREATE_NO_WINDOW;
    #[cfg(not(target_os = "windows"))]
    let base_flags = 0u32;

    let child = spawn_with_optional_breakaway(&mut cmd, base_flags)
        .map_err(|e| format!("Не удалось запустить vault-server: {e}"))?;

    Ok(Some(child))
}

/// Реализация Mozilla CityHash64 v1.0.3 (идентична `toolkit/mozapps/update/common/cityhash.cpp`),
/// вычисляющая точный хэш директории установки для `%PROGRAMDATA%\Mozilla-1de4eec8-1241-4177-a864-e594e8d1fb38\updates\<HASH>`.
mod cityhash_v103 {
    const K0: u64 = 0xc3a5_c85c_97cb_3127;
    const K1: u64 = 0xb492_b66f_be98_f273;
    const K2: u64 = 0x9ae1_6a3b_2f90_404f;
    const K3: u64 = 0xc949_d7c7_509e_6557;

    #[inline]
    fn fetch64(s: &[u8], off: usize) -> u64 {
        u64::from_le_bytes(s[off..off + 8].try_into().unwrap())
    }

    #[inline]
    fn fetch32(s: &[u8], off: usize) -> u32 {
        u32::from_le_bytes(s[off..off + 4].try_into().unwrap())
    }

    #[inline]
    fn rotate(val: u64, shift: u32) -> u64 {
        if shift == 0 {
            val
        } else {
            val.rotate_right(shift)
        }
    }

    #[inline]
    fn rotate_by_at_least_1(val: u64, shift: u32) -> u64 {
        (val >> shift) | (val << (64 - shift))
    }

    #[inline]
    fn shift_mix(val: u64) -> u64 {
        val ^ (val >> 47)
    }

    #[inline]
    fn hash_len_16(u: u64, v: u64) -> u64 {
        const K_MUL: u64 = 0x9ddf_ea08_eb38_2d69;
        let mut a = (u ^ v).wrapping_mul(K_MUL);
        a ^= a >> 47;
        let mut b = (v ^ a).wrapping_mul(K_MUL);
        b ^= b >> 47;
        b = b.wrapping_mul(K_MUL);
        b
    }

    fn hash_len_0_to_16(s: &[u8]) -> u64 {
        let len = s.len();
        if len > 8 {
            let a = fetch64(s, 0);
            let b = fetch64(s, len - 8);
            hash_len_16(
                a,
                rotate_by_at_least_1(b.wrapping_add(len as u64), len as u32),
            ) ^ b
        } else if len >= 4 {
            let a = fetch32(s, 0) as u64;
            hash_len_16((len as u64).wrapping_add(a << 3), fetch32(s, len - 4) as u64)
        } else if len > 0 {
            let a = s[0] as u32;
            let b = s[len >> 1] as u32;
            let c = s[len - 1] as u32;
            let y = a.wrapping_add(b << 8) as u64;
            let z = (len as u32).wrapping_add(c << 2) as u64;
            shift_mix(y.wrapping_mul(K2) ^ z.wrapping_mul(K3)).wrapping_mul(K2)
        } else {
            K2
        }
    }

    fn hash_len_17_to_32(s: &[u8]) -> u64 {
        let len = s.len();
        let a = fetch64(s, 0).wrapping_mul(K1);
        let b = fetch64(s, 8);
        let c = fetch64(s, len - 8).wrapping_mul(K2);
        let d = fetch64(s, len - 16).wrapping_mul(K0);
        hash_len_16(
            rotate(a.wrapping_sub(b), 43)
                .wrapping_add(rotate(c, 30))
                .wrapping_add(d),
            a.wrapping_add(rotate(b ^ K3, 20))
                .wrapping_sub(c)
                .wrapping_add(len as u64),
        )
    }

    #[inline]
    fn weak_hash_len_32_with_seeds(
        w: u64,
        x: u64,
        y: u64,
        z: u64,
        mut a: u64,
        mut b: u64,
    ) -> (u64, u64) {
        a = a.wrapping_add(w);
        b = rotate(b.wrapping_add(a).wrapping_add(z), 21);
        let c = a;
        a = a.wrapping_add(x);
        a = a.wrapping_add(y);
        b = b.wrapping_add(rotate(a, 44));
        (a.wrapping_add(z), b.wrapping_add(c))
    }

    #[inline]
    fn weak_hash_len_32_slice(s: &[u8], off: usize, a: u64, b: u64) -> (u64, u64) {
        weak_hash_len_32_with_seeds(
            fetch64(s, off),
            fetch64(s, off + 8),
            fetch64(s, off + 16),
            fetch64(s, off + 24),
            a,
            b,
        )
    }

    fn hash_len_33_to_64(s: &[u8]) -> u64 {
        let len = s.len();
        let mut z = fetch64(s, 24);
        let mut a = fetch64(s, 0)
            .wrapping_add((len as u64).wrapping_add(fetch64(s, len - 16)).wrapping_mul(K0));
        let mut b = rotate(a.wrapping_add(z), 52);
        let mut c = rotate(a, 37);
        a = a.wrapping_add(fetch64(s, 8));
        c = c.wrapping_add(rotate(a, 7));
        a = a.wrapping_add(fetch64(s, 16));
        let vf = a.wrapping_add(z);
        let vs = b.wrapping_add(rotate(a, 31)).wrapping_add(c);
        a = fetch64(s, 16).wrapping_add(fetch64(s, len - 32));
        z = fetch64(s, len - 8);
        b = rotate(a.wrapping_add(z), 52);
        c = rotate(a, 37);
        a = a.wrapping_add(fetch64(s, len - 24));
        c = c.wrapping_add(rotate(a, 7));
        a = a.wrapping_add(fetch64(s, len - 16));
        let wf = a.wrapping_add(z);
        let ws = b.wrapping_add(rotate(a, 31)).wrapping_add(c);
        let r = shift_mix(
            vf.wrapping_add(ws)
                .wrapping_mul(K2)
                .wrapping_add(wf.wrapping_add(vs).wrapping_mul(K0)),
        );
        shift_mix(r.wrapping_mul(K0).wrapping_add(vs)).wrapping_mul(K2)
    }

    pub fn city_hash_64(s: &[u8]) -> u64 {
        let len = s.len();
        if len <= 32 {
            if len <= 16 {
                return hash_len_0_to_16(s);
            } else {
                return hash_len_17_to_32(s);
            }
        } else if len <= 64 {
            return hash_len_33_to_64(s);
        }

        let mut x = fetch64(s, 0);
        let mut y = fetch64(s, len - 16) ^ K1;
        let mut z = fetch64(s, len - 56) ^ K0;
        let mut v = weak_hash_len_32_slice(s, len - 64, len as u64, y);
        let mut w = weak_hash_len_32_slice(s, len - 32, (len as u64).wrapping_mul(K1), K0);
        z = z.wrapping_add(shift_mix(v.1).wrapping_mul(K1));
        x = rotate(z.wrapping_add(x), 39).wrapping_mul(K1);
        y = rotate(y, 33).wrapping_mul(K1);

        let mut rem = (len - 1) & !63usize;
        let mut off = 0usize;
        loop {
            x = rotate(
                x.wrapping_add(y)
                    .wrapping_add(v.0)
                    .wrapping_add(fetch64(s, off + 16)),
                37,
            )
            .wrapping_mul(K1);
            y = rotate(
                y.wrapping_add(v.1).wrapping_add(fetch64(s, off + 48)),
                42,
            )
            .wrapping_mul(K1);
            x ^= w.1;
            y ^= v.0;
            z = rotate(z ^ w.0, 33);
            v = weak_hash_len_32_slice(s, off, v.1.wrapping_mul(K1), x.wrapping_add(w.0));
            w = weak_hash_len_32_slice(s, off + 32, z.wrapping_add(w.1), y);
            std::mem::swap(&mut z, &mut x);
            off += 64;
            rem -= 64;
            if rem == 0 {
                break;
            }
        }
        hash_len_16(
            hash_len_16(v.0, w.0)
                .wrapping_add(shift_mix(y).wrapping_mul(K1))
                .wrapping_add(z),
            hash_len_16(v.1, w.1).wrapping_add(x),
        )
    }

    pub fn mozilla_install_hash_utf16le(path_str: &str) -> String {
        let trimmed = path_str
            .strip_prefix(r"\\?\")
            .unwrap_or(path_str)
            .trim_end_matches(['\\', '/']);
        let mut bytes = Vec::with_capacity(trimmed.len() * 2);
        for unit in trimmed.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        format!("{:016X}", city_hash_64(&bytes))
    }
}

fn paths_refer_to_same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let canon = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = canon.to_string_lossy();
        s.strip_prefix(r"\\?\")
            .unwrap_or(&s)
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    norm(a) == norm(b)
}

fn remove_stale_policies_json(runtime_dir: &Path) {
    let dist_dir = runtime_dir.join("distribution");
    let stale_policies = dist_dir.join("policies.json");
    if stale_policies.exists() {
        let _ = std::fs::remove_file(&stale_policies);
    }
    if dist_dir.is_dir() {
        if std::fs::read_dir(&dist_dir).map_or(false, |mut d| d.next().is_none()) {
            let _ = std::fs::remove_dir(&dist_dir);
        }
    }
}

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
);

/// Гарантирует встроенные настройки по умолчанию через Gecko AutoConfig
/// (`runtime\defaults\pref\autoconfig.js` + `runtime\littlechrome.cfg`, строго LF `\n`).
/// НЕ использует `policies.json` и НЕ вызывает баннер «Браузером управляет ваша организация».
/// Пользовательские изменения в `about:preferences` свободно переопределяют `defaultPref(...)`.
fn ensure_bundled_default_prefs(runtime_dir: &Path) {
    let pref_dir = runtime_dir.join("defaults").join("pref");
    let autoconfig_path = pref_dir.join("autoconfig.js");
    if std::fs::read(&autoconfig_path).ok().as_deref() != Some(AUTOCONFIG_JS_CONTENT.as_bytes()) {
        if std::fs::create_dir_all(&pref_dir).is_ok() {
            let _ = std::fs::write(&autoconfig_path, AUTOCONFIG_JS_CONTENT.as_bytes());
        }
    }

    let cfg_path = runtime_dir.join("littlechrome.cfg");
    if std::fs::read(&cfg_path).ok().as_deref() != Some(LITTLECHROME_CFG_CONTENT.as_bytes()) {
        let _ = std::fs::write(&cfg_path, LITTLECHROME_CFG_CONTENT.as_bytes());
    }
}

/// Автоисправление зависшего обновления Gecko со статусом `pending-service` -> `pending`
/// строго для каталога `runtime_dir` самого LittleChrome (по точному CityHash64 v1.0.3,
/// никогда не затрагивая системный Firefox).
fn heal_pending_service_updates(runtime_dir: &Path, logger: &Logger) {
    #[cfg(target_os = "windows")]
    {
        let mut hashes: Vec<String> = Vec::new();
        let mut push_path_hashes = |p: &Path| {
            let raw = p.to_string_lossy().to_string();
            let h_orig = cityhash_v103::mozilla_install_hash_utf16le(&raw);
            if !hashes.contains(&h_orig) {
                hashes.push(h_orig);
            }
            let h_lower = cityhash_v103::mozilla_install_hash_utf16le(&raw.to_lowercase());
            if !hashes.contains(&h_lower) {
                hashes.push(h_lower);
            }
        };
        if let Ok(canon) = std::fs::canonicalize(runtime_dir) {
            push_path_hashes(&canon);
        }
        push_path_hashes(runtime_dir);

        let mut base_dirs: Vec<PathBuf> = Vec::new();
        if let Ok(pd) = std::env::var("PROGRAMDATA") {
            base_dirs.push(
                PathBuf::from(pd)
                    .join("Mozilla-1de4eec8-1241-4177-a864-e594e8d1fb38")
                    .join("updates"),
            );
        }
        if let Ok(la) = std::env::var("LOCALAPPDATA") {
            base_dirs.push(PathBuf::from(la).join("Mozilla").join("updates"));
        }

        for base in base_dirs {
            for hash in &hashes {
                let update_dir = base.join(hash);
                let status_path = update_dir.join("updates").join("0").join("update.status");
                let Ok(status_raw) = std::fs::read_to_string(&status_path) else {
                    continue;
                };
                if status_raw.trim().starts_with("pending-service") {
                    if std::fs::write(&status_path, "pending\n").is_ok() {
                        let active_xml = update_dir.join("active-update.xml");
                        if let Ok(xml) = std::fs::read_to_string(&active_xml) {
                            if xml.contains("state=\"pending-service\"") {
                                let fixed = xml.replace(
                                    "state=\"pending-service\"",
                                    "state=\"pending\"",
                                );
                                let _ = std::fs::write(&active_xml, fixed);
                            }
                        }
                        logger.log(&format!(
                            "[littlechrome] Исправлен статус обновления pending-service -> pending ({})",
                            update_dir.display()
                        ));
                    }
                }
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (runtime_dir, logger);
    }
}

const BRAND_PRE_VISIBLE_POLL_MS: u64 = 35;
const BRAND_POST_VISIBLE_FAST_POLLS: u32 = 8;
const BRAND_POST_VISIBLE_POLL_MS: u64 = 35;
const BRAND_SETTLE_CHECK_MS: u64 = 3_000;
const BRAND_STEADY_CHECK_MS: u64 = 60_000;

fn compute_brand_poll_sleep_ms(
    visible_seen: bool,
    started_elapsed: Duration,
    post_visible_fast_polls: &mut u32,
    all_branded: bool,
    did_3s_steady_check: &mut bool,
) -> u64 {
    if !visible_seen {
        if started_elapsed < Duration::from_secs(35) {
            BRAND_PRE_VISIBLE_POLL_MS
        } else {
            500
        }
    } else if *post_visible_fast_polls < BRAND_POST_VISIBLE_FAST_POLLS {
        *post_visible_fast_polls += 1;
        BRAND_POST_VISIBLE_POLL_MS
    } else if all_branded {
        if !*did_3s_steady_check {
            *did_3s_steady_check = true;
            BRAND_SETTLE_CHECK_MS
        } else {
            BRAND_STEADY_CHECK_MS
        }
    } else {
        500
    }
}

fn fatal_exit(logger: Option<&Logger>, msg: &str) -> ! {
    if let Some(l) = logger {
        l.log(&format!("[ошибка] {msg}"));
    }
    win_brand::show_error_dialog("LittleChrome — Ошибка запуска", msg);
    std::process::exit(1);
}

fn main() {
    win_brand::set_process_app_user_model_id("LittleChrome.Browser");
    // Удаляем временный .old файл, если бинарник обновлялся при запущенном браузере
    if let Ok(exe) = std::env::current_exe() {
        let old = exe.with_extension("exe.old");
        let _ = std::fs::remove_file(old);
    }

    let opts = parse_cli();

    let project_root = match locate_project_root() {
        Ok(r) => r,
        Err(e) => fatal_exit(None, &e),
    };

    let ico_path = project_root.join("assets").join("littlechrome.ico");
    let current_exe = std::env::current_exe().unwrap_or_else(|_| project_root.join("bin/littlechrome.exe"));

    if opts.unregister_default_browser {
        win_brand::unregister_windows_default_browser();
        return;
    }
    if opts.register_default_browser {
        win_brand::init_com_for_thread();
        if let Err(e) = win_brand::register_windows_default_browser(
            &project_root,
            &current_exe,
            &ico_path,
            APP_VERSION,
        ) {
            fatal_exit(None, &format!("Ошибка регистрации браузера по умолчанию: {e}"));
        }
        return;
    }

    // Если браузер уже запущен и кликнули по внешней ссылке (браузер по умолчанию) — передаём URL в существующее окно!
    if opts.profile_dir.is_none()
        && !opts.urls.is_empty()
        && is_port_open(&opts.server_bind)
        && try_handoff_urls_to_running_instance(&opts.server_bind, &opts.urls)
    {
        return;
    }

    // Если LittleChrome запущен из стороннего приложения (Discord / Telegram / Steam / чужой Job Object)
    // и ещё не отвязан — перезапускаем через Explorer COM (`IShellDispatch2::ShellExecute`),
    // чтобы процесс жил прямо под `explorer.exe`, полностью вне Job Object хост-приложения!
    if !opts.detached
        && opts.rdp_port.is_none()
        && !win_brand::is_parent_explorer_or_self()
    {
        let orig_args: Vec<String> = std::env::args().skip(1).collect();
        if win_brand::detach_via_explorer_or_breakaway(&current_exe, &orig_args) {
            return;
        }
    }

    let data_dir = resolve_user_data_dir(&project_root);
    let _ = std::fs::create_dir_all(&data_dir);
    let logger = Logger::open(&data_dir.join("littlechrome.log"));

    let firefox_bin = match firefox::find_firefox_binary(opts.firefox_path.as_deref(), Some(&project_root)) {
        Some(p) => p,
        None => fatal_exit(
            Some(&logger),
            "Движок браузера не найден ни в папке runtime/, ни в системе.\n\n\
             Скачайте полную сборку LittleChrome со встроенным движком.",
        ),
    };

    // Создаём собственный Win32 Job Object лаунчера (отдельные дескрипторы для Gecko и vault-server)
    // и именованный вложенный `cpu_cap_job` для аппаратного `JobObjectCpuRateControlInformation` (без KILL_ON_JOB_CLOSE).
    let mut browser_job = BrowserJob::new();
    let cpu_cap_job = WinCpuCapJob::new(Some(&logger));

    // 1. Параллельный старт: запускаем vault-server ДО sync_profile(), чтобы SQLite и HTTP
    //    инициализировались одновременно с синхронизацией файлов профиля!
    let mut vault_child: Option<Child> = None;
    if !opts.no_server {
        match spawn_vault_server(
            &project_root,
            &data_dir,
            &opts.server_bind,
            opts.perf_log.as_deref(),
            cpu_cap_job.name(),
            &logger,
        ) {
            Ok(child) => {
                if let Some(ref vc) = child {
                    // `vault-server.exe` намеренно НЕ привязывается к `cpu_cap_job`:
                    // он управляет лимитом ЦП Gecko снаружи через `LITTLECHROME_CPU_CAP_JOB`
                    // без само-троттлинга, оставаясь только в `BrowserJob::vault_handle`.
                    let _ = browser_job.attach_vault(vc, !opts.keep_server);
                }
                vault_child = child;
            }
            Err(e) => logger.log(&format!("[предупреждение] {e}")),
        }
    }

    // 2. Синхронизация изолированного профиля, Chrome-темы, иконки окна и brand.ftl
    let template_dir = project_root.join("firefox-profile");
    let profile_dir = opts
        .profile_dir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join("profile"));
    let first_run = match firefox::sync_profile(&template_dir, &profile_dir, Some(&ico_path)) {
        Ok(fr) => fr,
        Err(e) => {
            if let Some(mut vc) = vault_child {
                let _ = vc.kill();
            }
            fatal_exit(Some(&logger), &e);
        }
    };

    // 2.5 Запускаем ОРИГИНАЛЬНЫЙ подписанный `firefox.exe` (встроенный `runtime/firefox.exe` или системный):
    //     НЕ патчим PE-ресурсы exe, чтобы сохранялась цифровая подпись Mozilla Authenticode + `firefox.exe.sig`
    //     для 100% работы Widevine DRM (защищённое аудио и видео)!
    //     Имя «LittleChrome» в Windows/Диспетчере задач и на панели задач обеспечивается синхронной очисткой
    //     устаревших Firefox*.lnk на наш runtime, ярлыком Меню «Пуск» с AppUserModelID `LittleChrome.Browser`,
    //     MuiCache + `win_brand.rs` + `main-window.ico` ДО запуска `firefox.exe`!
    win_brand::init_com_for_thread();
    win_brand::remove_stale_runtime_firefox_shortcuts(&project_root);
    win_brand::ensure_start_menu_shortcut(&current_exe, &project_root, &ico_path);
    win_brand::sync_all_muicache_names(&project_root, &current_exe, Some(&firefox_bin));
    let bundled_runtime_dir = project_root.join("runtime");
    let is_bundled_runtime = firefox_bin
        .parent()
        .map_or(false, |p| paths_refer_to_same_dir(p, &bundled_runtime_dir));
    if is_bundled_runtime {
        remove_stale_policies_json(&bundled_runtime_dir);
        ensure_bundled_default_prefs(&bundled_runtime_dir);
        heal_pending_service_updates(&bundled_runtime_dir, &logger);
    }
    let launch_bin = firefox_bin.clone();

    // Дожидаемся готовности vault-server ТОЛЬКО если сразу открываем веб-интерфейс хранилища;
    // в обычном запуске Firefox стартует мгновенно параллельно с инициализацией vault-server!
    let opens_vault_tab = opts.urls.is_empty() && (first_run || opts.open_vault);
    if opens_vault_tab
        && vault_child.is_some()
        && !wait_for_port(&opts.server_bind, Duration::from_secs(8))
    {
        logger.log(&format!(
            "[предупреждение] vault-server не начал отвечать на {} в течение 8 секунд",
            opts.server_bind
        ));
    }

    // 3. Запуск Gecko с профилем LittleChrome и локальным RDP-портом
    let rdp_port = match opts.rdp_port {
        Some(p) => p,
        None => match pick_free_port() {
            Ok(p) => p,
            Err(e) => fatal_exit(Some(&logger), &e),
        },
    };

    let mut cmd = Command::new(&launch_bin);
    cmd.arg("-profile")
        .arg(&profile_dir)
        .arg("-no-remote")
        .arg("-wait-for-browser")
        .arg("--allow-downgrade")
        .arg("--start-debugger-server")
        .arg(rdp_port.to_string())
        .env("MOZ_ALLOW_DOWNGRADE", "1")
        .env("MOZ_CRASHREPORTER_DISABLE", "1")
        .env("MOZ_DISABLE_CONTENT_SANDBOX_TELEMETRY", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    if !opts.urls.is_empty() {
        for url in &opts.urls {
            cmd.arg(url);
        }
    } else if first_run || opts.open_vault {
        cmd.arg(format!("http://{}", opts.server_bind));
    }

    logger.log(&format!(
        "[littlechrome] Запуск Gecko ({}), RDP порт: {rdp_port}",
        launch_bin.display()
    ));

    let mut ff_child = match spawn_with_optional_breakaway(&mut cmd, 0) {
        Ok(c) => c,
        Err(e) => {
            if let Some(mut vc) = vault_child {
                let _ = vc.kill();
            }
            fatal_exit(Some(&logger), &format!("Не удалось запустить браузер: {e}"));
        }
    };

    // Привязываем дерево процессов Firefox к именованному `cpu_cap_job` (вложенный Job Object —
    // 100% дочерних процессов наследуют с t=0 мс!), а затем к `browser_job` для lifecycle-учёта.
    if cpu_cap_job.attach_child(&ff_child) {
        logger.log(&format!(
            "[littlechrome] cpu_cap_job attached ({}), initial_rate={}",
            cpu_cap_job.name().unwrap_or(""),
            cpu_cap_job.initial_rate()
        ));
    } else if cpu_cap_job.name().is_some() {
        logger.log("[предупреждение] Не удалось привязать firefox.exe к cpu_cap_job");
    }
    let job_attached = browser_job.attach_child(&ff_child);
    let close_rdp_after_init = opts.rdp_port.is_none() && job_attached;

    // 4. Подключение расширения и parent-process runtime (ребрендинг + ОЗУ вкладок + Memory Saver)
    let extension_dir = project_root.join("extension");
    let bootstrap_path = project_root.join("firefox-profile/littlechrome-bootstrap.js");
    let bootstrap_js = std::fs::read_to_string(&bootstrap_path).ok().map(|src| {
        if close_rdp_after_init {
            format!("globalThis.__lcCloseRdpAfterInit = true;\n{src}")
        } else {
            src
        }
    });
    let ext_dir_init = extension_dir.clone();
    let bootstrap_js_init = bootstrap_js.clone();
    let ext_logger = logger.clone();

    let ext_thread = std::thread::spawn(move || {
        let rt_logger = ext_logger.clone();
        match rdp::setup_browser_via_rdp(
            rdp_port,
            &ext_dir_init,
            bootstrap_js_init.as_deref(),
            close_rdp_after_init,
            Duration::from_secs(35),
            move |runtime_status| match runtime_status {
                Ok(status) => rt_logger.log(&format!(
                    "[littlechrome] Runtime-модуль (ребрендинг + ОЗУ + Memory Saver) активен ({status})"
                )),
                Err(e) => rt_logger.log(&format!("[предупреждение] Runtime-модуль: {e}")),
            },
        ) {
            Ok(res) => {
                ext_logger.log(&format!(
                    "[littlechrome] Встроенный модуль подключён ({})",
                    res.addon_id
                ));
            }
            Err(e) => {
                ext_logger.log(&format!(
                    "[предупреждение] Ошибка RDP-подключения: {e}"
                ));
            }
        }
    });

    // 5. Фоновое переименование заголовка, иконка «Минимализм» и AppUserModelID/RelaunchCommand
    //    (Condvar обеспечивает мгновенное пробуждение < 0.1мс при выходе или перезапуске после обновления!)
    let brand_signal = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let brand_stop = Arc::clone(&brand_signal);
    let brand_ico_path = ico_path.clone();
    let brand_root = project_root.clone();
    let brand_firefox_bin = firefox_bin.clone();
    let exe_path = current_exe.clone();
    let brand_thread = std::thread::spawn(move || {
        win_brand::init_com_for_thread();
        // Обновляем ярлык Меню «Пуск» с PKEY_AppUserModel_ID = "LittleChrome.Browser",
        // чтобы панель задач Windows всегда отображала «LittleChrome»!
        win_brand::ensure_start_menu_shortcut(&exe_path, &brand_root, &brand_ico_path);
        let mut icons = win_brand::WindowIconHandles::load(&brand_ico_path);
        let mut last_ico_mtime = std::fs::metadata(&brand_ico_path)
            .ok()
            .and_then(|m| m.modified().ok());
        #[cfg(target_os = "windows")]
        let identity = Some(win_brand::TaskbarIdentity {
            app_id: "LittleChrome.Browser".to_string(),
            relaunch_cmd: format!("\"{}\"", exe_path.display()),
            relaunch_icon: format!("{},0", brand_ico_path.display()),
            relaunch_name: "LittleChrome".to_string(),
        });
        #[cfg(not(target_os = "windows"))]
        let identity: Option<win_brand::TaskbarIdentity> = None;

        let (lock, cvar) = &*brand_stop;
        let mut seen = std::collections::HashMap::new();
        let mut trimmed_self = false;
        let mut brand_started_at = Instant::now();
        let mut post_visible_fast_polls: u32 = 0;
        let mut did_3s_steady_check = false;
        let mut muicache_refreshed_1 = false;
        loop {
            {
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                if guard.0 {
                    break;
                }
                if guard.1 {
                    guard.1 = false;
                    seen.clear();
                    brand_started_at = Instant::now();
                    post_visible_fast_polls = 0;
                    did_3s_steady_check = false;
                    muicache_refreshed_1 = false;
                }
            }
            // Если пользователь сменил иконку браузера в настройках — мгновенно перечитываем .ico!
            let cur_ico_mtime = std::fs::metadata(&brand_ico_path)
                .ok()
                .and_then(|m| m.modified().ok());
            if cur_ico_mtime != last_ico_mtime {
                last_ico_mtime = cur_ico_mtime;
                icons = win_brand::WindowIconHandles::load(&brand_ico_path);
                seen.clear();
                post_visible_fast_polls = 0;
                did_3s_steady_check = false;
            }
            win_brand::rebrand_browser_windows(icons.as_ref(), identity.as_ref(), &mut seen);
            let visible_seen = seen.values().any(|&(_, vis)| vis);
            if visible_seen && !muicache_refreshed_1 {
                muicache_refreshed_1 = true;
                win_brand::sync_all_muicache_names(
                    &brand_root,
                    &exe_path,
                    Some(&brand_firefox_bin),
                );
            }
            let all_branded = visible_seen
                && win_brand::all_windows_branded(&seen)
                && post_visible_fast_polls >= BRAND_POST_VISIBLE_FAST_POLLS;
            if all_branded && !trimmed_self {
                trimmed_self = true;
                win_brand::trim_current_process_ws();
            }
            let sleep_ms = compute_brand_poll_sleep_ms(
                visible_seen,
                brand_started_at.elapsed(),
                &mut post_visible_fast_polls,
                all_branded,
                &mut did_3s_steady_check,
            );
            let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let (guard, _) = cvar
                .wait_timeout_while(guard, Duration::from_millis(sleep_ms), |st| !st.0 && !st.1)
                .unwrap_or_else(|e| e.into_inner());
            if guard.0 {
                break;
            }
        }
    });

    // Ждём завершения браузера: в продакшн-режиме (где DevToolsServer закрывается после init)
    // отслеживаем активные процессы через Win32 Job Object и при перезапуске движка после установки
    // обновления автоматически переподключаем bootstrap + расширение LittleChrome!
    let _ = ff_child.wait();
    let _ = ext_thread.join();

    let rdp_addr = format!("127.0.0.1:{rdp_port}");
    if close_rdp_after_init && browser_job.is_attached() {
        let mut last_reinject_at: Option<Instant> = None;
        while browser_job.active_processes() > 0 {
            let cooldown_ok = last_reinject_at
                .map_or(true, |t| t.elapsed() >= Duration::from_secs(3));
            if cooldown_ok && is_port_open(&rdp_addr) {
                logger.log(
                    "[littlechrome] Обнаружен перезапуск движка (установка обновления) — повторное подключение LittleChrome...",
                );
                if is_bundled_runtime {
                    remove_stale_policies_json(&bundled_runtime_dir);
                    ensure_bundled_default_prefs(&bundled_runtime_dir);
                }
                let _ = firefox::sync_profile(&template_dir, &profile_dir, Some(&ico_path));
                win_brand::sync_all_muicache_names(&project_root, &current_exe, Some(&firefox_bin));
                {
                    let (lock, cvar) = &*brand_signal;
                    if let Ok(mut st) = lock.lock() {
                        st.1 = true;
                    }
                    cvar.notify_all();
                }
                let rt_logger = logger.clone();
                match rdp::setup_browser_via_rdp(
                    rdp_port,
                    &extension_dir,
                    bootstrap_js.as_deref(),
                    close_rdp_after_init,
                    Duration::from_secs(35),
                    move |runtime_status| match runtime_status {
                        Ok(status) => rt_logger.log(&format!(
                            "[littlechrome] Runtime-модуль переподключён после обновления ({status})"
                        )),
                        Err(e) => rt_logger.log(&format!(
                            "[предупреждение] Runtime-модуль после обновления: {e}"
                        )),
                    },
                ) {
                    Ok(res) => {
                        logger.log(&format!(
                            "[littlechrome] Встроенный модуль переподключён после обновления ({})",
                            res.addon_id
                        ));
                    }
                    Err(e) => {
                        logger.log(&format!(
                            "[предупреждение] Ошибка RDP-переподключения после обновления: {e}"
                        ));
                    }
                }
                last_reinject_at = Some(Instant::now());
                std::thread::sleep(Duration::from_millis(1500));
                continue;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    } else {
        while is_port_open(&rdp_addr) || browser_job.active_processes() > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    {
        let (lock, cvar) = &*brand_signal;
        if let Ok(mut st) = lock.lock() {
            st.0 = true;
        }
        cvar.notify_all();
    }
    let _ = brand_thread.join();

    if !opts.keep_server {
        if let Some(mut vc) = vault_child {
            logger.log("[littlechrome] Остановка локального vault-server...");
            let _ = vc.kill();
            let _ = vc.wait();
        }
    }
    logger.log("[littlechrome] Завершение работы.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_port_open_fast_bind_probe() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        assert!(is_port_open(&addr));
        drop(listener);
        assert!(!is_port_open(&addr));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_job_object_struct_and_creation() {
        assert_eq!(
            std::mem::size_of::<JobObjectBasicAccountingInformation>(),
            48
        );
        let job = BrowserJob::new();
        assert!(!job.handle.is_null());
        assert!(!job.is_attached());
        assert_eq!(job.active_processes(), 0);
    }

    #[test]
    fn test_cpu_cap_job_startup_rate_and_creation() {
        assert_eq!(compute_initial_startup_cpu_rate(12), 10_000);
        assert_eq!(compute_initial_startup_cpu_rate(16), 10_000);
        assert_eq!(compute_initial_startup_cpu_rate(8), 10_000);
        assert_eq!(compute_initial_startup_cpu_rate(4), 10_000);
        assert_eq!(compute_initial_startup_cpu_rate(24), 10_000);
        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                std::mem::size_of::<JobObjectCpuRateControlInformation>(),
                8
            );
            let cpu_job = WinCpuCapJob::new(None);
            assert!(
                cpu_job.name().is_some(),
                "Named Local\\LittleChromeCpuCap_<pid> job must initialize cleanly on Windows"
            );
            assert!(cpu_job
                .name()
                .unwrap()
                .starts_with("Local\\LittleChromeCpuCap_"));
        }
    }

    #[test]
    fn test_mozilla_cityhash64_v103_install_hashes() {
        let base_hash = cityhash_v103::mozilla_install_hash_utf16le(
            r"C:\Program Files\LittleChrome\runtime",
        );
        assert_eq!(base_hash.len(), 16);
        assert!(base_hash.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(
            cityhash_v103::mozilla_install_hash_utf16le(
                r"C:\Program Files\Firefox Developer Edition"
            ),
            "CA9422711AE1A81C"
        );
        // Trailing backslash and verbatim \\?\ prefix are normalized cleanly
        assert_eq!(
            cityhash_v103::mozilla_install_hash_utf16le(
                r"\\?\C:\Program Files\LittleChrome\runtime\"
            ),
            base_hash
        );
    }

    #[test]
    fn test_ensure_bundled_default_prefs_autoconfig_lf_and_idempotent() {
        let tmp = std::env::temp_dir().join(format!(
            "lc_autoconfig_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        ensure_bundled_default_prefs(&tmp);

        let autoconfig_path = tmp.join("defaults").join("pref").join("autoconfig.js");
        let cfg_path = tmp.join("littlechrome.cfg");
        let policies_path = tmp.join("distribution").join("policies.json");

        assert!(autoconfig_path.is_file());
        assert!(cfg_path.is_file());
        assert!(
            !policies_path.exists(),
            "ensure_bundled_default_prefs must NEVER create policies.json"
        );

        let ac_bytes = std::fs::read(&autoconfig_path).unwrap();
        let cfg_bytes = std::fs::read(&cfg_path).unwrap();

        assert_eq!(ac_bytes, AUTOCONFIG_JS_CONTENT.as_bytes());
        assert_eq!(cfg_bytes, LITTLECHROME_CFG_CONTENT.as_bytes());
        assert!(!ac_bytes.contains(&b'\r'), "autoconfig.js must use strict LF");
        assert!(!cfg_bytes.contains(&b'\r'), "littlechrome.cfg must use strict LF");
        assert!(
            std::str::from_utf8(&cfg_bytes).unwrap().starts_with("//"),
            "Gecko AutoConfig .cfg must begin with a comment line"
        );
        let cfg_text = std::str::from_utf8(&cfg_bytes).unwrap();
        assert!(cfg_text.contains("defaultPref(\"browser.launcherProcess.enabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"dom.security.https_only_mode\", true);"));
        assert!(cfg_text.contains("defaultPref(\"dom.security.https_only_mode.upgrade_local\", false);"));
        assert!(cfg_text.contains("defaultPref(\"signon.rememberSignons\", false);"));
        assert!(cfg_text.contains("defaultPref(\"signon.autofillForms\", false);"));
        assert!(cfg_text.contains("defaultPref(\"signon.generation.enabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"signon.management.page.breach-alerts.enabled\", false);"));

        // Idempotent second call leaves exact bytes intact
        ensure_bundled_default_prefs(&tmp);
        assert_eq!(std::fs::read(&autoconfig_path).unwrap(), ac_bytes);
        assert_eq!(std::fs::read(&cfg_path).unwrap(), cfg_bytes);
        assert!(!policies_path.exists());

        // Self-heals CRLF or corrupted content
        std::fs::write(
            &autoconfig_path,
            AUTOCONFIG_JS_CONTENT.replace('\n', "\r\n"),
        )
        .unwrap();
        ensure_bundled_default_prefs(&tmp);
        assert_eq!(std::fs::read(&autoconfig_path).unwrap(), ac_bytes);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_normalize_cli_target_to_url() {
        assert_eq!(APP_VERSION, "1.1.9");
        assert_eq!(
            normalize_cli_target_to_url("https://example.com/a?b=1#top"),
            "https://example.com/a?b=1#top"
        );
        assert_eq!(
            normalize_cli_target_to_url("file:///C:/already%20encoded.html"),
            "file:///C:/already%20encoded.html"
        );
        assert_eq!(normalize_cli_target_to_url("about:preferences"), "about:preferences");
        assert_eq!(
            normalize_cli_target_to_url(r"C:\Users\Test User\50% #1 [draft]?.html"),
            "file:///C:/Users/Test%20User/50%25%20%231%20%5Bdraft%5D%3F.html"
        );
        assert_eq!(
            normalize_cli_target_to_url("D:/Docs/report final.pdf"),
            "file:///D:/Docs/report%20final.pdf"
        );
        assert_eq!(
            normalize_cli_target_to_url(r"\\fileserver\share\my doc [1].html"),
            "file://fileserver/share/my%20doc%20%5B1%5D.html"
        );
    }

    #[test]
    fn test_brand_poll_sleep_cadence() {
        let mut fast_polls = 0u32;
        let mut did_3s = false;

        // 35 ms until first visible window (and 500 ms fallback after 35 s)
        assert_eq!(
            compute_brand_poll_sleep_ms(
                false,
                Duration::from_millis(100),
                &mut fast_polls,
                false,
                &mut did_3s
            ),
            35
        );
        assert_eq!(
            compute_brand_poll_sleep_ms(
                false,
                Duration::from_secs(36),
                &mut fast_polls,
                false,
                &mut did_3s
            ),
            500
        );

        // 8 x 35 ms post-visible fast polls
        for _ in 0..8 {
            assert_eq!(
                compute_brand_poll_sleep_ms(
                    true,
                    Duration::from_secs(1),
                    &mut fast_polls,
                    false,
                    &mut did_3s
                ),
                35
            );
        }
        assert_eq!(fast_polls, 8);

        // 3000 ms once after all_branded becomes true, then 60_000 ms steady check
        assert_eq!(
            compute_brand_poll_sleep_ms(
                true,
                Duration::from_secs(2),
                &mut fast_polls,
                true,
                &mut did_3s
            ),
            3_000
        );
        assert!(did_3s);
        assert_eq!(
            compute_brand_poll_sleep_ms(
                true,
                Duration::from_secs(5),
                &mut fast_polls,
                true,
                &mut did_3s
            ),
            60_000
        );
        assert_eq!(
            compute_brand_poll_sleep_ms(
                true,
                Duration::from_secs(65),
                &mut fast_polls,
                true,
                &mut did_3s
            ),
            60_000
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_cpu_cap_job_attaches_only_browser_and_keeps_vault_in_browser_job() {
        let mut browser_job = BrowserJob::new();
        let cpu_cap_job = WinCpuCapJob::new(None);
        assert!(cpu_cap_job.name().is_some());

        let spawn_blocker = || {
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            let mut cmd = Command::new("sort.exe");
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            spawn_with_optional_breakaway(&mut cmd, DETACHED_PROCESS).unwrap()
        };

        let mut mock_vault = spawn_blocker();
        let mut mock_browser = spawn_blocker();

        assert!(
            browser_job.attach_vault(&mock_vault, true),
            "vault process must attach to BrowserJob::vault_handle"
        );
        assert!(
            cpu_cap_job.attach_child(&mock_browser),
            "browser process must attach to cpu_cap_job"
        );
        assert!(
            browser_job.attach_child(&mock_browser),
            "browser process must also attach to BrowserJob::handle"
        );

        assert_eq!(
            browser_job.active_processes(),
            1,
            "BrowserJob::handle must track only the browser tree, not vault-server"
        );
        assert_eq!(
            browser_job.vault_active_processes(),
            1,
            "BrowserJob::vault_handle must track vault-server independently"
        );
        assert_eq!(
            cpu_cap_job.active_processes(),
            1,
            "WinCpuCapJob must attach ONLY the browser process tree, never vault-server"
        );

        let _ = mock_vault.kill();
        let _ = mock_vault.wait();
        assert_eq!(
            browser_job.active_processes(),
            1,
            "terminating vault process must leave browser process untouched"
        );
        assert_eq!(
            cpu_cap_job.active_processes(),
            1,
            "terminating vault process must leave browser process in cpu_cap_job untouched"
        );

        let _ = mock_browser.kill();
        let _ = mock_browser.wait();
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_vault_job_allows_breakaway_with_and_without_kill_on_close() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<JobObjectExtendedLimitInformation>(), 144);

        let spawn_blocker = || {
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            let mut cmd = Command::new("sort.exe");
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            spawn_with_optional_breakaway(&mut cmd, DETACHED_PROCESS).unwrap()
        };

        // 1. Default mode (kill_on_close = true): BOTH BREAKAWAY_OK and KILL_ON_JOB_CLOSE must be set
        let mut job_kill = BrowserJob::new();
        let mut mock_vault_1 = spawn_blocker();
        assert!(job_kill.attach_vault(&mock_vault_1, true));
        let flags_1 = job_kill
            .vault_limit_flags()
            .expect("QueryInformationJobObject must succeed on vault_handle");
        assert_ne!(
            flags_1 & win_job::JOB_OBJECT_LIMIT_BREAKAWAY_OK,
            0,
            "vault_handle must set JOB_OBJECT_LIMIT_BREAKAWAY_OK so updater can detach"
        );
        assert_ne!(
            flags_1 & win_job::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            0,
            "vault_handle must preserve JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE when kill_on_close=true"
        );
        let _ = mock_vault_1.kill();
        let _ = mock_vault_1.wait();

        // 2. --keep-server mode (kill_on_close = false): BREAKAWAY_OK still set, KILL_ON_JOB_CLOSE absent
        let mut job_keep = BrowserJob::new();
        let mut mock_vault_2 = spawn_blocker();
        assert!(job_keep.attach_vault(&mock_vault_2, false));
        let flags_2 = job_keep
            .vault_limit_flags()
            .expect("QueryInformationJobObject must succeed on vault_handle");
        assert_ne!(
            flags_2 & win_job::JOB_OBJECT_LIMIT_BREAKAWAY_OK,
            0,
            "vault_handle must still permit breakaway when kill_on_close=false"
        );
        assert_eq!(
            flags_2 & win_job::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            0,
            "vault_handle must not set KILL_ON_JOB_CLOSE when kill_on_close=false"
        );
        let _ = mock_vault_2.kill();
        let _ = mock_vault_2.wait();
    }
}
