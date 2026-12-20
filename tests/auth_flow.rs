mod support;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use http_body_util::BodyExt;
use rusttogether::app::{AppState, Overrides, build_router};
use rusttogether::db::{Db, q};
use serde_json::{Value, json};
use support::*;
use tower::ServiceExt;

#[derive(Default)]
struct FakeDiscord {
    user_id: Mutex<String>,
    roles: Mutex<Option<Vec<String>>>,
    token_calls: Mutex<Vec<HashMap<String, String>>>,
}

async fn fake_discord(fd: Arc<FakeDiscord>) -> SocketAddr {
    let app = axum::Router::new()
        .route(
            "/oauth2/token",
            post(|State(fd): State<Arc<FakeDiscord>>, axum::Form(f): axum::Form<HashMap<String, String>>| async move {
                fd.token_calls.lock().unwrap().push(f);
                axum::Json(json!({"access_token": "at", "refresh_token": "rt", "expires_in": 604800, "token_type": "Bearer", "scope": "identify"}))
            }),
        )
        .route(
            "/users/@me",
            get(|State(fd): State<Arc<FakeDiscord>>, h: axum::http::HeaderMap| async move {
                assert_eq!(h["authorization"], "Bearer at");
                let id = fd.user_id.lock().unwrap().clone();
                axum::Json(json!({"id": id, "username": "paul", "global_name": "Paul", "avatar": "0123456789abcdef0123456789abcdef"}))
            }),
        )
        .route(
            "/users/@me/guilds/{gid}/member",
            get(|State(fd): State<Arc<FakeDiscord>>| async move {
                match fd.roles.lock().unwrap().clone() {
                    Some(r) => axum::Json(json!({"roles": r})).into_response(),
                    None => StatusCode::NOT_FOUND.into_response(),
                }
            }),
        )
        .with_state(fd);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    addr
}

struct Env {
    state: AppState,
    fd: Arc<FakeDiscord>,
    _dir: tempfile::TempDir,
}

async fn env(extra: &[(&str, &str)], user: &str) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let fd = Arc::new(FakeDiscord::default());
    *fd.user_id.lock().unwrap() = user.into();
    let addr = fake_discord(fd.clone()).await;
    let api = format!("http://{addr}");
    let mut vars = vec![("RT_DISCORD_API_BASE", api.as_str()), ("RT_ALLOWED_USER_IDS", "111")];
    vars.extend_from_slice(extra);
    let cfg = Arc::new(test_config(dir.path(), &vars));
    let state = AppState::new(cfg, Db::open_memory().unwrap(), Overrides::default()).await.unwrap();
    Env { state, fd, _dir: dir }
}

struct Resp {
    status: StatusCode,
    headers: HashMap<String, Vec<String>>,
    body: Vec<u8>,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
    fn header(&self, k: &str) -> &str {
        &self.headers[k][0]
    }
    fn cookie(&self, name: &str) -> Option<String> {
        self.headers.get("set-cookie")?.iter().find_map(|c| {
            let first = c.split(';').next()?;
            let (k, v) = first.split_once('=')?;
            (k == name).then(|| v.to_string())
        })
    }
}

async fn call(e: &Env, method: &str, uri: &str, cookie: Option<&str>, origin: Option<&str>, body: Option<Value>) -> Resp {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        req = req.header("cookie", c);
    }
    if let Some(o) = origin {
        req = req.header("origin", o);
    }
    let req = match body {
        Some(b) => req.header("content-type", "application/json").body(Body::from(b.to_string())).unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    let resp = build_router(e.state.clone()).oneshot(req).await.unwrap();
    let status = resp.status();
    let mut headers: HashMap<String, Vec<String>> = HashMap::new();
    for (k, v) in resp.headers() {
        headers.entry(k.to_string()).or_default().push(v.to_str().unwrap().to_string());
    }
    let body = resp.into_body().collect().await.unwrap().to_bytes().to_vec();
    Resp { status, headers, body }
}

const ORIGIN: &str = "http://localhost:8080";

/// Runs the OAuth dance and returns the session cookie header value.
async fn login(e: &Env) -> String {
    let r = call(e, "GET", "/auth/login", None, None, None).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let state = r.cookie("rt_oauth").unwrap();
    let r = call(e, "GET", &format!("/auth/callback?code=abc&state={state}"), Some(&format!("rt_oauth={state}")), None, None).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(r.header("location"), "http://localhost:8080/");
    format!("rt_session={}", r.cookie("rt_session").unwrap())
}

