//! Native Rust Linux/Android memory sampler and allocator page reclaimer.
//! Reads `/proc/self/smaps_rollup` and sibling UID child processes directly in Rust
//! using reusable stack buffers and direct byte-slice scanning (zero per-PID heap
//! allocations, zero Binder IPC overhead), and purges unused native heap pages via
//! Android bionic/Scudo `mallopt`.

#[cfg(any(target_os = "android", target_os = "linux"))]
use std::fs::{self, File};
#[cfg(any(target_os = "android", target_os = "linux"))]
use std::io::Read;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinuxMemoryStats {
    pub total_pss_kb: u64,
    pub private_dirty_kb: u64,
    pub process_count: u32,
}

/// Parses the first ASCII unsigned decimal integer after skipping spaces/tabs.
#[inline]
fn parse_first_u64(mut bytes: &[u8]) -> Option<u64> {
    while let Some(&b) = bytes.first() {
        if b == b' ' || b == b'\t' {
            bytes = &bytes[1..];
        } else {
            break;
        }
    }
    let mut val = 0u64;
    let mut saw_digit = false;
    for &b in bytes {
        if b.is_ascii_digit() {
            saw_digit = true;
            val = val.saturating_mul(10).saturating_add((b - b'0') as u64);
        } else {
            break;
        }
    }
    if saw_digit {
        Some(val)
    } else {
        None
    }
}

/// Zero-allocation parser for `/proc/<pid>/smaps_rollup` raw bytes.
/// Stops scanning as soon as both `Pss:` and `Private_Dirty:` are found.
pub fn parse_smaps_rollup_bytes(data: &[u8]) -> Option<(u64, u64)> {
    let mut pss = 0u64;
    let mut priv_dirty = 0u64;
    let mut found_pss = false;
    let mut found_priv_dirty = false;

    for line in data.split(|&b| b == b'\n') {
        if !found_pss {
            if let Some(rest) = line.strip_prefix(b"Pss:") {
                pss = parse_first_u64(rest).unwrap_or(0);
                found_pss = true;
                if found_priv_dirty {
                    break;
                }
                continue;
            }
        }
        if !found_priv_dirty {
            if let Some(rest) = line.strip_prefix(b"Private_Dirty:") {
                priv_dirty = parse_first_u64(rest).unwrap_or(0);
                found_priv_dirty = true;
                if found_pss {
                    break;
                }
            }
        }
    }

    if found_pss || found_priv_dirty {
        Some((pss, priv_dirty))
    } else {
        None
    }
}

/// Zero-allocation parser for the real UID line (`Uid:\t<real> ...`) in `/proc/<pid>/status`.
pub fn parse_status_uid_bytes(data: &[u8]) -> Option<u32> {
    for line in data.split(|&b| b == b'\n') {
        if let Some(rest) = line.strip_prefix(b"Uid:") {
            let uid = parse_first_u64(rest)?;
            return u32::try_from(uid).ok();
        }
    }
    None
}

/// Formats `/proc/<pid_or_self>/<file>` directly into a reusable stack buffer without heap allocation.
pub fn format_proc_path<'a>(
    buf: &'a mut [u8; 64],
    pid_segment: &str,
    suffix: &str,
) -> Option<&'a str> {
    const PREFIX: &[u8] = b"/proc/";
    let pid_b = pid_segment.as_bytes();
    let suf_b = suffix.as_bytes();
    let total = PREFIX.len() + pid_b.len() + 1 + suf_b.len();
    if total > buf.len() {
        return None;
    }
    let mut pos = 0;
    buf[pos..pos + PREFIX.len()].copy_from_slice(PREFIX);
    pos += PREFIX.len();
    buf[pos..pos + pid_b.len()].copy_from_slice(pid_b);
    pos += pid_b.len();
    buf[pos] = b'/';
    pos += 1;
    buf[pos..pos + suf_b.len()].copy_from_slice(suf_b);
    pos += suf_b.len();
    std::str::from_utf8(&buf[..pos]).ok()
}

