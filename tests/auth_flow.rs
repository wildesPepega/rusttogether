mod support;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path, State};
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
    env_db(extra, user, support::ready_db()).await
}

/// The admin lets every Discord account log in.
async fn env_open(extra: &[(&str, &str)], user: &str) -> Env {
    let e = env(extra, user).await;
    e.state.live.update_text(|t| t.login_watchmasters_only = false);
    e
}

async fn env_db(extra: &[(&str, &str)], user: &str, db: Db) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let fd = Arc::new(FakeDiscord::default());
    *fd.user_id.lock().unwrap() = user.into();
    let addr = fake_discord(fd.clone()).await;
    let api = format!("http://{addr}");
    let mut vars = vec![("RT_DISCORD_API_BASE", api.as_str()), ("RT_ALLOWED_USER_IDS", "111")];
    vars.extend_from_slice(extra);
    let cfg = Arc::new(test_config(dir.path(), &vars));
    let state = AppState::new(cfg, db, Overrides::default()).await.unwrap();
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
    let e = env_open(&[], "222").await;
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
    let e = env_open(&[("RT_GUILD_ID", "5"), ("RT_ROLE_ID", "6")], "333").await;
    *e.fd.roles.lock().unwrap() = None; // not a member of the guild
    let cookie = login(&e).await;
    let me = call(&e, "GET", "/api/me", Some(&cookie), None, None).await.json();
    assert_eq!(me["can_create"], false);
}

#[tokio::test]
async fn room_crud_api() {
    let e = env_open(&[], "111").await;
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
    let e = env_open(&[("RT_ALLOWED_USER_IDS", "111,222")], "111").await;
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
    let e = env_open(&[], "222").await;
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

#[tokio::test]
async fn only_watchmasters_log_in_except_for_a_room() {
    let e = env(&[], "111").await;
    let owner = login(&e).await;
    let mut rooms = Vec::new();
    for name in ["A", "B"] {
        let r = call(&e, "POST", "/api/rooms", Some(&owner), Some(ORIGIN), Some(json!({"name": name}))).await.json();
        rooms.push(r["invite_url"].as_str().unwrap().rsplit('/').next().unwrap().to_string());
    }
    *e.fd.user_id.lock().unwrap() = "222".into();
    // from the start page, and with a room that does not exist: turned away without a session
    for uri in ["/auth/login", "/auth/login?next=r/gibtsnicht", "/auth/login?next=setup"] {
        let state = call(&e, "GET", uri, None, None, None).await.cookie("rt_oauth").unwrap();
        let r = call(&e, "GET", &format!("/auth/callback?code=abc&state={state}"), Some(&format!("rt_oauth={state}")), None, None).await;
        assert_eq!(r.header("location"), "http://localhost:8080/?login_denied=222", "{uri}");
        assert_eq!(r.cookie("rt_session"), None, "{uri}");
    }
    // from a room: logged in there and nowhere else
    let (loc, guest) = login_via(&e, &format!("/auth/login?next=r/{}", rooms[0])).await;
    assert!(loc.ends_with(&rooms[0]));
    let me = async |q: &str, cookie: &str| call(&e, "GET", &format!("/api/me{q}"), Some(cookie), None, None).await.json();
    let there = me(&format!("?room={}", rooms[0]), &guest).await;
    assert_eq!((&there["logged_in"], &there["room_only"], &there["can_create"]), (&json!(true), &json!(true), &json!(false)));
    assert_eq!(me(&format!("?room={}", rooms[1]), &guest).await["logged_in"], false);
    assert_eq!(me("", &guest).await["logged_in"], false);
    assert_eq!(call(&e, "GET", "/api/rooms", Some(&guest), None, None).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&e, "POST", "/api/rooms", Some(&guest), Some(ORIGIN), Some(json!({"name": "X"}))).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(me(&format!("?room={}", rooms[0]), &owner).await["room_only"], false);
    // the leave button
    assert_eq!(call(&e, "POST", "/auth/logout", Some(&guest), Some(ORIGIN), None).await.status, StatusCode::NO_CONTENT);
    assert_eq!(me(&format!("?room={}", rooms[0]), &guest).await["logged_in"], false);
}

#[tokio::test]
async fn admin_opens_and_closes_the_login() {
    let e = env(&[], ADMIN).await;
    let admin = login(&e).await;
    let set = async |v: bool| call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({"login_watchmasters_only": v}))).await;
    assert_eq!(call(&e, "GET", "/api/admin", Some(&admin), None, None).await.json()["settings"]["login_watchmasters_only"], true);
    assert_eq!(set(false).await.json()["settings"]["login_watchmasters_only"], false);
    let again = rusttogether::settings::LiveSettings::load(&e.state.cfg, &e.state.db).await.unwrap();
    assert!(!again.text().login_watchmasters_only);
    *e.fd.user_id.lock().unwrap() = FRIEND.into();
    let friend = login(&e).await;
    let logged_in = async |c: &str| call(&e, "GET", "/api/me", Some(c), None, None).await.json()["logged_in"].clone();
    assert_eq!(logged_in(&friend).await, true);
    // switched on again: ends the login of everybody else at once
    set(true).await;
    assert_eq!((logged_in(&friend).await, logged_in(&admin).await), (json!(false), json!(true)));
}

