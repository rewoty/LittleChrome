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

/// Лёгкий Win32 Job Object БЕЗ жёстких ограничений — только для точного отслеживания
/// жизненного цикла дерева процессов Firefox (позволяет закрывать DevToolsServer в продакшн-режиме).
struct BrowserJob {
    #[cfg(target_os = "windows")]
    handle: *mut std::ffi::c_void,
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
mod win_job {
    use super::JobObjectBasicAccountingInformation;
    use std::ffi::c_void;

    pub const JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION: u32 = 1;

    #[link(name = "kernel32")]
    extern "system" {
        pub fn CreateJobObjectW(security_attrs: *mut c_void, name: *const u16) -> *mut c_void;
        pub fn AssignProcessToJobObject(h_job: *mut c_void, h_process: *mut c_void) -> i32;
        pub fn QueryInformationJobObject(
            h_job: *mut c_void,
            info_class: u32,
            info: *mut JobObjectBasicAccountingInformation,
            info_len: u32,
            ret_len: *mut u32,
        ) -> i32;
        pub fn CloseHandle(handle: *mut c_void) -> i32;
    }
}

impl BrowserJob {
    fn new() -> Self {
        #[cfg(target_os = "windows")]
        {
            let handle = unsafe { win_job::CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
            Self {
                handle,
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

    fn is_attached(&self) -> bool {
        self.attached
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
                    &mut info,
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
        if !self.handle.is_null() {
            unsafe {
                win_job::CloseHandle(self.handle);
            }
            self.handle = std::ptr::null_mut();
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
    no_server: bool,
    keep_server: bool,
    open_vault: bool,
    urls: Vec<String>,
}

fn parse_cli() -> CliOptions {
    let mut opts = CliOptions {
        firefox_path: None,
        profile_dir: None,
        server_bind: std::env::var("VAULT_BIND").unwrap_or_else(|_| "127.0.0.1:8765".to_string()),
        rdp_port: None,
        no_server: false,
        keep_server: false,
        open_vault: false,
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
            "--no-server" => opts.no_server = true,
            "--keep-server" => opts.keep_server = true,
            "--open-vault" => opts.open_vault = true,
            "--help" | "-h" => {
                win_brand::show_error_dialog(
                    "LittleChrome — Справка",
                    "Использование: littlechrome.exe [опции] [URL...]\n\n\
                     --firefox <путь>   Явный путь к firefox.exe\n\
                     --server <host:p>  Адрес vault-server (по умолчанию 127.0.0.1:8765)\n\
                     --open-vault       Сразу открыть веб-менеджер паролей\n\
                     --no-server        Не запускать локальный vault-server\n\
                     --keep-server      Не останавливать vault-server после выхода",
                );
                std::process::exit(0);
            }
            other => {
                opts.urls.push(other.to_string());
            }
        }
    }
    opts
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
    bind: &str,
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

    let db_path = project_root.join("data/vault.db");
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

    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let child = cmd
        .spawn()
        .map_err(|e| format!("Не удалось запустить vault-server: {e}"))?;

    Ok(Some(child))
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

    let logger = Logger::open(&project_root.join("data/littlechrome.log"));

    let firefox_bin = match firefox::find_firefox_binary(opts.firefox_path.as_deref()) {
        Some(p) => p,
        None => fatal_exit(
            Some(&logger),
            "Движок Gecko (Firefox) не найден в системе.\n\n\
             Установите Firefox Developer Edition:\n\
             winget install --id Mozilla.Firefox.DeveloperEdition.ru -e",
        ),
    };

    // 1. Параллельный старт: запускаем vault-server ДО sync_profile(), чтобы SQLite и HTTP
    //    инициализировались одновременно с синхронизацией файлов профиля!
    let mut vault_child: Option<Child> = None;
    if !opts.no_server {
        match spawn_vault_server(&project_root, &opts.server_bind, &logger) {
            Ok(child) => vault_child = child,
            Err(e) => logger.log(&format!("[предупреждение] {e}")),
        }
    }

    // 2. Синхронизация изолированного профиля, Chrome-темы, иконки окна и brand.ftl
    let template_dir = project_root.join("firefox-profile");
    let profile_dir = opts
        .profile_dir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| project_root.join("data/profile"));
    let ico_path = project_root.join("assets/littlechrome.ico");
    let first_run = match firefox::sync_profile(&template_dir, &profile_dir, Some(&ico_path)) {
        Ok(fr) => fr,
        Err(e) => {
            if let Some(mut vc) = vault_child {
                let _ = vc.kill();
            }
            fatal_exit(Some(&logger), &e);
        }
    };

    // 2.5 Подготовка локального брендированного рантайма `LittleChrome.exe`
    //     (Диспетчер задач -> LittleChrome, иконка панели задач -> минимализм с 0 мс!)
    let launch_bin = {
        let rt_root = std::env::var("LOCALAPPDATA")
            .map(|la| PathBuf::from(la).join("LittleChrome").join("runtime"))
            .unwrap_or_else(|_| project_root.join("data/runtime"));
        match firefox::prepare_branded_runtime(&firefox_bin, &ico_path, &rt_root) {
            Ok(branded) => branded,
            Err(e) => {
                logger.log(&format!(
                    "[предупреждение] Брендированный рантайм пропущен ({e}), запуск стандартного Gecko"
                ));
                firefox_bin.clone()
            }
        }
    };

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
        .arg("--start-debugger-server")
        .arg(rdp_port.to_string())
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

    let mut ff_child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            if let Some(mut vc) = vault_child {
                let _ = vc.kill();
            }
            fatal_exit(Some(&logger), &format!("Не удалось запустить браузер: {e}"));
        }
    };

    // Привязываем дерево процессов Firefox к Win32 Job Object (без жёстких лимитов — только lifecycle)
    let mut browser_job = BrowserJob::new();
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
    let ext_logger = logger.clone();

    let ext_thread = std::thread::spawn(move || {
        match rdp::setup_browser_via_rdp(
            rdp_port,
            &extension_dir,
            bootstrap_js.as_deref(),
            Duration::from_secs(20),
        ) {
            Ok(res) => {
                ext_logger.log(&format!(
                    "[littlechrome] Встроенный модуль подключён ({})",
                    res.addon_id
                ));
                match res.runtime_status {
                    Ok(status) => ext_logger.log(&format!(
                        "[littlechrome] Runtime-модуль (ребрендинг + ОЗУ + Memory Saver) активен ({status})"
                    )),
                    Err(e) => ext_logger.log(&format!("[предупреждение] Runtime-модуль: {e}")),
                }
            }
            Err(e) => {
                ext_logger.log(&format!(
                    "[предупреждение] Ошибка RDP-подключения: {e}"
                ));
            }
        }
    });

    // 5. Фоновое переименование заголовка, иконка «Минимализм» и AppUserModelID/RelaunchCommand
    //    (Condvar обеспечивает мгновенное пробуждение < 0.1мс при выходе вместо 5с блокировки sleep!)
    let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));
    let brand_stop = Arc::clone(&stop_signal);
    let brand_ico_path = ico_path.clone();
    let exe_path = std::env::current_exe().unwrap_or_else(|_| project_root.join("bin/littlechrome.exe"));
    let brand_thread = std::thread::spawn(move || {
        win_brand::init_com_for_thread();
        let icons = win_brand::WindowIconHandles::load(&brand_ico_path);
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
        let mut fast_polls: u32 = 0;
        loop {
            {
                let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                if *guard {
                    break;
                }
            }
            win_brand::rebrand_browser_windows(icons.as_ref(), identity.as_ref(), &mut seen);
            let all_branded = !seen.is_empty() && seen.values().all(|&c| c >= 3);
            if all_branded && !trimmed_self {
                trimmed_self = true;
                win_brand::trim_current_process_ws();
            }
            let sleep_ms = if all_branded {
                5000
            } else if fast_polls < 150 {
                fast_polls += 1;
                20
            } else {
                500
            };
            let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let (guard, _) = cvar
                .wait_timeout_while(guard, Duration::from_millis(sleep_ms), |stopped| !*stopped)
                .unwrap_or_else(|e| e.into_inner());
            if *guard {
                break;
            }
        }
    });

    // Ждём завершения браузера: в продакшн-режиме (где DevToolsServer закрывается после init)
    // отслеживаем активные процессы через Win32 Job Object (50мс опрос ради чистого выхода < 0.7с).
    let _ = ff_child.wait();
    let _ = ext_thread.join();

    if close_rdp_after_init && browser_job.is_attached() {
        while browser_job.active_processes() > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
    } else {
        let rdp_addr = format!("127.0.0.1:{rdp_port}");
        while is_port_open(&rdp_addr) || browser_job.active_processes() > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    {
        let (lock, cvar) = &*stop_signal;
        if let Ok(mut stopped) = lock.lock() {
            *stopped = true;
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
}
