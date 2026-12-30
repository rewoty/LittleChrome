//! Black-box acceptance & regression tests for R1 (foreground responsiveness / uncapped CPU),
//! R3 (restore-from-minimized FPS & job-object recovery), and R6 (uncapped startup CPU).

#[cfg(windows)]
mod windows_r1_r3 {
    use littlechrome_engine::{BrowserContext, MemoryGovernor, PurgeMode};
    use std::ffi::c_void;
    use std::sync::Mutex;
    use std::time::Duration;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    const JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION: u32 = 15;
    const JOB_OBJECT_CPU_RATE_CONTROL_ENABLE: u32 = 0x0000_0001;
    const JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP: u32 = 0x0000_0004;
    const CPU_RATE_UNCAPPED: u32 = 10_000;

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

    struct ScopedJobPair {
        parent_handle: *mut c_void,
        child_handle: *mut c_void,
    }

    impl ScopedJobPair {
        fn create(tag: &str) -> Self {
            let pid = std::process::id();
            let parent_name = format!("Local\\LcSpecTestParent_{pid}_{tag}");
            let child_name = format!("Local\\LcSpecTestChild_{pid}_{tag}");

            let p_wide: Vec<u16> = parent_name.encode_utf16().chain(std::iter::once(0)).collect();
            let c_wide: Vec<u16> = child_name.encode_utf16().chain(std::iter::once(0)).collect();
            let parent_handle = unsafe { CreateJobObjectW(std::ptr::null_mut(), p_wide.as_ptr()) };
            let child_handle = unsafe { CreateJobObjectW(std::ptr::null_mut(), c_wide.as_ptr()) };
            assert!(!parent_handle.is_null(), "CreateJobObjectW(parent) failed");
            assert!(!child_handle.is_null(), "CreateJobObjectW(child) failed");

            unsafe {
                std::env::set_var("LITTLECHROME_CPU_CAP_JOB", &parent_name);
                std::env::set_var("LITTLECHROME_CHILD_CPU_CAP_JOB", &child_name);
                std::env::remove_var("LITTLECHROME_STRICT_1PCT_CPU");
            }

            Self {
                parent_handle,
                child_handle,
            }
        }

        fn query(handle: *mut c_void) -> JobObjectCpuRateControlInformation {
            let mut info = JobObjectCpuRateControlInformation {
                control_flags: 0,
                cpu_rate: 0,
            };
            let mut ret_len = 0u32;
            let ok = unsafe {
                QueryInformationJobObject(
                    handle,
                    JOB_OBJECT_CPU_RATE_CONTROL_INFORMATION,
                    (&mut info as *mut JobObjectCpuRateControlInformation).cast::<c_void>(),
                    std::mem::size_of::<JobObjectCpuRateControlInformation>() as u32,
                    &mut ret_len,
                )
            };
            assert_ne!(ok, 0, "QueryInformationJobObject failed");
            info
        }

        fn assert_uncapped(handle: *mut c_void, label: &str) {
            let info = Self::query(handle);
            let enabled = (info.control_flags & JOB_OBJECT_CPU_RATE_CONTROL_ENABLE) != 0;
            let hard_cap = (info.control_flags & JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP) != 0;
            assert!(
                !enabled || info.cpu_rate >= CPU_RATE_UNCAPPED,
                "{label} must be uncapped (>= {CPU_RATE_UNCAPPED} or disabled) in foreground/audible state, got flags=0x{:x}, hard_cap={}, cpu_rate={}",
                info.control_flags,
                hard_cap,
                info.cpu_rate
            );
        }
    }

    impl Drop for ScopedJobPair {
        fn drop(&mut self) {
            unsafe {
                std::env::remove_var("LITTLECHROME_CPU_CAP_JOB");
                std::env::remove_var("LITTLECHROME_CHILD_CPU_CAP_JOB");
                CloseHandle(self.parent_handle);
                CloseHandle(self.child_handle);
            }
        }
    }

