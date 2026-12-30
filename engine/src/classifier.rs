//! Классификатор дерева процессов LittleChrome / Gecko.
//!
//! Перечисляет процессы через `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS)` и читает
//! их командную строку через `NtQueryInformationProcess(ProcessCommandLineInformation = 60)`
//! (достаточно `PROCESS_QUERY_LIMITED_INFORMATION`) с обязательной проверкой границ буфера
//! `UNICODE_STRING.Buffer`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessRole {
    Parent,
    Launcher,
    Gpu,
    Tab,
    Extension,
    Utility,
    Gmp,
    Socket,
    RustHelper,
}

impl ProcessRole {
    pub fn is_gecko(self) -> bool {
        !matches!(self, ProcessRole::RustHelper)
    }
}

#[derive(Debug, Clone)]
pub struct ClassifiedProcess {
    pub pid: u32,
    pub ppid: u32,
    pub role: ProcessRole,
    pub sub_role: Option<String>,
}

/// Кэшированные метаданные процесса Gecko (чтобы не вызывать `NtQueryInformationProcess`
/// и не парсить cmdline каждые 3с для уже известных живых PID).
#[derive(Debug, Clone)]
pub struct CachedPidMeta {
    pub ppid: u32,
    pub exe_lower: &'static str,
    pub gecko_parent_pid: Option<u32>,
    pub child_role: Option<ProcessRole>,
    pub utility_sub_role: Option<String>,
    pub has_wait_for_browser: bool,
}

/// Разбивает Windows command line на токены (с учётом двойных кавычек), приводя к нижнему регистру.
pub(crate) fn split_cmdline_lower(cmdline: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in cmdline.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(current.to_ascii_lowercase());
                    current.clear();
                }
            }
            c => {
                current.push(c);
            }
        }
    }
    if !current.is_empty() {
        tokens.push(current.to_ascii_lowercase());
    }
    tokens
}

/// Извлекает `-parentPid <pid>` из командной строки дочернего процесса Gecko, если присутствует.
pub(crate) fn extract_gecko_parent_pid(tokens: &[String]) -> Option<u32> {
    for pair in tokens.windows(2) {
        if pair[0] == "-parentpid" || pair[0] == "--parentpid" {
            if let Ok(pid) = pair[1].parse::<u32>() {
                if pid != 0 {
                    return Some(pid);
                }
            }
        }
    }
    None
}

/// Извлекает уточнённую подроль Utility-процесса (`--utility-sub-type=...` / `-sandboxingKind N`).
pub(crate) fn extract_utility_sub_role(tokens: &[String]) -> Option<String> {
    let mut sub_type: Option<String> = None;
    let mut sandbox_kind: Option<String> = None;

    for (i, tok) in tokens.iter().enumerate() {
        if let Some(val) = tok
            .strip_prefix("--utility-sub-type=")
            .or_else(|| tok.strip_prefix("-utility-sub-type="))
            .or_else(|| tok.strip_prefix("--utilitysubtype="))
            .or_else(|| tok.strip_prefix("-utilitysubtype="))
        {
            if !val.is_empty() {
                sub_type = Some(val.to_string());
            }
        } else if (tok == "--utility-sub-type"
            || tok == "-utility-sub-type"
            || tok == "--utilitysubtype"
            || tok == "-utilitysubtype")
            && i + 1 < tokens.len()
        {
            let val = &tokens[i + 1];
            if !val.is_empty() && !val.starts_with('-') {
                sub_type = Some(val.clone());
            }
        } else if let Some(val) = tok
            .strip_prefix("-sandboxingkind=")
            .or_else(|| tok.strip_prefix("--sandboxingkind="))
        {
            if !val.is_empty() {
                sandbox_kind = Some(format!("sandboxingKind={val}"));
            }
        } else if (tok == "-sandboxingkind" || tok == "--sandboxingkind") && i + 1 < tokens.len()
        {
            let val = &tokens[i + 1];
            if !val.is_empty() && !val.starts_with('-') {
                sandbox_kind = Some(format!("sandboxingKind={val}"));
            }
        }
    }

    match (sub_type, sandbox_kind) {
        (Some(st), Some(sk)) => Some(format!("{st} ({sk})")),
        (Some(st), None) => Some(st),
        (None, Some(sk)) => Some(sk),
        (None, None) => {
            if tokens.last().map(String::as_str) == Some("rdd")
                || tokens.iter().any(|t| t == "rdd")
            {
                Some("rdd".to_string())
            } else if tokens.last().map(String::as_str) == Some("utility")
                || tokens.iter().any(|t| t == "utility")
            {
                Some("utility".to_string())
            } else {
                None
            }
        }
    }
}

