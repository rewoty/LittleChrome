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
fn read_shortcut_target_path(lnk_path: &Path) -> Option<std::path::PathBuf> {
    use std::ffi::c_void;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct IShellLinkWReadVtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_path: unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> i32,
    }

    #[repr(C)]
    struct IPersistFileReadVtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_class_id: *const c_void,
        is_dirty: *const c_void,
        load: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32,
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
    const STGM_READ: u32 = 0;
    const SLGP_RAWPATH: u32 = 4;
    const CLSID_SHELL_LINK: Guid = Guid {
        data1: 0x0002_1401,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_SHELL_LINK_W: Guid = Guid {
        data1: 0x0002_14F9,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_PERSIST_FILE: Guid = Guid {
        data1: 0x0000_010B,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    let mut w_lnk: Vec<u16> = lnk_path.to_string_lossy().encode_utf16().collect();
    w_lnk.push(0);

    unsafe {
        let mut raw_sl: *mut c_void = std::ptr::null_mut();
        if CoCreateInstance(
            &CLSID_SHELL_LINK,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_SHELL_LINK_W,
            &mut raw_sl,
        ) < 0
            || raw_sl.is_null()
        {
            return None;
        }
        let sl_vtbl = *(raw_sl as *const *const IShellLinkWReadVtbl);
        let mut raw_pf: *mut c_void = std::ptr::null_mut();
        let mut result: Option<std::path::PathBuf> = None;
        if ((*sl_vtbl).query_interface)(raw_sl, &IID_PERSIST_FILE, &mut raw_pf) >= 0 && !raw_pf.is_null()
        {
            let pf_vtbl = *(raw_pf as *const *const IPersistFileReadVtbl);
            if ((*pf_vtbl).load)(raw_pf, w_lnk.as_ptr(), STGM_READ) >= 0 {
                let mut buf = [0u16; 1024];
                let mut got = false;
                if ((*sl_vtbl).get_path)(
                    raw_sl,
                    buf.as_mut_ptr(),
                    buf.len() as i32,
                    std::ptr::null_mut(),
                    SLGP_RAWPATH,
                ) >= 0
                {
                    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    if len > 0 {
                        result = Some(std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len])));
                        got = true;
                    }
                }
                if !got {
                    buf.fill(0);
                    if ((*sl_vtbl).get_path)(
                        raw_sl,
                        buf.as_mut_ptr(),
                        buf.len() as i32,
                        std::ptr::null_mut(),
                        0,
                    ) >= 0
                    {
                        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                        if len > 0 {
                            result =
                                Some(std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len])));
                        }
                    }
                }
            }
            let _ = ((*pf_vtbl).release)(raw_pf);
        }
        let _ = ((*sl_vtbl).release)(raw_sl);
        result
    }
}

#[cfg(target_os = "windows")]
fn normalize_win_path_for_prefix(p: &Path, append_sep: bool) -> String {
    let raw = p.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let mut s = stripped.replace('/', "\\").to_ascii_lowercase();
    while s.ends_with('\\') {
        s.pop();
    }
    if append_sep && !s.is_empty() {
        s.push('\\');
    }
    s
}

