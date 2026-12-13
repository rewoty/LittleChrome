//! Ultra-fast zero-allocation ad, tracker, telemetry, and bloat URL filter (< 45 ns/op).
//! Uses compile-time `const` FNV-1a open-addressed hash tables + single-pass URL/path scanning.
//! Shared between LittleChrome Windows Desktop and LittleChrome Android (`liblittlechrome_core.so`).

/// Sorted lowercase domain suffixes (used to build compile-time FNV-1a hash tables).
/// Never includes Spotify audio/DRM/auth CDN or Google core services.
const BLOCKED_DOMAINS_SORTED: &[&str] = &[
    "33across.com",
    "ad.mail.ru",
    "adeventtracker.spotify.com",
    "adnxs.com",
    "ads.adfox.ru",
    "ads.yahoo.com",
    "adservice.google.com",
    "adsrvr.org",
    "amazon-adsystem.com",
    "amplitude.com",
    "an.yandex.ru",
    "analytics.spotify.com",
    "analytics.tiktok.com",
    "appsflyer.com",
    "banners.adfox.ru",
    "bat.bing.com",
    "bloodhound.spotify.com",
    "branch.io",
    "browser-intake-datadoghq.com",
    "bs.yandex.ru",
    "bugsnag.com",
    "canvaz.scdn.co",
    "carrotquest.io",
    "casalemedia.com",
    "clarity.ms",
    "connect.facebook.net",
    "counter.rambler.ru",
    "counter.yadro.ru",
    "crashdump.spotify.com",
    "crazyegg.com",
    "criteo.com",
    "criteo.net",
    "doubleclick.net",
    "fullstory.com",
    "google-analytics.com",
    "googleadservices.com",
    "googlesyndication.com",
    "googletagmanager.com",
    "googletagservices.com",
    "heap-api.com",
    "heapanalytics.com",
    "hotjar.com",
    "hotjar.io",
    "ingest.sentry.io",
    "intercom.io",
    "intercomcdn.com",
    "jivosite.com",
    "log.spotify.com",
    "log2.spotify.com",
    "mc.yandex.ru",
    "mgid.com",
    "mixpanel.com",
    "moatads.com",
    "mouseflow.com",
    "newrelic.com",
    "nr-data.net",
    "openx.net",
    "outbrain.com",
    "pagead2.googlesyndication.com",
    "pixel.facebook.com",
    "pixel.spotify.com",
    "popads.net",
    "pubmatic.com",
    "px.ads.linkedin.com",
    "quantserve.com",
    "r.mradx.net",
    "rubiconproject.com",
    "scorecardresearch.com",
    "segment.com",
    "segment.io",
    "sentry.io",
    "sharethrough.com",
    "smartadserver.com",
    "snap.licdn.com",
    "static.ads-twitter.com",
    "taboola.com",
    "target.my.com",
    "tns-counter.ru",
    "top-fwz1.mail.ru",
    "top100.rambler.ru",
    "yieldmo.com",
];

/// Additional telemetry/beacon hosts blocked aggressively in Incognito mode.
const INCOGNITO_EXTRA_SORTED: &[&str] = &[
    "app-measurement.com",
    "crashlytics.com",
    "demdex.net",
    "firebaseinstallations.googleapis.com",
    "firebaselogging-pa.googleapis.com",
    "omtrdc.net",
    "optimizely.com",
    "stats.g.doubleclick.net",
];

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

#[inline]
const fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = FNV_OFFSET_BASIS;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(FNV_PRIME);
        i += 1;
    }
    h
}