/// Классифицирует дочерний процесс Gecko (`-contentproc` или `plugin-container`) по командной строке.
pub(crate) fn classify_child_tokens(tokens: &[String]) -> Option<ProcessRole> {
    if tokens.is_empty() {
        return None;
    }

    let has_contentproc = tokens
        .iter()
        .any(|t| t == "-contentproc" || t == "--contentproc");

    // Widevine / OpenH264 GMP всегда маркируются как Gmp
    if tokens.iter().any(|t| {
        t == "gmplugin"
            || t.contains("gmp-widevine")
            || t.contains("gmp-gmpopenh264")
            || t.ends_with("\\plugin-container.exe")
            || t == "plugin-container.exe"
    }) {
        return Some(ProcessRole::Gmp);
    }

    if !has_contentproc {
        return None;
    }

    // В Gecko последний позиционный аргумент дочернего процесса — тип процесса
    if let Some(last) = tokens.last().map(String::as_str) {
        match last {
            "gpu" => return Some(ProcessRole::Gpu),
            "utility" | "rdd" | "vr" | "forkserver" | "ipdlunittest" => {
                return Some(ProcessRole::Utility);
            }
            "socket" => return Some(ProcessRole::Socket),
            "gmplugin" | "plugin" => return Some(ProcessRole::Gmp),
            "tab" => {
                // Проверяем признаки WebExtension content-процесса в аргументах
                let is_ext = tokens.windows(2).any(|w| {
                    (w[0] == "-remotetype" || w[0] == "--remotetype")
                        && w[1].starts_with("extension")
                }) || tokens
                    .iter()
                    .any(|t| t == "extension" || t.contains("webextension"));
                return Some(if is_ext {
                    ProcessRole::Extension
                } else {
                    ProcessRole::Tab
                });
            }
            _ => {}
        }
    }

    // Фоллбэк по ключевым флагам, если порядок аргументов нестандартный
    if tokens.iter().any(|t| {
        t == "utility"
            || t.starts_with("--utility-sub-type")
            || t.starts_with("-utility-sub-type")
            || t.starts_with("--utilitysubtype")
            || t.starts_with("-utilitysubtype")
            || t.contains("js-oracle")
            || t == "rdd"
    }) {
        return Some(ProcessRole::Utility);
    }
    if tokens.iter().any(|t| t == "gpu") {
        return Some(ProcessRole::Gpu);
    }
    if tokens.iter().any(|t| t == "socket") {
        return Some(ProcessRole::Socket);
    }

    Some(ProcessRole::Tab)
}

