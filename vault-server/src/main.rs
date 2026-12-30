#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod db;
mod icon;
mod routes;
mod tor;
mod updater;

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
    let autoclean_path = if theme_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case("theme.json"))
        .unwrap_or(false)
    {
        data_dir.join("autoclean.json")
    } else {
        theme_path.with_extension("autoclean.json")
    };
    let autoclean = Arc::new(std::sync::Mutex::new(routes::AutoCleanRuntimeState::load(
        autoclean_path,
    )));
    let autoclean_wake = Arc::new(Notify::new());
    let translator = Arc::new(engine::translator::TranslateEngine::default());
    let tor = tor::TorManager::new(data_dir);
    let cmd_queue = routes::BrowserCommandQueue::new();
    build_router_full(
        db,
        theme_path,
        governor,
        governor_wake,
        tor,
        cmd_queue,
        autoclean,
        autoclean_wake,
        translator,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_router_full(
    db: Database,
    theme_path: PathBuf,
    governor: engine::MemoryGovernor,
    governor_wake: Arc<Notify>,
    tor: tor::TorManager,
    cmd_queue: routes::BrowserCommandQueue,
    autoclean: Arc<std::sync::Mutex<routes::AutoCleanRuntimeState>>,
    autoclean_wake: Arc<Notify>,
    translator: Arc<engine::translator::TranslateEngine>,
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
        cmd_queue,
        governor,
        governor_wake,
        last_monitor_hz: Arc::new(std::sync::atomic::AtomicU32::new(60)),
        monitor_hz_cache: Arc::new(std::sync::Mutex::new(routes::MonitorHzCache::default())),
        tor,
        updater: updater::UpdateManager::new(),
        autoclean,
        autoclean_wake,
        translator,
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
            "/api/system/tor/bridges",
            get(routes::tor_get_bridges).post(routes::tor_set_bridges),
        )
        .route("/api/system/update/check", get(routes::update_check))
        .route("/api/system/update/install", post(routes::update_install))
        .route("/api/system/update/status", get(routes::update_status))
        .route(
            "/api/system/icon",
            get(routes::get_custom_icon).post(routes::set_custom_icon),
        )
        .route("/api/system/icon/reset", post(routes::reset_custom_icon))
        .route("/api/system/icon/presets", get(routes::get_icon_presets))
        .route("/api/system/icon/preset", post(routes::set_icon_preset))
        .route("/api/system/default-browser", get(routes::default_browser_status))
        .route(
            "/api/system/default-browser/open",
            post(routes::open_default_browser_settings),
        )
        .route("/api/system/cursor", get(routes::cursor_pos))
        .route("/api/system/display-hz", get(routes::system_display_hz))
        .route("/api/engine/memory", get(routes::engine_memory))
        .route("/api/engine/status", get(routes::engine_status))
        .route("/api/engine/purge", post(routes::engine_purge))
        .route("/api/engine/resume", post(routes::engine_resume))
        .route("/api/engine/context", post(routes::engine_context))
        .route(
            "/api/engine/autoclean",
            get(routes::get_autoclean).post(routes::set_autoclean),
        )
        .route("/api/translate/plan", post(routes::translate_plan))
        .route("/api/translate/commit", post(routes::translate_commit))
        .route(
            "/api/translate/parse-clients5",
            post(routes::translate_parse_clients5),
        )
        .route("/api/translate/stats", get(routes::translate_stats))
        .route("/api/translate/clear", post(routes::translate_clear))
        .route("/api/vault/csv/parse", post(routes::vault_csv_parse))
        .route("/api/vault/csv/export", post(routes::vault_csv_export))
        .route("/api/vault/domain/match", post(routes::vault_domain_match))
        .route("/api/vault/crypto/derive", post(routes::vault_crypto_derive))
        .route("/api/vault/crypto/encrypt", post(routes::vault_crypto_encrypt))
        .route("/api/vault/crypto/decrypt", post(routes::vault_crypto_decrypt))
        .route("/api/vault/crypto/merge", post(routes::vault_crypto_merge))
        .route(
            "/api/vault/crypto/generate",
            post(routes::vault_crypto_generate),
        )
        .route(
            "/api/vault/crypto/strength",
            post(routes::vault_crypto_strength),
        )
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
        "ts_ms,elapsed_ms,total_priv_ws_mb,trimmable_mb,protected_mb,parent_mb,tab_mb,gpu_mb,utility_mb,gmp_mb,total_cpu_pct,parent_cpu_pct,tab_cpu_pct,gpu_cpu_pct,proc_count,parent_faults_s,tab_faults_s,cpu_cap_pct"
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
                let status = gov.status();
                (snap, status)
            })
            .await;

            let Ok((snap, status)) = sample else {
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

            let mut next_cpu: HashMap<u32, u64> = HashMap::with_capacity(procs.len());
            let mut next_faults: HashMap<u32, u32> = HashMap::with_capacity(procs.len());

            for p in procs.iter() {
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
                        if engine::is_audio_or_media_utility(p.sub_role.as_deref()) {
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

                if p.cpu_time_100ns > 0 {
                    let ct = p.cpu_time_100ns;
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
                "{},{},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{},{:.1},{:.1},{:.2}",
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
                if status.cpu_cap_active { status.cpu_cap_rate_pct } else { 0.0 },
            );
            let _ = file.flush();
        }
    });
}

