use std::fs;
use std::path::{Path, PathBuf};

/// Ищет установленный Firefox (или Gecko-браузер) в системе.
pub fn find_firefox_binary(explicit: Option<&str>) -> Option<PathBuf> {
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

    #[cfg(target_os = "windows")]
    {
        let roots = [
            std::env::var("ProgramFiles").ok(),
            std::env::var("ProgramFiles(x86)").ok(),
            std::env::var("LOCALAPPDATA").ok(),
        ];
        let rels = [
            r"Firefox Developer Edition\firefox.exe",
            r"Firefox Nightly\firefox.exe",
            r"Mozilla Firefox\firefox.exe",
            r"LibreWolf\librewolf.exe",
            r"Waterfox\waterfox.exe",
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

/// Копирует Chrome-тему и настройки профиля в изолированную папку профиля,
/// не затрагивая историю, закладки и cookies пользователя.
pub fn sync_profile(template_dir: &Path, profile_dir: &Path) -> Result<bool, String> {
    let first_run = !profile_dir.join(".littlechrome_initialized").exists()
        && !profile_dir.join(".geckochrome_initialized").exists();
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

    if first_run {
        let _ = fs::write(profile_dir.join(".littlechrome_initialized"), "1\n");
    }

    // Создаём Fluent-переопределение branding/brand.ftl для L10nRegistry до старта Gecko
    let brand_ftl = "\
-brand-shorter-name = LittleChrome\n\
-brand-short-name = LittleChrome\n\
-brand-shortcut-name = LittleChrome\n\
-brand-full-name = LittleChrome\n\
-brand-product-name = LittleChrome\n\
-vendor-short-name = LittleChrome\n\
trademarkInfo = { \" \" }\n";

    for locale in ["ru", "en-US"] {
        let dir = profile_dir
            .join("littlechrome-l10n")
            .join(locale)
            .join("branding");
        if fs::create_dir_all(&dir).is_ok() {
            let brand_path = dir.join("brand.ftl");
            if fs::read(&brand_path).ok().as_deref() != Some(brand_ftl.as_bytes()) {
                let _ = fs::write(&brand_path, brand_ftl);
            }
        }
    }

    // Однократная миграция v2: убираем устаревший перехват домашней/новой вкладки из extension-settings.json и prefs.js,
    // после чего ставим маркер `.littlechrome_migrated_v2`, чтобы не парсить JSON/prefs на каждом холодном старте.
    let migrated_marker = profile_dir.join(".littlechrome_migrated_v2");
    if !migrated_marker.exists() {
        strip_legacy_newtab_override(profile_dir);
        let _ = fs::write(&migrated_marker, "2\n");
    }

    Ok(first_run)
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
