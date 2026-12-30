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
struct JobObjectBasicProcessIdList {
    number_of_assigned_processes: u32,
    number_of_process_ids_in_list: u32,
    process_id_list: [usize; 64],
}

#[cfg(target_os = "windows")]
impl Default for JobObjectBasicProcessIdList {
    fn default() -> Self {
        Self {
            number_of_assigned_processes: 0,
            number_of_process_ids_in_list: 0,
            process_id_list: [0usize; 64],
        }
    }
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct JobObjectCpuRateControlInformation {
    control_flags: u32,
    cpu_rate: u32,
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

#[cfg(target_os = "windows")]
mod win_job {
    use std::ffi::c_void;

    pub const JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION: u32 = 1;
    pub const JOB_OBJECT_BASIC_PROCESS_ID_LIST: u32 = 3;
    pub const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
    pub const JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION: u32 = 15;
    pub const JOB_OBJECT_LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;
    pub const JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK: u32 = 0x0000_1000;
    pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    pub const JOB_OBJECT_CPU_RATE_CONTROL_ENABLE: u32 = 0x0000_0001;
    pub const JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP: u32 = 0x0000_0004;
    pub const JOB_OBJECT_CPU_RATE_CONTROL_MIN_MAX_RATE: u32 = 0x0000_0010;
    pub const PROCESS_SET_QUOTA: u32 = 0x0100;
    pub const PROCESS_TERMINATE: u32 = 0x0001;
    pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    pub const DUPLICATE_SAME_ACCESS: u32 = 0x0000_0002;
    pub const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;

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
        pub fn IsProcessInJob(
            h_process: *mut c_void,
            h_job: *mut c_void,
            result: *mut i32,
        ) -> i32;
        pub fn OpenProcess(
            desired_access: u32,
            inherit_handle: i32,
            process_id: u32,
        ) -> *mut c_void;
        pub fn GetCurrentProcess() -> *mut c_void;
        pub fn DuplicateHandle(
            h_source_process: *mut c_void,
            h_source: *mut c_void,
            h_target_process: *mut c_void,
            lp_target_handle: *mut *mut c_void,
            desired_access: u32,
            inherit_handle: i32,
            options: u32,
        ) -> i32;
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

    #[link(name = "ntdll")]
    extern "system" {
        pub fn NtQueryInformationProcess(
            process_handle: *mut c_void,
            process_information_class: u32,
            process_information: *mut c_void,
            process_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }
}

/// Вычисляет стартовый потолок `CpuRate` (в сотых долях процента, 1..=10000) для `WinCpuCapJob` (`Parent`).
/// В штатном режиме старт не ограничивается (`10_000` = 100% CPU), чтобы не замедлять холодный старт
/// и не провоцировать фризы; ограничение включается только при `LITTLECHROME_STRICT_1PCT_CPU=1` или тихом сворачивании.
fn compute_initial_startup_cpu_rate(_logical_cpus: u32) -> u32 {
    10_000
}

#[cfg(target_os = "windows")]
fn build_cpu_rate_min_max_params(rate: u32) -> (u32, u32) {
    let clamped = rate.clamp(30, 10_000);
    let min_rate = (clamped / 4).clamp(30, 60);
    let max_rate = clamped.max(min_rate);
    let packed = ((max_rate as u16 as u32) << 16) | (min_rate as u16 as u32);
    (
        win_job::JOB_OBJECT_CPU_RATE_CONTROL_ENABLE
            | win_job::JOB_OBJECT_CPU_RATE_CONTROL_MIN_MAX_RATE,
        packed,
    )
}

fn is_strict_1pct_cpu_env() -> bool {
    std::env::var("LITTLECHROME_STRICT_1PCT_CPU")
        .ok()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

fn is_no_os_branding_enabled(cli_flag: bool, env_val: Option<&str>) -> bool {
    cli_flag
        || env_val
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false)
}

/// Именованный вложенный Win32 Job Object (`Local\LittleChromeCpuCap_<launcher_pid>` или
/// `Local\LittleChromeChildCpuCap_<launcher_pid>`) для аппаратного `JobObjectCpuRateControlInformation`
/// (НИКОГДА не ставит `KILL_ON_JOB_CLOSE`!).
/// Для `Parent` стартует без `SILENT_BREAKAWAY_OK` (`new_for_parent_capture`), чтобы реальный `Gecko Parent`
/// (получающий жёсткий DACL от Windows launcher stub `firefox.exe`) автоматически наследовал job на t=0ms;
/// сразу после захвата реального `Parent` (~20–40ms) watcher включает `JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK`,
/// чтобы аудио-процессы (`rdd`, `gmp`, аудио `utility`) и дети свободно выходили из-под капа `Parent`.
struct WinCpuCapJob {
    #[cfg(target_os = "windows")]
    handle: *mut std::ffi::c_void,
    name: Option<String>,
    initial_rate: u32,
}

impl WinCpuCapJob {
    fn new_with_options(
        prefix: &str,
        initial_rate: u32,
        silent_breakaway: bool,
        use_hard_cap: bool,
        logger: Option<&Logger>,
    ) -> Self {
        #[cfg(target_os = "windows")]
        {
            static NEXT_JOB_SEQ: std::sync::atomic::AtomicU32 =
                std::sync::atomic::AtomicU32::new(0);
            let seq = NEXT_JOB_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let job_name = if seq == 0 {
                format!("Local\\{prefix}_{}", std::process::id())
            } else {
                format!("Local\\{prefix}_{}_{}", std::process::id(), seq)
            };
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
            if silent_breakaway {
                let mut ext_info = JobObjectExtendedLimitInformation::default();
                ext_info.basic_limit_information.limit_flags =
                    win_job::JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
                let ok_breakaway = unsafe {
                    win_job::SetInformationJobObject(
                        handle,
                        win_job::JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                        (&ext_info as *const JobObjectExtendedLimitInformation)
                            as *const std::ffi::c_void,
                        std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                    ) != 0
                };
                if !ok_breakaway {
                    let err = unsafe { win_job::GetLastError() };
                    if let Some(l) = logger {
                        l.log(&format!(
                            "[предупреждение] SetInformationJobObject(SILENT_BREAKAWAY_OK) для {job_name} err={err}"
                        ));
                    }
                }
            }
            let clamped_rate = initial_rate.clamp(30, 10_000);
            let ok = if use_hard_cap {
                let hard_info = JobObjectCpuRateControlInformation {
                    control_flags: win_job::JOB_OBJECT_CPU_RATE_CONTROL_ENABLE
                        | win_job::JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                    cpu_rate: clamped_rate,
                };
                let ok_hard = unsafe {
                    win_job::SetInformationJobObject(
                        handle,
                        win_job::JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                        (&hard_info as *const JobObjectCpuRateControlInformation)
                            as *const std::ffi::c_void,
                        std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                    ) != 0
                };
                if ok_hard {
                    true
                } else {
                    let (min_max_flags, packed_rate) = build_cpu_rate_min_max_params(clamped_rate);
                    let min_max_info = JobObjectCpuRateControlInformation {
                        control_flags: min_max_flags,
                        cpu_rate: packed_rate,
                    };
                    unsafe {
                        win_job::SetInformationJobObject(
                            handle,
                            win_job::JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                            (&min_max_info as *const JobObjectCpuRateControlInformation)
                                as *const std::ffi::c_void,
                            std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                        ) != 0
                    }
                }
            } else {
                let (min_max_flags, packed_rate) = build_cpu_rate_min_max_params(clamped_rate);
                let min_max_info = JobObjectCpuRateControlInformation {
                    control_flags: min_max_flags,
                    cpu_rate: packed_rate,
                };
                let ok_mm = unsafe {
                    win_job::SetInformationJobObject(
                        handle,
                        win_job::JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                        (&min_max_info as *const JobObjectCpuRateControlInformation)
                            as *const std::ffi::c_void,
                        std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                    ) != 0
                };
                if ok_mm {
                    true
                } else {
                    let hard_info = JobObjectCpuRateControlInformation {
                        control_flags: win_job::JOB_OBJECT_CPU_RATE_CONTROL_ENABLE
                            | win_job::JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                        cpu_rate: clamped_rate,
                    };
                    unsafe {
                        win_job::SetInformationJobObject(
                            handle,
                            win_job::JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                            (&hard_info as *const JobObjectCpuRateControlInformation)
                                as *const std::ffi::c_void,
                            std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                        ) != 0
                    }
                }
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
            let _ = (prefix, silent_breakaway, use_hard_cap, logger);
            Self {
                name: None,
                initial_rate,
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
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
        Self::new_with_options("LittleChromeCpuCap", initial_rate, true, false, logger)
    }

    /// Создаёт `WinCpuCapJob` для захвата реального `Gecko Parent` через наследование от launcher stub
    /// (начинает с `limit_flags = 0`, затем `spawn_startup_cpu_cap_watcher` включает `SILENT_BREAKAWAY_OK`
    /// на ~20–40ms до спавна дочерних процессов GPU/TAB/RDD/GMP; стартует без ограничения CPU: `10_000`).
    fn new_for_parent_capture(logger: Option<&Logger>) -> Self {
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(4)
            .max(1);
        let initial_rate = if is_strict_1pct_cpu_env() {
            30
        } else {
            compute_initial_startup_cpu_rate(cpus)
        };
        Self::new_with_options("LittleChromeCpuCap", initial_rate, false, false, logger)
    }

    /// Создаёт вторичный именованный `WinCpuCapJob` (`Local\LittleChromeChildCpuCap_<pid>`)
    /// для не-аудио дочерних процессов (`gpu`, `tab`, `extension`) с `initial_rate = 10_000` (без капа на старте)
    /// и `SILENT_BREAKAWAY_OK` (или `30` при `LITTLECHROME_STRICT_1PCT_CPU=1`).
    fn new_child_cap(logger: Option<&Logger>) -> Self {
        let initial_rate = if is_strict_1pct_cpu_env() { 30 } else { 10_000 };
        Self::new_with_options("LittleChromeChildCpuCap", initial_rate, true, false, logger)
    }

    #[cfg(test)]
    fn enable_silent_breakaway(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            enable_silent_breakaway_on_handle(self.handle)
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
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

#[cfg(target_os = "windows")]
fn contains_utf16_ascii_ci(haystack: &[u16], needle_lower_ascii: &[u8]) -> bool {
    if needle_lower_ascii.is_empty() || haystack.len() < needle_lower_ascii.len() {
        return false;
    }
    haystack.windows(needle_lower_ascii.len()).any(|win| {
        win.iter()
            .zip(needle_lower_ascii.iter())
            .all(|(&w, &b)| w <= 0x7F && (w as u8).to_ascii_lowercase() == b)
    })
}

#[cfg(target_os = "windows")]
fn enable_silent_breakaway_on_handle(job_handle: *mut std::ffi::c_void) -> bool {
    if job_handle.is_null() {
        return false;
    }
    let mut ext_info = JobObjectExtendedLimitInformation::default();
    ext_info.basic_limit_information.limit_flags = win_job::JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
    unsafe {
        win_job::SetInformationJobObject(
            job_handle,
            win_job::JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
            (&ext_info as *const JobObjectExtendedLimitInformation) as *const std::ffi::c_void,
            std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
        ) != 0
    }
}

#[cfg(target_os = "windows")]
fn read_process_cmdline_utf16(pid: u32) -> Option<Vec<u16>> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let h_proc = win_job::OpenProcess(win_job::PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h_proc.is_null() {
            return None;
        }
        let mut buf = vec![0u8; 4096];
        let mut ret_len = 0u32;
        let mut status = win_job::NtQueryInformationProcess(
            h_proc,
            win_job::PROCESS_COMMAND_LINE_INFORMATION,
            buf.as_mut_ptr() as *mut std::ffi::c_void,
            buf.len() as u32,
            &mut ret_len,
        );
        if status < 0 && ret_len > buf.len() as u32 && ret_len <= 65_536 {
            buf.resize(ret_len as usize, 0);
            status = win_job::NtQueryInformationProcess(
                h_proc,
                win_job::PROCESS_COMMAND_LINE_INFORMATION,
                buf.as_mut_ptr() as *mut std::ffi::c_void,
                buf.len() as u32,
                &mut ret_len,
            );
        }
        win_job::CloseHandle(h_proc);
        if status < 0 || buf.len() < std::mem::size_of::<UnicodeString>() {
            return None;
        }
        let us = &*(buf.as_ptr() as *const UnicodeString);
        if us.length == 0 || us.buffer.is_null() {
            return None;
        }
        let base_addr = buf.as_ptr() as usize;
        let end_addr = base_addr + buf.len();
        let ptr_addr = us.buffer as usize;
        let byte_len = us.length as usize;
        if ptr_addr < base_addr
            || ptr_addr.saturating_add(byte_len) > end_addr
            || (ptr_addr % std::mem::align_of::<u16>()) != 0
        {
            return None;
        }
        let slice = std::slice::from_raw_parts(us.buffer, byte_len / 2);
        Some(slice.to_vec())
    }
}

#[cfg(all(target_os = "windows", test))]
fn is_firefox_parent_cmdline(pid: u32) -> bool {
    read_process_cmdline_utf16(pid)
        .map(|cmd| !contains_utf16_ascii_ci(&cmd, b"-contentproc"))
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
fn is_eligible_startup_child_cmdline(cmd: &[u16]) -> bool {
    if !contains_utf16_ascii_ci(cmd, b"-contentproc") {
        return false;
    }
    // Никогда не ограничиваем аудио/DRM/сетевые процессы на старте!
    if contains_utf16_ascii_ci(cmd, b" rdd")
        || contains_utf16_ascii_ci(cmd, b" gmplugin")
        || contains_utf16_ascii_ci(cmd, b" socket")
        || contains_utf16_ascii_ci(cmd, b" utility")
        || contains_utf16_ascii_ci(cmd, b" vr")
    {
        return false;
    }
    contains_utf16_ascii_ci(cmd, b" gpu")
        || contains_utf16_ascii_ci(cmd, b" tab")
        || contains_utf16_ascii_ci(cmd, b" extension")
}

#[cfg(target_os = "windows")]
fn query_job_pids(job_handle: *mut std::ffi::c_void) -> Vec<u32> {
    if job_handle.is_null() {
        return Vec::new();
    }
    let mut info = JobObjectBasicProcessIdList::default();
    let mut ret_len = 0u32;
    let ok = unsafe {
        win_job::QueryInformationJobObject(
            job_handle,
            win_job::JOB_OBJECT_BASIC_PROCESS_ID_LIST,
            (&mut info as *mut JobObjectBasicProcessIdList) as *mut std::ffi::c_void,
            std::mem::size_of::<JobObjectBasicProcessIdList>() as u32,
            &mut ret_len,
        ) != 0
    };
    if !ok {
        return Vec::new();
    }
    let count = (info.number_of_process_ids_in_list as usize).min(info.process_id_list.len());
    info.process_id_list[..count]
        .iter()
        .filter_map(|&pid| u32::try_from(pid).ok().filter(|&p| p != 0))
        .collect()
}

#[cfg(target_os = "windows")]
fn assign_pid_to_job_handle(job_handle: *mut std::ffi::c_void, pid: u32) -> bool {
    if job_handle.is_null() || pid == 0 {
        return false;
    }
    unsafe {
        let h_proc = win_job::OpenProcess(
            win_job::PROCESS_SET_QUOTA
                | win_job::PROCESS_TERMINATE
                | win_job::PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        if h_proc.is_null() {
            return false;
        }
        let mut in_job = 0i32;
        if win_job::IsProcessInJob(h_proc, job_handle, &mut in_job) != 0 && in_job != 0 {
            win_job::CloseHandle(h_proc);
            return true;
        }
        let ok = win_job::AssignProcessToJobObject(job_handle, h_proc) != 0;
        win_job::CloseHandle(h_proc);
        ok
    }
}

#[cfg(target_os = "windows")]
fn spawn_startup_cpu_cap_watcher(
    browser_job: &BrowserJob,
    cpu_cap_job: &WinCpuCapJob,
    child_cpu_cap_job: &WinCpuCapJob,
    stub_pid: u32,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    logger: Logger,
) -> Option<std::thread::JoinHandle<()>> {
    if browser_job.handle.is_null() || cpu_cap_job.handle.is_null() {
        return None;
    }
    let (dup_browser, dup_cpu, dup_child) = unsafe {
        let cur = win_job::GetCurrentProcess();
        let mut h_browser: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut h_cpu: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut h_child: *mut std::ffi::c_void = std::ptr::null_mut();
        let ok1 = win_job::DuplicateHandle(
            cur,
            browser_job.handle,
            cur,
            &mut h_browser,
            0,
            0,
            win_job::DUPLICATE_SAME_ACCESS,
        ) != 0;
        let ok2 = win_job::DuplicateHandle(
            cur,
            cpu_cap_job.handle,
            cur,
            &mut h_cpu,
            0,
            0,
            win_job::DUPLICATE_SAME_ACCESS,
        ) != 0;
        let ok3 = if !child_cpu_cap_job.handle.is_null() {
            win_job::DuplicateHandle(
                cur,
                child_cpu_cap_job.handle,
                cur,
                &mut h_child,
                0,
                0,
                win_job::DUPLICATE_SAME_ACCESS,
            ) != 0
        } else {
            true
        };
        if !ok1 || !ok2 || !ok3 || h_browser.is_null() || h_cpu.is_null() {
            if !h_browser.is_null() {
                win_job::CloseHandle(h_browser);
            }
            if !h_cpu.is_null() {
                win_job::CloseHandle(h_cpu);
            }
            if !h_child.is_null() {
                win_job::CloseHandle(h_child);
            }
            return None;
        }
        (h_browser as usize, h_cpu as usize, h_child as usize)
    };

    Some(std::thread::spawn(move || {
        struct HandleGuard(usize, usize, usize);
        impl Drop for HandleGuard {
            fn drop(&mut self) {
                unsafe {
                    win_job::CloseHandle(self.0 as *mut std::ffi::c_void);
                    win_job::CloseHandle(self.1 as *mut std::ffi::c_void);
                    if self.2 != 0 {
                        win_job::CloseHandle(self.2 as *mut std::ffi::c_void);
                    }
                }
            }
        }
        let _guard = HandleGuard(dup_browser, dup_cpu, dup_child);
        let browser_h = dup_browser as *mut std::ffi::c_void;
        let cpu_h = dup_cpu as *mut std::ffi::c_void;
        let child_h = dup_child as *mut std::ffi::c_void;
        let started = Instant::now();
        let mut parent_pids = std::collections::HashSet::new();
        parent_pids.insert(stub_pid);
        let mut seen_child_pids = std::collections::HashSet::new();

        // Этап 1 (шаг 2 мс, до 120 мс): ловим наследование реального Gecko Parent от launcher stub,
        // затем мгновенно включаем SILENT_BREAKAWAY_OK на cpu_cap_job до спавна GPU/TAB/RDD/GMP!
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let cpu_pids = query_job_pids(cpu_h);
            let captured_real_parent = cpu_pids.iter().copied().find(|&p| p != stub_pid);
            let elapsed_ms = started.elapsed().as_millis();
            if let Some(real_pid) = captured_real_parent {
                parent_pids.insert(real_pid);
                let ok_flip = enable_silent_breakaway_on_handle(cpu_h);
                logger.log(&format!(
                    "[littlechrome] cpu_cap_job захватил Gecko Parent (pid={real_pid}) и включил SILENT_BREAKAWAY_OK (ok={ok_flip}, t={elapsed_ms}ms)"
                ));
                break;
            }
            if elapsed_ms >= 120 {
                let ok_flip = enable_silent_breakaway_on_handle(cpu_h);
                logger.log(&format!(
                    "[littlechrome] cpu_cap_job включил SILENT_BREAKAWAY_OK без stub (pid={stub_pid}, ok={ok_flip}, t={elapsed_ms}ms)"
                ));
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }

        // Этап 2 (шаг 5 мс до 3.0 с): сразу привязываем свежесозданные GPU/TAB/Extension к child_cpu_cap_job!
        if !child_h.is_null() {
            while started.elapsed() < Duration::from_secs(3)
                && !stop.load(std::sync::atomic::Ordering::Relaxed)
            {
                for pid in query_job_pids(browser_h) {
                    if parent_pids.contains(&pid) || seen_child_pids.contains(&pid) {
                        continue;
                    }
                    let Some(cmd) = read_process_cmdline_utf16(pid) else {
                        continue;
                    };
                    seen_child_pids.insert(pid);
                    if is_eligible_startup_child_cmdline(&cmd) {
                        let _ = assign_pid_to_job_handle(child_h, pid);
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }))
}

#[cfg(not(target_os = "windows"))]
fn spawn_startup_cpu_cap_watcher(
    _browser_job: &BrowserJob,
    _cpu_cap_job: &WinCpuCapJob,
    _child_cpu_cap_job: &WinCpuCapJob,
    _stub_pid: u32,
    _stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _logger: Logger,
) -> Option<std::thread::JoinHandle<()>> {
    None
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
    data_dir: Option<String>,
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
    no_detach: bool,
    no_os_branding: bool,
    help_requested: bool,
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

fn parse_cli_from<I, S>(iter: I, default_bind: String, default_perf_log: Option<String>) -> CliOptions
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut opts = CliOptions {
        firefox_path: None,
        data_dir: None,
        profile_dir: None,
        server_bind: default_bind,
        rdp_port: None,
        perf_log: default_perf_log,
        no_server: false,
        keep_server: false,
        open_vault: false,
        register_default_browser: false,
        unregister_default_browser: false,
        detached: false,
        no_detach: false,
        no_os_branding: false,
        help_requested: false,
        urls: Vec::new(),
    };

    let mut args = iter.into_iter().map(Into::into);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--firefox" => {
                opts.firefox_path = args.next().filter(|s| !s.trim().is_empty());
            }
            "--data-dir" => {
                opts.data_dir = args.next().filter(|s| !s.trim().is_empty());
            }
            "--profile" => {
                opts.profile_dir = args.next().filter(|s| !s.trim().is_empty());
            }
            "--server" => {
                if let Some(v) = args.next() {
                    if !v.trim().is_empty() {
                        opts.server_bind = v;
                    }
                }
            }
            "--rdp-port" => {
                if let Some(v) = args.next() {
                    opts.rdp_port = v.parse().ok();
                }
            }
            "--perf-log" => {
                opts.perf_log = args.next().filter(|s| !s.trim().is_empty());
            }
            "--no-server" => opts.no_server = true,
            "--keep-server" => opts.keep_server = true,
            "--open-vault" => opts.open_vault = true,
            "--register-default-browser" => opts.register_default_browser = true,
            "--unregister-default-browser" => opts.unregister_default_browser = true,
            "--lc-detached" => opts.detached = true,
            "--no-detach" => opts.no_detach = true,
            "--no-os-branding" => opts.no_os_branding = true,
            "--help" | "-h" => {
                opts.help_requested = true;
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

fn parse_cli() -> CliOptions {
    let default_bind =
        std::env::var("VAULT_BIND").unwrap_or_else(|_| "127.0.0.1:8765".to_string());
    let default_perf_log = std::env::var("LITTLECHROME_PERF_LOG")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let opts = parse_cli_from(std::env::args().skip(1), default_bind, default_perf_log);
    if opts.help_requested {
        win_brand::show_error_dialog(
            "LittleChrome — Справка",
            "Использование: littlechrome.exe [опции] [URL...]\n\n\
             --firefox <путь>            Явный путь к движку браузера\n\
             --data-dir <путь>           Изолированная папка данных (профиль + vault.db)\n\
             --profile <путь>            Явный путь к профилю Gecko\n\
             --server <host:p>           Адрес vault-server (по умолчанию 127.0.0.1:8765)\n\
             --perf-log <путь.csv>       Тестовый лог ОЗУ/ЦП каждые 250 мс\n\
             --open-vault                Сразу открыть веб-менеджер паролей\n\
             --register-default-browser  Зарегистрировать LittleChrome в Windows\n\
             --no-detach                 Не перезапускать через Explorer COM\n\
             --no-os-branding            Не записывать Start Menu / MuiCache\n\
             --no-server                 Не запускать локальный vault-server\n\
             --keep-server               Не останавливать vault-server после выхода",
        );
        std::process::exit(0);
    }
    opts
}

/// Определяет директорию пользовательских данных (профиль + vault.db + логи):
/// - Если передан `--data-dir <path>` или `LITTLECHROME_DATA_DIR`, использует его;
/// - В установленной версии (`<root>/.installed`): `%LOCALAPPDATA%\LittleChrome\UserData`
///   (обновления установщиком НИКОГДА не удаляют и не перезаписывают данные пользователя!);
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

fn resolve_user_data_dir_with_override(
    project_root: &Path,
    cli_data_dir: Option<&str>,
    env_data_dir: Option<&str>,
) -> PathBuf {
    if let Some(p) = cli_data_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(p);
    }
    if let Some(p) = env_data_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(p);
    }
    resolve_user_data_dir(project_root)
}

fn should_skip_explorer_detach(opts: &CliOptions) -> bool {
    opts.detached || opts.no_detach || opts.rdp_port.is_some()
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
    child_cpu_cap_job_name: Option<&str>,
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
    if let Some(child_job_name) = child_cpu_cap_job_name {
        cmd.env("LITTLECHROME_CHILD_CPU_CAP_JOB", child_job_name);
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

fn apply_firefox_child_env(cmd: &mut Command) {
    cmd.env("MOZ_ALLOW_DOWNGRADE", "1")
        .env("MOZ_CRASHREPORTER_DISABLE", "1")
        .env("MOZ_CRASHREPORTER_NO_REPORT", "1")
        .env("MOZ_DISABLE_CONTENT_SANDBOX_TELEMETRY", "1")
        .env("MOZ_REMOTE_SETTINGS_DISABLED", "1");
}

fn prefs_file_sig(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let (secs, nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| (d.as_secs(), d.subsec_nanos()))
        .unwrap_or((0, 0));
    Some(format!("{}:{secs}:{nanos}", meta.len()))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Гарантирует встроенные настройки по умолчанию через Gecko AutoConfig
/// (`runtime\defaults\pref\autoconfig.js` + `runtime\littlechrome.cfg`, строго LF `\n`).
/// НЕ использует `policies.json` и НЕ вызывает баннер «Браузером управляет ваша организация».
/// Пользовательские изменения в `about:preferences` свободно переопределяют `defaultPref(...)`.
fn ensure_bundled_default_prefs(runtime_dir: &Path) {
    let pref_dir = runtime_dir.join("defaults").join("pref");
    let autoconfig_path = pref_dir.join("autoconfig.js");
    let cfg_path = runtime_dir.join("littlechrome.cfg");
    let stamp_path = runtime_dir.join(".lc_prefs_stamp");
    let content_hash = fnv1a_64(AUTOCONFIG_JS_CONTENT.as_bytes())
        ^ fnv1a_64(LITTLECHROME_CFG_CONTENT.as_bytes()).rotate_left(13);

    if let (Some(ac_sig), Some(cfg_sig), Ok(actual_stamp)) = (
        prefs_file_sig(&autoconfig_path),
        prefs_file_sig(&cfg_path),
        std::fs::read_to_string(&stamp_path),
    ) {
        let expected_prefix = format!(
            "v={}|h={content_hash:016x}|ac={ac_sig}|cfg={cfg_sig}\n",
            APP_VERSION
        );
        if actual_stamp == expected_prefix {
            return;
        }
    }

    if std::fs::read(&autoconfig_path).ok().as_deref() != Some(AUTOCONFIG_JS_CONTENT.as_bytes()) {
        if std::fs::create_dir_all(&pref_dir).is_ok() {
            let _ = std::fs::write(&autoconfig_path, AUTOCONFIG_JS_CONTENT.as_bytes());
        }
    }

    if std::fs::read(&cfg_path).ok().as_deref() != Some(LITTLECHROME_CFG_CONTENT.as_bytes()) {
        let _ = std::fs::write(&cfg_path, LITTLECHROME_CFG_CONTENT.as_bytes());
    }

    if let (Some(ac_sig), Some(cfg_sig)) =
        (prefs_file_sig(&autoconfig_path), prefs_file_sig(&cfg_path))
    {
        let stamp = format!(
            "v={}|h={content_hash:016x}|ac={ac_sig}|cfg={cfg_sig}\n",
            APP_VERSION
        );
        let _ = std::fs::write(&stamp_path, stamp);
    }
}

/// Автоисправление зависшего обновления Gecko со статусом `pending-service` -> `pending`
/// строго для каталога `runtime_dir` самого LittleChrome (по точному CityHash64 v1.0.3,
/// никогда не затрагивая системный Firefox).
fn heal_pending_service_updates(runtime_dir: &Path, logger: &Logger) {
    #[cfg(target_os = "windows")]
    {
        let raw_dir = runtime_dir.to_string_lossy().to_string();
        let heal_stamp_path = runtime_dir.join(".lc_heal_stamp");
        let mut hashes: Vec<String> = Vec::new();
        if let Ok(cached) = std::fs::read_to_string(&heal_stamp_path) {
            if cached.ends_with('\n') {
                let mut lines = cached.lines();
                if lines.next() == Some(raw_dir.as_str()) {
                    let mut saw_end = false;
                    let mut valid = true;
                    for line in lines {
                        if line == "ok" {
                            saw_end = true;
                            break;
                        }
                        if line.len() != 16 || !line.bytes().all(|b| b.is_ascii_hexdigit()) {
                            valid = false;
                            break;
                        }
                        if !hashes.contains(&line.to_string()) {
                            hashes.push(line.to_string());
                        }
                    }
                    if !valid || !saw_end || hashes.is_empty() {
                        hashes.clear();
                    }
                }
            }
        }
        if hashes.is_empty() {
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
            let mut stamp_out = format!("{raw_dir}\n");
            for h in &hashes {
                stamp_out.push_str(h);
                stamp_out.push('\n');
            }
            stamp_out.push_str("ok\n");
            let _ = std::fs::write(&heal_stamp_path, stamp_out);
        }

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

fn format_server_origin(server_bind: &str) -> String {
    let trimmed = server_bind.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        "http://127.0.0.1:8765".to_string()
    } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    }
}

fn prepare_bootstrap_js(src: &str, server_bind: &str, close_rdp_after_init: bool) -> String {
    let origin = format_server_origin(server_bind);
    let origin_js = serde_json::to_string(&origin)
        .unwrap_or_else(|_| "\"http://127.0.0.1:8765\"".to_string());
    let mut prefix = format!("globalThis.__lcServerOrigin = {origin_js};\n");
    if close_rdp_after_init {
        prefix.push_str("globalThis.__lcCloseRdpAfterInit = true;\n");
    }
    format!("{prefix}{src}")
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
        && opts.data_dir.is_none()
        && !opts.urls.is_empty()
        && is_port_open(&opts.server_bind)
        && try_handoff_urls_to_running_instance(&opts.server_bind, &opts.urls)
    {
        return;
    }

    // Если LittleChrome запущен из стороннего приложения (Discord / Telegram / Steam / чужой Job Object)
    // и ещё не отвязан — перезапускаем через Explorer COM (`IShellDispatch2::ShellExecute`),
    // чтобы процесс жил прямо под `explorer.exe`, полностью вне Job Object хост-приложения!
    if !should_skip_explorer_detach(&opts) && !win_brand::is_parent_explorer_or_self() {
        let orig_args: Vec<String> = std::env::args().skip(1).collect();
        if win_brand::detach_via_explorer_or_breakaway(&current_exe, &orig_args) {
            return;
        }
    }

    let env_data_dir = std::env::var("LITTLECHROME_DATA_DIR").ok();
    let data_dir = resolve_user_data_dir_with_override(
        &project_root,
        opts.data_dir.as_deref(),
        env_data_dir.as_deref(),
    );
    let no_os_branding = is_no_os_branding_enabled(
        opts.no_os_branding,
        std::env::var("LITTLECHROME_NO_OS_BRANDING").ok().as_deref(),
    );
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
    // и два именованных вложенных джоба CPU cap (без KILL_ON_JOB_CLOSE):
    // - `cpu_cap_job` (Parent, двухэтапный SILENT_BREAKAWAY_OK — захватывает реальный Parent при старте!)
    // - `child_cpu_cap_job` (GPU/TAB/Extension с SILENT_BREAKAWAY_OK)
    let mut browser_job = BrowserJob::new();
    let cpu_cap_job = WinCpuCapJob::new_for_parent_capture(Some(&logger));
    let child_cpu_cap_job = WinCpuCapJob::new_child_cap(Some(&logger));

    // 1. Быстрая синхронизация профиля (.lc_sync_stamp пропускает повторное чтение/запись шаблонов)
    let template_dir = project_root.join("firefox-profile");
    let profile_dir = opts
        .profile_dir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join("profile"));
    let first_run = match firefox::sync_profile(&template_dir, &profile_dir, Some(&ico_path)) {
        Ok(fr) => fr,
        Err(e) => {
            fatal_exit(Some(&logger), &e);
        }
    };

    // 1.5 Если сразу открываем веб-интерфейс хранилища, поднимаем vault-server заранее и ждём порт;
    //     при обычном запуске (`!opens_vault_tab`) сначала мгновенно стартуем `firefox.exe`,
    //     а `vault-server.exe` поднимаем сразу после, убирая его из критического пути до HWND!
    let opens_vault_tab = opts.urls.is_empty() && (first_run || opts.open_vault);
    let mut vault_child: Option<Child> = None;
    if opens_vault_tab && !opts.no_server {
        match spawn_vault_server(
            &project_root,
            &data_dir,
            &opts.server_bind,
            opts.perf_log.as_deref(),
            cpu_cap_job.name(),
            child_cpu_cap_job.name(),
            &logger,
        ) {
            Ok(child) => {
                if let Some(ref vc) = child {
                    let _ = browser_job.attach_vault(vc, !opts.keep_server);
                }
                vault_child = child;
            }
            Err(e) => logger.log(&format!("[предупреждение] {e}")),
        }
        if vault_child.is_some() && !wait_for_port(&opts.server_bind, Duration::from_secs(8)) {
            logger.log(&format!(
                "[предупреждение] vault-server не начал отвечать на {} в течение 8 секунд",
                opts.server_bind
            ));
        }
    }

    // 2. Запускаем ОРИГИНАЛЬНЫЙ подписанный `firefox.exe` (встроенный `runtime/firefox.exe` или системный)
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

    // 3. Запуск Gecko с профилем LittleChrome и локальным RDP-портом
    let rdp_port = match opts.rdp_port {
        Some(p) => p,
        None => match pick_free_port() {
            Ok(p) => p,
            Err(e) => {
                if let Some(mut vc) = vault_child {
                    let _ = vc.kill();
                }
                fatal_exit(Some(&logger), &e);
            }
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
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    apply_firefox_child_env(&mut cmd);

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

    // Привязываем дерево процессов Firefox СНАЧАЛА к `browser_job` (без SILENT_BREAKAWAY_OK —
    // отслеживает жизненный цикл всех дочерних процессов), а ЗАТЕМ к именованному `cpu_cap_job`
    // (двухэтапный SILENT_BREAKAWAY_OK: сначала захватывает реальный Gecko Parent от stub, затем
    // мгновенно включает SILENT_BREAKAWAY_OK, чтобы аудио-процессы `rdd`/`gmp`/аудио `utility` не душились!).
    let job_attached = browser_job.attach_child(&ff_child);
    if cpu_cap_job.attach_child(&ff_child) {
        logger.log(&format!(
            "[littlechrome] cpu_cap_job attached ({}), initial_rate={}, child_job={}",
            cpu_cap_job.name().unwrap_or(""),
            cpu_cap_job.initial_rate(),
            child_cpu_cap_job.name().unwrap_or("none")
        ));
    } else if cpu_cap_job.name().is_some() {
        logger.log("[предупреждение] Не удалось привязать firefox.exe к cpu_cap_job");
    }
    let parent_cap_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let parent_cap_watcher = spawn_startup_cpu_cap_watcher(
        &browser_job,
        &cpu_cap_job,
        &child_cpu_cap_job,
        ff_child.id(),
        std::sync::Arc::clone(&parent_cap_stop),
        logger.clone(),
    );
    let close_rdp_after_init = opts.rdp_port.is_none() && job_attached;

    // 3.5 При обычном запуске (`!opens_vault_tab`) запускаем `vault-server.exe` параллельно,
    //     уже после того как `firefox.exe` стартовал и создаёт своё окно!
    if !opens_vault_tab && !opts.no_server {
        match spawn_vault_server(
            &project_root,
            &data_dir,
            &opts.server_bind,
            opts.perf_log.as_deref(),
            cpu_cap_job.name(),
            child_cpu_cap_job.name(),
            &logger,
        ) {
            Ok(child) => {
                if let Some(ref vc) = child {
                    let _ = browser_job.attach_vault(vc, !opts.keep_server);
                }
                vault_child = child;
            }
            Err(e) => logger.log(&format!("[предупреждение] {e}")),
        }
    }

    // 4. Подключение расширения и parent-process runtime (ребрендинг + ОЗУ вкладок + Memory Saver)
    let extension_dir = project_root.join("extension");
    let bootstrap_path = project_root.join("firefox-profile/littlechrome-bootstrap.js");
    let bootstrap_js = std::fs::read_to_string(&bootstrap_path)
        .ok()
        .map(|src| prepare_bootstrap_js(&src, &opts.server_bind, close_rdp_after_init));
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
    let brand_no_os = no_os_branding;
    let brand_thread = std::thread::spawn(move || {
        win_brand::init_com_for_thread();
        // Очищаем устаревшие ярлыки Firefox, обновляем ярлык Меню «Пуск» с
        // PKEY_AppUserModel_ID = "LittleChrome.Browser" и синхронизируем MuiCache параллельно со стартом firefox.exe
        // (пропускаем при `--no-os-branding` / `LITTLECHROME_NO_OS_BRANDING=1` для изолированного QA!).
        if !brand_no_os {
            win_brand::remove_stale_runtime_firefox_shortcuts(&brand_root);
            win_brand::ensure_start_menu_shortcut(&exe_path, &brand_root, &brand_ico_path);
            win_brand::sync_all_muicache_names(&brand_root, &exe_path, Some(&brand_firefox_bin));
        }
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
                if !brand_no_os {
                    win_brand::sync_all_muicache_names(
                        &brand_root,
                        &exe_path,
                        Some(&brand_firefox_bin),
                    );
                }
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
    parent_cap_stop.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(h) = parent_cap_watcher {
        let _ = h.join();
    }
    let _ = ext_thread.join();

    let rdp_addr = format!("127.0.0.1:{rdp_port}");
    let post_wait_started = Instant::now();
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
                if !no_os_branding {
                    win_brand::sync_all_muicache_names(&project_root, &current_exe, Some(&firefox_bin));
                }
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
            let sleep_ms = if post_wait_started.elapsed() < Duration::from_secs(5) {
                100
            } else {
                500
            };
            std::thread::sleep(Duration::from_millis(sleep_ms));
        }
    } else {
        while is_port_open(&rdp_addr) || browser_job.active_processes() > 0 {
            let sleep_ms = if post_wait_started.elapsed() < Duration::from_secs(5) {
                100
            } else {
                500
            };
            std::thread::sleep(Duration::from_millis(sleep_ms));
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
        for cpus in [0u32, 4, 8, 12, 16, 24] {
            let rate = compute_initial_startup_cpu_rate(cpus);
            assert_eq!(
                rate, 10_000,
                "initial startup CPU rate must be 10_000 (uncapped startup), got {rate}"
            );
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                std::mem::size_of::<JobObjectCpuRateControlInformation>(),
                8
            );
            let (mm_flags, mm_packed) = build_cpu_rate_min_max_params(650);
            assert_eq!(
                mm_flags,
                win_job::JOB_OBJECT_CPU_RATE_CONTROL_ENABLE
                    | win_job::JOB_OBJECT_CPU_RATE_CONTROL_MIN_MAX_RATE
            );
            assert_eq!(mm_packed & 0xFFFF, 60); // min_rate = (650 / 4).clamp(30, 60) = 60
            assert_eq!(mm_packed >> 16, 650); // max_rate = 650

            let cpu_job = WinCpuCapJob::new(None);
            let cpus = std::thread::available_parallelism()
                .map(|n| n.get() as u32)
                .unwrap_or(4)
                .max(1);
            let expected_init = if is_strict_1pct_cpu_env() {
                85
            } else {
                compute_initial_startup_cpu_rate(cpus)
            };
            assert_eq!(cpu_job.initial_rate(), expected_init);
            assert!(
                cpu_job.name().is_some(),
                "Named Local\\LittleChromeCpuCap_<pid> job must initialize cleanly on Windows"
            );
            assert!(cpu_job
                .name()
                .unwrap()
                .starts_with("Local\\LittleChromeCpuCap_"));

            let mut rate_info = JobObjectCpuRateControlInformation {
                control_flags: 0,
                cpu_rate: 0,
            };
            let mut rate_ret_len = 0u32;
            let ok_rate = unsafe {
                win_job::QueryInformationJobObject(
                    cpu_job.handle,
                    win_job::JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                    (&mut rate_info as *mut JobObjectCpuRateControlInformation)
                        as *mut std::ffi::c_void,
                    std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                    &mut rate_ret_len,
                ) != 0
            };
            assert!(ok_rate);
            assert_ne!(
                rate_info.control_flags & win_job::JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
                0
            );
            let uses_min_max = (rate_info.control_flags
                & win_job::JOB_OBJECT_CPU_RATE_CONTROL_MIN_MAX_RATE)
                != 0;
            if uses_min_max {
                let expected_min = (expected_init / 4).clamp(30, 60);
                assert_eq!(rate_info.cpu_rate & 0xFFFF, expected_min);
                assert_eq!(rate_info.cpu_rate >> 16, expected_init.max(expected_min));
            } else {
                assert_ne!(
                    rate_info.control_flags & win_job::JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                    0
                );
                assert_eq!(rate_info.cpu_rate, expected_init);
            }

            // WinCpuCapJob MUST set JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK (never on BrowserJob::handle!)
            let mut ext_info = JobObjectExtendedLimitInformation::default();
            let mut ret_len = 0u32;
            let ok = unsafe {
                win_job::QueryInformationJobObject(
                    cpu_job.handle,
                    win_job::JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&mut ext_info as *mut JobObjectExtendedLimitInformation)
                        as *mut std::ffi::c_void,
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                    &mut ret_len,
                ) != 0
            };
            assert!(ok);
            assert_ne!(
                ext_info.basic_limit_information.limit_flags
                    & win_job::JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
                0,
                "WinCpuCapJob must set JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK"
            );
            assert_eq!(
                ext_info.basic_limit_information.limit_flags
                    & win_job::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                0,
                "WinCpuCapJob must NEVER set KILL_ON_JOB_CLOSE"
            );
        }
    }

    #[test]
    fn test_qa_isolation_cli_flags_data_dir_no_detach_and_no_os_branding() {
        let root = Path::new(r"C:\FakeRepo");
        let opts = parse_cli_from(
            [
                "--data-dir",
                r"C:\Temp\lc_qa_1\data",
                "--profile",
                r"C:\Temp\lc_qa_1\profile",
                "--no-detach",
                "--no-os-branding",
                "https://example.com",
            ],
            "127.0.0.1:8765".to_string(),
            None,
        );
        assert_eq!(opts.data_dir.as_deref(), Some(r"C:\Temp\lc_qa_1\data"));
        assert_eq!(opts.profile_dir.as_deref(), Some(r"C:\Temp\lc_qa_1\profile"));
        assert!(opts.no_detach);
        assert!(!opts.detached);
        assert!(opts.no_os_branding);
        assert!(should_skip_explorer_detach(&opts));
        assert!(is_no_os_branding_enabled(opts.no_os_branding, None));
        assert_eq!(
            resolve_user_data_dir_with_override(
                root,
                opts.data_dir.as_deref(),
                Some(r"C:\Temp\env_data"),
            ),
            PathBuf::from(r"C:\Temp\lc_qa_1\data")
        );

        // --lc-detached also skips Explorer detach; LITTLECHROME_DATA_DIR & LITTLECHROME_NO_OS_BRANDING=1 act as fallbacks
        let opts_env = parse_cli_from(
            ["--lc-detached"],
            "127.0.0.1:18765".to_string(),
            None,
        );
        assert!(opts_env.detached);
        assert!(!opts_env.no_detach);
        assert!(!opts_env.no_os_branding);
        assert!(should_skip_explorer_detach(&opts_env));
        assert!(is_no_os_branding_enabled(opts_env.no_os_branding, Some("1")));
        assert!(is_no_os_branding_enabled(false, Some("true")));
        assert!(!is_no_os_branding_enabled(false, Some("0")));
        assert!(!is_no_os_branding_enabled(false, None));
        assert_eq!(
            resolve_user_data_dir_with_override(
                root,
                opts_env.data_dir.as_deref(),
                Some(r"C:\Temp\env_data"),
            ),
            PathBuf::from(r"C:\Temp\env_data")
        );

        // Default without overrides falls back to <root>/data (when .installed absent)
        let default_opts = parse_cli_from(
            Vec::<String>::new(),
            "127.0.0.1:8765".to_string(),
            None,
        );
        assert!(!should_skip_explorer_detach(&default_opts));
        assert_eq!(
            resolve_user_data_dir_with_override(root, None, None),
            root.join("data")
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_browser_job_tracks_grandchildren_while_cpu_cap_job_silent_breaks_away() {
        let mut browser_job = BrowserJob::new();
        let cpu_cap_job = WinCpuCapJob::new(None);
        const DETACHED_PROCESS: u32 = 0x0000_0008;

        // Parent cmd.exe spawns child sort.exe (which blocks reading piped stdin).
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/C", "sort.exe"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut parent = spawn_with_optional_breakaway(&mut cmd, DETACHED_PROCESS).unwrap();

        // Attach BrowserJob FIRST (no SILENT_BREAKAWAY_OK), then WinCpuCapJob SECOND (with SILENT_BREAKAWAY_OK)
        assert!(browser_job.attach_child(&parent));
        assert!(cpu_cap_job.attach_child(&parent));

        let deadline = Instant::now() + Duration::from_secs(3);
        while browser_job.active_processes() < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }

        assert!(
            browser_job.active_processes() >= 2,
            "BrowserJob (without SILENT_BREAKAWAY_OK) must track parent + child processes, got {}",
            browser_job.active_processes()
        );
        assert_eq!(
            cpu_cap_job.active_processes(),
            1,
            "WinCpuCapJob (with SILENT_BREAKAWAY_OK attached after BrowserJob) must hold ONLY parent, letting children break away"
        );

        drop(parent.stdin.take());
        let _ = parent.kill();
        let _ = parent.wait();
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn test_parent_cpu_cap_watcher_helpers_attach_and_filter_contentproc() {
        use std::process::Stdio;
        let parent_cmd: Vec<u16> = r#""C:\runtime\firefox.exe" -profile data -no-remote"#
            .encode_utf16()
            .collect();
        let child_cmd: Vec<u16> = r#""C:\runtime\firefox.exe" -contentproc --channel=1 -parentBuildID 1 rdd"#
            .encode_utf16()
            .collect();
        assert!(!contains_utf16_ascii_ci(&parent_cmd, b"-contentproc"));
        assert!(contains_utf16_ascii_ci(&child_cmd, b"-contentproc"));

        let mut browser_job = BrowserJob::new();
        let cpu_cap_job = WinCpuCapJob::new(None);
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/C", "more"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn dummy cmd");
        let pid = child.id();

        assert!(browser_job.attach_child(&child));
        let pids = query_job_pids(browser_job.handle);
        assert!(pids.contains(&pid));
        assert!(is_firefox_parent_cmdline(pid));
        assert_eq!(cpu_cap_job.active_processes(), 0);
        assert!(assign_pid_to_job_handle(cpu_cap_job.handle, pid));
        // Second call hits IsProcessInJob fast-path cleanly
        assert!(assign_pid_to_job_handle(cpu_cap_job.handle, pid));
        assert_eq!(cpu_cap_job.active_processes(), 1);

        drop(child.stdin.take());
        let _ = child.kill();
        let _ = child.wait();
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
        assert!(cfg_text.contains("defaultPref(\"datareporting.healthreport.uploadEnabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"datareporting.usage.uploadEnabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"datareporting.policy.dataSubmissionEnabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"datareporting.policy.dataSubmissionPolicyBypassNotification\", true);"));
        assert!(cfg_text.contains("lockPref(\"telemetry.fog.init_on_shutdown\", false);"));
        assert!(!cfg_text.contains("defaultPref(\"telemetry.fog.init_on_shutdown\""));
        assert!(cfg_text.contains("defaultPref(\"toolkit.telemetry.enabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"toolkit.telemetry.unified\", false);"));
        assert!(cfg_text.contains("defaultPref(\"toolkit.telemetry.shutdownPingSender.enabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"app.normandy.enabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"app.shield.optoutstudies.enabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"nimbus.rollouts.enabled\", false);"));
        assert!(cfg_text.contains("lockPref(\"app.update.auto\", false);"));
        assert!(cfg_text.contains("lockPref(\"app.update.url\", \"\");"));
        assert!(cfg_text.contains("defaultPref(\"app.update.url.manual\", \"\");"));
        assert!(cfg_text.contains("defaultPref(\"app.update.url.details\", \"\");"));
        assert!(cfg_text.contains("defaultPref(\"app.update.background.enabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"app.update.background.scheduling.enabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"app.update.background.messaging.targeting.snapshot.intervalSec\", 2147483);"));
        assert!(!cfg_text.contains("intervalSec\", 0)"));
        assert!(cfg_text.contains("defaultPref(\"browser.newtabpage.ping.enabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"browser.newtabpage.activity-stream.newtabWallpapers.enabled\", false);"));
        assert!(cfg_text.contains("defaultPref(\"browser.newtabpage.activity-stream.newtabWallpapers.customWallpaper.enabled\", false);"));

        let mut probe_cmd = Command::new("firefox.exe");
        apply_firefox_child_env(&mut probe_cmd);
        let envs: std::collections::HashMap<String, String> = probe_cmd
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        assert_eq!(envs.get("MOZ_ALLOW_DOWNGRADE").map(String::as_str), Some("1"));
        assert_eq!(envs.get("MOZ_CRASHREPORTER_DISABLE").map(String::as_str), Some("1"));
        assert_eq!(envs.get("MOZ_CRASHREPORTER_NO_REPORT").map(String::as_str), Some("1"));
        assert_eq!(envs.get("MOZ_DISABLE_CONTENT_SANDBOX_TELEMETRY").map(String::as_str), Some("1"));
        assert_eq!(envs.get("MOZ_REMOTE_SETTINGS_DISABLED").map(String::as_str), Some("1"));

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
        assert_eq!(APP_VERSION, "2.0.0");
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

    #[test]
    fn test_prepare_bootstrap_js_injects_server_origin_and_rdp_flag() {
        let custom = prepare_bootstrap_js("console.log(1);", "127.0.0.1:18765", true);
        assert!(custom.starts_with(
            "globalThis.__lcServerOrigin = \"http://127.0.0.1:18765\";\nglobalThis.__lcCloseRdpAfterInit = true;\nconsole.log(1);"
        ));

        let no_rdp = prepare_bootstrap_js("console.log(2);", "127.0.0.1:9000/", false);
        assert_eq!(
            no_rdp,
            "globalThis.__lcServerOrigin = \"http://127.0.0.1:9000\";\nconsole.log(2);"
        );

        let fallback = prepare_bootstrap_js("x();", "   ", false);
        assert_eq!(
            fallback,
            "globalThis.__lcServerOrigin = \"http://127.0.0.1:8765\";\nx();"
        );

        // Special characters in bind string must be JSON/JS-escaped cleanly
        let escaped = prepare_bootstrap_js("x();", "127.0.0.1:8765\";alert(1)//", false);
        assert!(escaped.contains("\\\""));
        assert!(!escaped.contains("8765\";alert"));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_two_stage_parent_capture_and_child_cap_job() {
        let parent_cap = WinCpuCapJob::new_for_parent_capture(None);
        let child_cap = WinCpuCapJob::new_child_cap(None);
        assert!(parent_cap.name().unwrap().starts_with("Local\\LittleChromeCpuCap_"));
        assert!(child_cap
            .name()
            .unwrap()
            .starts_with("Local\\LittleChromeChildCpuCap_"));
        let expected_parent = if is_strict_1pct_cpu_env() { 30 } else { 10_000 };
        let expected_child = if is_strict_1pct_cpu_env() { 30 } else { 10_000 };
        assert_eq!(parent_cap.initial_rate(), expected_parent);
        assert_eq!(child_cap.initial_rate(), expected_child);

        let mut rate_info = JobObjectCpuRateControlInformation {
            control_flags: 0,
            cpu_rate: 0,
        };
        let mut rate_ret = 0u32;
        assert_ne!(
            unsafe {
                win_job::QueryInformationJobObject(
                    parent_cap.handle,
                    win_job::JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                    (&mut rate_info as *mut JobObjectCpuRateControlInformation)
                        as *mut std::ffi::c_void,
                    std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                    &mut rate_ret,
                )
            },
            0
        );
        if (rate_info.control_flags & win_job::JOB_OBJECT_CPU_RATE_CONTROL_MIN_MAX_RATE) != 0 {
            let expected_min = (expected_parent / 4).clamp(30, 60);
            assert_eq!(rate_info.cpu_rate & 0xFFFF, expected_min);
            assert_eq!(rate_info.cpu_rate >> 16, expected_parent.max(expected_min));
        }

        let mut child_rate_info = JobObjectCpuRateControlInformation {
            control_flags: 0,
            cpu_rate: 0,
        };
        let mut child_rate_ret = 0u32;
        assert_ne!(
            unsafe {
                win_job::QueryInformationJobObject(
                    child_cap.handle,
                    win_job::JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                    (&mut child_rate_info as *mut JobObjectCpuRateControlInformation)
                        as *mut std::ffi::c_void,
                    std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                    &mut child_rate_ret,
                )
            },
            0
        );
        if (child_rate_info.control_flags & win_job::JOB_OBJECT_CPU_RATE_CONTROL_MIN_MAX_RATE) != 0 {
            let expected_min = (expected_child / 4).clamp(30, 60);
            assert_eq!(child_rate_info.cpu_rate & 0xFFFF, expected_min);
            assert_eq!(
                child_rate_info.cpu_rate >> 16,
                expected_child.max(expected_min)
            );
        } else {
            assert_ne!(
                child_rate_info.control_flags & win_job::JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                0
            );
            assert_eq!(child_rate_info.cpu_rate, expected_child);
        }

        // Stage 1: parent_cap starts with limit_flags = 0 (inherits into real Gecko Parent from stub)
        let mut ext = JobObjectExtendedLimitInformation::default();
        let mut ret = 0u32;
        assert_ne!(
            unsafe {
                win_job::QueryInformationJobObject(
                    parent_cap.handle,
                    win_job::JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&mut ext as *mut JobObjectExtendedLimitInformation) as *mut std::ffi::c_void,
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                    &mut ret,
                )
            },
            0
        );
        assert_eq!(
            ext.basic_limit_information.limit_flags & win_job::JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
            0
        );
        // Stage 2: flipping SILENT_BREAKAWAY_OK succeeds without KILL_ON_JOB_CLOSE
        assert!(parent_cap.enable_silent_breakaway());
        assert_ne!(
            unsafe {
                win_job::QueryInformationJobObject(
                    parent_cap.handle,
                    win_job::JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&mut ext as *mut JobObjectExtendedLimitInformation) as *mut std::ffi::c_void,
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                    &mut ret,
                )
            },
            0
        );
        assert_ne!(
            ext.basic_limit_information.limit_flags & win_job::JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
            0
        );
        assert_eq!(
            ext.basic_limit_information.limit_flags & win_job::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            0
        );

        // Startup child command-line filter must allow gpu/tab/extension and reject rdd/gmplugin/socket/utility
        let to_u16 = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert!(is_eligible_startup_child_cmdline(&to_u16(
            "firefox.exe -contentproc --channel=1 gpu"
        )));
        assert!(is_eligible_startup_child_cmdline(&to_u16(
            "firefox.exe -contentproc --channel=2 tab"
        )));
        assert!(!is_eligible_startup_child_cmdline(&to_u16(
            "firefox.exe -contentproc --channel=3 rdd"
        )));
        assert!(!is_eligible_startup_child_cmdline(&to_u16(
            "firefox.exe -contentproc --channel=4 gmplugin"
        )));
        assert!(!is_eligible_startup_child_cmdline(&to_u16(
            "firefox.exe -contentproc --channel=5 socket"
        )));
        assert!(!is_eligible_startup_child_cmdline(&to_u16(
            "firefox.exe -contentproc --channel=6 utility"
        )));
        assert!(!is_eligible_startup_child_cmdline(&to_u16(
            "firefox.exe -profile C:\\tmp"
        )));
    }
}
