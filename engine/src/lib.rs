//! LittleChrome Native Rust Memory & Browser Engine (`littlechrome-engine`).
//!
//! Модули:
//! - `metrics`: точное измерение Windows Task Manager `PrivateWorkingSetSize` через
//!   `K32GetProcessMemoryInfo(PROCESS_MEMORY_COUNTERS_EX2)` с фоллбэком на
//!   `NtQueryInformationProcess(ProcessVmCounters -> VM_COUNTERS_EX2)` и `PROCESS_MEMORY_COUNTERS_EX`.
//! - `classifier`: перечисление дерева процессов Gecko (`firefox.exe`/`librewolf.exe`/
//!   `waterfox.exe`/`plugin-container.exe`) и Rust-помощников (`littlechrome.exe`/`vault-server.exe`),
//!   безопасное чтение командной строки через `NtQueryInformationProcess(ProcessCommandLineInformation=60)`
//!   и точная классификация `ProcessRole`.
//! - `governor`: адаптивный 5-секундный контроллер памяти и приоритетов (`ProcessMemoryPriority`,
//!   `ProcessPowerThrottling`/EcoQoS, многоуровневый мягкий trim с Thrash Circuit-Breaker и защитой
//!   165 Гц tab drag / Widevine DRM).

pub mod classifier;
pub mod governor;
pub mod metrics;

pub use classifier::{ClassifiedProcess, ProcessRole};
pub use governor::{
    BrowserContext, EngineMemorySnapshot, EnginePurgeResult, MemoryGovernor, ProcMemInfo,
    TickReport, MEMORY_PRIORITY_BELOW_NORMAL, MEMORY_PRIORITY_LOW, MEMORY_PRIORITY_MEDIUM,
    MEMORY_PRIORITY_NORMAL, MEMORY_PRIORITY_VERY_LOW,
};
pub use metrics::{
    read_current_process_memory, read_process_memory, ProcessMemoryCountersEx2,
    ProcessMemoryMetrics,
};
