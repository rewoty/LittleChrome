//! Pure-Rust local HTTP proxy (`CONNECT` + plain `HTTP`) -> Tor SOCKS5 (`ATYP = 0x03` remote DNS)
//! bridge, plus Tor bridge-line validation, bootstrap percentage parsing, and transport planning.

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HEADER_BYTES: usize = 64 * 1024;
const RELAY_BUF_SIZE: usize = 16 * 1024;

static GLOBAL_BRIDGE: OnceLock<Mutex<Option<TorHttpBridge>>> = OnceLock::new();

fn global_bridge_slot() -> &'static Mutex<Option<TorHttpBridge>> {
    GLOBAL_BRIDGE.get_or_init(|| Mutex::new(None))
}

/// Starts the singleton local HTTP -> SOCKS5 bridge on `127.0.0.1` forwarding to `127.0.0.1:<socks_port>`.
/// Returns the bound local HTTP port (`> 0`). Reuses the existing bridge if already targeting `socks_port`.
pub fn start_tor_http_bridge(socks_port: u16) -> Result<u16, String> {
    if socks_port == 0 {
        return Err("Invalid SOCKS5 port (0)".to_string());
    }
    let mut guard = global_bridge_slot()
        .lock()
        .map_err(|_| "Tor bridge mutex poisoned".to_string())?;
    if let Some(ref existing) = *guard {
        if existing.socks_port == socks_port && !existing.stop_flag.load(Ordering::Acquire) {
            return Ok(existing.port);
        }
    }
    if let Some(old) = guard.take() {
        old.stop();
    }
    let bridge = TorHttpBridge::start(socks_port)?;
    let port = bridge.port();
    *guard = Some(bridge);
    Ok(port)
}

/// Stops the singleton local HTTP -> SOCKS5 bridge and closes its listener socket.
pub fn stop_tor_http_bridge() {
    if let Ok(mut guard) = global_bridge_slot().lock() {
        if let Some(bridge) = guard.take() {
            bridge.stop();
        }
    }
}

