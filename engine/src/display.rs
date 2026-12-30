//! Определение частоты обновления (Hz) активного монитора Windows и расчёт целевого FPS.
//!
//! Весь Win32-код изолирован за `#[cfg(windows)]`, чтобы кросс-платформенные цели
//! (включая `littlechrome-android-core`) компилировались без зависимостей от Windows API.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DisplayRefreshInfo {
    pub hz: u32,
    pub target_fps: i32,
    pub power_mode: &'static str,
}

/// Нормализует сырую частоту обновления дисплея Windows (например, `59 -> 60`, `119 -> 120`, `143 -> 144`, `164 -> 165`, `239 -> 240`).
/// Значения `0` и `1` (системный маркер «по умолчанию») приводятся к `60`, прочие — к диапазону `30..=500`.
pub fn normalize_refresh_hz(raw_hz: u32) -> u32 {
    match raw_hz {
        0 | 1 => 60,
        59 => 60,
        119 => 120,
        143 => 144,
        164 => 165,
        239 => 240,
        other => other.clamp(30, 500),
    }
}

/// Вычисляет целевой `layout.frame_rate` (`target_fps`) и режим энергосбережения (`power_mode`)
/// на основании частоты обновления активного монитора и состояния окна браузера.
/// НИКОГДА не возвращает `1` (даже при `minimized` сохраняет `-1` / Hardware DWM VSync,
/// чтобы при восстановлении окна не возникал 1-секундный застой/зум кадра).
pub fn compute_target_fps(
    monitor_hz: u32,
    minimized: bool,
    focused: bool,
    _has_audible: bool,
) -> (i32, &'static str) {
    if minimized {
        return (-1, "minimized");
    }
    let hz = if monitor_hz == 0 {
        60
    } else {
        monitor_hz.clamp(30, 500)
    } as i32;
    if !focused {
        (hz, "background")
    } else {
        (hz, "active")
    }
}

/// Вычисляет умный целевой `layout.frame_rate` с учётом родной герцовки монитора,
/// активности пользователя, навигации и воспроизведения видео (`has_active_video`):
/// - `minimized` -> `(-1, "minimized")` (никогда не ставим `1` FPS, чтобы исключить зум при восстановлении!)
/// - `focused && (navigating || has_active_video || user_idle_ms < 2_500)` -> `(hz, "active")` (полная герцовка монитора!)
/// - `!focused && has_active_video` -> `(hz.min(60), "background_media")`
/// - `!focused` -> `(hz.min(30), "background_calm")`
/// - `focused && !navigating && !has_active_video && user_idle_ms >= 2_500` ->
///   `(-1, "idle_calm")` (аппаратный DWM VSync без переключений `165 <-> 60`!)
pub fn compute_smart_target_fps(
    monitor_hz: u32,
    minimized: bool,
    focused: bool,
    _has_audible: bool,
    navigating: bool,
    user_idle_ms: u64,
    has_active_video: bool,
) -> (i32, &'static str) {
    if minimized {
        return (-1, "minimized");
    }
    let hz = if monitor_hz == 0 {
        60
    } else {
        monitor_hz.clamp(30, 500)
    } as i32;
    if !focused {
        if has_active_video {
            (hz.min(60), "background_media")
        } else {
            (hz.min(30), "background_calm")
        }
    } else if navigating || has_active_video || user_idle_ms < 2_500 {
        (hz, "active")
    } else {
        (-1, "idle_calm")
    }
}

/// Определяет частоту обновления активного монитора для указанного `parent_pid` (или любого окна Gecko при `None`).
pub fn detect_active_monitor_hz(parent_pid: Option<u32>) -> u32 {
    #[cfg(windows)]
    {
        win_impl::detect_active_monitor_hz(parent_pid)
    }
    #[cfg(not(windows))]
    {
        let _ = parent_pid;
        60
    }
}

