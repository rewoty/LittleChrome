use serde_json::{json, Value};
use std::io::{BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

/// Кодирует JSON-сообщение в формат фрейминга Firefox RDP: `<byte_len>:<json>`.
pub fn encode_packet(value: &Value) -> String {
    let payload = value.to_string();
    format!("{}:{}", payload.len(), payload)
}

/// Читает один length-prefixed JSON-пакет из потока Firefox RDP.
pub fn read_packet<R: Read>(reader: &mut BufReader<R>) -> Result<Value, String> {
    let mut len_buf = Vec::with_capacity(16);
    let mut byte = [0u8; 1];

    loop {
        reader
            .read_exact(&mut byte)
            .map_err(|e| format!("Ошибка чтения заголовка RDP: {e}"))?;
        if byte[0] == b':' {
            break;
        }
        if !byte[0].is_ascii_digit() {
            return Err(format!("Некорректный байт длины RDP: {}", byte[0]));
        }
        len_buf.push(byte[0]);
        if len_buf.len() > 12 {
            return Err("Слишком длинный заголовок пакета RDP".into());
        }
    }

    let len_str = std::str::from_utf8(&len_buf)
        .map_err(|e| format!("Некорректный UTF-8 длины RDP: {e}"))?;
    let payload_len: usize = len_str
        .parse()
        .map_err(|e| format!("Некорректная длина RDP '{len_str}': {e}"))?;

    let mut payload = vec![0u8; payload_len];
    reader
        .read_exact(&mut payload)
        .map_err(|e| format!("Ошибка чтения тела RDP ({payload_len} байт): {e}"))?;

    serde_json::from_slice(&payload).map_err(|e| format!("Некорректный JSON RDP: {e}"))
}

/// Убирает Windows extended-length префикс `\\?\`, который Firefox не принимает в addonPath.
pub fn normalize_addon_path(path: &Path) -> String {
    let raw = path.to_string_lossy().to_string();
    if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{stripped}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        raw
    }
}

fn send_packet(writer: &mut TcpStream, value: &Value) -> Result<(), String> {
    let wire = encode_packet(value);
    writer
        .write_all(wire.as_bytes())
        .map_err(|e| format!("Ошибка отправки пакета RDP: {e}"))?;
    writer.flush().ok();
    Ok(())
}

pub struct RdpSetupResult {
    pub addon_id: String,
    #[allow(dead_code)]
    pub runtime_status: Result<String, String>,
}

