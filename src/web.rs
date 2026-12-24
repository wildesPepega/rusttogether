use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, middleware};
use serde::Deserialize;
use serde_json::json;

use crate::app::AppState;
use crate::limits::Limit;
use crate::auth::session::{
    GUEST_COOKIE, any_session, effective_can_create, may_log_in, session_in_room, guest_key, json_error, same_origin, set_cookie,
};
use crate::settings::RoomCreation;
use crate::db::{RoomRow, q};
use crate::names::random_name;
use crate::tokens::random_token;

#[derive(rust_embed::RustEmbed)]
#[folder = "web/"]
#[exclude = "tests/*"]
struct Assets;

pub fn page_routes() -> Router<AppState> {
    Router::new()
        .route("/", get(index_page))
        .route("/r/{token}", get(room_page))
        .route("/admin", get(admin_page))
        .route("/setup", get(setup_page))
        .route("/static/{*path}", get(static_file))
}

/// Identifies the pages and scripts in this binary: any change to them gives another value. Pages carry
/// it, and an open page that hears another one from the server reloads itself.
pub fn build_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        use sha2::Digest;
        let mut files: Vec<_> = Assets::iter().collect();
        files.sort();
        let mut h = sha2::Sha256::new();
        h.update(env!("CARGO_PKG_VERSION"));
        for f in files {
            h.update(f.as_bytes());
            if let Some(a) = Assets::get(&f) {
                h.update(a.metadata.sha256_hash());
            }
        }
        hex::encode(h.finalize())[..16].to_string()
    })
}

pub async fn healthz() -> Response {
    ([("x-app-build", build_id()), ("cache-control", "no-store")], "ok").into_response()
}