/// Определяет `DisplayRefreshInfo` (`hz`, `target_fps`, `power_mode`) по состоянию окна браузера.
pub fn detect_display_refresh(
    parent_pid: Option<u32>,
    minimized: bool,
    focused: bool,
    has_audible: bool,
) -> DisplayRefreshInfo {
    let hz = detect_active_monitor_hz(parent_pid);
    let (target_fps, power_mode) = compute_target_fps(hz, minimized, focused, has_audible);
    DisplayRefreshInfo {
        hz,
        target_fps,
        power_mode,
    }
}

#[cfg(windows)]
mod win_impl {
    use super::normalize_refresh_hz;
    use crate::classifier::eq_ignore_ascii_case_utf16;
    use std::ffi::c_void;
    use std::sync::OnceLock;

    const GW_OWNER: u32 = 4;
    const MONITOR_DEFAULTTONEAREST: u32 = 2;
    const ENUM_CURRENT_SETTINGS: u32 = u32::MAX;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MonitorInfoExW {
        cb_size: u32,
        rc_monitor: Rect,
        rc_work: Rect,
        dw_flags: u32,
        sz_device: [u16; 32],
    }

    impl Default for MonitorInfoExW {
        fn default() -> Self {
            Self {
                cb_size: std::mem::size_of::<Self>() as u32,
                rc_monitor: Rect::default(),
                rc_work: Rect::default(),
                dw_flags: 0,
                sz_device: [0u16; 32],
            }
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DevModeW {
        dm_device_name: [u16; 32],
        dm_spec_version: u16,
        dm_driver_version: u16,
        dm_size: u16,
        dm_driver_extra: u16,
        dm_fields: u32,
        dm_union: [u8; 16],
        dm_color: i16,
        dm_duplex: i16,
        dm_y_resolution: i16,
        dm_tt_option: i16,
        dm_collate: i16,
        dm_form_name: [u16; 32],
        dm_log_pixels: u16,
        dm_bits_per_pel: u32,
        dm_pels_width: u32,
        dm_pels_height: u32,
        dm_display_flags_or_nup: u32,
        dm_display_frequency: u32,
        dm_icm_method: u32,
        dm_icm_intent: u32,
        dm_media_type: u32,
        dm_dither_type: u32,
        dm_reserved1: u32,
        dm_reserved2: u32,
        dm_panning_width: u32,
        dm_panning_height: u32,
    }

    #[repr(C, packed)]
    #[derive(Clone, Copy, Default)]
    struct UnsignedRatio {
        ui_numerator: u32,
        ui_denominator: u32,
    }

    #[repr(C, packed)]
    #[derive(Clone, Copy)]
    struct DwmTimingInfo {
        cb_size: u32,
        rate_refresh: UnsignedRatio,
        qpc_refresh_period: u64,
        rate_compose: UnsignedRatio,
        qpc_vblank: u64,
        c_refresh: u64,
        c_dx_refresh: u32,
        qpc_compose: u64,
        c_frame: u64,
        c_dx_present: u32,
        c_refresh_frame: u64,
        c_frame_submitted: u64,
        c_dx_present_submitted: u32,
        c_frame_confirmed: u64,
        c_dx_present_confirmed: u32,
        c_refresh_confirmed: u64,
        c_dx_refresh_confirmed: u32,
        c_frames_late: u64,
        c_frames_outstanding: u32,
        c_frame_displayed: u64,
        qpc_frame_displayed: u64,
        c_refresh_frame_displayed: u64,
        c_frame_complete: u64,
        qpc_frame_complete: u64,
        c_frame_pending: u64,
        qpc_frame_pending: u64,
        c_frames_displayed: u64,
        c_frames_complete: u64,
        c_frames_pending: u64,
        c_frames_available: u64,
        c_frames_dropped: u64,
        c_frames_missed: u64,
        c_refresh_next_displayed: u64,
        c_refresh_next_presented: u64,
        c_refreshes_displayed: u64,
        c_refreshes_presented: u64,
        c_refresh_started: u64,
        c_pixels_received: u64,
        c_pixels_drawn: u64,
        c_buffers_empty: u64,
    }

    type DwmGetCompositionTimingInfoFn =
        unsafe extern "system" fn(hwnd: *mut c_void, p_timing_info: *mut DwmTimingInfo) -> i32;

    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> *mut c_void;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn IsIconic(hwnd: *mut c_void) -> i32;
        fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
        fn GetWindowRect(hwnd: *mut c_void, lp_rect: *mut Rect) -> i32;
        fn EnumWindows(
            lp_enum_func: unsafe extern "system" fn(*mut c_void, isize) -> i32,
            lparam: isize,
        ) -> i32;
        fn MonitorFromWindow(hwnd: *mut c_void, dw_flags: u32) -> *mut c_void;
        fn GetMonitorInfoW(h_monitor: *mut c_void, lpmi: *mut c_void) -> i32;
        fn EnumDisplaySettingsW(
            lpsz_device_name: *const u16,
            i_mode_num: u32,
            lp_dev_mode: *mut DevModeW,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn QueryFullProcessImageNameW(
            h_proc: *mut c_void,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn LoadLibraryW(lib_file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, proc_name: *const i8) -> *const c_void;
    }

    static DWM_GET_COMPOSITION_TIMING_INFO: OnceLock<Option<DwmGetCompositionTimingInfoFn>> =
        OnceLock::new();

    fn get_dwm_timing_fn() -> Option<DwmGetCompositionTimingInfoFn> {
        *DWM_GET_COMPOSITION_TIMING_INFO.get_or_init(|| unsafe {
            let dll: [u16; 11] = [
                b'd' as u16,
                b'w' as u16,
                b'm' as u16,
                b'a' as u16,
                b'p' as u16,
                b'i' as u16,
                b'.' as u16,
                b'd' as u16,
                b'l' as u16,
                b'l' as u16,
                0,
            ];
            let hmod = LoadLibraryW(dll.as_ptr());
            if hmod.is_null() {
                return None;
            }
            let addr = GetProcAddress(
                hmod,
                b"DwmGetCompositionTimingInfo\0".as_ptr() as *const i8,
            );
            if addr.is_null() {
                return None;
            }
            Some(std::mem::transmute::<*const c_void, DwmGetCompositionTimingInfoFn>(addr))
        })
    }

    fn is_gecko_exe_pid(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut buf = [0u16; 260];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
            CloseHandle(h);
            if !ok || len == 0 {
                return false;
            }
            let slice = &buf[..(len as usize).min(buf.len())];
            let base = match slice.iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16) {
                Some(idx) => &slice[idx + 1..],
                None => slice,
            };
            eq_ignore_ascii_case_utf16(base, "firefox.exe")
                || eq_ignore_ascii_case_utf16(base, "littlechrome.exe")
                || eq_ignore_ascii_case_utf16(base, "librewolf.exe")
                || eq_ignore_ascii_case_utf16(base, "waterfox.exe")
        }
    }

