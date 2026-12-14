//! WebAssembly bridge exposing `littlechrome_engine::filter::is_blocked_url` to the
//! LittleChrome WebExtension (`extension/lib/blocker.js`), which Gecko calls through
//! `webRequest.onBeforeRequest` (blocking) for every matching network request.
//!
//! ABI (no wasm-bindgen, no per-call allocation):
//! - `lc_buf_ptr() -> *mut u8`: address of a static UTF-8 input buffer.
//! - `lc_buf_cap() -> u32`: its capacity in bytes.
//! - `lc_is_blocked(len, is_private) -> u32`: 1 if the URL written into the buffer
//!   (first `len` bytes) must be blocked, else 0. Invalid UTF-8 or `len > cap` -> 0.
//! - `lc_rule_count() -> u32`: number of native rules (diagnostics).

use littlechrome_engine::filter;

pub const BUF_CAP: usize = 8192;

static mut URL_BUF: [u8; BUF_CAP] = [0; BUF_CAP];

#[no_mangle]
pub extern "C" fn lc_buf_ptr() -> *mut u8 {
    // Single-threaded wasm instance; JS only writes before calling lc_is_blocked.
    std::ptr::addr_of_mut!(URL_BUF) as *mut u8
}

#[no_mangle]
pub extern "C" fn lc_buf_cap() -> u32 {
    BUF_CAP as u32
}

/// Pure check used by the exported ABI and by native tests.
pub fn check_bytes(bytes: &[u8], is_private: bool) -> bool {
    match std::str::from_utf8(bytes) {
        Ok(url) => filter::is_blocked_url(url, is_private),
        Err(_) => false,
    }
}

#[no_mangle]
pub extern "C" fn lc_is_blocked(len: u32, is_private: u32) -> u32 {
    let len = len as usize;
    if len > BUF_CAP {
        return 0;
    }
    // SAFETY: see lc_buf_ptr; bounds checked above.
    let bytes = unsafe { std::slice::from_raw_parts(std::ptr::addr_of!(URL_BUF) as *const u8, len) };
    check_bytes(bytes, is_private != 0) as u32
}

#[no_mangle]
pub extern "C" fn lc_rule_count() -> u32 {
    filter::blocked_domain_count() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_matches_engine_filter() {
        assert!(check_bytes(b"https://www.google-analytics.com/g/collect", false));
        assert!(check_bytes(b"https://spclient.wg.spotify.com/ad-logic/x", false));
        assert!(!check_bytes(b"https://open.spotify.com/track/1", false));
        assert!(!check_bytes(b"http://127.0.0.1:8765/api/vault", false));
        assert!(!check_bytes(&[0xff, 0xfe], false));
        assert!(lc_rule_count() > 0);
    }

    #[test]
    fn buffer_roundtrip_and_oversize_rejected() {
        let url = b"https://mc.yandex.ru/watch/1";
        unsafe {
            std::ptr::copy_nonoverlapping(url.as_ptr(), lc_buf_ptr(), url.len());
        }
        assert_eq!(lc_is_blocked(url.len() as u32, 0), 1);
        assert_eq!(lc_is_blocked((BUF_CAP + 1) as u32, 0), 0);
    }
}