    #[test]
    fn r1_r6_foreground_and_startup_jobs_stay_uncapped() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let jobs = ScopedJobPair::create("fg_uncapped");
        let gov = MemoryGovernor::new();

        // t=0 startup must not throttle Parent or Child jobs (R6)
        ScopedJobPair::assert_uncapped(jobs.parent_handle, "startup parent_job");
        ScopedJobPair::assert_uncapped(jobs.child_handle, "startup child_job");
        assert!(!gov.is_cpu_throttled_foreground());

        let scenarios = [
            (
                "active_input",
                BrowserContext {
                    parent_pid: Some(std::process::id()),
                    active_tab_pid: Some(9001),
                    focused: true,
                    minimized: false,
                    user_idle_ms: Some(100),
                    ..Default::default()
                },
            ),
            (
                "audible_after_mouse_idle",
                BrowserContext {
                    parent_pid: Some(std::process::id()),
                    active_tab_pid: Some(9002),
                    audible_pids: vec![9001],
                    focused: true,
                    minimized: false,
                    user_idle_ms: Some(15_000),
                    ..Default::default()
                },
            ),
            (
                "active_video_idle_mouse",
                BrowserContext {
                    parent_pid: Some(std::process::id()),
                    active_tab_pid: Some(9001),
                    focused: true,
                    minimized: false,
                    has_active_video: true,
                    user_idle_ms: Some(10_000),
                    ..Default::default()
                },
            ),
            (
                "settled_idle_foreground",
                BrowserContext {
                    parent_pid: Some(std::process::id()),
                    active_tab_pid: Some(9001),
                    focused: true,
                    minimized: false,
                    user_idle_ms: Some(60_000),
                    ..Default::default()
                },
            ),
            (
                "unfocused_visible_foreground",
                BrowserContext {
                    parent_pid: Some(std::process::id()),
                    active_tab_pid: Some(9001),
                    focused: false,
                    minimized: false,
                    user_idle_ms: Some(20_000),
                    ..Default::default()
                },
            ),
        ];