    #[inline]
    fn pid_matches_target(pid: u32, parent_pid: Option<u32>) -> bool {
        if pid == 0 {
            return false;
        }
        match parent_pid.filter(|&pp| pp != 0) {
            Some(pp) => pid == pp,
            None => is_gecko_exe_pid(pid),
        }
    }

    struct EnumSearchState {
        target_parent_pid: Option<u32>,
        best_hwnd: *mut c_void,
        best_area: i64,
    }

    unsafe extern "system" fn enum_windows_cb(hwnd: *mut c_void, lparam: isize) -> i32 {
        let state = &mut *(lparam as *mut EnumSearchState);
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return 1;
        }
        if !GetWindow(hwnd, GW_OWNER).is_null() {
            return 1;
        }
        let mut rect = Rect::default();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return 1;
        }
        let width = (rect.right - rect.left) as i64;
        let height = (rect.bottom - rect.top) as i64;
        if width <= 0 || height <= 0 {
            return 1;
        }
        let area = width.saturating_mul(height);
        if area <= state.best_area {
            return 1;
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid_matches_target(pid, state.target_parent_pid) {
            state.best_area = area;
            state.best_hwnd = hwnd;
        }
        1
    }

    unsafe fn query_display_settings_hz(device_name: *const u16) -> Option<u32> {
        let mut dm: DevModeW = std::mem::zeroed();
        dm.dm_size = std::mem::size_of::<DevModeW>() as u16;
        if EnumDisplaySettingsW(device_name, ENUM_CURRENT_SETTINGS, &mut dm) != 0
            && dm.dm_display_frequency > 1
        {
            return Some(normalize_refresh_hz(dm.dm_display_frequency));
        }
        None
    }

