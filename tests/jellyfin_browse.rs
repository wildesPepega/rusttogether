mod support;

use std::sync::Arc;

use reqwest::StatusCode;
use rusttogether::app::{AppState, Overrides};
use serde_json::{Value, json};
use support::jellyfin::*;
use support::{TEST_ADMIN, spawn_app, test_config};

const ORIGIN: &str = "http://localhost:8080";

struct Env {
    base: String,
    app: String,
    state: AppState,
    admin: String,
    friend: String,
    _dir: tempfile::TempDir,
}

async fn env(configured: bool) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Arc::new(test_config(dir.path(), &[]));
    let db = support::ready_db();
    let state = AppState::new(cfg, db.clone(), Overrides::default()).await.unwrap();
    let (base, _fake) = fake_jellyfin().await;
    if configured {
        store(&state, &base, false);
    }
    let addr = spawn_app(state.clone()).await;
    // a logged-in account that is no admin
    state.live.update_text(|t| t.login_watchmasters_only = false);
    Env { base, app: format!("http://{addr}"), admin: session_cookie(&db, TEST_ADMIN), friend: session_cookie(&db, 222222222222222222), state, _dir: dir }
}

async fn get(e: &Env, path: &str, cookie: Option<&str>) -> (StatusCode, String) {
    let mut rb = reqwest::Client::new().get(format!("{}{path}", e.app));
    if let Some(c) = cookie {
        rb = rb.header("cookie", c);
    }
    let r = rb.send().await.unwrap();
    (r.status(), r.text().await.unwrap())
}

fn no_secrets(e: &Env, body: &str) {
    for secret in [KEY, USER, e.base.as_str(), "127.0.0.1"] {
        assert!(!body.contains(secret), "{secret} in {body}");
    }
}

#[tokio::test]
async fn admin_browses_libraries_series_and_episodes() {
    let e = env(true).await;
    let (s, body) = get(&e, "/api/jellyfin/browse", Some(&e.admin)).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    no_secrets(&e, &body);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["audio_per_viewer"], false);
    let titles: Vec<&str> = v["items"].as_array().unwrap().iter().map(|i| i["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Filme", "Serien"]);
    assert_eq!(v["items"][1]["id"], SHOWS);

    let (_, body) = get(&e, &format!("/api/jellyfin/browse?parent={SEASON}"), Some(&e.admin)).await;
    no_secrets(&e, &body);
    let v: Value = serde_json::from_str(&body).unwrap();
    let ep = &v["items"][0];
    assert_eq!(ep["id"], format!("jf-{EPISODE}"));
    assert_eq!(ep["title"], "Testserie – S01E02 – Pilot");
    assert_eq!((ep["kind"].as_str(), ep["playable"].as_bool(), ep["duration"].as_f64()), (Some("episode"), Some(true), Some(1500.0)));
    assert_eq!(ep["poster"], format!("api/jellyfin/poster/{EPISODE}"));

    let (_, body) = get(&e, "/api/jellyfin/browse?q=testfilm", Some(&e.admin)).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["items"][0]["id"], format!("jf-{MOVIE}"));

    let (s, body) = get(&e, &format!("/api/jellyfin/poster/{SERIES}"), Some(&e.admin)).await;
    assert_eq!((s, body.as_str()), (StatusCode::OK, "jpeg"));
}

#[tokio::test]
async fn admin_sees_audio_tracks_with_german_preselected() {
    let e = env(true).await;
    let (s, body) = get(&e, &format!("/api/jellyfin/item/jf-{MOVIE}"), Some(&e.admin)).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    no_secrets(&e, &body);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["default_audio"], 1);
    assert_eq!(v["audio"][1], json!({"index": 2, "lang": "eng", "name": "English - AAC - Stereo", "default": true}));
}

#[tokio::test]
async fn only_admins_browse() {
    let e = env(true).await;
    for path in ["/api/jellyfin/browse", &format!("/api/jellyfin/item/jf-{MOVIE}"), &format!("/api/jellyfin/poster/{MOVIE}")] {
        assert_eq!(get(&e, path, Some(&e.friend)).await.0, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(get(&e, path, None).await.0, StatusCode::UNAUTHORIZED, "{path}");
    }
}

#[tokio::test]
async fn bad_ids_and_missing_setup() {
    let e = env(true).await;
    for path in ["/api/jellyfin/browse?parent=..%2FSystem%2FInfo", "/api/jellyfin/item/dQw4w9WgXcQ", "/api/jellyfin/poster/xyz"] {
        assert_eq!(get(&e, path, Some(&e.admin)).await.0, StatusCode::BAD_REQUEST, "{path}");
    }
    let e = env(false).await;
    let (s, body) = get(&e, "/api/jellyfin/browse", Some(&e.admin)).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert!(body.contains("Jellyfin ist nicht eingerichtet"), "{body}");
}

#[tokio::test]
async fn admin_page_lists_jellyfin_users_before_saving() {
    let e = env(false).await;
    let post = |cookie: &str, body: Value| {
        reqwest::Client::new()
            .post(format!("{}/api/admin/jellyfin/users", e.app))
            .header("cookie", cookie)
            .header("origin", ORIGIN)
            .json(&body)
            .send()
    };
    let r = post(&e.admin, json!({"url": e.base, "key": KEY})).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.json::<Value>().await.unwrap(), json!([{"id": USER, "name": "Paula"}]));
    let r = post(&e.admin, json!({"url": e.base, "key": "falsch"})).await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_GATEWAY);
    let body = r.text().await.unwrap();
    assert!(body.contains("Jellyfin lehnt den Schlüssel ab") && !body.contains("falsch"), "{body}");
    // an empty key means the stored one
    store(&e.state, &e.base, false);
    let r = post(&e.admin, json!({"url": "", "key": ""})).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(post(&e.friend, json!({"url": e.base, "key": KEY})).await.unwrap().status(), StatusCode::FORBIDDEN);
    // the stored key never goes to another address
    let (other, other_fake) = fake_jellyfin().await;
    let r = post(&e.admin, json!({"url": other, "key": ""})).await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert!(other_fake.seen().is_empty());
}

