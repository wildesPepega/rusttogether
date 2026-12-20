mod support;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use rusttogether::app::{AppState, Overrides, build_router};
use rusttogether::db::Db;
use support::*;
use tower::ServiceExt;

async fn get(public: &str, uri: &str) -> (StatusCode, axum::http::HeaderMap, String) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Arc::new(test_config(dir.path(), &[("RT_PUBLIC_URL", public)]));
    let st = AppState::new(cfg, Db::open_memory().unwrap(), Overrides::default()).await.unwrap();
    let resp = build_router(st).oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, headers, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn index_page() {
    let (s, h, body) = get("http://localhost:8080", "/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(h["content-type"].to_str().unwrap().starts_with("text/html"));
    assert!(body.contains(r#"<base href="/">"#), "{body}");
    assert!(body.contains("js/dashboard.js"));
    assert!(body.contains("js/main.js"));
    let csp = h["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("default-src 'self'"));
    assert!(csp.contains("connect-src 'self' ws://localhost:8080"));
    assert_eq!(h["referrer-policy"], "same-origin");
    assert_eq!(h["x-content-type-options"], "nosniff");
}

#[tokio::test]
async fn room_page_with_subpath() {
    let (s, h, body) = get("https://w.example/wt/", "/r/abcdefghijklmnopqrstuv").await;
    assert_eq!(s, StatusCode::OK);
    assert!(body.contains(r#"<base href="/wt/">"#));
    assert!(body.contains("js/room.js"));
    assert!(h["content-security-policy"].to_str().unwrap().contains("wss://w.example"));
}

#[tokio::test]
async fn csp_opens_for_klipy_only_with_a_key() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Arc::new(test_config(dir.path(), &[]));
    let st = AppState::new(cfg, Db::open_memory().unwrap(), Overrides::default()).await.unwrap();
    let csp = |st: &AppState| {
        let st = st.clone();
        async move {
            let r = build_router(st).oneshot(Request::get("/r/abc").body(Body::empty()).unwrap()).await.unwrap();
            r.headers()["content-security-policy"].to_str().unwrap().to_string()
        }
    };
    assert!(!csp(&st).await.contains("klipy"));
    st.live.update_text(|t| t.klipy_key = "key".into());
    let c = csp(&st).await;
    assert!(c.contains("img-src 'self' data: https://*.klipy.com;"), "{c}");
    assert!(c.contains("https://api.klipy.com;"), "{c}");
}

#[tokio::test]
async fn admin_page() {
    let (s, _, _) = get("https://w.example/wt/", "/admin").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _, _) = get("http://localhost:8080", "/static/js/admin.js").await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = get("http://localhost:8080", "/static/admin.html").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn static_assets() {
    let (s, _, _) = get("http://localhost:8080", "/static/js/main.js").await;
    assert_eq!(s, StatusCode::OK);
    let (s, h, body) = get("http://localhost:8080", "/static/js/sync.js").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["content-type"], "text/javascript; charset=utf-8");
    assert_eq!(h["cache-control"], "no-cache");
    assert!(body.contains("export function driftAction"));
    let (s, h, _) = get("http://localhost:8080", "/static/css/app.css").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["content-type"], "text/css; charset=utf-8");
    let (s, _, _) = get("http://localhost:8080", "/static/vendor/shaka-player.dash.js").await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn static_rejects_tests_and_traversal() {
    assert_eq!(get("http://localhost:8080", "/static/tests/sync.test.mjs").await.0, StatusCode::NOT_FOUND);
    assert_eq!(get("http://localhost:8080", "/static/../Cargo.toml").await.0, StatusCode::NOT_FOUND);
    assert_eq!(get("http://localhost:8080", "/static/index.html").await.0, StatusCode::NOT_FOUND);
    assert_eq!(get("http://localhost:8080", "/static/nope.js").await.0, StatusCode::NOT_FOUND);
}
