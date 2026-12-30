//! Pure-Rust SemVer comparison and GitHub Releases JSON asset parsing shared between
//! Windows `vault-server/src/updater.rs` and Android `AppUpdater.kt` (via `android-core` JNI).

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

pub const WINDOWS_SETUP_ASSET_NAME: &str = "LittleChrome-Setup-x64.exe";
pub const ANDROID_APK_ASSET_NAME: &str = "LittleChrome-android-arm64.apk";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReleaseInfo {
    pub latest_version: String,
    pub release_url: String,
    pub download_url: String,
    pub asset_size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidReleaseInfo {
    pub latest_version: String,
    pub download_url: String,
    pub release_notes: String,
}

#[derive(Debug, Deserialize)]
struct GitHubReleasePayload {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GitHubAssetPayload>,
}

#[derive(Debug, Deserialize)]
struct GitHubAssetPayload {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Compares two SemVer strings (`v1.2.0` vs `1.1.9`, supporting `-prerelease` and `+build`).
pub fn compare_semver_ordering(a: &str, b: &str) -> Ordering {
    let split_ver = |raw: &str| -> (Vec<u64>, Option<String>) {
        let trimmed = raw.trim();
        let s = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let no_build = s.split('+').next().unwrap_or(s);
        let (core, pre) = match no_build.split_once('-') {
            Some((c, p)) if !p.trim().is_empty() => (c, Some(p.trim().to_ascii_lowercase())),
            _ => (no_build, None),
        };
        let nums: Vec<u64> = core
            .split('.')
            .map(|part| {
                let digits_end = part
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(part.len());
                part[..digits_end].parse::<u64>().unwrap_or(0)
            })
            .collect();
        (nums, pre)
    };

    let (nums_a, pre_a) = split_ver(a);
    let (nums_b, pre_b) = split_ver(b);
    let max_len = nums_a.len().max(nums_b.len());
    for i in 0..max_len {
        let va = *nums_a.get(i).unwrap_or(&0);
        let vb = *nums_b.get(i).unwrap_or(&0);
        let ord = va.cmp(&vb);
        if ord != Ordering::Equal {
            return ord;
        }
    }

    match (pre_a, pre_b) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(pa), Some(pb)) => pa.cmp(&pb),
    }
}

/// Returns `> 0` (`1`) if `latest > current`, `0` if equal, `< 0` (`-1`) if `latest < current`.
pub fn compare_semver(latest: &str, current: &str) -> i32 {
    match compare_semver_ordering(latest, current) {
        Ordering::Greater => 1,
        Ordering::Equal => 0,
        Ordering::Less => -1,
    }
}

fn strip_v_prefix(tag: &str) -> String {
    let t = tag.trim();
    t.strip_prefix('v')
        .or_else(|| t.strip_prefix('V'))
        .unwrap_or(t)
        .to_string()
}

/// Parses GitHub Releases API JSON for the Windows installer asset (`LittleChrome-Setup-x64.exe`).
pub fn parse_github_release_json(raw: &str) -> Result<ReleaseInfo, String> {
    let payload: GitHubReleasePayload =
        serde_json::from_str(raw).map_err(|e| format!("Некорректный JSON ответа GitHub: {e}"))?;
    let latest_version = strip_v_prefix(&payload.tag_name);
    if latest_version.is_empty() {
        return Err("В ответе GitHub Releases отсутствует tag_name".to_string());
    }
    let asset = payload
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(WINDOWS_SETUP_ASSET_NAME));
    let (download_url, asset_size) = match asset {
        Some(a) => (a.browser_download_url.trim().to_string(), a.size),
        None => (String::new(), 0),
    };
    Ok(ReleaseInfo {
        latest_version,
        release_url: payload.html_url.trim().to_string(),
        download_url,
        asset_size,
    })
}

