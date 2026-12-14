use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=../assets/littlechrome.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico_src = manifest_dir.join("../assets/littlechrome.ico");
    if !ico_src.is_file() {
        return;
    }

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico_dst = out_dir.join("littlechrome.ico");
    let rc_path = out_dir.join("littlechrome_setup.rc");
    let res_obj = out_dir.join("littlechrome_setup_res.o");

    if std::fs::copy(&ico_src, &ico_dst).is_err() {
        return;
    }

    let rc_content = format!(
        r#"LANGUAGE 0x09, 0x01
1 ICON "{ico}"

1 VERSIONINFO
FILEVERSION 1,1,4,0
PRODUCTVERSION 1,1,4,0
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
      VALUE "FileDescription", "LittleChrome Setup\0"
      VALUE "FileVersion", "1.1.4.0\0"
      VALUE "InternalName", "LittleChrome-Setup\0"
      VALUE "LegalCopyright", "LittleChrome\0"
      VALUE "OriginalFilename", "LittleChrome-Setup-x64.exe\0"
      VALUE "ProductName", "LittleChrome Installer\0"
      VALUE "ProductVersion", "1.1.4.0\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#,
        ico = ico_dst.to_string_lossy().replace('\\', "/")
    );
    if std::fs::write(&rc_path, rc_content).is_err() {
        return;
    }

    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        let res_file = out_dir.join("littlechrome_setup.res");
        if let Some(rc) = find_msvc_rc_exe() {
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
    let kits_root = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(&kits_root) {
        let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        versions.sort();
        versions.reverse();
        for v in versions {
            let cand = v.join("x64").join("rc.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}