#[cfg(target_os = "windows")]
fn set_process_app_user_model_id(app_id: &str) {
    #[link(name = "shell32")]
    extern "system" {
        fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
    }
    let mut wide: Vec<u16> = app_id.encode_utf16().collect();
    wide.push(0);
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(wide.as_ptr());
    }
}

#[cfg(not(target_os = "windows"))]
fn set_process_app_user_model_id(_app_id: &str) {}

fn main() {
    set_process_app_user_model_id("LittleChrome.Browser");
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

async fn wait_governor_tick_or_wake(
    _governor: &engine::MemoryGovernor,
    governor_wake: &Notify,
    wait: std::time::Duration,
) {
    tokio::select! {
        _ = tokio::time::sleep(wait) => {}
        _ = governor_wake.notified() => {}
    }
}

fn dispatch_governor_report_commands(
    report: &engine::TickReport,
    cmd_queue: &routes::BrowserCommandQueue,
) {
    if let Some(fps) = report.target_fps_change {
        cmd_queue.push("set_fps", fps.to_string());
    }
    if report.request_soft_gc {
        cmd_queue.push("soft_gc", "");
    }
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
    let autoclean_path = data_dir.join("autoclean.json");
    let governor = engine::MemoryGovernor::new();
    let governor_shutdown = governor.clone();
    let governor_wake = Arc::new(Notify::new());
    let autoclean = Arc::new(std::sync::Mutex::new(routes::AutoCleanRuntimeState::load(
        autoclean_path,
    )));
    let autoclean_wake = Arc::new(Notify::new());
    let translator = Arc::new(engine::translator::TranslateEngine::default());
    let tor = tor::TorManager::new(data_dir);
    let tor_shutdown = tor.clone();
    let cmd_queue = routes::BrowserCommandQueue::new();
    let gov_cmd_queue = cmd_queue.clone();
    let autoclean_cmd_queue = cmd_queue.clone();
    let app = build_router_full(
        db,
        theme_path,
        governor.clone(),
        governor_wake.clone(),
        tor,
        cmd_queue,
        autoclean.clone(),
        autoclean_wake.clone(),
        translator,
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

    // Однократный мягкий самосброс после инициализации SQLite/роутера (t=0);
    // дальнейший редкий контроль (> 12 МБ раз в 300с) выполняет MemoryGovernor без само-рефолтов.
    trim_db.shrink_memory();
    let _ = engine::trim_current_process_working_set();

    // Адаптивный фоновый Rust-губернатор памяти Gecko (`littlechrome-engine`):
    // в первые 2с старта тикает каждые 250 мс (перехват спавна Parent/GPU/TAB/RDD без лишнего ЦП на опросе),
    // затем переходит на recommended_tick_interval() и мгновенно пробуждается по Notify при событиях окна.
    tokio::spawn(async move {
        let mut last_logged_cpu_cap_pct: f64 = -1.0;
        let mut startup_fast_ticks: u8 = 0;
        loop {
            let wait = if startup_fast_ticks < 16 {
                startup_fast_ticks += 1;
                std::time::Duration::from_millis(125)
            } else {
                governor.recommended_tick_interval()
            };
            wait_governor_tick_or_wake(&governor, &governor_wake, wait).await;
            let gov = governor.clone();
            if let Ok(report) = tokio::task::spawn_blocking(move || gov.tick()).await {
                if report.cpu_cap_active
                    && (report.cpu_cap_rate_pct - last_logged_cpu_cap_pct).abs() > 0.005
                {
                    last_logged_cpu_cap_pct = report.cpu_cap_rate_pct;
                    println!(
                        "[vault-server] cpu_cap_rate -> {:.2}%",
                        report.cpu_cap_rate_pct
                    );
                }
                dispatch_governor_report_commands(&report, &gov_cmd_queue);
            }
        }
    });

    // Фоновый Rust-планировщик авто-очистки ОЗУ (0% ЦП в выключенном состоянии — спит на Notify).
    tokio::spawn(async move {
        loop {
            let wait_ms: Option<u64> = {
                let mut guard = match autoclean.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                if !guard.config.enabled {
                    None
                } else {
                    let now = routes::now_epoch_ms();
                    if guard.next_run_ms == 0 {
                        guard.next_run_ms = now
                            .saturating_add(guard.config.interval_seconds.saturating_mul(1000));
                    }
                    Some(guard.next_run_ms.saturating_sub(now))
                }
            };

            match wait_ms {
                None => {
                    autoclean_wake.notified().await;
                }
                Some(0) => {
                    let mut guard = match autoclean.lock() {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                    if guard.config.enabled {
                        let now = routes::now_epoch_ms();
                        guard.next_run_ms = now
                            .saturating_add(guard.config.interval_seconds.saturating_mul(1000));
                        autoclean_cmd_queue.push("auto_clean", "");
                    }
                }
                Some(ms) => {
                    tokio::select! {
                        _ = tokio::time::sleep(std::time::Duration::from_millis(ms)) => {}
                        _ = autoclean_wake.notified() => {}
                    }
                }
            }
        }
    });

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(governor_shutdown.clone()))
        .await
        .expect("Ошибка сервера");
    let _ = governor_shutdown.resume_all_suspended_processes_for_restore(true);
    tor_shutdown.shutdown();
}

async fn shutdown_signal(governor: engine::MemoryGovernor) {
    let _ = tokio::signal::ctrl_c().await;
    let _ = governor.resume_all_suspended_processes_for_restore(true);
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

    #[tokio::test]
    async fn test_icon_presets_endpoint_returns_six_presets_and_png_data_urls() {
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, std::env::temp_dir().join("lc_test_icon_presets.json"));

        let resp = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/icon/presets")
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
            resp.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 512)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["ok"], true);
        let presets = json["presets"].as_array().expect("presets array");
        assert_eq!(presets.len(), 6);
        assert_eq!(presets[0]["id"], "default");
        assert_eq!(presets[0]["is_default"], true);
        assert!(presets[0]["preview_data_url"].is_null());

        for preset in &presets[1..] {
            let url = preset["preview_data_url"]
                .as_str()
                .expect("non-default preset must have preview_data_url");
            assert!(url.starts_with("data:image/png;base64,"));
            let png_bytes = icon::decode_base64(url).expect("valid base64 PNG");
            assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
    }

    #[tokio::test]
    async fn test_autoclean_get_and_post_clamping_and_ru_formatting() {
        let db = Database::open_in_memory().unwrap();
        let unique = uuid::Uuid::new_v4();
        let theme_path = std::env::temp_dir().join(format!("lc_test_autoclean_{unique}.json"));
        let ac_path = theme_path.with_extension("autoclean.json");
        let app = build_router(db, theme_path);

        // Initial GET: disabled, default 600s -> "10 мин"
        let get_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/engine/autoclean")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let get_bytes = axum::body::to_bytes(get_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let initial: serde_json::Value = serde_json::from_slice(&get_bytes).unwrap();
        assert_eq!(initial["enabled"], false);
        assert_eq!(initial["interval_seconds"], 600);
        assert_eq!(initial["formatted_interval"], "10 мин");

        // POST with below-min interval (2s -> clamped to 5s) + enabled=true
        let post_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/engine/autoclean")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "enabled": true,
                            "interval_seconds": 2,
                            "last_summary": "Очищено 84 МБ"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(post_resp.status(), StatusCode::OK);
        let post_bytes = axum::body::to_bytes(post_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let updated: serde_json::Value = serde_json::from_slice(&post_bytes).unwrap();
        assert_eq!(updated["enabled"], true);
        assert_eq!(updated["interval_seconds"], 5);
        assert_eq!(updated["formatted_interval"], "5 сек");
        assert_eq!(updated["last_summary"], "Очищено 84 МБ");
        assert!(updated["next_run_ms"].as_u64().unwrap() > 0);
        assert!(updated["remaining_secs"].as_u64().unwrap() >= 1);
        assert!(!updated["formatted_remaining"].as_str().unwrap().is_empty());

        // POST with above-max interval (999999s -> clamped to 86400s -> "24 ч")
        let max_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/engine/autoclean")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "enabled": false,
                            "interval_seconds": 999999
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(max_resp.status(), StatusCode::OK);
        let max_bytes = axum::body::to_bytes(max_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let max_json: serde_json::Value = serde_json::from_slice(&max_bytes).unwrap();
        assert_eq!(max_json["enabled"], false);
        assert_eq!(max_json["interval_seconds"], 86400);
        assert_eq!(max_json["formatted_interval"], "24 ч");
        assert_eq!(max_json["next_run_ms"], 0);

        let _ = std::fs::remove_file(ac_path);
    }

    #[tokio::test]
    async fn test_translate_plan_commit_and_stats_flow() {
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, std::env::temp_dir().join("lc_test_translate.json"));

        // 1. Plan on cold cache -> all misses, deduplicated "Hello" -> indices [0, 2]
        let plan1_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/translate/plan")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "texts": ["Hello", "World", "Hello"],
                            "target_lang": "ru"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(plan1_resp.status(), StatusCode::OK);
        let plan1_bytes = axum::body::to_bytes(plan1_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let plan1: serde_json::Value = serde_json::from_slice(&plan1_bytes).unwrap();
        assert_eq!(plan1["ok"], true);
        assert_eq!(plan1["resolved"], serde_json::json!([null, null, null]));
        assert_eq!(plan1["chunks"].as_array().unwrap().len(), 1);
        assert_eq!(plan1["chunks"][0].as_array().unwrap().len(), 2);
        assert_eq!(plan1["chunks"][0][0]["text"], "Hello");
        assert_eq!(plan1["chunks"][0][0]["indices"], serde_json::json!([0, 2]));

        // 2. Commit translated pairs
        let commit_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/translate/commit")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "target_lang": "ru",
                            "pairs": [["Hello", "Привет"], ["World", "Мир"]]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(commit_resp.status(), StatusCode::OK);
        let commit_bytes = axum::body::to_bytes(commit_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let commit_json: serde_json::Value = serde_json::from_slice(&commit_bytes).unwrap();
        assert_eq!(commit_json["ok"], true);
        assert_eq!(commit_json["cached"], 2);

        // 3. Re-plan same texts -> 100% cache hits, 0 chunks!
        let plan2_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/translate/plan")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "texts": ["Hello", "World", "Hello"],
                            "target_lang": "ru"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(plan2_resp.status(), StatusCode::OK);
        let plan2_bytes = axum::body::to_bytes(plan2_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let plan2: serde_json::Value = serde_json::from_slice(&plan2_bytes).unwrap();
        assert_eq!(
            plan2["resolved"],
            serde_json::json!(["Привет", "Мир", "Привет"])
        );
        assert_eq!(plan2["chunks"].as_array().unwrap().len(), 0);

        // 4. Stats reflect entries, hits, misses
        let stats_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/translate/stats")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stats_resp.status(), StatusCode::OK);
        let stats_bytes = axum::body::to_bytes(stats_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let stats: serde_json::Value = serde_json::from_slice(&stats_bytes).unwrap();
        assert_eq!(stats["ok"], true);
        assert_eq!(stats["entries"], 2);
        assert_eq!(stats["max_entries"], 6000);
        assert_eq!(stats["hits"], 3);
        assert_eq!(stats["misses"], 3);

        // 5. Clear resets entries
        let clear_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/translate/clear")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(clear_resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_vault_csv_parse_and_export_roundtrip() {
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, std::env::temp_dir().join("lc_test_csv.json"));

        let sample_csv = "name,url,username,password,note\r\n\
            GitHub,https://github.com/login,alice,\"p@ss,with\"\"quotes\"\"\",\"Line 1\nLine 2\"\r\n";

        let parse_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/vault/csv/parse")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({ "text": sample_csv }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(parse_resp.status(), StatusCode::OK);
        let parse_bytes = axum::body::to_bytes(parse_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&parse_bytes).unwrap();
        assert_eq!(parsed["ok"], true);
        let items = parsed["items"].as_array().expect("items array");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["name"], "GitHub");
        assert_eq!(items[0]["password"], "p@ss,with\"quotes\"");
        assert_eq!(items[0]["note"], "Line 1\nLine 2");

        // Export back to CSV
        let export_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/vault/csv/export")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({ "items": items }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(export_resp.status(), StatusCode::OK);
        let export_bytes = axum::body::to_bytes(export_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let exported: serde_json::Value = serde_json::from_slice(&export_bytes).unwrap();
        assert_eq!(exported["ok"], true);
        let csv_out = exported["csv"].as_str().unwrap();
        assert!(csv_out.starts_with("name,url,username,password,note\r\n"));
        assert!(csv_out.contains("GitHub"));

        // Invalid CSV returns 400 with Russian error message
        let bad_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/vault/csv/parse")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({ "text": "foo,bar\n1,2\n" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_vault_crypto_derive_encrypt_decrypt_roundtrip_and_loopback_guard() {
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, std::env::temp_dir().join("lc_test_crypto.json"));

        // 1. Non-loopback Host must be rejected with 403 Forbidden
        let forbidden_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/vault/crypto/strength")
                    .header("host", "evil.example.com:8765")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({ "password": "TestPassword123!" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forbidden_resp.status(), StatusCode::FORBIDDEN);

        // 2. Derive keys on loopback Host
        let derive_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/vault/crypto/derive")
                    .header("host", "127.0.0.1:8765")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "email": "Alice@LittleChrome.app",
                            "master_password": "MasterPass#2026"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(derive_resp.status(), StatusCode::OK);
        let derive_bytes = axum::body::to_bytes(derive_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let derived: serde_json::Value = serde_json::from_slice(&derive_bytes).unwrap();
        assert_eq!(derived["ok"], true);
        let key_b64 = derived["encryption_key_b64"].as_str().unwrap().to_string();
        assert!(!key_b64.is_empty());
        assert!(!derived["auth_hash"].as_str().unwrap().is_empty());

        // 3. Encrypt plaintext vault JSON
        let payload = r#"{"schema":1,"items":[{"id":"1","name":"Example"}],"neverSave":[]}"#;
        let enc_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/vault/crypto/encrypt")
                    .header("host", "localhost:8765")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "encryption_key_b64": key_b64,
                            "plaintext_json": payload
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(enc_resp.status(), StatusCode::OK);
        let enc_bytes = axum::body::to_bytes(enc_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let enc: serde_json::Value = serde_json::from_slice(&enc_bytes).unwrap();
        assert_eq!(enc["ok"], true);
        let iv = enc["iv"].as_str().unwrap().to_string();
        let ciphertext = enc["ciphertext"].as_str().unwrap().to_string();

        // 4. Decrypt back to exact plaintext
        let dec_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/vault/crypto/decrypt")
                    .header("host", "[::1]:8765")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "encryption_key_b64": key_b64,
                            "iv": iv,
                            "ciphertext": ciphertext
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(dec_resp.status(), StatusCode::OK);
        let dec_bytes = axum::body::to_bytes(dec_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let dec: serde_json::Value = serde_json::from_slice(&dec_bytes).unwrap();
        assert_eq!(dec["ok"], true);
        assert_eq!(dec["plaintext_json"], payload);

        // 5. Generate + Strength sanity check
        let gen_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/vault/crypto/generate")
                    .header("host", "127.0.0.1:8765")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "length": 20,
                            "upper": true,
                            "lower": true,
                            "digits": true,
                            "symbols": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(gen_resp.status(), StatusCode::OK);
        let gen_bytes = axum::body::to_bytes(gen_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let gen_json: serde_json::Value = serde_json::from_slice(&gen_bytes).unwrap();
        assert_eq!(gen_json["ok"], true);
        assert_eq!(gen_json["password"].as_str().unwrap().len(), 20);
    }

    #[tokio::test]
    async fn test_tor_bridges_and_updater_status_routes() {
        let tmp = std::env::temp_dir().join(format!("lc_routes_tor_upd_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, tmp.join("theme.json"));

        // 1. GET /api/system/tor/bridges default auto mode + @GetBridgesBot hint
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/tor/bridges")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        let j: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(j["ok"], true);
        assert_eq!(j["active_count"], 0);
        assert_eq!(j["mode"], "auto");
        assert_eq!(j["hint_bot"], "@GetBridgesBot");

        // 2. POST /api/system/tor/bridges with valid obfs4 bridge
        let post_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/system/tor/bridges")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "bridges": "Bridge obfs4 37.218.245.14:38224 D9A82D2F9C2F65A18407B1D2B764F130847F8B5D cert=abc iat-mode=0"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(post_resp.status(), StatusCode::OK);
        let pbytes = axum::body::to_bytes(post_resp.into_body(), 64 * 1024).await.unwrap();
        let pj: serde_json::Value = serde_json::from_slice(&pbytes).unwrap();
        assert_eq!(pj["ok"], true);
        assert_eq!(pj["active_count"], 1);
        assert_eq!(pj["mode"], "custom");
        assert_eq!(pj["status"]["custom_bridges_count"], 1);

        // 3. POST /api/system/tor/bridges with invalid direct line -> 400
        let bad_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/system/tor/bridges")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::json!({ "bridges": "direct" }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        // 4. GET /api/system/update/status -> idle
        let upd_resp = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/update/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(upd_resp.status(), StatusCode::OK);
        let ubytes = axum::body::to_bytes(upd_resp.into_body(), 64 * 1024).await.unwrap();
        let uj: serde_json::Value = serde_json::from_slice(&ubytes).unwrap();
        assert_eq!(uj["ok"], true);
        assert_eq!(uj["status"], "idle");
        assert_eq!(uj["progress_pct"], 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn test_engine_status_and_context_input_lift_wake_contract() {
        let db = Database::open_in_memory().unwrap();
        let governor = engine::MemoryGovernor::new();
        let governor_wake = Arc::new(Notify::new());
        let app = build_router_with_governor(
            db,
            std::env::temp_dir().join("lc_test_engine_status_ctx.json"),
            governor.clone(),
            governor_wake.clone(),
        );

        // 1. GET /api/engine/status returns valid governor status JSON with no-store
        let status_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/engine/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(status_resp.status(), StatusCode::OK);
        assert_eq!(
            status_resp
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let status_bytes = axum::body::to_bytes(status_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let status_json: serde_json::Value = serde_json::from_slice(&status_bytes).unwrap();
        assert_eq!(status_json["ok"], true);
        assert_eq!(status_json["engine"], "littlechrome-rust-engine");
        assert!(status_json["cpu_cap_active"].is_boolean());
        assert!(status_json["cpu_cap_rate_pct"].is_f64());
        assert!(status_json["cpu_cap_rate_raw"].is_u64());

        // 2. Non-waking foreground context (same active_tab_pid, !minimized) runs
        // lift_cpu_cap_if_active_input() safely and must NOT trigger governor_wake
        let steady_ctx = serde_json::json!({
            "parent_pid": 1111,
            "active_tab_pid": 2222,
            "audible_pids": [],
            "dragging": false,
            "focused": true,
            "minimized": false,
            "just_restored": false
        });
        let resp1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/engine/context")
                    .header("content-type", "application/json")
                    .body(Body::from(steady_ctx.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp1.status(), StatusCode::OK);
        // Drain any initial notification if parent_pid was newly set; repeated steady post must not notify
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(10),
            governor_wake.notified(),
        )
        .await;

        let resp2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/engine/context")
                    .header("content-type", "application/json")
                    .body(Body::from(steady_ctx.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(25),
                governor_wake.notified(),
            )
            .await
            .is_err(),
            "unchanged foreground context must not trigger full governor tick via governor_wake"
        );
        assert!(!governor.is_cpu_throttled_foreground());
        assert!(!governor.lift_cpu_cap_if_active_input());

        // 3. Minimize -> foreground restore MUST wake governor_wake and keep foreground uncapped
        let min_ctx = serde_json::json!({
            "parent_pid": 1111,
            "active_tab_pid": 2222,
            "audible_pids": [],
            "dragging": false,
            "focused": false,
            "minimized": true,
            "just_restored": false
        });
        let min_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/engine/context")
                    .header("content-type", "application/json")
                    .body(Body::from(min_ctx.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(min_resp.status(), StatusCode::OK);

        let restore_ctx = serde_json::json!({
            "parent_pid": 1111,
            "active_tab_pid": 2222,
            "audible_pids": [],
            "dragging": false,
            "focused": true,
            "minimized": false,
            "just_restored": true
        });
        let restore_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/engine/context")
                    .header("content-type", "application/json")
                    .body(Body::from(restore_ctx.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(restore_resp.status(), StatusCode::OK);
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(200),
                governor_wake.notified(),
            )
            .await
            .is_ok(),
            "foreground restore must wake governor_wake"
        );
        assert!(!governor.is_cpu_throttled_foreground());
    }

    #[tokio::test]
    async fn test_wait_governor_tick_or_wake_responds_to_notify() {
        let governor = engine::MemoryGovernor::new();
        assert!(!governor.is_cpu_throttled_foreground());
        let governor_wake = Arc::new(Notify::new());
        let wake_clone = governor_wake.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            wake_clone.notify_one();
        });
        let started = tokio::time::Instant::now();
        wait_governor_tick_or_wake(
            &governor,
            &governor_wake,
            std::time::Duration::from_secs(5),
        )
        .await;
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(70),
            "wait_governor_tick_or_wake must wake within < 50ms of notify_one(), took {:?}",
            elapsed
        );

        // When !is_cpu_throttled_foreground(), a full unnotified wait completes cleanly in one sleep
        let full_wait = std::time::Duration::from_millis(320);
        let started_full = tokio::time::Instant::now();
        wait_governor_tick_or_wake(&governor, &governor_wake, full_wait).await;
        assert!(
            started_full.elapsed() >= std::time::Duration::from_millis(300),
            "wait_governor_tick_or_wake must sleep full interval without premature wakeup"
        );
        assert!(!governor.poll_active_input_lift_step());
    }

    #[tokio::test]
    async fn test_system_display_hz_and_engine_context_fps_contract() {
        let db = Database::open_in_memory().unwrap();
        let app = build_router(db, std::env::temp_dir().join("lc_test_display_hz.json"));

        // 1. GET /api/system/display-hz returns valid Hz + smart target_fps + power_mode
        let hz_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/display-hz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(hz_resp.status(), StatusCode::OK);
        assert_eq!(
            hz_resp
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let hz_bytes = axum::body::to_bytes(hz_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let hz_json: serde_json::Value = serde_json::from_slice(&hz_bytes).unwrap();
        assert_eq!(hz_json["ok"], true);
        let monitor_hz = hz_json["monitor_hz"].as_u64().expect("monitor_hz u64");
        assert!((30..=500).contains(&monitor_hz));
        let initial_mode = hz_json["power_mode"].as_str().unwrap();
        assert!(matches!(initial_mode, "active" | "idle_calm"));
        if initial_mode == "active" {
            assert_eq!(
                hz_json["target_fps"].as_i64(),
                Some(monitor_hz as i64)
            );
        } else {
            assert_eq!(
                hz_json["target_fps"].as_i64(),
                Some(-1)
            );
        }

        // 2. POST /api/engine/context with minimized: true returns target_fps = -1 & power_mode = "minimized"
        let min_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/engine/context")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "parent_pid": 4321,
                            "active_tab_pid": 5432,
                            "audible_pids": [],
                            "dragging": false,
                            "focused": false,
                            "minimized": true,
                            "just_restored": false
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(min_resp.status(), StatusCode::OK);
        let min_bytes = axum::body::to_bytes(min_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let min_json: serde_json::Value = serde_json::from_slice(&min_bytes).unwrap();
        assert_eq!(min_json["ok"], true);
        assert_eq!(min_json["target_fps"], -1);
        assert_eq!(min_json["power_mode"], "minimized");
        assert_eq!(min_json["monitor_hz"], monitor_hz);

        // 3. POST /api/engine/context with minimized: false, focused: false, calm -> background_calm at hz.min(30)
        let bg_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/engine/context")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "parent_pid": 4321,
                            "active_tab_pid": 5432,
                            "audible_pids": [],
                            "dragging": false,
                            "focused": false,
                            "minimized": false,
                            "just_restored": false,
                            "has_active_video": false,
                            "user_idle_ms": 0
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bg_resp.status(), StatusCode::OK);
        let bg_bytes = axum::body::to_bytes(bg_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let bg_json: serde_json::Value = serde_json::from_slice(&bg_bytes).unwrap();
        assert_eq!(bg_json["ok"], true);
        let bg_hz = bg_json["monitor_hz"].as_u64().unwrap();
        assert!((30..=500).contains(&bg_hz));
        assert_eq!(bg_json["target_fps"].as_i64(), Some((bg_hz as i64).min(30)));
        assert_eq!(bg_json["power_mode"], "background_calm");

        // 4. POST /api/engine/context with focused: true & active input -> active at full monitor_hz
        let fg_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/engine/context")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "parent_pid": 4321,
                            "active_tab_pid": 5432,
                            "audible_pids": [5432],
                            "dragging": false,
                            "focused": true,
                            "minimized": false,
                            "just_restored": true,
                            "user_idle_ms": 0
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fg_resp.status(), StatusCode::OK);
        let fg_bytes = axum::body::to_bytes(fg_resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let fg_json: serde_json::Value = serde_json::from_slice(&fg_bytes).unwrap();
        assert_eq!(fg_json["ok"], true);
        let fg_hz = fg_json["monitor_hz"].as_u64().unwrap();
        assert!((30..=500).contains(&fg_hz));
        assert_eq!(fg_json["target_fps"].as_i64(), Some(fg_hz as i64));
        assert_eq!(fg_json["power_mode"], "active");
    }

    #[tokio::test]
    async fn test_dispatch_governor_report_commands_pushes_set_fps_without_duplicate_spam() {
        let db = Database::open_in_memory().unwrap();
        let governor = engine::MemoryGovernor::new();
        let governor_wake = Arc::new(Notify::new());
        let cmd_queue = routes::BrowserCommandQueue::new();
        let tor = tor::TorManager::new(std::env::temp_dir().join("lc_test_cmd_queue_tor"));
        let autoclean = Arc::new(std::sync::Mutex::new(routes::AutoCleanRuntimeState::load(
            std::env::temp_dir().join("lc_test_cmd_queue_ac.json"),
        )));
        let app = build_router_full(
            db,
            std::env::temp_dir().join("lc_test_cmd_queue.json"),
            governor.clone(),
            governor_wake,
            tor,
            cmd_queue.clone(),
            autoclean,
            Arc::new(Notify::new()),
            Arc::new(engine::translator::TranslateEngine::default()),
        );

        // 1. First target_fps_change -> pushes set_fps "60" (seq 1)
        let r1 = engine::TickReport {
            target_fps_change: Some(60),
            ..Default::default()
        };
        dispatch_governor_report_commands(&r1, &cmd_queue);
        let c1 = cmd_queue.next_after(0).unwrap();
        assert_eq!(c1.seq, 1);
        assert_eq!(c1.action, "set_fps");
        assert_eq!(c1.arg, "60");

        // 2. Consecutive report with target_fps_change: None (no state change in governor.tick()) -> no command spam
        let r_none = engine::TickReport::default();
        dispatch_governor_report_commands(&r_none, &cmd_queue);
        assert_eq!(cmd_queue.next_after(1), None);
        assert_eq!(cmd_queue.latest_or_default().seq, 1);

        // 3. Regression test for P1 split-brain bug:
        //    After previously dispatching 60, HTTP route calls sync_smart_target_fps(165);
        //    when governor.tick() next transitions 165 -> 60 and emits target_fps_change = Some(60),
        //    dispatch_governor_report_commands MUST push set_fps "60" (seq 2) without dropping it!
        governor.sync_smart_target_fps(165);
        assert_eq!(governor.smart_target_fps(), Some(165));
        let r_back_to_60 = engine::TickReport {
            target_fps_change: Some(60),
            ..Default::default()
        };
        dispatch_governor_report_commands(&r_back_to_60, &cmd_queue);
        let c2 = cmd_queue.next_after(1).unwrap();
        assert_eq!(c2.seq, 2);
        assert_eq!(c2.action, "set_fps");
        assert_eq!(c2.arg, "60");

        // 4. Simultaneous set_fps Some(48) + request_soft_gc -> wait?seq=2 delivers seq=3 (set_fps),
        //    and wait?seq=3 delivers seq=4 (soft_gc) in strict FIFO order without dropping either!
        let r3 = engine::TickReport {
            target_fps_change: Some(48),
            request_soft_gc: true,
            ..Default::default()
        };
        dispatch_governor_report_commands(&r3, &cmd_queue);

        let resp1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/command/wait?seq=2")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp1.status(), StatusCode::OK);
        let b1 = axum::body::to_bytes(resp1.into_body(), 64 * 1024).await.unwrap();
        let j1: serde_json::Value = serde_json::from_slice(&b1).unwrap();
        assert_eq!(j1["seq"], 3);
        assert_eq!(j1["action"], "set_fps");
        assert_eq!(j1["arg"], "48");

        let resp2 = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/command/wait?seq=3")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        let b2 = axum::body::to_bytes(resp2.into_body(), 64 * 1024).await.unwrap();
        let j2: serde_json::Value = serde_json::from_slice(&b2).unwrap();
        assert_eq!(j2["seq"], 4);
        assert_eq!(j2["action"], "soft_gc");
        assert_eq!(j2["arg"], "");

        // 5. Real governor.tick() integration check: consecutive tick() calls on idle state emit at most one
        //    target_fps_change (-1 Hardware VSync for idle_calm), and after sync_smart_target_fps(165) when idle, next tick() emits Some(-1).
        governor.set_monitor_hz(165);
        governor.update_context(engine::BrowserContext {
            focused: true,
            minimized: false,
            navigating: false,
            has_active_video: false,
            user_idle_ms: Some(3_000),
            ..Default::default()
        });
        let t1 = governor.tick();
        assert_eq!(t1.target_fps_change, Some(-1));
        let t2 = governor.tick();
        assert_eq!(t2.target_fps_change, None);
        governor.sync_smart_target_fps(165);
        let t3 = governor.tick();
        assert_eq!(t3.target_fps_change, Some(-1));
        dispatch_governor_report_commands(&t3, &cmd_queue);
        let c5 = cmd_queue.next_after(4).unwrap();
        assert_eq!(c5.seq, 5);
        assert_eq!(c5.action, "set_fps");
        assert_eq!(c5.arg, "-1");
    }
}