/// Подключается к запущенному Firefox (`--start-debugger-server <port>`) с конвейерным RDP:
/// 1. Сразу после `_greeting` отправляет `getRoot` и (при наличии `bootstrap_js`) `getProcess(0)`
///    подряд, чтобы `installTemporaryAddon` и `getTarget -> evaluateJSAsync(bootstrap_js)`
///    выполнялись параллельно по одному TCP-соединению.
/// 2. Вызывает `on_runtime_ready` в момент прихода `evaluationResult` (не дожидаясь установки аддона).
/// 3. При `close_rdp_after_init == true` сразу после завершения обоих шагов отправляет
///    `globalThis.__lcTeardownRdp?.()` для детерминированного закрытия `DevToolsServer` через ~100мс.
pub fn setup_browser_via_rdp<F>(
    port: u16,
    addon_dir: &Path,
    bootstrap_js: Option<&str>,
    close_rdp_after_init: bool,
    timeout: Duration,
    mut on_runtime_ready: F,
) -> Result<RdpSetupResult, String>
where
    F: FnMut(&Result<String, String>),
{
    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|e| format!("Некорректный адрес RDP: {e}"))?;

    let deadline = Instant::now() + timeout;
    let stream = loop {
        match TcpStream::connect_timeout(&addr, Duration::from_millis(15)) {
            Ok(s) => break s,
            Err(err) => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "Не удалось подключиться к RDP движка LittleChrome на порту {port} за {}с: {err}",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    };

    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(12)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut writer = stream
        .try_clone()
        .map_err(|e| format!("Не удалось клонировать TCP-сокет: {e}"))?;
    let mut reader = BufReader::new(stream);

    // 1. Читаем приветственный пакет от root actor Firefox
    let _greeting = read_packet(&mut reader)?;

    let canonical = std::fs::canonicalize(addon_dir).unwrap_or_else(|_| addon_dir.to_path_buf());
    let addon_path = normalize_addon_path(&canonical);
    let script_opt = bootstrap_js.map(str::trim).filter(|s| !s.is_empty());

    // 2. Конвейерный старт: отправляем getRoot и getProcess(0) подряд без ожидания RTT
    send_packet(&mut writer, &json!({ "to": "root", "type": "getRoot" }))?;
    if script_opt.is_some() {
        send_packet(
            &mut writer,
            &json!({ "to": "root", "type": "getProcess", "id": 0 }),
        )?;
    }

    let mut addons_actor: Option<String> = None;
    let mut addon_install_sent = false;
    let mut addon_result: Option<Result<String, String>> = None;

    let mut proc_descriptor_actor: Option<String> = None;
    let mut console_actor: Option<String> = None;
    let mut eval_sent = false;
    let mut expected_result_id: Option<String> = None;
    let mut runtime_result: Option<Result<String, String>> = if script_opt.is_none() {
        let skipped = Ok("skipped".to_string());
        on_runtime_ready(&skipped);
        Some(skipped)
    } else {
        None
    };
    let mut runtime_notified = script_opt.is_none();

    for _ in 0..128 {
        if addon_result.is_some() && runtime_result.is_some() {
            break;
        }

        let msg = read_packet(&mut reader)?;
        let from = msg.get("from").and_then(|v| v.as_str());

        // Ответ на getRoot -> немедленно шлём installTemporaryAddon
        if addons_actor.is_none() {
            if let Some(actor) = msg.get("addonsActor").and_then(|v| v.as_str()) {
                let actor_str = actor.to_string();
                addons_actor = Some(actor_str.clone());
                if !addon_install_sent {
                    addon_install_sent = true;
                    send_packet(
                        &mut writer,
                        &json!({
                            "to": actor_str,
                            "type": "installTemporaryAddon",
                            "addonPath": addon_path
                        }),
                    )?;
                }
                continue;
            }
        }

        // Ответ на getProcess(0) -> немедленно шлём getTarget
        if script_opt.is_some() && proc_descriptor_actor.is_none() {
            if let Some(actor) = msg
                .get("processDescriptor")
                .and_then(|d| d.get("actor"))
                .and_then(|v| v.as_str())
                .or_else(|| {
                    if from == Some("root") {
                        msg.get("form")
                            .and_then(|f| f.get("actor"))
                            .and_then(|v| v.as_str())
                    } else {
                        None
                    }
                })
            {
                let actor_str = actor.to_string();
                proc_descriptor_actor = Some(actor_str.clone());
                send_packet(
                    &mut writer,
                    &json!({ "to": actor_str, "type": "getTarget" }),
                )?;
                continue;
            }
        }

        // Ответ на installTemporaryAddon
        if addon_result.is_none() && addon_install_sent {
            let from_addons = from.is_some() && from == addons_actor.as_deref();
            if let Some(addon) = msg.get("addon") {
                let id = addon
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("vault@littlechrome.local")
                    .to_string();
                addon_result = Some(Ok(id));
                continue;
            }
            if from_addons {
                if let Some(err) = msg.get("error").and_then(|v| v.as_str()) {
                    let detail = msg
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or(err);
                    addon_result = Some(Err(format!(
                        "Ошибка установки встроенного расширения LittleChrome: {detail}"
                    )));
                    continue;
                }
            }
        }

        // Ответ на getTarget -> немедленно шлём evaluateJSAsync(bootstrap_js)
        if script_opt.is_some() && console_actor.is_none() && proc_descriptor_actor.is_some() {
            let from_desc = from.is_some() && from == proc_descriptor_actor.as_deref();
            if let Some(actor) = msg
                .get("process")
                .and_then(|p| p.get("consoleActor"))
                .and_then(|v| v.as_str())
                .or_else(|| {
                    msg.get("form")
                        .and_then(|f| f.get("consoleActor"))
                        .and_then(|v| v.as_str())
                })
                .or_else(|| msg.get("consoleActor").and_then(|v| v.as_str()))
            {
                let actor_str = actor.to_string();
                console_actor = Some(actor_str.clone());
                if !eval_sent {
                    if let Some(js) = script_opt {
                        eval_sent = true;
                        send_packet(
                            &mut writer,
                            &json!({
                                "to": actor_str,
                                "type": "evaluateJSAsync",
                                "text": js
                            }),
                        )?;
                    }
                }
                continue;
            }
            if from_desc {
                if let Some(err) = msg.get("error").and_then(|v| v.as_str()) {
                    let res = Err(format!("getTarget ошибка: {err}"));
                    on_runtime_ready(&res);
                    runtime_notified = true;
                    runtime_result = Some(res);
                    continue;
                }
            }
        }

        // Ответ на evaluateJSAsync(bootstrap_js)
        if runtime_result.is_none() && eval_sent {
            let from_console = from.is_none() || from == console_actor.as_deref();
            if from_console {
                if let Some(err) = msg.get("error").and_then(|v| v.as_str()) {
                    let res = Err(format!("evaluateJSAsync ошибка: {err}"));
                    on_runtime_ready(&res);
                    runtime_notified = true;
                    runtime_result = Some(res);
                    continue;
                }
                if msg.get("type").and_then(|v| v.as_str()) == Some("evaluationResult") {
                    if let Some(ref want) = expected_result_id {
                        if msg.get("resultID").and_then(|v| v.as_str()) != Some(want.as_str()) {
                            continue;
                        }
                    }
                    let res = if msg.get("exception").map_or(false, |e| !e.is_null()) {
                        let exc_msg = msg
                            .get("exceptionMessage")
                            .and_then(|v| v.as_str())
                            .unwrap_or("JS exception");
                        Err(format!("Исключение в bootstrap JS: {exc_msg}"))
                    } else {
                        let val = msg
                            .get("result")
                            .and_then(|v| v.as_str())
                            .unwrap_or("ok")
                            .to_string();
                        Ok(val)
                    };
                    on_runtime_ready(&res);
                    runtime_notified = true;
                    runtime_result = Some(res);
                    continue;
                }
                if expected_result_id.is_none() {
                    if let Some(rid) = msg.get("resultID").and_then(|v| v.as_str()) {
                        expected_result_id = Some(rid.to_string());
                        continue;
                    }
                }
            }
        }

        // Ошибка от root actor (getRoot / getProcess)
        if from == Some("root") {
            if let Some(err) = msg.get("error").and_then(|v| v.as_str()) {
                if addons_actor.is_none() && addon_result.is_none() {
                    addon_result = Some(Err(format!("getRoot движка LittleChrome вернул ошибку: {err}")));
                } else if script_opt.is_some()
                    && proc_descriptor_actor.is_none()
                    && runtime_result.is_none()
                {
                    let res = Err(format!("getProcess(0) ошибка: {err}"));
                    on_runtime_ready(&res);
                    runtime_notified = true;
                    runtime_result = Some(res);
                }
            }
        }
    }

    let runtime_status = match runtime_result {
        Some(res) => res,
        None => {
            let err = Err("Не получен ответ evaluationResult от RDP движка LittleChrome".into());
            if !runtime_notified {
                on_runtime_ready(&err);
            }
            err
        }
    };

    // 3. Детерминированное закрытие DevToolsServer через 100мс сразу после завершения обоих шагов
    if close_rdp_after_init && runtime_status.is_ok() {
        if let Some(ref actor) = console_actor {
            if send_packet(
                &mut writer,
                &json!({
                    "to": actor,
                    "type": "evaluateJSAsync",
                    "text": "globalThis.__lcTeardownRdp?.()"
                }),
            )
            .is_ok()
            {
                let _ = reader
                    .get_ref()
                    .set_read_timeout(Some(Duration::from_millis(400)));
                for _ in 0..8 {
                    match read_packet(&mut reader) {
                        Ok(pkt) => {
                            if pkt.get("type").and_then(|v| v.as_str()) == Some("evaluationResult")
                                && pkt.get("from").and_then(|v| v.as_str()) == Some(actor.as_str())
                            {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    }

    let addon_id = match addon_result {
        Some(Ok(id)) => id,
        Some(Err(e)) => return Err(e),
        None => return Err("Не получен ответ installTemporaryAddon от RDP движка LittleChrome".into()),
    };

    Ok(RdpSetupResult {
        addon_id,
        runtime_status,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn test_encode_and_read_rdp_packet() {
        let pkt = json!({"to": "root", "type": "getRoot"});
        let wire = encode_packet(&pkt);
        assert!(wire.ends_with('}'));

        let mut reader = BufReader::new(Cursor::new(wire.into_bytes()));
        let decoded = read_packet(&mut reader).unwrap();
        assert_eq!(decoded["to"], "root");
        assert_eq!(decoded["type"], "getRoot");
    }

    #[test]
    fn test_normalize_windows_verbatim_path() {
        let p = Path::new(r"\\?\C:\Users\test\extension");
        assert_eq!(normalize_addon_path(p), r"C:\Users\test\extension");
    }

    #[test]
    fn test_pipelined_rdp_parallel_callback_and_teardown() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let server_events = Arc::clone(&events);

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);

            // Greeting
            send_packet(&mut writer, &json!({"from": "root", "applicationType": "browser"}))
                .unwrap();

            // Expect both getRoot and getProcess(0) pipelined back-to-back
            let p1 = read_packet(&mut reader).unwrap();
            let p2 = read_packet(&mut reader).unwrap();
            assert_eq!(p1["type"], "getRoot");
            assert_eq!(p2["type"], "getProcess");

            // Reply to both
            send_packet(&mut writer, &json!({"from": "root", "addonsActor": "addons1"})).unwrap();
            send_packet(
                &mut writer,
                &json!({"from": "root", "processDescriptor": {"actor": "proc0"}}),
            )
            .unwrap();

            // Read installTemporaryAddon and getTarget in either order
            let mut got_install = false;
            let mut got_target = false;
            for _ in 0..2 {
                let pkt = read_packet(&mut reader).unwrap();
                match pkt["type"].as_str() {
                    Some("installTemporaryAddon") => got_install = true,
                    Some("getTarget") => got_target = true,
                    other => panic!("unexpected packet: {other:?}"),
                }
            }
            assert!(got_install && got_target);

            // Reply to getTarget BEFORE finishing addon install -> tests pipelining & early callback!
            send_packet(
                &mut writer,
                &json!({"from": "proc0", "process": {"consoleActor": "console0"}}),
            )
            .unwrap();

            let eval_pkt = read_packet(&mut reader).unwrap();
            assert_eq!(eval_pkt["to"], "console0");
            assert_eq!(eval_pkt["type"], "evaluateJSAsync");
            assert_eq!(eval_pkt["text"], "bootstrap()");

            send_packet(&mut writer, &json!({"from": "console0", "resultID": "r1"})).unwrap();
            send_packet(
                &mut writer,
                &json!({
                    "from": "console0",
                    "type": "evaluationResult",
                    "resultID": "r1",
                    "result": "littlechrome_runtime_ok"
                }),
            )
            .unwrap();

            // Give client a moment to run on_runtime_ready before addon finishes
            std::thread::sleep(Duration::from_millis(25));
            server_events.lock().unwrap().push("before_addon_reply".into());
            send_packet(
                &mut writer,
                &json!({"from": "addons1", "addon": {"id": "vault@littlechrome.local"}}),
            )
            .unwrap();

            // Expect deterministic teardown evaluateJSAsync after both finish
            let teardown_pkt = read_packet(&mut reader).unwrap();
            assert_eq!(teardown_pkt["to"], "console0");
            assert_eq!(teardown_pkt["type"], "evaluateJSAsync");
            assert_eq!(teardown_pkt["text"], "globalThis.__lcTeardownRdp?.()");
            server_events.lock().unwrap().push("teardown_received".into());
            send_packet(
                &mut writer,
                &json!({
                    "from": "console0",
                    "type": "evaluationResult",
                    "resultID": "r2",
                    "result": "teardown_scheduled"
                }),
            )
            .unwrap();
        });

        let cb_events = Arc::clone(&events);
        let res = setup_browser_via_rdp(
            port,
            Path::new("."),
            Some("bootstrap()"),
            true,
            Duration::from_secs(5),
            move |rt| {
                cb_events
                    .lock()
                    .unwrap()
                    .push(format!("runtime_cb:{}", rt.as_deref().unwrap_or("err")));
            },
        )
        .unwrap();

        server.join().unwrap();
        assert_eq!(res.addon_id, "vault@littlechrome.local");
        assert_eq!(res.runtime_status.as_deref(), Ok("littlechrome_runtime_ok"));

        let log = events.lock().unwrap();
        assert_eq!(
            log.as_slice(),
            &[
                "runtime_cb:littlechrome_runtime_ok",
                "before_addon_reply",
                "teardown_received"
            ]
        );
    }
}
