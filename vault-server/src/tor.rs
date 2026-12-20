//! Ленивый менеджер встроенного Tor SOCKS5 прокси с автоматическим переключением мостов
//! (`obfs4` <-> `snowflake`, строго через мосты — прямое подключение исключено),
//! кэшированием консенсуса и Win32 Job Object для гарантированного завершения
//! `tor.exe` и `lyrebird.exe` без зависших процессов.
//!
//! Нулевой расход ОЗУ и ЦП в обычном режиме: `tor.exe` запускается ТОЛЬКО по запросу
//! (при использовании поиска Tor) и автоматически останавливается после закрытия Tor-вкладок.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const DEFAULT_TOR_PORTS: [u16; 2] = [9150, 9050];
const TOR_IDLE_TIMEOUT_SECS: u64 = 15 * 60;
const BRIDGE_STALL_SECS: u64 = 25;
const ERR_MISSING_LYREBIRD: &str = "Не найден транспорт мостов lyrebird.exe — Tor в LittleChrome работает только через мосты; переустановите полную сборку LittleChrome";

/// Встроенные резервные мосты `obfs4` (из официального Tor Expert Bundle `pt_config.json`).
const DEFAULT_OBFS4_BRIDGES: &[&str] = &[
    "obfs4 37.218.245.14:38224 D9A82D2F9C2F65A18407B1D2B764F130847F8B5D cert=bjRaMrr1BRiAW8IE9U5z27fQaYgOhX1UCmOpg2pFpoMvo6ZgQMzLsaTzzQNTlm7hNcb+Sg iat-mode=0",
    "obfs4 209.148.46.65:443 74FAD13168806246602538555B5521A0383A1875 cert=ssH+9rP8dG2NLDN2XuFw63hIO/9MNNinLmxQDpVa+7kTOa9/m+tGWT1SmSYpQ9uTBGa6Hw iat-mode=0",
    "obfs4 146.57.248.225:22 10A6CD36A537FCE513A322361547444B393989F0 cert=K1gDtDAIcUfeLqbstggjIw2rtgIKqdIhUlHp82XRqNSq/mtAjp1BIC9vHKJ2FAEpGssTPw iat-mode=0",
    "obfs4 45.145.95.6:27015 C5B7CD6946FF10C5B3E89691A7D3F2C122D2117C cert=TD7PbUO0/0k6xYHMPW3vJxICfkMZNdkRrb63Zhl5j9dW3iRGiCx0A7mPhe5T2EDzQ35+Zw iat-mode=0",
    "obfs4 51.222.13.177:80 5EDAC3B810E12B01F6FD8050D2FD3E277B289A08 cert=2uplIpLQ0q9+0qMFrK5pkaYRDOe460LL9WHBvatgkuRr/SL31wBOEupaMMJ6koRE6Ld0ew iat-mode=0",
    "obfs4 212.83.43.95:443 BFE712113A72899AD685764B211FACD30FF52C31 cert=ayq0XzCwhpdysn5o0EyDUbmSOx3X/oTEbzDMvczHOdBJKlvIdHHLJGkZARtT4dcBFArPPg iat-mode=1",
    "obfs4 212.83.43.74:443 39562501228A4D5E27FCA4C0C81A01EE23AE3EE4 cert=PBwr+S8JTVZo6MPdHnkTwXJPILWADLqfMGoVvhZClMq/Urndyd42BwX9YFJHZnBB3H0XCw iat-mode=1",
];

