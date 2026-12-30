mod support;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use rusttogether::app::{AppState, Overrides, build_router};
use rusttogether::media::{MediaService, MediaStatus};
use rusttogether::tokens::MediaClaims;
use rusttogether::youtube::VideoId;
use support::*;
use tower::ServiceExt;

struct Env {
    state: AppState,
    stats: Arc<FakeStats>,
    resolver: Arc<FakeResolver>,
    files: HashMap<String, Vec<u8>>,
    _dir: tempfile::TempDir,
}

async fn env_with(files: HashMap<String, Vec<u8>>, tweak: impl FnOnce(&mut FakeResolver)) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let (addr, stats) = fake_upstream(files.clone()).await;
    let mut r = FakeResolver::new(addr, &files);
    tweak(&mut r);
    let resolver = Arc::new(r);
    let cfg = Arc::new(test_config(dir.path(), &[]));
    let state = AppState::new(cfg, support::ready_db(), Overrides { resolver: Some(resolver.clone()), ..Default::default() })
        .await
        .unwrap();
    let vid = VideoId::parse(FIXTURE_ID).unwrap();
    state.access.set_room(1, HashSet::from([vid]));
    Env { state, stats, resolver, files, _dir: dir }
}

async fn env() -> Env {
    env_with(fixture_files(), |_| {}).await
}

fn token(e: &Env, room: i64, sid: &str) -> String {
    e.state.tokens.sign(&MediaClaims { room, sid: sid.into(), exp: rusttogether::util::now_unix() + 3600 })
}

async fn get(e: &Env, uri: &str, range: Option<&str>) -> (StatusCode, HashMap<String, String>, Vec<u8>) {
    let mut req = Request::builder().uri(uri);
    if let Some(r) = range {
        req = req.header("range", r);
    }
    let resp = build_router(e.state.clone()).oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().iter().map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string())).collect();
    let body = resp.into_body().collect().await.map(|b| b.to_bytes().to_vec()).unwrap_or_default();
    (status, headers, body)
}

#[tokio::test]
async fn manifest_ok() {
    let e = env().await;
    let t = token(&e, 1, "s1");
    let (st, h, body) = get(&e, &format!("/media/{FIXTURE_ID}/manifest.mpd?t={t}&v=vp09&a=opus"), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h["content-type"], "application/dash+xml");
    let m = String::from_utf8(body).unwrap();
    assert!(m.contains("indexRange=\"217-265\""), "{m}");
    assert!(m.contains(&format!("<BaseURL>278?t={t}</BaseURL>")), "{m}");
}

#[tokio::test]
async fn range_served_and_cached() {
    let e = env().await;
    let t = token(&e, 1, "s1");
    let uri = format!("/media/{FIXTURE_ID}/395?t={t}");
    let (st, h, body) = get(&e, &uri, Some("bytes=0-99")).await;
    assert_eq!(st, StatusCode::PARTIAL_CONTENT);
    assert_eq!(h["content-range"], "bytes 0-99/223779");
    assert_eq!(h["accept-ranges"], "bytes");
    assert_eq!(h["content-length"], "100");
    assert_eq!(body, e.files["395"][..100].to_vec());
    let before = e.stats.hits("395");
    let (st, _, body) = get(&e, &uri, Some("bytes=100-199")).await;
    assert_eq!(st, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, e.files["395"][100..200].to_vec());
    assert_eq!(e.stats.hits("395"), before);
}

#[tokio::test]
async fn range_crosses_chunks() {
    let mut files = fixture_files();
    files.insert("278".into(), fake_file("278", 3 << 20));
    let e = env_with(files, |_| {}).await;
    let t = token(&e, 1, "s1");
    let (st, h, body) = get(&e, &format!("/media/{FIXTURE_ID}/278?t={t}"), Some("bytes=1048000-1049999")).await;
    assert_eq!(st, StatusCode::PARTIAL_CONTENT);
    assert_eq!(h["content-range"], format!("bytes 1048000-1049999/{}", 3 << 20));
    assert_eq!(body, e.files["278"][1048000..1050000].to_vec());
    // open-ended range streams to the end
    let (st, _, body) = get(&e, &format!("/media/{FIXTURE_ID}/278?t={t}"), Some("bytes=3000000-")).await;
    assert_eq!(st, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, e.files["278"][3000000..].to_vec());
}