/// Удаляет устаревшие ярлыки `Firefox*.lnk` в каталоге `programs_dir` (корень + прямые подпапки),
/// ТОЛЬКО если их `TargetPath` указывает внутрь `project_root\runtime\`.
/// Никогда не затрагивает сторонний системный Firefox вне `project_root`!
#[cfg(target_os = "windows")]
pub(crate) fn remove_stale_runtime_firefox_shortcuts_in(
    programs_dir: &Path,
    project_root: &Path,
) -> usize {
    if !programs_dir.is_dir() {
        return 0;
    }
    init_com_for_thread();
    let runtime_dir = project_root.join("runtime");
    let mut runtime_prefixes = vec![normalize_win_path_for_prefix(&runtime_dir, true)];
    if let Ok(canon) = std::fs::canonicalize(&runtime_dir) {
        let cp = normalize_win_path_for_prefix(&canon, true);
        if !runtime_prefixes.contains(&cp) {
            runtime_prefixes.push(cp);
        }
    }

    let mut scan_dirs = vec![programs_dir.to_path_buf()];
    if let Ok(rd) = std::fs::read_dir(programs_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                scan_dirs.push(p);
            }
        }
    }

    let mut removed = 0usize;
    for dir in scan_dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let is_lnk = path
                .extension()
                .and_then(|e| e.to_str())
                .map_or(false, |e| e.eq_ignore_ascii_case("lnk"));
            if !is_lnk {
                continue;
            }
            let name_lc = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.to_ascii_lowercase())
                .unwrap_or_default();
            if !name_lc.contains("firefox") {
                continue;
            }
            let Some(target) = read_shortcut_target_path(&path) else {
                continue;
            };
            let target_raw = normalize_win_path_for_prefix(&target, false);
            let target_canon = std::fs::canonicalize(&target)
                .ok()
                .map(|c| normalize_win_path_for_prefix(&c, false));
            let points_into_runtime = runtime_prefixes.iter().any(|pref| {
                target_raw.starts_with(pref)
                    || target_canon
                        .as_ref()
                        .map_or(false, |tc| tc.starts_with(pref))
            });
            if points_into_runtime && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