const ADMIN: &str = "479277901171392532";
const FRIEND: &str = "222222222222222222";

#[tokio::test]
async fn admin_manages_watchmasters_without_restart() {
    let e = env_open(&[], FRIEND).await;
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
    let v = r.json()["settings"].clone();
    assert_eq!((v["cache_ttl_minutes"].as_u64(), v["room_idle_days"].as_u64()), (Some(15), Some(7)));
    assert_eq!(e.state.live.cache_ttl_secs(), 900);
    assert_eq!(e.state.live.room_idle_days(), 7);
    // only the given field changes
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({"room_idle_days": 0}))).await;
    let v = r.json()["settings"].clone();
    assert_eq!((v["cache_ttl_minutes"].as_u64(), v["room_idle_days"].as_u64()), (Some(15), Some(0)));
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({"klipy_key": " abc-DEF_123 "}))).await;
    assert_eq!(r.json()["settings"]["klipy_key"], "abc-DEF_123");
    for bad in [
        json!({"cache_ttl_minutes": 20000}),
        json!({"room_idle_days": 366}),
        json!({"room_idle_days": -1}),
        json!({"klipy_key": "<script>"}),
        json!({"unbekannt": 1}),
    ] {
        let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(bad.clone())).await;
        assert!(r.status.is_client_error(), "{bad}");
    }
    assert_eq!(e.state.live.cache_ttl_secs(), 900);
    // survives a restart
    let reloaded = rusttogether::settings::LiveSettings::load(&e.state.cfg, &e.state.db).await.unwrap();
    assert_eq!((reloaded.cache_ttl_secs(), reloaded.room_idle_days()), (900, 0));
}

#[tokio::test]
async fn admin_changes_rate_limits() {
    let e = env(&[("RT_LIMIT_CHAT", "9")], ADMIN).await;
    let admin = login(&e).await;
    let patch = async |v: serde_json::Value| {
        call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({"rate_limits": v}))).await
    };
    let find = |v: &serde_json::Value, key: &str| {
        v["settings"]["rate_limits"].as_array().unwrap().iter().find(|l| l["key"] == key).unwrap().clone()
    };
    let r = patch(json!({"code": 1})).await;
    assert_eq!(r.status, StatusCode::OK);
    let v = r.json();
    assert_eq!((&find(&v, "code")["value"], &find(&v, "code")["default"], &find(&v, "code")["fixed"]), (&json!(1), &json!(20), &json!(null)));
    assert_eq!((&find(&v, "chat")["value"], &find(&v, "chat")["fixed"]), (&json!(9), &json!("RT_LIMIT_CHAT")));
    // applies at once
    assert_eq!(call(&e, "GET", "/api/code/AAAAAA", None, None, None).await.status, StatusCode::NOT_FOUND);
    assert_eq!(call(&e, "GET", "/api/code/AAAAAA", None, None, None).await.status, StatusCode::TOO_MANY_REQUESTS);
    // one mistake: nothing changes
    for bad in [json!({"code": 5, "chat": 3}), json!({"code": 5, "downloads": 0}), json!({"code": 20000}), json!({"quatsch": 1}), json!({"code": -1})] {
        assert!(patch(bad.clone()).await.status.is_client_error(), "{bad}");
    }
    let again = rusttogether::limits::Limits::load(e.state.cfg.limits, &e.state.db).await.unwrap();
    assert_eq!(again.get(rusttogether::limits::Limit::Code), 1, "survives a restart");
    // null: back to the default
    assert_eq!(find(&patch(json!({"code": null})).await.json(), "code")["value"], 20);
    let again = rusttogether::limits::Limits::load(e.state.cfg.limits, &e.state.db).await.unwrap();
    assert_eq!(again.get(rusttogether::limits::Limit::Code), 20);
}

/// Join code lookup as the given visitor behind Cloudflare (the tunnel itself is 127.0.0.1).
async fn code_from(e: &Env, visitor: &str) -> StatusCode {
    let req = Request::builder().uri("/api/code/AAAAAA").header("cf-connecting-ip", visitor).body(Body::empty()).unwrap();
    build_router(e.state.clone()).oneshot(req).await.unwrap().status()
}