#[tokio::test]
async fn range_reresolves_on_403() {
    let e = env().await;
    let t = token(&e, 1, "s1");
    // prepare first so the 403 hits the chunk fetch, not the probe
    let vid = VideoId::parse(FIXTURE_ID).unwrap();
    assert!(matches!(e.state.media.prepare(&vid).await, MediaStatus::Streamable));
    let calls = e.resolver.calls();
    e.stats.fail_next(1);
    let (st, _, body) = get(&e, &format!("/media/{FIXTURE_ID}/251?t={t}"), Some("bytes=10-20")).await;
    assert_eq!(st, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, e.files["251"][10..21].to_vec());
    assert_eq!(e.resolver.calls(), calls + 1);
}

#[tokio::test]
async fn a_silent_upstream_is_asked_again() {
    let e = env().await;
    let t = token(&e, 1, "s1");
    let vid = VideoId::parse(FIXTURE_ID).unwrap();
    assert!(matches!(e.state.media.prepare(&vid).await, MediaStatus::Streamable));
    e.stats.stall_next(1);
    let began = std::time::Instant::now();
    let (st, _, body) = get(&e, &format!("/media/{FIXTURE_ID}/251?t={t}"), Some("bytes=10-20")).await;
    assert_eq!(st, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, e.files["251"][10..21].to_vec());
    assert!(began.elapsed().as_secs() < 5, "{:?}", began.elapsed());
}

#[tokio::test]
async fn one_silent_quality_does_not_hold_up_the_video() {
    // 139 is one of two AAC tracks, 395 the only AV1 one
    for (itag, ms) in [("139", 2000), ("395", 4500)] {
        let e = env().await;
        e.stats.stall_itag(itag);
        let began = std::time::Instant::now();
        assert!(matches!(e.state.media.prepare(&VideoId::parse(FIXTURE_ID).unwrap()).await, MediaStatus::Streamable));
        assert!(began.elapsed().as_millis() < ms, "{itag}: {:?}", began.elapsed());
    }
}

#[tokio::test]
async fn bad_ranges_rejected() {
    let e = env().await;
    let t = token(&e, 1, "s1");
    let uri = format!("/media/{FIXTURE_ID}/395?t={t}");
    let (st, _, _) = get(&e, &uri, Some("bytes=abc")).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let hits = e.stats.hits("395");
    let (st, h, _) = get(&e, &uri, Some("bytes=999999999-")).await;
    assert_eq!(st, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(h["content-range"], "bytes */223779");
    let (st, _, _) = get(&e, &uri, Some("bytes=0-1,5-6")).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _, _) = get(&e, &uri, Some("bytes=-500")).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _, _) = get(&e, &uri, Some("bytes=50-10")).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(e.stats.hits("395"), hits);
    let (st, _, _) = get(&e, &format!("/media/{FIXTURE_ID}/999?t={t}"), Some("bytes=0-1")).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn token_required() {
    let e = env().await;
    let uri = |t: &str| format!("/media/{FIXTURE_ID}/395?t={t}");
    assert_eq!(get(&e, &format!("/media/{FIXTURE_ID}/395"), Some("bytes=0-1")).await.0, StatusCode::FORBIDDEN);
    assert_eq!(get(&e, &uri(&token(&e, 2, "s2")), Some("bytes=0-1")).await.0, StatusCode::FORBIDDEN);
    e.state.access.revoke("bad", rusttogether::util::now_unix() + 60);
    assert_eq!(get(&e, &uri(&token(&e, 1, "bad")), Some("bytes=0-1")).await.0, StatusCode::FORBIDDEN);
    let t = token(&e, 1, "ok");
    assert_eq!(get(&e, &format!("/media/aaaaaaaaaaa/395?t={t}"), Some("bytes=0-1")).await.0, StatusCode::FORBIDDEN);
    // thumbnails only need a valid token (search hits are not in the room yet)
    assert_eq!(get(&e, "/thumb/aaaaaaaaaaa", None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(get(&e, &uri(&t), Some("bytes=0-1")).await.0, StatusCode::PARTIAL_CONTENT);
}

#[tokio::test]
async fn not_streamable_status() {
    let e = env_with(fixture_files(), |r| r.hls_only = true).await;
    let vid = VideoId::parse(FIXTURE_ID).unwrap();
    assert!(matches!(e.state.media.prepare(&vid).await, MediaStatus::NotStreamable { .. }));
    assert!(matches!(e.state.media.status(&vid), MediaStatus::NotStreamable { .. }));
}

#[tokio::test]
async fn lookup_video_and_playlist() {
    let e = env().await;
    let v = e.state.media.lookup(&rusttogether::youtube::parse_youtube_url(FIXTURE_ID).unwrap()).await.unwrap();
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].title, "Me at the zoo");
    assert_eq!(v[0].duration, 19.0);
    let p = e.state.media.lookup(&rusttogether::youtube::parse_youtube_url("https://www.youtube.com/playlist?list=PLabcdefghij").unwrap()).await.unwrap();
    assert_eq!(p.len(), 2);
    assert_eq!(p[1].duration, 0.0);
}

