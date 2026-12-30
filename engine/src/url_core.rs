//! Cross-platform zero-allocation URL normalization, DNS-over-HTTPS presets, search engine routing,
//! and ultra-fast UTF-8 byte-loop language detection for automatic page translation.

use serde::{Deserialize, Serialize};

pub const HOME_URL: &str = "littlechrome://home";

pub const SEARCH_GOOGLE: &str = "google";
pub const SEARCH_DUCKDUCKGO: &str = "duckduckgo";
pub const SEARCH_TOR: &str = "tor";

pub const DNS_SYSTEM: &str = "system";
pub const DNS_CLOUDFLARE: &str = "cloudflare";
pub const DNS_GOOGLE: &str = "google";
pub const DNS_OPENDNS: &str = "opendns";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnsConfig {
    pub id: &'static str,
    pub label: &'static str,
    pub trr_mode: i32,
    pub doh_uri: &'static str,
    pub bootstrap_addr: &'static str,
}

/// Resolves a DNS-over-HTTPS preset (`system`, `cloudflare`, `google`, `opendns`) with zero allocations.
#[inline]
pub fn resolve_dns_config(provider_id: &str) -> DnsConfig {
    let trimmed = provider_id.trim();
    if trimmed.eq_ignore_ascii_case(DNS_CLOUDFLARE) {
        DnsConfig {
            id: DNS_CLOUDFLARE,
            label: "Cloudflare (1.1.1.1)",
            trr_mode: 2,
            doh_uri: "https://mozilla.cloudflare-dns.com/dns-query",
            bootstrap_addr: "1.1.1.1",
        }
    } else if trimmed.eq_ignore_ascii_case(DNS_GOOGLE) {
        DnsConfig {
            id: DNS_GOOGLE,
            label: "Google (8.8.8.8)",
            trr_mode: 2,
            doh_uri: "https://dns.google/dns-query",
            bootstrap_addr: "8.8.8.8",
        }
    } else if trimmed.eq_ignore_ascii_case(DNS_OPENDNS) {
        DnsConfig {
            id: DNS_OPENDNS,
            label: "OpenDNS (208.67.222.222)",
            trr_mode: 2,
            doh_uri: "https://doh.opendns.com/dns-query",
            bootstrap_addr: "208.67.222.222",
        }
    } else {
        DnsConfig {
            id: DNS_SYSTEM,
            label: "Системный DNS",
            trr_mode: 0,
            doh_uri: "",
            bootstrap_addr: "",
        }
    }
}

/// Sanitizes search engine choice with zero allocations:
/// - Yandex is removed everywhere (migrated to Google in normal mode, DuckDuckGo in Incognito).
/// - In Incognito (`is_private == true`), ONLY `duckduckgo` and `tor` are allowed.
#[inline]
pub fn effective_search_engine(requested: &str, is_private: bool) -> &'static str {
    let trimmed = requested.trim();
    if is_private {
        if trimmed.eq_ignore_ascii_case(SEARCH_TOR) {
            return SEARCH_TOR;
        }
        return SEARCH_DUCKDUCKGO;
    }
    if trimmed.eq_ignore_ascii_case(SEARCH_DUCKDUCKGO) {
        SEARCH_DUCKDUCKGO
    } else if trimmed.eq_ignore_ascii_case(SEARCH_TOR) {
        SEARCH_TOR
    } else {
        SEARCH_GOOGLE
    }
}

#[inline]
fn append_percent_encoded(out: &mut String, input: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
            }
        }
    }
}

#[inline]
fn has_scheme(s: &str) -> bool {
    if let Some(pos) = s.find("://") {
        pos > 0
            && s[..pos]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    } else {
        s.starts_with("about:") && s.len() > 6
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostKind {
    NotHost,
    LocalOrIpv4,
    Onion,
    Domain,
}

#[inline]
fn is_ipv4_octet(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > 3 {
        return false;
    }
    let mut val = 0u16;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return false;
        }
        val = val * 10 + (b - b'0') as u16;
    }
    val <= 255
}

