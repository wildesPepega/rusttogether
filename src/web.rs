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
use crate::auth::session::{CurrentUser, MaybeUser, effective_can_create, ADMIN_ID, json_error, same_origin};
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
        .route("/static/{*path}", get(static_file))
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
    format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
         media-src 'self' blob:; connect-src 'self' {ws}; worker-src 'self' blob:; object-src 'none'; \
         frame-ancestors 'none'; base-uri 'self'; form-action 'self'"
    )
}

fn page(st: &AppState, file: &str) -> Response {
    let Some(f) = Assets::get(file) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let html = String::from_utf8_lossy(&f.data).replace("%BASE%", &format!("{}/", st.cfg.base_path()));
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

async fn admin_page(State(st): State<AppState>, _admin: crate::admin::AdminUser) -> Response {
    page(&st, "admin.html")
}

async fn static_file(Path(path): Path<String>) -> Response {
    if path.ends_with(".html") || path.split('/').any(|p| p == ".." || p.is_empty()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match Assets::get(&path) {
        Some(f) => (
            [
                (header::CONTENT_TYPE, mime_for(&path)),
                (header::CACHE_CONTROL, "no-cache"),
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
    if !st.search_allowed(&claims.sid) {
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

async fn me(State(st): State<AppState>, MaybeUser(s): MaybeUser) -> Response {
    match s {
        None => Json(json!({ "logged_in": false, "name": null, "avatar": null, "can_create": false, "admin": false })).into_response(),
        Some(s) => Json(json!({
            "logged_in": true,
            "name": s.name,
            "avatar": avatar_url(&st, s.discord_id, s.avatar.as_deref()),
            "can_create": effective_can_create(&st, &s),
            "admin": s.discord_id == ADMIN_ID,
            "room_idle_days": st.live.room_idle_days(),
        }))
        .into_response(),
    }
}

async fn room_json(st: &AppState, r: &RoomRow, me: u64) -> serde_json::Value {
    json!({
        "id": r.id,
        "name": r.name,
        "invite_url": st.cfg.url(&format!("/r/{}", r.invite_token)),
        "online": st.rooms.online_count(r.id).await,
        "mine": r.owner_id == me,
        "shared": r.shared,
        "owner": r.owner_name,
    })
}

/// The user's own rooms, then – for WatchMasters – the rooms other WatchMasters share.
async fn list_rooms(State(st): State<AppState>, CurrentUser(s): CurrentUser) -> Response {
    let me = s.discord_id;
    let name = s.name.clone();
    let watch_master = effective_can_create(&st, &s);
    let res = st
        .db
        .call(move |c| {
            q::set_owner_name(c, me, &name)?;
            let mut rooms = q::rooms_by_owner(c, me)?;
            if watch_master {
                rooms.extend(q::shared_rooms_except(c, me)?);
            }
            Ok(rooms)
        })
        .await;
    match res {
        Ok(rooms) => {
            let mut out = Vec::with_capacity(rooms.len());
            for r in &rooms {
                out.push(room_json(&st, r, me).await);
            }
            Json(out).into_response()
        }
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

async fn create_room(State(st): State<AppState>, CurrentUser(s): CurrentUser, Json(body): Json<CreateRoom>) -> Response {
    if !effective_can_create(&st, &s) {
        return json_error(StatusCode::FORBIDDEN, "Du darfst keine Räume erstellen");
    }
    let Some(name) = clean_room_name(&body.name) else {
        return json_error(StatusCode::BAD_REQUEST, "Der Raumname muss 1 bis 60 Zeichen lang sein");
    };
    let owner = s.discord_id;
    let owner_name = s.name.clone();
    let cats = st.cfg.default_categories.clone();
    let res = st
        .db
        .call(move |c| {
            let r = q::create_room(c, owner, &name, &random_token(), &cats)?;
            q::set_owner_name(c, owner, &owner_name)?;
            Ok(q::room_by_id(c, r.id)?.unwrap_or(r))
        })
        .await;
    match res {
        Ok(r) => (StatusCode::CREATED, Json(room_json(&st, &r, owner).await)).into_response(),
        Err(e) => internal(e),
    }
}

#[derive(Deserialize)]
struct UpdateRoom {
    shared: bool,
}

/// Room settings the owner changes from the start page or the room: for now whether it is shared.
async fn update_room(
    State(st): State<AppState>,
    CurrentUser(s): CurrentUser,
    Path(id): Path<i64>,
    Json(body): Json<UpdateRoom>,
) -> Response {
    let owner = s.discord_id;
    if let Err(r) = owned_room(&st, owner, id).await {
        return r;
    }
    let shared = body.shared;
    match st.db.call(move |c| q::set_shared(c, id, shared).and_then(|_| q::room_by_id(c, id))).await {
        Ok(Some(r)) => {
            st.rooms.shared_changed(id, shared).await;
            Json(room_json(&st, &r, owner).await).into_response()
        }
        Ok(None) => json_error(StatusCode::NOT_FOUND, "Raum nicht gefunden"),
        Err(e) => internal(e),
    }
}

async fn owned_room(st: &AppState, owner: u64, id: i64) -> Result<RoomRow, Response> {
    match st.db.call(move |c| q::room_by_id(c, id)).await {
        Ok(Some(r)) if r.owner_id == owner => Ok(r),
        Ok(_) => Err(json_error(StatusCode::NOT_FOUND, "Raum nicht gefunden")),
        Err(e) => Err(internal(e)),
    }
}

async fn delete_room(State(st): State<AppState>, CurrentUser(s): CurrentUser, Path(id): Path<i64>) -> Response {
    if let Err(r) = owned_room(&st, s.discord_id, id).await {
        return r;
    }
    st.rooms.delete(id).await;
    match st.db.call(move |c| q::delete_room(c, id)).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => internal(e),
    }
}

async fn new_invite(State(st): State<AppState>, CurrentUser(s): CurrentUser, Path(id): Path<i64>) -> Response {
    if let Err(r) = owned_room(&st, s.discord_id, id).await {
        return r;
    }
    let token = random_token();
    let t = token.clone();
    let res = st
        .db
        .call(move |c| {
            q::set_invite_token(c, id, &t)?;
            q::set_banned(c, id, &[])
        })
        .await;
    if let Err(e) = res {
        return internal(e);
    }
    st.rooms.invite_changed(id, token.clone()).await;
    Json(json!({ "invite_url": st.cfg.url(&format!("/r/{token}")) })).into_response()
}

async fn random_name_handler() -> Response {
    Json(json!({ "name": random_name(&mut rand::rng()) })).into_response()
}

async fn join_info(State(st): State<AppState>, Path(token): Path<String>) -> Response {
    match st.db.call(move |c| q::room_by_token(c, &token)).await {
        Ok(Some(r)) => Json(json!({ "room_name": r.name })).into_response(),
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