/// Сканирует `%APPDATA%\Microsoft\Windows\Start Menu\Programs` (корень и прямые подпапки) и удаляет
/// устаревшие ярлыки `Firefox*.lnk`, указывающие на `project_root\runtime\*` (перебивающие `MuiCache`
/// в Диспетчере задач Windows 11). Никогда не трогает ярлыки стороннего Firefox!
#[cfg(target_os = "windows")]
pub fn remove_stale_runtime_firefox_shortcuts(project_root: &Path) {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let programs_dir = std::path::PathBuf::from(appdata)
            .join(r"Microsoft\Windows\Start Menu\Programs");
        let _ = remove_stale_runtime_firefox_shortcuts_in(&programs_dir, project_root);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn remove_stale_runtime_firefox_shortcuts(_project_root: &Path) {}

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

    // 4. Очистка устаревших Firefox*.lnk на наш runtime + ярлык в Меню «Пуск» с AUMID = LittleChrome.Browser + MuiCache
    init_com_for_thread();
    remove_stale_runtime_firefox_shortcuts(install_dir);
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

pub const BRANDED_VISIBLE_TARGET_HITS: u8 = 3;

pub fn all_windows_branded(seen: &std::collections::HashMap<usize, (u8, bool)>) -> bool {
    let mut has_visible = false;
    for &(hits, is_visible) in seen.values() {
        if is_visible {
            has_visible = true;
            if hits < BRANDED_VISIBLE_TARGET_HITS {
                return false;
            }
        } else if hits < 1 {
            return false;
        }
    }
    has_visible
}

#[cfg(target_os = "windows")]
pub fn rebrand_browser_windows(
    icons: Option<&WindowIconHandles>,
    identity: Option<&TaskbarIdentity>,
    seen_counts: &mut std::collections::HashMap<usize, (u8, bool)>,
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
        seen: &'a mut std::collections::HashMap<usize, (u8, bool)>,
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
        let mut title_drifted = false;
        if is_visible {
            let len = GetWindowTextLengthW(hwnd);
            if len > 0 && len <= 2048 {
                let mut buf = vec![0u16; (len + 1) as usize];
                let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
                if copied > 0 {
                    let title = String::from_utf16_lossy(&buf[..copied as usize]);
                    if let Some(new_title) = rewrite_window_title(&title) {
                        title_drifted = true;
                        let mut wide: Vec<u16> = new_title.encode_utf16().collect();
                        wide.push(0);
                        SetWindowTextW(hwnd, wide.as_ptr());
                    }
                }
            }
        }

        // Применяем иконку и AppUserModelID/RelaunchCommand даже до первого кадра показа окна,
        // а после достижения BRANDED_VISIBLE_TARGET_HITS пропускаем лишние COM/иконочные вызовы,
        // пока заголовок окна не сбился обратно на сторонний брендинг.
        if lparam != 0 {
            let ctx = &mut *(lparam as *mut EnumCtx);
            let key = hwnd as usize;
            let entry = ctx.seen.entry(key).or_insert((0, is_visible));
            entry.1 = is_visible;
            let target_hits: u8 = if is_visible {
                BRANDED_VISIBLE_TARGET_HITS
            } else {
                1
            };
            let needs_initial_brand = entry.0 < target_hits;
            if needs_initial_brand || title_drifted {
                if needs_initial_brand {
                    entry.0 += 1;
                }
                if !ctx.small_icon.is_null() {
                    SendNotifyMessageW(hwnd, WM_SETICON, ICON_SMALL, ctx.small_icon as LPARAM);
                }
                if !ctx.big_icon.is_null() {
                    SendNotifyMessageW(hwnd, WM_SETICON, ICON_BIG, ctx.big_icon as LPARAM);
                }
                if let Some(id) = ctx.identity {
                    if needs_initial_brand || !window_has_expected_app_id(hwnd, &id.app_id) {
                        apply_window_taskbar_identity(hwnd, id);
                    }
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
    _seen_counts: &mut std::collections::HashMap<usize, (u8, bool)>,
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

/// Проверяет, относится ли имя родительского процесса к безопасной системной оболочке,
/// терминалу, установщику или самому `LittleChrome` (не требует отвязки от Job Object).
pub fn is_safe_parent_name(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "explorer.exe"
            | "svchost.exe"
            | "runtimebroker.exe"
            | "sihost.exe"
            | "taskhostw.exe"
            | "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "windowsterminal.exe"
            | "conhost.exe"
            | "littlechrome.exe"
            | "littlechrome-setup-x64.exe"
            | "littlechrome-setup.exe"
            | "uninstall.exe"
            | "cargo.exe"
            | "rustc.exe"
    )
}

/// Проверяет, является ли родительский процесс сторонним GUI-приложением (мессенджер / лаунчер),
/// из которого `LittleChrome` должен отвязаться в дерево `explorer.exe`.
pub fn is_known_host_app_name(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "discord.exe"
            | "discordptb.exe"
            | "discordcanary.exe"
            | "telegram.exe"
            | "steam.exe"
            | "steamwebhelper.exe"
            | "slack.exe"
            | "teams.exe"
            | "ms-teams.exe"
            | "whatsapp.exe"
            | "viber.exe"
            | "element.exe"
            | "signal.exe"
            | "skype.exe"
            | "epicgameslauncher.exe"
    )
}

/// Форматирует аргументы командной строки Windows по правилам `CommandLineToArgvW`.
pub fn format_windows_cmdline_args(args: &[String]) -> String {
    let mut out = String::new();
    for (idx, arg) in args.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let needs_quotes = arg.is_empty()
            || arg
                .chars()
                .any(|c| c == ' ' || c == '\t' || c == '"' || c == '\n' || c == '\r');
        if !needs_quotes {
            out.push_str(arg);
            continue;
        }
        out.push('"');
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            if ch == '\\' {
                backslashes += 1;
            } else if ch == '"' {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            } else {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\');
        }
        out.push('"');
    }
    out
}

#[cfg(target_os = "windows")]
mod win_detach {
    use super::format_windows_cmdline_args;
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, Stdio};

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;
    const CLSCTX_LOCAL_SERVER: u32 = 0x4;
    const SWC_DESKTOP: i32 = 8;
    const SWFO_NEEDDISPATCH: i32 = 1;
    const SVGIO_BACKGROUND: u32 = 0;
    const VT_EMPTY: u16 = 0;
    const VT_I4: u16 = 3;
    const VT_BSTR: u16 = 8;
    const SW_SHOWNORMAL: usize = 1;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Guid {
        pub data1: u32,
        pub data2: u16,
        pub data3: u16,
        pub data4: [u8; 8],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct ComVariant {
        pub vt: u16,
        pub r1: u16,
        pub r2: u16,
        pub r3: u16,
        pub val1: usize,
        pub val2: usize,
    }

    #[repr(C)]
    pub struct ProcessEntry32W {
        pub dw_size: u32,
        pub cnt_usage: u32,
        pub th32_process_id: u32,
        pub th32_default_heap_id: usize,
        pub th32_module_id: u32,
        pub cnt_threads: u32,
        pub th32_parent_process_id: u32,
        pub pc_pri_class_base: i32,
        pub dw_flags: u32,
        pub sz_exe_file: [u16; 260],
    }

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IShellWindowsVtbl {
        unk: IUnknownVtbl,
        _disp: [*const c_void; 4],
        _methods: [*const c_void; 8],
        find_window_sw: unsafe extern "system" fn(
            *mut c_void,
            *mut ComVariant,
            *mut ComVariant,
            i32,
            *mut i32,
            i32,
            *mut *mut c_void,
        ) -> i32,
    }

    #[repr(C)]
    struct IServiceProviderVtbl {
        unk: IUnknownVtbl,
        query_service: unsafe extern "system" fn(
            *mut c_void,
            *const Guid,
            *const Guid,
            *mut *mut c_void,
        ) -> i32,
    }

    #[repr(C)]
    struct IShellBrowserVtbl {
        unk: IUnknownVtbl,
        _ole_win: [*const c_void; 2],
        _methods: [*const c_void; 10],
        query_active_shell_view: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct IShellViewVtbl {
        unk: IUnknownVtbl,
        _ole_win: [*const c_void; 2],
        _methods: [*const c_void; 10],
        get_item_object:
            unsafe extern "system" fn(*mut c_void, u32, *const Guid, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct IShellFolderViewDualVtbl {
        unk: IUnknownVtbl,
        _disp: [*const c_void; 4],
        get_application: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct IShellDispatch2Vtbl {
        unk: IUnknownVtbl,
        _disp: [*const c_void; 4],
        _shell_disp: [*const c_void; 23],
        _is_restricted: *const c_void,
        shell_execute: unsafe extern "system" fn(
            *mut c_void,
            *mut u16,
            ComVariant,
            ComVariant,
            ComVariant,
            ComVariant,
        ) -> i32,
    }

    // CLSID_ShellWindows = {9BA05972-F6A8-11CF-A442-00A0C90A8F39}
    const CLSID_SHELL_WINDOWS: Guid = Guid {
        data1: 0x9BA0_5972,
        data2: 0xF6A8,
        data3: 0x11CF,
        data4: [0xA4, 0x42, 0x00, 0xA0, 0xC9, 0x0A, 0x8F, 0x39],
    };
    // IID_IShellWindows = {85CB6900-4D95-11CF-960C-0080C7F4EE85}
    const IID_SHELL_WINDOWS: Guid = Guid {
        data1: 0x85CB_6900,
        data2: 0x4D95,
        data3: 0x11CF,
        data4: [0x96, 0x0C, 0x00, 0x80, 0xC7, 0xF4, 0xEE, 0x85],
    };
    // IID_IDispatch = {00020400-0000-0000-C000-000000000046}
    const IID_IDISPATCH: Guid = Guid {
        data1: 0x0002_0400,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    // IID_IServiceProvider = {6D5140C1-7436-11CE-8034-00AA006009FA}
    const IID_SERVICE_PROVIDER: Guid = Guid {
        data1: 0x6D51_40C1,
        data2: 0x7436,
        data3: 0x11CE,
        data4: [0x80, 0x34, 0x00, 0xAA, 0x00, 0x60, 0x09, 0xFA],
    };
    // SID_STopLevelBrowser = {4C96BE40-915C-11CF-99D3-00AA004AE837}
    const SID_TOP_LEVEL_BROWSER: Guid = Guid {
        data1: 0x4C96_BE40,
        data2: 0x915C,
        data3: 0x11CF,
        data4: [0x99, 0xD3, 0x00, 0xAA, 0x00, 0x4A, 0xE8, 0x37],
    };
    // IID_IShellBrowser = {000214E2-0000-0000-C000-000000000046}
    const IID_SHELL_BROWSER: Guid = Guid {
        data1: 0x0002_14E2,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    // IID_IShellFolderViewDual = {E7A1AF80-4D96-11CF-960C-0080C7F4EE85}
    const IID_SHELL_FOLDER_VIEW_DUAL: Guid = Guid {
        data1: 0xE7A1_AF80,
        data2: 0x4D96,
        data3: 0x11CF,
        data4: [0x96, 0x0C, 0x00, 0x80, 0xC7, 0xF4, 0xEE, 0x85],
    };
    // IID_IShellDispatch2 = {A4C6892C-3BA9-11D2-9DEA-00C04FB16162}
    const IID_SHELL_DISPATCH2: Guid = Guid {
        data1: 0xA4C6_892C,
        data2: 0x3BA9,
        data3: 0x11D2,
        data4: [0x9D, 0xEA, 0x00, 0xC0, 0x4F, 0xB1, 0x61, 0x62],
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentProcessId() -> u32;
        fn IsProcessInJob(h_proc: *mut c_void, h_job: *mut c_void, result: *mut i32) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
        fn Process32FirstW(h_snap: *mut c_void, pe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snap: *mut c_void, pe: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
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

    #[link(name = "oleaut32")]
    extern "system" {
        fn SysAllocString(psz: *const u16) -> *mut u16;
        fn SysFreeString(bstr: *mut u16);
    }

    unsafe fn release_com(ptr: *mut c_void) {
        if !ptr.is_null() {
            let vtbl = *(ptr as *const *const IUnknownVtbl);
            let _ = ((*vtbl).release)(ptr);
        }
    }

    pub fn is_current_process_in_job() -> bool {
        let mut in_job: i32 = 0;
        unsafe {
            IsProcessInJob(GetCurrentProcess(), std::ptr::null_mut(), &mut in_job) != 0
                && in_job != 0
        }
    }

    pub fn parent_process_name() -> Option<String> {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap == INVALID_HANDLE_VALUE {
                return None;
            }
            let my_pid = GetCurrentProcessId();
            let mut pe = ProcessEntry32W {
                dw_size: std::mem::size_of::<ProcessEntry32W>() as u32,
                cnt_usage: 0,
                th32_process_id: 0,
                th32_default_heap_id: 0,
                th32_module_id: 0,
                cnt_threads: 0,
                th32_parent_process_id: 0,
                pc_pri_class_base: 0,
                dw_flags: 0,
                sz_exe_file: [0u16; 260],
            };

            let mut entries: Vec<(u32, u32, String)> = Vec::new();
            if Process32FirstW(snap, &mut pe) != 0 {
                loop {
                    let len = pe
                        .sz_exe_file
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(pe.sz_exe_file.len());
                    let name = String::from_utf16_lossy(&pe.sz_exe_file[..len]);
                    entries.push((pe.th32_process_id, pe.th32_parent_process_id, name));
                    if Process32NextW(snap, &mut pe) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);

            let parent_pid = entries
                .iter()
                .find(|(pid, _, _)| *pid == my_pid)
                .map(|(_, ppid, _)| *ppid)?;
            entries
                .into_iter()
                .find(|(pid, _, _)| *pid == parent_pid)
                .map(|(_, _, name)| name)
        }
    }

    fn alloc_bstr(s: &str) -> *mut u16 {
        let mut wide: Vec<u16> = s.encode_utf16().collect();
        wide.push(0);
        unsafe { SysAllocString(wide.as_ptr()) }
    }

    fn try_explorer_com_shell_execute(exe_path: &Path, args: &[String]) -> bool {
        super::init_com_for_thread();
        let file_str = exe_path.to_string_lossy().to_string();
        let dir_str = exe_path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let args_str = format_windows_cmdline_args(args);

        unsafe {
            let mut p_shell_windows: *mut c_void = std::ptr::null_mut();
            let hr = CoCreateInstance(
                &CLSID_SHELL_WINDOWS,
                std::ptr::null_mut(),
                CLSCTX_LOCAL_SERVER,
                &IID_SHELL_WINDOWS,
                &mut p_shell_windows,
            );
            if hr < 0 || p_shell_windows.is_null() {
                return false;
            }

            let mut v_empty1 = ComVariant {
                vt: VT_EMPTY,
                ..Default::default()
            };
            let mut v_empty2 = ComVariant {
                vt: VT_EMPTY,
                ..Default::default()
            };
            let mut hwnd: i32 = 0;
            let mut p_disp_browser: *mut c_void = std::ptr::null_mut();
            let sw_vtbl = *(p_shell_windows as *const *const IShellWindowsVtbl);
            let hr_find = ((*sw_vtbl).find_window_sw)(
                p_shell_windows,
                &mut v_empty1,
                &mut v_empty2,
                SWC_DESKTOP,
                &mut hwnd,
                SWFO_NEEDDISPATCH,
                &mut p_disp_browser,
            );
            release_com(p_shell_windows);
            if hr_find < 0 || p_disp_browser.is_null() {
                return false;
            }

            let mut p_sp: *mut c_void = std::ptr::null_mut();
            let disp_vtbl = *(p_disp_browser as *const *const IUnknownVtbl);
            let hr_sp = ((*disp_vtbl).query_interface)(
                p_disp_browser,
                &IID_SERVICE_PROVIDER,
                &mut p_sp,
            );
            release_com(p_disp_browser);
            if hr_sp < 0 || p_sp.is_null() {
                return false;
            }

            let mut p_browser: *mut c_void = std::ptr::null_mut();
            let sp_vtbl = *(p_sp as *const *const IServiceProviderVtbl);
            let hr_sb = ((*sp_vtbl).query_service)(
                p_sp,
                &SID_TOP_LEVEL_BROWSER,
                &IID_SHELL_BROWSER,
                &mut p_browser,
            );
            release_com(p_sp);
            if hr_sb < 0 || p_browser.is_null() {
                return false;
            }

            let mut p_view: *mut c_void = std::ptr::null_mut();
            let sb_vtbl = *(p_browser as *const *const IShellBrowserVtbl);
            let hr_sv = ((*sb_vtbl).query_active_shell_view)(p_browser, &mut p_view);
            release_com(p_browser);
            if hr_sv < 0 || p_view.is_null() {
                return false;
            }

            let mut p_disp_view: *mut c_void = std::ptr::null_mut();
            let sv_vtbl = *(p_view as *const *const IShellViewVtbl);
            let hr_item = ((*sv_vtbl).get_item_object)(
                p_view,
                SVGIO_BACKGROUND,
                &IID_IDISPATCH,
                &mut p_disp_view,
            );
            release_com(p_view);
            if hr_item < 0 || p_disp_view.is_null() {
                return false;
            }

            let mut p_folder_view: *mut c_void = std::ptr::null_mut();
            let dv_vtbl = *(p_disp_view as *const *const IUnknownVtbl);
            let hr_fv = ((*dv_vtbl).query_interface)(
                p_disp_view,
                &IID_SHELL_FOLDER_VIEW_DUAL,
                &mut p_folder_view,
            );
            release_com(p_disp_view);
            if hr_fv < 0 || p_folder_view.is_null() {
                return false;
            }

            let mut p_disp_app: *mut c_void = std::ptr::null_mut();
            let fv_vtbl = *(p_folder_view as *const *const IShellFolderViewDualVtbl);
            let hr_app = ((*fv_vtbl).get_application)(p_folder_view, &mut p_disp_app);
            release_com(p_folder_view);
            if hr_app < 0 || p_disp_app.is_null() {
                return false;
            }

            let mut p_dispatch2: *mut c_void = std::ptr::null_mut();
            let da_vtbl = *(p_disp_app as *const *const IUnknownVtbl);
            let hr_d2 = ((*da_vtbl).query_interface)(
                p_disp_app,
                &IID_SHELL_DISPATCH2,
                &mut p_dispatch2,
            );
            release_com(p_disp_app);
            if hr_d2 < 0 || p_dispatch2.is_null() {
                return false;
            }

            let bstr_file = alloc_bstr(&file_str);
            let bstr_args = alloc_bstr(&args_str);
            let bstr_dir = alloc_bstr(&dir_str);
            let bstr_op = alloc_bstr("open");

            let v_args = ComVariant {
                vt: VT_BSTR,
                val1: bstr_args as usize,
                ..Default::default()
            };
            let v_dir = ComVariant {
                vt: VT_BSTR,
                val1: bstr_dir as usize,
                ..Default::default()
            };
            let v_op = ComVariant {
                vt: VT_BSTR,
                val1: bstr_op as usize,
                ..Default::default()
            };
            let v_show = ComVariant {
                vt: VT_I4,
                val1: SW_SHOWNORMAL,
                ..Default::default()
            };

            let d2_vtbl = *(p_dispatch2 as *const *const IShellDispatch2Vtbl);
            let hr_exec =
                ((*d2_vtbl).shell_execute)(p_dispatch2, bstr_file, v_args, v_dir, v_op, v_show);

            if !bstr_file.is_null() {
                SysFreeString(bstr_file);
            }
            if !bstr_args.is_null() {
                SysFreeString(bstr_args);
            }
            if !bstr_dir.is_null() {
                SysFreeString(bstr_dir);
            }
            if !bstr_op.is_null() {
                SysFreeString(bstr_op);
            }
            release_com(p_dispatch2);

            hr_exec >= 0
        }
    }

    pub fn detach_via_explorer_or_breakaway(exe_path: &Path, orig_args: &[String]) -> bool {
        let mut relaunch_args = Vec::with_capacity(orig_args.len() + 1);
        relaunch_args.push("--lc-detached".to_string());
        for a in orig_args {
            if a != "--lc-detached" {
                relaunch_args.push(a.clone());
            }
        }

        // 1. Основной путь: перезапуск через Explorer COM (`IShellDispatch2::ShellExecute`),
        //    чтобы родителем стал `explorer.exe` полностью вне Job Object Discord/Telegram/Steam!
        if try_explorer_com_shell_execute(exe_path, &relaunch_args) {
            return true;
        }

        // 2. Резервный путь: `CreateProcessW` с `CREATE_BREAKAWAY_FROM_JOB | CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS`
        let mut cmd = Command::new(exe_path);
        cmd.args(&relaunch_args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(
                CREATE_BREAKAWAY_FROM_JOB | CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS,
            );
        if cmd.spawn().is_ok() {
            return true;
        }

        let mut fallback = Command::new(exe_path);
        fallback
            .args(&relaunch_args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
        fallback.spawn().is_ok()
    }
}

/// Возвращает `true`, если родительский процесс — `explorer.exe`, системная оболочка, терминал,
/// установщик или сам `LittleChrome`. Возвращает `false`, если запуск пришёл из стороннего
/// приложения (Discord / Telegram / Steam и т.п. или из чужого Job Object) и нужна отвязка.
#[cfg(target_os = "windows")]
pub fn is_parent_explorer_or_self() -> bool {
    let Some(parent_name) = win_detach::parent_process_name() else {
        return true;
    };
    if is_safe_parent_name(&parent_name) {
        return true;
    }
    !(is_known_host_app_name(&parent_name) || win_detach::is_current_process_in_job())
}

#[cfg(not(target_os = "windows"))]
pub fn is_parent_explorer_or_self() -> bool {
    true
}

#[cfg(target_os = "windows")]
pub fn detach_via_explorer_or_breakaway(exe_path: &Path, orig_args: &[String]) -> bool {
    win_detach::detach_via_explorer_or_breakaway(exe_path, orig_args)
}

#[cfg(not(target_os = "windows"))]
pub fn detach_via_explorer_or_breakaway(_exe_path: &Path, _orig_args: &[String]) -> bool {
    false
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

    #[test]
    fn test_all_windows_branded_handles_hidden_and_visible_windows() {
        let mut seen = std::collections::HashMap::new();
        assert!(!all_windows_branded(&seen));

        // Only hidden window branded once: still false until a visible window appears
        seen.insert(1usize, (1u8, false));
        assert!(!all_windows_branded(&seen));

        // Visible window with < BRANDED_VISIBLE_TARGET_HITS hits: still false
        seen.insert(2usize, (BRANDED_VISIBLE_TARGET_HITS - 1, true));
        assert!(!all_windows_branded(&seen));

        // Visible window hits BRANDED_VISIBLE_TARGET_HITS while hidden window stays capped at 1 -> true!
        seen.insert(2usize, (BRANDED_VISIBLE_TARGET_HITS, true));
        assert!(all_windows_branded(&seen));

        // Second hidden window unbranded -> false
        seen.insert(3usize, (0u8, false));
        assert!(!all_windows_branded(&seen));
    }

    #[test]
    fn test_parent_classification_and_cmdline_quoting() {
        assert!(is_safe_parent_name("explorer.exe"));
        assert!(is_safe_parent_name("EXPLORER.EXE"));
        assert!(is_safe_parent_name("powershell.exe"));
        assert!(is_safe_parent_name("LittleChrome-Setup-x64.exe"));
        assert!(!is_safe_parent_name("Discord.exe"));
        assert!(!is_safe_parent_name("Telegram.exe"));

        assert!(is_known_host_app_name("Discord.exe"));
        assert!(is_known_host_app_name("Telegram.exe"));
        assert!(is_known_host_app_name("Steam.exe"));
        assert!(!is_known_host_app_name("explorer.exe"));

        let args = vec![
            "--lc-detached".to_string(),
            "https://example.com/a?b=1&c=2".to_string(),
            r"C:\My Docs\page 1.html".to_string(),
            r#"say "hi""#.to_string(),
        ];
        assert_eq!(
            format_windows_cmdline_args(&args),
            r#"--lc-detached https://example.com/a?b=1&c=2 "C:\My Docs\page 1.html" "say \"hi\"""#
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_win_detach_abi_and_parent_probe() {
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(std::mem::size_of::<win_detach::ComVariant>(), 24);
            assert_eq!(std::mem::size_of::<win_detach::ProcessEntry32W>(), 568);
        }
        assert!(win_detach::parent_process_name().is_some());
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_remove_stale_runtime_firefox_shortcuts_safety() {
        init_com_for_thread();
        let base = std::env::temp_dir().join(format!(
            "lc_stale_lnk_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let project_root = base.join("LittleChrome");
        let runtime_dir = project_root.join("runtime");
        let external_dir = base.join("ExternalFirefox");
        let programs_dir = base.join("Programs");
        let sub_dir = programs_dir.join("Mozilla");
        std::fs::create_dir_all(&runtime_dir).unwrap();
        std::fs::create_dir_all(&external_dir).unwrap();
        std::fs::create_dir_all(&sub_dir).unwrap();

        let rt_ff = runtime_dir.join("firefox.exe");
        let rt_priv = runtime_dir.join("private_browsing.exe");
        let ext_ff = external_dir.join("firefox.exe");
        let dummy_ico = project_root.join("icon.ico");
        std::fs::write(&rt_ff, b"rt").unwrap();
        std::fs::write(&rt_priv, b"priv").unwrap();
        std::fs::write(&ext_ff, b"ext").unwrap();
        std::fs::write(&dummy_ico, b"").unwrap();

        let stale_top = programs_dir.join("Firefox Developer Edition.lnk");
        let stale_sub = sub_dir.join("Приватный просмотр Firefox Developer Edition.lnk");
        let external_lnk = programs_dir.join("Firefox.lnk");
        let lc_lnk = programs_dir.join("LittleChrome.lnk");

        create_branded_shortcut(&stale_top, &rt_ff, &runtime_dir, &dummy_ico, "FF.Dev", "FF")
            .unwrap();
        create_branded_shortcut(&stale_sub, &rt_priv, &runtime_dir, &dummy_ico, "FF.Priv", "FF")
            .unwrap();
        create_branded_shortcut(&external_lnk, &ext_ff, &external_dir, &dummy_ico, "FF.Ext", "FF")
            .unwrap();
        create_branded_shortcut(
            &lc_lnk,
            &rt_ff,
            &project_root,
            &dummy_ico,
            "LittleChrome.Browser",
            "LittleChrome",
        )
        .unwrap();

        let removed = remove_stale_runtime_firefox_shortcuts_in(&programs_dir, &project_root);
        assert_eq!(removed, 2, "Must remove exactly the 2 Firefox*.lnk targeting project_root\\runtime");
        assert!(!stale_top.exists(), "Top-level stale runtime Firefox*.lnk must be removed");
        assert!(!stale_sub.exists(), "Subfolder stale runtime Firefox*.lnk must be removed");
        assert!(external_lnk.exists(), "External standalone Firefox.lnk must NEVER be removed");
        assert!(lc_lnk.exists(), "LittleChrome.lnk must NEVER be removed");

        let _ = std::fs::remove_dir_all(&base);
    }
}
