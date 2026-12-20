mod support;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use rusttogether::app::{AppState, Overrides, build_router};
use rusttogether::db::Db;
use rusttogether::tokens::MediaClaims;
use serde_json::Value;
use support::*;
use tower::ServiceExt;

struct Env {
    state: AppState,
    resolver: Arc<FakeResolver>,
    token: String,
    _dir: tempfile::TempDir,
}

async fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let files = fixture_files();
    let (addr, _stats) = fake_upstream(files.clone()).await;
    let resolver = Arc::new(FakeResolver::new(addr, &files));
    let cfg = Arc::new(test_config(dir.path(), &[]));
    let state = AppState::new(cfg, Db::open_memory().unwrap(), Overrides { resolver: Some(resolver.clone()), ..Default::default() })
        .await
        .unwrap();
    let token = state.tokens.sign(&MediaClaims { room: 1, sid: "s1".into(), exp: rusttogether::util::now_unix() + 600 });
    Env { state, resolver, token, _dir: dir }
}

async fn get(state: &AppState, uri: &str) -> (StatusCode, Value) {
    let resp = build_router(state.clone()).oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();
    let status = resp.status();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

#[tokio::test]
async fn search_needs_room_token() {
    let e = env().await;
    let (s, _) = get(&e.state, "/api/search?q=katzen").await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = get(&e.state, "/api/search?q=katzen&t=falsch").await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    e.state.access.revoke("s1", rusttogether::util::now_unix() + 600);
    let (s, _) = get(&e.state, &format!("/api/search?q=katzen&t={}", e.token)).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(e.resolver.search_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn search_returns_hits_and_caches() {
    let e = env().await;
    let (s, v) = get(&e.state, &format!("/api/search?q={}&t={}", enc("  Lustige   Katzen "), e.token)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let r = v["results"].as_array().unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(r[0]["video"], FIXTURE_ID);
    assert_eq!(r[0]["title"], "Treffer für Lustige Katzen");
    assert_eq!(r[0]["channel"], "jawed");
    let (s, v2) = get(&e.state, &format!("/api/search?q={}&t={}", enc("lustige katzen"), e.token)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v2, v);
    assert_eq!(e.resolver.search_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn search_rejects_bad_queries() {
    let e = env().await;
    let (s, v) = get(&e.state, &format!("/api/search?q=%20%20&t={}", e.token)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(v["error"], "Gib einen Suchbegriff ein");
    let long = "a".repeat(101);
    let (s, _) = get(&e.state, &format!("/api/search?q={long}&t={}", e.token)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = get(&e.state, &format!("/api/search?q=kaputt&t={}", e.token)).await;
    assert_eq!(s, StatusCode::BAD_GATEWAY);
    assert_eq!(v["error"], "Die YouTube-Suche ist fehlgeschlagen");
}

#[tokio::test]
async fn search_rate_limited_per_session() {
    let e = env().await;
    for i in 0..10 {
        let (s, _) = get(&e.state, &format!("/api/search?q=q{i}&t={}", e.token)).await;
        assert_eq!(s, StatusCode::OK);
    }
    let (s, v) = get(&e.state, &format!("/api/search?q=nochmal&t={}", e.token)).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(v["error"], "Zu viele Suchen – warte kurz");
}

#[tokio::test]
async fn thumbnails_of_search_hits_allowed() {
    let e = env().await;
    let thumbs = e.state.cfg.cache_dir.join("thumbs");
    std::fs::create_dir_all(&thumbs).unwrap();
    std::fs::write(thumbs.join("ccccccccccc.jpg"), b"jpeg").unwrap();
    let resp = build_router(e.state.clone())
        .oneshot(Request::builder().uri(format!("/thumb/ccccccccccc?t={}", e.token)).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = build_router(e.state.clone())
        .oneshot(Request::builder().uri("/thumb/ccccccccccc?t=falsch").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}