/// Parses and normalizes custom Tor bridge lines (`obfs4`, `snowflake`, `webtunnel`, `meek_lite`),
/// stripping optional `Bridge ` prefixes, skipping blanks and `#`/`//` comments,
/// and validating `<kind> <host:port> <params...>`.
pub fn parse_custom_bridges(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw_line in raw.split(['\n', '\r']) {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        if let (Some(prefix), Some(after)) = (line.get(..6), line.get(6..)) {
            if prefix.eq_ignore_ascii_case("bridge") && after.starts_with(char::is_whitespace) {
                line = after.trim();
            }
        }
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(kind_raw) = parts.next() else {
            continue;
        };
        let kind = kind_raw.to_ascii_lowercase();
        if !matches!(
            kind.as_str(),
            "obfs4" | "snowflake" | "webtunnel" | "meek_lite"
        ) {
            continue;
        }
        let Some(endpoint) = parts.next() else {
            continue;
        };
        if parse_host_port(endpoint, 0).is_none() {
            continue;
        }
        let rest_tokens: Vec<&str> = parts.collect();
        if rest_tokens.is_empty() {
            continue;
        }
        let normalized = format!("{kind} {endpoint} {}", rest_tokens.join(" "));
        if !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    out
}

/// Extracts Tor bootstrap percentage (`0..=100`) from a Tor stdout log line, or `-1` if absent.
pub fn parse_bootstrap_pct(line: &str) -> i32 {
    let Some(idx) = line.find("Bootstrapped ") else {
        return -1;
    };
    let rest = &line[idx + "Bootstrapped ".len()..];
    let Some(pct_end) = rest.find('%') else {
        return -1;
    };
    match rest[..pct_end].trim().parse::<i32>() {
        Ok(v) => v.clamp(0, 100),
        Err(_) => -1,
    }
}

/// Builds the ordered bridge-only Tor transport fallback plan (`custom`, `obfs4`, `snowflake`).
/// Returns an empty list if `has_lyrebird` is `false` (direct clearnet Tor is forbidden).
pub fn build_transport_plan(saved: &str, has_lyrebird: bool, has_custom: bool) -> Vec<String> {
    if !has_lyrebird {
        return Vec::new();
    }
    let mut plan = Vec::with_capacity(3);
    if has_custom {
        plan.push("custom".to_string());
    }
    if saved.trim().eq_ignore_ascii_case("snowflake") {
        plan.push("snowflake".to_string());
        plan.push("obfs4".to_string());
    } else {
        plan.push("obfs4".to_string());
        plan.push("snowflake".to_string());
    }
    plan
}

/// Standalone local HTTP proxy -> SOCKS5 bridge instance.
pub struct TorHttpBridge {
    port: u16,
    socks_port: u16,
    stop_flag: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl TorHttpBridge {
    pub fn start(socks_port: u16) -> Result<Self, String> {
        if socks_port == 0 {
            return Err("Invalid SOCKS5 port (0)".to_string());
        }
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("Failed to bind local Tor HTTP bridge: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed to read bridge local_addr: {e}"))?
            .port();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);

        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let accept_thread = std::thread::Builder::new()
            .name(format!("lc-tor-http-{port}"))
            .spawn(move || {
                let _ = ready_tx.send(());
                for incoming in listener.incoming() {
                    if stop_clone.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(stream) = incoming else {
                        if stop_clone.load(Ordering::Acquire) {
                            break;
                        }
                        continue;
                    };
                    if stop_clone.load(Ordering::Acquire) {
                        let _ = stream.shutdown(Shutdown::Both);
                        break;
                    }
                    let flag = Arc::clone(&stop_clone);
                    let _ = std::thread::Builder::new()
                        .name("lc-tor-conn".to_string())
                        .spawn(move || {
                            if !flag.load(Ordering::Acquire) {
                                handle_client_connection(stream, socks_port);
                            }
                        });
                }
            })
            .map_err(|e| format!("Failed to spawn Tor bridge thread: {e}"))?;

        let _ = ready_rx.recv();

        Ok(Self {
            port,
            socks_port,
            stop_flag,
            accept_thread: Some(accept_thread),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn stop(mut self) {
        self.stop_internal();
    }

    fn stop_internal(&mut self) {
        if !self.stop_flag.swap(true, Ordering::AcqRel) {
            let addr: SocketAddr = ([127, 0, 0, 1], self.port).into();
            let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(150));
        }
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for TorHttpBridge {
    fn drop(&mut self) {
        self.stop_internal();
    }
}

fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    for i in 0..buf.len() {
        if i + 4 <= buf.len() && &buf[i..i + 4] == b"\r\n\r\n" {
            return Some((i, i + 4));
        }
        if i + 2 <= buf.len() && &buf[i..i + 2] == b"\n\n" {
            return Some((i, i + 2));
        }
    }
    None
}

fn read_http_head(stream: &mut TcpStream) -> Result<(Vec<u8>, usize, usize), String> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    loop {
        if let Some((hdr_end, body_start)) = find_header_end(&buf) {
            return Ok((buf, hdr_end, body_start));
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err("HTTP header exceeded limit".to_string());
        }
        match stream.read(&mut tmp) {
            Ok(0) => return Err("Client closed before sending HTTP headers".to_string()),
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) => return Err(format!("Read HTTP header failed: {e}")),
        }
    }
}

fn parse_strict_port(p_str: &str) -> Option<u16> {
    if p_str.is_empty() || !p_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = p_str.parse::<u16>().ok()?;
    if port == 0 {
        None
    } else {
        Some(port)
    }
}

fn parse_host_port(raw: &str, default_port: u16) -> Option<(String, u16)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    if trimmed.starts_with('[') {
        let end = trimmed.find(']')?;
        let host = trimmed[1..end].trim();
        if host.is_empty() {
            return None;
        }
        let after = &trimmed[end + 1..];
        let port = if after.is_empty() {
            if default_port == 0 {
                return None;
            }
            default_port
        } else {
            let p_str = after.strip_prefix(':')?;
            parse_strict_port(p_str)?
        };
        return Some((host.to_string(), port));
    }
    if let Some((h, p_str)) = trimmed.rsplit_once(':') {
        if h.is_empty() || h.contains(':') {
            return None;
        }
        let port = parse_strict_port(p_str)?;
        return Some((h.to_string(), port));
    }
    if default_port == 0 {
        return None;
    }
    Some((trimmed.to_string(), default_port))
}

#[derive(Debug, PartialEq, Eq)]
enum ParsedRequest {
    Connect {
        host: String,
        port: u16,
    },
    PlainHttp {
        host: String,
        port: u16,
        rewritten_head: Vec<u8>,
    },
}