/// Single-pass zero-allocation host classifier (no intermediate `Vec<&str>`, inline IPv4 octet parser).
#[inline]
fn classify_host(s: &str) -> HostKind {
    if s.is_empty() || s.bytes().any(|b| b.is_ascii_whitespace()) {
        return HostKind::NotHost;
    }
    let host_part = match s.find('/') {
        Some(idx) => &s[..idx],
        None => s,
    };
    let host_no_port = match host_part.find(':') {
        Some(idx) => {
            let port = &host_part[idx + 1..];
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return HostKind::NotHost;
            }
            &host_part[..idx]
        }
        None => host_part,
    };

    if host_no_port.is_empty() {
        return HostKind::NotHost;
    }
    if host_no_port.eq_ignore_ascii_case("localhost") {
        return HostKind::LocalOrIpv4;
    }

    let mut label_count = 0usize;
    let mut all_ipv4_octets = true;
    let mut all_valid_labels = true;
    let mut last_label = "";

    for label in host_no_port.split('.') {
        label_count += 1;
        last_label = label;
        let bytes = label.as_bytes();
        if bytes.is_empty() {
            return HostKind::NotHost;
        }
        if all_ipv4_octets && !is_ipv4_octet(bytes) {
            all_ipv4_octets = false;
        }
        if all_valid_labels {
            if bytes[0] == b'-'
                || bytes[bytes.len() - 1] == b'-'
                || !bytes.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'-')
            {
                all_valid_labels = false;
            }
        }
    }

    if label_count == 4 && all_ipv4_octets {
        return HostKind::LocalOrIpv4;
    }
    if label_count >= 2
        && all_valid_labels
        && last_label.eq_ignore_ascii_case("onion")
    {
        return HostKind::Onion;
    }
    if label_count >= 2
        && all_valid_labels
        && last_label.len() >= 2
        && last_label.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return HostKind::Domain;
    }

    HostKind::NotHost
}

/// Returns true if the input refers to a Tor `.onion` hidden service host (with or without scheme).
#[inline]
pub fn is_onion_input(raw_input: &str) -> bool {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_whitespace()) {
        return false;
    }
    let without_scheme = if let Some(pos) = trimmed.find("://") {
        &trimmed[pos + 3..]
    } else {
        trimmed
    };
    classify_host(without_scheme) == HostKind::Onion
}

/// Normalizes omnibox input into a navigable URL or search query URL using a single output allocation.
pub fn normalize_input_to_url(raw_input: &str, search_engine: &str, is_private: bool) -> String {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return HOME_URL.to_string();
    }
    if has_scheme(trimmed) {
        return trimmed.to_string();
    }

    match classify_host(trimmed) {
        HostKind::LocalOrIpv4 | HostKind::Onion => {
            let mut out = String::with_capacity(7 + trimmed.len());
            out.push_str("http://");
            out.push_str(trimmed);
            return out;
        }
        HostKind::Domain => {
            let mut out = String::with_capacity(8 + trimmed.len());
            out.push_str("https://");
            out.push_str(trimmed);
            return out;
        }
        HostKind::NotHost => {}
    }

    let prefix = match effective_search_engine(search_engine, is_private) {
        SEARCH_DUCKDUCKGO | SEARCH_TOR => "https://duckduckgo.com/?q=",
        _ => "https://www.google.com/search?q=",
    };
    let mut out = String::with_capacity(prefix.len() + trimmed.len() + 16);
    out.push_str(prefix);
    append_percent_encoded(&mut out, trimmed);
    out
}