        for (name, ctx) in scenarios {
            gov.update_context(ctx);
            gov.notify_open_url_command();
            let report = gov.tick();
            ScopedJobPair::assert_uncapped(jobs.parent_handle, &format!("{name} parent_job"));
            ScopedJobPair::assert_uncapped(jobs.child_handle, &format!("{name} child_job"));
            assert!(
                !gov.is_cpu_throttled_foreground(),
                "{name}: foreground governor reported throttled"
            );
            assert!(
                !report.cpu_cap_active || report.cpu_cap_rate_pct >= 100.0,
                "{name}: tick reported foreground cpu_cap_active={} rate_pct={}",
                report.cpu_cap_active,
                report.cpu_cap_rate_pct
            );
        }
    }

    #[test]
    fn r1_minimized_with_audible_keeps_parent_uncapped() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let jobs = ScopedJobPair::create("min_audible");
        let gov = MemoryGovernor::new();

        gov.update_context(BrowserContext {
            parent_pid: Some(std::process::id()),
            active_tab_pid: Some(9001),
            audible_pids: vec![9001],
            focused: false,
            minimized: true,
            user_idle_ms: Some(15_000),
            ..Default::default()
        });

        std::thread::sleep(Duration::from_millis(2100));
        let _ = gov.tick();

        ScopedJobPair::assert_uncapped(jobs.parent_handle, "minimized_audible parent_job");
    }

    #[test]
    fn r3_restore_from_minimized_immediately_uncaps_cpu_jobs() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let jobs = ScopedJobPair::create("restore_uncap");
        let gov = MemoryGovernor::new();

        // Enter silent minimize past settle hysteresis
        gov.update_context(BrowserContext {
            parent_pid: Some(std::process::id()),
            focused: false,
            minimized: true,
            audible_pids: Vec::new(),
            ..Default::default()
        });
        std::thread::sleep(Duration::from_millis(2200));
        let _ = gov.tick();

        // Restore window + TrayRestore purge must immediately restore uncapped foreground CPU
        gov.update_context(BrowserContext {
            parent_pid: Some(std::process::id()),
            active_tab_pid: Some(9001),
            focused: true,
            minimized: false,
            just_restored: true,
            user_idle_ms: Some(0),
            ..Default::default()
        });
        let _ = gov.purge_with_mode(PurgeMode::TrayRestore, &[]);
        let _ = gov.tick();

        ScopedJobPair::assert_uncapped(jobs.parent_handle, "restored parent_job");
        ScopedJobPair::assert_uncapped(jobs.child_handle, "restored child_job");
        assert!(!gov.is_cpu_throttled_foreground());
    }

    #[test]
    fn r1_foreground_media_and_active_input_block_trim_and_keep_5s_grace() {
        use littlechrome_engine::governor::ACTIVE_INPUT_GRACE_MS;

        assert_eq!(ACTIVE_INPUT_GRACE_MS, 5_000);

        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let jobs = ScopedJobPair::create("fg_pulse_guard");
        let gov = MemoryGovernor::new();

        let protected_cases = [
            (
                "has_active_video",
                BrowserContext {
                    parent_pid: Some(std::process::id()),
                    active_tab_pid: Some(9001),
                    focused: true,
                    minimized: false,
                    has_active_video: true,
                    user_idle_ms: Some(10_000),
                    ..Default::default()
                },
            ),
            (
                "has_audible",
                BrowserContext {
                    parent_pid: Some(std::process::id()),
                    active_tab_pid: Some(9001),
                    audible_pids: vec![9001],
                    focused: true,
                    minimized: false,
                    user_idle_ms: Some(10_000),
                    ..Default::default()
                },
            ),
            (
                "user_idle_under_5s",
                BrowserContext {
                    parent_pid: Some(std::process::id()),
                    active_tab_pid: Some(9001),
                    focused: true,
                    minimized: false,
                    user_idle_ms: Some(4_500),
                    ..Default::default()
                },
            ),
        ];

        for (name, ctx) in protected_cases {
            gov.update_context(ctx.clone());
            let tick = gov.tick();
            assert_eq!(tick.trimmed_tier2, 0, "{name}: tick must not trim Tier2");
            assert_eq!(tick.trimmed_tier3, 0, "{name}: tick must not trim Tier3");
            assert_eq!(tick.trimmed_cap, 0, "{name}: tick must not trim Cap");
            assert_eq!(
                tick.trimmed_late_catchup, 0,
                "{name}: tick must not trim LateCatchup"
            );
            assert!(!gov.is_cpu_throttled_foreground());
            ScopedJobPair::assert_uncapped(jobs.parent_handle, &format!("{name} parent"));
            ScopedJobPair::assert_uncapped(jobs.child_handle, &format!("{name} child"));

            for mode in [
                PurgeMode::PostLoad,
                PurgeMode::TrayRestore,
                PurgeMode::Startup,
                PurgeMode::All,
            ] {
                let res = gov.purge_with_mode(mode, &[]);
                assert_eq!(res.trimmed, 0, "{name} {mode:?}: foreground media/input must block purge trim");
                ScopedJobPair::assert_uncapped(jobs.parent_handle, &format!("{name} {mode:?} parent"));
                ScopedJobPair::assert_uncapped(jobs.child_handle, &format!("{name} {mode:?} child"));
            }
        }
    }
}