/// Проверяет ASCII case-insensitive равенство UTF-16 имени файла без аллокации `String`.
pub(crate) fn eq_ignore_ascii_case_utf16(wide: &[u16], ascii_lower: &str) -> bool {
    let bytes = ascii_lower.as_bytes();
    if wide.len() != bytes.len() {
        return false;
    }
    wide.iter().zip(bytes.iter()).all(|(&w, &b)| {
        w <= 0x7F && (w as u8).to_ascii_lowercase() == b
    })
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedGecko {
    pub pid: u32,
    pub ppid: u32,
    pub exe_lower: &'static str,
    pub gecko_parent_pid: Option<u32>,
    pub child_role: Option<ProcessRole>,
    pub utility_sub_role: Option<String>,
    pub has_wait_for_browser: bool,
}

/// Ограничивает список процессов Gecko строго деревом `known_parent_pid`:
/// - если `known_parent_pid` = `Some(kp)` (`kp != 0`) и `kp` жив — включаем `kp`, его launcher,
///   детей по `-parentPid` и потомков до 4 уровней;
/// - если `known_parent_pid` = `Some(kp)` (`kp != 0`), но `kp` уже завершился — НИКОГДА не падаем
///   на глобальное сканирование всех `firefox.exe` в системе! Включаем только доживающие процессы
///   с `gecko_parent_pid == Some(kp)`;
/// - если `known_parent_pid` = `None` или `Some(0)` — сохраняем старый unscoped-режим.
pub(crate) fn scope_gecko_processes<'a>(
    parsed: &'a [ParsedGecko],
    known_parent_pid: Option<u32>,
    ppid_map: &std::collections::HashMap<u32, u32>,
) -> (Option<u32>, Vec<&'a ParsedGecko>) {
    let mut scoped: Vec<&'a ParsedGecko> = Vec::with_capacity(parsed.len());

    match known_parent_pid.filter(|&pid| pid != 0) {
        Some(kp) if ppid_map.contains_key(&kp) => {
            let root_ppid = ppid_map.get(&kp).copied().unwrap_or(0);
            for p in parsed {
                let is_root = p.pid == kp;
                let is_launcher = p.pid == root_ppid && p.child_role.is_none();
                let is_gecko_child = p.gecko_parent_pid == Some(kp);
                let is_descendant = {
                    let mut cur = p.ppid;
                    let mut matched = false;
                    for _ in 0..4 {
                        if cur == kp {
                            matched = true;
                            break;
                        }
                        match ppid_map.get(&cur) {
                            Some(&next) if next != cur && next != 0 => cur = next,
                            _ => break,
                        }
                    }
                    matched
                };
                if is_root || is_launcher || is_gecko_child || is_descendant {
                    scoped.push(p);
                }
            }
            (Some(kp), scoped)
        }
        Some(dead_kp) => {
            for p in parsed {
                if p.gecko_parent_pid == Some(dead_kp) {
                    scoped.push(p);
                }
            }
            (None, scoped)
        }
        None => {
            // Без контекста parent_pid включаем все процессы Gecko,
            // но plugin-container.exe только если его родитель — процесс Gecko.
            for p in parsed {
                if p.exe_lower == "plugin-container.exe" && !ppid_map.contains_key(&p.ppid) {
                    continue;
                }
                scoped.push(p);
            }
            (None, scoped)
        }
    }
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::{
        classify_child_tokens, eq_ignore_ascii_case_utf16, extract_gecko_parent_pid,
        extract_utility_sub_role, scope_gecko_processes, split_cmdline_lower, CachedPidMeta,
        ClassifiedProcess, ParsedGecko, ProcessRole,
    };
    use crate::metrics::get_nt_query_information_process;
    use std::collections::HashMap;
    use std::ffi::c_void;

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;

    // NTSTATUS коды недостаточного размера буфера
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;
    const STATUS_BUFFER_TOO_SMALL: i32 = 0xC000_0023_u32 as i32;
    const STATUS_BUFFER_OVERFLOW: i32 = 0x8000_0005_u32 as i32;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *const u16,
    }

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, th32_pid: u32) -> *mut c_void;
        fn Process32FirstW(snap: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snap: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    fn match_gecko_exe_utf16(wide: &[u16]) -> Option<&'static str> {
        for name in [
            "firefox.exe",
            "littlechrome.exe",
            "librewolf.exe",
            "waterfox.exe",
            "plugin-container.exe",
        ] {
            if eq_ignore_ascii_case_utf16(wide, name) {
                return Some(name);
            }
        }
        None
    }

    fn is_helper_exe_utf16(wide: &[u16]) -> bool {
        eq_ignore_ascii_case_utf16(wide, "vault-server.exe")
    }

    fn is_gecko_littlechrome_cmdline(tokens: &[String]) -> bool {
        tokens.iter().any(|t| {
            t == "-contentproc"
                || t == "--contentproc"
                || t == "-profile"
                || t == "--profile"
                || t == "-wait-for-browser"
                || t == "--wait-for-browser"
                || t == "--start-debugger-server"
                || t == "-parentpid"
                || t == "--parentpid"
        })
    }

    /// Безопасно читает командную строку процесса через `NtQueryInformationProcess(ProcessCommandLineInformation = 60)`.
    /// Использует стековый буфер 4 КБ (без аллокации кучи в 99.9% случаев) и строго проверяет границы `UNICODE_STRING.Buffer`.
    pub(crate) fn read_process_cmdline(pid: u32) -> Option<String> {
        let nt_query = get_nt_query_information_process()?;
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let res = read_process_cmdline_by_handle(h, nt_query);
            CloseHandle(h);
            res
        }
    }

    unsafe fn decode_unicode_string_from_buf(buf: &[u64]) -> Option<String> {
        let buf_start = buf.as_ptr() as usize;
        let buf_byte_len = buf.len() * std::mem::size_of::<u64>();
        let buf_end = buf_start.checked_add(buf_byte_len)?;

        if buf_byte_len < std::mem::size_of::<UnicodeString>() {
            return None;
        }

        let us = *(buf.as_ptr() as *const UnicodeString);
        if us.length == 0 || us.buffer.is_null() {
            return Some(String::new());
        }

        let str_start = us.buffer as usize;
        let byte_len = us.length as usize;
        let str_end = str_start.checked_add(byte_len)?;

        // Обязательная проверка: указатель Buffer и весь диапазон [str_start, str_end)
        // должны целиком лежать внутри нашего буфера и быть выровнены по u16.
        if str_start < buf_start
            || str_end > buf_end
            || (str_start % std::mem::align_of::<u16>()) != 0
        {
            return None;
        }

        let u16_len = byte_len / 2;
        let slice = std::slice::from_raw_parts(us.buffer, u16_len);
        Some(String::from_utf16_lossy(slice))
    }

    unsafe fn read_process_cmdline_by_handle(
        h: *mut c_void,
        nt_query: crate::metrics::NtQueryInformationProcessFn,
    ) -> Option<String> {
        // Быстрый путь: стековый u64-буфер (выравнивание >= 8 байт) на 4096 байт без аллокации кучи
        let mut stack_buf = [0u64; 512];
        let mut ret_len: u32 = 0;

        let status = nt_query(
            h,
            PROCESS_COMMAND_LINE_INFORMATION,
            stack_buf.as_mut_ptr() as *mut c_void,
            (stack_buf.len() * std::mem::size_of::<u64>()) as u32,
            &mut ret_len,
        );

        if status >= 0 {
            return decode_unicode_string_from_buf(&stack_buf);
        }

        if (status == STATUS_INFO_LENGTH_MISMATCH
            || status == STATUS_BUFFER_TOO_SMALL
            || status == STATUS_BUFFER_OVERFLOW)
            && ret_len > 0
            && ret_len <= 1024 * 1024
        {
            let words = (ret_len as usize).div_ceil(std::mem::size_of::<u64>()) + 4;
            let mut heap_buf: Vec<u64> = vec![0u64; words];
            ret_len = 0;
            let retry_status = nt_query(
                h,
                PROCESS_COMMAND_LINE_INFORMATION,
                heap_buf.as_mut_ptr() as *mut c_void,
                (heap_buf.len() * std::mem::size_of::<u64>()) as u32,
                &mut ret_len,
            );
            if retry_status >= 0 {
                return decode_unicode_string_from_buf(&heap_buf);
            }
        }

        None
    }

    struct RawEntry {
        pid: u32,
        ppid: u32,
        exe_lower: &'static str,
    }

    pub fn enumerate_classified_cached(
        known_parent_pid: Option<u32>,
        extension_pids: &[u32],
        cache: &mut HashMap<u32, CachedPidMeta>,
    ) -> Vec<ClassifiedProcess> {
        let mut raw_gecko: Vec<RawEntry> = Vec::new();
        let mut helpers: Vec<ClassifiedProcess> = Vec::new();

        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap == INVALID_HANDLE_VALUE {
                return helpers;
            }

            let mut entry: ProcessEntry32W = std::mem::zeroed();
            entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;

            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    let end = entry
                        .sz_exe_file
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.sz_exe_file.len());
                    let exe_wide = &entry.sz_exe_file[..end];

                    if let Some(exe_lower) = match_gecko_exe_utf16(exe_wide) {
                        raw_gecko.push(RawEntry {
                            pid: entry.th32_process_id,
                            ppid: entry.th32_parent_process_id,
                            exe_lower,
                        });
                    } else if is_helper_exe_utf16(exe_wide) {
                        helpers.push(ClassifiedProcess {
                            pid: entry.th32_process_id,
                            ppid: entry.th32_parent_process_id,
                            role: ProcessRole::RustHelper,
                            sub_role: None,
                        });
                    }

                    if Process32NextW(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }

        cache.retain(|pid, _| raw_gecko.iter().any(|r| r.pid == *pid));

        let mut parsed: Vec<ParsedGecko> = Vec::with_capacity(raw_gecko.len());
        let mut ppid_map: HashMap<u32, u32> = HashMap::with_capacity(raw_gecko.len());

        for r in raw_gecko {
            ppid_map.insert(r.pid, r.ppid);
            if let Some(cached) = cache
                .get(&r.pid)
                .filter(|m| m.ppid == r.ppid && m.exe_lower == r.exe_lower)
            {
                parsed.push(ParsedGecko {
                    pid: r.pid,
                    ppid: r.ppid,
                    exe_lower: r.exe_lower,
                    gecko_parent_pid: cached.gecko_parent_pid,
                    child_role: cached.child_role,
                    utility_sub_role: cached.utility_sub_role.clone(),
                    has_wait_for_browser: cached.has_wait_for_browser,
                });
                continue;
            }

            let cmdline = read_process_cmdline(r.pid);
            let cmdline_ok = cmdline.is_some();
            let tokens = cmdline
                .as_deref()
                .map(split_cmdline_lower)
                .unwrap_or_default();
            // Различаем Gecko-рантайм `data/runtime/LittleChrome.exe` (имеет -profile/-contentproc/-parentpid)
            // от лёгкого Rust-лаунчера `bin/littlechrome.exe` (RustHelper).
            if r.exe_lower == "littlechrome.exe"
                && known_parent_pid != Some(r.pid)
                && cmdline_ok
                && !is_gecko_littlechrome_cmdline(&tokens)
            {
                ppid_map.remove(&r.pid);
                helpers.push(ClassifiedProcess {
                    pid: r.pid,
                    ppid: r.ppid,
                    role: ProcessRole::RustHelper,
                    sub_role: None,
                });
                continue;
            }
            let gecko_parent_pid = extract_gecko_parent_pid(&tokens);
            let child_role = if r.exe_lower == "plugin-container.exe" {
                Some(ProcessRole::Gmp)
            } else {
                classify_child_tokens(&tokens)
            };
            let utility_sub_role = if child_role == Some(ProcessRole::Utility) {
                extract_utility_sub_role(&tokens)
            } else {
                None
            };
            let has_wait_for_browser = tokens
                .iter()
                .any(|t| t == "-wait-for-browser" || t == "--wait-for-browser");

            if cmdline_ok || r.exe_lower == "plugin-container.exe" {
                cache.insert(
                    r.pid,
                    CachedPidMeta {
                        ppid: r.ppid,
                        exe_lower: r.exe_lower,
                        gecko_parent_pid,
                        child_role,
                        utility_sub_role: utility_sub_role.clone(),
                        has_wait_for_browser,
                    },
                );
            }

            parsed.push(ParsedGecko {
                pid: r.pid,
                ppid: r.ppid,
                exe_lower: r.exe_lower,
                gecko_parent_pid,
                child_role,
                utility_sub_role,
                has_wait_for_browser,
            });
        }

        let (active_parent_pid, scoped) =
            scope_gecko_processes(&parsed, known_parent_pid, &ppid_map);

        #[inline]
        fn push_unique(vec: &mut Vec<u32>, pid: u32) {
            if !vec.contains(&pid) {
                vec.push(pid);
            }
        }

        // Определяем, какие не-contentproc PID имеют contentproc-детей (это настоящие Parent-процессы)
        let mut parents_of_children: Vec<u32> = Vec::with_capacity(4);
        for p in &scoped {
            if p.child_role.is_some() {
                if let Some(gpp) = p.gecko_parent_pid {
                    push_unique(&mut parents_of_children, gpp);
                }
                if ppid_map.contains_key(&p.ppid) {
                    push_unique(&mut parents_of_children, p.ppid);
                }
            }
        }
        if let Some(root_pid) = active_parent_pid {
            push_unique(&mut parents_of_children, root_pid);
        }

        // Находим PID лаунчеров (не-contentproc процесс, чей потомок — Parent)
        let mut launcher_pids: Vec<u32> = Vec::with_capacity(2);
        for &parent_pid in &parents_of_children {
            if let Some(&pp) = ppid_map.get(&parent_pid) {
                if ppid_map.contains_key(&pp) && !parents_of_children.contains(&pp) {
                    push_unique(&mut launcher_pids, pp);
                }
            }
        }

        let mut out = Vec::with_capacity(scoped.len() + helpers.len());
        for p in scoped {
            let role = if active_parent_pid == Some(p.pid) {
                ProcessRole::Parent
            } else if extension_pids.contains(&p.pid) {
                ProcessRole::Extension
            } else if let Some(cr) = p.child_role {
                cr
            } else if launcher_pids.contains(&p.pid) {
                ProcessRole::Launcher
            } else if parents_of_children.contains(&p.pid) {
                ProcessRole::Parent
            } else if p.has_wait_for_browser && !parents_of_children.is_empty() {
                ProcessRole::Launcher
            } else {
                ProcessRole::Parent
            };

            let sub_role = if role == ProcessRole::Utility {
                p.utility_sub_role.clone()
            } else {
                None
            };

            out.push(ClassifiedProcess {
                pid: p.pid,
                ppid: p.ppid,
                role,
                sub_role,
            });
        }

        out.extend(helpers);
        out
    }
}