/// Встроенные резервные мосты `snowflake` (из официального Tor Expert Bundle `pt_config.json`).
const DEFAULT_SNOWFLAKE_BRIDGES: &[&str] = &[
    "snowflake 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72 fingerprint=2B280B23E1107BB62ABFC40DDCC8824814F80A72 url=https://1098762253.rsc.cdn77.org/ fronts=app.datapacket.com,www.datapacket.com ice=stun:stun.epygi.com:3478,stun:stun.uls.co.za:3478,stun:stun.voipgate.com:3478,stun:stun.mixvoip.com:3478,stun:stun.telnyx.com:3478,stun:stun.hot-chilli.net:3478,stun:stun.fitauto.ru:3478,stun:stun.m-online.net:3478 utls-imitate=hellorandomizedalpn",
    "snowflake 192.0.2.4:80 8838024498816A039FCBBAB14E6F40A0843051FA fingerprint=8838024498816A039FCBBAB14E6F40A0843051FA url=https://1098762253.rsc.cdn77.org/ fronts=app.datapacket.com,www.datapacket.com ice=stun:stun.epygi.com:3478,stun:stun.uls.co.za:3478,stun:stun.voipgate.com:3478,stun:stun.mixvoip.com:3478,stun:stun.telnyx.com:3478,stun:stun.hot-chilli.net:3478,stun:stun.fitauto.ru:3478,stun:stun.m-online.net:3478 utls-imitate=hellorandomizedalpn",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TorTransport {
    Obfs4,
    Snowflake,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BridgeAttempt {
    Custom,
    Bundled(TorTransport),
}

/// Разбирает пользовательские строки мостов Tor:
/// - обрезает пробелы, снимает опциональный префикс `Bridge ` / `bridge `;
/// - пропускает пустые строки и комментарии `#`;
/// - принимает ТОЛЬКО валидные строки `obfs4 ...` и `snowflake ...` (отклоняя `direct`, мусор и неполные строки).
pub fn parse_custom_bridge_lines(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw_line in raw.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Снимаем опциональный префикс "Bridge " (регистронезависимо)
        if line.len() >= 7 && line[..6].eq_ignore_ascii_case("bridge") {
            let after = &line[6..];
            if after.starts_with(char::is_whitespace) {
                line = after.trim();
            }
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(kind_raw) = parts.next() else {
            continue;
        };
        let kind = kind_raw.to_ascii_lowercase();
        if kind != "obfs4" && kind != "snowflake" {
            continue;
        }
        let Some(endpoint) = parts.next() else {
            continue;
        };
        // Эндпоинт обязан содержать хост:порт (например 1.2.3.4:443 или [::1]:443)
        let valid_endpoint = endpoint
            .rsplit_once(':')
            .map_or(false, |(h, p)| !h.is_empty() && p.parse::<u16>().is_ok());
        if !valid_endpoint {
            continue;
        }
        // Должен присутствовать как минимум fingerprint / параметры моста
        let rest_tokens: Vec<&str> = parts.collect();
        if rest_tokens.is_empty() {
            continue;
        }
        let normalized = format!("{kind} {endpoint} {}", rest_tokens.join(" "));
        if !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    out
}

impl TorTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            TorTransport::Obfs4 => "obfs4",
            TorTransport::Snowflake => "snowflake",
        }
    }

    pub fn from_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "obfs4" => Some(TorTransport::Obfs4),
            "snowflake" => Some(TorTransport::Snowflake),
            _ => None,
        }
    }

    pub fn other(self) -> Self {
        match self {
            TorTransport::Obfs4 => TorTransport::Snowflake,
            TorTransport::Snowflake => TorTransport::Obfs4,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PtConfigFile {
    #[serde(default)]
    bridges: PtBridges,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PtBridges {
    #[serde(default)]
    obfs4: Vec<String>,
    #[serde(default)]
    snowflake: Vec<String>,
}

#[derive(Debug, Clone)]
struct LoadedPtBundle {
    lyrebird_path: Option<PathBuf>,
    obfs4_bridges: Vec<String>,
    snowflake_bridges: Vec<String>,
}

fn parse_pt_config_json(raw: &str) -> (Vec<String>, Vec<String>) {
    let parsed: PtConfigFile = serde_json::from_str(raw).unwrap_or_default();
    let obfs4: Vec<String> = parsed
        .bridges
        .obfs4
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let snowflake: Vec<String> = parsed
        .bridges
        .snowflake
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    (obfs4, snowflake)
}

fn load_pt_bundle(tor_bin: &Path) -> LoadedPtBundle {
    let mut lyrebird_path = None;
    let mut obfs4 = Vec::new();
    let mut snowflake = Vec::new();

    if let Some(tor_dir) = tor_bin.parent() {
        let pt_dir = tor_dir.join("pluggable_transports");
        for cand in [
            pt_dir.join("lyrebird.exe"),
            tor_dir.join("lyrebird.exe"),
            pt_dir.join("lyrebird"),
            tor_dir.join("lyrebird"),
        ] {
            if cand.is_file() {
                lyrebird_path = Some(cand);
                break;
            }
        }
        for cfg_path in [pt_dir.join("pt_config.json"), tor_dir.join("pt_config.json")] {
            if let Ok(raw) = std::fs::read_to_string(&cfg_path) {
                let (o, s) = parse_pt_config_json(&raw);
                if !o.is_empty() {
                    obfs4 = o;
                }
                if !s.is_empty() {
                    snowflake = s;
                }
                if !obfs4.is_empty() && !snowflake.is_empty() {
                    break;
                }
            }
        }
    }

    if obfs4.is_empty() {
        obfs4 = DEFAULT_OBFS4_BRIDGES.iter().map(|s| (*s).to_string()).collect();
    }
    if snowflake.is_empty() {
        snowflake = DEFAULT_SNOWFLAKE_BRIDGES
            .iter()
            .map(|s| (*s).to_string())
            .collect();
    }

    LoadedPtBundle {
        lyrebird_path,
        obfs4_bridges: obfs4,
        snowflake_bridges: snowflake,
    }
}

/// Win32 Job Object с флагом `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`:
/// гарантирует мгновенное завершение `tor.exe` И всех его дочерних процессов (`lyrebird.exe`)
/// при остановке, смене транспорта или выходе `vault-server.exe`.
#[cfg(target_os = "windows")]
mod win_tor_job {
    use std::ffi::c_void;
    use std::process::Child;
    use std::os::windows::io::AsRawHandle;

    pub const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
    pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

    #[repr(C)]
    #[derive(Default)]
    pub struct JobObjectBasicLimitInformation {
        pub per_process_user_time_limit: i64,
        pub per_job_user_time_limit: i64,
        pub limit_flags: u32,
        pub minimum_working_set_size: usize,
        pub maximum_working_set_size: usize,
        pub active_process_limit: u32,
        pub affinity: usize,
        pub priority_class: u32,
        pub scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct IoCounters {
        pub read_operation_count: u64,
        pub write_operation_count: u64,
        pub other_operation_count: u64,
        pub read_transfer_count: u64,
        pub write_transfer_count: u64,
        pub other_transfer_count: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct JobObjectExtendedLimitInformation {
        pub basic_limit_information: JobObjectBasicLimitInformation,
        pub io_info: IoCounters,
        pub process_memory_limit: usize,
        pub job_memory_limit: usize,
        pub peak_process_memory_used: usize,
        pub peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(security_attrs: *mut c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            h_job: *mut c_void,
            info_class: u32,
            info: *const c_void,
            info_len: u32,
        ) -> i32;
        fn AssignProcessToJobObject(h_job: *mut c_void, h_process: *mut c_void) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    pub struct TorJob {
        handle: *mut c_void,
    }

    unsafe impl Send for TorJob {}

    impl TorJob {
        pub fn new() -> Option<Self> {
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
                if handle.is_null() {
                    return None;
                }
                let mut info = JobObjectExtendedLimitInformation::default();
                info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    handle,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&info as *const JobObjectExtendedLimitInformation) as *const c_void,
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                );
                if ok == 0 {
                    CloseHandle(handle);
                    return None;
                }
                Some(Self { handle })
            }
        }

        pub fn attach_child(&self, child: &Child) -> bool {
            if self.handle.is_null() {
                return false;
            }
            let h_proc = child.as_raw_handle() as *mut c_void;
            unsafe { AssignProcessToJobObject(self.handle, h_proc) != 0 }
        }
    }

    impl Drop for TorJob {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe {
                    CloseHandle(self.handle);
                }
                self.handle = std::ptr::null_mut();
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TorStatus {
    pub ok: bool,
    pub available: bool,
    pub running: bool,
    pub ready: bool,
    pub port: u16,
    pub bootstrap_pct: u8,
    pub external: bool,
    pub transport: String,
    pub custom_bridges_count: usize,
    pub using_custom_bridges: bool,
    pub binary_path: Option<String>,
    pub message: String,
}

struct TorInner {
    generation: u64,
    child: Option<Child>,
    #[cfg(target_os = "windows")]
    job: Option<win_tor_job::TorJob>,
    port: u16,
    bootstrap_pct: u8,
    transport: TorTransport,
    using_custom_bridges: bool,
    attempted_custom: bool,
    tls_errors: u32,
    attempted_transports: Vec<TorTransport>,
    last_error: Option<String>,
    started_at: Option<Instant>,
    last_activity_at: Option<Instant>,
}

impl TorInner {
    fn kill_current_process(&mut self) {
        if let Some(mut ch) = self.child.take() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
        #[cfg(target_os = "windows")]
        {
            // Закрытие Job Object немедленно завершает также дочерний lyrebird.exe
            self.job = None;
        }
        self.bootstrap_pct = 0;
        self.tls_errors = 0;
        self.using_custom_bridges = false;
        self.started_at = None;
    }
}

#[derive(Clone)]
pub struct TorManager {
    data_dir: PathBuf,
    inner: Arc<Mutex<TorInner>>,
}

impl TorManager {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            inner: Arc::new(Mutex::new(TorInner {
                generation: 0,
                child: None,
                #[cfg(target_os = "windows")]
                job: None,
                port: 9150,
                bootstrap_pct: 0,
                transport: TorTransport::Obfs4,
                using_custom_bridges: false,
                attempted_custom: false,
                tls_errors: 0,
                attempted_transports: Vec::new(),
                last_error: None,
                started_at: None,
                last_activity_at: None,
            })),
        }
    }

    fn tor_data_dir(&self) -> PathBuf {
        self.data_dir.join("tor-data")
    }

    fn transport_pref_path(&self) -> PathBuf {
        self.tor_data_dir().join("transport.txt")
    }

    fn custom_bridges_path(&self) -> PathBuf {
        self.tor_data_dir().join("custom_bridges.txt")
    }

    /// Возвращает сохранённый текст пользовательских мостов (`tor-data/custom_bridges.txt`)
    /// и список валидных строк `obfs4`/`snowflake`.
    pub fn get_custom_bridges(&self) -> (String, Vec<String>) {
        let raw = std::fs::read_to_string(self.custom_bridges_path()).unwrap_or_default();
        let parsed = parse_custom_bridge_lines(&raw);
        (raw, parsed)
    }

    /// Сохраняет пользовательские мосты `obfs4`/`snowflake` в `tor-data/custom_bridges.txt`.
    /// Если передан пустой текст — сбрасывает пользовательские мосты (возврат к авто-мостам).
    /// Если Tor сейчас запущен — автоматически перезапускает его с новыми мостами.
    pub fn set_custom_bridges(&self, raw: &str) -> Result<usize, String> {
        let trimmed = raw.trim();
        let parsed = parse_custom_bridge_lines(trimmed);
        if !trimmed.is_empty() && parsed.is_empty() {
            return Err(
                "Не найдено валидных строк мостов obfs4 или snowflake. Получите мосты в Telegram-боте @GetBridgesBot."
                    .to_string(),
            );
        }

        let dir = self.tor_data_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Не удалось создать папку tor-data: {e}"))?;
        let path = self.custom_bridges_path();
        if parsed.is_empty() {
            let _ = std::fs::remove_file(&path);
        } else {
            let content = format!("{}\n", parsed.join("\n"));
            std::fs::write(&path, content)
                .map_err(|e| format!("Не удалось сохранить custom_bridges.txt: {e}"))?;
        }

        let was_running = {
            let mut guard = self.inner.lock().unwrap();
            match guard.child {
                Some(ref mut ch) => matches!(ch.try_wait(), Ok(None)),
                None => false,
            }
        };
        if was_running {
            self.shutdown();
            let _ = self.ensure_started();
        }
        Ok(parsed.len())
    }

    fn read_preferred_transport(&self) -> TorTransport {
        let path = self.transport_pref_path();
        match std::fs::read_to_string(&path) {
            Ok(raw) => match TorTransport::from_str(&raw) {
                Some(t) => t,
                None => {
                    self.save_preferred_transport(TorTransport::Obfs4);
                    TorTransport::Obfs4
                }
            },
            Err(_) => TorTransport::Obfs4,
        }
    }

    fn save_preferred_transport(&self, transport: TorTransport) {
        let dir = self.tor_data_dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(self.transport_pref_path(), format!("{}\n", transport.as_str()));
    }

    pub fn find_tor_binary(&self) -> Option<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(env_bin) = std::env::var("LITTLECHROME_TOR_BIN") {
            let trimmed = env_bin.trim();
            if !trimmed.is_empty() {
                candidates.push(PathBuf::from(trimmed));
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                candidates.push(exe_dir.join("tor").join("tor.exe"));
                candidates.push(exe_dir.join("tor.exe"));
                if let Some(root) = exe_dir.parent() {
                    candidates.push(root.join("runtime").join("tor").join("tor.exe"));
                    candidates.push(root.join("runtime").join("tor").join("tor").join("tor.exe"));
                    candidates.push(root.join("bin").join("tor").join("tor.exe"));
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("runtime").join("tor").join("tor.exe"));
            candidates.push(cwd.join("runtime").join("tor").join("tor").join("tor.exe"));
            candidates.push(cwd.join("bin").join("tor").join("tor.exe"));
        }
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(&local_app).join("LittleChrome");
            candidates.push(base.join("tor").join("tor.exe"));
            candidates.push(base.join("runtime").join("tor").join("tor.exe"));
            candidates.push(
                PathBuf::from(&local_app)
                    .join("Programs")
                    .join("LittleChrome")
                    .join("runtime")
                    .join("tor")
                    .join("tor.exe"),
            );
        }
        if let Ok(user_profile) = std::env::var("USERPROFILE") {
            let up = PathBuf::from(user_profile);
            candidates.push(
                up.join("Desktop")
                    .join("Tor Browser")
                    .join("Browser")
                    .join("TorBrowser")
                    .join("Tor")
                    .join("tor.exe"),
            );
        }

        candidates.into_iter().find(|p| p.is_file())
    }

    fn probe_socks_port(port: u16) -> bool {
        let addr: SocketAddr = ([127, 0, 0, 1], port).into();
        TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok()
    }

    fn pick_free_socks_port() -> u16 {
        if !Self::probe_socks_port(9150) {
            9150
        } else if !Self::probe_socks_port(9050) {
            9050
        } else {
            9155
        }
    }

    fn detect_external_tor_port(&self, managed_running: bool, managed_port: u16) -> Option<u16> {
        for &port in &DEFAULT_TOR_PORTS {
            if managed_running && port == managed_port {
                continue;
            }
            if Self::probe_socks_port(port) {
                return Some(port);
            }
        }
        None
    }

    pub fn status(&self) -> TorStatus {
        let bin = self.find_tor_binary();
        let (_, custom_bridges) = self.get_custom_bridges();
        let custom_bridges_count = custom_bridges.len();
        let mut guard = self.inner.lock().unwrap();

        let mut managed_running = false;
        let idle_expired = guard
            .last_activity_at
            .map_or(false, |t| t.elapsed() >= Duration::from_secs(TOR_IDLE_TIMEOUT_SECS));
        if let Some(ref mut ch) = guard.child {
            if idle_expired {
                guard.kill_current_process();
                guard.last_activity_at = None;
            } else {
                match ch.try_wait() {
                    Ok(None) => managed_running = true,
                    Ok(Some(_)) | Err(_) => {
                        guard.kill_current_process();
                        guard.last_activity_at = None;
                    }
                }
            }
        }

        if managed_running {
            let port = guard.port;
            let pct = guard.bootstrap_pct;
            let transport = guard.transport;
            let using_custom = guard.using_custom_bridges;
            let ready = pct >= 100 && Self::probe_socks_port(port);
            let transport_label = if using_custom {
                "custom".to_string()
            } else {
                transport.as_str().to_string()
            };
            let msg = if ready {
                if using_custom {
                    format!("Tor подключён через свои мосты (127.0.0.1:{port})")
                } else {
                    format!(
                        "Tor подключён через мост {} (127.0.0.1:{port})",
                        transport.as_str()
                    )
                }
            } else if using_custom {
                format!("Подключение к сети Tor через свои мосты: {pct}%…")
            } else {
                format!(
                    "Подключение к сети Tor через мост {}: {pct}%…",
                    transport.as_str()
                )
            };
            return TorStatus {
                ok: true,
                available: true,
                running: true,
                ready,
                port,
                bootstrap_pct: if ready { 100 } else { pct },
                external: false,
                transport: transport_label,
                custom_bridges_count,
                using_custom_bridges: using_custom,
                binary_path: bin.map(|p| p.display().to_string()),
                message: msg,
            };
        }

        if let Some(ext_port) = self.detect_external_tor_port(false, 0) {
            return TorStatus {
                ok: true,
                available: true,
                running: true,
                ready: true,
                port: ext_port,
                bootstrap_pct: 100,
                external: true,
                transport: "external".to_string(),
                custom_bridges_count,
                using_custom_bridges: false,
                binary_path: bin.map(|p| p.display().to_string()),
                message: format!("Используется активный Tor SOCKS5 (127.0.0.1:{ext_port})"),
            };
        }

        let err_msg = guard.last_error.clone();
        let pref = self.read_preferred_transport();
        let has_pt = bin
            .as_ref()
            .map_or(false, |b| load_pt_bundle(b).lyrebird_path.is_some());
        let tor_available = bin.is_some() && has_pt;
        TorStatus {
            ok: tor_available,
            available: tor_available,
            running: false,
            ready: false,
            port: 9150,
            bootstrap_pct: 0,
            external: false,
            transport: pref.as_str().to_string(),
            custom_bridges_count,
            using_custom_bridges: false,
            binary_path: bin.as_ref().map(|p| p.display().to_string()),
            message: err_msg.unwrap_or_else(|| {
                if tor_available {
                    "Встроенный Tor готов к запуску по требованию через мосты (0 МБ ОЗУ в простое)"
                        .to_string()
                } else if bin.is_some() {
                    ERR_MISSING_LYREBIRD.to_string()
                } else {
                    "Встроенный tor.exe не найден — переустановите полную сборку LittleChrome"
                        .to_string()
                }
            }),
        }
    }

    pub fn ensure_started(&self) -> TorStatus {
        if let Ok(mut g) = self.inner.lock() {
            g.last_activity_at = Some(Instant::now());
        }
        let cur = self.status();
        if cur.running || cur.ready {
            return cur;
        }

        let Some(tor_bin) = self.find_tor_binary() else {
            return cur;
        };

        let pt = load_pt_bundle(&tor_bin);
        let initial_transport = self.read_preferred_transport();
        let (_, custom_bridges) = self.get_custom_bridges();
        let has_any_bridges = !custom_bridges.is_empty()
            || !pt.obfs4_bridges.is_empty()
            || !pt.snowflake_bridges.is_empty();

        let mut guard = self.inner.lock().unwrap();
        if let Some(ref mut ch) = guard.child {
            if matches!(ch.try_wait(), Ok(None)) {
                drop(guard);
                return self.status();
            }
            guard.kill_current_process();
        }
        guard.attempted_transports.clear();
        guard.attempted_custom = false;
        guard.using_custom_bridges = false;
        if pt.lyrebird_path.is_none() || !has_any_bridges {
            guard.last_error = Some(ERR_MISSING_LYREBIRD.to_string());
            drop(guard);
            return self.status();
        }
        guard.last_error = None;
        drop(guard);

        let first_attempt = if !custom_bridges.is_empty() {
            BridgeAttempt::Custom
        } else {
            BridgeAttempt::Bundled(initial_transport)
        };
        self.spawn_with_attempt(&tor_bin, &pt, &custom_bridges, first_attempt, None);
        self.status()
    }

    #[cfg(test)]
    fn spawn_with_transport(
        &self,
        tor_bin: &Path,
        pt: &LoadedPtBundle,
        transport: TorTransport,
        expected_gen: Option<u64>,
    ) -> bool {
        self.spawn_with_attempt(tor_bin, pt, &[], BridgeAttempt::Bundled(transport), expected_gen)
    }

    fn next_fallback_attempt(&self, g: &TorInner) -> Option<BridgeAttempt> {
        if g.using_custom_bridges {
            let pref = self.read_preferred_transport();
            if !g.attempted_transports.contains(&pref) {
                Some(BridgeAttempt::Bundled(pref))
            } else if !g.attempted_transports.contains(&pref.other()) {
                Some(BridgeAttempt::Bundled(pref.other()))
            } else {
                None
            }
        } else {
            let alt = g.transport.other();
            if !g.attempted_transports.contains(&alt) {
                Some(BridgeAttempt::Bundled(alt))
            } else {
                None
            }
        }
    }

    fn spawn_with_attempt(
        &self,
        tor_bin: &Path,
        pt: &LoadedPtBundle,
        custom_bridges: &[String],
        attempt: BridgeAttempt,
        expected_gen: Option<u64>,
    ) -> bool {
        let mut guard = self.inner.lock().unwrap();
        if let Some(exp) = expected_gen {
            if guard.generation != exp || guard.bootstrap_pct >= 100 {
                return false;
            }
        }
        match attempt {
            BridgeAttempt::Custom => {
                if guard.attempted_custom {
                    return false;
                }
            }
            BridgeAttempt::Bundled(t) => {
                if guard.attempted_transports.contains(&t) {
                    return false;
                }
            }
        }
        let bridges: &[String] = match attempt {
            BridgeAttempt::Custom => custom_bridges,
            BridgeAttempt::Bundled(TorTransport::Obfs4) => &pt.obfs4_bridges,
            BridgeAttempt::Bundled(TorTransport::Snowflake) => &pt.snowflake_bridges,
        };
        let Some(ref lyrebird) = pt.lyrebird_path else {
            guard.last_error = Some(ERR_MISSING_LYREBIRD.to_string());
            return false;
        };
        if bridges.is_empty() {
            guard.last_error = Some(ERR_MISSING_LYREBIRD.to_string());
            return false;
        }

        // Останавливаем предыдущий процесс tor.exe + lyrebird.exe перед сменой транспорта
        let had_prev = guard.child.is_some();
        guard.kill_current_process();
        if had_prev {
            drop(guard);
            std::thread::sleep(Duration::from_millis(160));
            guard = self.inner.lock().unwrap();
            if let Some(exp) = expected_gen {
                if guard.generation != exp || guard.bootstrap_pct >= 100 {
                    return false;
                }
            }
        }

        let port = Self::pick_free_socks_port();
        let tor_data = self.tor_data_dir();
        let _ = std::fs::create_dir_all(&tor_data);

        let mut cmd = Command::new(tor_bin);
        // НЕ передаём --AvoidDiskWrites 1, чтобы кэшировался microdesc-консенсус в tor-data/
        cmd.arg("--SocksPort")
            .arg(format!("127.0.0.1:{port}"))
            .arg("--DataDirectory")
            .arg(&tor_data)
            .arg("--ClientOnly")
            .arg("1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(parent) = tor_bin.parent() {
            cmd.current_dir(parent);
            let geoip = parent.join("geoip");
            let geoip6 = parent.join("geoip6");
            if geoip.is_file() {
                cmd.arg("--GeoIPFile").arg(geoip);
            }
            if geoip6.is_file() {
                cmd.arg("--GeoIPv6File").arg(geoip6);
            }
        }

        // Tor в LittleChrome ВСЕГДА запускается строго через мосты (свои или встроенные obfs4/snowflake)
        // Используем относительный путь от tor_dir (без пробелов и кириллицы) для ClientTransportPlugin
        let exec_arg = tor_bin
            .parent()
            .and_then(|dir| lyrebird.strip_prefix(dir).ok())
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| lyrebird.to_string_lossy().replace('\\', "/"));

        cmd.arg("--UseBridges")
            .arg("1")
            .arg("--ClientTransportPlugin")
            .arg(format!(
                "obfs4,snowflake,meek_lite,webtunnel exec {exec_arg}"
            ));

        for line in bridges {
            cmd.arg("--Bridge").arg(line);
        }

        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);

        match cmd.spawn() {
            Ok(mut child) => {
                #[cfg(target_os = "windows")]
                let job = {
                    let j = win_tor_job::TorJob::new();
                    if let Some(ref tj) = j {
                        let _ = tj.attach_child(&child);
                    }
                    j
                };

                let stdout = child.stdout.take();
                let stderr = child.stderr.take();
                guard.generation = guard.generation.saturating_add(1);
                let my_gen = guard.generation;
                guard.child = Some(child);
                #[cfg(target_os = "windows")]
                {
                    guard.job = job;
                }
                guard.port = port;
                match attempt {
                    BridgeAttempt::Custom => {
                        guard.using_custom_bridges = true;
                        guard.attempted_custom = true;
                    }
                    BridgeAttempt::Bundled(t) => {
                        guard.using_custom_bridges = false;
                        guard.transport = t;
                        guard.attempted_transports.push(t);
                    }
                }
                guard.bootstrap_pct = 5;
                guard.tls_errors = 0;
                guard.last_error = None;
                guard.started_at = Some(Instant::now());
                guard.last_activity_at = Some(Instant::now());
                drop(guard);

                // Поток чтения stdout Tor (прогресс Bootstrap + быстрый failover custom -> obfs4 <-> snowflake)
                if let Some(out) = stdout {
                    let mgr = self.clone();
                    let tor_bin_owned = tor_bin.to_path_buf();
                    let pt_owned = pt.clone();
                    let custom_owned = custom_bridges.to_vec();
                    std::thread::spawn(move || {
                        let reader = BufReader::new(out);
                        for line in reader.lines().map_while(Result::ok) {
                            let next_attempt = {
                                let Ok(mut g) = mgr.inner.lock() else {
                                    break;
                                };
                                if g.generation != my_gen {
                                    break;
                                }
                                if let Some(pct) = parse_bootstrap_pct(&line) {
                                    g.bootstrap_pct = pct;
                                    if pct >= 100 {
                                        let save_bundled = if !g.using_custom_bridges {
                                            Some(g.transport)
                                        } else {
                                            None
                                        };
                                        drop(g);
                                        if let Some(worked) = save_bundled {
                                            mgr.save_preferred_transport(worked);
                                        }
                                        continue;
                                    }
                                }
                                if is_tls_or_block_error(&line) {
                                    g.tls_errors = g.tls_errors.saturating_add(1);
                                    if g.tls_errors >= 3 && g.bootstrap_pct < 100 {
                                        mgr.next_fallback_attempt(&g)
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            };
                            if let Some(next) = next_attempt {
                                let _ = mgr.spawn_with_attempt(
                                    &tor_bin_owned,
                                    &pt_owned,
                                    &custom_owned,
                                    next,
                                    Some(my_gen),
                                );
                                break;
                            }
                        }
                    });
                }

                // Поток чтения stderr Tor (чтобы буфер не блокировался и ошибки не терялись)
                if let Some(err_stream) = stderr {
                    let mgr = self.clone();
                    let tor_bin_owned = tor_bin.to_path_buf();
                    let pt_owned = pt.clone();
                    let custom_owned = custom_bridges.to_vec();
                    std::thread::spawn(move || {
                        let reader = BufReader::new(err_stream);
                        for line in reader.lines().map_while(Result::ok) {
                            let next_attempt = {
                                let Ok(mut g) = mgr.inner.lock() else {
                                    break;
                                };
                                if g.generation != my_gen {
                                    break;
                                }
                                if line.contains("[err]") {
                                    g.last_error = Some(line.clone());
                                }
                                if is_tls_or_block_error(&line) {
                                    g.tls_errors = g.tls_errors.saturating_add(1);
                                    if g.tls_errors >= 3 && g.bootstrap_pct < 100 {
                                        mgr.next_fallback_attempt(&g)
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            };
                            if let Some(next) = next_attempt {
                                let _ = mgr.spawn_with_attempt(
                                    &tor_bin_owned,
                                    &pt_owned,
                                    &custom_owned,
                                    next,
                                    Some(my_gen),
                                );
                                break;
                            }
                        }
                    });
                }

                // Сторожевой поток автопереключения мостов (custom -> obfs4 <-> snowflake),
                // завершается мгновенно при достижении 100%, смене generation или остановке Tor.
                {
                    let mgr = self.clone();
                    let tor_bin_owned = tor_bin.to_path_buf();
                    let pt_owned = pt.clone();
                    let custom_owned = custom_bridges.to_vec();
                    std::thread::spawn(move || {
                        loop {
                            std::thread::sleep(Duration::from_millis(500));
                            let next_attempt = {
                                let Ok(g) = mgr.inner.lock() else {
                                    break;
                                };
                                if g.generation != my_gen
                                    || g.child.is_none()
                                    || g.bootstrap_pct >= 100
                                {
                                    break;
                                }
                                let elapsed = g
                                    .started_at
                                    .map_or(Duration::ZERO, |t| t.elapsed());
                                if elapsed >= Duration::from_secs(BRIDGE_STALL_SECS)
                                    && g.bootstrap_pct < 50
                                {
                                    mgr.next_fallback_attempt(&g)
                                } else if elapsed >= Duration::from_secs(45) {
                                    break;
                                } else {
                                    None
                                }
                            };
                            if let Some(next) = next_attempt {
                                let _ = mgr.spawn_with_attempt(
                                    &tor_bin_owned,
                                    &pt_owned,
                                    &custom_owned,
                                    next,
                                    Some(my_gen),
                                );
                                break;
                            }
                        }
                    });
                }

                true
            }
            Err(e) => {
                guard.last_error = Some(format!("Не удалось запустить tor.exe: {e}"));
                false
            }
        }
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.generation = guard.generation.saturating_add(1);
            guard.kill_current_process();
            guard.last_activity_at = None;
        }
    }

    pub fn stop(&self) -> TorStatus {
        self.shutdown();
        self.status()
    }
}

impl Drop for TorManager {
    fn drop(&mut self) {
        // Останавливаем процесс, только если это последний владелец Arc
        if Arc::strong_count(&self.inner) == 1 {
            self.shutdown();
        }
    }
}

fn parse_bootstrap_pct(line: &str) -> Option<u8> {
    let idx = line.find("Bootstrapped ")?;
    let rest = &line[idx + "Bootstrapped ".len()..];
    let pct_end = rest.find('%')?;
    rest[..pct_end].trim().parse::<u8>().ok().map(|v| v.min(100))
}

fn is_tls_or_block_error(line: &str) -> bool {
    line.contains("TLS_ERROR")
        || line.contains("SSL state error")
        || line.contains("unexpected eof while reading")
}

/// Строит HTML-страницу шлюза поиска Tor (`/tor?q=...`):
/// запускает встроенный Tor строго через мосты (автопереключение obfs4 <-> snowflake),
/// показывает прогресс подключения и после достижения 100% перенаправляет на DuckDuckGo через Tor.
pub fn render_tor_gateway_html(query: &str, _engine_pref: &str) -> String {
    let q_escaped = html_escape(query);
    let q_json = serde_json::to_string(query).unwrap_or_else(|_| "\"\"".to_string());

    format!(
        r#"<!DOCTYPE html>
<html lang="ru">
<head>
<meta charset="utf-8">
<title>Tor Поиск — LittleChrome</title>
<style>
  :root {{ color-scheme: dark; }}
  body {{
    margin: 0; min-height: 100vh; display: flex; align-items: center; justify-content: center;
    background: #14111b; color: #ece6f5; font-family: "Segoe UI", system-ui, sans-serif;
  }}
  .card {{
    width: min(560px, 92vw); padding: 28px 30px; border-radius: 18px;
    background: #1e192a; border: 1px solid rgba(173, 126, 232, 0.28);
    box-shadow: 0 18px 46px rgba(0, 0, 0, 0.45);
  }}
  .head {{ display: flex; align-items: center; gap: 14px; margin-bottom: 14px; }}
  .badge {{
    width: 44px; height: 44px; border-radius: 50%; background: #7D4698;
    display: grid; place-items: center; font-size: 22px; flex-shrink: 0;
  }}
  h1 {{ margin: 0; font-size: 20px; font-weight: 600; }}
  .sub {{ margin: 4px 0 0; font-size: 13px; color: #b7a9cc; word-break: break-all; }}
  .bar-bg {{
    height: 8px; border-radius: 999px; background: rgba(255,255,255,0.09);
    overflow: hidden; margin: 18px 0 10px;
  }}
  .bar {{
    height: 100%; width: 8%; border-radius: 999px;
    background: linear-gradient(90deg, #7D4698, #b37ce8);
    transition: width 260ms ease;
  }}
  .status {{ font-size: 13.5px; color: #d9cdf0; min-height: 20px; }}
  .actions {{ display: flex; flex-wrap: wrap; gap: 10px; margin-top: 18px; }}
  a.btn, button.btn {{
    padding: 9px 14px; border-radius: 10px; text-decoration: none; font-size: 13px;
    font-weight: 500; cursor: pointer; border: 1px solid rgba(173, 126, 232, 0.35);
    background: rgba(125, 70, 152, 0.22); color: #f2ebff; font-family: inherit;
  }}
  a.btn.primary, button.btn.primary {{ background: #7D4698; border-color: #9e62bd; }}
  a.btn:hover, button.btn:hover {{ filter: brightness(1.12); }}
  details.bridges-box {{
    margin-top: 18px; border-radius: 12px; padding: 12px 14px;
    background: rgba(255,255,255,0.035); border: 1px solid rgba(173, 126, 232, 0.22);
  }}
  details.bridges-box summary {{
    cursor: pointer; font-size: 13.5px; font-weight: 600; color: #e2d5f7;
    list-style: none; display: flex; align-items: center; justify-content: space-between; gap: 8px;
  }}
  details.bridges-box summary::-webkit-details-marker {{ display: none; }}
  .bridge-pill {{
    font-size: 11.5px; font-weight: 500; padding: 2px 8px; border-radius: 999px;
    background: rgba(125, 70, 152, 0.28); color: #dec9ff;
  }}
  .bridge-hint {{
    margin: 10px 0 8px; padding: 8px 10px; border-radius: 9px; font-size: 12.5px; line-height: 1.45;
    background: rgba(125, 70, 152, 0.16); border: 1px solid rgba(173, 126, 232, 0.26); color: #e9dcff;
  }}
  textarea.bridges-input {{
    width: 100%; box-sizing: border-box; min-height: 92px; resize: vertical;
    padding: 9px 10px; border-radius: 9px; border: 1px solid rgba(173, 126, 232, 0.3);
    background: #14101d; color: #f1eaff; font-family: Consolas, ui-monospace, monospace;
    font-size: 12px; line-height: 1.4;
  }}
  .bridge-msg {{ margin-top: 8px; font-size: 12px; color: #c7b6e3; min-height: 16px; }}
  .bridge-msg.err {{ color: #ff9eb5; }}
</style>
</head>
<body>
  <div class="card">
    <div class="head">
      <div class="badge">🧅</div>
      <div>
        <h1>Поиск через сеть Tor</h1>
        <p class="sub" id="q-label">Запрос: {q_escaped}</p>
      </div>
    </div>
    <div class="bar-bg"><div class="bar" id="bar"></div></div>
    <div class="status" id="status">Запуск встроенной сети Tor (через мосты)…</div>
    <div class="actions" id="actions"></div>
    <details class="bridges-box" id="bridges-box" open>
      <summary>
        <span>Свои мосты Tor (obfs4 / snowflake)</span>
        <span class="bridge-pill" id="bridges-mode-pill">Авто</span>
      </summary>
      <div class="bridge-hint">Получить свежие мосты (obfs4 / snowflake) можно в Telegram-боте @GetBridgesBot</div>
      <textarea class="bridges-input" id="bridges-input" spellcheck="false" placeholder="obfs4 1.2.3.4:443 FINGERPRINT cert=... iat-mode=0&#10;snowflake 192.0.2.3:80 ..."></textarea>
      <div class="actions" style="margin-top:10px">
        <button type="button" class="btn primary" id="bridges-save-btn">Сохранить и подключить</button>
        <button type="button" class="btn" id="bridges-reset-btn">Сбросить</button>
      </div>
      <div class="bridge-msg" id="bridges-msg"></div>
    </details>
  </div>
<script>
const RAW_QUERY = {q_json}.trim();
const DDG_BASE = "https://duckduckgo.com/";

function targetSearchUrl(q) {{
  if (!q) return DDG_BASE;
  return DDG_BASE + "?q=" + encodeURIComponent(q);
}}

const bar = document.getElementById("bar");
const statusEl = document.getElementById("status");
const actionsEl = document.getElementById("actions");
const bridgesBox = document.getElementById("bridges-box");
const bridgesInput = document.getElementById("bridges-input");
const bridgesModePill = document.getElementById("bridges-mode-pill");
const bridgesSaveBtn = document.getElementById("bridges-save-btn");
const bridgesResetBtn = document.getElementById("bridges-reset-btn");
const bridgesMsg = document.getElementById("bridges-msg");
let waitToken = 0;

function updateBridgesPill(mode, count) {{
  if (mode === "custom" && count > 0) {{
    bridgesModePill.textContent = "Свои: " + count;
  }} else {{
    bridgesModePill.textContent = "Авто";
  }}
}}

async function loadCustomBridges() {{
  try {{
    const r = await fetch("/api/system/tor/bridges", {{ cache: "no-store" }});
    const data = await r.json();
    if (data && data.ok) {{
      bridgesInput.value = data.bridges || "";
      updateBridgesPill(data.mode, Number(data.active_count || 0));
    }}
  }} catch {{}}
}}

bridgesSaveBtn.addEventListener("click", async () => {{
  bridgesMsg.className = "bridge-msg";
  bridgesMsg.textContent = "Сохранение мостов и переподключение Tor…";
  try {{
    const r = await fetch("/api/system/tor/bridges", {{
      method: "POST",
      headers: {{ "Content-Type": "application/json" }},
      body: JSON.stringify({{ bridges: bridgesInput.value || "" }})
    }});
    const data = await r.json();
    if (!data || !data.ok) {{
      bridgesMsg.className = "bridge-msg err";
      bridgesMsg.textContent = (data && data.message) || "Некорректные строки мостов obfs4 / snowflake";
      return;
    }}
    updateBridgesPill(data.mode, Number(data.active_count || 0));
    bridgesMsg.textContent = data.active_count > 0
      ? ("Сохранено мостов: " + data.active_count + ". Переподключаемся…")
      : "Свои мосты очищены — используются встроенные мосты.";
    waitForTor();
  }} catch {{
    bridgesMsg.className = "bridge-msg err";
    bridgesMsg.textContent = "Ошибка сохранения мостов";
  }}
}});

bridgesResetBtn.addEventListener("click", async () => {{
  bridgesInput.value = "";
  bridgesMsg.className = "bridge-msg";
  bridgesMsg.textContent = "Сброс к встроенным мостам…";
  try {{
    const r = await fetch("/api/system/tor/bridges", {{
      method: "POST",
      headers: {{ "Content-Type": "application/json" }},
      body: JSON.stringify({{ bridges: "" }})
    }});
    const data = await r.json();
    if (data && data.ok) {{
      updateBridgesPill("auto", 0);
      bridgesMsg.textContent = "Используются встроенные мосты (авто).";
      waitForTor();
    }}
  }} catch {{
    bridgesMsg.className = "bridge-msg err";
    bridgesMsg.textContent = "Ошибка сброса мостов";
  }}
}});

function renderActions(showRetry) {{
  actionsEl.innerHTML = "";
  const directBtn = document.createElement("button");
  directBtn.type = "button";
  directBtn.className = "btn" + (showRetry ? "" : " primary");
  directBtn.textContent = "🦆 Открыть DuckDuckGo напрямую (без Tor)";
  directBtn.addEventListener("click", async () => {{
    try {{
      await fetch("/api/system/tor/status?direct=1", {{ cache: "no-store" }});
    }} catch {{}}
    location.replace(targetSearchUrl(RAW_QUERY));
  }});
  actionsEl.appendChild(directBtn);

  if (showRetry) {{
    const retryBtn = document.createElement("button");
    retryBtn.type = "button";
    retryBtn.className = "btn primary";
    retryBtn.textContent = "🔄 Повторить подключение к Tor";
    retryBtn.addEventListener("click", async () => {{
      try {{
        await fetch("/api/system/tor/stop", {{ method: "POST" }});
      }} catch {{}}
      location.reload();
    }});
    actionsEl.appendChild(retryBtn);
  }}
}}

async function waitForTor() {{
  const myToken = ++waitToken;
  bar.style.width = "8%";
  statusEl.textContent = "Запуск встроенной сети Tor (через мосты)…";
  renderActions(false);
  try {{
    const r = await fetch("/api/system/tor/ensure", {{ method: "POST" }});
    const st = await r.json();
    if (myToken !== waitToken) return;
    if (!st.available && !st.running) {{
      bar.style.width = "100%";
      statusEl.textContent = st.message || "Встроенный Tor не найден — переустановите полную сборку LittleChrome.";
      renderActions(true);
      return;
    }}
    if (st.ready) {{
      bar.style.width = "100%";
      statusEl.textContent = "Tor подключён (100%) — открываем DuckDuckGo через Tor…";
      location.replace(targetSearchUrl(RAW_QUERY));
      return;
    }}
  }} catch {{}}

  // Ждём до 60 секунд (150 * 400мс), чтобы успели сработать мосты obfs4 / snowflake
  for (let i = 0; i < 150; i++) {{
    await new Promise((r) => setTimeout(r, 400));
    if (myToken !== waitToken) return;
    try {{
      const r = await fetch("/api/system/tor/status", {{ cache: "no-store" }});
      const st = await r.json();
      if (myToken !== waitToken) return;
      const pct = Math.max(8, Number(st.bootstrap_pct || 0));
      bar.style.width = pct + "%";
      statusEl.textContent = st.message || ("Подключение к сети Tor через мост: " + pct + "%…");
      if (st.ready) {{
        bar.style.width = "100%";
        statusEl.textContent = "Tor подключён (100%) — открываем DuckDuckGo через Tor…";
        location.replace(targetSearchUrl(RAW_QUERY));
        return;
      }}
      if (!st.running && !st.available) break;
    }} catch {{}}
  }}
  if (myToken === waitToken) {{
    statusEl.textContent = "Не удалось установить цепочку Tor за 60 секунд. Вставьте свежие мосты из @GetBridgesBot, повторите попытку или откройте DuckDuckGo напрямую:";
    if (bridgesBox) bridgesBox.open = true;
    renderActions(true);
  }}
}}

loadCustomBridges();
waitForTor();
</script>
</body>
</html>"#
    )
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_bootstrap_pct() {
        assert_eq!(
            parse_bootstrap_pct("Dec 14 07:00:00.000 [notice] Bootstrapped 45% (requesting_descriptors): Asking for relay descriptors"),
            Some(45)
        );
        assert_eq!(
            parse_bootstrap_pct("[notice] Bootstrapped 100% (done): Done"),
            Some(100)
        );
        assert_eq!(parse_bootstrap_pct("unrelated line"), None);
    }

    #[test]
    fn test_tls_block_detection() {
        assert!(is_tls_or_block_error("TLS_ERROR during handshake"));
        assert!(is_tls_or_block_error("SSL state error: unexpected eof"));
        assert!(is_tls_or_block_error("unexpected eof while reading"));
        assert!(!is_tls_or_block_error("[notice] Bootstrapped 50% (loading_descriptors)"));
    }

    #[test]
    fn test_parse_pt_config_json() {
        let sample = r#"{
            "bridges": {
                "obfs4": ["obfs4 1.2.3.4:443 ABC cert=xyz iat-mode=0"],
                "snowflake": ["snowflake 192.0.2.3:80 DEF"]
            }
        }"#;
        let (obfs4, snowflake) = parse_pt_config_json(sample);
        assert_eq!(obfs4.len(), 1);
        assert!(obfs4[0].starts_with("obfs4 "));
        assert_eq!(snowflake.len(), 1);
        assert!(snowflake[0].starts_with("snowflake "));
    }

    #[test]
    fn test_tor_gateway_html_has_no_ahmia_or_onion() {
        let html = render_tor_gateway_html("rust browser", "");
        let lower = html.to_lowercase();
        assert!(!lower.contains("ahmia"), "gateway HTML must not mention Ahmia");
        assert!(!lower.contains(".onion"), "gateway HTML must not mention .onion");
        assert!(html.contains("Поиск через сеть Tor"));
        assert!(html.contains("через мосты"));
        assert!(html.contains("https://duckduckgo.com/"));
        assert!(html.contains("Открыть DuckDuckGo напрямую (без Tor)"));
        assert!(html.contains("Повторить подключение к Tor"));
        assert!(html.contains("Свои мосты Tor (obfs4 / snowflake)"));
        assert!(html.contains("@GetBridgesBot"));
        assert!(html.contains("Получить свежие мосты (obfs4 / snowflake) можно в Telegram-боте @GetBridgesBot"));
        assert!(html.contains("Сохранить и подключить"));
        assert!(html.contains("Сбросить"));
    }

    #[test]
    fn test_parse_custom_bridge_lines_and_persistence() {
        let sample = "\n\
            # comment line\n\
            Bridge obfs4 37.218.245.14:38224 D9A82D2F9C2F65A18407B1D2B764F130847F8B5D cert=abc iat-mode=0\n\
            bridge snowflake 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72 fingerprint=2B280B23\n\
            OBFS4 209.148.46.65:443 74FAD13168806246602538555B5521A0383A1875 cert=xyz iat-mode=0\n\
            direct\n\
            1.2.3.4:443 ABCDEF\n\
            obfs4 not-a-port ABCDEF\n\
            obfs4 1.2.3.4:443\n\
            webtunnel 1.2.3.4:443 ABC\n\
        ";
        let parsed = parse_custom_bridge_lines(sample);
        assert_eq!(parsed.len(), 3);
        assert!(parsed[0].starts_with("obfs4 37.218.245.14:38224 "));
        assert!(parsed[1].starts_with("snowflake 192.0.2.3:80 "));
        assert!(parsed[2].starts_with("obfs4 209.148.46.65:443 "));

        let tmp = std::env::temp_dir().join(format!("lc_tor_bridges_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let mgr = TorManager::new(tmp.clone());

        assert_eq!(mgr.get_custom_bridges().1.len(), 0);
        assert!(mgr.set_custom_bridges("direct\ninvalid line").is_err());

        let saved = mgr.set_custom_bridges(sample).unwrap();
        assert_eq!(saved, 3);
        let (raw, lines) = mgr.get_custom_bridges();
        assert_eq!(lines.len(), 3);
        assert!(raw.contains("obfs4 37.218.245.14:38224"));
        let st = mgr.status();
        assert_eq!(st.custom_bridges_count, 3);
        assert!(!st.using_custom_bridges);

        // Resetting with empty text removes custom bridges
        assert_eq!(mgr.set_custom_bridges("   ").unwrap(), 0);
        assert_eq!(mgr.get_custom_bridges().1.len(), 0);
        assert_eq!(mgr.status().custom_bridges_count, 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_tor_transport_direct_excluded() {
        assert_eq!(TorTransport::from_str("direct"), None);
        assert_eq!(TorTransport::from_str("DIRECT\n"), None);
        assert_eq!(TorTransport::from_str(""), None);
        assert_eq!(TorTransport::from_str("unknown"), None);
        assert_eq!(TorTransport::from_str("obfs4"), Some(TorTransport::Obfs4));
        assert_eq!(TorTransport::from_str("SNOWFLAKE\n"), Some(TorTransport::Snowflake));
        assert_eq!(TorTransport::Obfs4.other(), TorTransport::Snowflake);
        assert_eq!(TorTransport::Snowflake.other(), TorTransport::Obfs4);
    }

    #[test]
    fn test_tor_manager_idle_status_and_transport_pref_migration() {
        let tmp = std::env::temp_dir().join(format!("lc_tor_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let mgr = TorManager::new(tmp.clone());
        let st = mgr.status();
        assert!(st.port == 9150 || st.port == 9050);
        assert!(!st.message.contains(".onion"));
        assert_eq!(mgr.read_preferred_transport(), TorTransport::Obfs4);
        assert_eq!(st.transport, "obfs4");

        // Legacy transport.txt with "direct\n" must migrate cleanly to "obfs4\n"
        let pref_path = mgr.transport_pref_path();
        std::fs::create_dir_all(pref_path.parent().unwrap()).unwrap();
        std::fs::write(&pref_path, "direct\n").unwrap();
        assert_eq!(mgr.read_preferred_transport(), TorTransport::Obfs4);
        assert_eq!(std::fs::read_to_string(&pref_path).unwrap(), "obfs4\n");

        // Invalid value also migrates to "obfs4\n"
        std::fs::write(&pref_path, "bogus\n").unwrap();
        assert_eq!(mgr.read_preferred_transport(), TorTransport::Obfs4);
        assert_eq!(std::fs::read_to_string(&pref_path).unwrap(), "obfs4\n");

        // Valid snowflake preference is preserved
        mgr.save_preferred_transport(TorTransport::Snowflake);
        assert_eq!(mgr.read_preferred_transport(), TorTransport::Snowflake);
        assert_eq!(mgr.status().transport, "snowflake");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_missing_lyrebird_refuses_to_spawn_direct_tor() {
        let tmp = std::env::temp_dir().join(format!("lc_tor_nolyre_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let tor_dir = tmp.join("tor");
        std::fs::create_dir_all(&tor_dir).unwrap();
        let fake_tor = tor_dir.join("tor.exe");
        std::fs::write(&fake_tor, b"not-a-real-binary").unwrap();

        let pt = load_pt_bundle(&fake_tor);
        assert!(pt.lyrebird_path.is_none());
        assert!(!pt.obfs4_bridges.is_empty());
        assert!(!pt.snowflake_bridges.is_empty());

        let mgr = TorManager::new(tmp.join("data"));
        let spawned = mgr.spawn_with_transport(&fake_tor, &pt, TorTransport::Obfs4, None);
        assert!(
            !spawned,
            "spawn_with_transport must refuse to spawn Tor without lyrebird.exe"
        );

        let guard = mgr.inner.lock().unwrap();
        assert!(guard.child.is_none());
        let err = guard.last_error.as_deref().unwrap_or("");
        assert!(err.contains("lyrebird.exe"), "expected lyrebird error, got: {err}");
        assert!(err.contains("только через мосты"), "expected bridge-only error, got: {err}");
        drop(guard);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_tor_job_object_struct_and_creation() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(
            std::mem::size_of::<win_tor_job::JobObjectExtendedLimitInformation>(),
            144
        );
        let job = win_tor_job::TorJob::new();
        assert!(job.is_some(), "TorJob creation and SetInformationJobObject must succeed");
    }

    #[test]
    fn test_tor_gateway_html_shows_custom_bridges_open_by_default() {
        let html = render_tor_gateway_html("hello", "");
        assert!(html.contains(r#"<details class="bridges-box" id="bridges-box" open>"#));
        assert!(html.contains("@GetBridgesBot"));
        assert!(html.contains(r#"id="bridges-input""#));
        assert!(html.contains(r#"id="bridges-save-btn""#));
    }
}
