//! Ленивый менеджер локального Tor SOCKS5 прокси для поддержки `.onion` сайтов.
//!
//! Нулевой расход ОЗУ и ЦП в обычном режиме: `tor.exe` запускается ТОЛЬКО по запросу
//! (когда пользователь открывает `.onion` сайт или использует поиск Tor),
//! либо автоматически подхватывает уже запущенный системный Tor (порты 9150 / 9050).

use serde::Serialize;
use std::io::{BufRead, BufReader};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const DEFAULT_TOR_PORTS: [u16; 2] = [9150, 9050];

#[derive(Debug, Clone, Serialize)]
pub struct TorStatus {
    pub ok: bool,
    pub available: bool,
    pub running: bool,
    pub ready: bool,
    pub port: u16,
    pub bootstrap_pct: u8,
    pub external: bool,
    pub binary_path: Option<String>,
    pub message: String,
}

struct TorInner {
    child: Option<Child>,
    port: u16,
    bootstrap_pct: u8,
    last_error: Option<String>,
    started_at: Option<Instant>,
    last_activity_at: Option<Instant>,
}

const TOR_IDLE_TIMEOUT_SECS: u64 = 15 * 60;

#[derive(Clone)]
pub struct TorManager {
    data_dir: PathBuf,
    inner: Arc<Mutex<TorInner>>,
}