#[tokio::test]
async fn admin_switches_the_cloudflared_tunnel() {
    let e = env(&[("RT_LIMIT_CODE", "1")], ADMIN).await;
    let admin = login(&e).await;
    assert_eq!(code_from(&e, "8.8.8.1").await, StatusCode::NOT_FOUND);
    assert_eq!(code_from(&e, "8.8.8.2").await, StatusCode::TOO_MANY_REQUESTS, "off: the header does not count");
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({"cloudflared": true}))).await;
    let s = r.json()["settings"].clone();
    assert_eq!((&s["cloudflared"], &s["cloudflared_fixed"]), (&json!(true), &json!(null)));
    assert_eq!(code_from(&e, "8.8.8.1").await, StatusCode::NOT_FOUND);
    assert_eq!(code_from(&e, "8.8.8.2").await, StatusCode::NOT_FOUND);
    assert_eq!(code_from(&e, "8.8.8.2").await, StatusCode::TOO_MANY_REQUESTS);
    let again = rusttogether::settings::LiveSettings::load(&e.state.cfg, &e.state.db).await.unwrap();
    assert!(again.cloudflared(), "survives a restart");
}

#[tokio::test]
async fn cloudflared_from_the_configuration_is_fixed() {
    let e = env(&[("RT_CLOUDFLARED", "true")], ADMIN).await;
    let admin = login(&e).await;
    let s = call(&e, "GET", "/api/admin", Some(&admin), None, None).await.json()["settings"].clone();
    assert_eq!((&s["cloudflared"], &s["cloudflared_fixed"]), (&json!(true), &json!("RT_CLOUDFLARED")));
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({"cloudflared": false}))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(e.state.live.cloudflared());
}

