#![cfg(windows)]

use littlechrome_engine::{BrowserContext, MemoryGovernor};
use std::ffi::c_void;
use std::time::Duration;

const JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION: u32 = 15;
const JOB_OBJECT_CPU_RATE_CONTROL_ENABLE: u32 = 0x0000_0001;
const JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP: u32 = 0x0000_0004;
const JOB_OBJECT_CPU_RATE_CONTROL_MIN_MAX_RATE: u32 = 0x0000_0010;

#[repr(C)]
struct JobObjectCpuRateControlInformation {
    control_flags: u32,
    cpu_rate: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(lp_job_attributes: *mut c_void, lp_name: *const u16) -> *mut c_void;
    fn QueryInformationJobObject(
        h_job: *mut c_void,
        job_object_information_class: u32,
        lp_job_object_information: *mut c_void,
        cb_job_object_information_length: u32,
        lp_return_length: *mut u32,
    ) -> i32;
    fn CloseHandle(h_object: *mut c_void) -> i32;
}

/// Regression test for Gate 2 finding:
/// During silent minimize (`minimized = true`, `audible_pids = []`), `MemoryGovernor`
/// currently applies `JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP` at rate `15` (`0.15%` CPU)
/// to `Gecko Parent`. Because `ShowWindow(SW_RESTORE)` synchronously blocks on `Parent`'s
/// HWND thread before `EVENT_SYSTEM_MINIMIZEEND` fires, starving `Parent` under a `0.15%`
/// `HARD_CAP` stalls silent restore to `600-2045 ms` (violating `< 500 ms` Gate R3),
/// whereas `minimized_audible` (`MIN_MAX_RATE`, `min_rate >= 30`) restores in `~30 ms`.
#[test]
fn test_silent_minimize_parent_job_avoids_sub_30_hard_cap_restore_stall() {
    let job_name = format!("Local\\LittleChromeGate2Test_{}", std::process::id());
    let wide: Vec<u16> = job_name.encode_utf16().chain(std::iter::once(0)).collect();
    let h_job = unsafe { CreateJobObjectW(std::ptr::null_mut(), wide.as_ptr()) };
    assert!(!h_job.is_null(), "CreateJobObjectW failed");

    unsafe {
        std::env::set_var("LITTLECHROME_CPU_CAP_JOB", &job_name);
    }
    let gov = MemoryGovernor::new();

    gov.update_context(BrowserContext {
        parent_pid: Some(std::process::id()),
        focused: false,
        minimized: true,
        audible_pids: Vec::new(),
        ..Default::default()
    });

    // Wait past CPU_CAP_SETTLE_HYSTERESIS_SECS (2s) so tick() applies minimized Parent CPU rate.
    std::thread::sleep(Duration::from_millis(2200));
    let _ = gov.tick();

    let mut info = JobObjectCpuRateControlInformation {
        control_flags: 0,
        cpu_rate: 0,
    };
    let mut ret_len = 0u32;
    let q_ok = unsafe {
        QueryInformationJobObject(
            h_job,
            JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
            (&mut info as *mut JobObjectCpuRateControlInformation).cast::<c_void>(),
            std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
            &mut ret_len,
        )
    };
    let st = gov.status();

    unsafe {
        std::env::remove_var("LITTLECHROME_CPU_CAP_JOB");
        CloseHandle(h_job);
    }

    assert_ne!(q_ok, 0, "QueryInformationJobObject failed");
    assert_ne!(
        info.control_flags & JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
        0,
        "Parent Job CPU rate control must remain enabled"
    );

    let is_hard_cap = (info.control_flags & JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP) != 0;
    let is_min_max = (info.control_flags & JOB_OBJECT_CPU_RATE_CONTROL_MIN_MAX_RATE) != 0;
    assert!(
        !(is_hard_cap && info.cpu_rate < 30),
        "Silent minimize must not starve Parent with HARD_CAP < 30 (got flags=0x{:x}, rate={}, status_raw={}, min_max={}); this stalls ShowWindow(SW_RESTORE) > 500ms",
        info.control_flags,
        info.cpu_rate,
        st.cpu_cap_rate_raw,
        is_min_max
    );
}
