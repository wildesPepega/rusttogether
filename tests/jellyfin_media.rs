mod support;

use std::collections::HashSet;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::StatusCode;
use rusttogether::app::{AppState, Overrides};
use rusttogether::tokens::MediaClaims;
use rusttogether::youtube::VideoId;
use support::jellyfin::*;
use support::{spawn_app, test_config};

const ROOM: i64 = 7;

struct Env {
    app: String,
    base: String,
    fake: Arc<FakeJellyfin>,
    state: AppState,
    token: String,
    _dir: tempfile::TempDir,
}

async fn env(viewer: bool, videos: &[&str]) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Arc::new(test_config(dir.path(), &[]));
    let state = AppState::new(cfg, support::ready_db(), Overrides::default()).await.unwrap();
    let (base, fake) = fake_jellyfin().await;
    store(&state, &base, viewer);
    let set: HashSet<VideoId> = videos.iter().map(|v| VideoId::parse(v).unwrap()).collect();
    state.access.set_room(ROOM, set);
    let token = state.tokens.sign(&MediaClaims { room: ROOM, sid: "s1".into(), exp: rusttogether::util::now_unix() + 3600 });
    let addr = spawn_app(state.clone()).await;
    Env { app: format!("http://{addr}"), base, fake, state, token, _dir: dir }
}