/// Перечисляет и классифицирует процессы дерева Gecko с кэшированием cmdline по живым PID.
pub fn enumerate_processes_cached(
    known_parent_pid: Option<u32>,
    extension_pids: &[u32],
    cache: &mut std::collections::HashMap<u32, CachedPidMeta>,
) -> Vec<ClassifiedProcess> {
    #[cfg(target_os = "windows")]
    {
        win_impl::enumerate_classified_cached(known_parent_pid, extension_pids, cache)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (known_parent_pid, extension_pids, cache);
        Vec::new()
    }
}

/// Перечисляет и классифицирует процессы дерева Gecko (ограниченного `known_parent_pid`, если задан)
/// и процессы Rust-помощников (`littlechrome.exe`, `vault-server.exe`).
pub fn enumerate_processes(
    known_parent_pid: Option<u32>,
    extension_pids: &[u32],
) -> Vec<ClassifiedProcess> {
    let mut tmp = std::collections::HashMap::new();
    enumerate_processes_cached(known_parent_pid, extension_pids, &mut tmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_gecko_child_roles() {
        let gpu = split_cmdline_lower(
            r#""C:\Program Files\Firefox Developer Edition\firefox.exe" -contentproc -parentBuildID 20260101 -parentPid 4200 -appDir "C:\app" 1 gpu"#,
        );
        assert_eq!(extract_gecko_parent_pid(&gpu), Some(4200));
        assert_eq!(classify_child_tokens(&gpu), Some(ProcessRole::Gpu));

        let tab = split_cmdline_lower(
            r#""C:\Program Files\Firefox Developer Edition\firefox.exe" -contentproc -isForBrowser -parentPid 4200 2 tab"#,
        );
        assert_eq!(classify_child_tokens(&tab), Some(ProcessRole::Tab));

        let ext = split_cmdline_lower(
            r#""C:\Program Files\Firefox Developer Edition\firefox.exe" -contentproc -remoteType extension -parentPid 4200 3 tab"#,
        );
        assert_eq!(classify_child_tokens(&ext), Some(ProcessRole::Extension));

        let util = split_cmdline_lower(
            r#""C:\Program Files\Firefox Developer Edition\firefox.exe" -contentproc -parentPid 4200 --utility-sub-type=js-oracle -sandboxingKind 0 4 utility"#,
        );
        assert_eq!(classify_child_tokens(&util), Some(ProcessRole::Utility));
        assert_eq!(
            extract_utility_sub_role(&util).as_deref(),
            Some("js-oracle (sandboxingKind=0)")
        );

        let util_kind_only = split_cmdline_lower(
            r#""C:\Program Files\Firefox Developer Edition\firefox.exe" -contentproc -parentPid 4200 -sandboxingKind 2 4 utility"#,
        );
        assert_eq!(
            extract_utility_sub_role(&util_kind_only).as_deref(),
            Some("sandboxingKind=2")
        );

        let rdd = split_cmdline_lower(
            r#""C:\Program Files\Firefox Developer Edition\firefox.exe" -contentproc -parentPid 4200 4 rdd"#,
        );
        assert_eq!(classify_child_tokens(&rdd), Some(ProcessRole::Utility));
        assert_eq!(extract_utility_sub_role(&rdd).as_deref(), Some("rdd"));

        let sock = split_cmdline_lower(
            r#""C:\Program Files\Firefox Developer Edition\firefox.exe" -contentproc -parentPid 4200 5 socket"#,
        );
        assert_eq!(classify_child_tokens(&sock), Some(ProcessRole::Socket));

        let gmp = split_cmdline_lower(
            r#""C:\Program Files\Firefox Developer Edition\plugin-container.exe" -greomni omni.ja gmp-widevinecdm 6 gmplugin"#,
        );
        assert_eq!(classify_child_tokens(&gmp), Some(ProcessRole::Gmp));

        let parent = split_cmdline_lower(
            r#""C:\Program Files\Firefox Developer Edition\firefox.exe" -profile "C:\p" -no-remote -wait-for-browser --start-debugger-server 54321"#,
        );
        assert_eq!(classify_child_tokens(&parent), None);
    }

    #[test]
    fn test_eq_ignore_ascii_case_utf16() {
        let wide: Vec<u16> = "FireFox.EXE".encode_utf16().collect();
        assert!(eq_ignore_ascii_case_utf16(&wide, "firefox.exe"));
        assert!(!eq_ignore_ascii_case_utf16(&wide, "chrome.exe"));
        assert!(!eq_ignore_ascii_case_utf16(&wide, "firefox.ex"));
    }

    #[test]
    fn test_scope_gecko_processes_dead_parent_does_not_leak_unrelated_firefox() {
        let unrelated_parent = ParsedGecko {
            pid: 9001,
            ppid: 1,
            exe_lower: "firefox.exe",
            gecko_parent_pid: None,
            child_role: None,
            utility_sub_role: None,
            has_wait_for_browser: false,
        };
        let unrelated_tab = ParsedGecko {
            pid: 9002,
            ppid: 9001,
            exe_lower: "firefox.exe",
            gecko_parent_pid: Some(9001),
            child_role: Some(ProcessRole::Tab),
            utility_sub_role: None,
            has_wait_for_browser: false,
        };

        let parsed = vec![unrelated_parent.clone(), unrelated_tab.clone()];
        let ppid_map: std::collections::HashMap<u32, u32> =
            parsed.iter().map(|p| (p.pid, p.ppid)).collect();

        // Tracked parent exited (dead_pid = 4200): MUST return 0 Gecko processes, NOT unrelated firefox.exe!
        let (active, scoped) = scope_gecko_processes(&parsed, Some(4200), &ppid_map);
        assert_eq!(active, None);
        assert!(
            scoped.is_empty(),
            "dead known_parent_pid must not fall back to unrelated firefox.exe"
        );

        // If a lingering child of dead_pid=4200 is still present, include ONLY that child.
        let lingering_child = ParsedGecko {
            pid: 4205,
            ppid: 4200,
            exe_lower: "firefox.exe",
            gecko_parent_pid: Some(4200),
            child_role: Some(ProcessRole::Tab),
            utility_sub_role: None,
            has_wait_for_browser: false,
        };
        let parsed_with_lingering = vec![unrelated_parent, unrelated_tab, lingering_child];
        let ppid_map2: std::collections::HashMap<u32, u32> = parsed_with_lingering
            .iter()
            .map(|p| (p.pid, p.ppid))
            .collect();
        let (active2, scoped2) = scope_gecko_processes(&parsed_with_lingering, Some(4200), &ppid_map2);
        assert_eq!(active2, None);
        assert_eq!(scoped2.len(), 1);
        assert_eq!(scoped2[0].pid, 4205);

        // Live known_parent_pid = Some(9001) scopes to 9001 + 9002 only.
        let (active3, scoped3) = scope_gecko_processes(&parsed_with_lingering, Some(9001), &ppid_map2);
        assert_eq!(active3, Some(9001));
        let pids3: Vec<u32> = scoped3.iter().map(|p| p.pid).collect();
        assert_eq!(pids3, vec![9001, 9002]);

        // None / Some(0) preserves legacy unscoped fallback.
        let (active_none, scoped_none) = scope_gecko_processes(&parsed_with_lingering, None, &ppid_map2);
        assert_eq!(active_none, None);
        assert_eq!(scoped_none.len(), 3);
        let (active_zero, scoped_zero) = scope_gecko_processes(&parsed_with_lingering, Some(0), &ppid_map2);
        assert_eq!(active_zero, None);
        assert_eq!(scoped_zero.len(), 3);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn test_read_own_cmdline_safely() {
        let cmd = win_impl::read_process_cmdline(std::process::id());
        assert!(cmd.is_some(), "reading current process cmdline must succeed");
        assert!(!cmd.unwrap().is_empty());
    }
}
