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
    pub runtime_status: Result<String, String>,
}

/// Подключается к запущенному Firefox (`--start-debugger-server <port>`):
/// 1. Устанавливает расширение из `addon_dir` через `installTemporaryAddon`.
/// 2. Выполняет `bootstrap_js` в родительском процессе через `getProcess(0) -> getTarget -> evaluateJSAsync`
///    (глобальный ребрендинг всех настроек на LittleChrome + отображение ОЗУ вкладок при наведении).
pub fn setup_browser_via_rdp(
    port: u16,
    addon_dir: &Path,
    bootstrap_js: Option<&str>,
    timeout: Duration,
) -> Result<RdpSetupResult, String> {
    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|e| format!("Некорректный адрес RDP: {e}"))?;

    let deadline = Instant::now() + timeout;
    let stream = loop {
        match TcpStream::connect_timeout(&addr, Duration::from_millis(35)) {
            Ok(s) => break s,
            Err(err) => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "Не удалось подключиться к Firefox RDP на порту {port} за {}с: {err}",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(12));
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

    // 2. СНАЧАЛА выполняем parent-process bootstrap JS (мгновенно монтируем Chrome UI и #lc-memory-saver-btn!)
    let runtime_status = match bootstrap_js {
        Some(js) if !js.trim().is_empty() => evaluate_parent_js(&mut writer, &mut reader, js),
        _ => Ok("skipped".to_string()),
    };

    // 3. Затем запрашиваем root actors для получения addonsActor и устанавливаем расширение
    send_packet(&mut writer, &json!({ "to": "root", "type": "getRoot" }))?;

    let addons_actor = loop {
        let msg = read_packet(&mut reader)?;
        if let Some(actor) = msg.get("addonsActor").and_then(|v| v.as_str()) {
            break actor.to_string();
        }
        if let Some(err) = msg.get("error").and_then(|v| v.as_str()) {
            return Err(format!("Firefox getRoot вернул ошибку: {err}"));
        }
    };

    let canonical = std::fs::canonicalize(addon_dir).unwrap_or_else(|_| addon_dir.to_path_buf());
    let addon_path = normalize_addon_path(&canonical);

    send_packet(
        &mut writer,
        &json!({
            "to": addons_actor,
            "type": "installTemporaryAddon",
            "addonPath": addon_path
        }),
    )?;

    let addon_id = loop {
        let msg = read_packet(&mut reader)?;
        if let Some(addon) = msg.get("addon") {
            let id = addon
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("vault@littlechrome.local");
            break id.to_string();
        }
        if let Some(err) = msg.get("error").and_then(|v| v.as_str()) {
            let detail = msg
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or(err);
            return Err(format!("Ошибка установки расширения в Firefox: {detail}"));
        }
    };

    Ok(RdpSetupResult {
        addon_id,
        runtime_status,
    })
}

fn evaluate_parent_js(
    writer: &mut TcpStream,
    reader: &mut BufReader<TcpStream>,
    script: &str,
) -> Result<String, String> {
    // 4.1 Получаем ProcessDescriptor родительского процесса (id = 0)
    send_packet(
        writer,
        &json!({ "to": "root", "type": "getProcess", "id": 0 }),
    )?;

    let proc_descriptor_actor = loop {
        let msg = read_packet(reader)?;
        if let Some(actor) = msg
            .get("processDescriptor")
            .and_then(|d| d.get("actor"))
            .and_then(|v| v.as_str())
            .or_else(|| {
                msg.get("form")
                    .and_then(|f| f.get("actor"))
                    .and_then(|v| v.as_str())
            })
        {
            break actor.to_string();
        }
        if let Some(err) = msg.get("error").and_then(|v| v.as_str()) {
            return Err(format!("getProcess(0) ошибка: {err}"));
        }
    };

    // 4.2 Получаем target и consoleActor родительского процесса
    send_packet(
        writer,
        &json!({ "to": proc_descriptor_actor, "type": "getTarget" }),
    )?;

    let console_actor = loop {
        let msg = read_packet(reader)?;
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
            break actor.to_string();
        }
        if let Some(err) = msg.get("error").and_then(|v| v.as_str()) {
            return Err(format!("getTarget ошибка: {err}"));
        }
    };

    // 4.3 Выполняем bootstrap-скрипт в контексте родительского процесса
    send_packet(
        writer,
        &json!({
            "to": console_actor,
            "type": "evaluateJSAsync",
            "text": script
        }),
    )?;

    let mut expected_result_id: Option<String> = None;
    for _ in 0..32 {
        let msg = read_packet(reader)?;
        if let Some(err) = msg.get("error").and_then(|v| v.as_str()) {
            return Err(format!("evaluateJSAsync ошибка: {err}"));
        }
        if msg.get("type").and_then(|v| v.as_str()) == Some("evaluationResult") {
            if let Some(ref want) = expected_result_id {
                if msg.get("resultID").and_then(|v| v.as_str()) != Some(want.as_str()) {
                    continue;
                }
            }
            if let Some(exc) = msg.get("exception") {
                if !exc.is_null() {
                    let exc_msg = msg
                        .get("exceptionMessage")
                        .and_then(|v| v.as_str())
                        .unwrap_or("JS exception");
                    return Err(format!("Исключение в bootstrap JS: {exc_msg}"));
                }
            }
            let res = msg
                .get("result")
                .and_then(|v| v.as_str())
                .unwrap_or("ok")
                .to_string();
            return Ok(res);
        }
        if let Some(rid) = msg.get("resultID").and_then(|v| v.as_str()) {
            expected_result_id = Some(rid.to_string());
        }
    }

    Err("Не получен ответ evaluationResult от Firefox RDP".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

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
}