impl TorManager {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            inner: Arc::new(Mutex::new(TorInner {
                child: None,
                port: 9150,
                bootstrap_pct: 0,
                last_error: None,
                started_at: None,
                last_activity_at: None,
            })),
        }
    }

    pub fn find_tor_binary(&self) -> Option<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(env_bin) = std::env::var("LITTLECHROME_TOR_BIN") {
            let trimmed = env_bin.trim();
            if !trimmed.is_empty() {
                candidates.push(PathBuf::from(trimmed));
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                candidates.push(exe_dir.join("tor").join("tor.exe"));
                candidates.push(exe_dir.join("tor.exe"));
                if let Some(root) = exe_dir.parent() {
                    candidates.push(root.join("runtime").join("tor").join("tor.exe"));
                    candidates.push(root.join("runtime").join("tor").join("tor").join("tor.exe"));
                    candidates.push(root.join("bin").join("tor").join("tor.exe"));
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("runtime").join("tor").join("tor.exe"));
            candidates.push(cwd.join("runtime").join("tor").join("tor").join("tor.exe"));
            candidates.push(cwd.join("bin").join("tor").join("tor.exe"));
        }
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(&local_app).join("LittleChrome");
            candidates.push(base.join("tor").join("tor.exe"));
            candidates.push(base.join("runtime").join("tor").join("tor.exe"));
            candidates.push(
                PathBuf::from(&local_app)
                    .join("Programs")
                    .join("LittleChrome")
                    .join("runtime")
                    .join("tor")
                    .join("tor.exe"),
            );
        }
        if let Ok(user_profile) = std::env::var("USERPROFILE") {
            let up = PathBuf::from(user_profile);
            candidates.push(
                up.join("Desktop")
                    .join("Tor Browser")
                    .join("Browser")
                    .join("TorBrowser")
                    .join("Tor")
                    .join("tor.exe"),
            );
        }

        candidates.into_iter().find(|p| p.is_file())
    }

    fn probe_socks_port(port: u16) -> bool {
        let addr: SocketAddr = ([127, 0, 0, 1], port).into();
        TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok()
    }

    fn detect_external_tor_port(&self, managed_running: bool, managed_port: u16) -> Option<u16> {
        for &port in &DEFAULT_TOR_PORTS {
            if managed_running && port == managed_port {
                continue;
            }
            if Self::probe_socks_port(port) {
                return Some(port);
            }
        }
        None
    }

    pub fn status(&self) -> TorStatus {
        let bin = self.find_tor_binary();
        let mut guard = self.inner.lock().unwrap();

        let mut managed_running = false;
        let idle_expired = guard
            .last_activity_at
            .map_or(false, |t| t.elapsed() >= Duration::from_secs(TOR_IDLE_TIMEOUT_SECS));
        if let Some(ref mut ch) = guard.child {
            if idle_expired {
                let _ = ch.kill();
                let _ = ch.wait();
                guard.child = None;
                guard.bootstrap_pct = 0;
                guard.last_activity_at = None;
            } else {
                match ch.try_wait() {
                    Ok(None) => managed_running = true,
                    Ok(Some(_)) | Err(_) => {
                        guard.child = None;
                        guard.bootstrap_pct = 0;
                        guard.last_activity_at = None;
                    }
                }
            }
        }

        if managed_running {
            let port = guard.port;
            let pct = guard.bootstrap_pct;
            let ready = pct >= 100 && Self::probe_socks_port(port);
            let msg = if ready {
                format!("Tor подключён (127.0.0.1:{port})")
            } else {
                format!("Подключение к сети Tor: {pct}%…")
            };
            return TorStatus {
                ok: true,
                available: true,
                running: true,
                ready,
                port,
                bootstrap_pct: if ready { 100 } else { pct },
                external: false,
                binary_path: bin.map(|p| p.display().to_string()),
                message: msg,
            };
        }

        if let Some(ext_port) = self.detect_external_tor_port(false, 0) {
            return TorStatus {
                ok: true,
                available: true,
                running: true,
                ready: true,
                port: ext_port,
                bootstrap_pct: 100,
                external: true,
                binary_path: bin.map(|p| p.display().to_string()),
                message: format!("Используется активный Tor SOCKS5 (127.0.0.1:{ext_port})"),
            };
        }

        let err_msg = guard.last_error.clone();
        TorStatus {
            ok: bin.is_some(),
            available: bin.is_some(),
            running: false,
            ready: false,
            port: 9150,
            bootstrap_pct: 0,
            external: false,
            binary_path: bin.as_ref().map(|p| p.display().to_string()),
            message: err_msg.unwrap_or_else(|| {
                if bin.is_some() {
                    "Встроенный Tor готов к запуску по требованию (0 МБ ОЗУ в простое)".to_string()
                } else {
                    "Встроенный tor.exe не найден — переустановите полную сборку LittleChrome".to_string()
                }
            }),
        }
    }

    pub fn ensure_started(&self) -> TorStatus {
        if let Ok(mut g) = self.inner.lock() {
            g.last_activity_at = Some(Instant::now());
        }
        let cur = self.status();
        if cur.running || cur.ready {
            return cur;
        }

        let Some(tor_bin) = self.find_tor_binary() else {
            return cur;
        };

        let mut guard = self.inner.lock().unwrap();
        if let Some(ref mut ch) = guard.child {
            if matches!(ch.try_wait(), Ok(None)) {
                drop(guard);
                return self.status();
            }
            guard.child = None;
        }

        let port = if !Self::probe_socks_port(9150) {
            9150
        } else if !Self::probe_socks_port(9050) {
            9050
        } else {
            9155
        };

        let tor_data = self.data_dir.join("tor-data");
        let _ = std::fs::create_dir_all(&tor_data);

        let mut cmd = Command::new(&tor_bin);
        cmd.arg("--SocksPort")
            .arg(format!("127.0.0.1:{port}"))
            .arg("--DataDirectory")
            .arg(&tor_data)
            .arg("--AvoidDiskWrites")
            .arg("1")
            .arg("--ClientOnly")
            .arg("1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        // GeoIP файлы рядом с tor.exe (если есть) ускоряют выбор узлов
        if let Some(parent) = tor_bin.parent() {
            let geoip = parent.join("geoip");
            let geoip6 = parent.join("geoip6");
            if geoip.is_file() {
                cmd.arg("--GeoIPFile").arg(geoip);
            }
            if geoip6.is_file() {
                cmd.arg("--GeoIPv6File").arg(geoip6);
            }
        }

        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);

        match cmd.spawn() {
            Ok(mut child) => {
                let stdout = child.stdout.take();
                guard.child = Some(child);
                guard.port = port;
                guard.bootstrap_pct = 5;
                guard.last_error = None;
                guard.started_at = Some(Instant::now());
                guard.last_activity_at = Some(Instant::now());
                drop(guard);

                if let Some(out) = stdout {
                    let inner_clone = Arc::clone(&self.inner);
                    std::thread::spawn(move || {
                        let reader = BufReader::new(out);
                        for line in reader.lines().map_while(Result::ok) {
                            if let Some(pct) = parse_bootstrap_pct(&line) {
                                if let Ok(mut g) = inner_clone.lock() {
                                    g.bootstrap_pct = pct;
                                }
                            }
                        }
                    });
                }

                self.status()
            }
            Err(e) => {
                guard.last_error = Some(format!("Не удалось запустить tor.exe: {e}"));
                drop(guard);
                self.status()
            }
        }
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(mut child) = guard.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            guard.bootstrap_pct = 0;
            guard.last_activity_at = None;
        }
    }

    pub fn stop(&self) -> TorStatus {
        self.shutdown();
        self.status()
    }
}

