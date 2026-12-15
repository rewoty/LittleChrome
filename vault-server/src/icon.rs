//! Менеджер пользовательской иконки LittleChrome (Windows):
//! - Собирает полноценный многоразмерный `.ico` (16/32/48/64 BGRA DIB + 256 PNG) из любого
//!   изображения, выбранного в настройках браузера (`.ico`, `.png`, `.jpg`, `.webp`, `.svg`).
//! - Обновляет иконку ВЕЗДЕ за один клик:
//!   1. `assets\littlechrome.ico` + кэш-бастинг `assets\littlechrome_active_<ver>.ico`
//!   2. `profile\chrome\icons\default\main-window.ico`
//!   3. Ресурсы `RT_GROUP_ICON` / `RT_ICON` внутри самого `LittleChrome.exe` (даже если он запущен!)
//!   4. Ярлыки Рабочего стола, Меню «Пуск» и закреплённый ярлык Панели задач (`.lnk`)
//!   5. Реестр Windows (`DefaultIcon`, `ApplicationIcon`, `DisplayIcon`)
//!   6. Живые открытые окна браузера (`WM_SETICON` + `PKEY_AppUserModel_RelaunchIconResource`)
//!   7. Мгновенный сброс кэша иконок Windows Explorer (`SHChangeNotify`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct RgbaFrameInput {
    pub size: u32,
    pub rgba_base64: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApplyIconRequest {
    #[serde(default)]
    pub icon_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub preview_data_url: String,
    #[serde(default)]
    pub png256_base64: String,
    #[serde(default)]
    pub frames: Vec<RgbaFrameInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedIconState {
    pub icon_id: String,
    pub label: String,
    pub preview_data_url: String,
    pub version: u64,
    #[serde(default)]
    pub active_ico_path: String,
}

impl Default for SavedIconState {
    fn default() -> Self {
        Self {
            icon_id: "default".to_string(),
            label: "По умолчанию (LittleChrome)".to_string(),
            preview_data_url: String::new(),
            version: 0,
            active_ico_path: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ApplyIconReport {
    pub ok: bool,
    pub icon_id: String,
    pub label: String,
    pub preview_data_url: String,
    pub version: u64,
    pub updated_exe: bool,
    pub updated_shortcuts: usize,
    pub updated_windows: usize,
    pub updated_registry: bool,
    pub message: String,
}

pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let clean = input
        .split_once("base64,")
        .map(|(_, b)| b)
        .unwrap_or(input);
    let mut out = Vec::with_capacity((clean.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;

    for b in clean.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\r' | b'\n' | b'\t' => continue,
            _ => return Err(format!("Некорректный символ base64: 0x{b:02x}")),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

/// Кодирует RGBA-пиксели (top-down) в 32-битный Windows ICO DIB (BITMAPINFOHEADER 40B + bottom-up BGRA + AND-маска).
pub fn encode_ico_dib_entry(size: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = (size as usize)
        .checked_mul(size as usize)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| "Переполнение размера иконки".to_string())?;
    if rgba.len() != expected || size == 0 || size > 256 {
        return Err(format!(
            "Неверный размер кадра {size}x{size}: получено {} байт, ожидалось {expected}",
            rgba.len()
        ));
    }

    let w = size as usize;
    let h = size as usize;
    let and_stride = ((w + 31) / 32) * 4;
    let and_size = and_stride * h;
    let pixel_bytes = w * h * 4;
    let mut out = Vec::with_capacity(40 + pixel_bytes + and_size);

    // BITMAPINFOHEADER (40 bytes)
    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (color + AND mask)
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    out.extend_from_slice(&((pixel_bytes + and_size) as u32).to_le_bytes()); // biSizeImage
    out.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    out.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    // Bottom-up BGRA pixel rows
    for y in (0..h).rev() {
        let row_start = y * w * 4;
        for x in 0..w {
            let p = row_start + x * 4;
            let r = rgba[p];
            let g = rgba[p + 1];
            let b = rgba[p + 2];
            let a = rgba[p + 3];
            out.push(b);
            out.push(g);
            out.push(r);
            out.push(a);
        }
    }

    // Bottom-up 1bpp AND mask (1 = transparent when alpha < 16)
    for y in (0..h).rev() {
        let mut row = vec![0u8; and_stride];
        let row_start = y * w * 4;
        for x in 0..w {
            let a = rgba[row_start + x * 4 + 3];
            if a < 16 {
                row[x / 8] |= 1u8 << (7 - (x % 8));
            }
        }
        out.extend_from_slice(&row);
    }

    Ok(out)
}

/// Собирает стандартный многоразмерный `.ico` файл из DIB-кадров (16/32/48/64) и опционального PNG (256x256).
pub fn build_multi_size_ico(
    dib_frames: &[(u32, Vec<u8>)],
    png256: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let mut images: Vec<(u8, u8, Vec<u8>)> = Vec::new();
    for (size, rgba) in dib_frames {
        let dib = encode_ico_dib_entry(*size, rgba)?;
        let dim = if *size >= 256 { 0u8 } else { *size as u8 };
        images.push((dim, dim, dib));
    }
    if let Some(png) = png256 {
        if png.len() >= 8 && &png[..8] == b"\x89PNG\r\n\x1a\n" {
            images.push((0u8, 0u8, png.to_vec()));
        }
    }
    if images.is_empty() {
        return Err("Не передано ни одного корректного кадра иконки".to_string());
    }

    let count = images.len() as u16;
    let header_len = 6 + (images.len() * 16);
    let total_len: usize = header_len + images.iter().map(|i| i.2.len()).sum::<usize>();
    let mut ico = Vec::with_capacity(total_len);

    // ICONDIR
    ico.extend_from_slice(&0u16.to_le_bytes()); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // type = ICO
    ico.extend_from_slice(&count.to_le_bytes());

    let mut offset = header_len as u32;
    for (w, h, data) in &images {
        ico.push(*w);
        ico.push(*h);
        ico.push(0); // color count
        ico.push(0); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bit count
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, _, data) in images {
        ico.extend_from_slice(&data);
    }

    Ok(ico)
}

pub fn resolve_install_root() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        while let Some(d) = dir {
            if d.join("firefox-profile").is_dir() && d.join("assets").is_dir() {
                return Some(d);
            }
            dir = d.parent().map(Path::to_path_buf);
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let installed = PathBuf::from(local).join("Programs").join("LittleChrome");
        if installed.join("assets").is_dir() {
            return Some(installed);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("assets").is_dir() {
            return Some(cwd);
        }
    }
    None
}

pub fn load_saved_icon_state(data_dir: &Path) -> SavedIconState {
    let path = data_dir.join("custom_icon.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<SavedIconState>(&s).ok())
        .unwrap_or_default()
}

fn save_icon_state(data_dir: &Path, state: &SavedIconState) {
    let _ = std::fs::create_dir_all(data_dir);
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let _ = std::fs::write(data_dir.join("custom_icon.json"), json);
    }
}

pub fn apply_custom_icon(data_dir: &Path, req: &ApplyIconRequest) -> Result<ApplyIconReport, String> {
    let mut dib_frames: Vec<(u32, Vec<u8>)> = Vec::new();
    for f in &req.frames {
        if matches!(f.size, 16 | 24 | 32 | 48 | 64 | 128) && !f.rgba_base64.is_empty() {
            let rgba = decode_base64(&f.rgba_base64)?;
            dib_frames.push((f.size, rgba));
        }
    }
    let png256 = if !req.png256_base64.is_empty() {
        Some(decode_base64(&req.png256_base64)?)
    } else {
        None
    };

    let ico_bytes = build_multi_size_ico(&dib_frames, png256.as_deref())?;
    let icon_id = if req.icon_id.trim().is_empty() {
        "custom".to_string()
    } else {
        req.icon_id.trim().to_string()
    };
    let label = if req.label.trim().is_empty() {
        "Пользовательский значок".to_string()
    } else {
        req.label.trim().to_string()
    };

    install_ico_bytes_everywhere(
        data_dir,
        &ico_bytes,
        &icon_id,
        &label,
        &req.preview_data_url,
    )
}

/// Применяет встроенный пресет иконки, отрендеренный в Rust (`engine::bootstrap_core::build_preset_frames`),
/// через тот же конвейер `.ico` + `LittleChrome.exe` + ярлыки + реестр + живые окна, что и `apply_custom_icon`.
pub fn apply_preset_icon(
    data_dir: &Path,
    payload: &engine::bootstrap_core::RenderedPresetPayload,
) -> Result<ApplyIconReport, String> {
    let ico_bytes = build_multi_size_ico(&payload.frames, Some(&payload.png256_bytes))?;
    install_ico_bytes_everywhere(
        data_dir,
        &ico_bytes,
        &payload.icon_id,
        &payload.label,
        &payload.preview_data_url,
    )
}

pub fn reset_to_default_icon(data_dir: &Path) -> Result<ApplyIconReport, String> {
    let root = resolve_install_root().ok_or_else(|| "Не найдена папка установки LittleChrome".to_string())?;
    let backup = root.join("assets").join("littlechrome-default.ico");
    let primary = root.join("assets").join("littlechrome.ico");
    let src = if backup.is_file() { backup } else { primary };
    let ico_bytes =
        std::fs::read(&src).map_err(|e| format!("Не удалось прочитать исходную иконку: {e}"))?;
    install_ico_bytes_everywhere(
        data_dir,
        &ico_bytes,
        "default",
        "По умолчанию (LittleChrome)",
        "",
    )
}

fn install_ico_bytes_everywhere(
    data_dir: &Path,
    ico_bytes: &[u8],
    icon_id: &str,
    label: &str,
    preview_data_url: &str,
) -> Result<ApplyIconReport, String> {
    let root = resolve_install_root().ok_or_else(|| "Не найдена папка установки LittleChrome".to_string())?;
    let assets_dir = root.join("assets");
    let _ = std::fs::create_dir_all(&assets_dir);

    let main_ico = assets_dir.join("littlechrome.ico");
    let backup_ico = assets_dir.join("littlechrome-default.ico");
    if !backup_ico.is_file() && main_ico.is_file() {
        let _ = std::fs::copy(&main_ico, &backup_ico);
    }

    // 1. Записываем основной `assets\littlechrome.ico` + версию с уникальным именем
    //    (обходит упрямый кэш иконок Windows Explorer на рабочем столе и панели задач мгновенно!)
    std::fs::write(&main_ico, ico_bytes)
        .map_err(|e| format!("Не удалось сохранить {}: {e}", main_ico.display()))?;

    let prev = load_saved_icon_state(data_dir);
    let version = prev.version.saturating_add(1);
    let versioned_ico = assets_dir.join(format!("littlechrome_active_{version}.ico"));
    let _ = std::fs::write(&versioned_ico, ico_bytes);
    // Удаляем старые версионные .ico
    if let Ok(entries) = std::fs::read_dir(&assets_dir) {
        for ent in entries.flatten() {
            let p = ent.path();
            if p != versioned_ico {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("littlechrome_active_") && name.ends_with(".ico") {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
        }
    }

    // 2. Копируем в `profile\chrome\icons\default\main-window.ico`
    let profile_ico_dir = data_dir
        .join("profile")
        .join("chrome")
        .join("icons")
        .join("default");
    let _ = std::fs::create_dir_all(&profile_ico_dir);
    let _ = std::fs::write(profile_ico_dir.join("main-window.ico"), ico_bytes);

    let active_ico = if versioned_ico.is_file() {
        versioned_ico
    } else {
        main_ico.clone()
    };

    // 3–6. Windows-интеграция: патч LittleChrome.exe, ярлыки, реестр, живые окна и сброс кэша Explorer
    #[cfg(target_os = "windows")]
    let (updated_exe, updated_shortcuts, updated_windows, updated_registry) =
        win_icon::apply_windows_icon_everywhere(&root, &active_ico, ico_bytes);

    #[cfg(not(target_os = "windows"))]
    let (updated_exe, updated_shortcuts, updated_windows, updated_registry) = (false, 0, 0, false);

    let saved = SavedIconState {
        icon_id: icon_id.to_string(),
        label: label.to_string(),
        preview_data_url: preview_data_url.to_string(),
        version,
        active_ico_path: active_ico.to_string_lossy().to_string(),
    };
    save_icon_state(data_dir, &saved);

    let mut parts: Vec<String> = Vec::new();
    if updated_exe {
        parts.push("LittleChrome.exe".to_string());
    }
    if updated_shortcuts > 0 {
        parts.push(format!("ярлыки ({updated_shortcuts})"));
    }
    if updated_windows > 0 {
        parts.push(format!("окна и панель задач ({updated_windows})"));
    }
    if updated_registry {
        parts.push("реестр Windows".to_string());
    }
    let message = if parts.is_empty() {
        "Значок сохранён в профиле LittleChrome.".to_string()
    } else {
        format!("Значок обновлён везде: {}.", parts.join(", "))
    };

    Ok(ApplyIconReport {
        ok: true,
        icon_id: saved.icon_id,
        label: saved.label,
        preview_data_url: saved.preview_data_url,
        version: saved.version,
        updated_exe,
        updated_shortcuts,
        updated_windows,
        updated_registry,
        message,
    })
}

#[cfg(target_os = "windows")]
mod win_icon {
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};

    fn to_wide(s: &str) -> Vec<u16> {
        let mut v: Vec<u16> = s.encode_utf16().collect();
        v.push(0);
        v
    }

    pub fn apply_windows_icon_everywhere(
        root: &Path,
        ico_path: &Path,
        ico_bytes: &[u8],
    ) -> (bool, usize, usize, bool) {
        init_com();

        let exe_path = find_launcher_exe(root);
        let updated_exe = exe_path
            .as_deref()
            .map(|p| patch_exe_icon_live_safe(p, ico_bytes))
            .unwrap_or(false);

        let updated_shortcuts = update_all_shortcuts(root, exe_path.as_deref(), ico_path);
        let updated_registry = update_registry_icons(ico_path);
        let updated_windows = update_live_windows(ico_path);

        notify_explorer_icon_change(exe_path.as_deref(), ico_path);

        (
            updated_exe,
            updated_shortcuts,
            updated_windows,
            updated_registry,
        )
    }

    fn init_com() {
        #[link(name = "ole32")]
        extern "system" {
            fn CoInitializeEx(reserved: *mut c_void, co_init: u32) -> i32;
        }
        unsafe {
            let _ = CoInitializeEx(std::ptr::null_mut(), 0x2);
        }
    }

    fn find_launcher_exe(root: &Path) -> Option<PathBuf> {
        for cand in [
            root.join("LittleChrome.exe"),
            root.join("bin").join("littlechrome.exe"),
        ] {
            if cand.is_file() {
                return Some(cand);
            }
        }
        None
    }

    /// Патчит `RT_GROUP_ICON` (#1) и `RT_ICON` в `LittleChrome.exe` (наш собственный лаунчер,
    /// НЕ подписанный `firefox.exe` -> Widevine DRM не страдает!).
    /// Если `LittleChrome.exe` сейчас запущен, Windows позволяет безопасно подменить файл на лету
    /// через `copy -> patch .new -> rename running .exe -> .exe.old -> rename .new -> .exe`!
    fn patch_exe_icon_live_safe(exe_path: &Path, ico_bytes: &[u8]) -> bool {
        if patch_pe_icon_direct(exe_path, ico_bytes) {
            return true;
        }
        // Файл занят запущенным процессом LittleChrome.exe: патчим копию и атомарно подменяем!
        let new_path = exe_path.with_extension("exe.new");
        let old_path = exe_path.with_extension("exe.old");
        let _ = std::fs::remove_file(&new_path);
        let _ = std::fs::remove_file(&old_path);
        if std::fs::copy(exe_path, &new_path).is_err() {
            return false;
        }
        if !patch_pe_icon_direct(&new_path, ico_bytes) {
            let _ = std::fs::remove_file(&new_path);
            return false;
        }
        if std::fs::rename(exe_path, &old_path).is_err() {
            let _ = std::fs::remove_file(&new_path);
            return false;
        }
        if std::fs::rename(&new_path, exe_path).is_err() {
            let _ = std::fs::rename(&old_path, exe_path);
            let _ = std::fs::remove_file(&new_path);
            return false;
        }
        true
    }

    fn patch_pe_icon_direct(exe_path: &Path, ico_bytes: &[u8]) -> bool {
        const RT_ICON: usize = 3;
        const RT_GROUP_ICON: usize = 14;
        const LANG_EN_US: u16 = 0x0409;

        #[link(name = "kernel32")]
        extern "system" {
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

        if ico_bytes.len() < 22 {
            return false;
        }
        let img_type = u16::from_le_bytes([ico_bytes[2], ico_bytes[3]]);
        let count = u16::from_le_bytes([ico_bytes[4], ico_bytes[5]]) as usize;
        if img_type != 1 || count == 0 || ico_bytes.len() < 6 + count * 16 {
            return false;
        }

        let mut grp = Vec::with_capacity(6 + count * 14);
        grp.extend_from_slice(&ico_bytes[0..6]);
        let mut frames: Vec<(u16, Vec<u8>)> = Vec::with_capacity(count);
        for i in 0..count {
            let off = 6 + i * 16;
            let bytes_in_res = u32::from_le_bytes([
                ico_bytes[off + 8],
                ico_bytes[off + 9],
                ico_bytes[off + 10],
                ico_bytes[off + 11],
            ]) as usize;
            let img_off = u32::from_le_bytes([
                ico_bytes[off + 12],
                ico_bytes[off + 13],
                ico_bytes[off + 14],
                ico_bytes[off + 15],
            ]) as usize;
            if img_off + bytes_in_res > ico_bytes.len() {
                return false;
            }
            let res_id = (i + 1) as u16;
            grp.extend_from_slice(&ico_bytes[off..off + 12]);
            grp.extend_from_slice(&res_id.to_le_bytes());
            frames.push((res_id, ico_bytes[img_off..img_off + bytes_in_res].to_vec()));
        }

        let w_exe = to_wide(&exe_path.to_string_lossy());
        unsafe {
            let h = BeginUpdateResourceW(w_exe.as_ptr(), 0);
            if h.is_null() {
                return false;
            }
            let mut ok = true;
            for (res_id, data) in &frames {
                if UpdateResourceW(
                    h,
                    RT_ICON as *const u16,
                    (*res_id as usize) as *const u16,
                    LANG_EN_US,
                    data.as_ptr() as *const c_void,
                    data.len() as u32,
                ) == 0
                {
                    ok = false;
                }
            }
            if UpdateResourceW(
                h,
                RT_GROUP_ICON as *const u16,
                1usize as *const u16,
                LANG_EN_US,
                grp.as_ptr() as *const c_void,
                grp.len() as u32,
            ) == 0
            {
                ok = false;
            }
            EndUpdateResourceW(h, if ok { 0 } else { 1 }) != 0 && ok
        }
    }

    fn update_all_shortcuts(root: &Path, exe_path: Option<&Path>, ico_path: &Path) -> usize {
        let mut targets: Vec<PathBuf> = Vec::new();
        if let Ok(appdata) = std::env::var("APPDATA") {
            let ad = PathBuf::from(&appdata);
            targets.push(ad.join(r"Microsoft\Windows\Start Menu\Programs\LittleChrome.lnk"));
            let pinned = ad.join(
                r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\LittleChrome.lnk",
            );
            if pinned.is_file() {
                targets.push(pinned);
            }
        }
        if let Ok(up) = std::env::var("USERPROFILE") {
            let u = PathBuf::from(&up);
            let desktop = u.join("Desktop").join("LittleChrome.lnk");
            if desktop.is_file() {
                targets.push(desktop);
            }
            let od_desktop = u.join("OneDrive").join("Desktop").join("LittleChrome.lnk");
            if od_desktop.is_file() {
                targets.push(od_desktop);
            }
        }

        let mut updated = 0usize;
        for lnk in targets {
            if let Some(exe) = exe_path {
                if update_or_create_shortcut(&lnk, exe, root, ico_path) {
                    updated += 1;
                }
            }
        }
        updated
    }

    fn update_or_create_shortcut(
        lnk_path: &Path,
        target_exe: &Path,
        working_dir: &Path,
        ico_path: &Path,
    ) -> bool {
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
            set_arguments: *const c_void,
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
            get_count: *const c_void,
            get_at: *const c_void,
            get_value: *const c_void,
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

        unsafe {
            let mut raw_sl: *mut c_void = std::ptr::null_mut();
            if CoCreateInstance(
                &CLSID_SHELL_LINK,
                std::ptr::null_mut(),
                1,
                &IID_SHELL_LINK_W,
                &mut raw_sl,
            ) < 0
                || raw_sl.is_null()
            {
                return false;
            }
            let sl_vtbl = *(raw_sl as *const *const IShellLinkWVtbl);
            let w_target = to_wide(&target_exe.to_string_lossy());
            let w_workdir = to_wide(&working_dir.to_string_lossy());
            let w_desc = to_wide("LittleChrome");
            let w_ico = to_wide(&ico_path.to_string_lossy());

            let _ = ((*sl_vtbl).set_path)(raw_sl, w_target.as_ptr());
            let _ = ((*sl_vtbl).set_working_directory)(raw_sl, w_workdir.as_ptr());
            let _ = ((*sl_vtbl).set_description)(raw_sl, w_desc.as_ptr());
            let _ = ((*sl_vtbl).set_icon_location)(raw_sl, w_ico.as_ptr(), 0);

            let mut raw_ps: *mut c_void = std::ptr::null_mut();
            if ((*sl_vtbl).query_interface)(raw_sl, &IID_PROPERTY_STORE, &mut raw_ps) >= 0
                && !raw_ps.is_null()
            {
                let ps_vtbl = *(raw_ps as *const *const IPropertyStoreVtbl);
                let w_aumid = to_wide("LittleChrome.Browser");
                let key = PropertyKey {
                    fmtid: FMTID_APP_USER_MODEL,
                    pid: 5,
                };
                let pv = PropVariant {
                    vt: 31,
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

            let mut saved = false;
            let mut raw_pf: *mut c_void = std::ptr::null_mut();
            if ((*sl_vtbl).query_interface)(raw_sl, &IID_PERSIST_FILE, &mut raw_pf) >= 0
                && !raw_pf.is_null()
            {
                let pf_vtbl = *(raw_pf as *const *const IPersistFileVtbl);
                let w_lnk = to_wide(&lnk_path.to_string_lossy());
                saved = ((*pf_vtbl).save)(raw_pf, w_lnk.as_ptr(), 1) >= 0;
                let _ = ((*pf_vtbl).release)(raw_pf);
            }
            let _ = ((*sl_vtbl).release)(raw_sl);
            saved
        }
    }

    fn update_registry_icons(ico_path: &Path) -> bool {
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

        let ico_str = format!("{},0", ico_path.to_string_lossy());
        let w_val = to_wide(&ico_str);
        let entries: [(&str, Option<&str>); 7] = [
            (r"Software\Clients\StartMenuInternet\LittleChrome\DefaultIcon", None),
            (
                r"Software\Clients\StartMenuInternet\LittleChrome\Capabilities",
                Some("ApplicationIcon"),
            ),
            (r"Software\Classes\LittleChromeURL\DefaultIcon", None),
            (
                r"Software\Classes\LittleChromeURL\Application",
                Some("ApplicationIcon"),
            ),
            (r"Software\Classes\LittleChromeHTML\DefaultIcon", None),
            (
                r"Software\Classes\LittleChromeHTML\Application",
                Some("ApplicationIcon"),
            ),
            (
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LittleChrome",
                Some("DisplayIcon"),
            ),
        ];

        let mut any_ok = false;
        for (sub, name) in entries {
            let w_sub = to_wide(sub);
            let mut hkey: isize = 0;
            unsafe {
                if RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    w_sub.as_ptr(),
                    0,
                    std::ptr::null(),
                    0,
                    KEY_WRITE,
                    std::ptr::null_mut(),
                    &mut hkey,
                    std::ptr::null_mut(),
                ) == 0
                {
                    let w_name = name.map(to_wide);
                    if RegSetValueExW(
                        hkey,
                        w_name.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
                        0,
                        REG_SZ,
                        w_val.as_ptr() as *const u8,
                        (w_val.len() * 2) as u32,
                    ) == 0
                    {
                        any_ok = true;
                    }
                    let _ = RegCloseKey(hkey);
                }
            }
        }
        any_ok
    }

    fn update_live_windows(ico_path: &Path) -> usize {
        const IMAGE_ICON: u32 = 1;
        const LR_LOADFROMFILE: u32 = 0x0010;
        const WM_SETICON: u32 = 0x0080;
        const ICON_SMALL: usize = 0;
        const ICON_BIG: usize = 1;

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
            fn EnumWindows(
                lp_enum_func: unsafe extern "system" fn(*mut c_void, isize) -> i32,
                lparam: isize,
            ) -> i32;
            fn GetClassNameW(hwnd: *mut c_void, buf: *mut u16, max_count: i32) -> i32;
            fn SendMessageTimeoutW(
                hwnd: *mut c_void,
                msg: u32,
                wparam: usize,
                lparam: isize,
                flags: u32,
                timeout: u32,
                result: *mut usize,
            ) -> isize;
        }

        struct Ctx {
            small: *mut c_void,
            big: *mut c_void,
            ico_res: String,
            count: usize,
        }

        unsafe extern "system" fn enum_cb(hwnd: *mut c_void, lparam: isize) -> i32 {
            let ctx = &mut *(lparam as *mut Ctx);
            let mut cls = [0u16; 64];
            let len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
            if len > 0 {
                let name = String::from_utf16_lossy(&cls[..len as usize]);
                if name == "MozillaWindowClass" {
                    let mut _res = 0usize;
                    if !ctx.small.is_null() {
                        let _ = SendMessageTimeoutW(
                            hwnd,
                            WM_SETICON,
                            ICON_SMALL,
                            ctx.small as isize,
                            2,
                            150,
                            &mut _res,
                        );
                    }
                    if !ctx.big.is_null() {
                        let _ = SendMessageTimeoutW(
                            hwnd,
                            WM_SETICON,
                            ICON_BIG,
                            ctx.big as isize,
                            2,
                            150,
                            &mut _res,
                        );
                    }
                    set_window_relaunch_icon(hwnd, &ctx.ico_res);
                    ctx.count += 1;
                }
            }
            1
        }

        let w_ico = to_wide(&ico_path.to_string_lossy());
        unsafe {
            let small = LoadImageW(
                std::ptr::null_mut(),
                w_ico.as_ptr(),
                IMAGE_ICON,
                16,
                16,
                LR_LOADFROMFILE,
            );
            let big = LoadImageW(
                std::ptr::null_mut(),
                w_ico.as_ptr(),
                IMAGE_ICON,
                48,
                48,
                LR_LOADFROMFILE,
            );
            if small.is_null() && big.is_null() {
                return 0;
            }
            let mut ctx = Ctx {
                small,
                big,
                ico_res: format!("{},0", ico_path.to_string_lossy()),
                count: 0,
            };
            EnumWindows(enum_cb, (&mut ctx as *mut Ctx) as isize);
            // Не вызываем DestroyIcon сразу, чтобы HWND продолжал отображать новую иконку до закрытия!
            ctx.count
        }
    }

    unsafe fn set_window_relaunch_icon(hwnd: *mut c_void, ico_res: &str) {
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
            query_interface: *const c_void,
            add_ref: *const c_void,
            release: unsafe extern "system" fn(*mut c_void) -> u32,
            get_count: *const c_void,
            get_at: *const c_void,
            get_value: *const c_void,
            set_value: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *const PropVariant) -> i32,
            commit: unsafe extern "system" fn(*mut c_void) -> i32,
        }

        #[link(name = "shell32")]
        extern "system" {
            fn SHGetPropertyStoreForWindow(
                hwnd: *mut c_void,
                riid: *const Guid,
                ppv: *mut *mut c_void,
            ) -> i32;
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

        let mut raw_store: *mut c_void = std::ptr::null_mut();
        if SHGetPropertyStoreForWindow(hwnd, &IID_PROPERTY_STORE, &mut raw_store) < 0
            || raw_store.is_null()
        {
            return;
        }
        let vtbl = *(raw_store as *const *const IPropertyStoreVtbl);
        let w_ico = to_wide(ico_res);
        let key = PropertyKey {
            fmtid: FMTID_APP_USER_MODEL,
            pid: 3, // PKEY_AppUserModel_RelaunchIconResource
        };
        let pv = PropVariant {
            vt: 31,
            r1: 0,
            r2: 0,
            r3: 0,
            ptr: w_ico.as_ptr(),
            pad: 0,
        };
        let _ = ((*vtbl).set_value)(raw_store, &key, &pv);
        let _ = ((*vtbl).commit)(raw_store);
        let _ = ((*vtbl).release)(raw_store);
    }

    fn notify_explorer_icon_change(exe_path: Option<&Path>, ico_path: &Path) {
        const SHCNE_UPDATEITEM: i32 = 0x0000_2000;
        const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
        const SHCNF_PATHW: u32 = 0x0005;
        const SHCNF_IDLIST: u32 = 0x0000;

        #[link(name = "shell32")]
        extern "system" {
            fn SHChangeNotify(
                w_event_id: i32,
                u_flags: u32,
                dw_item1: *const c_void,
                dw_item2: *const c_void,
            );
        }

        unsafe {
            if let Some(exe) = exe_path {
                let w_exe = to_wide(&exe.to_string_lossy());
                SHChangeNotify(
                    SHCNE_UPDATEITEM,
                    SHCNF_PATHW,
                    w_exe.as_ptr() as *const c_void,
                    std::ptr::null(),
                );
            }
            let w_ico = to_wide(&ico_path.to_string_lossy());
            SHChangeNotify(
                SHCNE_UPDATEITEM,
                SHCNF_PATHW,
                w_ico.as_ptr() as *const c_void,
                std::ptr::null(),
            );
            SHChangeNotify(
                SHCNE_ASSOCCHANGED,
                SHCNF_IDLIST,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_base64_decode_and_build_valid_ico() {
        let decoded = decode_base64("data:application/octet-stream;base64,SGVsbG8=").unwrap();
        assert_eq!(decoded, b"Hello");

        let rgba16 = vec![0x22, 0x88, 0xFF, 0xFF].repeat(16 * 16);
        let rgba32 = vec![0x11, 0xAA, 0xEE, 0xFF].repeat(32 * 32);
        let ico = build_multi_size_ico(&[(16, rgba16), (32, rgba32)], None).unwrap();
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(ico[6], 16);
        assert_eq!(ico[22], 32);
    }
}
