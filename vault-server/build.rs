use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=../assets/littlechrome.ico");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico_src = manifest_dir.join("../assets/littlechrome.ico");
    if !ico_src.is_file() {
        return;
    }

    // Копируем .ico и создаём .rc в ASCII-путь OUT_DIR (чтобы MinGW windres не падал на кириллице)
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico_dst = out_dir.join("littlechrome.ico");
    let rc_path = out_dir.join("vault_server.rc");
    let res_obj = out_dir.join("vault_server_res.o");

    if std::fs::copy(&ico_src, &ico_dst).is_err() {
        return;
    }

    let pkg_ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "1.1.9".to_string());
    let mut parts = pkg_ver
        .split('.')
        .map(|s| s.parse::<u16>().unwrap_or(0))
        .collect::<Vec<_>>();
    while parts.len() < 4 {
        parts.push(0);
    }
    let ver_comma = format!("{},{},{},{}", parts[0], parts[1], parts[2], parts[3]);
    let ver_dot = format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3]);

    let rc_content = format!(
        r#"LANGUAGE 0x09, 0x01
1 ICON "{ico}"

1 VERSIONINFO
FILEVERSION {ver_comma}
PRODUCTVERSION {ver_comma}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "LittleChrome\0"
      VALUE "FileDescription", "LittleChrome Engine\0"
      VALUE "FileVersion", "{ver_dot}\0"
      VALUE "InternalName", "vault-server\0"
      VALUE "LegalCopyright", "LittleChrome\0"
      VALUE "OriginalFilename", "vault-server.exe\0"
      VALUE "ProductName", "LittleChrome\0"
      VALUE "ProductVersion", "{ver_dot}\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#,
        ico = ico_dst.to_string_lossy().replace('\\', "/"),
        ver_comma = ver_comma,
        ver_dot = ver_dot
    );
    if std::fs::write(&rc_path, rc_content).is_err() {
        return;
    }

    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        let res_file = out_dir.join("vault_server.res");
        let rc_exe = find_msvc_rc_exe();
        if let Some(rc) = rc_exe {
            let status = Command::new(rc)
                .arg("/nologo")
                .arg("/fo")
                .arg(&res_file)
                .arg(&rc_path)
                .status();
            if matches!(status, Ok(st) if st.success()) && res_file.is_file() {
                println!("cargo:rustc-link-arg={}", res_file.display());
                return;
            }
        }
    }

    let status = Command::new("windres")
        .arg(&rc_path)
        .arg("-O")
        .arg("coff")
        .arg("-o")
        .arg(&res_obj)
        .status();

    if let Ok(st) = status {
        if st.success() {
            println!("cargo:rustc-link-arg={}", res_obj.display());
        }
    }
}

fn find_msvc_rc_exe() -> Option<PathBuf> {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("rc.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let kits_bin = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(&kits_bin) {
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for dir in versions.into_iter().rev() {
            let cand = dir.join("x64").join("rc.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let fallback = kits_bin.join("x64").join("rc.exe");
    if fallback.is_file() {
        return Some(fallback);
    }
    None
}
