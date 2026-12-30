//! Pure-Rust URL host extraction, 2-part TLD base-domain resolution, and credential
//! domain matching/ranking (100% parity with `extension/lib/domain.js` and `VaultManager.kt`).
//!
//! Security invariant: accepts ONLY stripped item metadata (`id`, `url`, `updatedAt`, `deleted`)
//! and returns ONLY ordered matched item IDs — never touches or echoes plaintext credentials.

use crate::url_core::extract_host;
use serde::Deserialize;

const TWO_PART_TLDS: &[&str] = &[
    "co.uk", "org.uk", "ac.uk", "gov.uk",
    "com.ua", "org.ua", "net.ua", "kiev.ua",
    "com.ru", "org.ru", "net.ru", "spb.ru", "msk.ru",
    "com.au", "net.au", "org.au",
    "co.jp", "ne.jp", "or.jp",
    "com.br", "com.tr", "co.il", "co.nz", "co.kr", "com.cn",
];

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainMatchItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, alias = "updated_at")]
    pub updated_at: i64,
    #[serde(default)]
    pub deleted: bool,
}

#[inline]
fn is_ipv4_literal(host: &str) -> bool {
    let mut count = 0usize;
    for part in host.split('.') {
        if count >= 4 || part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        if part.parse::<u8>().is_err() {
            return false;
        }
        count += 1;
    }
    count == 4
}

/// Resolves the registrable base domain for `host` (already lowercased and `www.`-stripped),
/// accounting for IPv4, IPv6, `localhost`, and 2-part ccTLD suffixes (`co.uk`, `com.br`, etc.).
pub fn base_domain(host: &str) -> String {
    let trimmed = host.trim().to_ascii_lowercase();
    let clean = trimmed.strip_prefix("www.").unwrap_or(&trimmed);
    if clean.is_empty() {
        return String::new();
    }
    if is_ipv4_literal(clean) || clean == "localhost" || clean.contains(':') {
        return clean.to_string();
    }
    let parts: Vec<&str> = clean.split('.').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 2 {
        return clean.to_string();
    }
    let last_two = format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1]);
    if TWO_PART_TLDS.contains(&last_two.as_str()) && parts.len() >= 3 {
        format!("{}.{}", parts[parts.len() - 3], last_two)
    } else {
        last_two
    }
}

/// Matches stripped credential metadata items against `page_url` and returns matched `id`s
/// ordered by match rank (exact host = 2 > base domain = 1) then descending `updated_at`.
pub fn match_items(items: &[DomainMatchItem], page_url: &str) -> Vec<String> {
    let page_host = extract_host(page_url);
    if page_host.is_empty() {
        return Vec::new();
    }
    let page_base = base_domain(&page_host);

    let mut scored: Vec<(u8, i64, &str)> = Vec::new();
    for item in items {
        if item.deleted || item.id.trim().is_empty() {
            continue;
        }
        let item_host = extract_host(&item.url);
        if item_host.is_empty() {
            continue;
        }
        if item_host == page_host {
            scored.push((2, item.updated_at, item.id.as_str()));
        } else {
            let item_base = base_domain(&item_host);
            if !item_base.is_empty() && item_base == page_base {
                scored.push((1, item.updated_at, item.id.as_str()));
            }
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    scored.into_iter().map(|(_, _, id)| id.to_string()).collect()
}

/// JSON wrapper for JNI and HTTP handlers: parses a JSON array of stripped metadata items
/// and returns a JSON array of ordered matched item IDs.
pub fn match_items_json(items_json: &str, page_url: &str) -> Result<String, String> {
    let items: Vec<DomainMatchItem> =
        serde_json::from_str(items_json).map_err(|e| format!("Invalid items JSON: {e}"))?;
    let ids = match_items(&items, page_url);
    serde_json::to_string(&ids).map_err(|e| format!("Failed to serialize matched IDs: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, url: &str, updated_at: i64, deleted: bool) -> DomainMatchItem {
        DomainMatchItem {
            id: id.to_string(),
            url: url.to_string(),
            updated_at,
            deleted,
        }
    }

    #[test]
    fn base_domain_handles_two_part_tlds_and_ips() {
        assert_eq!(base_domain("accounts.google.com"), "google.com");
        assert_eq!(base_domain("shop.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(base_domain("login.banco.com.br"), "banco.com.br");
        assert_eq!(base_domain("portal.news.com.au"), "news.com.au");
        assert_eq!(base_domain("co.uk"), "co.uk");
        assert_eq!(base_domain("192.168.1.50"), "192.168.1.50");
        assert_eq!(base_domain("localhost"), "localhost");
        assert_eq!(base_domain("[::1]"), "[::1]");
    }

    #[test]
    fn match_items_scores_exact_above_subdomain_filters_deleted_and_orders_by_updated_at() {
        let items = vec![
            item("sub_old", "https://mail.example.co.uk/login", 100, false),
            item("sub_new", "https://auth.example.co.uk/sso", 500, false),
            item("exact_old", "https://www.login.example.co.uk/signin", 200, false),
            item("exact_new", "https://login.example.co.uk/", 300, false),
            item("deleted_exact", "https://login.example.co.uk/", 9999, true),
            item("other_site", "https://other.co.uk/", 900, false),
        ];

        let matched = match_items(&items, "https://login.example.co.uk/dashboard");
        assert_eq!(
            matched,
            vec!["exact_new", "exact_old", "sub_new", "sub_old"]
        );

        let ip_items = vec![
            item("lan", "http://192.168.1.1:8080/admin", 10, false),
            item("other_ip", "http://192.168.1.2/admin", 20, false),
        ];
        assert_eq!(
            match_items(&ip_items, "http://192.168.1.1/login"),
            vec!["lan"]
        );
    }

    #[test]
    fn match_items_json_accepts_both_camel_and_snake_case_metadata() {
        let raw = r#"[
            {"id":"1","url":"https://app.github.com","updated_at":100,"deleted":false},
            {"id":"2","url":"https://github.com/login","updatedAt":50,"deleted":false}
        ]"#;
        let out = match_items_json(raw, "https://github.com/settings").unwrap();
        assert_eq!(out, r#"["2","1"]"#);
    }
}