/// YouTube's TV-client URLs answer 403 until `available_at`; we must wait instead of re-resolving in a loop.
#[tokio::test]
async fn waits_for_available_at() {
    let at = rusttogether::util::now_unix() + 2;
    let e = env_with(fixture_files(), |r| r.available_at = Some(at)).await;
    e.stats.not_before.store(at, std::sync::atomic::Ordering::SeqCst);
    let vid = VideoId::parse(FIXTURE_ID).unwrap();
    let t0 = std::time::Instant::now();
    assert_eq!(e.state.media.prepare(&vid).await, MediaStatus::Streamable);
    assert!(t0.elapsed() >= std::time::Duration::from_millis(900), "{:?}", t0.elapsed());
    assert_eq!(e.resolver.calls(), 1, "no re-resolve loop");
}

#[tokio::test]
async fn chapters_and_preview_sheets() {
    let e = env_with(fixture_files(), |r| r.storyboard = true).await;
    let t = token(&e, 1, "s1");
    let (st, h, body) = get(&e, &format!("/media/{FIXTURE_ID}/extras?t={t}"), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(h["content-type"].starts_with("application/json"));
    let x: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(x["chapters"][1]["title"], "Rüssel");
    assert_eq!(x["chapters"][1]["start"], 8.0);
    let sb = &x["storyboard"];
    assert_eq!((sb["width"].as_u64(), sb["rows"].as_u64(), sb["columns"].as_u64()), (Some(160), Some(5), Some(5)));
    assert_eq!(sb["interval"], 5.0);
    assert_eq!(sb["sheets"], 2, "only the count: YouTube's signed URLs stay on the server");
    assert!(!String::from_utf8_lossy(&body).contains("http"));

    // sheets come through the server and are fetched from YouTube once
    let uri = format!("/media/{FIXTURE_ID}/sb/1?t={t}");
    let (st, h, body) = get(&e, &uri, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h["content-type"], "image/jpeg");
    assert_eq!(body, b"sheet-1.jpg");
    assert_eq!(get(&e, &uri, None).await.2, b"sheet-1.jpg");
    assert_eq!(e.stats.hits("sb"), 1);

    assert_eq!(get(&e, &format!("/media/{FIXTURE_ID}/sb/2?t={t}"), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&e, &format!("/media/{FIXTURE_ID}/sb/x?t={t}"), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&e, &format!("/media/{FIXTURE_ID}/sb/0"), None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(get(&e, &format!("/media/{FIXTURE_ID}/extras"), None).await.0, StatusCode::FORBIDDEN);
    // not in this room
    assert_eq!(get(&e, &format!("/media/aaaaaaaaaaa/extras?t={t}"), None).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn subtitles_through_the_server() {
    let e = env_with(fixture_files(), |r| r.storyboard = true).await;
    let t = token(&e, 1, "s1");
    let (_, _, body) = get(&e, &format!("/media/{FIXTURE_ID}/extras?t={t}"), None).await;
    let x: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        x["subtitles"],
        serde_json::json!([{"lang": "de", "name": "Deutsch", "auto": false}, {"lang": "en", "name": "English (Original)", "auto": true}])
    );
    let uri = format!("/media/{FIXTURE_ID}/subs/de?t={t}");
    let (st, h, body) = get(&e, &uri, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h["content-type"], "text/vtt; charset=utf-8");
    assert!(body.starts_with(b"WEBVTT"));
    get(&e, &uri, None).await;
    assert_eq!(e.stats.hits("subs"), 1, "fetched once, then from disk");
    // no WebVTT from upstream: not passed on
    assert_eq!(get(&e, &format!("/media/{FIXTURE_ID}/subs/en?t={t}"), None).await.0, StatusCode::BAD_GATEWAY);
    assert_eq!(get(&e, &format!("/media/{FIXTURE_ID}/subs/fr?t={t}"), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&e, &format!("/media/{FIXTURE_ID}/subs/..%2Fx?t={t}"), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&e, &format!("/media/{FIXTURE_ID}/subs/de"), None).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn extras_without_storyboard() {
    let e = env().await;
    let t = token(&e, 1, "s1");
    let (st, _, body) = get(&e, &format!("/media/{FIXTURE_ID}/extras?t={t}"), None).await;
    assert_eq!(st, StatusCode::OK);
    let x: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(x["chapters"], serde_json::json!([]));
    assert!(x["storyboard"].is_null());
    assert_eq!(get(&e, &format!("/media/{FIXTURE_ID}/sb/0?t={t}"), None).await.0, StatusCode::NOT_FOUND);
}
