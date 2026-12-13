#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod db;
mod routes;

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
    let (theme_tx, _) = tokio::sync::watch::channel(initial_theme);
    let state = AppState {
        db,
        theme_path,
        theme_tx,
        governor,
        governor_wake,
    };

    Router::new()
        .route("/", get(serve_index))
        .route("/styles.css", get(serve_css))
        .route("/crypto.js", get(serve_crypto_js))
        .route("/csv.js", get(serve_csv_js))
        .route("/app.js", get(serve_app_js))
        .route("/api/health", get(routes::health))
        .route("/api/system/trim-memory", post(routes::trim_memory))
        .route("/api/system/memory-stats", post(routes::memory_stats))
        .route("/api/system/theme", get(routes::get_theme).post(routes::set_theme))
        .route("/api/system/theme/wait", get(routes::wait_theme))
        .route("/api/system/cursor", get(routes::cursor_pos))
        .route("/api/engine/memory", get(routes::engine_memory))
        .route("/api/engine/purge", post(routes::engine_purge))
        .route("/api/engine/context", post(routes::engine_context))
        .route("/api/auth/register", post(routes::register))
        .route("/api/auth/login", post(routes::login))
        .route("/api/auth/logout", post(routes::logout))
        .route("/api/auth/me", get(routes::me))
        .route("/api/auth/change-password", post(routes::change_password))
        .route("/api/vault", get(routes::get_vault).put(routes::put_vault))
        .layer(cors)
        .with_state(state)
}

struct ServerConfig {
    bind: String,
    db_path: PathBuf,
}

fn parse_args() -> ServerConfig {
    let mut bind =
        std::env::var("VAULT_BIND").unwrap_or_else(|_| "127.0.0.1:8765".to_string());
    let mut db_path = std::env::var("VAULT_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("data/vault.db"));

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
            "--help" | "-h" => {
                println!(
                    "LittleChrome Vault Server\n\nИспользование:\n  vault-server [--bind 127.0.0.1:8765] [--db data/vault.db]"
                );
                std::process::exit(0);
            }
            _ => {}
        }
    }

    ServerConfig { bind, db_path }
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
    let theme_path = cfg
        .db_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("data"))
        .join("theme.json");
    let governor = engine::MemoryGovernor::new();
    let governor_wake = Arc::new(Notify::new());
    let app = build_router_with_governor(
        db,
        theme_path,
        governor.clone(),
        governor_wake.clone(),
    );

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
            let _ = tokio::task::spawn_blocking(move || gov.tick()).await;
        }
    });

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("Ошибка сервера");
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
    async fn test_theme_update_without_wait_subscribers() {
        let db = Database::open_in_memory().unwrap();
        let theme_path = std::env::temp_dir().join(format!(
            "lc_test_theme_nosub_{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&theme_path);
        // build_router drops the initial watch::Receiver, leaving 0 /wait subscribers
        let app = build_router(db, theme_path.clone());

        let post1 = serde_json::json!({
            "browser_theme": "amoled",
            "urlbar_bg": "#112233"
        });
        let resp1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/system/theme")
                    .header("content-type", "application/json")
                    .body(Body::from(post1.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp1.status(), StatusCode::OK);
        let body1 = axum::body::to_bytes(resp1.into_body(), 1024 * 64)
            .await
            .unwrap();
        let json1: serde_json::Value = serde_json::from_slice(&body1).unwrap();
        assert_eq!(json1["version"], 1);
        assert_eq!(json1["browser_theme"], "amoled");
        assert_eq!(json1["urlbar_bg"], "#112233");

        // Immediate GET with 0 /wait subscribers must return the updated in-memory state
        let get1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/theme")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get1.status(), StatusCode::OK);
        let get1_bytes = axum::body::to_bytes(get1.into_body(), 1024 * 64)
            .await
            .unwrap();
        let get1_json: serde_json::Value = serde_json::from_slice(&get1_bytes).unwrap();
        assert_eq!(get1_json["version"], 1);
        assert_eq!(get1_json["browser_theme"], "amoled");
        assert_eq!(get1_json["urlbar_bg"], "#112233");

        // Second POST increments version cleanly (1 -> 2) and preserves urlbar_bg
        let post2 = serde_json::json!({ "browser_theme": "midnight" });
        let resp2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/system/theme")
                    .header("content-type", "application/json")
                    .body(Body::from(post2.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        let body2 = axum::body::to_bytes(resp2.into_body(), 1024 * 64)
            .await
            .unwrap();
        let json2: serde_json::Value = serde_json::from_slice(&body2).unwrap();
        assert_eq!(json2["version"], 2);
        assert_eq!(json2["browser_theme"], "midnight");
        assert_eq!(json2["urlbar_bg"], "#112233");

        let get2 = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/system/theme")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get2.status(), StatusCode::OK);
        let get2_bytes = axum::body::to_bytes(get2.into_body(), 1024 * 64)
            .await
            .unwrap();
        let get2_json: serde_json::Value = serde_json::from_slice(&get2_bytes).unwrap();
        assert_eq!(get2_json["version"], 2);
        assert_eq!(get2_json["browser_theme"], "midnight");
        assert_eq!(get2_json["urlbar_bg"], "#112233");

        let disk_theme = routes::load_theme_from_disk(&theme_path);
        assert_eq!(disk_theme.version, 2);
        assert_eq!(disk_theme.browser_theme, "midnight");
        assert_eq!(disk_theme.urlbar_bg, "#112233");
        let _ = std::fs::remove_file(&theme_path);
    }
}
