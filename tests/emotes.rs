mod support;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use http_body_util::BodyExt;
use rusttogether::app::{AppState, Overrides, build_router};
use rusttogether::db::Db;
use serde_json::{Value, json};
use support::*;
use tower::ServiceExt;

#[derive(Default)]
struct Hits {
    images: AtomicUsize,
}

fn active(id: &str, name: &str, flags: u32) -> Value {
    json!({"id": id, "name": name, "flags": flags, "data": {"id": id, "name": name, "animated": false}})
}

async fn fake_7tv(fail: bool) -> (SocketAddr, Arc<Hits>) {
    let hits = Arc::new(Hits::default());
    let app = axum::Router::new()
        .route(
            "/v3/emote-sets/{id}",
            get(move |Path(id): Path<String>| async move {
                if fail {
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
                let emotes = match id.as_str() {
                    "global" => vec![active("01GLOBALA", "Pog", 0), active("01GLOBALZ", "SteerR", 1), active("01GLOBALW", "two words", 0)],
                    "01SETONE" => vec![active("01SETPOG", "Pog", 0), active("01SETKEK", "KEKW", 0)],
                    _ => return StatusCode::NOT_FOUND.into_response(),
                };
                axum::Json(json!({"id": id, "emotes": emotes})).into_response()
            }),
        )
        .route(
            "/emote/{id}/{file}",
            get(|State(h): State<Arc<Hits>>, Path((id, file)): Path<(String, String)>| async move {
                h.images.fetch_add(1, Ordering::SeqCst);
                assert_eq!(file, "2x.webp");
                ([("content-type", "image/webp")], format!("webp:{id}")).into_response()
            }),
        )
        .with_state(hits.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (addr, hits)
}

async fn state(dir: &std::path::Path, addr: SocketAddr, extra: &[(&str, &str)]) -> AppState {
    let api = format!("http://{addr}/v3");
    let cdn = format!("http://{addr}");
    let mut vars = vec![("RT_7TV_API", api.as_str()), ("RT_7TV_CDN", cdn.as_str()), ("RT_7TV_EMOTE_SETS", "01SETONE")];
    vars.extend_from_slice(extra);
    let cfg = Arc::new(test_config(dir, &vars));
    AppState::new(cfg, Db::open_memory().unwrap(), Overrides::default()).await.unwrap()
}

async fn get_raw(state: &AppState, uri: &str) -> (StatusCode, Option<String>, Vec<u8>) {
    let resp = build_router(state.clone()).oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();
    let status = resp.status();
    let ct = resp.headers().get("content-type").map(|v| v.to_str().unwrap().to_string());
    (status, ct, resp.into_body().collect().await.unwrap().to_bytes().to_vec())
}

#[tokio::test]
async fn emote_list_merges_sets() {
    let dir = tempfile::tempdir().unwrap();
    let (addr, _) = fake_7tv(false).await;
    let st = state(dir.path(), addr, &[]).await;
    let (s, _, body) = get_raw(&st, "/api/emotes").await;
    assert_eq!(s, StatusCode::OK);
    let v: Value = serde_json::from_slice(&body).unwrap();
    let list = v["emotes"].as_array().unwrap();
    let names: Vec<&str> = list.iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["Pog", "KEKW", "SteerR"], "channel set first, names with spaces dropped");
    assert_eq!(list[0]["id"], "01SETPOG", "the configured set wins over the global one");
    assert_eq!(list[2]["zw"], true);
    assert_eq!(list[0]["zw"], false);
}

#[tokio::test]
async fn emote_images_proxied_and_cached() {
    let dir = tempfile::tempdir().unwrap();
    let (addr, hits) = fake_7tv(false).await;
    let st = state(dir.path(), addr, &[]).await;
    let (s, ct, body) = get_raw(&st, "/emote/01SETKEK").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(ct.as_deref(), Some("image/webp"));
    assert_eq!(body, b"webp:01SETKEK");
    let (s, _, body) = get_raw(&st, "/emote/01SETKEK").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body, b"webp:01SETKEK");
    assert_eq!(hits.images.load(Ordering::SeqCst), 1, "second request served from disk");
    assert!(dir.path().join("cache").join("emotes").join("01SETKEK.webp").exists());
    let (s, _, _) = get_raw(&st, "/emote/01UNKNOWN").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "only listed emotes are proxied");
    let (s, _, _) = get_raw(&st, "/emote/..%2Fx").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn emotes_off_or_unreachable_give_empty_list() {
    let dir = tempfile::tempdir().unwrap();
    let (addr, _) = fake_7tv(false).await;
    let st = state(dir.path(), addr, &[("RT_EMOTES", "false")]).await;
    let (s, _, body) = get_raw(&st, "/api/emotes").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["emotes"], json!([]));

    let dir2 = tempfile::tempdir().unwrap();
    let (addr, _) = fake_7tv(true).await;
    let st = state(dir2.path(), addr, &[]).await;
    let (s, _, body) = get_raw(&st, "/api/emotes").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["emotes"], json!([]));
}
