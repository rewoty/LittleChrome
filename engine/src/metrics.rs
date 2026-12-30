//! Точные системные метрики памяти процессов Windows (Private Working Set = Диспетчер задач).

use serde::Serialize;

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct ProcessMemoryMetrics {
    pub private_ws_bytes: u64,
    pub working_set_bytes: u64,
    pub commit_bytes: u64,
    pub page_fault_count: u32,
    pub cpu_time_100ns: u64,
}

/// Win32 `PROCESS_MEMORY_COUNTERS_EX2` (96 байт на x64).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcessMemoryCountersEx2 {
    pub cb: u32,
    pub page_fault_count: u32,
    pub peak_working_set_size: usize,
    pub working_set_size: usize,
    pub quota_peak_paged_pool_usage: usize,
    pub quota_paged_pool_usage: usize,
    pub quota_peak_non_paged_pool_usage: usize,
    pub quota_non_paged_pool_usage: usize,
    pub pagefile_usage: usize,
    pub peak_pagefile_usage: usize,
    pub private_usage: usize,
    pub private_working_set_size: usize,
    pub shared_commit_usage: u64,
}

/// Win32 `PROCESS_MEMORY_COUNTERS_EX` (80 байт на x64) — базовый фоллбэк.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ProcessMemoryCountersEx {
    pub cb: u32,
    pub page_fault_count: u32,
    pub peak_working_set_size: usize,
    pub working_set_size: usize,
    pub quota_peak_paged_pool_usage: usize,
    pub quota_paged_pool_usage: usize,
    pub quota_peak_non_paged_pool_usage: usize,
    pub quota_non_paged_pool_usage: usize,
    pub pagefile_usage: usize,
    pub peak_pagefile_usage: usize,
    pub private_usage: usize,
}

/// NT `VM_COUNTERS_EX2` для `NtQueryInformationProcess(ProcessVmCounters = 3)` (112 байт на x64).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct VmCountersEx2 {
    pub peak_virtual_size: usize,
    pub virtual_size: usize,
    pub page_fault_count: u32,
    pub peak_working_set_size: usize,
    pub working_set_size: usize,
    pub quota_peak_paged_pool_usage: usize,
    pub quota_paged_pool_usage: usize,
    pub quota_peak_non_paged_pool_usage: usize,
    pub quota_non_paged_pool_usage: usize,
    pub pagefile_usage: usize,
    pub peak_pagefile_usage: usize,
    pub private_usage: usize,
    pub private_working_set_size: usize,
    pub shared_commit_usage: u64,
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::{
        ProcessMemoryCountersEx, ProcessMemoryCountersEx2, ProcessMemoryMetrics, VmCountersEx2,
    };
    use std::ffi::c_void;
    use std::sync::OnceLock;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const PROCESS_VM_COUNTERS: u32 = 3;

    pub(crate) type NtQueryInformationProcessFn = unsafe extern "system" fn(
        process_handle: *mut c_void,
        process_information_class: u32,
        process_information: *mut c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> i32;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[inline]
    fn filetime_to_u64(ft: FileTime) -> u64 {
        ((ft.high as u64) << 32) | (ft.low as u64)
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetModuleHandleA(module_name: *const i8) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, proc_name: *const i8) -> *const c_void;
        fn K32GetProcessMemoryInfo(h_proc: *mut c_void, pmc: *mut c_void, cb: u32) -> i32;
        fn GetProcessTimes(
            h_proc: *mut c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }

    static NT_QUERY_INFO_PROC: OnceLock<Option<NtQueryInformationProcessFn>> = OnceLock::new();

    pub(crate) fn get_nt_query_information_process() -> Option<NtQueryInformationProcessFn> {
        *NT_QUERY_INFO_PROC.get_or_init(|| unsafe {
            let hmod = GetModuleHandleA(b"ntdll.dll\0".as_ptr() as *const i8);
            if hmod.is_null() {
                return None;
            }
            let addr = GetProcAddress(
                hmod,
                b"NtQueryInformationProcess\0".as_ptr() as *const i8,
            );
            if addr.is_null() {
                return None;
            }
            Some(std::mem::transmute::<*const c_void, NtQueryInformationProcessFn>(addr))
        })
    }

    /// Читает суммарное CPU-время процесса (Kernel + User, 100 нс) по уже открытому дескриптору
    /// (`PROCESS_QUERY_LIMITED_INFORMATION`) без лишних OpenProcess/CloseHandle.
    #[inline]
    unsafe fn read_cpu_time_by_handle(h_proc: *mut c_void) -> u64 {
        let mut creation = FileTime::default();
        let mut exit = FileTime::default();
        let mut kernel = FileTime::default();
        let mut user = FileTime::default();
        if GetProcessTimes(h_proc, &mut creation, &mut exit, &mut kernel, &mut user) != 0 {
            filetime_to_u64(kernel).saturating_add(filetime_to_u64(user))
        } else {
            0
        }
    }

    /// Читает точные метрики памяти процесса по уже открытому дескриптору
    /// (достаточно `PROCESS_QUERY_LIMITED_INFORMATION`).
    pub(crate) unsafe fn read_process_memory_by_handle(
        h_proc: *mut c_void,
    ) -> Option<ProcessMemoryMetrics> {
        if h_proc.is_null() {
            return None;
        }

        // 1. Основной путь: K32GetProcessMemoryInfo с PROCESS_MEMORY_COUNTERS_EX2 (Windows 10/11)
        let mut pmc2 = ProcessMemoryCountersEx2 {
            cb: std::mem::size_of::<ProcessMemoryCountersEx2>() as u32,
            ..Default::default()
        };
        if K32GetProcessMemoryInfo(
            h_proc,
            (&mut pmc2 as *mut ProcessMemoryCountersEx2) as *mut c_void,
            pmc2.cb,
        ) != 0
            && (pmc2.private_working_set_size > 0 || pmc2.working_set_size == 0)
        {
            return Some(ProcessMemoryMetrics {
                private_ws_bytes: pmc2.private_working_set_size as u64,
                working_set_bytes: pmc2.working_set_size as u64,
                commit_bytes: pmc2.private_usage as u64,
                page_fault_count: pmc2.page_fault_count,
                cpu_time_100ns: read_cpu_time_by_handle(h_proc),
            });
        }

        // 2. Фоллбэк 1: NtQueryInformationProcess(ProcessVmCounters = 3 -> VM_COUNTERS_EX2)
        if let Some(nt_query) = get_nt_query_information_process() {
            let mut vm2 = VmCountersEx2::default();
            let mut ret_len: u32 = 0;
            let status = nt_query(
                h_proc,
                PROCESS_VM_COUNTERS,
                (&mut vm2 as *mut VmCountersEx2) as *mut c_void,
                std::mem::size_of::<VmCountersEx2>() as u32,
                &mut ret_len,
            );
            if status >= 0 && ret_len as usize >= std::mem::size_of::<VmCountersEx2>() {
                return Some(ProcessMemoryMetrics {
                    private_ws_bytes: vm2.private_working_set_size as u64,
                    working_set_bytes: vm2.working_set_size as u64,
                    commit_bytes: vm2.private_usage as u64,
                    page_fault_count: vm2.page_fault_count,
                    cpu_time_100ns: read_cpu_time_by_handle(h_proc),
                });
            }
        }

        // 3. Фоллбэк 2: базовый K32GetProcessMemoryInfo (PROCESS_MEMORY_COUNTERS_EX)
        let mut pmc = ProcessMemoryCountersEx {
            cb: std::mem::size_of::<ProcessMemoryCountersEx>() as u32,
            ..Default::default()
        };
        if K32GetProcessMemoryInfo(
            h_proc,
            (&mut pmc as *mut ProcessMemoryCountersEx) as *mut c_void,
            pmc.cb,
        ) != 0
        {
            return Some(ProcessMemoryMetrics {
                private_ws_bytes: pmc.working_set_size as u64,
                working_set_bytes: pmc.working_set_size as u64,
                commit_bytes: pmc.private_usage as u64,
                page_fault_count: pmc.page_fault_count,
                cpu_time_100ns: read_cpu_time_by_handle(h_proc),
            });
        }

        None
    }

    pub fn read_process_memory(pid: u32) -> Option<ProcessMemoryMetrics> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let res = read_process_memory_by_handle(h);
            CloseHandle(h);
            res
        }
    }

    pub fn read_current_process_memory() -> Option<ProcessMemoryMetrics> {
        unsafe { read_process_memory_by_handle(GetCurrentProcess()) }
    }

    /// Читает суммарное процессорное время процесса (Kernel + User) в единицах 100 нс (`GetProcessTimes`).
    pub fn read_process_cpu_time_100ns(pid: u32) -> Option<u64> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut creation = FileTime::default();
            let mut exit = FileTime::default();
            let mut kernel = FileTime::default();
            let mut user = FileTime::default();
            let ok = GetProcessTimes(h, &mut creation, &mut exit, &mut kernel, &mut user) != 0;
            CloseHandle(h);
            if ok {
                Some(filetime_to_u64(kernel).saturating_add(filetime_to_u64(user)))
            } else {
                None
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) use win_impl::{
    get_nt_query_information_process, read_process_memory_by_handle, NtQueryInformationProcessFn,
};

