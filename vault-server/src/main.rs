#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod db;
mod icon;
mod routes;
mod tor;

use axum::http::{header, Method};
use axum::response::{Html, IntoResponse};
use axum::routing::{get, post};
use axum::Router;
use db::Database;
use routes::AppState;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Notify;
use tower_http::cors::{Any, CorsLayer};

const WEB_INDEX: &str = include_str!("../web/index.html");
const WEB_STYLES: &str = include_str!("../web/styles.css");
const WEB_CRYPTO: &str = include_str!("../web/crypto.js");
const WEB_CSV: &str = include_str!("../web/csv.js");
const WEB_APP: &str = include_str!("../web/app.js");

async fn serve_index() -> impl IntoResponse {
    (
        [(header::CACHE_CONTROL, "no-cache")],
        Html(WEB_INDEX),
    )
}

async fn serve_css() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        WEB_STYLES,
    )
}

async fn serve_crypto_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "application/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        WEB_CRYPTO,
    )
}

async fn serve_csv_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "application/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        WEB_CSV,
    )
}

async fn serve_app_js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "application/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        WEB_APP,
    )
}

pub fn build_router(db: Database, theme_path: PathBuf) -> Router {
    build_router_with_governor(
        db,
        theme_path,
        engine::MemoryGovernor::new(),
        Arc::new(Notify::new()),
    )
}

pub fn build_router_with_governor(
    db: Database,
    theme_path: PathBuf,
    governor: engine::MemoryGovernor,
    governor_wake: Arc<Notify>,
) -> Router {
    let data_dir = theme_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("data"))
        .to_path_buf();
    let tor = tor::TorManager::new(data_dir);
    let (cmd_tx, cmd_rx) = tokio::sync::watch::channel(routes::BrowserCommand::default());
    build_router_full(db, theme_path, governor, governor_wake, tor, cmd_tx, cmd_rx)
}

pub fn build_router_full(
    db: Database,
    theme_path: PathBuf,
    governor: engine::MemoryGovernor,
    governor_wake: Arc<Notify>,
    tor: tor::TorManager,
    cmd_tx: tokio::sync::watch::Sender<routes::BrowserCommand>,
    cmd_rx: tokio::sync::watch::Receiver<routes::BrowserCommand>,
) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);

    let initial_theme = routes::load_theme_from_disk(&theme_path);
    let (theme_tx, _theme_rx) = tokio::sync::watch::channel(initial_theme);
    let session_path = theme_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("data"))
        .join("vault_session.bin");
    let state = AppState {
        db,
        theme_path,
        session_path,
        theme_tx,
        _theme_rx,
        cmd_tx,
        _cmd_rx: cmd_rx,
        governor,
        governor_wake,
        tor,
    };

    Router::new()
        .route("/", get(serve_index))
        .route("/tor", get(routes::tor_search_gateway))
        .route("/styles.css", get(serve_css))
        .route("/crypto.js", get(serve_crypto_js))
        .route("/csv.js", get(serve_csv_js))
        .route("/app.js", get(serve_app_js))
        .route("/api/health", get(routes::health))
        .route("/api/system/trim-memory", post(routes::trim_memory))
        .route("/api/system/memory-stats", post(routes::memory_stats))
        .route("/api/system/theme", get(routes::get_theme).post(routes::set_theme))
        .route("/api/system/theme/wait", get(routes::wait_theme))
        .route("/api/system/command", post(routes::post_system_command))
        .route("/api/system/command/wait", get(routes::wait_system_command))
        .route("/api/system/tor/status", get(routes::tor_status))
        .route("/api/system/tor/ensure", post(routes::tor_ensure))
        .route("/api/system/tor/stop", post(routes::tor_stop))
        .route(
            "/api/system/icon",
            get(routes::get_custom_icon).post(routes::set_custom_icon),
        )
        .route("/api/system/icon/reset", post(routes::reset_custom_icon))
        .route("/api/system/default-browser", get(routes::default_browser_status))
        .route(
            "/api/system/default-browser/open",
            post(routes::open_default_browser_settings),
        )
        .route("/api/system/cursor", get(routes::cursor_pos))
        .route("/api/engine/memory", get(routes::engine_memory))
        .route("/api/engine/purge", post(routes::engine_purge))
        .route("/api/engine/context", post(routes::engine_context))
        .route("/api/auth/register", post(routes::register))
        .route("/api/auth/login", post(routes::login))
        .route("/api/auth/logout", post(routes::logout))
        .route("/api/auth/me", get(routes::me))
        .route("/api/auth/has-users", get(routes::has_users))
        .route(
            "/api/auth/local-session",
            get(routes::get_local_session)
                .post(routes::save_local_session)
                .delete(routes::delete_local_session),
        )
        .route("/api/auth/change-password", post(routes::change_password))
        .route("/api/vault", get(routes::get_vault).put(routes::put_vault))
        .layer(cors)
        .with_state(state)
}

