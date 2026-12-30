use std::fs;
use std::path::{Path, PathBuf};

/// Ищет движок Gecko: сначала встроенный подписанный `runtime/firefox.exe` рядом с LittleChrome,
/// затем установленный в системе Firefox Developer Edition / Firefox.
pub fn find_firefox_binary(explicit: Option<&str>, project_root: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }

    if let Ok(env_path) = std::env::var("LITTLECHROME_FIREFOX") {
        let pb = PathBuf::from(env_path);
        if pb.is_file() {
            return Some(pb);
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();

    // 1. Встроенный подписанный движок Gecko (в ZIP-релизе и системном установщике)
    #[cfg(target_os = "windows")]
    let bundled_name = "firefox.exe";
    #[cfg(not(target_os = "windows"))]
    let bundled_name = "firefox";

    if let Some(root) = project_root {
        candidates.push(root.join("runtime").join(bundled_name));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("runtime").join(bundled_name));
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join("runtime").join(bundled_name));
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            candidates.push(
                PathBuf::from(&local_app)
                    .join("Programs")
                    .join("LittleChrome")
                    .join("runtime")
                    .join(bundled_name),
            );
        }
        let roots = [
            std::env::var("ProgramFiles").ok(),
            std::env::var("ProgramFiles(x86)").ok(),
            std::env::var("LOCALAPPDATA").ok(),
        ];
        let rels = [
            r"Mozilla Firefox\firefox.exe",
            r"LibreWolf\librewolf.exe",
            r"Waterfox\waterfox.exe",
            r"Firefox Developer Edition\firefox.exe",
            r"Firefox Nightly\firefox.exe",
        ];
        for root in roots.into_iter().flatten() {
            for rel in rels {
                candidates.push(PathBuf::from(&root).join(rel));
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mac_paths = [
            "/Applications/Firefox Developer Edition.app/Contents/MacOS/firefox",
            "/Applications/Firefox Nightly.app/Contents/MacOS/firefox",
            "/Applications/Firefox.app/Contents/MacOS/firefox",
            "/Applications/LibreWolf.app/Contents/MacOS/librewolf",
        ];
        for p in mac_paths {
            candidates.push(PathBuf::from(p));
        }
    }

    #[cfg(target_os = "linux")]
    {
        let linux_paths = [
            "/usr/bin/firefox-developer-edition",
            "/usr/bin/firefox-esr",
            "/usr/bin/firefox",
            "/snap/bin/firefox",
            "/usr/bin/librewolf",
        ];
        for p in linux_paths {
            candidates.push(PathBuf::from(p));
        }
    }

    for cand in candidates {
        if cand.is_file() {
            return Some(cand);
        }
    }

    // Поиск в PATH
    if let Ok(path_var) = std::env::var("PATH") {
        #[cfg(target_os = "windows")]
        let names = ["firefox.exe", "librewolf.exe", "waterfox.exe"];
        #[cfg(not(target_os = "windows"))]
        let names = ["firefox-developer-edition", "firefox-esr", "firefox", "librewolf"];

        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let p = dir.join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }

    None
}

fn copy_if_changed(src: &Path, dest: &Path) -> Result<(), String> {
    let src_bytes = fs::read(src)
        .map_err(|e| format!("Не удалось прочитать {}: {e}", src.display()))?;
    if let Ok(dest_bytes) = fs::read(dest) {
        if dest_bytes == src_bytes {
            return Ok(());
        }
    }
    fs::write(dest, &src_bytes).map_err(|e| {
        format!(
            "Не удалось скопировать {} -> {}: {e}",
            src.display(),
            dest.display()
        )
    })
}

fn file_stat_signature(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let len = meta.len();
    let (secs, nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| (d.as_secs(), d.subsec_nanos()))
        .unwrap_or((0, 0));
    Some(format!("{len}:{secs}:{nanos}"))
}