/// Normalizes a URL's hostname to lowercase without `www.` (returns `""` for invalid/non-host URLs).
pub fn extract_host(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_whitespace()) {
        return String::new();
    }

    let rest = if let Some(pos) = trimmed.find("://") {
        let scheme = &trimmed[..pos];
        if !(scheme.eq_ignore_ascii_case("http")
            || scheme.eq_ignore_ascii_case("https")
            || scheme.eq_ignore_ascii_case("ws")
            || scheme.eq_ignore_ascii_case("wss")
            || scheme.eq_ignore_ascii_case("ftp"))
        {
            return String::new();
        }
        &trimmed[pos + 3..]
    } else {
        let before_slash = trimmed.split(&['/', '?', '#'][..]).next().unwrap_or(trimmed);
        if let Some(colon) = before_slash.find(':') {
            if !before_slash.starts_with('[') {
                let after = &before_slash[colon + 1..];
                if after.is_empty() || !after.bytes().all(|b| b.is_ascii_digit()) {
                    return String::new();
                }
            }
        }
        trimmed
    };

    let authority = rest.split(&['/', '?', '#'][..]).next().unwrap_or("");
    if authority.is_empty() {
        return String::new();
    }
    let hostport = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    if hostport.is_empty() {
        return String::new();
    }

    let raw_host = if hostport.starts_with('[') {
        match hostport.find(']') {
            Some(end) => {
                let after = &hostport[end + 1..];
                if !after.is_empty() {
                    let Some(port_str) = after.strip_prefix(':') else {
                        return String::new();
                    };
                    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
                        return String::new();
                    }
                }
                &hostport[..=end]
            }
            None => return String::new(),
        }
    } else if let Some((h, p)) = hostport.rsplit_once(':') {
        if !p.is_empty() && !p.bytes().all(|b| b.is_ascii_digit()) {
            return String::new();
        }
        h
    } else {
        hostport
    };

    let lower = raw_host.to_ascii_lowercase();
    if lower.is_empty() {
        return String::new();
    }
    lower.strip_prefix("www.").unwrap_or(&lower).to_string()
}

/// Extracts `scheme://host[:port]` origin from an HTTP(S)/WS(S) URL (or `""` if invalid).
pub fn extract_origin(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_whitespace()) {
        return String::new();
    }
    let Some(pos) = trimmed.find("://") else {
        return String::new();
    };
    let scheme_raw = &trimmed[..pos];
    if !(scheme_raw.eq_ignore_ascii_case("http")
        || scheme_raw.eq_ignore_ascii_case("https")
        || scheme_raw.eq_ignore_ascii_case("ws")
        || scheme_raw.eq_ignore_ascii_case("wss"))
    {
        return String::new();
    }
    let scheme = scheme_raw.to_ascii_lowercase();
    let rest = &trimmed[pos + 3..];
    let authority = rest.split(&['/', '?', '#'][..]).next().unwrap_or("");
    if authority.is_empty() {
        return String::new();
    }
    let hostport = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    if hostport.is_empty() {
        return String::new();
    }

    let (host_raw, port_opt): (&str, Option<u16>) = if hostport.starts_with('[') {
        match hostport.find(']') {
            Some(end) => {
                let h = &hostport[..=end];
                let after = &hostport[end + 1..];
                if after.is_empty() {
                    (h, None)
                } else if let Some(p_str) = after.strip_prefix(':') {
                    let Ok(p) = p_str.parse::<u16>() else {
                        return String::new();
                    };
                    if p == 0 {
                        return String::new();
                    }
                    (h, Some(p))
                } else {
                    return String::new();
                }
            }
            None => return String::new(),
        }
    } else if let Some((h, p_str)) = hostport.rsplit_once(':') {
        if h.is_empty() {
            return String::new();
        }
        if p_str.is_empty() {
            (h, None)
        } else {
            let Ok(p) = p_str.parse::<u16>() else {
                return String::new();
            };
            if p == 0 {
                return String::new();
            }
            (h, Some(p))
        }
    } else {
        (hostport, None)
    };

    let host = host_raw.to_ascii_lowercase();
    if host.is_empty() {
        return String::new();
    }

    let include_port = match (scheme.as_str(), port_opt) {
        ("http" | "ws", Some(80)) => None,
        ("https" | "wss", Some(443)) => None,
        (_, p) => p,
    };

    match include_port {
        Some(p) => format!("{scheme}://{host}:{p}"),
        None => format!("{scheme}://{host}"),
    }
}

#[inline]
fn parse_ipv4_octets(host: &str) -> Option<[u8; 4]> {
    let mut octets = [0u8; 4];
    let mut count = 0usize;
    for part in host.split('.') {
        if count >= 4 || part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let val: u16 = part.parse().ok()?;
        if val > 255 {
            return None;
        }
        octets[count] = val as u8;
        count += 1;
    }
    if count == 4 {
        Some(octets)
    } else {
        None
    }
}