#[tokio::test]
async fn a_new_address_needs_the_key_again() {
    let e = env(true).await;
    let patch = |body: Value| {
        reqwest::Client::new()
            .patch(format!("{}/api/admin/settings", e.app))
            .header("cookie", &e.admin)
            .header("origin", ORIGIN)
            .json(&body)
            .send()
    };
    let r = patch(json!({"jellyfin_url": "https://elsewhere.example"})).await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert!(r.text().await.unwrap().contains("API-Schlüssel"));
    assert_eq!(e.state.live.jellyfin_settings().url, e.base);
    // same address (other spelling) keeps the key
    let r = patch(json!({"jellyfin_url": format!("{}/", e.base), "jellyfin_bitrate": 9})).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(e.state.live.jellyfin_settings().key, KEY);
    // new address with a new key is fine
    let r = patch(json!({"jellyfin_url": "https://elsewhere.example", "jellyfin_key": "newKEY123"})).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}

async fn post_admin(e: &Env, cookie: &str, path: &str, body: Value) -> (StatusCode, String) {
    let r = reqwest::Client::new()
        .post(format!("{}{path}", e.app))
        .header("cookie", cookie)
        .header("origin", ORIGIN)
        .json(&body)
        .send()
        .await
        .unwrap();
    (r.status(), r.text().await.unwrap())
}

#[tokio::test]
async fn quick_connect_signs_in_a_normal_jellyfin_user() {
    let e = env(false).await;
    let (base, fake) = fake_jellyfin().await;
    let (s, body) = post_admin(&e, &e.admin, "/api/admin/jellyfin/quickconnect", json!({"url": base})).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert!(!body.contains(QC_SECRET), "{body}");
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["code"], QC_CODE);

    let (s, body) = post_admin(&e, &e.admin, "/api/admin/jellyfin/quickconnect/poll", json!({})).await;
    assert_eq!((s, serde_json::from_str::<Value>(&body).unwrap()["state"].as_str()), (StatusCode::OK, Some("waiting")));
    assert!(e.state.live.jellyfin().is_none());

    fake.qc_approved.store(true, std::sync::atomic::Ordering::SeqCst);
    let (s, body) = post_admin(&e, &e.admin, "/api/admin/jellyfin/quickconnect/poll", json!({})).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    for secret in [QC_SECRET, USER_TOKEN] {
        assert!(!body.contains(secret), "{body}");
    }
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["state"], "done");
    assert_eq!(v["settings"]["jellyfin"]["user_name"], "Paula");
    assert_eq!(v["settings"]["jellyfin"]["key_set"], true);
    let conn = e.state.live.jellyfin().unwrap();
    assert_eq!((conn.key.as_str(), conn.user.as_str()), (USER_TOKEN, USER));
    // survives a restart
    let reloaded = rusttogether::settings::LiveSettings::load(&e.state.cfg, &e.state.db).await.unwrap();
    assert_eq!(reloaded.jellyfin_settings().user_name, "Paula");

    // the user's token browses like a key
    let (s, body) = get(&e, "/api/jellyfin/browse", Some(&e.admin)).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert!(!body.contains(USER_TOKEN));
    // a second poll has nothing left to wait for
    let (s, _) = post_admin(&e, &e.admin, "/api/admin/jellyfin/quickconnect/poll", json!({})).await;
    assert_eq!(s, StatusCode::CONFLICT);
}

#[tokio::test]
async fn quick_connect_switched_off_or_not_allowed() {
    let e = env(false).await;
    let (base, fake) = fake_jellyfin().await;
    fake.qc_disabled.store(true, std::sync::atomic::Ordering::SeqCst);
    let (s, body) = post_admin(&e, &e.admin, "/api/admin/jellyfin/quickconnect", json!({"url": base})).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert!(body.contains("Quick Connect ist auf diesem Jellyfin ausgeschaltet"), "{body}");
    let (s, _) = post_admin(&e, &e.friend, "/api/admin/jellyfin/quickconnect", json!({"url": base})).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = post_admin(&e, &e.friend, "/api/admin/jellyfin/quickconnect/poll", json!({})).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = post_admin(&e, &e.admin, "/api/admin/jellyfin/quickconnect", json!({"url": "ftp://x"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}