#[tokio::test]
async fn admin_switches_events() {
    let e = env(&[], ADMIN).await;
    let admin = login(&e).await;
    let page = async || String::from_utf8(call(&e, "GET", "/", None, None, None).await.body).unwrap();
    let all = r#"<meta name="events" content="advent,easter,halloween,newyear,snow,valentine">"#;
    assert!(page().await.contains(all), "everything but the April joke");
    let set = async |v: Value| call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({"events": v}))).await;
    let r = set(json!({"snow": false, "april": true})).await;
    assert_eq!((&r.json()["settings"]["events"]["snow"], &r.json()["settings"]["events"]["april"]), (&json!(false), &json!(true)));
    assert!(page().await.contains(r#"content="advent,april,easter,halloween,newyear,valentine""#));
    assert_eq!(set(json!({"easter": false, "quatsch": true})).await.status, StatusCode::BAD_REQUEST);
    let again = rusttogether::settings::LiveSettings::load(&e.state.cfg, &e.state.db).await.unwrap();
    assert_eq!(rusttogether::events::enabled(&again.text().events), "advent,april,easter,halloween,newyear,valentine");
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

#[tokio::test]
async fn room_listing_password_and_join_code() {
    let e = env(&[], "111").await;
    let owner = login(&e).await;
    let room = call(&e, "POST", "/api/rooms", Some(&owner), Some(ORIGIN), Some(json!({"name": "Kino"}))).await.json();
    let id = room["id"].as_i64().unwrap();
    assert_eq!((room["listed"].as_bool(), room["password"].as_bool()), (Some(false), Some(false)));
    let code = room["join_code"].as_str().unwrap().to_string();
    assert_eq!(code.len(), 6);
    let token = room["invite_url"].as_str().unwrap().rsplit('/').next().unwrap().to_string();

    // nothing public yet
    assert_eq!(call(&e, "GET", "/api/public", None, None, None).await.json(), json!([]));
    // the code works from anywhere, any case, with a dash
    let lower = format!("{}-{}", &code[..3], &code[3..]).to_lowercase();
    let r = call(&e, "GET", &format!("/api/code/{lower}"), None, None, None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["url"], format!("http://localhost:8080/r/{token}"));
    assert_eq!(call(&e, "GET", "/api/code/ZZZZZZ", None, None, None).await.status, StatusCode::NOT_FOUND);

    let r = call(&e, "PATCH", &format!("/api/rooms/{id}"), Some(&owner), Some(ORIGIN), Some(json!({"listed": true, "password": "Popcorn"}))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", String::from_utf8_lossy(&r.body));
    let room = r.json();
    assert_eq!((room["listed"].as_bool(), room["password"].as_bool(), room["shared"].as_bool()), (Some(true), Some(true), Some(false)));
    let stored = e.state.db.call(move |c| q::room_by_id(c, id)).await.unwrap().unwrap();
    assert!(stored.password_hash.unwrap().starts_with("$argon2id$"), "never stored in plain text");

    let public = call(&e, "GET", "/api/public", None, None, None).await.json();
    assert_eq!(public.as_array().unwrap().len(), 1);
    assert_eq!(public[0]["name"], "Kino");
    assert_eq!(public[0]["password"], true);
    assert_eq!(public[0]["online"], 0);
    assert_eq!(public[0]["url"], format!("http://localhost:8080/r/{token}"));
    assert!(public[0].get("join_code").is_none() && public[0].get("id").is_none());
    let info = call(&e, "GET", &format!("/api/join/{token}"), None, None, None).await.json();
    assert_eq!(info["password"], true);
    // the owner gets in without it, so the name form does not ask
    let info = call(&e, "GET", &format!("/api/join/{token}"), Some(&owner), None, None).await.json();
    assert_eq!(info["password"], false);

    // a new code; the old one is gone
    let r = call(&e, "POST", &format!("/api/rooms/{id}/code"), Some(&owner), Some(ORIGIN), None).await;
    let new_code = r.json()["join_code"].as_str().unwrap().to_string();
    assert_ne!(new_code, code);
    assert_eq!(call(&e, "GET", &format!("/api/code/{code}"), None, None, None).await.status, StatusCode::NOT_FOUND);
    assert_eq!(call(&e, "GET", &format!("/api/code/{new_code}"), None, None, None).await.status, StatusCode::OK);

    for bad in [json!({"password": "x".repeat(101)}), json!({"listed": "ja"})] {
        let r = call(&e, "PATCH", &format!("/api/rooms/{id}"), Some(&owner), Some(ORIGIN), Some(bad.clone())).await;
        assert!(r.status.is_client_error(), "{bad}");
    }
    let r = call(&e, "PATCH", &format!("/api/rooms/{id}"), Some(&owner), Some(ORIGIN), Some(json!({"password": ""}))).await;
    assert_eq!(r.json()["password"], false);
    let r = call(&e, "PATCH", &format!("/api/rooms/{id}"), Some(&owner), Some(ORIGIN), Some(json!({"listed": false}))).await;
    assert_eq!(r.json()["listed"], false);
    assert_eq!(call(&e, "GET", "/api/public", None, None, None).await.json(), json!([]));
}

#[tokio::test]
async fn join_codes_cannot_be_guessed_fast() {
    let e = env(&[], "111").await;
    let mut limited = false;
    for _ in 0..40 {
        let r = call(&e, "GET", "/api/code/ABCDEF", None, None, None).await;
        if r.status == StatusCode::TOO_MANY_REQUESTS {
            limited = true;
            break;
        }
        assert_eq!(r.status, StatusCode::NOT_FOUND);
    }
    assert!(limited);
}

#[tokio::test]
async fn admin_decides_who_creates_rooms() {
    let e = env_open(&[], FRIEND).await;
    let friend = login(&e).await;
    *e.fd.user_id.lock().unwrap() = ADMIN.into();
    let admin = login(&e).await;
    let set = |mode: &str| json!({"room_creation": mode});
    let a = call(&e, "GET", "/api/admin", Some(&admin), None, None).await.json();
    assert_eq!(a["settings"]["room_creation"], "watchmasters");
    let anon = call(&e, "POST", "/api/rooms", None, Some(ORIGIN), Some(json!({"name": "Gast"}))).await;
    assert_eq!(anon.status, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&e, "GET", "/api/me", None, None, None).await.json()["can_create"], false);

    // everybody with Discord
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(set("discord"))).await;
    assert_eq!(r.json()["settings"]["room_creation"], "discord");
    assert_eq!(call(&e, "GET", "/api/me", Some(&friend), None, None).await.json()["can_create"], true);
    // logged out: the start page says whether a Discord login is enough
    assert_eq!(call(&e, "GET", "/api/me", None, None, None).await.json()["room_creation"], "discord");
    let r = call(&e, "POST", "/api/rooms", Some(&friend), Some(ORIGIN), Some(json!({"name": "Freund"}))).await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(call(&e, "POST", "/api/rooms", None, Some(ORIGIN), Some(json!({"name": "Gast"}))).await.status, StatusCode::UNAUTHORIZED);

    // everybody, also without login: the browser gets a key
    call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(set("everyone"))).await;
    assert_eq!(call(&e, "GET", "/api/me", None, None, None).await.json()["can_create"], true);
    let r = call(&e, "POST", "/api/rooms", None, Some(ORIGIN), Some(json!({"name": "Gast"}))).await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.json()["mine"], true);
    let guest = format!("rt_guest={}", r.cookie("rt_guest").expect("guest key cookie"));
    let id = r.json()["id"].as_i64().unwrap();
    let mine = call(&e, "GET", "/api/rooms", Some(&guest), None, None).await.json();
    assert_eq!(mine.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect::<Vec<_>>(), vec!["Gast"]);
    // the same browser keeps its key
    let r = call(&e, "POST", "/api/rooms", Some(&guest), Some(ORIGIN), Some(json!({"name": "Gast 2"}))).await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert!(r.cookie("rt_guest").is_none());
    let r = call(&e, "PATCH", &format!("/api/rooms/{id}"), Some(&guest), Some(ORIGIN), Some(json!({"listed": true}))).await;
    assert_eq!(r.json()["listed"], true);
    let other = "rt_guest=AAAAAAAAAAAAAAAAAAAAAA";
    assert_eq!(call(&e, "DELETE", &format!("/api/rooms/{id}"), Some(other), Some(ORIGIN), None).await.status, StatusCode::NOT_FOUND);
    assert_eq!(call(&e, "DELETE", &format!("/api/rooms/{id}"), Some(&friend), Some(ORIGIN), None).await.status, StatusCode::NOT_FOUND);
    assert_eq!(call(&e, "DELETE", &format!("/api/rooms/{id}"), Some(&guest), Some(ORIGIN), None).await.status, StatusCode::NO_CONTENT);

    // back to WatchMasters only: the friend's room stays theirs
    call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(set("watchmasters"))).await;
    assert_eq!(call(&e, "POST", "/api/rooms", Some(&friend), Some(ORIGIN), Some(json!({"name": "x"}))).await.status, StatusCode::FORBIDDEN);
    assert_eq!(call(&e, "GET", "/api/rooms", Some(&friend), None, None).await.json().as_array().unwrap().len(), 1);
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(set("alle"))).await;
    assert!(r.status.is_client_error());
}