struct ServerConfig {
    bind: String,
    db_path: PathBuf,
    perf_log: Option<PathBuf>,
}

fn parse_args() -> ServerConfig {
    let mut bind =
        std::env::var("VAULT_BIND").unwrap_or_else(|_| "127.0.0.1:8765".to_string());
    let mut db_path = std::env::var("VAULT_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("data/vault.db"));
    let mut perf_log = std::env::var("LITTLECHROME_PERF_LOG")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => {
                if let Some(v) = args.next() {
                    bind = v;
                }
            }
            "--db" => {
                if let Some(v) = args.next() {
                    db_path = PathBuf::from(v);
                }
            }
            "--perf-log" => {
                if let Some(v) = args.next() {
                    if !v.trim().is_empty() {
                        perf_log = Some(PathBuf::from(v));
                    }
                }
            }
            "--help" | "-h" => {
                println!(
                    "LittleChrome Vault Server\n\nИспользование:\n  vault-server [--bind 127.0.0.1:8765] [--db data/vault.db] [--perf-log path.csv]"
                );
                std::process::exit(0);
            }
            _ => {}
        }
    }

    ServerConfig {
        bind,
        db_path,
        perf_log,
    }
}

/// Тестовый 250-мс логгер ОЗУ (Private WS по ролям) и ЦП (% как в Диспетчере задач).
/// Запускается ТОЛЬКО при явном `--perf-log <path>` или `LITTLECHROME_PERF_LOG` (0% нагрузки в проде).
fn spawn_test_perf_logger(governor: engine::MemoryGovernor, path: PathBuf) {
    use std::collections::HashMap;
    use std::io::Write;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&path)
    else {
        return;
    };
    let _ = writeln!(
        file,
        "ts_ms,elapsed_ms,total_priv_ws_mb,trimmable_mb,protected_mb,parent_mb,tab_mb,gpu_mb,utility_mb,gmp_mb,total_cpu_pct,parent_cpu_pct,tab_cpu_pct,gpu_cpu_pct,proc_count,parent_faults_s,tab_faults_s"
    );
    let _ = file.flush();

    let logical_cpus = std::thread::available_parallelism()
        .map(|n| n.get() as f64)
        .unwrap_or(1.0)
        .max(1.0);

    tokio::spawn(async move {
        let start = Instant::now();
        let mut prev_tick = Instant::now();
        let mut prev_cpu: HashMap<u32, u64> = HashMap::new();
        let mut prev_faults: HashMap<u32, u32> = HashMap::new();
        let mut interval = tokio::time::interval(Duration::from_millis(250));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            interval.tick().await;
            let gov = governor.clone();
            let now = Instant::now();
            let dt_secs = now.duration_since(prev_tick).as_secs_f64().max(0.05);
            let dt_100ns = (dt_secs * 10_000_000.0) * logical_cpus;
            prev_tick = now;

            let sample = tokio::task::spawn_blocking(move || {
                let snap = gov.scan_memory();
                let procs = snap.processes.as_deref().unwrap_or(&[]);
                let mut cpus: Vec<(u32, Option<u64>)> = Vec::with_capacity(procs.len());
                for p in procs {
                    #[cfg(windows)]
                    let ct = engine::read_process_cpu_time_100ns(p.pid);
                    #[cfg(not(windows))]
                    let ct = None;
                    cpus.push((p.pid, ct));
                }
                (snap, cpus)
            })
            .await;

            let Ok((snap, cpus)) = sample else {
                continue;
            };
            let procs = snap.processes.as_deref().unwrap_or(&[]);

            let mut parent_b = 0u64;
            let mut tab_b = 0u64;
            let mut gpu_b = 0u64;
            let mut utility_b = 0u64;
            let mut gmp_b = 0u64;
            let mut protected_b = 0u64;
            let mut trimmable_b = 0u64;

            let mut total_cpu_100ns = 0u64;
            let mut parent_cpu_100ns = 0u64;
            let mut tab_cpu_100ns = 0u64;
            let mut gpu_cpu_100ns = 0u64;
            let mut parent_faults = 0u64;
            let mut tab_faults = 0u64;

            let mut next_cpu: HashMap<u32, u64> = HashMap::with_capacity(cpus.len());
            let mut next_faults: HashMap<u32, u32> = HashMap::with_capacity(procs.len());

            for (idx, p) in procs.iter().enumerate() {
                let b = if p.private_ws_bytes > 0 {
                    p.private_ws_bytes
                } else {
                    p.ws_bytes
                };
                match p.role {
                    engine::ProcessRole::Parent | engine::ProcessRole::Launcher => {
                        parent_b += b;
                        trimmable_b += b;
                    }
                    engine::ProcessRole::Tab | engine::ProcessRole::Extension => {
                        tab_b += b;
                        trimmable_b += b;
                    }
                    engine::ProcessRole::Gpu => {
                        gpu_b += b;
                        trimmable_b += b;
                    }
                    engine::ProcessRole::Gmp => {
                        gmp_b += b;
                        protected_b += b;
                    }
                    engine::ProcessRole::Utility => {
                        utility_b += b;
                        if p.sub_role.as_deref().map(|s| s.contains("audio")).unwrap_or(false) {
                            protected_b += b;
                        } else {
                            trimmable_b += b;
                        }
                    }
                    _ => {
                        utility_b += b;
                        trimmable_b += b;
                    }
                }

                if let Some(&(_, Some(ct))) = cpus.get(idx) {
                    if let Some(&prev_ct) = prev_cpu.get(&p.pid) {
                        let d = ct.saturating_sub(prev_ct);
                        total_cpu_100ns = total_cpu_100ns.saturating_add(d);
                        match p.role {
                            engine::ProcessRole::Parent | engine::ProcessRole::Launcher => {
                                parent_cpu_100ns = parent_cpu_100ns.saturating_add(d);
                            }
                            engine::ProcessRole::Tab | engine::ProcessRole::Extension => {
                                tab_cpu_100ns = tab_cpu_100ns.saturating_add(d);
                            }
                            engine::ProcessRole::Gpu => {
                                gpu_cpu_100ns = gpu_cpu_100ns.saturating_add(d);
                            }
                            _ => {}
                        }
                    }
                    next_cpu.insert(p.pid, ct);
                }

                if let Some(&pf) = prev_faults.get(&p.pid) {
                    let df = p.page_fault_count.saturating_sub(pf) as u64;
                    match p.role {
                        engine::ProcessRole::Parent | engine::ProcessRole::Launcher => {
                            parent_faults = parent_faults.saturating_add(df);
                        }
                        engine::ProcessRole::Tab | engine::ProcessRole::Extension => {
                            tab_faults = tab_faults.saturating_add(df);
                        }
                        _ => {}
                    }
                }
                next_faults.insert(p.pid, p.page_fault_count);
            }

            prev_cpu = next_cpu;
            prev_faults = next_faults;

            let to_mb = |b: u64| b as f64 / (1024.0 * 1024.0);
            let to_pct = |d: u64| ((d as f64 / dt_100ns) * 100.0).clamp(0.0, 100.0);
            let ts_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let elapsed_ms = start.elapsed().as_millis();

            let _ = writeln!(
                file,
                "{},{},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{},{:.1},{:.1}",
                ts_ms,
                elapsed_ms,
                to_mb(snap.private_ws_bytes),
                to_mb(trimmable_b),
                to_mb(protected_b),
                to_mb(parent_b),
                to_mb(tab_b),
                to_mb(gpu_b),
                to_mb(utility_b),
                to_mb(gmp_b),
                to_pct(total_cpu_100ns),
                to_pct(parent_cpu_100ns),
                to_pct(tab_cpu_100ns),
                to_pct(gpu_cpu_100ns),
                snap.process_count,
                parent_faults as f64 / dt_secs,
                tab_faults as f64 / dt_secs,
            );
            let _ = file.flush();
        }
    });
}