/// Читает метрики памяти указанного процесса по PID.
pub fn read_process_memory(pid: u32) -> Option<ProcessMemoryMetrics> {
    #[cfg(target_os = "windows")]
    {
        win_impl::read_process_memory(pid)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
        None
    }
}

/// Читает метрики памяти текущего процесса (используется для самодиагностики и тестов).
pub fn read_current_process_memory() -> Option<ProcessMemoryMetrics> {
    #[cfg(target_os = "windows")]
    {
        win_impl::read_current_process_memory()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Читает суммарное CPU-время процесса (Kernel + User, тики по 100 нс) для тестового профилировщика 250 мс.
pub fn read_process_cpu_time_100ns(pid: u32) -> Option<u64> {
    #[cfg(target_os = "windows")]
    {
        win_impl::read_process_cpu_time_100ns(pid)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_process_memory_counters_ex2_size() {
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(std::mem::size_of::<ProcessMemoryCountersEx2>(), 96);
            assert_eq!(std::mem::size_of::<ProcessMemoryCountersEx>(), 80);
            assert_eq!(std::mem::size_of::<VmCountersEx2>(), 112);
        }
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_read_current_process_private_ws() {
        let cur = read_current_process_memory().expect("current process memory must be readable");
        assert!(cur.private_ws_bytes > 0, "private_ws_bytes must be > 0");
        assert!(cur.working_set_bytes > 0, "working_set_bytes must be > 0");
        assert!(cur.commit_bytes > 0, "commit_bytes must be > 0");

        let by_pid = read_process_memory(std::process::id())
            .expect("current PID memory must be readable");
        assert!(by_pid.private_ws_bytes > 0);
        assert!(
            read_process_cpu_time_100ns(std::process::id()).is_some(),
            "current PID CPU time must be readable"
        );
    }
}