fn build_sync_stamp(
    template_dir: &Path,
    profile_dir: &Path,
    ico_path: Option<&Path>,
) -> Option<String> {
    let chrome_dest = profile_dir.join("chrome");
    let s_user_js = file_stat_signature(&template_dir.join("user.js"))?;
    let d_user_js = file_stat_signature(&profile_dir.join("user.js"))?;
    let s_chrome = file_stat_signature(&template_dir.join("chrome/userChrome.css"))?;
    let d_chrome = file_stat_signature(&chrome_dest.join("userChrome.css"))?;
    let s_content = file_stat_signature(&template_dir.join("chrome/userContent.css"))?;
    let d_content = file_stat_signature(&chrome_dest.join("userContent.css"))?;
    let ico_sig = match ico_path.filter(|p| p.is_file()) {
        Some(ico) => {
            let s_ico = file_stat_signature(ico)?;
            let d_ico = file_stat_signature(
                &chrome_dest.join("icons").join("default").join("main-window.ico"),
            )?;
            format!("{s_ico}/{d_ico}")
        }
        None => "none".to_string(),
    };
    let l10n_root = profile_dir.join("littlechrome-l10n");
    let mut ftl_sigs = Vec::with_capacity(6);
    for locale in ["ru", "en-US"] {
        let lr = l10n_root.join(locale);
        ftl_sigs.push(file_stat_signature(&lr.join("branding").join("brand.ftl"))?);
        for sub in ["browser", "toolkit"] {
            ftl_sigs.push(file_stat_signature(
                &lr.join(sub).join("branding").join("brandings.ftl"),
            )?);
        }
    }
    let ftl_joined = ftl_sigs.join(",");
    Some(format!(
        "v={}|u={s_user_js}/{d_user_js}|c={s_chrome}/{d_chrome}|t={s_content}/{d_content}|i={ico_sig}|l={ftl_joined}\n",
        env!("CARGO_PKG_VERSION")
    ))
}

/// Копирует Chrome-тему, иконки окна по умолчанию и настройки профиля в изолированную папку профиля,
/// не затрагивая историю, закладки и cookies пользователя.
pub fn sync_profile(
    template_dir: &Path,
    profile_dir: &Path,
    ico_path: Option<&Path>,
) -> Result<bool, String> {
    let first_run = !profile_dir.join(".littlechrome_initialized").exists()
        && !profile_dir.join(".geckochrome_initialized").exists();
    let migrated_marker = profile_dir.join(".littlechrome_migrated_v2");
    let stamp_path = profile_dir.join(".lc_sync_stamp");

    if !first_run && migrated_marker.is_file() {
        if let (Some(expected), Ok(actual)) = (
            build_sync_stamp(template_dir, profile_dir, ico_path),
            fs::read_to_string(&stamp_path),
        ) {
            if actual == expected {
                return Ok(false);
            }
        }
    }

    let chrome_dest = profile_dir.join("chrome");

    fs::create_dir_all(&chrome_dest)
        .map_err(|e| format!("Не удалось создать директорию профиля {}: {e}", chrome_dest.display()))?;

    let files = [
        ("user.js", profile_dir.join("user.js")),
        ("chrome/userChrome.css", chrome_dest.join("userChrome.css")),
        ("chrome/userContent.css", chrome_dest.join("userContent.css")),
    ];

    for (rel_src, dest) in files {
        let src = template_dir.join(rel_src);
        if !src.is_file() {
            return Err(format!("Не найден шаблонный файл профиля: {}", src.display()));
        }
        copy_if_changed(&src, &dest)?;
    }

    // Копируем иконку LittleChrome в <profile>/chrome/icons/default/ — Gecko нативно читает
    // main-window.ico ДО первого кадра окна (убирает мелькание иконки Firefox на панели задач!)
    if let Some(ico) = ico_path {
        if ico.is_file() {
            let icon_dir = chrome_dest.join("icons").join("default");
            if fs::create_dir_all(&icon_dir).is_ok() {
                let _ = copy_if_changed(ico, &icon_dir.join("main-window.ico"));
                let _ = copy_if_changed(ico, &icon_dir.join("default.ico"));
            }
        }
    }

    if first_run {
        let _ = fs::write(profile_dir.join(".littlechrome_initialized"), "1\n");
    }

    // Создаём Fluent-переопределения branding/brand.ftl, browser/branding/brandings.ftl и toolkit/branding/brandings.ftl для L10nRegistry до старта Gecko
    let brand_ftl = "\
-brand-shorter-name = LittleChrome\n\
-brand-short-name = LittleChrome\n\
-brand-shortcut-name = LittleChrome\n\
-brand-full-name = LittleChrome\n\
-brand-product-name = LittleChrome\n\
-vendor-short-name = LittleChrome\n\
trademarkInfo = { \" \" }\n";

    let brandings_ftl = "\
-profiler-brand-name = LittleChrome\n\
-firefoxlabs-brand-name = LittleChrome\n\
-firefox-brand-name = LittleChrome\n\
-firefox-home-brand-name = LittleChrome\n\
-firefox-enterprise-brand-name = LittleChrome\n\
-firefoxview-brand-name = LittleChrome\n\
-smart-window-brand-name = LittleChrome\n\
-fxaccount-brand-name = LittleChrome\n\
-mozilla-brand-name = LittleChrome\n\
-mozilla-vpn-brand-name = LittleChrome\n\
-lockwise-brand-name = LittleChrome\n\
-monitor-brand-name = LittleChrome\n\
-relay-brand-name = LittleChrome\n\
-relay-brand-short-name = LittleChrome\n\
-mdn-brand-name = MDN\n\
-thunderbird-brand-name = Thunderbird\n\
-thunderbird-brand-short-name = Thunderbird\n\
-vpn-product-name = LittleChrome\n";

    for locale in ["ru", "en-US"] {
        let locale_root = profile_dir.join("littlechrome-l10n").join(locale);
        let dir = locale_root.join("branding");
        if fs::create_dir_all(&dir).is_ok() {
            let brand_path = dir.join("brand.ftl");
            if fs::read(&brand_path).ok().as_deref() != Some(brand_ftl.as_bytes()) {
                let _ = fs::write(&brand_path, brand_ftl);
            }
        }
        for sub_root in ["browser", "toolkit"] {
            let brandings_dir = locale_root.join(sub_root).join("branding");
            if fs::create_dir_all(&brandings_dir).is_ok() {
                let brandings_path = brandings_dir.join("brandings.ftl");
                if fs::read(&brandings_path).ok().as_deref() != Some(brandings_ftl.as_bytes()) {
                    let _ = fs::write(&brandings_path, brandings_ftl);
                }
            }
        }
    }

    // Однократная миграция v2: убираем устаревший перехват домашней/новой вкладки из extension-settings.json и prefs.js,
    // после чего ставим маркер `.littlechrome_migrated_v2`, чтобы не парсить JSON/prefs на каждом холодном старте.
    if !migrated_marker.exists() {
        strip_legacy_newtab_override(profile_dir);
        let _ = fs::write(&migrated_marker, "2\n");
    }

    if let Some(stamp) = build_sync_stamp(template_dir, profile_dir, ico_path) {
        let _ = fs::write(&stamp_path, stamp);
    }

    Ok(first_run)
}