impl Drop for TorManager {
    fn drop(&mut self) {
        // Останавливаем процесс, только если это последний владелец Arc
        if Arc::strong_count(&self.inner) == 1 {
            self.shutdown();
        }
    }
}

fn parse_bootstrap_pct(line: &str) -> Option<u8> {
    let idx = line.find("Bootstrapped ")?;
    let rest = &line[idx + "Bootstrapped ".len()..];
    let pct_end = rest.find('%')?;
    rest[..pct_end].trim().parse::<u8>().ok().map(|v| v.min(100))
}

/// Строит HTML-страницу шлюза поиска Tor (`/tor?q=...&engine=...`):
/// - При открытии `.onion` адреса напрямую — ждёт готовности Tor SOCKS5 (0% -> 100%) и перенаправляет на `http://<site>.onion`.
/// - При поисковом запросе — запускает Tor при необходимости и открывает поиск в реальной сети `.onion`
///   (DuckDuckGo Onion `duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion` или каталог Ahmia `.onion`).
pub fn render_tor_gateway_html(query: &str, engine_pref: &str) -> String {
    let q_escaped = html_escape(query);
    let q_json = serde_json::to_string(query).unwrap_or_else(|_| "\"\"".to_string());
    let eng_json = serde_json::to_string(engine_pref).unwrap_or_else(|_| "\"ddg-onion\"".to_string());

    format!(
        r#"<!DOCTYPE html>
<html lang="ru">
<head>
<meta charset="utf-8">
<title>Tor Поиск (.onion) — LittleChrome</title>
<style>
  :root {{ color-scheme: dark; }}
  body {{
    margin: 0; min-height: 100vh; display: flex; align-items: center; justify-content: center;
    background: #14111b; color: #ece6f5; font-family: "Segoe UI", system-ui, sans-serif;
  }}
  .card {{
    width: min(560px, 92vw); padding: 28px 30px; border-radius: 18px;
    background: #1e192a; border: 1px solid rgba(173, 126, 232, 0.28);
    box-shadow: 0 18px 46px rgba(0, 0, 0, 0.45);
  }}
  .head {{ display: flex; align-items: center; gap: 14px; margin-bottom: 14px; }}
  .badge {{
    width: 44px; height: 44px; border-radius: 50%; background: #7D4698;
    display: grid; place-items: center; font-size: 22px; flex-shrink: 0;
  }}
  h1 {{ margin: 0; font-size: 20px; font-weight: 600; }}
  .sub {{ margin: 4px 0 0; font-size: 13px; color: #b7a9cc; word-break: break-all; }}
  .bar-bg {{
    height: 8px; border-radius: 999px; background: rgba(255,255,255,0.09);
    overflow: hidden; margin: 18px 0 10px;
  }}
  .bar {{
    height: 100%; width: 8%; border-radius: 999px;
    background: linear-gradient(90deg, #7D4698, #b37ce8);
    transition: width 260ms ease;
  }}
  .status {{ font-size: 13.5px; color: #d9cdf0; min-height: 20px; }}
  .actions {{ display: flex; flex-wrap: wrap; gap: 10px; margin-top: 18px; }}
  a.btn, button.btn {{
    padding: 9px 14px; border-radius: 10px; text-decoration: none; font-size: 13px;
    font-weight: 500; cursor: pointer; border: 1px solid rgba(173, 126, 232, 0.35);
    background: rgba(125, 70, 152, 0.22); color: #f2ebff;
  }}
  a.btn.primary {{ background: #7D4698; border-color: #9e62bd; }}
  a.btn:hover, button.btn:hover {{ filter: brightness(1.12); }}
</style>
</head>
<body>
  <div class="card">
    <div class="head">
      <div class="badge">🧅</div>
      <div>
        <h1>Поиск Tor с поддержкой .onion</h1>
        <p class="sub" id="q-label">Запрос: {q_escaped}</p>
      </div>
    </div>
    <div class="bar-bg"><div class="bar" id="bar"></div></div>
    <div class="status" id="status">Запуск встроенной сети Tor…</div>
    <div class="actions" id="actions"></div>
  </div>
<script>
const RAW_QUERY = {q_json}.trim();
const ENGINE_PREF = {eng_json};
const DDG_ONION = "https://duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion/?q=";
const AHMIA_ONION = "http://juhanurmihxlp77nkq76byazcldy2hlmovfu2epvl5ankdibsot4csyd.onion/search/?q=";
const AHMIA_CLEAR = "https://ahmia.fi/search/?q=";
const DDG_CLEAR = "https://duckduckgo.com/?q=";

function isDirectOnion(q) {{
  const s = q.replace(/^https?:\/\//i, "").split("/")[0].split(":")[0].toLowerCase();
  return /^[a-z0-9-]+(\.[a-z0-9-]+)*\.onion$/i.test(s);
}}

function wantsOnionDirectory(q) {{
  return ENGINE_PREF === "ahmia" || /\b(onion|\.onion|тор|даркнет|darknet|hidden)\b/i.test(q);
}}

function targetOnionUrl(q) {{
  if (!q) return "https://duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion/";
  if (isDirectOnion(q)) {{
    return /^https?:\/\//i.test(q) ? q : "http://" + q;
  }}
  const enc = encodeURIComponent(q);
  return wantsOnionDirectory(q) ? (AHMIA_ONION + enc) : (DDG_ONION + enc);
}}

const bar = document.getElementById("bar");
const statusEl = document.getElementById("status");
const actionsEl = document.getElementById("actions");
const encQ = encodeURIComponent(RAW_QUERY);

function renderLinks(torReady) {{
  actionsEl.innerHTML = "";
  const mk = (href, text, primary) => {{
    const a = document.createElement("a");
    a.className = "btn" + (primary ? " primary" : "");
    a.href = href;
    a.textContent = text;
    actionsEl.appendChild(a);
  }};
  if (torReady) {{
    mk(DDG_ONION + encQ, "🧅 DuckDuckGo (.onion)", true);
    mk(AHMIA_ONION + encQ, "🔎 Каталог .onion (Ahmia Onion)", false);
  }} else {{
    mk(AHMIA_CLEAR + encQ, "🔎 Поиск .onion-сайтов (Ahmia)", true);
    mk(DDG_CLEAR + encQ, "🦆 DuckDuckGo (без Tor)", false);
  }}
}}

async function waitForTor() {{
  renderLinks(false);
  try {{
    const r = await fetch("/api/system/tor/ensure", {{ method: "POST" }});
    const st = await r.json();
    if (!st.available && !st.running) {{
      bar.style.width = "100%";
      statusEl.textContent = st.message || "Встроенный Tor не найден — выберите веб-поиск .onion ниже:";
      if (!isDirectOnion(RAW_QUERY) && RAW_QUERY) {{
        setTimeout(() => {{
          if (!document.hidden) location.replace(AHMIA_CLEAR + encQ);
        }}, 1200);
      }}
      return;
    }}
    if (st.ready) {{
      bar.style.width = "100%";
      statusEl.textContent = "Tor готов (100%) — открываем .onion…";
      renderLinks(true);
      location.replace(targetOnionUrl(RAW_QUERY));
      return;
    }}
  }} catch {{}}

  for (let i = 0; i < 90; i++) {{
    await new Promise((r) => setTimeout(r, 400));
    try {{
      const r = await fetch("/api/system/tor/status", {{ cache: "no-store" }});
      const st = await r.json();
      const pct = Math.max(8, Number(st.bootstrap_pct || 0));
      bar.style.width = pct + "%";
      statusEl.textContent = st.message || ("Подключение к сети Tor: " + pct + "%…");
      if (st.ready) {{
        bar.style.width = "100%";
        statusEl.textContent = "Tor подключён (100%) — переход на .onion…";
        renderLinks(true);
        location.replace(targetOnionUrl(RAW_QUERY));
        return;
      }}
      if (!st.running && !st.available) break;
    }} catch {{}}
  }}
  statusEl.textContent = "Не удалось установить цепочку Tor за 35 секунд (возможно, провайдер блокирует Tor). Вы можете открыть поиск .onion через Ahmia:";
}}

waitForTor();
</script>
</body>
</html>"#
    )
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_bootstrap_pct() {
        assert_eq!(
            parse_bootstrap_pct("Dec 14 07:00:00.000 [notice] Bootstrapped 45% (requesting_descriptors): Asking for relay descriptors"),
            Some(45)
        );
        assert_eq!(
            parse_bootstrap_pct("[notice] Bootstrapped 100% (done): Done"),
            Some(100)
        );
        assert_eq!(parse_bootstrap_pct("unrelated line"), None);
    }

    #[test]
    fn test_tor_manager_idle_status() {
        let mgr = TorManager::new(std::env::temp_dir().join("lc_tor_test"));
        let st = mgr.status();
        assert!(st.port == 9150 || st.port == 9050);
    }
}