#[test]
fn r1_r7_bootstrap_js_parses_cleanly_and_build_script_resolves_relative_gecko_dir() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .expect("engine crate should live directly under repo root");

    let bootstrap_path = repo_root.join("firefox-profile").join("littlechrome-bootstrap.js");
    assert!(bootstrap_path.is_file(), "littlechrome-bootstrap.js missing");
    let bootstrap_src =
        std::fs::read_to_string(&bootstrap_path).expect("read littlechrome-bootstrap.js");
    assert!(
        bootstrap_src.contains("loadProcessScript"),
        "expected content process script loader in littlechrome-bootstrap.js"
    );
    assert!(
        !bootstrap_src.contains("INPUT_WAKE_EVENTS")
            && !bootstrap_src.contains("onWindowInputWake"),
        "littlechrome-bootstrap.js must not reference removed INPUT_WAKE_EVENTS or onWindowInputWake (prevents unload ReferenceError)"
    );
    assert!(
        bootstrap_src.contains("isTabDragActive(win)")
            && bootstrap_src.contains("scheduleTabMemoryUpdate(lastHoveredTab, true)")
            && bootstrap_src.contains("tabMemRowCache")
            && !bootstrap_src.contains("onPreviewAbortInput"),
        "littlechrome-bootstrap.js must guard #tab-preview-panel against tab drag without suppressing warm hovers or attaching extra wheel/keydown listeners"
    );

    // Run `node --check` when Node.js is available in PATH to catch any JS syntax/template errors.
    match std::process::Command::new("node")
        .arg("--check")
        .arg(&bootstrap_path)
        .output()
    {
        Ok(out) => {
            assert!(
                out.status.success(),
                "node --check failed on littlechrome-bootstrap.js: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => panic!("failed invoking node --check: {e}"),
    }

    let build_script_path = repo_root.join("build-windows-release.ps1");
    assert!(build_script_path.is_file(), "build-windows-release.ps1 missing");
    let build_script =
        std::fs::read_to_string(&build_script_path).expect("read build-windows-release.ps1");
    assert!(
        build_script.contains("IsPathRooted($GeckoSourceDir)")
            && build_script.contains("Join-Path $root $GeckoSourceDir"),
        "build-windows-release.ps1 must resolve relative -GeckoSourceDir against $root"
    );
    assert!(
        build_script.contains("lc_gecko_preserve_"),
        "build-windows-release.ps1 must preserve GeckoSourceDir inside dist-windows before cleanup"
    );
}

#[test]
fn r3_display_fps_never_locks_refresh_driver_to_1hz() {
    use littlechrome_engine::display::{
        compute_smart_target_fps, compute_target_fps, normalize_refresh_hz,
    };

    assert_eq!(normalize_refresh_hz(0), 60);
    assert_eq!(normalize_refresh_hz(1), 60);
    assert_eq!(normalize_refresh_hz(164), 165);
    assert_eq!(normalize_refresh_hz(165), 165);

    for hz in [60u32, 120, 144, 165, 240] {
        for focused in [false, true] {
            for audible in [false, true] {
                let (fps_min, _) = compute_target_fps(hz, true, focused, audible);
                assert_ne!(
                    fps_min, 1,
                    "compute_target_fps must never return 1 Hz on minimize (hz={hz})"
                );

                let (smart_min, _) =
                    compute_smart_target_fps(hz, true, focused, audible, false, 10_000, false);
                assert_ne!(
                    smart_min, 1,
                    "compute_smart_target_fps must never return 1 Hz on minimize (hz={hz})"
                );
            }
        }

        // Focused foreground active/restored must allow full monitor Hz or native VSync (-1)
        let (fg_fps, _) = compute_target_fps(hz, false, true, false);
        assert!(
            fg_fps == -1 || fg_fps == hz as i32,
            "foreground compute_target_fps should be -1 or {hz}, got {fg_fps}"
        );

        let (smart_fg, _) = compute_smart_target_fps(hz, false, true, false, false, 0, false);
        assert!(
            smart_fg == -1 || smart_fg == hz as i32,
            "foreground active compute_smart_target_fps should be -1 or {hz}, got {smart_fg}"
        );

        // Idle calm must also never drop to 1 Hz or cause restore/cursor transition lag (< 60 Hz)
        let (smart_idle, _) =
            compute_smart_target_fps(hz, false, true, false, false, 60_000, false);
        assert!(
            smart_idle == -1 || smart_idle >= 60,
            "focused idle_calm should stay -1 or >= 60 Hz (never 1/30 Hz lag), got {smart_idle}"
        );
    }
}