#[inline]
fn is_local_or_private_host(raw_host: &str) -> bool {
    let trimmed = raw_host.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return true;
    }
    let no_brackets = trimmed.trim_start_matches('[').trim_end_matches(']');
    if no_brackets == "::1" || no_brackets == "0:0:0:0:0:0:0:1" {
        return true;
    }
    let host = trimmed.strip_prefix("www.").unwrap_or(&trimmed);
    if host == "localhost"
        || host.ends_with(".localhost")
        || host == "local"
        || host.ends_with(".local")
        || host.ends_with(".onion")
        || host == "0.0.0.0"
    {
        return true;
    }
    if let Some([a, b, _, _]) = parse_ipv4_octets(host) {
        if a == 127 || a == 10 || a == 0 {
            return true;
        }
        if a == 192 && b == 168 {
            return true;
        }
        if a == 172 && (16..=31).contains(&b) {
            return true;
        }
        if a == 169 && b == 254 {
            return true;
        }
    }
    false
}

/// Upgrades `http://` URLs to `https://` for HTTPS-Only mode, skipping `localhost`,
/// `127.0.0.1`, `[::1]`, RFC-1918 private IPv4s (`10.*`, `192.168.*`, `172.16-31.*`),
/// `.local`, `.onion`, and any host listed in `exceptions`.
pub fn upgrade_http_to_https(url: &str, exceptions: &[String]) -> String {
    let trimmed = url.trim();
    if trimmed.len() <= 7 || !trimmed[..7].eq_ignore_ascii_case("http://") {
        return url.to_string();
    }
    let host = extract_host(trimmed);
    if host.is_empty() || is_local_or_private_host(&host) {
        return url.to_string();
    }
    for ex in exceptions {
        let norm = extract_host(ex);
        if !norm.is_empty() && (host == norm || host.ends_with(&format!(".{norm}"))) {
            return url.to_string();
        }
    }
    let mut out = String::with_capacity(trimmed.len() + 1);
    out.push_str("https://");
    out.push_str(&trimmed[7..]);
    out
}

/// Returns `true` if `url` or page `title` represents a PDF document.
pub fn is_pdf_url(url: &str, title: &str) -> bool {
    let u = url.trim();
    if u.is_empty()
        || u == HOME_URL
        || u == "about:blank"
        || u == "about:home"
        || u == "about:newtab"
    {
        return false;
    }
    let lower_url = u.to_ascii_lowercase();
    let lower_title = title.trim().to_ascii_lowercase();
    let path_part = lower_url
        .split('#')
        .next()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("");
    if path_part.ends_with(".pdf") || lower_url.ends_with(".pdf") {
        return true;
    }
    if lower_url.contains("pdf.js") || lower_url.contains("application/pdf") {
        return true;
    }
    if lower_url.starts_with("content://")
        && (lower_url.contains(".pdf") || lower_url.contains("pdf"))
    {
        return true;
    }
    if lower_url.contains(".pdf?")
        || lower_url.contains(".pdf#")
        || lower_url.contains(".pdf&")
        || lower_url.contains("%2epdf")
    {
        return true;
    }
    lower_title.ends_with(".pdf")
}