fn parse_and_rewrite_http_request(head_bytes: &[u8]) -> Result<ParsedRequest, String> {
    let head_str = std::str::from_utf8(head_bytes)
        .map_err(|_| "HTTP headers contain invalid UTF-8".to_string())?;
    let mut lines = head_str.split('\n').map(|l| l.trim_end_matches('\r'));
    let req_line = lines
        .next()
        .ok_or_else(|| "Missing HTTP request line".to_string())?;
    let mut parts = req_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "Missing HTTP method".to_string())?;
    let target = parts
        .next()
        .ok_or_else(|| "Missing HTTP target".to_string())?;
    let version = parts.next().unwrap_or("HTTP/1.1");

    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = parse_host_port(target, 443)
            .ok_or_else(|| format!("Invalid CONNECT target: {target}"))?;
        return Ok(ParsedRequest::Connect { host, port });
    }

    let raw_headers: Vec<&str> = lines.filter(|l| !l.is_empty()).collect();
    let mut host_header_val: Option<String> = None;
    for h in &raw_headers {
        if let Some((name, val)) = h.split_once(':') {
            if name.trim().eq_ignore_ascii_case("host") {
                let v = val.trim();
                if !v.is_empty() {
                    host_header_val = Some(v.to_string());
                }
            }
        }
    }

    let (host, port, origin_target, derived_host_hdr) = if let Some(rest) = target
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("http://"))
        .and_then(|_| target.get(7..))
    {
            let (authority, path_part) = match rest.find('/') {
                Some(idx) => (&rest[..idx], &rest[idx..]),
                None => match rest.find('?') {
                    Some(idx) => (&rest[..idx], &rest[idx..]),
                    None => (rest, "/"),
                },
            };
            let authority_no_auth = authority
                .rsplit_once('@')
                .map(|(_, a)| a)
                .unwrap_or(authority);
            let (h, p) = parse_host_port(authority_no_auth, 80)
                .ok_or_else(|| format!("Invalid HTTP target authority: {authority_no_auth}"))?;
            let orig = if path_part.starts_with('/') {
                path_part.to_string()
            } else {
                format!("/{path_part}")
            };
            (h, p, orig, authority_no_auth.to_string())
        } else {
            let hdr = host_header_val
                .clone()
                .ok_or_else(|| "Missing Host header for origin-form request".to_string())?;
            let (h, p) = parse_host_port(&hdr, 80)
                .ok_or_else(|| format!("Invalid Host header: {hdr}"))?;
            let orig = if target.is_empty() { "/" } else { target }.to_string();
            (h, p, orig, hdr)
        };

    let mut rewritten = String::with_capacity(head_str.len() + 32);
    rewritten.push_str(method);
    rewritten.push(' ');
    rewritten.push_str(&origin_target);
    rewritten.push(' ');
    rewritten.push_str(version);
    rewritten.push_str("\r\n");

    let mut has_host = false;
    for h in raw_headers {
        if let Some((name, _)) = h.split_once(':') {
            let trimmed_name = name.trim();
            if trimmed_name.eq_ignore_ascii_case("proxy-connection") {
                continue;
            }
            if trimmed_name.eq_ignore_ascii_case("host") {
                has_host = true;
            }
        }
        rewritten.push_str(h);
        rewritten.push_str("\r\n");
    }
    if !has_host {
        rewritten.push_str("Host: ");
        rewritten.push_str(&derived_host_hdr);
        rewritten.push_str("\r\n");
    }
    rewritten.push_str("\r\n");

    Ok(ParsedRequest::PlainHttp {
        host,
        port,
        rewritten_head: rewritten.into_bytes(),
    })
}