#[tokio::test]
async fn login_redirects_with_state() {
    let e = env(&[], "111").await;
    let r = call(&e, "GET", "/auth/login", None, None, None).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let loc = r.header("location");
    assert!(loc.starts_with("https://discord.com/oauth2/authorize?"), "{loc}");
    assert!(loc.contains("client_id=cid"));
    assert!(loc.contains("scope=identify"));
    assert!(!loc.contains("guilds.members.read"));
    assert!(loc.contains("redirect_uri=http%3A%2F%2Flocalhost%3A8080%2Fauth%2Fcallback"));
    let state = r.cookie("rt_oauth").unwrap();
    assert!(loc.contains(&format!("state={state}")));
    let e = env(&[("RT_GUILD_ID", "5"), ("RT_ROLE_ID", "6")], "111").await;
    let r = call(&e, "GET", "/auth/login", None, None, None).await;
    assert!(r.header("location").contains("guilds.members.read"));
}

#[tokio::test]
async fn callback_creates_session_for_allowed_user() {
    let e = env(&[], "111").await;
    let cookie = login(&e).await;
    let calls = e.fd.token_calls.lock().unwrap().clone();
    assert_eq!(calls[0]["grant_type"], "authorization_code");
    assert_eq!(calls[0]["code"], "abc");
    assert_eq!(calls[0]["redirect_uri"], "http://localhost:8080/auth/callback");
    let me = call(&e, "GET", "/api/me", Some(&cookie), None, None).await.json();
    assert_eq!(me["logged_in"], true);
    assert_eq!(me["name"], "Paul");
    assert_eq!(me["can_create"], true);
    assert_eq!(me["avatar"], "http://localhost:8080/avatar/111/0123456789abcdef0123456789abcdef");
    let anon = call(&e, "GET", "/api/me", None, None, None).await.json();
    assert_eq!(anon["logged_in"], false);
}