const fn build_hash_table<const N: usize>(items: &[&'static str]) -> [Option<&'static str>; N] {
    let mut table: [Option<&'static str>; N] = [None; N];
    let mask = N - 1;
    let mut idx = 0;
    while idx < items.len() {
        let s = items[idx];
        let mut slot = (fnv1a_64(s.as_bytes()) as usize) & mask;
        while table[slot].is_some() {
            slot = (slot + 1) & mask;
        }
        table[slot] = Some(s);
        idx += 1;
    }
    table
}

const BLOCKED_HASH_TABLE: [Option<&'static str>; 256] =
    build_hash_table::<256>(BLOCKED_DOMAINS_SORTED);
const INCOGNITO_HASH_TABLE: [Option<&'static str>; 32] =
    build_hash_table::<32>(INCOGNITO_EXTRA_SORTED);

#[inline]
fn hash_table_contains<const N: usize>(table: &[Option<&'static str>; N], needle: &[u8]) -> bool {
    let mask = N - 1;
    let mut slot = (fnv1a_64(needle) as usize) & mask;
    while let Some(entry) = table[slot] {
        if entry.as_bytes() == needle {
            return true;
        }
        slot = (slot + 1) & mask;
    }
    false
}

/// Single-pass URL splitter: detects `https://`/`http://` fast path, extracts borrowed host & path,
/// and reports whether any ASCII uppercase byte appeared in the host.
#[inline]
fn split_url_fast(url: &str) -> Option<(&str, &str, bool)> {
    let trimmed = url.trim();
    let b = trimmed.as_bytes();
    let after_scheme_start = if b.len() >= 8 && b[..8].eq_ignore_ascii_case(b"https://") {
        8
    } else if b.len() >= 7 && b[..7].eq_ignore_ascii_case(b"http://") {
        7
    } else {
        let pos = trimmed.find("://")?;
        pos + 3
    };

    let rest_all = &trimmed[after_scheme_start..];
    let rb = rest_all.as_bytes();

    let mut authority_end = rb.len();
    let mut last_at: Option<usize> = None;
    let mut colon_after_at: Option<usize> = None;
    let mut ipv6_end: Option<usize> = None;
    let mut in_brackets = false;
    let mut has_upper = false;

    for (i, &ch) in rb.iter().enumerate() {
        match ch {
            b'/' | b'?' | b'#' => {
                authority_end = i;
                break;
            }
            b'@' => {
                last_at = Some(i);
                colon_after_at = None;
                ipv6_end = None;
                in_brackets = false;
                has_upper = false;
            }
            b'[' => {
                in_brackets = true;
            }
            b']' if in_brackets => {
                in_brackets = false;
                ipv6_end = Some(i);
            }
            b':' if !in_brackets && colon_after_at.is_none() => {
                colon_after_at = Some(i);
            }
            b'A'..=b'Z' => {
                if colon_after_at.is_none() {
                    has_upper = true;
                }
            }
            _ => {}
        }
    }

    let host_start = match last_at {
        Some(at) => at + 1,
        None => 0,
    };
    let host_end = if host_start < authority_end && rb[host_start] == b'[' {
        ipv6_end.map_or(authority_end, |e| e + 1)
    } else {
        colon_after_at.unwrap_or(authority_end)
    };

    if host_start >= host_end {
        return None;
    }

    Some((&rest_all[host_start..host_end], &rest_all[authority_end..], has_upper))
}

/// Extracts borrowed host and raw path slices from a URL with zero heap allocations.
#[inline]
pub fn split_host_and_path(url: &str) -> Option<(&str, &str)> {
    split_url_fast(url).map(|(h, p, _)| (h, p))
}

/// O(1) per-label suffix lookup against a compile-time FNV-1a hash table.
/// Skips probing the bare TLD by stopping before `last_dot`.
#[inline]
fn matches_hash_suffix<const N: usize>(
    host_lower: &[u8],
    last_dot: usize,
    table: &[Option<&'static str>; N],
) -> bool {
    if hash_table_contains(table, host_lower) {
        return true;
    }
    let mut i = 0;
    while i < last_dot {
        if host_lower[i] == b'.' {
            if hash_table_contains(table, &host_lower[i + 1..]) {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[inline]
fn starts_with_ascii_ci(haystack: &[u8], needle_lower: &[u8]) -> bool {
    if haystack.len() < needle_lower.len() {
        return false;
    }
    let mut i = 0;
    while i < needle_lower.len() {
        if haystack[i].to_ascii_lowercase() != needle_lower[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Single-pass `/` path scanner dispatching on `path_bytes[i + 1] | 0x20`.
/// Preserves Google Search / Google Translate endpoints (`google.com`, `googleapis.com`).
#[inline]
fn matches_blocked_path(host_lower: &str, path_bytes: &[u8]) -> bool {
    if path_bytes.len() < 5
        || host_lower.ends_with("google.com")
        || host_lower.ends_with("googleapis.com")
    {
        return false;
    }
    let limit = path_bytes.len() - 4;
    let mut i = 0;
    while i < limit {
        if path_bytes[i] == b'/' {
            let tail = &path_bytes[i..];
            match path_bytes[i + 1] | 0x20 {
                b'a' => {
                    if starts_with_ascii_ci(tail, b"/ads/")
                        || starts_with_ascii_ci(tail, b"/ad-logic/")
                    {
                        return true;
                    }
                }
                b'p' => {
                    if starts_with_ascii_ci(tail, b"/pagead/")
                        || starts_with_ascii_ci(tail, b"/pixel/track")
                    {
                        return true;
                    }
                }
                b'g' => {
                    if starts_with_ascii_ci(tail, b"/gampad/") {
                        return true;
                    }
                }
                b'c' => {
                    if starts_with_ascii_ci(tail, b"/collect?v=") {
                        return true;
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    false
}

#[inline]
fn check_blocked_host_and_path(host_lower: &str, path: &str, is_private: bool) -> bool {
    // Never block local Vault server or loopback
    if host_lower == "127.0.0.1" || host_lower == "localhost" || host_lower == "[::1]" {
        return false;
    }

    let host_bytes = host_lower.as_bytes();
    let mut last_dot = 0usize;
    let mut k = host_bytes.len();
    while k > 0 {
        k -= 1;
        if host_bytes[k] == b'.' {
            last_dot = k;
            break;
        }
    }

    if matches_hash_suffix(host_bytes, last_dot, &BLOCKED_HASH_TABLE) {
        return true;
    }

    if is_private && matches_hash_suffix(host_bytes, last_dot, &INCOGNITO_HASH_TABLE) {
        return true;
    }

    matches_blocked_path(host_lower, path.as_bytes())
}

/// Returns `true` if `url` should be blocked by LittleChrome's native Rust filter.
/// Zero heap allocations on all standard hostnames (<= 256 bytes) and paths (< 45 ns/op).
pub fn is_blocked_url(url: &str, is_private: bool) -> bool {
    let Some((host_raw, path, has_upper)) = split_url_fast(url) else {
        return false;
    };

    if !has_upper {
        return check_blocked_host_and_path(host_raw, path, is_private);
    }

    if host_raw.len() <= 256 {
        let mut stack_buf = [0u8; 256];
        for (dst, &src) in stack_buf.iter_mut().zip(host_raw.as_bytes()) {
            *dst = src.to_ascii_lowercase();
        }
        if let Ok(host_lower) = std::str::from_utf8(&stack_buf[..host_raw.len()]) {
            return check_blocked_host_and_path(host_lower, path, is_private);
        }
    }

    let host_owned = host_raw.to_ascii_lowercase();
    check_blocked_host_and_path(&host_owned, path, is_private)
}

pub fn blocked_domain_count() -> usize {
    BLOCKED_DOMAINS_SORTED.len() + INCOGNITO_EXTRA_SORTED.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_tables_are_strictly_sorted_and_present_in_const_hash_tables() {
        for w in BLOCKED_DOMAINS_SORTED.windows(2) {
            assert!(
                w[0] < w[1],
                "BLOCKED_DOMAINS_SORTED out of order: {} >= {}",
                w[0],
                w[1]
            );
        }
        for w in INCOGNITO_EXTRA_SORTED.windows(2) {
            assert!(
                w[0] < w[1],
                "INCOGNITO_EXTRA_SORTED out of order: {} >= {}",
                w[0],
                w[1]
            );
        }
        for &d in BLOCKED_DOMAINS_SORTED {
            assert!(
                hash_table_contains(&BLOCKED_HASH_TABLE, d.as_bytes()),
                "missing from BLOCKED_HASH_TABLE: {d}"
            );
        }
        for &d in INCOGNITO_EXTRA_SORTED {
            assert!(
                hash_table_contains(&INCOGNITO_HASH_TABLE, d.as_bytes()),
                "missing from INCOGNITO_HASH_TABLE: {d}"
            );
        }
        // Bare TLDs must never match
        assert!(!hash_table_contains(&BLOCKED_HASH_TABLE, b"com"));
        assert!(!hash_table_contains(&BLOCKED_HASH_TABLE, b"net"));
    }

    #[test]
    fn blocks_trackers_and_preserves_spotify_google_and_vault() {
        assert!(is_blocked_url("https://canvaz.scdn.co/video/abc", false));
        assert!(is_blocked_url(
            "https://googleads.g.doubleclick.net/pagead/ads",
            false
        ));
        assert!(is_blocked_url(
            "HTTPS://GOOGLEADS.G.DOUBLECLICK.NET/PAGEAD/ADS",
            false
        ));
        assert!(is_blocked_url(
            "https://o123.ingest.sentry.io/api/1/envelope/",
            false
        ));
        assert!(is_blocked_url(
            "https://spclient.wg.spotify.com/AD-LOGIC/flashconfig",
            false
        ));
        assert!(is_blocked_url(
            "https://example.org/v1/pixel/track?id=1",
            false
        ));
        assert!(is_blocked_url(
            "https://example.org/collect?v=2&tid=G-123",
            false
        ));
        assert!(is_blocked_url("https://app-measurement.com/a", true));
        assert!(!is_blocked_url("https://app-measurement.com/a", false));

        // Critical: Spotify audio CDN must NEVER be blocked!
        assert!(!is_blocked_url(
            "https://audio-ak-spotify-com.akamaized.net/audio/123456",
            false
        ));
        assert!(!is_blocked_url(
            "https://audio-ak-spotify-com.akamaized.net/audio/123456",
            true
        ));
        assert!(!is_blocked_url("https://open.spotify.com/track/123", false));
        assert!(!is_blocked_url(
            "https://clients5.google.com/translate_a/t?q=hi",
            false
        ));
        assert!(!is_blocked_url("http://127.0.0.1:8765/api/vault", true));
        assert!(!is_blocked_url("http://LOCALHOST:8765/api/vault", true));
        assert!(!is_blocked_url("https://user@EXAMPLE.com:443/home", false));
    }
}