/// Connects to Tor SOCKS5 (`127.0.0.1:<socks_port>`) and executes a `CONNECT` request
/// using `ATYP = 0x03` (remote DNS resolution through Tor), properly draining variable-length
/// `BND.ADDR` replies (`ATYP = 0x01`, `0x03`, or `0x04`).
fn connect_via_socks5(socks_port: u16, host: &str, port: u16) -> Result<TcpStream, String> {
    let host_clean = host.trim().trim_start_matches('[').trim_end_matches(']');
    let host_bytes = host_clean.as_bytes();
    if host_bytes.is_empty() || host_bytes.len() > 255 {
        return Err("Invalid SOCKS5 target hostname length".to_string());
    }

    let socks_addr: SocketAddr = ([127, 0, 0, 1], socks_port).into();
    let mut socks = TcpStream::connect_timeout(&socks_addr, HANDSHAKE_TIMEOUT)
        .map_err(|e| format!("Failed to connect to Tor SOCKS5 127.0.0.1:{socks_port}: {e}"))?;
    let _ = socks.set_nodelay(true);
    let _ = socks.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let _ = socks.set_write_timeout(Some(HANDSHAKE_TIMEOUT));

    // 1. Method negotiation: SOCKS5, 1 method: NO AUTHENTICATION REQUIRED (0x00)
    socks
        .write_all(&[0x05, 0x01, 0x00])
        .map_err(|e| format!("SOCKS5 greeting write failed: {e}"))?;
    let mut method_rep = [0u8; 2];
    socks
        .read_exact(&mut method_rep)
        .map_err(|e| format!("SOCKS5 greeting read failed: {e}"))?;
    if method_rep[0] != 0x05 || method_rep[1] != 0x00 {
        return Err(format!(
            "SOCKS5 greeting rejected: ver={} method={}",
            method_rep[0], method_rep[1]
        ));
    }

    // 2. CONNECT request with ATYP = 0x03 (domain name — remote DNS)
    let mut req = Vec::with_capacity(7 + host_bytes.len());
    req.push(0x05); // VER
    req.push(0x01); // CMD = CONNECT
    req.push(0x00); // RSV
    req.push(0x03); // ATYP = DOMAINNAME
    req.push(host_bytes.len() as u8);
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(&port.to_be_bytes());
    socks
        .write_all(&req)
        .map_err(|e| format!("SOCKS5 CONNECT write failed: {e}"))?;

    // 3. Read variable-length SOCKS5 reply: VER, REP, RSV, ATYP
    let mut rep_head = [0u8; 4];
    socks
        .read_exact(&mut rep_head)
        .map_err(|e| format!("SOCKS5 reply read failed: {e}"))?;
    if rep_head[0] != 0x05 {
        return Err(format!("Unexpected SOCKS5 reply version: {}", rep_head[0]));
    }
    if rep_head[1] != 0x00 {
        return Err(format!("SOCKS5 CONNECT failed with REP={}", rep_head[1]));
    }

    match rep_head[3] {
        0x01 => {
            // IPv4 (4 bytes) + BND.PORT (2 bytes)
            let mut rest = [0u8; 6];
            socks
                .read_exact(&mut rest)
                .map_err(|e| format!("SOCKS5 IPv4 BND.ADDR read failed: {e}"))?;
        }
        0x03 => {
            // 1-byte domain length + domain + BND.PORT (2 bytes)
            let mut len_buf = [0u8; 1];
            socks
                .read_exact(&mut len_buf)
                .map_err(|e| format!("SOCKS5 domain len read failed: {e}"))?;
            let rem_len = len_buf[0] as usize + 2;
            let mut rest = vec![0u8; rem_len];
            socks
                .read_exact(&mut rest)
                .map_err(|e| format!("SOCKS5 domain BND.ADDR read failed: {e}"))?;
        }
        0x04 => {
            // IPv6 (16 bytes) + BND.PORT (2 bytes)
            let mut rest = [0u8; 18];
            socks
                .read_exact(&mut rest)
                .map_err(|e| format!("SOCKS5 IPv6 BND.ADDR read failed: {e}"))?;
        }
        other => {
            return Err(format!("Unsupported SOCKS5 reply ATYP={other}"));
        }
    }

    // Clear handshake timeouts for long-lived tunneled connections
    let _ = socks.set_read_timeout(None);
    let _ = socks.set_write_timeout(None);
    Ok(socks)
}

fn copy_and_shutdown(mut reader: TcpStream, mut writer: TcpStream) {
    let mut buf = [0u8; RELAY_BUF_SIZE];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if writer.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let _ = writer.shutdown(Shutdown::Write);
}

fn relay_bidirectional(client: TcpStream, socks: TcpStream) {
    let _ = client.set_read_timeout(None);
    let _ = client.set_write_timeout(None);
    let Ok(client_reader) = client.try_clone() else {
        return;
    };
    let Ok(socks_writer) = socks.try_clone() else {
        return;
    };
    let c2s = std::thread::spawn(move || {
        copy_and_shutdown(client_reader, socks_writer);
    });
    copy_and_shutdown(socks, client);
    let _ = c2s.join();
}