#[cfg(any(target_os = "android", target_os = "linux"))]
fn read_into_buf(path: &str, buf: &mut [u8]) -> Option<usize> {
    let mut file = File::open(path).ok()?;
    let mut total = 0usize;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    if total > 0 {
        Some(total)
    } else {
        None
    }
}

#[cfg(any(target_os = "android", target_os = "linux"))]
fn read_uid_with_buf(
    path_buf: &mut [u8; 64],
    read_buf: &mut [u8; 4096],
    pid_segment: &str,
) -> Option<u32> {
    let path = format_proc_path(path_buf, pid_segment, "status")?;
    // `Uid:` always appears within the first ~512 bytes of `/proc/<pid>/status`.
    let n = read_into_buf(path, &mut read_buf[..1024])?;
    parse_status_uid_bytes(&read_buf[..n])
}

#[cfg(any(target_os = "android", target_os = "linux"))]
fn read_smaps_with_buf(
    path_buf: &mut [u8; 64],
    read_buf: &mut [u8; 4096],
    pid_segment: &str,
) -> Option<(u64, u64)> {
    let path = format_proc_path(path_buf, pid_segment, "smaps_rollup")?;
    let n = read_into_buf(path, read_buf)?;
    parse_smaps_rollup_bytes(&read_buf[..n])
}

/// Formats an unsigned 32-bit PID as ASCII decimal into a stack buffer with zero allocations.
pub fn format_pid_u32<'a>(buf: &'a mut [u8; 16], mut pid: u32) -> &'a str {
    if pid == 0 {
        buf[0] = b'0';
        return std::str::from_utf8(&buf[..1]).unwrap_or("0");
    }
    let mut pos = buf.len();
    while pid > 0 {
        pos -= 1;
        buf[pos] = b'0' + (pid % 10) as u8;
        pid /= 10;
    }
    std::str::from_utf8(&buf[pos..]).unwrap_or("")
}

/// Samples PSS & Private Dirty memory specifically for a provided list of PIDs
/// (reusing stack buffers; zero heap allocations). Returns `process_count` equal to
/// the number of PIDs that were successfully readable via `/proc/<pid>/smaps_rollup`.
pub fn sample_pids_memory(pids: &[i32]) -> LinuxMemoryStats {
    #[cfg(any(target_os = "android", target_os = "linux"))]
    {
        let mut stats = LinuxMemoryStats::default();
        let mut path_buf = [0u8; 64];
        let mut read_buf = [0u8; 4096];
        let mut pid_buf = [0u8; 16];

        for &raw_pid in pids {
            if raw_pid <= 0 {
                continue;
            }
            let pid_str = format_pid_u32(&mut pid_buf, raw_pid as u32);
            if let Some((pss, priv_dirty)) =
                read_smaps_with_buf(&mut path_buf, &mut read_buf, pid_str)
            {
                stats.total_pss_kb = stats.total_pss_kb.saturating_add(pss);
                stats.private_dirty_kb = stats.private_dirty_kb.saturating_add(priv_dirty);
                stats.process_count = stats.process_count.saturating_add(1);
            }
        }
        stats
    }

    #[cfg(not(any(target_os = "android", target_os = "linux")))]
    {
        let _ = pids;
        LinuxMemoryStats::default()
    }
}

