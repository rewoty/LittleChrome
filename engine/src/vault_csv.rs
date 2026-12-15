//! RFC-4180 CSV parser & exporter 100% compatible with Google Chrome (`name,url,username,password,note`),
//! Mozilla Firefox (`url,username,password,...`), Bitwarden (`login_uri,login_username,login_password`),
//! Desktop Web Vault (`vault-server/web/csv.js`), and Android (`VaultCsv.kt`).

use crate::bootstrap_core::normalize_site_host;
use crate::vault_crypto::random_uuid_v4;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CsvVaultItem {
    pub id: String,
    pub name: String,
    pub url: String,
    pub username: String,
    pub password: String,
    #[serde(default, alias = "notes")]
    pub note: String,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(default)]
    pub deleted: bool,
}

/// Parses RFC-4180 CSV text into rows of cells:
/// - Strips optional UTF-8 BOM (`\u{FEFF}`)
/// - Handles quoted fields, escaped `""`, embedded commas/newlines, and `\r\n` / `\n` line endings
/// - Skips completely blank rows
pub fn parse_csv_rows(text: &str) -> Vec<Vec<String>> {
    let clean = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;

    let mut chars = clean.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                _ => field.push(ch),
            }
        }
    }

    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }

    rows.into_iter()
        .filter(|r| r.iter().any(|cell| !cell.trim().is_empty()))
        .collect()
}

/// Imports password records from Chrome, Firefox, Bitwarden, or LittleChrome CSV exports.
pub fn parse_chrome_passwords_csv(text: &str, now_ms: u64) -> Result<Vec<CsvVaultItem>, String> {
    let rows = parse_csv_rows(text);
    if rows.len() < 2 {
        return Ok(Vec::new());
    }

    let headers: Vec<String> = rows[0].iter().map(|h| h.trim().to_lowercase()).collect();
    let find_col = |candidates: &[&str]| -> Option<usize> {
        headers
            .iter()
            .position(|h| candidates.iter().any(|c| *c == h.as_str()))
    };

    let idx_name = find_col(&["name", "title", "site"]);
    let idx_url = find_col(&["url", "uri", "login_uri", "website", "origin"]);
    let idx_user = find_col(&["username", "login", "email", "login_username", "user"]);
    let idx_pass = find_col(&["password", "login_password", "pass"]);
    let idx_note = find_col(&["note", "notes", "comment"]);

    if idx_url.is_none() && idx_pass.is_none() {
        return Err(
            "Не найдены колонки url / password. Выберите CSV-файл паролей (Chrome, Firefox, Bitwarden или LittleChrome)."
                .to_string(),
        );
    }

    let mut imported = Vec::with_capacity(rows.len().saturating_sub(1));
    for r in &rows[1..] {
        let url = idx_url
            .and_then(|i| r.get(i))
            .map(|s| s.trim())
            .unwrap_or("");
        let username = idx_user
            .and_then(|i| r.get(i))
            .map(|s| s.trim())
            .unwrap_or("");
        let password = idx_pass.and_then(|i| r.get(i)).map(String::as_str).unwrap_or("");
        let note = idx_note
            .and_then(|i| r.get(i))
            .map(|s| s.trim())
            .unwrap_or("");
        let raw_name = idx_name
            .and_then(|i| r.get(i))
            .map(|s| s.trim())
            .unwrap_or("");

        if url.is_empty() && username.is_empty() && password.is_empty() {
            continue;
        }

        let name = if !raw_name.is_empty() {
            raw_name.to_string()
        } else {
            let host = normalize_site_host(url);
            if !host.is_empty() {
                host
            } else if !url.is_empty() {
                url.to_string()
            } else {
                "Сайт".to_string()
            }
        };

        imported.push(CsvVaultItem {
            id: random_uuid_v4(),
            name,
            url: url.to_string(),
            username: username.to_string(),
            password: password.to_string(),
            note: note.to_string(),
            created_at: now_ms,
            updated_at: now_ms,
            deleted: false,
        });
    }

    Ok(imported)
}

fn escape_csv_cell(value: &str) -> String {
    if value.bytes().any(|b| matches!(b, b'"' | b',' | b'\r' | b'\n')) {
        let mut out = String::with_capacity(value.len() + 2);
        out.push('"');
        for ch in value.chars() {
            if ch == '"' {
                out.push_str("\"\"");
            } else {
                out.push(ch);
            }
        }
        out.push('"');
        out
    } else {
        value.to_string()
    }
}

