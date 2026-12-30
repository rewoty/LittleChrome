//! JNI bridge exposing LittleChrome's native Rust core (`littlechrome-engine`) to Android.
//! Compiled to `liblittlechrome_core.so` (`arm64-v8a`) and bundled inside the Android APK.

use jni::objects::{JClass, JIntArray, JString};
use jni::sys::{jboolean, jint, jlong, jlongArray, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use std::sync::{Mutex, OnceLock};

use littlechrome_engine::{
    android_governor::{AndroidMemoryGovernor, ACTION_NONE},
    bootstrap_core, filter, linux_mem, tab_store, tor_bridge,
    translator::{parse_clients5_response, TranslateEngine},
    updater_core, url_core, vault_crypto, vault_csv, vault_domain,
};

static ANDROID_GOVERNOR: OnceLock<Mutex<AndroidMemoryGovernor>> = OnceLock::new();
static ANDROID_TRANSLATOR: OnceLock<TranslateEngine> = OnceLock::new();

fn translator() -> &'static TranslateEngine {
    ANDROID_TRANSLATOR.get_or_init(|| TranslateEngine::new(5000))
}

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
        "littlechrome-rust-core/{} (rules={})",
        env!("CARGO_PKG_VERSION"),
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

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeGovernorTickEx(
    _env: JNIEnv,
    _class: JClass,
    pss_mb: jint,
    private_dirty_mb: jint,
    active_tabs: jint,
    has_audible_media: jboolean,
) -> jint {
    let gov = ANDROID_GOVERNOR.get_or_init(|| Mutex::new(AndroidMemoryGovernor::new()));
    let action = match gov.lock() {
        Ok(mut guard) => guard.tick_with_context(
            pss_mb.max(0) as u32,
            private_dirty_mb.max(0) as u32,
            active_tabs.max(0) as u32,
            has_audible_media != JNI_FALSE,
        ),
        Err(_) => ACTION_NONE,
    };
    action as jint
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeGovernorNotifyLifecycle(
    _env: JNIEnv,
    _class: JClass,
    event: jint,
) {
    let gov = ANDROID_GOVERNOR.get_or_init(|| Mutex::new(AndroidMemoryGovernor::new()));
    if let Ok(mut guard) = gov.lock() {
        guard.notify_lifecycle(event as i32);
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeTranslatePlanBatch(
    mut env: JNIEnv,
    _class: JClass,
    texts_json: JString,
    target_lang: JString,
) -> jstring {
    let texts_str = get_string(&mut env, texts_json);
    let target_str = get_string(&mut env, target_lang);
    let texts: Vec<String> = match serde_json::from_str(&texts_str) {
        Ok(v) => v,
        Err(_) => return new_jstring(&mut env, ""),
    };
    let plan = translator().plan_batch(&texts, &target_str, 25, 2400);
    let json = serde_json::to_string(&plan).unwrap_or_default();
    new_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeTranslateCommitBatch(
    mut env: JNIEnv,
    _class: JClass,
    target_lang: JString,
    pairs_json: JString,
) -> jint {
    let target_str = get_string(&mut env, target_lang);
    let pairs_str = get_string(&mut env, pairs_json);
    let pairs: Vec<(String, String)> = match serde_json::from_str(&pairs_str) {
        Ok(v) => v,
        Err(_) => return 0,
    };
    translator().commit_results(&target_str, &pairs) as jint
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeTranslateParseClients5(
    mut env: JNIEnv,
    _class: JClass,
    raw_json: JString,
    expected_len: jint,
) -> jstring {
    let raw = get_string(&mut env, raw_json);
    let expected = expected_len.max(0) as usize;
    match parse_clients5_response(&raw, expected) {
        Some(items) => {
            let json = serde_json::to_string(&items).unwrap_or_default();
            new_jstring(&mut env, &json)
        }
        None => new_jstring(&mut env, ""),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeTranslateClearCache(
    _env: JNIEnv,
    _class: JClass,
) -> jint {
    let cleared = translator().stats().entries;
    translator().clear();
    cleared as jint
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeVaultDeriveKeysJson(
    mut env: JNIEnv,
    _class: JClass,
    email: JString,
    master_password: JString,
) -> jstring {
    let email_str = get_string(&mut env, email);
    let password_str = get_string(&mut env, master_password);
    let keys = vault_crypto::derive_keys(&email_str, &password_str);
    let json = serde_json::json!({
        "encryptionKeyB64": keys.encryption_key_b64,
        "authHash": keys.auth_hash,
    })
    .to_string();
    new_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeVaultEncryptJson(
    mut env: JNIEnv,
    _class: JClass,
    key_b64: JString,
    plaintext_json: JString,
) -> jstring {
    let key_str = get_string(&mut env, key_b64);
    let plain_str = get_string(&mut env, plaintext_json);
    match vault_crypto::encrypt_json(&key_str, &plain_str) {
        Ok(payload) => {
            let json = serde_json::json!({
                "iv": payload.iv,
                "ciphertext": payload.ciphertext,
            })
            .to_string();
            new_jstring(&mut env, &json)
        }
        Err(_) => new_jstring(&mut env, ""),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeVaultDecryptJson(
    mut env: JNIEnv,
    _class: JClass,
    key_b64: JString,
    iv_b64: JString,
    ciphertext_b64: JString,
) -> jstring {
    let key_str = get_string(&mut env, key_b64);
    let iv_str = get_string(&mut env, iv_b64);
    let ct_str = get_string(&mut env, ciphertext_b64);
    match vault_crypto::decrypt_json(&key_str, &iv_str, &ct_str) {
        Ok(plain) => new_jstring(&mut env, &plain),
        Err(_) => new_jstring(&mut env, ""),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeVaultMergeJson(
    mut env: JNIEnv,
    _class: JClass,
    local_json: JString,
    remote_json: JString,
) -> jstring {
    let local_str = get_string(&mut env, local_json);
    let remote_str = get_string(&mut env, remote_json);
    match vault_crypto::merge_vaults(&local_str, &remote_str) {
        Ok(merged) => new_jstring(&mut env, &merged),
        Err(_) => new_jstring(&mut env, ""),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeVaultGeneratePassword(
    mut env: JNIEnv,
    _class: JClass,
    length: jint,
    upper: jboolean,
    lower: jboolean,
    digits: jboolean,
    symbols: jboolean,
) -> jstring {
    let len = length.max(0) as usize;
    let pwd = vault_crypto::generate_password(
        len,
        upper != JNI_FALSE,
        lower != JNI_FALSE,
        digits != JNI_FALSE,
        symbols != JNI_FALSE,
    );
    new_jstring(&mut env, &pwd)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeVaultEvaluateStrengthJson(
    mut env: JNIEnv,
    _class: JClass,
    password: JString,
) -> jstring {
    let pwd = get_string(&mut env, password);
    let strength = vault_crypto::evaluate_strength(&pwd);
    let json = serde_json::json!({
        "score": strength.score,
        "label": strength.label,
        "level": strength.level,
    })
    .to_string();
    new_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeVaultParseCsvJson(
    mut env: JNIEnv,
    _class: JClass,
    csv_text: JString,
    now_ms: jlong,
) -> jstring {
    let csv_str = get_string(&mut env, csv_text);
    let now = now_ms.max(0) as u64;
    let json = match vault_csv::parse_chrome_passwords_csv(&csv_str, now) {
        Ok(items) => serde_json::json!({ "ok": true, "items": items }).to_string(),
        Err(err) => serde_json::json!({ "ok": false, "error": err }).to_string(),
    };
    new_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeVaultExportCsv(
    mut env: JNIEnv,
    _class: JClass,
    items_json: JString,
) -> jstring {
    let json_str = get_string(&mut env, items_json);
    match serde_json::from_str::<Vec<vault_csv::CsvVaultItem>>(&json_str) {
        Ok(items) => {
            let csv = vault_csv::export_chrome_passwords_csv(&items);
            new_jstring(&mut env, &csv)
        }
        Err(_) => new_jstring(&mut env, ""),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeStartTorHttpBridge(
    _env: JNIEnv,
    _class: JClass,
    socks_port: jint,
) -> jint {
    if socks_port <= 0 || socks_port > u16::MAX as jint {
        return 0;
    }
    tor_bridge::start_tor_http_bridge(socks_port as u16)
        .map(|p| p as jint)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeStopTorHttpBridge(
    _env: JNIEnv,
    _class: JClass,
) {
    tor_bridge::stop_tor_http_bridge();
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeParseCustomBridgesJson(
    mut env: JNIEnv,
    _class: JClass,
    raw: JString,
) -> jstring {
    let raw_str = get_string(&mut env, raw);
    let bridges = tor_bridge::parse_custom_bridges(&raw_str);
    let json = serde_json::to_string(&bridges).unwrap_or_else(|_| "[]".to_string());
    new_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeParseBootstrapPct(
    mut env: JNIEnv,
    _class: JClass,
    line: JString,
) -> jint {
    let line_str = get_string(&mut env, line);
    tor_bridge::parse_bootstrap_pct(&line_str) as jint
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeBuildTransportPlanJson(
    mut env: JNIEnv,
    _class: JClass,
    saved: JString,
    has_lyrebird: jboolean,
    has_custom: jboolean,
) -> jstring {
    let saved_str = get_string(&mut env, saved);
    let plan = tor_bridge::build_transport_plan(
        &saved_str,
        has_lyrebird != JNI_FALSE,
        has_custom != JNI_FALSE,
    );
    let json = serde_json::to_string(&plan).unwrap_or_else(|_| "[]".to_string());
    new_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeVaultMatchItemsJson(
    mut env: JNIEnv,
    _class: JClass,
    items_json: JString,
    page_url: JString,
) -> jstring {
    let items_str = get_string(&mut env, items_json);
    let page_str = get_string(&mut env, page_url);
    match vault_domain::match_items_json(&items_str, &page_str) {
        Ok(json) => new_jstring(&mut env, &json),
        Err(_) => new_jstring(&mut env, ""),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeTabStoreSerializeJson(
    mut env: JNIEnv,
    _class: JClass,
    snapshot_json: JString,
) -> jstring {
    let snap_str = get_string(&mut env, snapshot_json);
    match tab_store::serialize_snapshot(&snap_str) {
        Ok(json) => new_jstring(&mut env, &json),
        Err(_) => new_jstring(&mut env, ""),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeTabStoreParseJson(
    mut env: JNIEnv,
    _class: JClass,
    raw_json: JString,
) -> jstring {
    let raw_str = get_string(&mut env, raw_json);
    match tab_store::parse_snapshot(&raw_str) {
        Ok(json) => new_jstring(&mut env, &json),
        Err(_) => new_jstring(&mut env, ""),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeCompareSemver(
    mut env: JNIEnv,
    _class: JClass,
    latest: JString,
    current: JString,
) -> jint {
    let latest_str = get_string(&mut env, latest);
    let current_str = get_string(&mut env, current);
    updater_core::compare_semver(&latest_str, &current_str) as jint
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeFindAndroidApkJson(
    mut env: JNIEnv,
    _class: JClass,
    release_json: JString,
) -> jstring {
    let raw = get_string(&mut env, release_json);
    match updater_core::find_android_apk(&raw) {
        Ok(info) => {
            let json = serde_json::to_string(&info).unwrap_or_default();
            new_jstring(&mut env, &json)
        }
        Err(_) => new_jstring(&mut env, ""),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeUpgradeHttpToHttps(
    mut env: JNIEnv,
    _class: JClass,
    url: JString,
    exceptions_json: JString,
) -> jstring {
    let url_str = get_string(&mut env, url);
    let exc_str = get_string(&mut env, exceptions_json);
    let exceptions: Vec<String> = serde_json::from_str(&exc_str).unwrap_or_default();
    let upgraded = url_core::upgrade_http_to_https(&url_str, &exceptions);
    new_jstring(&mut env, &upgraded)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeIsPdfUrl(
    mut env: JNIEnv,
    _class: JClass,
    url: JString,
    title: JString,
) -> jboolean {
    let url_str = get_string(&mut env, url);
    let title_str = get_string(&mut env, title);
    if url_core::is_pdf_url(&url_str, &title_str) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeExtractHost(
    mut env: JNIEnv,
    _class: JClass,
    url: JString,
) -> jstring {
    let url_str = get_string(&mut env, url);
    let host = url_core::extract_host(&url_str);
    new_jstring(&mut env, &host)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeExtractOrigin(
    mut env: JNIEnv,
    _class: JClass,
    url: JString,
) -> jstring {
    let url_str = get_string(&mut env, url);
    let origin = url_core::extract_origin(&url_str);
    new_jstring(&mut env, &origin)
}

#[no_mangle]
pub extern "system" fn Java_com_littlechrome_browser_engine_LittleChromeNative_nativeListIconPresetsJson(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let json = serde_json::to_string(&bootstrap_core::ICON_PRESETS).unwrap_or_else(|_| "[]".into());
    new_jstring(&mut env, &json)
}