async fn get(url: &str) -> (StatusCode, Vec<u8>) {
    let r = reqwest::get(url).await.unwrap();
    (r.status(), r.bytes().await.unwrap().to_vec())
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn no_secrets(e: &Env, body: &str) {
    for s in [KEY, USER, e.base.as_str(), "127.0.0.1", "api_key", "ApiKey"] {
        assert!(!body.contains(s), "{s} in {body}");
    }
}

/// The URIs of a playlist (lines and URI attributes), resolved against `url`.
fn links(url: &str, body: &str) -> Vec<String> {
    let base = url::Url::parse(url).unwrap();
    let mut out = Vec::new();
    for line in body.lines() {
        if let Some(i) = line.find("URI=\"") {
            let rest = &line[i + 5..];
            out.push(base.join(&rest[..rest.find('"').unwrap()]).unwrap().to_string());
        } else if !line.starts_with('#') && !line.is_empty() {
            out.push(base.join(line).unwrap().to_string());
        }
    }
    out
}

fn master_url(e: &Env, video: &str, extra: &str) -> String {
    format!("{}/media/{video}/master.m3u8?t={}&v=av01,vp09,avc1&a=opus,mp4a{extra}", e.app, e.token)
}

#[tokio::test]
async fn plays_through_rewritten_playlists() {
    let video = format!("jf-{MOVIE}-a1");
    let e = env(false, &[&video]).await;
    let url = master_url(&e, &video, "");
    let (s, body) = get(&url).await;
    assert_eq!(s, StatusCode::OK, "{}", text(&body));
    let master = text(&body);
    no_secrets(&e, &master);
    let variants = links(&url, &master);
    assert_eq!(variants.len(), 1);
    assert!(variants[0].starts_with(&format!("{}/media/{video}/hls/", e.app)), "{}", variants[0]);

    let (s, body) = get(&variants[0]).await;
    assert_eq!(s, StatusCode::OK);
    let media = text(&body);
    no_secrets(&e, &media);
    let parts = links(&variants[0], &media);
    assert_eq!(parts.len(), 2, "{media}");
    assert_eq!(get(&parts[0]).await, (StatusCode::OK, INIT.to_vec()));
    assert_eq!(get(&parts[1]).await, (StatusCode::OK, SEGMENT.to_vec()));

    let seen = e.fake.seen();
    assert!(seen.iter().all(|s| s.authorized && !s.uri.to_lowercase().contains("api_key") && !s.uri.contains(KEY)), "{seen:?}");
    let master_req = seen.iter().find(|s| s.uri.contains("master.m3u8")).unwrap();
    let first = url::Url::parse(&format!("http://x{}", master_req.uri)).unwrap();
    assert_eq!(first.path(), format!("/Videos/{MOVIE}/master.m3u8"));
    let q: std::collections::HashMap<String, String> = first.query_pairs().into_owned().collect();
    assert_eq!(q["MediaSourceId"], SOURCE);
    assert_eq!(q["AudioStreamIndex"], "1");
    assert_eq!(q["VideoCodec"], "h264,av1");
    assert_eq!(q["AudioCodec"], "aac,opus");
    assert_eq!(q["SegmentContainer"], "mp4");
    assert_eq!(q["MaxStreamingBitrate"], "8000000");
    assert_eq!(q["DeviceId"], "rusttogether");
    assert_eq!(q["PlaySessionId"].len(), 32);
    assert!(!q.contains_key("SubtitleStreamIndex"), "subtitles are never burned in");
}

#[tokio::test]
async fn viewers_pick_their_audio_track() {
    let video = format!("jf-{MOVIE}");
    let e = env(true, &[&video]).await;
    let audio = |e: &Env| {
        let uri = e.fake.seen().last().unwrap().uri.clone();
        url::Url::parse(&format!("http://x{uri}")).unwrap().query_pairs().find(|(k, _)| k == "AudioStreamIndex").unwrap().1.into_owned()
    };
    assert_eq!(get(&master_url(&e, &video, "&track=2")).await.0, StatusCode::OK);
    assert_eq!(audio(&e), "2");
    let session2 = e.fake.seen().last().unwrap().uri.clone();
    assert_eq!(get(&master_url(&e, &video, "&track=9")).await.0, StatusCode::OK);
    assert_eq!(audio(&e), "1", "unknown tracks fall back to German");
    let session1 = e.fake.seen().last().unwrap().uri.clone();
    let ps = |u: &str| url::Url::parse(&format!("http://x{u}")).unwrap().query_pairs().find(|(k, _)| k == "PlaySessionId").unwrap().1.into_owned();
    assert_ne!(ps(&session1), ps(&session2), "each track is its own transcoding");
}

#[tokio::test]
async fn tampered_links_never_reach_jellyfin() {
    let video = format!("jf-{MOVIE}-a1");
    let e = env(false, &[&video, &format!("jf-{EPISODE}")]).await;
    let url = master_url(&e, &video, "");
    let master = text(&get(&url).await.1);
    let good = links(&url, &master).remove(0);
    e.fake.clear();

    let signed = |path: &str| {
        let sig = e.state.tokens.tag("jellyfin-hls", &format!("{video}\n{path}"));
        format!("{}/media/{video}/hls/{sig}/{}?t={}", e.app, URL_SAFE_NO_PAD.encode(path), e.token)
    };
    let tampered_sig = {
        let (head, tail) = good.split_once("/hls/").unwrap();
        let (sig, rest) = tail.split_once('/').unwrap();
        let mut sig: Vec<char> = sig.chars().collect();
        sig[0] = if sig[0] == 'A' { 'B' } else { 'A' };
        format!("{head}/hls/{}/{rest}", sig.into_iter().collect::<String>())
    };
    for bad in [
        tampered_sig,
        signed(&format!("/Videos/{EPISODE}/main.m3u8")),
        signed("/Users"),
        signed(&format!("/Videos/{MOVIE}/../../System/Info")),
        good.replace(&e.token, "kaputt"),
        good.replace(&format!("/media/{video}/"), &format!("/media/jf-{EPISODE}/")),
        master_url(&e, "jf-ffffffffffffffffffffffffffffffff", ""),
        format!("{}/media/{video}/master.m3u8?t=kaputt", e.app),
    ] {
        let s = get(&bad).await.0;
        assert!(s == StatusCode::FORBIDDEN || s == StatusCode::NOT_FOUND, "{s} for {bad}");
    }
    assert!(e.fake.seen().is_empty(), "{:?}", e.fake.seen());
}

#[tokio::test]
async fn jellyfin_errors_stay_vague() {
    let video = format!("jf-{MOVIE}-a1");
    let e = env(false, &[&video]).await;
    *e.fake.fail.lock().unwrap() = Some(401);
    let (s, body) = get(&master_url(&e, &video, "")).await;
    assert_eq!(s, StatusCode::BAD_GATEWAY);
    let body = text(&body);
    assert!(body.contains("Jellyfin"), "{body}");
    no_secrets(&e, &body);
}

#[tokio::test]
async fn extras_subtitles_and_posters() {
    let video = format!("jf-{MOVIE}");
    let e = env(true, &[&video]).await;
    let (s, body) = get(&format!("{}/media/{video}/extras?t={}", e.app, e.token)).await;
    assert_eq!(s, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    no_secrets(&e, &text(&body));
    assert_eq!(v["chapters"], serde_json::json!([]));
    assert_eq!(v["storyboard"], serde_json::Value::Null);
    assert_eq!(v["subtitles"], serde_json::json!([{"lang": "3", "name": "Deutsch - SUBRIP", "auto": false}]));
    assert_eq!(v["audio"].as_array().unwrap().len(), 2, "viewer mode lists the tracks");
    assert_eq!(v["default_audio"], 1);

    let (s, body) = get(&format!("{}/media/{video}/subs/3?t={}", e.app, e.token)).await;
    assert_eq!(s, StatusCode::OK);
    assert!(text(&body).starts_with("WEBVTT"));
    assert_eq!(get(&format!("{}/media/{video}/subs/4?t={}", e.app, e.token)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&format!("{}/media/{video}/subs/x?t={}", e.app, e.token)).await.0, StatusCode::NOT_FOUND);

    assert_eq!(get(&format!("{}/thumb/{video}?t={}", e.app, e.token)).await, (StatusCode::OK, b"jpeg".to_vec()));
    assert_eq!(get(&format!("{}/thumb/jf-{EPISODE}?t={}", e.app, e.token)).await.0, StatusCode::FORBIDDEN, "not in this room");
    // the YouTube routes do not take Jellyfin ids
    for path in ["manifest.mpd", "137", "sb/0"] {
        assert_eq!(get(&format!("{}/media/{video}/{path}?t={}", e.app, e.token)).await.0, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn room_mode_extras_list_no_tracks() {
    let video = format!("jf-{MOVIE}-a2");
    let e = env(false, &[&video]).await;
    let v: serde_json::Value = serde_json::from_slice(&get(&format!("{}/media/{video}/extras?t={}", e.app, e.token)).await.1).unwrap();
    assert_eq!(v["audio"], serde_json::json!([]));
}

#[tokio::test]
async fn jellyfin_cannot_serve_pages_or_scripts_through_us() {
    let video = format!("jf-{MOVIE}-a1");
    let e = env(false, &[&video]).await;
    let url = master_url(&e, &video, "");
    let master = text(&get(&url).await.1);
    let variant = links(&url, &master).remove(0);
    let media = text(&get(&variant).await.1);
    let segment = links(&variant, &media).remove(1);
    *e.fake.content_type.lock().unwrap() = Some("text/html".into());
    let r = reqwest::get(&segment).await.unwrap();
    assert_eq!(r.headers()["content-type"], "application/octet-stream");
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
    *e.fake.content_type.lock().unwrap() = Some("image/svg+xml".into());
    let r = reqwest::get(format!("{}/thumb/{video}?t={}", e.app, e.token)).await.unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "SVG can carry scripts");
    *e.fake.content_type.lock().unwrap() = None;
    let r = reqwest::get(&segment).await.unwrap();
    assert_eq!(r.headers()["content-type"], "video/mp4");
}

/// Jellyfin guesses equal segment lengths when it does not know the key frames; copied video then
/// plays seconds away from the time the player shows. Only exact playlists may copy.
#[tokio::test]
async fn video_is_copied_only_when_the_segment_times_are_exact() {
    let video = format!("jf-{MOVIE}");
    let list = |times: &[&str]| {
        let segs: String = times.iter().enumerate().map(|(i, t)| format!("#EXTINF:{t}, nodesc\nhls1/main/{i}.mp4?a=1\n")).collect();
        format!("#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n{segs}#EXT-X-ENDLIST\n")
    };
    for (times, copies) in [(vec!["6.000000", "6.000000", "6.000000", "2.5"], false), (vec!["6.840000", "7.120000", "6.040000", "2.5"], true)] {
        let e = env(false, &[&video]).await;
        *e.fake.media_playlist.lock().unwrap() = Some(list(&times));
        assert_eq!(get(&master_url(&e, &video, "")).await.0, StatusCode::OK);
        let last = e.fake.paths().into_iter().rev().find(|p| p.contains("master.m3u8")).unwrap();
        assert_eq!(!last.contains("AllowVideoStreamCopy=false"), copies, "{times:?}: {last}");
        // looking at the list must not start a transcoding
        assert!(!e.fake.paths().iter().any(|p| p.contains("/hls1/")));
    }
}