/// Готовит локальную брендированную копию рантайма Gecko (`LittleChrome.exe`) в пользовательской папке
/// (не изменяя `C:\Program Files\Firefox Developer Edition\`!):
/// - все поддиректории подключаются через NTFS Directory Junctions (0 МБ дублирования);
/// - в `LittleChrome.exe` пропатчиваются PE-ресурсы `RT_VERSION` (`FileDescription = "LittleChrome"`)
///   и `RT_GROUP_ICON` (`assets/littlechrome.ico`), благодаря чему Диспетчер задач показывает `LittleChrome`,
///   а панель задач с 0-й миллисекунды показывает нашу минималистичную иконку без мелькания Firefox!
#[cfg(target_os = "windows")]
#[allow(dead_code)]
pub fn prepare_branded_runtime(
    firefox_bin: &Path,
    ico_path: &Path,
    runtime_dir: &Path,
) -> Result<PathBuf, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let src_dir = firefox_bin
        .parent()
        .ok_or_else(|| "Не удалось определить директорию движка браузера".to_string())?;
    let lc_exe = runtime_dir.join("LittleChrome.exe");
    let stamp_path = runtime_dir.join(".lc_runtime_stamp");

    // Формируем отпечаток версии (application.ini + размер firefox.exe + размер .ico + версия патчера)
    let app_ini = fs::read_to_string(src_dir.join("application.ini")).unwrap_or_default();
    let ff_len = fs::metadata(firefox_bin).map(|m| m.len()).unwrap_or(0);
    let ico_len = fs::metadata(ico_path).map(|m| m.len()).unwrap_or(0);
    let expected_stamp = format!("lc_rt_v1|{ff_len}|{ico_len}|{}\n", app_ini.trim());

    if lc_exe.is_file() {
        if let Ok(cur_stamp) = fs::read_to_string(&stamp_path) {
            if cur_stamp == expected_stamp {
                return Ok(lc_exe);
            }
        }
    }

    fs::create_dir_all(runtime_dir)
        .map_err(|e| format!("Не удалось создать runtime_dir {}: {e}", runtime_dir.display()))?;

    let entries = fs::read_dir(src_dir)
        .map_err(|e| format!("Не удалось прочитать директорию движка браузера {}: {e}", src_dir.display()))?;

    for entry in entries.flatten() {
        let src_path = entry.path();
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy();

        if src_path.is_dir() {
            let dst_dir = runtime_dir.join(&name_os);
            if !dst_dir.exists() {
                let status = Command::new("cmd")
                    .args([
                        "/C",
                        "mklink",
                        "/J",
                        &dst_dir.to_string_lossy(),
                        &src_path.to_string_lossy(),
                    ])
                    .creation_flags(CREATE_NO_WINDOW)
                    .status();
                if !matches!(status, Ok(st) if st.success()) {
                    return Err(format!("Не удалось создать junction для {name}"));
                }
            }
        } else if src_path.is_file() {
            let dst_file = if name.eq_ignore_ascii_case("firefox.exe") {
                lc_exe.clone()
            } else {
                runtime_dir.join(&name_os)
            };

            // Пропускаем неизменённые DLL/omni.ja по размеру и mtime (кроме самого LittleChrome.exe, который патчим)
            let is_main_exe = name.eq_ignore_ascii_case("firefox.exe");
            let need_copy = if is_main_exe || !dst_file.is_file() {
                true
            } else {
                let s_meta = fs::metadata(&src_path).ok();
                let d_meta = fs::metadata(&dst_file).ok();
                match (s_meta, d_meta) {
                    (Some(sm), Some(dm)) => sm.len() != dm.len(),
                    _ => true,
                }
            };

            if need_copy {
                if is_main_exe {
                    let tmp_exe = runtime_dir.join("LittleChrome.exe.tmp");
                    fs::copy(&src_path, &tmp_exe)
                        .map_err(|e| format!("Не удалось скопировать движок браузера: {e}"))?;
                    crate::win_brand::patch_exe_brand_resources(&tmp_exe, ico_path)?;
                    if dst_file.exists() {
                        let _ = fs::remove_file(&dst_file);
                    }
                    fs::rename(&tmp_exe, &dst_file)
                        .map_err(|e| format!("Не удалось установить LittleChrome.exe: {e}"))?;
                } else {
                    fs::copy(&src_path, &dst_file)
                        .map_err(|e| format!("Не удалось скопировать {name}: {e}"))?;
                }
            }
        }
    }

    let _ = fs::write(&stamp_path, expected_stamp);
    Ok(lc_exe)
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
pub fn prepare_branded_runtime(
    firefox_bin: &Path,
    _ico_path: &Path,
    _runtime_dir: &Path,
) -> Result<PathBuf, String> {
    Ok(firefox_bin.to_path_buf())
}

