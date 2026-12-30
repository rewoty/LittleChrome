//! Pure-Rust `TabStateStore` schema v1 JSON serialization, validation, and sanitization.
//! Shared between Android `TabStateStore.kt` (via `android-core` JNI) and Rust tests.

use crate::url_core::{extract_host, HOME_URL};
use serde::{Deserialize, Serialize};

pub const TAB_STATE_SCHEMA_VERSION: u32 = 1;
pub const MAX_SESSION_STATE_LENGTH: usize = 65_536;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PersistedTabEntry {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub is_tor_tab: bool,
    #[serde(default)]
    pub is_desktop_mode: bool,
    #[serde(default)]
    pub is_always_active: bool,
    #[serde(default)]
    pub is_pdf_hint: bool,
    #[serde(default)]
    pub was_hibernated: bool,
    #[serde(default, skip_serializing)]
    pub is_private: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_state: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PersistedTabSnapshot {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub active_tab_id: String,
    #[serde(default)]
    pub tabs: Vec<PersistedTabEntry>,
}

fn default_title_for(url: &str) -> String {
    if url == HOME_URL || url == "about:blank" || url == "about:home" || url == "about:newtab" {
        return "Новая вкладка".to_string();
    }
    let host = extract_host(url);
    if host.is_empty() {
        url.to_string()
    } else {
        host
    }
}

fn normalize_snapshot(raw: PersistedTabSnapshot, strict_non_empty_valid: bool) -> Result<PersistedTabSnapshot, String> {
    if raw.version != TAB_STATE_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported TabStateStore schema version: {}",
            raw.version
        ));
    }

    let input_count = raw.tabs.len();
    let mut stripped_private = false;
    let mut entries = Vec::with_capacity(input_count);

    for entry in raw.tabs {
        if entry.is_private {
            stripped_private = true;
            continue;
        }
        let id = entry.id.trim().to_string();
        let url = entry.url.trim().to_string();
        if id.is_empty() || url.is_empty() {
            continue;
        }
        let title = if entry.title.trim().is_empty() {
            default_title_for(&url)
        } else {
            entry.title.trim().to_string()
        };
        let session_state = entry.session_state.and_then(|s| {
            if s.trim().is_empty() || s.len() > MAX_SESSION_STATE_LENGTH {
                None
            } else {
                Some(s)
            }
        });
        entries.push(PersistedTabEntry {
            id,
            title,
            url,
            is_tor_tab: entry.is_tor_tab,
            is_desktop_mode: entry.is_desktop_mode,
            is_always_active: entry.is_always_active,
            is_pdf_hint: entry.is_pdf_hint,
            was_hibernated: entry.was_hibernated,
            is_private: false,
            session_state,
        });
    }

    if strict_non_empty_valid && input_count > 0 && entries.is_empty() && !stripped_private {
        return Err("Snapshot contained tabs array with zero valid entries".to_string());
    }

    let req_active = raw.active_tab_id.trim();
    let resolved_active = entries
        .iter()
        .find(|t| t.id == req_active)
        .or_else(|| entries.last())
        .map(|t| t.id.clone())
        .unwrap_or_default();

    Ok(PersistedTabSnapshot {
        version: TAB_STATE_SCHEMA_VERSION,
        active_tab_id: resolved_active,
        tabs: entries,
    })
}

/// Validates and serializes a schema v1 `PersistedTabSnapshot` JSON string:
/// - Strips `isPrivate: true` tabs;
/// - Drops blank or oversized (`> 65_536`) `sessionState` blobs;
/// - Resolves `activeTabId` with fallback to the last valid non-private tab.
pub fn serialize_snapshot(snapshot_json: &str) -> Result<String, String> {
    let mut parsed: PersistedTabSnapshot = serde_json::from_str(snapshot_json)
        .map_err(|e| format!("Invalid snapshot JSON for serialization: {e}"))?;
    if parsed.version == 0 {
        parsed.version = TAB_STATE_SCHEMA_VERSION;
    }
    let normalized = normalize_snapshot(parsed, false)?;
    serde_json::to_string(&normalized)
        .map_err(|e| format!("Failed to serialize TabStateStore snapshot: {e}"))
}

/// Parses and validates a persisted `tabs_state.json` string, returning canonical normalized JSON.
/// Rejects corrupt JSON, wrong schema versions, or non-empty `tabs` arrays with no valid tabs.
pub fn parse_snapshot(raw_json: &str) -> Result<String, String> {
    let parsed: PersistedTabSnapshot =
        serde_json::from_str(raw_json).map_err(|e| format!("Corrupt tabs_state.json: {e}"))?;
    let normalized = normalize_snapshot(parsed, true)?;
    serde_json::to_string(&normalized)
        .map_err(|e| format!("Failed to serialize normalized snapshot: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialize_strips_private_tabs_oversized_state_and_resolves_active_fallback() {
        let oversized = "A".repeat(MAX_SESSION_STATE_LENGTH + 1);
        let valid_state = "QUJDREVGRw==";
        let input = serde_json::json!({
            "version": 1,
            "activeTabId": "priv-1",
            "tabs": [
                {
                    "id": "tab-1",
                    "title": "",
                    "url": "https://www.github.com/octocat",
                    "wasHibernated": true,
                    "sessionState": valid_state
                },
                {
                    "id": "priv-1",
                    "title": "Secret",
                    "url": "https://duckduckgo.com/?q=secret",
                    "isPrivate": true,
                    "sessionState": valid_state
                },
                {
                    "id": "tab-2",
                    "title": "Big Tab",
                    "url": "https://example.org",
                    "sessionState": oversized
                }
            ]
        })
        .to_string();

        let out_str = serialize_snapshot(&input).unwrap();
        let out: PersistedTabSnapshot = serde_json::from_str(&out_str).unwrap();
        assert_eq!(out.version, 1);
        assert_eq!(out.tabs.len(), 2);
        assert_eq!(out.active_tab_id, "tab-2");
        assert_eq!(out.tabs[0].title, "github.com");
        assert_eq!(out.tabs[0].session_state.as_deref(), Some(valid_state));
        assert!(out.tabs[1].session_state.is_none());
        assert!(!out_str.contains("priv-1"));
        assert!(!out_str.contains("isPrivate"));
    }

    #[test]
    fn parse_rejects_corrupt_json_wrong_version_and_invalid_entries() {
        assert!(parse_snapshot("{not valid json").is_err());
        assert!(parse_snapshot(r#"{"version":2,"activeTabId":"","tabs":[]}"#).is_err());
        assert!(parse_snapshot(
            r#"{"version":1,"activeTabId":"x","tabs":[{"id":"","url":""}]}"#
        )
        .is_err());

        let ok_empty = parse_snapshot(r#"{"version":1,"activeTabId":"missing","tabs":[]}"#).unwrap();
        let parsed: PersistedTabSnapshot = serde_json::from_str(&ok_empty).unwrap();
        assert_eq!(parsed.active_tab_id, "");
        assert!(parsed.tabs.is_empty());
    }
}