    unsafe fn query_monitor_hz_for_hwnd(hwnd: *mut c_void) -> Option<u32> {
        if hwnd.is_null() {
            return None;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if hmon.is_null() {
            return None;
        }
        let mut mi = MonitorInfoExW::default();
        if GetMonitorInfoW(hmon, (&mut mi as *mut MonitorInfoExW) as *mut c_void) == 0 {
            return None;
        }
        query_display_settings_hz(mi.sz_device.as_ptr())
    }

    pub(crate) fn query_dwm_refresh_hz() -> Option<u32> {
        let dwm_fn = get_dwm_timing_fn()?;
        unsafe {
            let mut timing: DwmTimingInfo = std::mem::zeroed();
            timing.cb_size = std::mem::size_of::<DwmTimingInfo>() as u32;
            if dwm_fn(std::ptr::null_mut(), &mut timing) != 0 {
                return None;
            }
            let num = timing.rate_refresh.ui_numerator;
            let den = timing.rate_refresh.ui_denominator;
            if den == 0 || num <= den {
                return None;
            }
            let raw = ((num as u64 + (den as u64) / 2) / (den as u64)) as u32;
            if raw > 1 {
                Some(normalize_refresh_hz(raw))
            } else {
                None
            }
        }
    }

    pub(crate) fn detect_active_monitor_hz(parent_pid: Option<u32>) -> u32 {
        unsafe {
            let fg = GetForegroundWindow();
            if !fg.is_null() && IsWindowVisible(fg) != 0 && IsIconic(fg) == 0 {
                let mut fg_pid: u32 = 0;
                GetWindowThreadProcessId(fg, &mut fg_pid);
                if pid_matches_target(fg_pid, parent_pid) {
                    if let Some(hz) = query_monitor_hz_for_hwnd(fg) {
                        return hz;
                    }
                }
            }

            let mut search = EnumSearchState {
                target_parent_pid: parent_pid.filter(|&pp| pp != 0),
                best_hwnd: std::ptr::null_mut(),
                best_area: 0,
            };
            EnumWindows(enum_windows_cb, (&mut search as *mut EnumSearchState) as isize);
            if !search.best_hwnd.is_null() {
                if let Some(hz) = query_monitor_hz_for_hwnd(search.best_hwnd) {
                    return hz;
                }
            }

            if let Some(hz) = query_dwm_refresh_hz() {
                return hz;
            }
            if let Some(hz) = query_display_settings_hz(std::ptr::null()) {
                return hz;
            }
        }
        60
    }

    #[cfg(test)]
    pub(crate) fn win32_struct_sizes() -> (usize, usize, usize) {
        (
            std::mem::size_of::<MonitorInfoExW>(),
            std::mem::size_of::<DevModeW>(),
            std::mem::size_of::<DwmTimingInfo>(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_refresh_hz() {
        assert_eq!(normalize_refresh_hz(0), 60);
        assert_eq!(normalize_refresh_hz(1), 60);
        assert_eq!(normalize_refresh_hz(59), 60);
        assert_eq!(normalize_refresh_hz(60), 60);
        assert_eq!(normalize_refresh_hz(119), 120);
        assert_eq!(normalize_refresh_hz(120), 120);
        assert_eq!(normalize_refresh_hz(143), 144);
        assert_eq!(normalize_refresh_hz(144), 144);
        assert_eq!(normalize_refresh_hz(164), 165);
        assert_eq!(normalize_refresh_hz(165), 165);
        assert_eq!(normalize_refresh_hz(239), 240);
        assert_eq!(normalize_refresh_hz(240), 240);
        assert_eq!(normalize_refresh_hz(10), 30);
        assert_eq!(normalize_refresh_hz(75), 75);
        assert_eq!(normalize_refresh_hz(999), 500);
    }

    #[test]
    fn test_compute_target_fps() {
        assert_eq!(compute_target_fps(165, true, true, false), (-1, "minimized"));
        assert_eq!(compute_target_fps(165, true, false, true), (-1, "minimized"));
        assert_eq!(compute_target_fps(165, false, false, false), (165, "background"));
        assert_eq!(compute_target_fps(144, false, false, true), (144, "background"));
        assert_eq!(compute_target_fps(165, false, true, false), (165, "active"));
        assert_eq!(compute_target_fps(240, false, true, true), (240, "active"));
        assert_eq!(compute_target_fps(0, false, true, false), (60, "active"));
    }

    #[test]
    fn test_compute_smart_target_fps() {
        // Minimized NEVER drops to 1 FPS (uses -1 Hardware VSync so restore never stretches/zooms frame 1)
        assert_eq!(
            compute_smart_target_fps(165, true, true, true, true, 0, true),
            (-1, "minimized")
        );
        assert_eq!(
            compute_smart_target_fps(165, true, false, false, false, 60_000, false),
            (-1, "minimized")
        );

        // Focused + active (navigating OR active video OR recent input < 2500ms) -> full native monitor Hz
        assert_eq!(
            compute_smart_target_fps(165, false, true, false, true, 10_000, false),
            (165, "active")
        );
        assert_eq!(
            compute_smart_target_fps(165, false, true, false, false, 60_000, true),
            (165, "active")
        );
        assert_eq!(
            compute_smart_target_fps(144, false, true, false, false, 2_499, false),
            (144, "active")
        );
        assert_eq!(
            compute_smart_target_fps(240, false, true, false, false, 0, false),
            (240, "active")
        );
        assert_eq!(
            compute_smart_target_fps(48, false, true, false, false, 0, false),
            (48, "active")
        );
        assert_eq!(
            compute_smart_target_fps(0, false, true, false, false, 0, false),
            (60, "active")
        );

        // Focused + idle_calm (user_idle_ms >= 2500, !navigating, !has_active_video) -> -1 Hardware VSync (zero 165<->60 flips)
        assert_eq!(
            compute_smart_target_fps(165, false, true, false, false, 2_500, false),
            (-1, "idle_calm")
        );
        assert_eq!(
            compute_smart_target_fps(165, false, true, true, false, 2_500, false),
            (-1, "idle_calm")
        );
        assert_eq!(
            compute_smart_target_fps(60, false, true, false, false, 10_000, false),
            (-1, "idle_calm")
        );
        assert_eq!(
            compute_smart_target_fps(48, false, true, false, false, 10_000, false),
            (-1, "idle_calm")
        );

        // Unfocused visible window: 60 Hz for video, 30 Hz calm
        assert_eq!(
            compute_smart_target_fps(165, false, false, true, true, 0, true),
            (60, "background_media")
        );
        assert_eq!(
            compute_smart_target_fps(165, false, false, false, false, 0, false),
            (30, "background_calm")
        );
        assert_eq!(
            compute_smart_target_fps(144, false, false, true, false, 5_000, false),
            (30, "background_calm")
        );
        assert_eq!(
            compute_smart_target_fps(36, false, false, false, false, 5_000, false),
            (30, "background_calm")
        );
    }

    #[test]
    #[cfg(windows)]
    fn test_detect_active_monitor_hz_and_win32_structs() {
        let (mi_sz, dm_sz, dwm_sz) = win_impl::win32_struct_sizes();
        assert_eq!(mi_sz, 104);
        assert_eq!(dm_sz, 220);
        assert_eq!(dwm_sz, 292);

        let hz_none = detect_active_monitor_hz(None);
        assert!((30..=500).contains(&hz_none), "unexpected hz={hz_none}");

        let hz_missing_pid = detect_active_monitor_hz(Some(u32::MAX - 1));
        assert!(
            (30..=500).contains(&hz_missing_pid),
            "unexpected fallback hz={hz_missing_pid}"
        );

        let info = detect_display_refresh(None, false, true, false);
        assert_eq!(info.target_fps, info.hz as i32);
        assert_eq!(info.power_mode, "active");
    }
}
