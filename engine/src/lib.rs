//! LittleChrome Native Rust Memory & Browser Core Engine (`littlechrome-engine`).
//!
//! Cross-platform modules (Windows Desktop + Android `liblittlechrome_core.so`):
//! - `filter`: zero-allocation sorted domain/path ad, tracker, telemetry & Spotify-Canvas blocker.
//! - `url_core`: DNS-over-HTTPS presets (Cloudflare/Google/OpenDNS), search engine router
//!   (Google/DuckDuckGo/Tor; Yandex removed; Incognito strictly DuckDuckGo/Tor), and fast
//!   language detection for Google-speed page translation.
//! - `android_governor`: stateful cross-platform Android memory governor (rolling PSS/PrivateDirty
//!   trend, spike detection, thrash backoff, action bitmask).
//! - `linux_mem`: zero-allocation `/proc` memory sampler & Android bionic/Scudo heap reclaimer.
//!
//! Platform-specific kernel engines:
//! - Windows (`#[cfg(windows)]`): `metrics`, `classifier`, `governor`.

pub mod android_governor;
pub mod filter;
pub mod linux_mem;
pub mod url_core;

#[cfg(windows)]
pub mod classifier;
#[cfg(windows)]
pub mod governor;
#[cfg(windows)]
pub mod metrics;

pub use android_governor::{
    AndroidMemoryGovernor, ACTION_DEEP_CLEAN, ACTION_NONE, ACTION_RECLAIM_NATIVE_HEAP,
};

#[cfg(windows)]
pub use classifier::{ClassifiedProcess, ProcessRole};
#[cfg(windows)]
pub use governor::{
    trim_current_process_working_set, BrowserContext, EngineMemorySnapshot, EnginePurgeResult,
    MemoryGovernor, ProcMemInfo, PurgeMode, TickReport, MEMORY_PRIORITY_BELOW_NORMAL,
    MEMORY_PRIORITY_LOW, MEMORY_PRIORITY_MEDIUM, MEMORY_PRIORITY_NORMAL, MEMORY_PRIORITY_VERY_LOW,
};
#[cfg(windows)]
pub use metrics::{
    read_current_process_memory, read_process_cpu_time_100ns, read_process_memory,
    ProcessMemoryCountersEx2, ProcessMemoryMetrics,
};