fn strip_legacy_newtab_override(profile_dir: &Path) {
    let ext_settings_path = profile_dir.join("extension-settings.json");
    if let Ok(raw) = fs::read_to_string(&ext_settings_path) {
        if let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&raw) {
            let mut changed = false;
            let filter_list = |arr: &mut Vec<serde_json::Value>| -> bool {
                let before = arr.len();
                arr.retain(|item| {
                    let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    id != "vault@littlechrome.local" && id != "vault@geckochrome.local"
                });
                arr.len() != before
            };
            if let Some(list) = json
                .pointer_mut("/prefs/homepage_override/precedenceList")
                .and_then(|v| v.as_array_mut())
            {
                if filter_list(list) {
                    changed = true;
                }
            }
            if let Some(list) = json
                .pointer_mut("/url_overrides/newTabURL/precedenceList")
                .and_then(|v| v.as_array_mut())
            {
                if filter_list(list) {
                    changed = true;
                }
            }
            if changed {
                if let Ok(updated) = serde_json::to_string(&json) {
                    let _ = fs::write(&ext_settings_path, updated);
                }
            }
        }
    }

    let prefs_path = profile_dir.join("prefs.js");
    if let Ok(raw) = fs::read_to_string(&prefs_path) {
        let mut changed = false;
        let mut out = String::with_capacity(raw.len());
        for line in raw.lines() {
            let is_stale = (line.contains("\"browser.startup.homepage\"")
                && line.contains("moz-extension://")
                && line.contains("/newtab.html"))
                || line.contains("\"browser.startup.homepage_override.extensionControlled\"")
                || line.contains("\"browser.newtab.extensionControlled\"");
            if is_stale {
                changed = true;
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
        if changed {
            let _ = fs::write(&prefs_path, out);
        }
    }
}