fn main() {
    // Компактный пул Tokio: 2 рабочих потока и максимум 4 blocking-потока (вместо 12–16+ по числу ядер)
    // ради минимального Private WS самого vault-server.exe (< 3 МБ).
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .thread_keep_alive(std::time::Duration::from_secs(10))
        .enable_all()
        .build()
        .expect("Не удалось инициализировать Tokio runtime");
    runtime.block_on(async_main());
}

async fn async_main() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(exe.with_extension("exe.old"));
    }

    let cfg = parse_args();
    let db = Database::open(&cfg.db_path).expect("Не удалось открыть SQLite базу хранилища");
    let trim_db = db.clone();
    let data_dir = cfg
        .db_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("data"))
        .to_path_buf();
    let theme_path = data_dir.join("theme.json");
    let governor = engine::MemoryGovernor::new();
    let governor_wake = Arc::new(Notify::new());
    let tor = tor::TorManager::new(data_dir);
    let tor_shutdown = tor.clone();
    let (cmd_tx, cmd_rx) = tokio::sync::watch::channel(routes::BrowserCommand::default());
    let gov_cmd_tx = cmd_tx.clone();
    let app = build_router_full(
        db,
        theme_path,
        governor.clone(),
        governor_wake.clone(),
        tor,
        cmd_tx,
        cmd_rx,
    );

    if let Some(perf_log_path) = cfg.perf_log.clone() {
        println!(
            "[vault-server] Тестовый 250-мс логгер ОЗУ/ЦП активен: {}",
            perf_log_path.display()
        );
        spawn_test_perf_logger(governor.clone(), perf_log_path);
    }

    let addr: SocketAddr = cfg
        .bind
        .parse()
        .expect("Некорректный адрес --bind (ожидается host:port)");
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("Не удалось занять порт для vault-server");

    println!("[vault-server] LittleChrome Менеджер паролей запущен: http://{addr}");
    println!("[vault-server] База данных: {}", cfg.db_path.display());

    // Немедленный мягкий самосброс после инициализации SQLite/роутера + периодический каждые 30с
    // (удерживает vault-server.exe < 3 МБ Private WS даже в простое или при перетаскивании вкладок).
    trim_db.shrink_memory();
    let _ = engine::trim_current_process_working_set();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let db_boot = trim_db.clone();
        let _ = tokio::task::spawn_blocking(move || {
            db_boot.shrink_memory();
            let _ = engine::trim_current_process_working_set();
        })
        .await;

        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            interval.tick().await;
            let db_tick = trim_db.clone();
            let _ = tokio::task::spawn_blocking(move || {
                db_tick.shrink_memory();
                let _ = engine::trim_current_process_working_set();
            })
            .await;
        }
    });

    // Адаптивный фоновый Rust-губернатор памяти Gecko (`littlechrome-engine`):
    // в покое тикает каждые 3с, при > 125 МБ каждые 500 мс, при разворачивании из трея — каждые 250 мс
    // с мгновенным пробуждением по Notify (удерживает Spotify <= 150 МБ даже в первую секунду после трея).
    tokio::spawn(async move {
        loop {
            let wait = governor.recommended_tick_interval();
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = governor_wake.notified() => {}
            }
            let gov = governor.clone();
            if let Ok(report) = tokio::task::spawn_blocking(move || gov.tick()).await {
                if report.request_soft_gc {
                    gov_cmd_tx.send_modify(|cmd| {
                        cmd.seq = cmd.seq.saturating_add(1);
                        cmd.action = "soft_gc".to_string();
                        cmd.arg.clear();
                    });
                }
            }
        }
    });

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("Ошибка сервера");
    tor_shutdown.shutdown();
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    println!("[vault-server] Завершение работы...");
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_register_login_and_vault_sync() {
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, std::env::temp_dir().join("lc_test_theme.json"));

        // 1. Register
        let reg_body = serde_json::json!({
            "email": "Test@Example.com",
            "auth_hash": "0123456789abcdef0123456789abcdef",
            "initial_iv": "AAAAAAAAAAAAAAAA",
            "initial_ciphertext": "Y2lwaGVydGV4dF92MQ=="
        });
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/register")
                    .header("content-type", "application/json")
                    .body(Body::from(reg_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let auth_json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let token = auth_json["token"].as_str().unwrap().to_string();
        assert_eq!(auth_json["email"], "test@example.com");

        // 2. Get initial vault
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/vault")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let vault_json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(vault_json["version"], 1);

        // 3. Update vault (version 1 -> 2)
        let put_body = serde_json::json!({
            "expected_version": 1,
            "iv": "BBBBBBBBBBBBBBBB",
            "ciphertext": "Y2lwaGVydGV4dF92Mg=="
        });
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/vault")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(put_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // 4. Stale update should trigger 409 Conflict
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/vault")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(put_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);

        // 5. Wrong password login fails
        let bad_login = serde_json::json!({
            "email": "test@example.com",
            "auth_hash": "wrong_secret_hash_value_123456"
        });
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(bad_login.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_system_cursor_endpoint() {
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, std::env::temp_dir().join("lc_test_theme_cursor.json"));
        let resp = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/cursor")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(json["ok"].is_boolean());
        assert!(json["x"].is_i64());
        assert!(json["y"].is_i64());
        assert!(json["lmb"].is_boolean());
        #[cfg(target_os = "windows")]
        assert_eq!(json["ok"], true);
    }

    #[tokio::test]
    async fn test_rust_gecko_memory_engine() {
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, std::env::temp_dir().join("lc_test_theme_engine.json"));

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/engine/memory")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["engine"], "littlechrome-rust-engine");
        assert!(json["private_ws_bytes"].is_u64());
        assert!(json["working_set_bytes"].is_u64());
        assert!(json["commit_bytes"].is_u64());
        assert!(json["processes"].is_array());

        // Summary mode omits the `processes` array for lightweight toolbar polling
        let sum_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/engine/memory?summary=1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sum_resp.status(), StatusCode::OK);
        let sum_bytes = axum::body::to_bytes(sum_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let sum_json: serde_json::Value = serde_json::from_slice(&sum_bytes).unwrap();
        assert_eq!(sum_json["engine"], "littlechrome-rust-engine");
        assert!(sum_json.get("processes").is_none());

        // `post_load` purge mode accepted cleanly
        let purge_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/engine/purge")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"mode":"post_load","exclude_pids":[]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(purge_resp.status(), StatusCode::OK);
        let purge_bytes = axum::body::to_bytes(purge_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let purge_json: serde_json::Value = serde_json::from_slice(&purge_bytes).unwrap();
        assert_eq!(purge_json["ok"], true);

        let ctx_body = serde_json::json!({
            "parent_pid": 1234,
            "active_tab_pid": 5678,
            "audible_pids": [5678],
            "dragging": false,
            "focused": true
        });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/engine/context")
                    .header("content-type", "application/json")
                    .body(Body::from(ctx_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let ctx_json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(ctx_json["ok"], true);
    }

    #[tokio::test]
    async fn test_tor_status_returns_explicit_utf8_json_headers() {
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, std::env::temp_dir().join("lc_test_theme_tor.json"));
        let resp = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/tor/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/json; charset=utf-8")
        );
        assert_eq!(
            resp.headers().get_all(header::CONTENT_TYPE).iter().count(),
            1
        );
        assert_eq!(
            resp.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let text = std::str::from_utf8(&bytes).expect("response must be valid UTF-8");
        let json: serde_json::Value = serde_json::from_str(text).expect("valid JSON");
        assert!(json["message"].is_string());
    }

    #[tokio::test]
    async fn test_default_browser_status_returns_utf8_json() {
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, std::env::temp_dir().join("lc_test_default_browser.json"));
        let resp = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/default-browser")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/json; charset=utf-8")
        );
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["ok"], true);
        assert!(json["is_default"].is_boolean());
        assert!(json["http_prog_id"].is_string());
        assert!(json["https_prog_id"].is_string());
    }

    #[tokio::test]
    async fn test_custom_icon_get_and_tor_stop_endpoints() {
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, std::env::temp_dir().join("lc_test_icon_tor.json"));

        let icon_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/icon")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(icon_resp.status(), StatusCode::OK);
        let icon_bytes = axum::body::to_bytes(icon_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let icon_json: serde_json::Value = serde_json::from_slice(&icon_bytes).unwrap();
        assert_eq!(icon_json["ok"], true);
        assert!(icon_json["icon_id"].is_string());

        let tor_stop_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/system/tor/stop")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tor_stop_resp.status(), StatusCode::OK);
        let stop_bytes = axum::body::to_bytes(tor_stop_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let stop_json: serde_json::Value = serde_json::from_slice(&stop_bytes).unwrap();
        assert_eq!(stop_json["running"], false);
    }
}