/// Exports non-deleted vault items to Chrome-compatible RFC-4180 CSV (`name,url,username,password,note`, `\r\n`).
pub fn export_chrome_passwords_csv(items: &[CsvVaultItem]) -> String {
    let mut out = String::from("name,url,username,password,note");
    for item in items {
        if item.deleted {
            continue;
        }
        out.push_str("\r\n");
        out.push_str(&escape_csv_cell(&item.name));
        out.push(',');
        out.push_str(&escape_csv_cell(&item.url));
        out.push(',');
        out.push_str(&escape_csv_cell(&item.username));
        out.push(',');
        out.push_str(&escape_csv_cell(&item.password));
        out.push(',');
        out.push_str(&escape_csv_cell(&item.note));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chrome_csv_with_bom_quotes_and_multiline_notes() {
        let csv = "\u{FEFF}name,url,username,password,note\r\n\
            GitHub,https://github.com/login,alice@example.com,\"p@ss,with\"\"quotes\"\"\",\"Line 1\nLine 2\"\r\n\
            ,https://open.spotify.com,bob,secret123,\r\n\
            \r\n\
            ,,,,\r\n";

        let items = parse_chrome_passwords_csv(csv, 1_700_000_000_000).expect("valid chrome csv");
        assert_eq!(items.len(), 2);

        assert_eq!(items[0].name, "GitHub");
        assert_eq!(items[0].url, "https://github.com/login");
        assert_eq!(items[0].username, "alice@example.com");
        assert_eq!(items[0].password, "p@ss,with\"quotes\"");
        assert_eq!(items[0].note, "Line 1\nLine 2");
        assert_eq!(items[0].created_at, 1_700_000_000_000);
        assert_eq!(items[0].updated_at, 1_700_000_000_000);
        assert_eq!(items[0].id.len(), 36);

        assert_eq!(items[1].name, "open.spotify.com");
        assert_eq!(items[1].username, "bob");
        assert_eq!(items[1].password, "secret123");
    }

    #[test]
    fn parses_firefox_and_bitwarden_csv_formats() {
        let firefox_csv = "url,username,password,httpRealm,formActionOrigin,guid,timeCreated,timeLastUsed,timePasswordChanged\n\
            https://www.reddit.com,u_fox,pass!123,,,,,,\n";
        let ff_items = parse_chrome_passwords_csv(firefox_csv, 100).expect("firefox csv");
        assert_eq!(ff_items.len(), 1);
        assert_eq!(ff_items[0].name, "reddit.com");
        assert_eq!(ff_items[0].username, "u_fox");
        assert_eq!(ff_items[0].password, "pass!123");

        let bitwarden_csv = "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n\
            Work,,login,Corp Portal,\"Admin, note\",,,https://portal.corp.local,admin,S3cr3t!,\n";
        let bw_items = parse_chrome_passwords_csv(bitwarden_csv, 200).expect("bitwarden csv");
        assert_eq!(bw_items.len(), 1);
        assert_eq!(bw_items[0].name, "Corp Portal");
        assert_eq!(bw_items[0].url, "https://portal.corp.local");
        assert_eq!(bw_items[0].username, "admin");
        assert_eq!(bw_items[0].password, "S3cr3t!");
        assert_eq!(bw_items[0].note, "Admin, note");

        // Missing url and password columns must return Err
        assert!(parse_chrome_passwords_csv("foo,bar\n1,2\n", 0).is_err());
    }

    #[test]
    fn exports_skips_deleted_and_roundtrips_cleanly() {
        let sample = vec![
            CsvVaultItem {
                id: "1".to_string(),
                name: "Test, Site".to_string(),
                url: "https://example.org".to_string(),
                username: "user@test.org".to_string(),
                password: "a\"b,c".to_string(),
                note: "line1\nline2".to_string(),
                created_at: 1,
                updated_at: 1,
                deleted: false,
            },
            CsvVaultItem {
                id: "2".to_string(),
                name: "Deleted Entry".to_string(),
                url: "https://deleted.example".to_string(),
                username: "ghost".to_string(),
                password: "gone".to_string(),
                note: String::new(),
                created_at: 2,
                updated_at: 2,
                deleted: true,
            },
        ];

        let exported = export_chrome_passwords_csv(&sample);
        assert!(exported.starts_with("name,url,username,password,note\r\n"));
        assert!(!exported.contains("Deleted Entry"));

        let reimported = parse_chrome_passwords_csv(&exported, 999).expect("roundtrip");
        assert_eq!(reimported.len(), 1);
        assert_eq!(reimported[0].name, "Test, Site");
        assert_eq!(reimported[0].url, "https://example.org");
        assert_eq!(reimported[0].username, "user@test.org");
        assert_eq!(reimported[0].password, "a\"b,c");
        assert_eq!(reimported[0].note, "line1\nline2");
    }
}
