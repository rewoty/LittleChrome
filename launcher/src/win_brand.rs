use std::path::Path;

/// Заменяет упоминания стороннего брендинга в заголовке окна на `LittleChrome`.
pub fn rewrite_window_title(title: &str) -> Option<String> {
    let replacements = [
        ("Firefox Developer Edition", "LittleChrome"),
        ("Mozilla Firefox", "LittleChrome"),
        ("Firefox Nightly", "LittleChrome"),
        ("Firefox Developer", "LittleChrome"),
        ("Developer Edition", "LittleChrome"),
        ("Firefox", "LittleChrome"),
        ("— Mozilla", "— LittleChrome"),
    ];
    let mut out = title.to_string();
    let mut changed = false;
    for (pat, rep) in replacements {
        if out.contains(pat) {
            out = out.replace(pat, rep);
            changed = true;
        }
    }
    if changed {
        Some(out)
    } else {
        None
    }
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
unsafe fn window_has_expected_app_id(hwnd: *mut std::ffi::c_void, expected_app_id: &str) -> bool {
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

    #[link(name = "ole32")]
    extern "system" {
        fn PropVariantClear(pvar: *mut PropVariant) -> i32;
    }

    const IID_PROPERTY_STORE: Guid = Guid {
        data1: 0x886D_8EEB,
        data2: 0x8CF2,
        data3: 0x4446,
        data4: [0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99],
    };
    const FMTID_APP_USER_MODEL: Guid = Guid {
        data1: 0x9F4C_2855,
        data2: 0x9F79,
        data3: 0x4B39,
        data4: [0xA8, 0xD0, 0xE1, 0xD4, 0x2D, 0xE1, 0xD5, 0xF3],
    };
    const VT_LPWSTR: u16 = 31;

    let mut raw_store: *mut c_void = std::ptr::null_mut();
    if SHGetPropertyStoreForWindow(hwnd, &IID_PROPERTY_STORE, &mut raw_store) < 0 || raw_store.is_null() {
        return false;
    }
    let store = raw_store as *mut IPropertyStore;
    let vtbl = (*store).vtbl;
    let key = PropertyKey {
        fmtid: FMTID_APP_USER_MODEL,
        pid: 5, // PKEY_AppUserModel_ID
    };
    let mut pv = PropVariant {
        vt: 0,
        r1: 0,
        r2: 0,
        r3: 0,
        ptr: std::ptr::null(),
        pad: 0,
    };
    let mut matched = false;
    if ((*vtbl).get_value)(raw_store, &key, &mut pv) >= 0 && pv.vt == VT_LPWSTR && !pv.ptr.is_null() {
        let mut len = 0usize;
        while len < 512 && *pv.ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(pv.ptr, len);
        matched = eq_ascii_utf16(slice, expected_app_id);
    }
    let _ = PropVariantClear(&mut pv);
    let _ = ((*vtbl).release)(raw_store);
    matched
}

/// Создаёт/обновляет ярлык `.lnk` (в Меню «Пуск» или на Рабочем столе) с `PKEY_AppUserModel_ID = "LittleChrome.Browser"`.
/// Именно наличие ярлыка с совпадающим `AppUserModelID` в Меню «Пуск» заставляет панель задач Windows 10/11
/// всегда отображать имя **«LittleChrome»** и минималистичную иконку (вместо «Firefox Developer Edition»)!
#[cfg(target_os = "windows")]
pub fn create_branded_shortcut(
    lnk_path: &Path,
    target_exe: &Path,
    working_dir: &Path,
    ico_path: &Path,
    app_id: &str,
    description: &str,
) -> Result<(), String> {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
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
    struct IShellLinkWVtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_path: *const c_void,
        get_id_list: *const c_void,
        set_id_list: *const c_void,
        get_description: *const c_void,
        set_description: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
        get_working_directory: *const c_void,
        set_working_directory: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
        get_arguments: *const c_void,
        set_arguments: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
        get_hotkey: *const c_void,
        set_hotkey: *const c_void,
        get_show_cmd: *const c_void,
        set_show_cmd: *const c_void,
        get_icon_location: *const c_void,
        set_icon_location: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
        set_relative_path: *const c_void,
        resolve: *const c_void,
        set_path: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
    }

    #[repr(C)]
    struct IPersistFileVtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_class_id: *const c_void,
        is_dirty: *const c_void,
        load: *const c_void,
        save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
        save_completed: *const c_void,
        get_cur_file: *const c_void,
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

    #[link(name = "ole32")]
    extern "system" {
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    const CLSCTX_INPROC_SERVER: u32 = 1;
    const VT_LPWSTR: u16 = 31;

    // CLSID_ShellLink = {00021401-0000-0000-C000-000000000046}
    const CLSID_SHELL_LINK: Guid = Guid {
        data1: 0x0002_1401,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    // IID_IShellLinkW = {000214F9-0000-0000-C000-000000000046}
    const IID_SHELL_LINK_W: Guid = Guid {
        data1: 0x0002_14F9,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    // IID_IPersistFile = {0000010B-0000-0000-C000-000000000046}
    const IID_PERSIST_FILE: Guid = Guid {
        data1: 0x0000_010B,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    // IID_IPropertyStore = {886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99}
    const IID_PROPERTY_STORE: Guid = Guid {
        data1: 0x886D_8EEB,
        data2: 0x8CF2,
        data3: 0x4446,
        data4: [0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99],
    };
    const FMTID_APP_USER_MODEL: Guid = Guid {
        data1: 0x9F4C_2855,
        data2: 0x9F79,
        data3: 0x4B39,
        data4: [0xA8, 0xD0, 0xE1, 0xD4, 0x2D, 0xE1, 0xD5, 0xF3],
    };

    if let Some(parent) = lnk_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let to_wide = |s: &str| -> Vec<u16> {
        let mut w: Vec<u16> = s.encode_utf16().collect();
        w.push(0);
        w
    };

    unsafe {
        let mut raw_sl: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_SHELL_LINK,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_SHELL_LINK_W,
            &mut raw_sl,
        );
        if hr < 0 || raw_sl.is_null() {
            return Err(format!("CoCreateInstance(IShellLinkW) failed: 0x{hr:08x}"));
        }
        let sl_vtbl = *(raw_sl as *const *const IShellLinkWVtbl);

        let w_target = to_wide(&target_exe.to_string_lossy());
        let w_workdir = to_wide(&working_dir.to_string_lossy());
        let w_desc = to_wide(description);
        let w_ico = to_wide(&ico_path.to_string_lossy());

        let _ = ((*sl_vtbl).set_path)(raw_sl, w_target.as_ptr());
        let _ = ((*sl_vtbl).set_working_directory)(raw_sl, w_workdir.as_ptr());
        let _ = ((*sl_vtbl).set_description)(raw_sl, w_desc.as_ptr());
        if ico_path.is_file() {
            let _ = ((*sl_vtbl).set_icon_location)(raw_sl, w_ico.as_ptr(), 0);
        }

        // Проставляем PKEY_AppUserModel_ID на сам .lnk — Windows 10/11 привязывает имя "LittleChrome" на панели задач!
        let mut raw_ps: *mut c_void = std::ptr::null_mut();
        if ((*sl_vtbl).query_interface)(raw_sl, &IID_PROPERTY_STORE, &mut raw_ps) >= 0 && !raw_ps.is_null() {
            let ps_vtbl = *(raw_ps as *const *const IPropertyStoreVtbl);
            let w_aumid = to_wide(app_id);
            let key = PropertyKey {
                fmtid: FMTID_APP_USER_MODEL,
                pid: 5,
            };
            let pv = PropVariant {
                vt: VT_LPWSTR,
                r1: 0,
                r2: 0,
                r3: 0,
                ptr: w_aumid.as_ptr(),
                pad: 0,
            };
            let _ = ((*ps_vtbl).set_value)(raw_ps, &key, &pv);
            let _ = ((*ps_vtbl).commit)(raw_ps);
            let _ = ((*ps_vtbl).release)(raw_ps);
        }

        let mut raw_pf: *mut c_void = std::ptr::null_mut();
        let save_res = if ((*sl_vtbl).query_interface)(raw_sl, &IID_PERSIST_FILE, &mut raw_pf) >= 0
            && !raw_pf.is_null()
        {
            let pf_vtbl = *(raw_pf as *const *const IPersistFileVtbl);
            let w_lnk = to_wide(&lnk_path.to_string_lossy());
            let hr_save = ((*pf_vtbl).save)(raw_pf, w_lnk.as_ptr(), 1);
            let _ = ((*pf_vtbl).release)(raw_pf);
            if hr_save >= 0 {
                Ok(())
            } else {
                Err(format!("IPersistFile::Save failed: 0x{hr_save:08x}"))
            }
        } else {
            Err("QueryInterface(IPersistFile) failed".to_string())
        };

        let _ = ((*sl_vtbl).release)(raw_sl);
        save_res
    }
}

/// Прописывает отображаемое имя `LittleChrome` в Windows `MuiCache` для `runtime\firefox.exe`
/// (и вспомогательных бинарников) БЕЗ изменения байтов подписанного `firefox.exe`,
/// чтобы Widevine DRM (Authenticode + `.sig`) работал на 100%, а Windows/Диспетчер задач
/// отображали `LittleChrome` вместо `Firefox Developer Edition`.
#[cfg(target_os = "windows")]
pub fn set_muicache_friendly_name(exe_path: &Path, friendly_name: &str, company: &str) {
    use std::ffi::c_void;
    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as isize;
    const KEY_WRITE: u32 = 0x20006;
    const REG_SZ: u32 = 1;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            h_key: isize,
            sub_key: *const u16,
            reserved: u32,
            class: *const u16,
            options: u32,
            sam: u32,
            security: *mut c_void,
            result: *mut isize,
            disposition: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            h_key: isize,
            value_name: *const u16,
            reserved: u32,
            r#type: u32,
            data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegCloseKey(h_key: isize) -> i32;
    }

    let raw_path = exe_path.to_string_lossy();
    let clean_path = raw_path.strip_prefix(r"\\?\").unwrap_or(&raw_path);
    if clean_path.is_empty() {
        return;
    }
    let to_w = |s: &str| -> Vec<u16> {
        let mut v: Vec<u16> = s.encode_utf16().collect();
        v.push(0);
        v
    };
    let subkey = to_w(r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache");
    let mut hkey: isize = 0;
    unsafe {
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_WRITE,
            std::ptr::null_mut(),
            &mut hkey,
            std::ptr::null_mut(),
        ) != 0
        {
            return;
        }
        let name_key = to_w(&format!("{clean_path}.FriendlyAppName"));
        let name_val = to_w(friendly_name);
        let _ = RegSetValueExW(
            hkey,
            name_key.as_ptr(),
            0,
            REG_SZ,
            name_val.as_ptr() as *const u8,
            (name_val.len() * 2) as u32,
        );
        let comp_key = to_w(&format!("{clean_path}.ApplicationCompany"));
        let comp_val = to_w(company);
        let _ = RegSetValueExW(
            hkey,
            comp_key.as_ptr(),
            0,
            REG_SZ,
            comp_val.as_ptr() as *const u8,
            (comp_val.len() * 2) as u32,
        );
        let _ = RegCloseKey(hkey);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_muicache_friendly_name(_exe_path: &Path, _friendly_name: &str, _company: &str) {}

/// Обновляет MuiCache сразу для всего набора бинарников LittleChrome (`LittleChrome.exe`, `runtime\firefox.exe`, `plugin-container.exe`, `vault-server.exe`).
pub fn sync_all_muicache_names(project_root: &Path, current_exe: &Path, firefox_bin: Option<&Path>) {
    set_muicache_friendly_name(current_exe, "LittleChrome", "LittleChrome");
    let rt_ff = project_root.join("runtime").join("firefox.exe");
    if rt_ff.is_file() {
        set_muicache_friendly_name(&rt_ff, "LittleChrome", "LittleChrome");
    }
    let rt_pc = project_root.join("runtime").join("plugin-container.exe");
    if rt_pc.is_file() {
        set_muicache_friendly_name(&rt_pc, "LittleChrome", "LittleChrome");
    }
    if let Some(ff) = firefox_bin {
        set_muicache_friendly_name(ff, "LittleChrome", "LittleChrome");
        if let Some(dir) = ff.parent() {
            let pc = dir.join("plugin-container.exe");
            if pc.is_file() {
                set_muicache_friendly_name(&pc, "LittleChrome", "LittleChrome");
            }
        }
    }
    let vs = project_root.join("bin").join("vault-server.exe");
    if vs.is_file() {
        set_muicache_friendly_name(&vs, "LittleChrome Engine", "LittleChrome");
    }
}

#[cfg(target_os = "windows")]
pub fn ensure_start_menu_shortcut(target_exe: &Path, working_dir: &Path, ico_path: &Path) {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let lnk = std::path::PathBuf::from(appdata)
            .join(r"Microsoft\Windows\Start Menu\Programs\LittleChrome.lnk");
        let _ = create_branded_shortcut(
            &lnk,
            target_exe,
            working_dir,
            ico_path,
            "LittleChrome.Browser",
            "LittleChrome",
        );
    }
}

#[cfg(not(target_os = "windows"))]
pub fn ensure_start_menu_shortcut(_target_exe: &Path, _working_dir: &Path, _ico_path: &Path) {}

/// Регистрирует LittleChrome в Windows (HKCU, без прав администратора) как системный браузер,
/// чтобы его можно было выбрать браузером по умолчанию в Параметрах Windows 10/11!
#[cfg(target_os = "windows")]
pub fn register_windows_default_browser(
    install_dir: &Path,
    exe_path: &Path,
    ico_path: &Path,
    version: &str,
) -> Result<(), String> {
    use std::ffi::c_void;

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as isize;
    const KEY_WRITE: u32 = 0x20006;
    const REG_SZ: u32 = 1;
    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    const SHCNF_IDLIST: u32 = 0x0000;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            h_key: isize,
            sub_key: *const u16,
            reserved: u32,
            class: *const u16,
            options: u32,
            sam: u32,
            security: *mut c_void,
            result: *mut isize,
            disposition: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            h_key: isize,
            value_name: *const u16,
            reserved: u32,
            r#type: u32,
            data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegCloseKey(h_key: isize) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(w_event_id: i32, u_flags: u32, dw_item1: *const c_void, dw_item2: *const c_void);
    }

    let set_reg_sz = |subkey: &str, name: Option<&str>, val: &str| -> Result<(), String> {
        let mut w_sub: Vec<u16> = subkey.encode_utf16().collect();
        w_sub.push(0);
        let mut hkey: isize = 0;
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                w_sub.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_WRITE,
                std::ptr::null_mut(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if rc != 0 {
            return Err(format!("RegCreateKeyExW({subkey}) error {rc}"));
        }
        let w_name: Option<Vec<u16>> = name.map(|n| {
            let mut v: Vec<u16> = n.encode_utf16().collect();
            v.push(0);
            v
        });
        let mut w_val: Vec<u16> = val.encode_utf16().collect();
        w_val.push(0);
        let rc2 = unsafe {
            let r = RegSetValueExW(
                hkey,
                w_name.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
                0,
                REG_SZ,
                w_val.as_ptr() as *const u8,
                (w_val.len() * 2) as u32,
            );
            RegCloseKey(hkey);
            r
        };
        if rc2 != 0 {
            return Err(format!("RegSetValueExW({subkey}) error {rc2}"));
        }
        Ok(())
    };

    let exe_str = exe_path.to_string_lossy().to_string();
    let ico_str = format!("{},0", ico_path.to_string_lossy());
    let open_cmd = format!("\"{exe_str}\" \"%1\"");
    let launch_cmd = format!("\"{exe_str}\"");

    // 1. RegisteredApplications + StartMenuInternet\LittleChrome
    set_reg_sz(
        r"Software\RegisteredApplications",
        Some("LittleChrome"),
        r"Software\Clients\StartMenuInternet\LittleChrome\Capabilities",
    )?;
    set_reg_sz(r"Software\Clients\StartMenuInternet\LittleChrome", None, "LittleChrome")?;
    set_reg_sz(
        r"Software\Clients\StartMenuInternet\LittleChrome\DefaultIcon",
        None,
        &ico_str,
    )?;
    set_reg_sz(
        r"Software\Clients\StartMenuInternet\LittleChrome\shell\open\command",
        None,
        &launch_cmd,
    )?;
    set_reg_sz(
        r"Software\Clients\StartMenuInternet\LittleChrome\Capabilities",
        Some("ApplicationName"),
        "LittleChrome",
    )?;
    set_reg_sz(
        r"Software\Clients\StartMenuInternet\LittleChrome\Capabilities",
        Some("ApplicationDescription"),
        "Быстрый и лёгкий браузер LittleChrome с экономией памяти и встроенным менеджером паролей",
    )?;
    set_reg_sz(
        r"Software\Clients\StartMenuInternet\LittleChrome\Capabilities",
        Some("ApplicationIcon"),
        &ico_str,
    )?;

    for proto in ["http", "https", "ftp"] {
        set_reg_sz(
            r"Software\Clients\StartMenuInternet\LittleChrome\Capabilities\URLAssociations",
            Some(proto),
            "LittleChromeURL",
        )?;
    }
    for ext in [".htm", ".html", ".shtml", ".xht", ".xhtml", ".webp", ".svg", ".pdf"] {
        set_reg_sz(
            r"Software\Clients\StartMenuInternet\LittleChrome\Capabilities\FileAssociations",
            Some(ext),
            "LittleChromeHTML",
        )?;
    }

    // 2. ProgIDs: LittleChromeURL & LittleChromeHTML
    for (prog_id, friendly) in [
        ("LittleChromeURL", "LittleChrome URL"),
        ("LittleChromeHTML", "LittleChrome HTML Document"),
    ] {
        let base = format!(r"Software\Classes\{prog_id}");
        set_reg_sz(&base, None, friendly)?;
        set_reg_sz(&base, Some("FriendlyTypeName"), friendly)?;
        set_reg_sz(&format!(r"{base}\Application"), Some("ApplicationName"), "LittleChrome")?;
        set_reg_sz(&format!(r"{base}\Application"), Some("ApplicationIcon"), &ico_str)?;
        set_reg_sz(&format!(r"{base}\Application"), Some("AppUserModelID"), "LittleChrome.Browser")?;
        set_reg_sz(&format!(r"{base}\DefaultIcon"), None, &ico_str)?;
        set_reg_sz(&format!(r"{base}\shell\open\command"), None, &open_cmd)?;
    }

    // 3. App Paths + Uninstall entry (чтобы LittleChrome отображался в «Установленные приложения» Windows)
    set_reg_sz(r"Software\Microsoft\Windows\CurrentVersion\App Paths\LittleChrome.exe", None, &exe_str)?;
    set_reg_sz(
        r"Software\Microsoft\Windows\CurrentVersion\App Paths\LittleChrome.exe",
        Some("Path"),
        &install_dir.to_string_lossy(),
    )?;
    let uninst = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LittleChrome";
    set_reg_sz(uninst, Some("DisplayName"), "LittleChrome")?;
    set_reg_sz(uninst, Some("DisplayVersion"), version)?;
    set_reg_sz(uninst, Some("Publisher"), "LittleChrome")?;
    set_reg_sz(uninst, Some("DisplayIcon"), &ico_str)?;
    set_reg_sz(uninst, Some("InstallLocation"), &install_dir.to_string_lossy())?;
    let uninst_exe = install_dir.join("Uninstall.exe");
    let uninst_cmd = if uninst_exe.is_file() {
        format!("\"{}\" --uninstall", uninst_exe.to_string_lossy())
    } else {
        format!("\"{exe_str}\" --unregister-default-browser")
    };
    set_reg_sz(uninst, Some("UninstallString"), &uninst_cmd)?;

    // 4. Ярлык в Меню «Пуск» с AppUserModelID = LittleChrome.Browser + MuiCache
    ensure_start_menu_shortcut(exe_path, install_dir, ico_path);
    sync_all_muicache_names(install_dir, exe_path, None);

    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, std::ptr::null(), std::ptr::null());
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn register_windows_default_browser(
    _install_dir: &Path,
    _exe_path: &Path,
    _ico_path: &Path,
    _version: &str,
) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn unregister_windows_default_browser() {
    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as isize;
    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    const SHCNF_IDLIST: u32 = 0x0000;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegDeleteTreeW(h_key: isize, sub_key: *const u16) -> i32;
        fn RegDeleteKeyValueW(h_key: isize, sub_key: *const u16, val_name: *const u16) -> i32;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(w_event_id: i32, u_flags: u32, dw_item1: *const std::ffi::c_void, dw_item2: *const std::ffi::c_void);
    }

    let to_w = |s: &str| -> Vec<u16> {
        let mut v: Vec<u16> = s.encode_utf16().collect();
        v.push(0);
        v
    };
    unsafe {
        let _ = RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            to_w(r"Software\RegisteredApplications").as_ptr(),
            to_w("LittleChrome").as_ptr(),
        );
        for key in [
            r"Software\Clients\StartMenuInternet\LittleChrome",
            r"Software\Classes\LittleChromeURL",
            r"Software\Classes\LittleChromeHTML",
            r"Software\Microsoft\Windows\CurrentVersion\App Paths\LittleChrome.exe",
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LittleChrome",
        ] {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, to_w(key).as_ptr());
        }
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, std::ptr::null(), std::ptr::null());
    }
}