fn mime_for(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, e)| e) {
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Content-Security-Policy for the HTML pages: everything from this server, WebSocket to the public host.
fn csp(st: &AppState) -> String {
    let u = &st.cfg.public_url;
    let ws_scheme = if u.scheme() == "https" { "wss" } else { "ws" };
    let host = u.host_str().unwrap_or("localhost");
    let ws = match u.port() {
        Some(p) => format!("{ws_scheme}://{host}:{p}"),
        None => format!("{ws_scheme}://{host}"),
    };
    // GIFs: with a KLIPY key the browser talks to KLIPY directly (KLIPY's terms forbid proxying).
    let (gif_img, gif_api) = if st.live.text().klipy_key.is_empty() {
        ("", "")
    } else {
        (" https://*.klipy.com", " https://api.klipy.com")
    };
    format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:{gif_img}; \
         media-src 'self' blob:; connect-src 'self' {ws}{gif_api}; worker-src 'self' blob:; object-src 'none'; \
         frame-ancestors 'none'; base-uri 'self'; form-action 'self'"
    )
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn page(st: &AppState, file: &str) -> Response {
    let Some(f) = Assets::get(file) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let html = String::from_utf8_lossy(&f.data)
        .replace("%BASE%", &format!("{}/", st.cfg.base_path()))
        .replace("%APP_NAME%", &escape_html(&st.live.app_name()))
        .replace("%EVENTS%", &crate::events::enabled(&st.live.text().events))
        .replace("%VERSION%", env!("CARGO_PKG_VERSION"))
        .replace("%BUILD%", build_id());
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
            (header::CACHE_CONTROL, "no-cache".to_string()),
            (header::CONTENT_SECURITY_POLICY, csp(st)),
            (header::REFERRER_POLICY, "same-origin".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        html,
    )
        .into_response()
}

async fn index_page(State(st): State<AppState>) -> Response {
    page(&st, "index.html")
}

async fn room_page(State(st): State<AppState>) -> Response {
    page(&st, "room.html")
}

async fn setup_page(State(st): State<AppState>) -> Response {
    page(&st, "setup.html")
}

async fn admin_page(State(st): State<AppState>, _admin: crate::admin::AdminUser) -> Response {
    page(&st, "admin.html")
}

/// `static/<build>/…` (what pages use) may be cached for good: after an update the address is another one.
async fn static_file(Path(full): Path<String>) -> Response {
    let (path, cache) = match full.split_once('/') {
        // debug builds read the files from disk, where they change without a new build
        Some((b, rest)) if b == build_id() && !cfg!(debug_assertions) => (rest, "public, max-age=31536000, immutable"),
        Some((b, rest)) if b.len() == 16 && b.bytes().all(|c| c.is_ascii_hexdigit()) => (rest, "no-store"),
        _ => (full.as_str(), "no-cache"),
    };
    if path.ends_with(".html") || path.split('/').any(|p| p == ".." || p.is_empty()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match Assets::get(path) {
        Some(f) => (
            [
                (header::CONTENT_TYPE, mime_for(path)),
                (header::CACHE_CONTROL, cache),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            Body::from(f.data.into_owned()),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

pub fn api_routes() -> Router<AppState> {
    Router::new()
        .route("/api/me", get(me))
        .route("/api/rooms", get(list_rooms).post(create_room))
        .route("/api/rooms/{id}", delete(delete_room).patch(update_room))
        .route("/api/rooms/{id}/invite", post(new_invite))
        .route("/api/rooms/{id}/code", post(new_code))
        .route("/api/code/{code}", get(code_lookup))
        .route("/api/public", get(public_rooms))
        .route("/api/random-name", get(random_name_handler))
        .route("/api/join/{token}", get(join_info))
        .route("/api/search", get(search))
        .route("/api/emotes", get(emote_list))
        .route("/emote/{id}", get(emote_image))
        .route("/avatar/{user}/{hash}", get(avatar))
}

async fn emote_list(State(st): State<AppState>) -> Response {
    let list = st.emotes.list().await;
    ([(header::CACHE_CONTROL, "private, max-age=600")], Json(json!({ "emotes": &*list }))).into_response()
}

async fn emote_image(State(st): State<AppState>, Path(id): Path<String>) -> Response {
    match st.emotes.image(&id).await {
        Some(b) => (
            [(header::CONTENT_TYPE, "image/webp"), (header::CACHE_CONTROL, "public, max-age=604800, immutable")],
            b,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct SearchQuery {
    q: Option<String>,
    t: Option<String>,
}

/// YouTube search for room members (authorized by their media token).
async fn search(State(st): State<AppState>, axum::extract::Query(sq): axum::extract::Query<SearchQuery>) -> Response {
    let claims = match st.tokens.verify(sq.t.as_deref().unwrap_or(""), crate::util::now_unix()) {
        Some(c) if !st.access.is_revoked(&c.sid) => c,
        _ => return json_error(StatusCode::FORBIDDEN, "Kein Zugriff"),
    };
    let q = sq.q.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    if q.is_empty() || q.chars().any(char::is_control) {
        return json_error(StatusCode::BAD_REQUEST, "Gib einen Suchbegriff ein");
    }
    if q.chars().count() > 100 {
        return json_error(StatusCode::BAD_REQUEST, "Der Suchbegriff ist zu lang (höchstens 100 Zeichen)");
    }
    if !st.limits.allow(Limit::Search, claims.sid.as_str()) {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "Zu viele Suchen – warte kurz");
    }
    match st.media.search(&q).await {
        Ok(hits) => Json(json!({ "results": &*hits })).into_response(),
        Err(e) => {
            tracing::warn!("Suche „{q}“ fehlgeschlagen: {e}");
            json_error(StatusCode::BAD_GATEWAY, "Die YouTube-Suche ist fehlgeschlagen")
        }
    }
}

/// Rejects state-changing requests whose Origin/Referer is not the public URL (CSRF).
pub async fn csrf_guard(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe && !same_origin(&st.cfg, req.headers()) {
        return json_error(StatusCode::FORBIDDEN, "Anfrage von fremder Seite abgelehnt");
    }
    next.run(req).await
}

pub fn with_csrf(router: Router<AppState>, st: &AppState) -> Router<AppState> {
    router.layer(middleware::from_fn_with_state(st.clone(), csrf_guard))
}

fn avatar_url(st: &AppState, user: u64, hash: Option<&str>) -> Option<String> {
    hash.map(|h| st.cfg.url(&format!("/avatar/{user}/{h}")))
}

/// Who manages rooms in this request: a Discord session and/or the browser's guest key.
pub struct Owner {
    pub session: Option<crate::db::SessionRow>,
    /// A login that only counts in one room: (room, Discord id).
    room_login: Option<(i64, u64)>,
    pub guest: Option<String>,
}

impl axum::extract::FromRequestParts<AppState> for Owner {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut axum::http::request::Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        let guest = guest_key(&parts.headers);
        Ok(match any_session(st, &parts.headers).await {
            Some(s) if may_log_in(st, &s) => Owner { session: Some(s), room_login: None, guest },
            s => Owner { session: None, room_login: s.and_then(|s| Some((s.room_id?, s.discord_id))), guest },
        })
    }
}

impl Owner {
    /// The Discord account as it counts in this room.
    fn discord_in(&self, room: i64) -> Option<u64> {
        self.session.as_ref().map(|s| s.discord_id).or(self.room_login.filter(|(r, _)| *r == room).map(|(_, id)| id))
    }

    fn owns(&self, r: &RoomRow) -> bool {
        self.discord_in(r.id).is_some_and(|d| d == r.owner_id && d != 0)
            || (r.owner_guest.is_some() && r.owner_guest == self.guest)
    }
}

/// Client IP behind the reverse proxy; 127.0.0.1 when the request did not come over TCP (tests).
fn request_ip(st: &AppState, parts_headers: &axum::http::HeaderMap, ext: &axum::http::Extensions) -> std::net::IpAddr {
    let peer = ext
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0)
        .unwrap_or_else(|| std::net::SocketAddr::from(([127, 0, 0, 1], 0)));
    st.client_ip(parts_headers, peer)
}

pub struct PeerIp(pub std::net::IpAddr);

impl axum::extract::FromRequestParts<AppState> for PeerIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut axum::http::request::Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        Ok(PeerIp(request_ip(st, &parts.headers, &parts.extensions)))
    }
}

#[derive(Deserialize)]
struct MeQuery {
    /// Invite token: asks how the visitor is logged in there.
    room: Option<String>,
}

async fn me(State(st): State<AppState>, headers: axum::http::HeaderMap, axum::extract::Query(qs): axum::extract::Query<MeQuery>) -> Response {
    let room = match qs.room {
        Some(token) => st.db.call(move |c| q::room_by_token(c, &token)).await.ok().flatten().map_or(0, |r| r.id),
        None => 0,
    };
    let (s, room_only) = session_in_room(&st, &headers, room).await.map_or((None, false), |(s, only)| (Some(s), only));
    match s {
        None => Json(json!({
            "logged_in": false,
            "name": null,
            "avatar": null,
            "can_create": st.live.room_creation() == RoomCreation::Everyone,
            "room_creation": st.live.room_creation().as_str(),
            "admin": false,
            "room_idle_days": st.live.room_idle_days(),
        }))
        .into_response(),
        Some(s) => Json(json!({
            "logged_in": true,
            // ends when the visitor leaves the room
            "room_only": room_only,
            "name": s.name,
            "avatar": avatar_url(&st, s.discord_id, s.avatar.as_deref()),
            "can_create": effective_can_create(&st, &s),
            "admin": st.live.is_admin(s.discord_id),
            "room_idle_days": st.live.room_idle_days(),
        }))
        .into_response(),
    }
}

async fn room_json(st: &AppState, r: &RoomRow, owner: &Owner) -> serde_json::Value {
    let mine = owner.owns(r);
    json!({
        "id": r.id,
        "name": r.name,
        "invite_url": st.cfg.url(&format!("/r/{}", r.invite_token)),
        "online": st.rooms.online_count(r.id).await,
        "mine": mine,
        "shared": r.shared,
        "listed": r.listed,
        "password": r.password_hash.is_some(),
        "join_code": if mine { Some(r.join_code.as_str()) } else { None },
        "owner": if r.owner_guest.is_some() { "Gast" } else { r.owner_name.as_str() },
    })
}

/// The user's own rooms (Discord account and this browser), then – for WatchMasters – the rooms other
/// WatchMasters share.
async fn list_rooms(State(st): State<AppState>, owner: Owner) -> Response {
    if owner.session.is_none() && owner.guest.is_none() {
        return json_error(StatusCode::UNAUTHORIZED, "Nicht angemeldet");
    }
    let session = owner.session.clone();
    let watch_master = session.as_ref().is_some_and(|s| effective_can_create(&st, s));
    let guest = owner.guest.clone();
    let res = st
        .db
        .call(move |c| {
            let mut rooms = Vec::new();
            if let Some(s) = &session {
                q::set_owner_name(c, s.discord_id, &s.name)?;
                rooms = q::rooms_by_owner(c, s.discord_id)?;
            }
            if let Some(g) = &guest {
                rooms.extend(q::rooms_by_guest(c, g)?);
            }
            if let (Some(s), true) = (&session, watch_master) {
                rooms.extend(q::shared_rooms_except(c, s.discord_id)?);
            }
            Ok(rooms)
        })
        .await;
    match res {
        Ok(rooms) => {
            let mut out = Vec::with_capacity(rooms.len());
            for r in &rooms {
                out.push(room_json(&st, r, &owner).await);
            }
            Json(out).into_response()
        }
        Err(e) => internal(e),
    }
}

/// The public room list: everybody sees it, also without login.
async fn public_rooms(State(st): State<AppState>) -> Response {
    match st.db.call(q::listed_rooms).await {
        Ok(rooms) => {
            let mut out = Vec::with_capacity(rooms.len());
            for r in &rooms {
                out.push(json!({
                    "name": r.name,
                    "url": st.cfg.url(&format!("/r/{}", r.invite_token)),
                    "online": st.rooms.online_count(r.id).await,
                    "password": r.password_hash.is_some(),
                    "owner": if r.owner_guest.is_some() { "Gast" } else { r.owner_name.as_str() },
                }));
            }
            ([(header::CACHE_CONTROL, "no-store")], Json(out)).into_response()
        }
        Err(e) => internal(e),
    }
}

/// Join code to room link. Limited per IP, so codes cannot be tried out.
async fn code_lookup(State(st): State<AppState>, PeerIp(ip): PeerIp, Path(code): Path<String>) -> Response {
    if !st.limits.allow(Limit::Code, ip) {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "Zu viele Versuche – warte kurz");
    }
    let Some(code) = crate::db::normalize_join_code(&code) else {
        return json_error(StatusCode::NOT_FOUND, "Diesen Code gibt es nicht");
    };
    match st.db.call(move |c| q::room_by_code(c, &code)).await {
        Ok(Some(r)) => Json(json!({ "url": st.cfg.url(&format!("/r/{}", r.invite_token)), "name": r.name })).into_response(),
        Ok(None) => json_error(StatusCode::NOT_FOUND, "Diesen Code gibt es nicht"),
        Err(e) => internal(e),
    }
}

fn internal(e: anyhow::Error) -> Response {
    tracing::error!("DB: {e:#}");
    json_error(StatusCode::INTERNAL_SERVER_ERROR, "Interner Fehler")
}

#[derive(Deserialize)]
struct CreateRoom {
    name: String,
}

/// Room names: trimmed, inner whitespace collapsed, 1..=60 characters, no control characters.
fn clean_room_name(raw: &str) -> Option<String> {
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let len = name.chars().count();
    ((1..=60).contains(&len) && !name.chars().any(char::is_control)).then_some(name)
}

/// Rooms without login: 5 per hour and IP, 10 per browser.
const GUEST_ROOMS_MAX: usize = 10;

async fn create_room(State(st): State<AppState>, PeerIp(ip): PeerIp, mut owner: Owner, Json(body): Json<CreateRoom>) -> Response {
    let Some(name) = clean_room_name(&body.name) else {
        return json_error(StatusCode::BAD_REQUEST, "Der Raumname muss 1 bis 60 Zeichen lang sein");
    };
    let cats = st.cfg.default_categories.clone();
    if let Some(s) = owner.session.clone() {
        if !effective_can_create(&st, &s) {
            return json_error(StatusCode::FORBIDDEN, "Du darfst keine Räume erstellen");
        }
        let res = st
            .db
            .call(move |c| {
                let r = q::create_room(c, s.discord_id, &name, &random_token(), &cats)?;
                q::set_owner_name(c, s.discord_id, &s.name)?;
                Ok(q::room_by_id(c, r.id)?.unwrap_or(r))
            })
            .await;
        return match res {
            Ok(r) => (StatusCode::CREATED, Json(room_json(&st, &r, &owner).await)).into_response(),
            Err(e) => internal(e),
        };
    }
    if st.live.room_creation() != RoomCreation::Everyone {
        return json_error(StatusCode::UNAUTHORIZED, "Melde dich an, um Räume zu erstellen");
    }
    let new_key = owner.guest.is_none();
    let key = owner.guest.clone().unwrap_or_else(random_token);
    let k = key.clone();
    match st.db.call(move |c| q::rooms_by_guest(c, &k)).await {
        Ok(r) if r.len() >= GUEST_ROOMS_MAX => {
            return json_error(StatusCode::TOO_MANY_REQUESTS, "Du hast schon 10 Räume – lösch erst einen");
        }
        Ok(_) => {}
        Err(e) => return internal(e),
    }
    if !st.limits.allow(Limit::GuestRooms, ip) {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "Zu viele neue Räume – versuch es später nochmal");
    }
    let k = key.clone();
    match st.db.call(move |c| q::create_guest_room(c, &k, &name, &random_token(), &cats)).await {
        Ok(r) => {
            owner.guest = Some(key.clone());
            let mut resp = (StatusCode::CREATED, Json(room_json(&st, &r, &owner).await)).into_response();
            if new_key {
                resp.headers_mut().append(header::SET_COOKIE, set_cookie(&st.cfg, GUEST_COOKIE, &key, "/", 400 * 86_400));
            }
            resp
        }
        Err(e) => internal(e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateRoom {
    shared: Option<bool>,
    listed: Option<bool>,
    /// New password; empty removes it.
    password: Option<String>,
}

/// Room settings the owner changes from the start page or the room: shared with WatchMasters, in the
/// public list, password.
async fn update_room(State(st): State<AppState>, owner: Owner, Path(id): Path<i64>, Json(body): Json<UpdateRoom>) -> Response {
    if let Err(r) = owned_room(&st, &owner, id).await {
        return r;
    }
    let hash = match body.password {
        None => None,
        Some(p) if p.is_empty() => Some(None),
        Some(p) if !crate::password::valid(&p) => {
            return json_error(StatusCode::BAD_REQUEST, "Das Passwort darf höchstens 100 Zeichen lang sein");
        }
        Some(p) => match crate::password::hash(p).await {
            Ok(h) => Some(Some(h)),
            Err(e) => return internal(e),
        },
    };
    let (shared, listed) = (body.shared, body.listed);
    let res = st
        .db
        .call(move |c| {
            if let Some(v) = shared {
                q::set_shared(c, id, v)?;
            }
            if let Some(v) = listed {
                q::set_listed(c, id, v)?;
            }
            if let Some(h) = &hash {
                q::set_password_hash(c, id, h.as_deref())?;
            }
            q::room_by_id(c, id)
        })
        .await;
    match res {
        Ok(Some(r)) => {
            st.rooms.settings_changed(id).await;
            Json(room_json(&st, &r, &owner).await).into_response()
        }
        Ok(None) => json_error(StatusCode::NOT_FOUND, "Raum nicht gefunden"),
        Err(e) => internal(e),
    }
}

/// A fresh join code; the old one stops working.
async fn new_code(State(st): State<AppState>, owner: Owner, Path(id): Path<i64>) -> Response {
    if let Err(r) = owned_room(&st, &owner, id).await {
        return r;
    }
    let res = st
        .db
        .call(move |c| {
            let mut rng = rand::rng();
            loop {
                let code = crate::db::new_join_code(&mut rng);
                match q::set_join_code(c, id, &code) {
                    Ok(()) => return Ok(code),
                    Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => continue,
                    Err(e) => return Err(e),
                }
            }
        })
        .await;
    match res {
        Ok(code) => {
            st.rooms.settings_changed(id).await;
            Json(json!({ "join_code": code })).into_response()
        }
        Err(e) => internal(e),
    }
}

async fn owned_room(st: &AppState, owner: &Owner, id: i64) -> Result<RoomRow, Response> {
    match st.db.call(move |c| q::room_by_id(c, id)).await {
        Ok(Some(r)) if owner.owns(&r) => Ok(r),
        Ok(_) => Err(json_error(StatusCode::NOT_FOUND, "Raum nicht gefunden")),
        Err(e) => Err(internal(e)),
    }
}

async fn delete_room(State(st): State<AppState>, owner: Owner, Path(id): Path<i64>) -> Response {
    if let Err(r) = owned_room(&st, &owner, id).await {
        return r;
    }
    st.rooms.delete(id).await;
    match st.db.call(move |c| q::delete_room(c, id)).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => internal(e),
    }
}

async fn new_invite(State(st): State<AppState>, owner: Owner, Path(id): Path<i64>) -> Response {
    if let Err(r) = owned_room(&st, &owner, id).await {
        return r;
    }
    let token = random_token();
    let t = token.clone();
    let res = st.db.call(move |c| q::set_invite_token(c, id, &t)).await;
    if let Err(e) = res {
        return internal(e);
    }
    st.rooms.invite_changed(id, token.clone()).await;
    Json(json!({ "invite_url": st.cfg.url(&format!("/r/{token}")) })).into_response()
}

async fn random_name_handler() -> Response {
    Json(json!({ "name": random_name(&mut rand::rng()) })).into_response()
}

async fn join_info(State(st): State<AppState>, owner: Owner, Path(token): Path<String>) -> Response {
    match st.db.call(move |c| q::room_by_token(c, &token)).await {
        Ok(Some(r)) => {
            let key = st.live.text().klipy_key;
            // only a hint for the name form; the socket checks again
            let discord = owner.discord_in(r.id);
            let admin = discord.is_some_and(|d| st.live.is_admin(d));
            let skips = crate::room::ws::skips_password(&r, discord, owner.guest.as_deref(), admin);
            Json(json!({
                "room_name": r.name,
                "password": r.password_hash.is_some() && !skips,
                "klipy_key": if key.is_empty() { None } else { Some(key) },
            }))
            .into_response()
        }
        Ok(None) => json_error(StatusCode::NOT_FOUND, "Diesen Raum gibt es nicht (mehr). Frag nach einem neuen Link."),
        Err(e) => internal(e),
    }
}

fn valid_avatar_hash(h: &str) -> bool {
    let hex = h.strip_prefix("a_").unwrap_or(h);
    hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Discord avatar through the server (no third-party requests from the browser), cached on disk.
async fn avatar(State(st): State<AppState>, Path((user, hash)): Path<(String, String)>) -> Response {
    let (Ok(user), true) = (user.parse::<u64>(), valid_avatar_hash(&hash)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let dir = st.cfg.cache_dir.join("avatars");
    let path = dir.join(format!("{user}_{hash}.png"));
    let headers = [(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "public, max-age=86400")];
    if let Ok(bytes) = tokio::fs::read(&path).await {
        return (headers, Body::from(bytes)).into_response();
    }
    let url = format!("https://cdn.discordapp.com/avatars/{user}/{hash}.png?size=64");
    let resp = st.http.get(url).timeout(Duration::from_secs(10)).send().await;
    let bytes = match resp {
        Ok(r) if r.status().is_success() => match r.bytes().await {
            Ok(b) if b.len() <= 1_000_000 => b,
            _ => return StatusCode::NOT_FOUND.into_response(),
        },
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let _ = tokio::fs::create_dir_all(&dir).await;
    let tmp = path.with_extension("tmp");
    if tokio::fs::write(&tmp, &bytes).await.is_ok() {
        let _ = tokio::fs::rename(&tmp, &path).await;
    }
    (headers, Body::from(bytes)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_names() {
        assert_eq!(clean_room_name("  Film   abend "), Some("Film abend".into()));
        assert_eq!(clean_room_name("   "), None);
        assert_eq!(clean_room_name(&"ä".repeat(60)), Some("ä".repeat(60)));
        assert_eq!(clean_room_name(&"x".repeat(61)), None);
        assert_eq!(clean_room_name("a\u{7}b"), None);
    }

    #[test]
    fn avatar_hashes() {
        assert!(valid_avatar_hash("0123456789abcdef0123456789abcdef"));
        assert!(valid_avatar_hash("a_0123456789abcdef0123456789abcdef"));
        assert!(!valid_avatar_hash("../etc"));
        assert!(!valid_avatar_hash("0123456789ABCDEF0123456789abcdef"));
    }
}