/// Samples PSS & Private Dirty memory across our own app process and any accessible Gecko child PIDs.
/// Reuses stack buffers for path construction and `/proc` reads (zero per-PID heap allocations).
pub fn sample_app_memory() -> LinuxMemoryStats {
    #[cfg(any(target_os = "android", target_os = "linux"))]
    {
        let mut stats = LinuxMemoryStats::default();
        let mut path_buf = [0u8; 64];
        let mut read_buf = [0u8; 4096];

        let my_uid = read_uid_with_buf(&mut path_buf, &mut read_buf, "self");

        if let (Some(uid), Ok(entries)) = (my_uid, fs::read_dir("/proc")) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(name_str) = name.to_str() else {
                    continue;
                };
                if name_str.is_empty() || !name_str.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                if read_uid_with_buf(&mut path_buf, &mut read_buf, name_str) == Some(uid) {
                    if let Some((pss, priv_dirty)) =
                        read_smaps_with_buf(&mut path_buf, &mut read_buf, name_str)
                    {
                        stats.total_pss_kb = stats.total_pss_kb.saturating_add(pss);
                        stats.private_dirty_kb = stats.private_dirty_kb.saturating_add(priv_dirty);
                        stats.process_count = stats.process_count.saturating_add(1);
                    }
                }
            }
        }

        if stats.process_count == 0 {
            if let Some((pss, priv_dirty)) =
                read_smaps_with_buf(&mut path_buf, &mut read_buf, "self")
            {
                stats.total_pss_kb = pss;
                stats.private_dirty_kb = priv_dirty;
                stats.process_count = 1;
            }
        }

        stats
    }

    #[cfg(not(any(target_os = "android", target_os = "linux")))]
    {
        LinuxMemoryStats::default()
    }
}

/// Invokes Android bionic / Scudo `mallopt(M_PURGE_ALL / M_PURGE, 0)`
/// to immediately return freed native heap pages back to the OS kernel.
pub fn reclaim_native_heap() -> i32 {
    #[cfg(target_os = "android")]
    {
        // Android bionic M_PURGE = -101, M_PURGE_ALL = -104 (Android 14+ Scudo)
        extern "C" {
            fn mallopt(param: i32, value: i32) -> i32;
        }
        unsafe {
            let r1 = mallopt(-104, 0);
            let r2 = mallopt(-101, 0);
            if r1 != 0 || r2 != 0 {
                1
            } else {
                0
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_smaps_rollup_bytes_zero_alloc() {
        let sample = b"12c00000-7fffe0000000 ---p 00000000 00:00 0   [rollup]\n\
Rss:              148204 kB\n\
Pss:               92416 kB\n\
Pss_Anon:          61200 kB\n\
Shared_Clean:      42100 kB\n\
Private_Clean:      8100 kB\n\
Private_Dirty:     64320 kB\n\
Referenced:       120000 kB\n";

        assert_eq!(parse_smaps_rollup_bytes(sample), Some((92416, 64320)));
        assert_eq!(parse_smaps_rollup_bytes(b"empty\n"), None);
    }

    #[test]
    fn test_parse_status_uid_bytes_zero_alloc() {
        let sample = b"Name:\tlittlechrome\n\
Umask:\t0077\n\
State:\tS (sleeping)\n\
Tgid:\t12345\n\
Pid:\t12345\n\
PPid:\t890\n\
Uid:\t10248\t10248\t10248\t10248\n\
Gid:\t10248\t10248\t10248\t10248\n";

        assert_eq!(parse_status_uid_bytes(sample), Some(10248));
        assert_eq!(parse_status_uid_bytes(b"Name:\tinit\n"), None);
    }

    #[test]
    fn test_format_proc_path_stack_buffer() {
        let mut buf = [0u8; 64];
        assert_eq!(
            format_proc_path(&mut buf, "self", "status"),
            Some("/proc/self/status")
        );
        assert_eq!(
            format_proc_path(&mut buf, "12345", "smaps_rollup"),
            Some("/proc/12345/smaps_rollup")
        );
    }

    #[test]
    fn test_format_pid_u32_zero_alloc() {
        let mut buf = [0u8; 16];
        assert_eq!(format_pid_u32(&mut buf, 0), "0");
        assert_eq!(format_pid_u32(&mut buf, 7), "7");
        assert_eq!(format_pid_u32(&mut buf, 42195), "42195");
        assert_eq!(format_pid_u32(&mut buf, u32::MAX), "4294967295");
    }
}
