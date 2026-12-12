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

    // Копируем .ico и создаём .rc в ASCII-путь OUT_DIR (чтобы MinGW windres не падал на кириллице)
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico_dst = out_dir.join("littlechrome.ico");
    let rc_path = out_dir.join("littlechrome.rc");
    let res_obj = out_dir.join("littlechrome_res.o");

    if std::fs::copy(&ico_src, &ico_dst).is_err() {
        return;
    }

    let rc_content = format!(
        "1 ICON \"{}\"\n",
        ico_dst.to_string_lossy().replace('\\', "/")
    );
    if std::fs::write(&rc_path, rc_content).is_err() {
        return;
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