#[tokio::test]
async fn guests_without_login_create_at_most_a_few_rooms() {
    let e = env(&[], ADMIN).await;
    e.state.live.update_text(|t| t.room_creation = rusttogether::settings::RoomCreation::Everyone);
    let mut created = 0;
    for i in 0..20 {
        let r = call(&e, "POST", "/api/rooms", None, Some(ORIGIN), Some(json!({"name": format!("R{i}")}))).await;
        if r.status != StatusCode::CREATED {
            assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
            break;
        }
        created += 1;
    }
    assert_eq!(created, 5);
}


/// A fake 7TV API: one user with an active set, one fixed set.
async fn fake_7tv() -> SocketAddr {
    let app = axum::Router::new()
        .route("/users/{id}", get(|Path(id): Path<String>| async move {
            match id.as_str() {
                "01FE9DRF000009TR6M9N941CYW" => axum::Json(json!({"display_name": "Streamer", "connections": [{"emote_set_id": "01JBFJ7JMP7ND89794FJBV34JV"}]})).into_response(),
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }))
        .route("/emote-sets/{id}", get(|Path(id): Path<String>| async move {
            match id.as_str() {
                "01JBFJ7JMP7ND89794FJBV34JV" => axum::Json(json!({"name": "Streamer-Set", "emotes": [{"id": "01AAA", "name": "Kappa2", "flags": 0}]})).into_response(),
                "global" => axum::Json(json!({"name": "Global", "emotes": [{"id": "01GGG", "name": "Glob", "flags": 0}]})).into_response(),
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    addr
}

#[tokio::test]
async fn admin_adds_7tv_emotes_without_restart() {
    let api = format!("http://{}", fake_7tv().await);
    let e = env(&[("RT_7TV_API", api.as_str())], ADMIN).await;
    let admin = login(&e).await;
    let names = |e: &Env| {
        let st = e.state.clone();
        async move { st.emotes.list().await.iter().map(|x| x.name.clone()).collect::<Vec<_>>() }
    };
    assert_eq!(names(&e).await, vec!["Glob"]);
    let add = |src: &str| json!({"source": src});
    let r = call(&e, "POST", "/api/admin/emote-sets", Some(&admin), Some(ORIGIN), Some(add("https://7tv.app/users/01FE9DRF000009TR6M9N941CYW"))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(r.json()["emote_sets"], json!([{"kind": "user", "id": "01FE9DRF000009TR6M9N941CYW", "name": "Streamer"}]));
    assert_eq!(names(&e).await, vec!["Kappa2", "Glob"]);
    for bad in ["https://7tv.app/users/01FE9DRF000009TR6M9N941CYW", "https://7tv.app/emote-sets/01ZZZ", "https://evil.example/x"] {
        let r = call(&e, "POST", "/api/admin/emote-sets", Some(&admin), Some(ORIGIN), Some(add(bad))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    // survives a restart
    let reloaded = rusttogether::settings::LiveSettings::load(&e.state.cfg, &e.state.db).await.unwrap();
    assert_eq!(reloaded.text().emote_sets.len(), 1);
    let r = call(&e, "DELETE", "/api/admin/emote-sets/user/01FE9DRF000009TR6M9N941CYW", Some(&admin), Some(ORIGIN), None).await;
    assert_eq!(r.json()["emote_sets"], json!([]));
    assert_eq!(names(&e).await, vec!["Glob"]);
}


// ---------- first start ----------

fn with_code(e: &Env, uri: &str) -> String {
    format!("{uri}{}code={}", if uri.contains('?') { "&" } else { "?" }, e.state.setup.code())
}

#[tokio::test]
async fn a_new_server_sends_everybody_to_the_setup() {
    let e = env_db(&[], ADMIN, Db::open_memory().unwrap()).await;
    for page in ["/", "/r/abc", "/admin"] {
        let r = call(&e, "GET", page, None, None, None).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{page}");
        assert_eq!(r.header("location"), "http://localhost:8080/setup");
    }
    let r = call(&e, "GET", "/api/rooms", None, None, None).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(r.json()["error"].as_str().unwrap().contains("eingerichtet"));
    assert_eq!(call(&e, "GET", "/setup", None, None, None).await.status, StatusCode::OK);
    assert_eq!(call(&e, "GET", "/static/js/main.js", None, None, None).await.status, StatusCode::OK);
    assert_eq!(call(&e, "GET", "/healthz", None, None, None).await.status, StatusCode::OK);
    assert_eq!(call(&e, "GET", "/api/me", None, None, None).await.status, StatusCode::OK);

    // the setup API needs the code from the console
    assert_eq!(call(&e, "GET", "/api/setup", None, None, None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(call(&e, "GET", "/api/setup?code=AAAA-BBBB-CCCC", None, None, None).await.status, StatusCode::FORBIDDEN);
    let code = e.state.setup.code().to_string();
    let typed = code.to_lowercase().replace('-', " ");
    let s = call(&e, "GET", &format!("/api/setup?code={}", typed.replace(' ', "%20")), None, None, None).await;
    assert_eq!(s.status, StatusCode::OK, "case and separators do not matter");
    let s = s.json();
    assert_eq!(s["discord"]["configured"], true);
    assert_eq!(s["discord"]["from_config"], true);
    assert_eq!(s["discord"]["redirect_url"], "http://localhost:8080/auth/callback");
    assert!(s["admin"].is_null());
    assert_eq!(s["me"]["logged_in"], false);
    assert_eq!(s["settings"]["room_creation"], "watchmasters");
    assert_eq!(s["settings"]["cache_ttl_minutes"], 60);
    assert!(!s.to_string().contains("\"secret\""), "the client secret stays on the server");

    // admin: whoever logs in with Discord and claims it
    let admin_uri = with_code(&e, "/api/setup/admin");
    assert_eq!(call(&e, "POST", &admin_uri, None, Some(ORIGIN), None).await.status, StatusCode::UNAUTHORIZED);
    let finish = json!({"room_creation": "discord", "cache_ttl_minutes": 120, "room_idle_days": 7, "klipy_key": "", "app_name": " Kino   Abend "});
    let session = login(&e).await;
    assert_eq!(
        call(&e, "POST", &with_code(&e, "/api/setup/finish"), Some(&session), Some(ORIGIN), Some(finish.clone())).await.status,
        StatusCode::BAD_REQUEST,
        "no admin yet"
    );
    assert_eq!(call(&e, "POST", &admin_uri, Some(&session), None, None).await.status, StatusCode::FORBIDDEN, "CSRF guard");
    let r = call(&e, "POST", &admin_uri, Some(&session), Some(ORIGIN), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(r.json()["admin"]["id"], ADMIN);

    for bad in [
        json!({"room_creation": "alle"}),
        json!({"cache_ttl_minutes": 999999}),
        json!({"klipy_key": "<x>"}),
        json!({"app_name": "x".repeat(41)}),
        json!({"x": 1}),
    ] {
        let mut body = finish.clone();
        body.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        let r = call(&e, "POST", &with_code(&e, "/api/setup/finish"), Some(&session), Some(ORIGIN), Some(body)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let r = call(&e, "POST", &with_code(&e, "/api/setup/finish"), Some(&session), Some(ORIGIN), Some(finish)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", String::from_utf8_lossy(&r.body));

    // done: normal pages, settings applied, admin rights, setup closed
    let page = call(&e, "GET", "/", None, None, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&page.body).contains("<title>Kino Abend</title>"));
    assert_eq!(e.state.live.room_creation().as_str(), "discord");
    assert_eq!(e.state.live.cache_ttl_secs(), 7200);
    assert_eq!(e.state.live.room_idle_days(), 7);
    let me = call(&e, "GET", "/api/me", Some(&session), None, None).await.json();
    assert_eq!((me["admin"].as_bool(), me["can_create"].as_bool()), (Some(true), Some(true)));
    assert_eq!(call(&e, "GET", "/api/admin", Some(&session), None, None).await.status, StatusCode::OK);
    let r = call(&e, "GET", "/setup", None, None, None).await;
    assert_eq!((r.status, r.header("location")), (StatusCode::SEE_OTHER, "http://localhost:8080/"));
    assert_eq!(call(&e, "GET", &with_code(&e, "/api/setup"), None, None, None).await.status, StatusCode::NOT_FOUND);

    // and it stays done after a restart
    let db = e.state.db.clone();
    let cfg = e.state.cfg.clone();
    let again = AppState::new(cfg, db, Overrides::default()).await.unwrap();
    assert!(again.setup.done());
    assert!(again.live.is_admin(ADMIN.parse().unwrap()));
}

#[tokio::test]
async fn discord_app_can_be_entered_during_setup() {
    let e = env_db(&[("RT_DISCORD_CLIENT_ID", ""), ("RT_DISCORD_CLIENT_SECRET", "")], ADMIN, Db::open_memory().unwrap()).await;
    let s = call(&e, "GET", &with_code(&e, "/api/setup"), None, None, None).await.json();
    assert_eq!((s["discord"]["configured"].as_bool(), s["discord"]["from_config"].as_bool()), (Some(false), Some(false)));
    let r = call(&e, "GET", "/auth/login", None, None, None).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE, "no login without a Discord app");

    let uri = with_code(&e, "/api/setup/discord");
    for bad in [json!({"client_id": "abc", "client_secret": "s3cretValue"}), json!({"client_id": "123456789012345678", "client_secret": "x"}),
                json!({"client_id": "123456789012345678", "client_secret": "has space here"})] {
        assert_eq!(call(&e, "POST", &uri, None, Some(ORIGIN), Some(bad.clone())).await.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let good = json!({"client_id": " 123456789012345678 ", "client_secret": "AbC-def_123456789"});
    let r = call(&e, "POST", &uri, None, Some(ORIGIN), Some(good)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(r.json()["discord"]["configured"], true);
    assert_eq!(r.json()["discord"]["client_id"], "123456789012345678");
    let r = call(&e, "GET", "/auth/login", None, None, None).await;
    assert!(r.header("location").contains("client_id=123456789012345678"));
    // a full login uses the stored secret
    let session = login(&e).await;
    assert!(session.starts_with("rt_session="));
    assert_eq!(e.fd.token_calls.lock().unwrap().last().unwrap()["client_secret"], "AbC-def_123456789");

    // configured by the environment: the setup does not touch it
    let e = env_db(&[], ADMIN, Db::open_memory().unwrap()).await;
    let r = call(&e, "POST", &with_code(&e, "/api/setup/discord"), None, Some(ORIGIN), Some(json!({"client_id": "123456789012345678", "client_secret": "AbC-def_123456789"}))).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn setup_codes_cannot_be_guessed() {
    let e = env_db(&[], ADMIN, Db::open_memory().unwrap()).await;
    let mut limited = false;
    for _ in 0..40 {
        let r = call(&e, "GET", "/api/setup?code=AAAABBBBCCCC", None, None, None).await;
        if r.status == StatusCode::TOO_MANY_REQUESTS {
            limited = true;
            break;
        }
        assert_eq!(r.status, StatusCode::FORBIDDEN);
    }
    assert!(limited);
    // even the right code waits now
    assert_eq!(call(&e, "GET", &with_code(&e, "/api/setup"), None, None, None).await.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn setup_can_be_opened_again_while_running() {
    let e = env(&[], ADMIN).await;
    assert!(e.state.setup.done());
    e.state.reopen_setup().await.unwrap();
    assert!(!e.state.setup.done());
    assert!(!e.state.live.is_admin(ADMIN.parse().unwrap()));
    let r = call(&e, "GET", "/", None, None, None).await;
    assert_eq!(r.header("location"), "http://localhost:8080/setup");
    assert!(call(&e, "GET", &with_code(&e, "/api/setup"), None, None, None).await.json()["admin"].is_null());
    // the stored state agrees after a restart
    let again = AppState::new(e.state.cfg.clone(), e.state.db.clone(), Overrides::default()).await.unwrap();
    assert!(!again.setup.done());
}

#[tokio::test]
async fn the_app_name_replaces_rusttogether() {
    let e = env(&[], ADMIN).await;
    let html = |r: &Resp| String::from_utf8_lossy(&r.body).to_string();
    let page = call(&e, "GET", "/", None, None, None).await;
    assert!(html(&page).contains("<title>rusttogether</title>"));
    assert!(html(&page).contains(r#"<meta name="app-name" content="rusttogether">"#));
    assert!(!html(&page).contains("%APP_NAME%"));
    let admin = login(&e).await;
    let set = |v: Value| call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({ "app_name": v })));
    let r = set(json!("  Paulas <Kino> & \"Co\"  ")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", html(&r));
    assert_eq!(r.json()["settings"]["app_name"], "Paulas <Kino> & \"Co\"");
    for path in ["/", "/admin", "/r/abc"] {
        let body = html(&call(&e, "GET", path, Some(&admin), None, None).await);
        assert!(body.contains("Paulas &lt;Kino&gt; &amp; &quot;Co&quot;"), "{path}: escaped name in title and meta");
        assert!(!body.contains("<Kino>"), "{path}");
    }
    assert!(html(&call(&e, "GET", "/admin", Some(&admin), None, None).await).contains("<title>Admin · Paulas"));
    for bad in [json!("x".repeat(41)), json!("a\u{7}b"), json!("zwei\nZeilen")] {
        assert_eq!(set(bad.clone()).await.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    // stored, and empty goes back to the default
    let again = AppState::new(e.state.cfg.clone(), e.state.db.clone(), Overrides::default()).await.unwrap();
    assert_eq!(again.live.app_name(), "Paulas <Kino> & \"Co\"");
    assert_eq!(set(json!("")).await.json()["settings"]["app_name"], "");
    assert!(html(&call(&e, "GET", "/", None, None, None).await).contains("<title>rusttogether</title>"));
}

#[tokio::test]
async fn admin_connects_jellyfin_and_the_key_never_comes_back() {
    let e = env(&[], ADMIN).await;
    let admin = login(&e).await;
    let key = "jfkeyQ7xZ9secretSECRET42";
    let body = json!({
        "jellyfin_url": " https://jf.example.de/ ",
        "jellyfin_key": key,
        "jellyfin_user": "u1",
        "jellyfin_audio": "viewer",
        "jellyfin_bitrate": 12,
    });
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(body)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!String::from_utf8_lossy(&r.body).contains(key), "key in the PATCH reply: {}", String::from_utf8_lossy(&r.body));
    let j = r.json()["settings"]["jellyfin"].clone();
    assert_eq!(j, json!({"url": "https://jf.example.de", "key_set": true, "user": "u1", "audio": "viewer", "bitrate": 12, "user_name": ""}));
    let conn = e.state.live.jellyfin().unwrap();
    assert_eq!((conn.url.as_str(), conn.key.as_str(), conn.user.as_str()), ("https://jf.example.de/", key, "u1"));
    assert!(conn.audio_per_viewer);
    assert_eq!(conn.max_bitrate, 12_000_000);
    let page = call(&e, "GET", "/api/admin", Some(&admin), None, None).await;
    assert!(!String::from_utf8_lossy(&page.body).contains(key), "key in the overview");

    // an empty key keeps the stored one; other fields change alone
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({"jellyfin_key": "", "jellyfin_audio": "room"}))).await;
    assert_eq!(r.status, StatusCode::OK);
    let conn = e.state.live.jellyfin().unwrap();
    assert_eq!(conn.key, key);
    assert!(!conn.audio_per_viewer);

    // survives a restart
    let reloaded = rusttogether::settings::LiveSettings::load(&e.state.cfg, &e.state.db).await.unwrap();
    assert_eq!(reloaded.jellyfin().unwrap().key, key);

    for bad in [
        json!({"jellyfin_url": "ftp://jf.example.de"}),
        json!({"jellyfin_url": "https://"}),
        json!({"jellyfin_audio": "alle"}),
        json!({"jellyfin_bitrate": 0}),
        json!({"jellyfin_bitrate": 201}),
        json!({"jellyfin_key": "a b"}),
        json!({"jellyfin_user": "x".repeat(65)}),
    ] {
        let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(bad.clone())).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }

    // "-" disconnects
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({"jellyfin_key": "-", "jellyfin_url": ""}))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["settings"]["jellyfin"]["key_set"], false);
    assert!(e.state.live.jellyfin().is_none());
}

#[tokio::test]
async fn only_admins_change_jellyfin() {
    let e = env_open(&[], FRIEND).await;
    let friend = login(&e).await;
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&friend), Some(ORIGIN), Some(json!({"jellyfin_url": "https://jf.example.de"}))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(e.state.live.jellyfin().is_none());
}

#[tokio::test]
async fn admin_stores_youtube_cookies_and_they_never_come_back() {
    let e = env(&[], ADMIN).await;
    let admin = login(&e).await;
    let secret = "cookieQ7xZ9secretSECRET42";
    let export = format!(
        "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t4102444800\tSAPISID\t{secret}\n.bank.example\tTRUE\t/\tTRUE\t4102444800\tpin\t1234\n"
    );
    let set = |v: &str| call(&e, "PATCH", "/api/admin/settings", Some(&admin), Some(ORIGIN), Some(json!({ "youtube_cookies": v })));

    let r = set(&export).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!String::from_utf8_lossy(&r.body).contains(secret), "cookies in the PATCH reply");
    assert_eq!(
        r.json()["settings"]["youtube_cookies"],
        json!({"stored": {"count": 1, "login": true, "expires": 4102444800u64}, "file": false})
    );
    let page = call(&e, "GET", "/api/admin", Some(&admin), None, None).await;
    assert!(!String::from_utf8_lossy(&page.body).contains(secret), "cookies in the overview");

    let reloaded = rusttogether::settings::LiveSettings::load(&e.state.cfg, &e.state.db).await.unwrap();
    let stored = reloaded.youtube_cookies().unwrap();
    assert!(stored.contains(secret) && !stored.contains("bank"), "only YouTube and Google are stored");

    for bad in ["", "SAPISID=abc"] {
        let r = set(bad).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad:?}");
    }
    assert_eq!(e.state.live.youtube_cookies().unwrap(), stored, "a refused text keeps the stored cookies");

    let r = set("-").await;
    assert_eq!(r.json()["settings"]["youtube_cookies"]["stored"], Value::Null);
    assert!(e.state.live.youtube_cookies().is_none());
    let reloaded = rusttogether::settings::LiveSettings::load(&e.state.cfg, &e.state.db).await.unwrap();
    assert!(reloaded.youtube_cookies().is_none());
}

#[tokio::test]
async fn only_admins_change_youtube_cookies() {
    let e = env_open(&[], FRIEND).await;
    let friend = login(&e).await;
    let text = ".youtube.com\tTRUE\t/\tTRUE\t4102444800\tSAPISID\tx";
    let r = call(&e, "PATCH", "/api/admin/settings", Some(&friend), Some(ORIGIN), Some(json!({"youtube_cookies": text}))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(e.state.live.youtube_cookies().is_none());
}