/// Parses GitHub Releases API JSON and selects the Android APK asset
/// (`LittleChrome-android-arm64.apk`, with fallback to `*arm64*.apk`, then any `*.apk`).
pub fn find_android_apk(release_json: &str) -> Result<AndroidReleaseInfo, String> {
    let payload: GitHubReleasePayload = serde_json::from_str(release_json)
        .map_err(|e| format!("Invalid GitHub release JSON: {e}"))?;
    let latest_version = strip_v_prefix(&payload.tag_name);
    if latest_version.is_empty() {
        return Err("Missing tag_name in GitHub release JSON".to_string());
    }

    let mut exact_match: Option<String> = None;
    let mut arm64_fallback: Option<String> = None;
    let mut any_apk_fallback: Option<String> = None;

    for asset in &payload.assets {
        let name = asset.name.trim();
        let url = asset.browser_download_url.trim();
        if url.is_empty() || !name.to_ascii_lowercase().ends_with(".apk") {
            continue;
        }
        if name.eq_ignore_ascii_case(ANDROID_APK_ASSET_NAME) {
            exact_match = Some(url.to_string());
            break;
        }
        if arm64_fallback.is_none() && name.to_ascii_lowercase().contains("arm64") {
            arm64_fallback = Some(url.to_string());
        }
        if any_apk_fallback.is_none() {
            any_apk_fallback = Some(url.to_string());
        }
    }

    let download_url = exact_match
        .or(arm64_fallback)
        .or(any_apk_fallback)
        .ok_or_else(|| "No Android APK asset found in release".to_string())?;

    Ok(AndroidReleaseInfo {
        latest_version,
        download_url,
        release_notes: payload.body.trim().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_semver_covers_prefixes_prereleases_and_segments() {
        assert_eq!(compare_semver("v1.2.0", "1.1.9"), 1);
        assert_eq!(compare_semver("V1.1.10", "1.1.7-debug"), 1);
        assert_eq!(compare_semver("1.1.7", "v1.1.7"), 0);
        assert_eq!(compare_semver("1.1.7-beta.1", "1.1.7"), -1);
        assert_eq!(compare_semver("1.1.9", "1.2.0"), -1);
        assert_eq!(compare_semver("2.0.0", "1.99.99"), 1);
    }

    #[test]
    fn parse_github_release_selects_windows_and_android_assets() {
        let sample = r#"{
            "tag_name": "v1.2.0",
            "html_url": "https://github.com/rewoty/LittleChrome/releases/tag/v1.2.0",
            "body": "Release notes here",
            "assets": [
                {
                    "name": "LittleChrome-Setup-x64.exe",
                    "browser_download_url": "https://example.com/LittleChrome-Setup-x64.exe",
                    "size": 95000000
                },
                {
                    "name": "LittleChrome-android-universal.apk",
                    "browser_download_url": "https://example.com/LittleChrome-android-universal.apk",
                    "size": 22000000
                },
                {
                    "name": "LittleChrome-android-arm64.apk",
                    "browser_download_url": "https://example.com/LittleChrome-android-arm64.apk",
                    "size": 20000000
                }
            ]
        }"#;

        let win = parse_github_release_json(sample).unwrap();
        assert_eq!(win.latest_version, "1.2.0");
        assert_eq!(win.download_url, "https://example.com/LittleChrome-Setup-x64.exe");
        assert_eq!(win.asset_size, 95_000_000);

        let apk = find_android_apk(sample).unwrap();
        assert_eq!(apk.latest_version, "1.2.0");
        assert_eq!(
            apk.download_url,
            "https://example.com/LittleChrome-android-arm64.apk"
        );
        assert_eq!(apk.release_notes, "Release notes here");

        let no_apk = r#"{"tag_name":"v1.2.0","assets":[{"name":"LittleChrome-Setup-x64.exe","browser_download_url":"https://example.com/setup.exe","size":123}]}"#;
        assert!(find_android_apk(no_apk).is_err());
    }
}
