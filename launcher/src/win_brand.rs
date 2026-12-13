use std::path::Path;

/// Заменяет брендинг Firefox в заголовке окна на `LittleChrome`.
pub fn rewrite_window_title(title: &str) -> Option<String> {
    let patterns = [
        "Firefox Developer Edition",
        "Mozilla Firefox",
        "Firefox Nightly",
    ];
    for pat in patterns {
        if title.contains(pat) {
            return Some(title.replace(pat, "LittleChrome"));
        }
    }
    None
}

#[cfg(target_os = "windows")]
pub struct WindowIconHandles {
    small: *mut std::ffi::c_void,
    big: *mut std::ffi::c_void,
}

#[cfg(target_os = "windows")]
unsafe impl Send for WindowIconHandles {}

#[cfg(target_os = "windows")]
impl WindowIconHandles {
    pub fn load(ico_path: &Path) -> Option<Self> {
        use std::ffi::c_void;

        const IMAGE_ICON: u32 = 1;
        const LR_LOADFROMFILE: u32 = 0x0010;

        #[link(name = "user32")]
        extern "system" {
            fn LoadImageW(
                h_inst: *mut c_void,
                name: *const u16,
                r#type: u32,
                cx: i32,
                cy: i32,
                fu_load: u32,
            ) -> *mut c_void;
        }

        if !ico_path.is_file() {
            return None;
        }
        let mut wide: Vec<u16> = ico_path.to_string_lossy().encode_utf16().collect();
        wide.push(0);

        unsafe {
            let small = LoadImageW(
                std::ptr::null_mut(),
                wide.as_ptr(),
                IMAGE_ICON,
                16,
                16,
                LR_LOADFROMFILE,
            );
            let big = LoadImageW(
                std::ptr::null_mut(),
                wide.as_ptr(),
                IMAGE_ICON,
                48,
                48,
                LR_LOADFROMFILE,
            );
            if small.is_null() && big.is_null() {
                None
            } else {
                Some(Self { small, big })
            }
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for WindowIconHandles {
    fn drop(&mut self) {
        use std::ffi::c_void;
        #[link(name = "user32")]
        extern "system" {
            fn DestroyIcon(h_icon: *mut c_void) -> i32;
        }
        unsafe {
            if !self.small.is_null() {
                DestroyIcon(self.small);
            }
            if !self.big.is_null() {
                DestroyIcon(self.big);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub struct WindowIconHandles;

#[cfg(not(target_os = "windows"))]
impl WindowIconHandles {
    pub fn load(_ico_path: &Path) -> Option<Self> {
        None
    }
}

#[cfg(target_os = "windows")]
pub struct TaskbarIdentity {
    pub app_id: String,
    pub relaunch_cmd: String,
    pub relaunch_icon: String,
    pub relaunch_name: String,
}

#[cfg(not(target_os = "windows"))]
pub struct TaskbarIdentity;

#[cfg(target_os = "windows")]
pub fn set_process_app_user_model_id(app_id: &str) {
    #[link(name = "shell32")]
    extern "system" {
        fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
    }
    let mut wide: Vec<u16> = app_id.encode_utf16().collect();
    wide.push(0);
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(wide.as_ptr());
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_process_app_user_model_id(_app_id: &str) {}

#[cfg(target_os = "windows")]
unsafe fn apply_window_taskbar_identity(hwnd: *mut std::ffi::c_void, id: &TaskbarIdentity) {
    use std::ffi::c_void;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct PropertyKey {
        fmtid: Guid,
        pid: u32,
    }

    #[repr(C)]
    struct PropVariant {
        vt: u16,
        r1: u16,
        r2: u16,
        r3: u16,
        ptr: *const u16,
        pad: usize,
    }

    #[repr(C)]
    struct IPropertyStoreVtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32,
        get_at: unsafe extern "system" fn(*mut c_void, u32, *mut PropertyKey) -> i32,
        get_value: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut PropVariant) -> i32,
        set_value: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *const PropVariant) -> i32,
        commit: unsafe extern "system" fn(*mut c_void) -> i32,
    }

    #[repr(C)]
    struct IPropertyStore {
        vtbl: *const IPropertyStoreVtbl,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHGetPropertyStoreForWindow(
            hwnd: *mut c_void,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    // IID_IPropertyStore = {886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99}
    const IID_PROPERTY_STORE: Guid = Guid {
        data1: 0x886D_8EEB,
        data2: 0x8CF2,
        data3: 0x4446,
        data4: [0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99],
    };

    // System.AppUserModel.* = {9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}
    const FMTID_APP_USER_MODEL: Guid = Guid {
        data1: 0x9F4C_2855,
        data2: 0x9F79,
        data3: 0x4B39,
        data4: [0xA8, 0xD0, 0xE1, 0xD4, 0x2D, 0xE1, 0xD5, 0xF3],
    };

    const VT_LPWSTR: u16 = 31;

    let mut raw_store: *mut c_void = std::ptr::null_mut();
    let hr = SHGetPropertyStoreForWindow(hwnd, &IID_PROPERTY_STORE, &mut raw_store);
    if hr < 0 || raw_store.is_null() {
        return;
    }

    let store = raw_store as *mut IPropertyStore;
    let vtbl = (*store).vtbl;

    let pairs: [(u32, &str); 4] = [
        (5, &id.app_id),        // PKEY_AppUserModel_ID
        (2, &id.relaunch_cmd),  // PKEY_AppUserModel_RelaunchCommand
        (3, &id.relaunch_icon), // PKEY_AppUserModel_RelaunchIconResource
        (4, &id.relaunch_name), // PKEY_AppUserModel_RelaunchDisplayNameResource
    ];

    for (pid, val) in pairs {
        let mut wide: Vec<u16> = val.encode_utf16().collect();
        wide.push(0);
        let key = PropertyKey {
            fmtid: Guid {
                data1: FMTID_APP_USER_MODEL.data1,
                data2: FMTID_APP_USER_MODEL.data2,
                data3: FMTID_APP_USER_MODEL.data3,
                data4: FMTID_APP_USER_MODEL.data4,
            },
            pid,
        };
        let pv = PropVariant {
            vt: VT_LPWSTR,
            r1: 0,
            r2: 0,
            r3: 0,
            ptr: wide.as_ptr(),
            pad: 0,
        };
        let _ = ((*vtbl).set_value)(raw_store, &key, &pv);
    }

    let _ = ((*vtbl).commit)(raw_store);
    let _ = ((*vtbl).release)(raw_store);
}

#[cfg(target_os = "windows")]
pub fn init_com_for_thread() {
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut std::ffi::c_void, co_init: u32) -> i32;
    }
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    unsafe {
        let _ = CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn init_com_for_thread() {}

#[inline]
fn eq_ascii_utf16(wide: &[u16], expected_ascii: &str) -> bool {
    let bytes = expected_ascii.as_bytes();
    wide.len() == bytes.len()
        && wide
            .iter()
            .zip(bytes.iter())
            .all(|(&w, &b)| w == b as u16)
}

#[cfg(target_os = "windows")]
pub fn trim_current_process_ws() {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn K32EmptyWorkingSet(h_proc: *mut c_void) -> i32;
        fn SetProcessWorkingSetSizeEx(
            h_proc: *mut c_void,
            min_size: usize,
            max_size: usize,
            flags: u32,
        ) -> i32;
    }

    unsafe {
        let cur = GetCurrentProcess();
        if K32EmptyWorkingSet(cur) == 0 {
            let _ = SetProcessWorkingSetSizeEx(cur, usize::MAX, usize::MAX, 0);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn trim_current_process_ws() {}

#[cfg(target_os = "windows")]
pub fn patch_exe_brand_resources(exe_path: &Path, ico_path: &Path) -> Result<(), String> {
    use std::ffi::c_void;

    const RT_ICON: usize = 3;
    const RT_GROUP_ICON: usize = 14;
    const RT_VERSION: usize = 16;
    const LANG_EN_US: u16 = 0x0409;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
        fn FindResourceExW(
            h_module: *mut c_void,
            lp_type: *const u16,
            lp_name: *const u16,
            w_language: u16,
        ) -> *mut c_void;
        fn LoadResource(h_module: *mut c_void, h_res_info: *mut c_void) -> *mut c_void;
        fn LockResource(h_res_data: *mut c_void) -> *const u8;
        fn SizeofResource(h_module: *mut c_void, h_res_info: *mut c_void) -> u32;
        fn BeginUpdateResourceW(file_name: *const u16, delete_existing: i32) -> *mut c_void;
        fn UpdateResourceW(
            h_update: *mut c_void,
            lp_type: *const u16,
            lp_name: *const u16,
            w_language: u16,
            lp_data: *const c_void,
            cb: u32,
        ) -> i32;
        fn EndUpdateResourceW(h_update: *mut c_void, discard: i32) -> i32;
    }

    // 1. Читаем наш скомпилированный RT_VERSION (#1, 0x0409) из собственного littlechrome.exe
    let version_bytes: Option<Vec<u8>> = unsafe {
        let h_self = GetModuleHandleW(std::ptr::null());
        let h_res = FindResourceExW(
            h_self,
            RT_VERSION as *const u16,
            1usize as *const u16,
            LANG_EN_US,
        );
        if !h_res.is_null() {
            let size = SizeofResource(h_self, h_res) as usize;
            let h_mem = LoadResource(h_self, h_res);
            let ptr = if !h_mem.is_null() {
                LockResource(h_mem)
            } else {
                std::ptr::null()
            };
            if !ptr.is_null() && size > 0 {
                Some(std::slice::from_raw_parts(ptr, size).to_vec())
            } else {
                None
            }
        } else {
            None
        }
    };

    // 2. Разбираем assets/littlechrome.ico в набор RT_ICON + RT_GROUP_ICON (GRPICONDIR)
    let mut icon_images: Vec<(u16, Vec<u8>)> = Vec::new();
    let mut group_icon_bytes: Option<Vec<u8>> = None;

    if let Ok(ico_raw) = std::fs::read(ico_path) {
        if ico_raw.len() >= 6 {
            let reserved = u16::from_le_bytes([ico_raw[0], ico_raw[1]]);
            let img_type = u16::from_le_bytes([ico_raw[2], ico_raw[3]]);
            let count = u16::from_le_bytes([ico_raw[4], ico_raw[5]]) as usize;
            if reserved == 0 && img_type == 1 && count > 0 && ico_raw.len() >= 6 + count * 16 {
                let mut grp = Vec::with_capacity(6 + count * 14);
                grp.extend_from_slice(&0u16.to_le_bytes());
                grp.extend_from_slice(&1u16.to_le_bytes());
                let mut valid_entries = 0u16;
                let mut entries_buf = Vec::with_capacity(count * 14);

                for i in 0..count {
                    let off = 6 + i * 16;
                    let bytes_in_res = u32::from_le_bytes([
                        ico_raw[off + 8],
                        ico_raw[off + 9],
                        ico_raw[off + 10],
                        ico_raw[off + 11],
                    ]) as usize;
                    let img_offset = u32::from_le_bytes([
                        ico_raw[off + 12],
                        ico_raw[off + 13],
                        ico_raw[off + 14],
                        ico_raw[off + 15],
                    ]) as usize;
                    if img_offset.checked_add(bytes_in_res).map_or(false, |end| end <= ico_raw.len())
                        && bytes_in_res > 0
                    {
                        let icon_id = 500u16.saturating_add(valid_entries);
                        valid_entries += 1;
                        // GRPICONDIRENTRY: первые 12 байт совпадают с ICONDIRENTRY + u16 nID
                        entries_buf.extend_from_slice(&ico_raw[off..off + 12]);
                        entries_buf.extend_from_slice(&icon_id.to_le_bytes());
                        icon_images.push((icon_id, ico_raw[img_offset..img_offset + bytes_in_res].to_vec()));
                    }
                }
                if valid_entries > 0 {
                    grp.extend_from_slice(&valid_entries.to_le_bytes());
                    grp.extend_from_slice(&entries_buf);
                    group_icon_bytes = Some(grp);
                }
            }
        }
    }

    if version_bytes.is_none() && group_icon_bytes.is_none() {
        return Ok(());
    }

    let mut wide_exe: Vec<u16> = exe_path.to_string_lossy().encode_utf16().collect();
    wide_exe.push(0);

    unsafe {
        let h_upd = BeginUpdateResourceW(wide_exe.as_ptr(), 0);
        if h_upd.is_null() {
            return Err(format!("BeginUpdateResourceW не удалось для {}", exe_path.display()));
        }

        if let Some(ref ver) = version_bytes {
            let _ = UpdateResourceW(
                h_upd,
                RT_VERSION as *const u16,
                1usize as *const u16,
                LANG_EN_US,
                ver.as_ptr() as *const c_void,
                ver.len() as u32,
            );
        }

        if let Some(ref grp) = group_icon_bytes {
            for (icon_id, img_bytes) in &icon_images {
                let _ = UpdateResourceW(
                    h_upd,
                    RT_ICON as *const u16,
                    (*icon_id as usize) as *const u16,
                    LANG_EN_US,
                    img_bytes.as_ptr() as *const c_void,
                    img_bytes.len() as u32,
                );
            }
            // Подменяем ВСЕ основные группы иконок Firefox (#1..#6, #32512), чтобы Windows
            // показывала минималистичный логотип LittleChrome на панели задач с 0-й миллисекунды!
            for group_id in [1usize, 2, 3, 4, 5, 6, 32512] {
                let _ = UpdateResourceW(
                    h_upd,
                    RT_GROUP_ICON as *const u16,
                    group_id as *const u16,
                    LANG_EN_US,
                    grp.as_ptr() as *const c_void,
                    grp.len() as u32,
                );
            }
        }

        if EndUpdateResourceW(h_upd, 0) == 0 {
            return Err(format!("EndUpdateResourceW не удалось для {}", exe_path.display()));
        }
    }

    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn patch_exe_brand_resources(_exe_path: &Path, _ico_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn rebrand_browser_windows(
    icons: Option<&WindowIconHandles>,
    identity: Option<&TaskbarIdentity>,
    seen_counts: &mut std::collections::HashMap<usize, u8>,
) {
    use std::ffi::c_void;

    type HWND = *mut c_void;
    type LPARAM = isize;
    type WPARAM = usize;
    type BOOL = i32;
    type WndEnumProc = unsafe extern "system" fn(HWND, LPARAM) -> BOOL;

    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: WPARAM = 0;
    const ICON_BIG: WPARAM = 1;

    struct EnumCtx<'a> {
        small_icon: *mut c_void,
        big_icon: *mut c_void,
        identity: Option<&'a TaskbarIdentity>,
        seen: &'a mut std::collections::HashMap<usize, u8>,
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(lp_enum_func: WndEnumProc, l_param: LPARAM) -> BOOL;
        fn IsWindowVisible(h_wnd: HWND) -> BOOL;
        fn GetWindowTextLengthW(h_wnd: HWND) -> i32;
        fn GetWindowTextW(h_wnd: HWND, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn SetWindowTextW(h_wnd: HWND, lp_string: *const u16) -> BOOL;
        fn GetClassNameW(h_wnd: HWND, lp_class: *mut u16, n_max_count: i32) -> i32;
        fn SendMessageW(h_wnd: HWND, msg: u32, w_param: WPARAM, l_param: LPARAM) -> isize;
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let mut cls = [0u16; 64];
        let cls_len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        let is_mozilla_win =
            cls_len > 0 && eq_ascii_utf16(&cls[..cls_len as usize], "MozillaWindowClass");
        if !is_mozilla_win {
            return 1;
        }

        let is_visible = IsWindowVisible(hwnd) != 0;
        if is_visible {
            let len = GetWindowTextLengthW(hwnd);
            if len > 0 && len <= 2048 {
                let mut buf = vec![0u16; (len + 1) as usize];
                let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
                if copied > 0 {
                    let title = String::from_utf16_lossy(&buf[..copied as usize]);
                    if let Some(new_title) = rewrite_window_title(&title) {
                        let mut wide: Vec<u16> = new_title.encode_utf16().collect();
                        wide.push(0);
                        SetWindowTextW(hwnd, wide.as_ptr());
                    }
                }
            }
        }

        // Применяем иконку и AppUserModelID/RelaunchCommand даже до первого кадра показа окна,
        // а затем закрепляем после показа — чтобы на панели задач не мелькала иконка Firefox Developer!
        if lparam != 0 {
            let ctx = &mut *(lparam as *mut EnumCtx);
            let key = hwnd as usize;
            let count = ctx.seen.entry(key).or_insert(0);
            let target_hits: u8 = if is_visible { 3 } else { 1 };
            if *count < target_hits {
                *count += 1;
                if !ctx.small_icon.is_null() {
                    SendMessageW(hwnd, WM_SETICON, ICON_SMALL, ctx.small_icon as LPARAM);
                }
                if !ctx.big_icon.is_null() {
                    SendMessageW(hwnd, WM_SETICON, ICON_BIG, ctx.big_icon as LPARAM);
                }
                if let Some(id) = ctx.identity {
                    apply_window_taskbar_identity(hwnd, id);
                }
            }
        }

        1
    }

    let mut ctx = EnumCtx {
        small_icon: icons.map_or(std::ptr::null_mut(), |ic| ic.small),
        big_icon: icons.map_or(std::ptr::null_mut(), |ic| ic.big),
        identity,
        seen: seen_counts,
    };

    unsafe {
        EnumWindows(enum_cb, (&mut ctx as *mut EnumCtx) as LPARAM);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn rebrand_browser_windows(
    _icons: Option<&WindowIconHandles>,
    _identity: Option<&TaskbarIdentity>,
    _seen_counts: &mut std::collections::HashMap<usize, u8>,
) {}

#[cfg(target_os = "windows")]
pub fn show_error_dialog(title: &str, message: &str) {
    use std::ffi::c_void;

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            h_wnd: *mut c_void,
            lp_text: *const u16,
            lp_caption: *const u16,
            u_type: u32,
        ) -> i32;
    }

    let mut wide_title: Vec<u16> = title.encode_utf16().collect();
    wide_title.push(0);
    let mut wide_msg: Vec<u16> = message.encode_utf16().collect();
    wide_msg.push(0);

    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide_msg.as_ptr(),
            wide_title.as_ptr(),
            0x10,
        );
    }
}

#[cfg(not(target_os = "windows"))]
pub fn show_error_dialog(title: &str, message: &str) {
    eprintln!("[{title}] {message}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rewrite_window_title() {
        assert_eq!(
            rewrite_window_title("Новая вкладка — Firefox Developer Edition"),
            Some("Новая вкладка — LittleChrome".to_string())
        );
        assert_eq!(
            rewrite_window_title("GitHub — Mozilla Firefox"),
            Some("GitHub — LittleChrome".to_string())
        );
        assert_eq!(rewrite_window_title("Visual Studio Code"), None);
    }
}