#[cfg(not(target_os = "windows"))]
pub fn unregister_windows_default_browser() {}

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
#[allow(dead_code)]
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
        fn SendNotifyMessageW(h_wnd: HWND, msg: u32, w_param: WPARAM, l_param: LPARAM) -> BOOL;
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let mut cls = [0u16; 64];
        let cls_len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        let is_mozilla_win = cls_len > 0
            && (eq_ascii_utf16(&cls[..cls_len as usize], "MozillaWindowClass")
                || eq_ascii_utf16(&cls[..cls_len as usize], "MozillaDialogClass"));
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
        // а затем ПРОВЕРЯЕМ на каждом проходе, не перезаписал ли Firefox AUMID обратно на "Firefox Developer Edition"!
        if lparam != 0 {
            let ctx = &mut *(lparam as *mut EnumCtx);
            let key = hwnd as usize;
            let count = ctx.seen.entry(key).or_insert(0);
            let target_hits: u8 = if is_visible { 4 } else { 1 };
            let aumid_drifted = is_visible
                && ctx
                    .identity
                    .map_or(false, |id| !window_has_expected_app_id(hwnd, &id.app_id));
            if *count < target_hits || aumid_drifted {
                if *count < target_hits {
                    *count += 1;
                }
                if !ctx.small_icon.is_null() {
                    SendNotifyMessageW(hwnd, WM_SETICON, ICON_SMALL, ctx.small_icon as LPARAM);
                }
                if !ctx.big_icon.is_null() {
                    SendNotifyMessageW(hwnd, WM_SETICON, ICON_BIG, ctx.big_icon as LPARAM);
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
        assert_eq!(
            rewrite_window_title("О Firefox Developer"),
            Some("О LittleChrome".to_string())
        );
        assert_eq!(
            rewrite_window_title("About Developer Edition"),
            Some("About LittleChrome".to_string())
        );
        assert_eq!(
            rewrite_window_title("Firefox"),
            Some("LittleChrome".to_string())
        );
        assert_eq!(
            rewrite_window_title("Настройки — Mozilla"),
            Some("Настройки — LittleChrome".to_string())
        );
        assert_eq!(rewrite_window_title("Visual Studio Code"), None);
    }
}