/// Ultra-fast direct UTF-8 byte-loop heuristic deciding if a page sample needs translation into
/// `target_lang` (`"ru"`, `"en"`, etc.) with zero allocations and zero Unicode trie lookups.
pub fn needs_translation(sample_text: &str, target_lang: &str) -> bool {
    let bytes = sample_text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut chars_seen = 0usize;

    let mut cyrillic = 0usize;
    let mut latin = 0usize;
    let mut cjk = 0usize;
    let mut total_letters = 0usize;

    while i < len && chars_seen < 1500 {
        let b0 = bytes[i];
        chars_seen += 1;

        if b0 < 0x80 {
            if (b0 | 0x20).wrapping_sub(b'a') < 26 {
                latin += 1;
                total_letters += 1;
            }
            i += 1;
        } else if (b0 & 0xFC) == 0xD0 && i + 1 < len {
            // Fast path for Cyrillic block U+0400..=U+04FF (`0xD0..=0xD3`)
            cyrillic += 1;
            total_letters += 1;
            i += 2;
        } else if (0xC2..=0xDF).contains(&b0) && i + 1 < len {
            let b1 = bytes[i + 1];
            let cp = (((b0 & 0x1F) as u32) << 6) | ((b1 & 0x3F) as u32);
            if (0x00C0..=0x024F).contains(&cp) && cp != 0x00D7 && cp != 0x00F7 {
                latin += 1;
                total_letters += 1;
            } else if (0x0370..=0x03FF).contains(&cp) || (0x0590..=0x06FF).contains(&cp) {
                total_letters += 1;
            }
            i += 2;
        } else if (0xE0..=0xEF).contains(&b0) && i + 2 < len {
            let b1 = bytes[i + 1];
            let b2 = bytes[i + 2];
            let cp = (((b0 & 0x0F) as u32) << 12)
                | (((b1 & 0x3F) as u32) << 6)
                | ((b2 & 0x3F) as u32);
            if (0x3040..=0x9FFF).contains(&cp) || (0xAC00..=0xD7AF).contains(&cp) {
                cjk += 1;
                total_letters += 1;
            }
            i += 3;
        } else if (0xF0..=0xF7).contains(&b0) && i + 3 < len {
            i += 4;
        } else {
            i += 1;
        }
    }

    if total_letters < 24 {
        return false;
    }

    let target = target_lang.trim();
    if target.eq_ignore_ascii_case("ru")
        || target.eq_ignore_ascii_case("uk")
        || target.eq_ignore_ascii_case("be")
    {
        // Skip if page is already predominantly Cyrillic (>= 42%)
        let cyr_ratio = (cyrillic * 100) / total_letters;
        cyr_ratio < 42 && (latin + cjk) * 100 / total_letters >= 40
    } else if target.eq_ignore_ascii_case("en") {
        // Skip if page is predominantly Latin already
        let lat_ratio = (latin * 100) / total_letters;
        lat_ratio < 55
    } else {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dns_presets_match_cloudflare_google_opendns() {
        let cf = resolve_dns_config("CloudFlare");
        assert_eq!(cf.trr_mode, 2);
        assert!(cf.doh_uri.contains("cloudflare"));
        assert_eq!(cf.bootstrap_addr, "1.1.1.1");

        let gg = resolve_dns_config("GOOGLE");
        assert_eq!(gg.doh_uri, "https://dns.google/dns-query");
        assert_eq!(gg.bootstrap_addr, "8.8.8.8");

        let od = resolve_dns_config(" opendns ");
        assert_eq!(od.doh_uri, "https://doh.opendns.com/dns-query");
        assert_eq!(od.bootstrap_addr, "208.67.222.222");

        let sys = resolve_dns_config("system");
        assert_eq!(sys.trr_mode, 0);
    }

    #[test]
    fn incognito_allows_only_duckduckgo_or_tor_and_yandex_is_removed() {
        assert_eq!(effective_search_engine("yandex", false), SEARCH_GOOGLE);
        assert_eq!(effective_search_engine("TOR", false), SEARCH_TOR);
        assert_eq!(effective_search_engine("google", true), SEARCH_DUCKDUCKGO);
        assert_eq!(effective_search_engine("yandex", true), SEARCH_DUCKDUCKGO);
        assert_eq!(effective_search_engine("DuckDuckGo", true), SEARCH_DUCKDUCKGO);
        assert_eq!(effective_search_engine("tor", true), SEARCH_TOR);

        assert_eq!(
            normalize_input_to_url("rust browser", "tor", true),
            "https://duckduckgo.com/?q=rust+browser"
        );
        assert_eq!(
            normalize_input_to_url("duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion", "tor", true),
            "http://duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion"
        );
        assert!(is_onion_input("duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion"));
        assert!(is_onion_input("http://example1234.onion/path"));
        assert!(!is_onion_input("onion soup recipe"));
        assert_eq!(
            normalize_input_to_url("rust browser", "google", true),
            "https://duckduckgo.com/?q=rust+browser"
        );
        assert_eq!(
            normalize_input_to_url("example.com", "tor", true),
            "https://example.com"
        );
        assert_eq!(
            normalize_input_to_url("192.168.1.10:8765/api", "google", false),
            "http://192.168.1.10:8765/api"
        );
        assert_eq!(
            normalize_input_to_url("localhost:8765", "google", false),
            "http://localhost:8765"
        );
    }

    #[test]
    fn language_detection_skips_russian_and_flags_english() {
        assert!(needs_translation(
            "Welcome to Mozilla GeckoView documentation for Android developers and browser engineers.",
            "RU"
        ));
        assert!(!needs_translation(
            "Добро пожаловать в настройки браузера LittleChrome для Android и Windows.",
            "ru"
        ));
        assert!(needs_translation(
            "Добро пожаловать в настройки браузера LittleChrome для Android и Windows.",
            "EN"
        ));
        assert!(!needs_translation(
            "Welcome to Mozilla GeckoView documentation for Android developers and browser engineers.",
            "en"
        ));
    }

    #[test]
    fn extract_host_and_origin_work_for_standard_and_edge_urls() {
        assert_eq!(extract_host("https://WWW.GitHub.com:443/octocat"), "github.com");
        assert_eq!(extract_host("http://user:pass@sub.example.co.uk:8080/a?b=1"), "sub.example.co.uk");
        assert_eq!(extract_host("http://[::1]:8765/api"), "[::1]");
        assert_eq!(extract_host("example.com/login"), "example.com");
        assert_eq!(extract_host("about:blank"), "");
        assert_eq!(extract_host("javascript:alert(1)"), "");

        assert_eq!(extract_origin("https://www.GitHub.com/login"), "https://www.github.com");
        assert_eq!(extract_origin("https://example.com:443/a"), "https://example.com");
        assert_eq!(extract_origin("http://example.com:80/a"), "http://example.com");
        assert_eq!(extract_origin("http://127.0.0.1:8765/api"), "http://127.0.0.1:8765");
        assert_eq!(extract_origin("http://[::1]:8765/api"), "http://[::1]:8765");
        assert_eq!(extract_origin("about:home"), "");
        assert_eq!(extract_origin("not-a-url"), "");
    }

    #[test]
    fn upgrade_http_to_https_skips_local_private_onion_and_exceptions() {
        let exceptions = vec!["legacy.example.org".to_string()];
        assert_eq!(
            upgrade_http_to_https("http://example.com/path?q=1", &exceptions),
            "https://example.com/path?q=1"
        );
        assert_eq!(
            upgrade_http_to_https("HTTP://www.site.org:8080/test", &exceptions),
            "https://www.site.org:8080/test"
        );
        assert_eq!(
            upgrade_http_to_https("https://already.secure/x", &exceptions),
            "https://already.secure/x"
        );

        for skip in [
            "http://localhost:8765/health",
            "http://sub.localhost/test",
            "http://127.0.0.1:8765/tor",
            "http://[::1]:8765/",
            "http://10.0.0.5/router",
            "http://192.168.1.1/login",
            "http://172.16.0.1/",
            "http://172.31.255.1/",
            "http://printer.local/admin",
            "http://duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion/",
            "http://legacy.example.org/app",
            "http://sub.legacy.example.org/app",
        ] {
            assert_eq!(upgrade_http_to_https(skip, &exceptions), skip, "must skip {skip}");
        }

        // 172.32.x.x is public, not RFC-1918
        assert_eq!(
            upgrade_http_to_https("http://172.32.0.1/", &exceptions),
            "https://172.32.0.1/"
        );
    }

    #[test]
    fn is_pdf_url_detects_pdf_paths_queries_and_titles() {
        assert!(is_pdf_url("https://example.com/docs/paper.PDF", ""));
        assert!(is_pdf_url("https://example.com/view?file=doc.pdf&dl=0", ""));
        assert!(is_pdf_url("https://example.com/download/123", "Annual Report.pdf"));
        assert!(is_pdf_url("content://com.android.providers/document/12.pdf", ""));
        assert!(!is_pdf_url("https://www.google.com/search?q=pdf+reader", "pdf reader - Google"));
        assert!(!is_pdf_url("littlechrome://home", "document.pdf"));
        assert!(!is_pdf_url("about:blank", ""));
    }
}