fn send_bad_gateway(client: &mut TcpStream) {
    let _ = client.write_all(
        b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
    );
    let _ = client.shutdown(Shutdown::Both);
}

fn handle_client_connection(mut client: TcpStream, socks_port: u16) {
    let _ = client.set_nodelay(true);
    let _ = client.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let _ = client.set_write_timeout(Some(HANDSHAKE_TIMEOUT));

    let Ok((buf, hdr_end, body_start)) = read_http_head(&mut client) else {
        let _ = client.shutdown(Shutdown::Both);
        return;
    };
    let Ok(parsed) = parse_and_rewrite_http_request(&buf[..hdr_end]) else {
        send_bad_gateway(&mut client);
        return;
    };
    let leftover = &buf[body_start..];

    match parsed {
        ParsedRequest::Connect { host, port } => {
            let Ok(mut socks) = connect_via_socks5(socks_port, &host, port) else {
                send_bad_gateway(&mut client);
                return;
            };
            if client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .is_err()
            {
                let _ = socks.shutdown(Shutdown::Both);
                return;
            }
            if !leftover.is_empty() && socks.write_all(leftover).is_err() {
                let _ = client.shutdown(Shutdown::Both);
                return;
            }
            relay_bidirectional(client, socks);
        }
        ParsedRequest::PlainHttp {
            host,
            port,
            rewritten_head,
        } => {
            let Ok(mut socks) = connect_via_socks5(socks_port, &host, port) else {
                send_bad_gateway(&mut client);
                return;
            };
            if socks.write_all(&rewritten_head).is_err() {
                send_bad_gateway(&mut client);
                return;
            }
            if !leftover.is_empty() && socks.write_all(leftover).is_err() {
                send_bad_gateway(&mut client);
                return;
            }
            relay_bidirectional(client, socks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spawn_mock_socks5_echo(reply_atyp: u8) -> (u16, Arc<Mutex<Vec<(String, u16)>>>, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen);
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<()>(1);

        let handle = std::thread::spawn(move || {
            let _ = ready_tx.send(());
            let (mut conn, _) = listener.accept().unwrap();
            let _ = conn.set_nodelay(true);
            let _ = conn.set_read_timeout(Some(Duration::from_secs(15)));
            let _ = conn.set_write_timeout(Some(Duration::from_secs(15)));
            let mut greeting = [0u8; 3];
            conn.read_exact(&mut greeting).unwrap();
            assert_eq!(greeting, [0x05, 0x01, 0x00]);
            conn.write_all(&[0x05, 0x00]).unwrap();

            let mut head = [0u8; 5];
            conn.read_exact(&mut head).unwrap();
            assert_eq!(head[0], 0x05);
            assert_eq!(head[1], 0x01);
            assert_eq!(head[3], 0x03); // Must use remote DNS ATYP=0x03
            let domain_len = head[4] as usize;
            let mut dom_and_port = vec![0u8; domain_len + 2];
            conn.read_exact(&mut dom_and_port).unwrap();
            let target_host = String::from_utf8(dom_and_port[..domain_len].to_vec()).unwrap();
            let target_port = u16::from_be_bytes([dom_and_port[domain_len], dom_and_port[domain_len + 1]]);
            seen_clone.lock().unwrap().push((target_host, target_port));

            match reply_atyp {
                0x01 => {
                    conn.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0x23, 0x5a])
                        .unwrap();
                }
                0x03 => {
                    let bnd = b"relay.tor.local";
                    let mut rep = vec![0x05, 0x00, 0x00, 0x03, bnd.len() as u8];
                    rep.extend_from_slice(bnd);
                    rep.extend_from_slice(&[0x23, 0x5a]);
                    conn.write_all(&rep).unwrap();
                }
                0x04 => {
                    let mut rep = vec![0x05, 0x00, 0x00, 0x04];
                    rep.extend_from_slice(&[0u8; 15]);
                    rep.push(1);
                    rep.extend_from_slice(&[0x23, 0x5a]);
                    conn.write_all(&rep).unwrap();
                }
                _ => unreachable!(),
            }

            // Echo payload back and close write side cleanly on EOF
            let mut buf = [0u8; 4096];
            loop {
                match conn.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        conn.write_all(&buf[..n]).unwrap();
                    }
                    Err(_) => break,
                }
            }
            let _ = conn.shutdown(Shutdown::Write);
        });

        let _ = ready_rx.recv();
        (port, seen, handle)
    }

    fn connect_loopback_client(port: u16) -> TcpStream {
        let addr: SocketAddr = ([127, 0, 0, 1], port).into();
        let mut last_err = None;
        for _ in 0..3 {
            match TcpStream::connect_timeout(&addr, Duration::from_secs(10)) {
                Ok(stream) => {
                    let _ = stream.set_nodelay(true);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
                    return stream;
                }
                Err(err) if err.kind() == ErrorKind::TimedOut => {
                    last_err = Some(err);
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(err) => panic!("loopback connect to {addr} failed: {err}"),
            }
        }
        panic!(
            "loopback connect to {addr} timed out after retries: {:?}",
            last_err
        );
    }

    #[test]
    fn connect_roundtrip_handles_all_socks5_atyp_replies() {
        for atyp in [0x01u8, 0x03u8, 0x04u8] {
            let (socks_port, seen, socks_thread) = spawn_mock_socks5_echo(atyp);
            let bridge = TorHttpBridge::start(socks_port).unwrap();

            let mut client = connect_loopback_client(bridge.port());
            client
                .write_all(b"CONNECT example.onion:443 HTTP/1.1\r\nHost: example.onion:443\r\n\r\n")
                .unwrap();

            let expected_head = b"HTTP/1.1 200 Connection Established\r\n\r\n";
            let mut resp_buf = vec![0u8; expected_head.len()];
            client.read_exact(&mut resp_buf).unwrap();
            assert_eq!(
                resp_buf.as_slice(),
                expected_head,
                "unexpected CONNECT response for ATYP={atyp}: {}",
                String::from_utf8_lossy(&resp_buf)
            );

            client.write_all(b"ping-over-tor").unwrap();
            client.shutdown(Shutdown::Write).unwrap();

            let mut echoed = Vec::new();
            client.read_to_end(&mut echoed).unwrap();
            assert_eq!(echoed, b"ping-over-tor");

            let recorded = seen.lock().unwrap().clone();
            assert_eq!(recorded, vec![("example.onion".to_string(), 443)]);

            bridge.stop();
            socks_thread.join().unwrap();
        }
    }

    #[test]
    fn plain_http_rewrites_absolute_uri_strips_proxy_connection_and_forwards_body() {
        let (socks_port, seen, socks_thread) = spawn_mock_socks5_echo(0x03);
        let bridge = TorHttpBridge::start(socks_port).unwrap();

        let mut client = connect_loopback_client(bridge.port());
        client
            .write_all(
                b"POST http://duckduckgo.com:8080/search?q=rust HTTP/1.1\r\n\
                  Host: duckduckgo.com:8080\r\n\
                  Proxy-Connection: keep-alive\r\n\
                  Content-Length: 4\r\n\
                  \r\n\
                  body",
            )
            .unwrap();
        client.shutdown(Shutdown::Write).unwrap();

        let mut received = Vec::new();
        client.read_to_end(&mut received).unwrap();
        let text = String::from_utf8(received).unwrap();
        assert!(text.starts_with("POST /search?q=rust HTTP/1.1\r\n"));
        assert!(text.contains("Host: duckduckgo.com:8080\r\n"));
        assert!(text.contains("Content-Length: 4\r\n"));
        assert!(!text.to_ascii_lowercase().contains("proxy-connection"));
        assert!(text.ends_with("\r\n\r\nbody"));

        let recorded = seen.lock().unwrap().clone();
        assert_eq!(recorded, vec![("duckduckgo.com".to_string(), 8080)]);

        bridge.stop();
        socks_thread.join().unwrap();
    }

    #[test]
    fn bridge_parsers_and_transport_plan_match_spec() {
        let raw = "\n\
            # comment\n\
            // slash comment\n\
            Bridge obfs4 37.218.245.14:38224 FINGERPRINT cert=abc iat-mode=0\n\
            bridge snowflake 192.0.2.3:80 FP2 fingerprint=FP2\n\
            Bridge WebTunnel [2001:db8::1]:443 FP3 url=https://example.org/wt\n\
            MEEK_LITE 192.0.2.20:80 url=https://cdn.example/ front=example.org\n\
            obfs4 37.218.245.14:38224 FINGERPRINT cert=abc iat-mode=0\n\
            direct\n\
            obfs4 bad-endpoint abc\n\
            webtunnel 1.2.3.4:0 FP3 url=https://example.org/\n\
            obfs4 1.2.3.4:443\n\
        ";
        let bridges = parse_custom_bridges(raw);
        assert_eq!(
            bridges,
            vec![
                "obfs4 37.218.245.14:38224 FINGERPRINT cert=abc iat-mode=0",
                "snowflake 192.0.2.3:80 FP2 fingerprint=FP2",
                "webtunnel [2001:db8::1]:443 FP3 url=https://example.org/wt",
                "meek_lite 192.0.2.20:80 url=https://cdn.example/ front=example.org",
            ]
        );

        assert_eq!(parse_bootstrap_pct("[notice] Bootstrapped 45% (loading): ..."), 45);
        assert_eq!(parse_bootstrap_pct("[notice] Bootstrapped 100% (done): Done"), 100);
        assert_eq!(parse_bootstrap_pct("no bootstrap here"), -1);

        assert!(build_transport_plan("obfs4", false, true).is_empty());
        assert!(build_transport_plan("obfs4", false, false).is_empty());
        assert_eq!(
            build_transport_plan("snowflake", true, true),
            vec!["custom", "snowflake", "obfs4"]
        );
        assert_eq!(
            build_transport_plan("obfs4", true, false),
            vec!["obfs4", "snowflake"]
        );
        assert_eq!(
            build_transport_plan("direct", true, false),
            vec!["obfs4", "snowflake"]
        );
    }

    #[test]
    fn validates_ipv6_zero_port_and_malformed_host_ports() {
        assert_eq!(parse_host_port("[::1]:0", 443), None);
        assert_eq!(parse_host_port("[::1]:8080", 443), Some(("::1".to_string(), 8080)));
        assert_eq!(parse_host_port("[::1]", 443), Some(("::1".to_string(), 443)));
        assert_eq!(parse_host_port("example.com:", 443), None);
        assert_eq!(parse_host_port("example.com:abc", 443), None);
        assert_eq!(parse_host_port("   ", 443), None);
    }

    #[test]
    fn rejects_empty_host_colon_port_and_zero_port_in_connect() {
        assert_eq!(parse_host_port(":443", 443), None);
        assert_eq!(parse_host_port("example.com:0", 443), None);
        assert_eq!(parse_host_port("example.com:+443", 443), None);
        assert_eq!(parse_host_port("[::1]:+443", 443), None);
        assert!(parse_and_rewrite_http_request(b"CONNECT :443 HTTP/1.1\r\nHost: :443").is_err());
        assert!(
            parse_and_rewrite_http_request(b"CONNECT example.com:0 HTTP/1.1\r\nHost: example.com:0")
                .is_err()
        );
    }

    #[test]
    fn parse_custom_bridges_handles_utf8_boundaries_bare_cr_unicode_ws_and_signed_ports() {
        // Multi-byte UTF-8 where byte index 6 splits a Cyrillic character ('г' starts at byte 5)
        let utf8_and_edge_cases = concat!(
            "1бвгд obfs4 1.2.3.4:443 FP cert=abc\n",
            "Bridge 1бвгд:443 FP cert=abc\n",
            "obfs4 1.2.3.4:+443 FP cert=abc\n",
            "webtunnel [2001:db8::1]:+443 FP url=https://example.org/wt\n",
            "obfs4 198.51.100.1:443 FP1 cert=cr1\r",
            "Bridge\u{00A0}snowflake\u{00A0}192.0.2.3:80\u{00A0}FP2\u{00A0}fingerprint=FP2\r",
            "\u{00A0}webtunnel\u{00A0}[2001:db8::2]:443\u{00A0}FP3\u{00A0}url=https://example.org/wt\r\n",
        );

        let parsed = parse_custom_bridges(utf8_and_edge_cases);
        assert_eq!(
            parsed,
            vec![
                "obfs4 198.51.100.1:443 FP1 cert=cr1",
                "snowflake 192.0.2.3:80 FP2 fingerprint=FP2",
                "webtunnel [2001:db8::2]:443 FP3 url=https://example.org/wt",
            ]
        );
    }
}