#[tokio::test]
async fn callback_rejects_bad_state() {
    let e = env(&[], "111").await;
    let r = call(&e, "GET", "/auth/login", None, None, None).await;
    let state = r.cookie("rt_oauth").unwrap();
    let r = call(&e, "GET", &format!("/auth/callback?code=abc&state={state}"), Some("rt_oauth=other"), None, None).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = call(&e, "GET", "/auth/callback?code=abc&state=forged", Some("rt_oauth=forged"), None, None).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    // state is single-use
    let r = call(&e, "GET", &format!("/auth/callback?code=abc&state={state}"), Some(&format!("rt_oauth={state}")), None, None).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let r = call(&e, "GET", &format!("/auth/callback?code=abc&state={state}"), Some(&format!("rt_oauth={state}")), None, None).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn disallowed_user_cannot_create() {
    let e = env(&[], "222").await;
    let cookie = login(&e).await;
    let me = call(&e, "GET", "/api/me", Some(&cookie), None, None).await.json();
    assert_eq!(me["can_create"], false);
    let r = call(&e, "POST", "/api/rooms", Some(&cookie), Some(ORIGIN), Some(json!({"name": "X"}))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(r.json()["error"], "Du darfst keine Räume erstellen");
}

#[tokio::test]
async fn role_grants_permission() {
    let e = env(&[("RT_GUILD_ID", "5"), ("RT_ROLE_ID", "6")], "333").await;
    *e.fd.roles.lock().unwrap() = Some(vec!["9".into(), "6".into()]);
    let cookie = login(&e).await;
    let me = call(&e, "GET", "/api/me", Some(&cookie), None, None).await.json();
    assert_eq!(me["can_create"], true);
    let e = env(&[("RT_GUILD_ID", "5"), ("RT_ROLE_ID", "6")], "333").await;
    *e.fd.roles.lock().unwrap() = None; // not a member of the guild
    let cookie = login(&e).await;
    let me = call(&e, "GET", "/api/me", Some(&cookie), None, None).await.json();
    assert_eq!(me["can_create"], false);
}

#[tokio::test]
async fn room_crud_api() {
    let e = env(&[], "111").await;
    let cookie = login(&e).await;
    let r = call(&e, "POST", "/api/rooms", Some(&cookie), Some(ORIGIN), Some(json!({"name": "  Filmabend  "}))).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", String::from_utf8_lossy(&r.body));
    let room = r.json();
    assert_eq!(room["name"], "Filmabend");
    let id = room["id"].as_i64().unwrap();
    let list = call(&e, "GET", "/api/rooms", Some(&cookie), None, None).await.json();
    assert_eq!(list.as_array().unwrap().len(), 1);
    let url = list[0]["invite_url"].as_str().unwrap().to_string();
    let token = url.rsplit('/').next().unwrap().to_string();
    assert!(url.starts_with("http://localhost:8080/r/"));
    assert_eq!(token.len(), 22);
    assert_eq!(list[0]["online"], 0);
    let j = call(&e, "GET", &format!("/api/join/{token}"), None, None, None).await;
    assert_eq!(j.json()["room_name"], "Filmabend");
    assert_eq!(call(&e, "GET", "/api/join/nope", None, None, None).await.status, StatusCode::NOT_FOUND);
    let r = call(&e, "POST", &format!("/api/rooms/{id}/invite"), Some(&cookie), Some(ORIGIN), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_ne!(r.json()["invite_url"].as_str().unwrap(), url);
    assert_eq!(call(&e, "GET", &format!("/api/join/{token}"), None, None, None).await.status, StatusCode::NOT_FOUND);
    // invalid names
    let r = call(&e, "POST", "/api/rooms", Some(&cookie), Some(ORIGIN), Some(json!({"name": "   "}))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = call(&e, "POST", "/api/rooms", Some(&cookie), Some(ORIGIN), Some(json!({"name": "x".repeat(61)}))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    // someone else cannot delete it
    let e2_cookie = {
        *e.fd.user_id.lock().unwrap() = "999".into();
        login(&e).await
    };
    let r = call(&e, "DELETE", &format!("/api/rooms/{id}"), Some(&e2_cookie), Some(ORIGIN), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = call(&e, "DELETE", &format!("/api/rooms/{id}"), Some(&cookie), Some(ORIGIN), None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let list = call(&e, "GET", "/api/rooms", Some(&cookie), None, None).await.json();
    assert!(list.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn csrf_blocked() {
    let e = env(&[], "111").await;
    let cookie = login(&e).await;
    let r = call(&e, "POST", "/api/rooms", Some(&cookie), Some("https://evil.example"), Some(json!({"name": "X"}))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = call(&e, "POST", "/api/rooms", Some(&cookie), None, Some(json!({"name": "X"}))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn logout_ends_session() {
    let e = env(&[], "111").await;
    let cookie = login(&e).await;
    let r = call(&e, "POST", "/auth/logout", Some(&cookie), Some(ORIGIN), None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let me = call(&e, "GET", "/api/me", Some(&cookie), None, None).await.json();
    assert_eq!(me["logged_in"], false);
    assert_eq!(call(&e, "GET", "/api/rooms", Some(&cookie), None, None).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn random_name_endpoint() {
    let e = env(&[], "111").await;
    let r = call(&e, "GET", "/api/random-name", None, None, None).await;
    let n = r.json()["name"].as_str().unwrap().to_string();
    assert_eq!(n.split(' ').count(), 3);
}

#[tokio::test]
async fn avatar_rejects_bad_hash() {
    let e = env(&[], "111").await;
    assert_eq!(call(&e, "GET", "/avatar/111/..%2Fetc", None, None, None).await.status, StatusCode::NOT_FOUND);
    assert_eq!(call(&e, "GET", "/avatar/abc/0123456789abcdef0123456789abcdef", None, None, None).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn role_rechecked_after_ten_minutes() {
    let e = env(&[("RT_GUILD_ID", "5"), ("RT_ROLE_ID", "6")], "333").await;
    *e.fd.roles.lock().unwrap() = Some(vec!["6".into()]);
    let cookie = login(&e).await;
    assert_eq!(call(&e, "GET", "/api/me", Some(&cookie), None, None).await.json()["can_create"], true);
    *e.fd.roles.lock().unwrap() = Some(vec![]);
    // within 10 minutes the stored value is used
    assert_eq!(call(&e, "GET", "/api/me", Some(&cookie), None, None).await.json()["can_create"], true);
    let sid = cookie.trim_start_matches("rt_session=").to_string();
    let old = rusttogether::util::now_unix() as i64 - 700;
    e.state
        .db
        .call(move |c| {
            q::update_session_role(c, &sid, true, old)?;
            q::update_session_tokens(c, &sid, "at", "rt", old)
        })
        .await
        .unwrap();
    assert_eq!(call(&e, "GET", "/api/me", Some(&cookie), None, None).await.json()["can_create"], false);
    let calls = e.fd.token_calls.lock().unwrap().clone();
    assert_eq!(calls.last().unwrap()["grant_type"], "refresh_token");
    assert_eq!(calls.last().unwrap()["refresh_token"], "rt");
}

#[tokio::test]
async fn shared_rooms_visible_to_other_watchmasters() {
    let e = env(&[("RT_ALLOWED_USER_IDS", "111,222")], "111").await;
    let owner = login(&e).await;
    let r = call(&e, "POST", "/api/rooms", Some(&owner), Some(ORIGIN), Some(json!({"name": "Filmabend"}))).await;
    let room = r.json();
    assert_eq!(room["mine"], true);
    assert_eq!(room["shared"], false);
    let id = room["id"].as_i64().unwrap();

    *e.fd.user_id.lock().unwrap() = "222".into();
    let other = login(&e).await;
    *e.fd.user_id.lock().unwrap() = "999".into();
    let guest = login(&e).await;

    // private by default
    let list = call(&e, "GET", "/api/rooms", Some(&other), None, None).await.json();
    assert!(list.as_array().unwrap().is_empty());

    // only the owner may share it
    let patch = |cookie: String, body: Value| {
        let e = &e;
        async move { call(e, "PATCH", &format!("/api/rooms/{id}"), Some(&cookie), Some(ORIGIN), Some(body)).await }
    };
    assert_eq!(patch(other.clone(), json!({"shared": true})).await.status, StatusCode::NOT_FOUND);
    assert!(patch(owner.clone(), json!({"shared": "ja"})).await.status.is_client_error());
    let r = call(&e, "PATCH", &format!("/api/rooms/{id}"), Some(&owner), None, Some(json!({"shared": true}))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "PATCH needs the same-origin check");
    let r = patch(owner.clone(), json!({"shared": true})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(r.json()["shared"], true);

    // other WatchMasters see it, with owner name and link, but not as theirs
    let list = call(&e, "GET", "/api/rooms", Some(&other), None, None).await.json();
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["mine"], false);
    assert_eq!(list[0]["shared"], true);
    assert_eq!(list[0]["owner"], "Paul");
    assert!(list[0]["invite_url"].as_str().unwrap().starts_with("http://localhost:8080/r/"));
    // ... but cannot manage it
    let r = call(&e, "POST", &format!("/api/rooms/{id}/invite"), Some(&other), Some(ORIGIN), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = call(&e, "DELETE", &format!("/api/rooms/{id}"), Some(&other), Some(ORIGIN), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // people who may not create rooms see nothing
    let list = call(&e, "GET", "/api/rooms", Some(&guest), None, None).await.json();
    assert!(list.as_array().unwrap().is_empty());

    // the owner still sees it as theirs; unsharing hides it again
    let list = call(&e, "GET", "/api/rooms", Some(&owner), None, None).await.json();
    assert_eq!(list[0]["mine"], true);
    assert_eq!(patch(owner.clone(), json!({"shared": false})).await.status, StatusCode::OK);
    let list = call(&e, "GET", "/api/rooms", Some(&other), None, None).await.json();
    assert!(list.as_array().unwrap().is_empty());
}

/// OAuth dance for whoever the fake Discord currently returns, starting from `login_uri`; returns (location, cookie).
async fn login_via(e: &Env, login_uri: &str) -> (String, String) {
    let r = call(e, "GET", login_uri, None, None, None).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let state = r.cookie("rt_oauth").unwrap();
    let r = call(e, "GET", &format!("/auth/callback?code=abc&state={state}"), Some(&format!("rt_oauth={state}")), None, None).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    (r.header("location").to_string(), format!("rt_session={}", r.cookie("rt_session").unwrap()))
}

#[tokio::test]
async fn login_returns_to_the_room() {
    let e = env(&[], "222").await;
    let (loc, cookie) = login_via(&e, "/auth/login?next=r/Ab_c-9").await;
    assert_eq!(loc, "http://localhost:8080/r/Ab_c-9");
    // a guest with Discord is logged in but no WatchMaster
    let me = call(&e, "GET", "/api/me", Some(&cookie), None, None).await.json();
    assert_eq!((me["logged_in"].as_bool(), me["can_create"].as_bool()), (Some(true), Some(false)));
    for bad in ["https://evil.example/", "//evil.example", "r/../admin", "r/a%2Fb", "admin", "r/", "/r/abc"] {
        let uri = format!("/auth/login?next={}", bad.replace('/', "%2F").replace(':', "%3A"));
        let (loc, _) = login_via(&e, &uri).await;
        assert_eq!(loc, "http://localhost:8080/", "{bad}");
    }
}

const ADMIN: &str = "479277901171392532";
const FRIEND: &str = "222222222222222222";

#[tokio::test]
async fn admin_manages_watchmasters_without_restart() {
    let e = env(&[], FRIEND).await;
    let friend = login(&e).await;
    let me = call(&e, "GET", "/api/me", Some(&friend), None, None).await.json();
    assert_eq!((me["can_create"].as_bool(), me["admin"].as_bool()), (Some(false), Some(false)));
    assert_eq!(call(&e, "GET", "/api/admin", Some(&friend), None, None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(call(&e, "GET", "/api/admin", None, None, None).await.status, StatusCode::UNAUTHORIZED);

    *e.fd.user_id.lock().unwrap() = ADMIN.into();
    let admin = login(&e).await;
    let me = call(&e, "GET", "/api/me", Some(&admin), None, None).await.json();
    assert_eq!((me["can_create"].as_bool(), me["admin"].as_bool()), (Some(true), Some(true)));

    assert_eq!(call(&e, "GET", "/admin", Some(&friend), None, None).await.status, StatusCode::FORBIDDEN);
    let page = call(&e, "GET", "/admin", Some(&admin), None, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&page.body).contains("js/admin.js"));
    let a = call(&e, "GET", "/api/admin", Some(&admin), None, None).await.json();
    assert_eq!(a["admins"][0]["id"], ADMIN);
    assert_eq!(a["configured"][0]["id"], "111");
    assert_eq!(a["watchmasters"].as_array().unwrap().len(), 0);
    // the friend logged in before, so the admin can pick them without knowing the id
    let known = a["known"].as_array().unwrap();
    assert_eq!(known.len(), 1, "{a}");
    assert_eq!((known[0]["id"].as_str(), known[0]["name"].as_str()), (Some(FRIEND), Some("Paul")));
    assert_eq!(a["settings"]["cache_ttl_minutes"], 60);
    assert_eq!(a["settings"]["room_idle_days"], 30);

    let add = json!({"id": FRIEND, "note": "  Kumpel  "});
    assert_eq!(call(&e, "POST", "/api/admin/watchmasters", Some(&admin), None, Some(add.clone())).await.status, StatusCode::FORBIDDEN);
    assert_eq!(call(&e, "POST", "/api/admin/watchmasters", Some(&friend), Some(ORIGIN), Some(add.clone())).await.status, StatusCode::FORBIDDEN);
    for bad in ["abc", "12", "", "99999999999999999999999", "-222222222222222222"] {
        let r = call(&e, "POST", "/api/admin/watchmasters", Some(&admin), Some(ORIGIN), Some(json!({"id": bad}))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let r = call(&e, "POST", "/api/admin/watchmasters", Some(&admin), Some(ORIGIN), Some(add)).await;
    assert_eq!(r.status, StatusCode::OK);
    let a = r.json();
    assert_eq!(a["watchmasters"][0]["id"], FRIEND);
    assert_eq!(a["watchmasters"][0]["name"], "Paul");
    assert_eq!(a["watchmasters"][0]["note"], "Kumpel");
    assert_eq!(a["known"].as_array().unwrap().len(), 0);

    let reloaded = rusttogether::settings::LiveSettings::load(&e.state.cfg, &e.state.db).await.unwrap();
    assert!(reloaded.is_listed_watchmaster(FRIEND.parse().unwrap()));
    assert_eq!(call(&e, "GET", "/admin", Some(&friend), None, None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(call(&e, "GET", "/api/admin", Some(&friend), None, None).await.status, StatusCode::FORBIDDEN);
    // takes effect for the existing session at once
    let me = call(&e, "GET", "/api/me", Some(&friend), None, None).await.json();
    assert_eq!(me["can_create"], true);
    let r = call(&e, "POST", "/api/rooms", Some(&friend), Some(ORIGIN), Some(json!({"name": "Freitag"}))).await;
    assert_eq!(r.status, StatusCode::CREATED);

    let r = call(&e, "DELETE", &format!("/api/admin/watchmasters/{FRIEND}"), Some(&admin), Some(ORIGIN), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["watchmasters"].as_array().unwrap().len(), 0);
    let r = call(&e, "DELETE", &format!("/api/admin/watchmasters/{FRIEND}"), Some(&admin), Some(ORIGIN), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let me = call(&e, "GET", "/api/me", Some(&friend), None, None).await.json();
    assert_eq!(me["can_create"], false);
    // their room survives and stays theirs
    let rooms = call(&e, "GET", "/api/rooms", Some(&friend), None, None).await.json();
    assert_eq!(rooms.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn admin_settings_apply_while_running() {
    let e = env(&[], ADMIN).await;
    let admin = login(&e).await;
    let r = call(
        &e,
        "PATCH",
        "/api/admin/settings",
        Some(&admin),
        Some(ORIGIN),
        Some(json!({"cache_ttl_minutes": 15, "room_idle_days": 7})),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["settings"], json!({"cache_ttl_minutes": 15, "room_idle_days": 7}));
    assert_eq!(e.state.live.cache_ttl_secs(), 900);
    assert_eq!(e.state.live.room_idle_days(), 7);
    // only the given field changes
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({"room_idle_days": 0}))).await;
    assert_eq!(r.json()["settings"], json!({"cache_ttl_minutes": 15, "room_idle_days": 0}));
    for bad in [json!({"cache_ttl_minutes": 20000}), json!({"room_idle_days": 366}), json!({"room_idle_days": -1})] {
        let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(bad.clone())).await;
        assert!(r.status.is_client_error(), "{bad}");
    }
    assert_eq!(e.state.live.cache_ttl_secs(), 900);
    // survives a restart
    let reloaded = rusttogether::settings::LiveSettings::load(&e.state.cfg, &e.state.db).await.unwrap();
    assert_eq!((reloaded.cache_ttl_secs(), reloaded.room_idle_days()), (900, 0));
}

#[tokio::test]
async fn unused_rooms_are_deleted() {
    let e = env(&[], "111").await;
    let cookie = login(&e).await;
    let mut ids = Vec::new();
    for name in ["Alt", "Neu"] {
        let r = call(&e, "POST", "/api/rooms", Some(&cookie), Some(ORIGIN), Some(json!({"name": name}))).await;
        ids.push(r.json()["id"].as_i64().unwrap());
    }
    let now = rusttogether::util::now_unix() as i64;
    let (old, fresh) = (ids[0], ids[1]);
    e.state.db.call(move |c| { q::touch_room(c, old, now - 31 * 86_400)?; q::touch_room(c, fresh, now - 29 * 86_400) }).await.unwrap();
    e.state.live.set_room_idle_days(0);
    assert!(e.state.sweep_rooms().await.is_empty());
    e.state.live.set_room_idle_days(30);
    assert_eq!(e.state.sweep_rooms().await, vec!["Alt".to_string()]);
    let rooms = call(&e, "GET", "/api/rooms", Some(&cookie), None, None).await.json();
    assert_eq!(rooms.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect::<Vec<_>>(), vec!["Neu"]);
}

#[tokio::test]
async fn cancelled_login_returns_to_the_room() {
    let e = env(&[], "222").await;
    let r = call(&e, "GET", "/auth/login?next=r/tok", None, None, None).await;
    let state = r.cookie("rt_oauth").unwrap();
    let r = call(&e, "GET", &format!("/auth/callback?error=access_denied&state={state}"), None, None, None).await;
    assert_eq!(r.header("location"), "http://localhost:8080/");
    let r = call(&e, "GET", &format!("/auth/callback?error=access_denied&state={state}"),
        Some(&format!("rt_oauth={state}")), None, None).await;
    assert_eq!((r.status, r.header("location")), (StatusCode::SEE_OTHER, "http://localhost:8080/r/tok"));
    let r = call(&e, "GET", "/auth/callback?error=access_denied", None, None, None).await;
    assert_eq!(r.header("location"), "http://localhost:8080/");
}
