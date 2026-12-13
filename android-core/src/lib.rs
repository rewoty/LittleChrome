//! JNI bridge exposing LittleChrome's native Rust core (`littlechrome-engine`) to Android.
//! Compiled to `liblittlechrome_core.so` (`arm64-v8a`) and bundled inside the Android APK.

use jni::objects::{JClass, JIntArray, JString};
use jni::sys::{jboolean, jint, jlong, jlongArray, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use std::sync::{Mutex, OnceLock};

use littlechrome_engine::{
    android_governor::{AndroidMemoryGovernor, ACTION_NONE},
    filter, linux_mem, url_core,
};

static ANDROID_GOVERNOR: OnceLock<Mutex<AndroidMemoryGovernor>> = OnceLock::new();

fn get_string(env: &mut JNIEnv, s: JString) -> String {
    env.get_string(&s)
        .map(|js| js.into())
        .unwrap_or_default()
}

fn new_jstring(env: &mut JNIEnv, text: &str) -> jstring {
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeEngineVersion(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let ver = format!(
        "littlechrome-rust-core/1.1.2 (rules={})",
        filter::blocked_domain_count()
    );
    new_jstring(&mut env, &ver)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeIsBlockedUrl(
    mut env: JNIEnv,
    _class: JClass,
    url: JString,
    is_private: jboolean,
) -> jboolean {
    let url_str = get_string(&mut env, url);
    if filter::is_blocked_url(&url_str, is_private != JNI_FALSE) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeNormalizeUrl(
    mut env: JNIEnv,
    _class: JClass,
    input: JString,
    search_engine: JString,
    is_private: jboolean,
) -> jstring {
    let input_str = get_string(&mut env, input);
    let engine_str = get_string(&mut env, search_engine);
    let normalized =
        url_core::normalize_input_to_url(&input_str, &engine_str, is_private != JNI_FALSE);
    new_jstring(&mut env, &normalized)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeNeedsTranslation(
    mut env: JNIEnv,
    _class: JClass,
    sample_text: JString,
    target_lang: JString,
) -> jboolean {
    let sample = get_string(&mut env, sample_text);
    let target = get_string(&mut env, target_lang);
    if url_core::needs_translation(&sample, &target) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeGetDnsConfigJson(
    mut env: JNIEnv,
    _class: JClass,
    provider_id: JString,
) -> jstring {
    let id = get_string(&mut env, provider_id);
    let cfg = url_core::resolve_dns_config(&id);
    let json = serde_json::to_string(&cfg).unwrap_or_else(|_| "{}".to_string());
    new_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeSampleMemory(
    env: JNIEnv,
    _class: JClass,
) -> jlongArray {
    let stats = linux_mem::sample_app_memory();
    let values: [jlong; 3] = [
        stats.total_pss_kb as jlong,
        stats.private_dirty_kb as jlong,
        stats.process_count as jlong,
    ];
    match env.new_long_array(3) {
        Ok(arr) => {
            let _ = env.set_long_array_region(&arr, 0, &values);
            arr.into_raw()
        }
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeSamplePidsMemory(
    env: JNIEnv,
    _class: JClass,
    pids: JIntArray,
) -> jlongArray {
    let mut pid_buf = [0i32; 32];
    let count = match env.get_array_length(&pids) {
        Ok(n) if n > 0 => (n as usize).min(pid_buf.len()),
        _ => 0,
    };
    let stats = if count > 0 && env.get_int_array_region(&pids, 0, &mut pid_buf[..count]).is_ok() {
        linux_mem::sample_pids_memory(&pid_buf[..count])
    } else {
        linux_mem::LinuxMemoryStats::default()
    };
    let values: [jlong; 3] = [
        stats.total_pss_kb as jlong,
        stats.private_dirty_kb as jlong,
        stats.process_count as jlong,
    ];
    match env.new_long_array(3) {
        Ok(arr) => {
            let _ = env.set_long_array_region(&arr, 0, &values);
            arr.into_raw()
        }
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeReclaimMemory(
    _env: JNIEnv,
    _class: JClass,
) -> jint {
    linux_mem::reclaim_native_heap() as jint
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeGovernorTick(
    _env: JNIEnv,
    _class: JClass,
    pss_mb: jint,
    private_dirty_mb: jint,
    active_tabs: jint,
) -> jint {
    let gov = ANDROID_GOVERNOR.get_or_init(|| Mutex::new(AndroidMemoryGovernor::new()));
    let action = match gov.lock() {
        Ok(mut guard) => guard.tick(
            pss_mb.max(0) as u32,
            private_dirty_mb.max(0) as u32,
            active_tabs.max(0) as u32,
        ),
        Err(_) => ACTION_NONE,
    };
    action as jint
}
