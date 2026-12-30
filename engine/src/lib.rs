//! LittleChrome Native Rust Memory & Browser Core Engine (`littlechrome-engine`).
//!
//! Cross-platform modules (Windows Desktop + Android `liblittlechrome_core.so`):
//! - `filter`: zero-allocation sorted domain/path ad, tracker, and telemetry blocker.
//! - `url_core`: DNS-over-HTTPS presets (Cloudflare/Google/OpenDNS), search engine router
//!   (Google/DuckDuckGo/Tor; Yandex removed; Incognito strictly DuckDuckGo/Tor), and fast
//!   language detection for Google-speed page translation.
//! - `bootstrap_core`: built-in browser icon presets & pure-Rust RGBA/PNG renderer,
//!   auto-clean RAM interval clamping/formatting, and always-active site host normalization.
//! - `translator`: O(1) bounded LRU translation cache, deduplicating batch planner, and
//!   `clients5.google.com/translate_a/t` JSON response parser.
//! - `vault_crypto`: zero-knowledge `GeckoChromeVault:v1:*` PBKDF2-HMAC-SHA256 + HKDF-SHA256 +
//!   AES-256-GCM cryptography, LWW vault merge, password generator, strength evaluator, and UUID v4.
//! - `vault_csv`: RFC-4180 Chrome/Firefox/Bitwarden password CSV importer & exporter.
//! - `android_governor`: stateful cross-platform Android memory governor (rolling PSS/PrivateDirty
//!   trend, spike detection, thrash backoff, action bitmask).
//! - `linux_mem`: zero-allocation `/proc` memory sampler & Android bionic/Scudo heap reclaimer.
//! - `tor_bridge`: pure-Rust local HTTP (`CONNECT` + plain `HTTP`) -> Tor SOCKS5 bridge,
//!   custom bridge line validator, bootstrap % parser, and bridge-only transport planner.
//! - `vault_domain`: pure-Rust URL host/2-part TLD domain matching & credential scoring.
//! - `tab_store`: pure-Rust `TabStateStore` schema v1 JSON serialization & validation.
//! - `updater_core`: shared pure-Rust SemVer comparison and GitHub release asset parser.
//!
//! Platform-specific kernel engines:
//! - Windows (`#[cfg(windows)]`): `metrics`, `classifier`, `governor`.

pub mod android_governor;
pub mod bootstrap_core;
pub mod display;
pub mod filter;
pub mod linux_mem;
pub mod tab_store;
pub mod tor_bridge;
pub mod translator;
pub mod updater_core;
pub mod url_core;
pub mod vault_crypto;
pub mod vault_csv;
pub mod vault_domain;

#[cfg(windows)]
pub mod classifier;
#[cfg(windows)]
pub mod governor;
#[cfg(windows)]
pub mod metrics;

pub use android_governor::{
    AndroidMemoryGovernor, ACTION_DEEP_CLEAN, ACTION_NONE, ACTION_RECLAIM_NATIVE_HEAP,
};
pub use display::{
    compute_target_fps, detect_active_monitor_hz, detect_display_refresh, normalize_refresh_hz,
    DisplayRefreshInfo,
};

#[cfg(windows)]
pub use classifier::{ClassifiedProcess, ProcessRole};
#[cfg(windows)]
pub use governor::{
    is_audio_or_media_utility, trim_current_process_working_set, BrowserContext,
    EngineMemorySnapshot, EnginePurgeResult, EngineStatus, MemoryGovernor, ProcMemInfo, PurgeMode,
    TickReport, MEMORY_PRIORITY_BELOW_NORMAL, MEMORY_PRIORITY_LOW, MEMORY_PRIORITY_MEDIUM,
    MEMORY_PRIORITY_NORMAL, MEMORY_PRIORITY_VERY_LOW,
};
#[cfg(windows)]
pub use metrics::{
    read_current_process_memory, read_process_cpu_time_100ns, read_process_memory,
    ProcessMemoryCountersEx2, ProcessMemoryMetrics,
};
