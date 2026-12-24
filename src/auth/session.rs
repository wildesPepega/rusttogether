use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use super::discord::{DiscordApi, can_create, uses_roles};
use crate::app::AppState;
use crate::config::Config;
use crate::db::{SessionRow, q};
use crate::room::ws::DiscordIdentity;
use crate::util::now_unix;

pub const SESSION_COOKIE: &str = "rt_session";
pub const OAUTH_COOKIE: &str = "rt_oauth";
/// Browser key of people who create rooms without Discord login.
pub const GUEST_COOKIE: &str = "rt_guest";
pub const SESSION_DAYS: i64 = 30;
const ROLE_RECHECK_SECS: i64 = 600;

/// Value of cookie `name` from the request headers.
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

/// `Set-Cookie` header value; `max_age` 0 deletes the cookie.
pub fn set_cookie(cfg: &Config, name: &str, value: &str, path_suffix: &str, max_age: i64) -> HeaderValue {
    let path = format!("{}{}", cfg.base_path(), path_suffix);
    let path = if path.is_empty() { "/".to_string() } else { path };
    let secure = if cfg.secure_cookies() { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{name}={value}; Path={path}; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}"))
        .unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// Whether the session may create rooms right now: admins, the configured allowlist, WatchMasters added
/// on the admin page, or the Discord role. Changes to any list apply immediately.
pub fn effective_can_create(st: &AppState, s: &SessionRow) -> bool {
    let cfg = &st.cfg;
    st.live.room_creation() != crate::settings::RoomCreation::Watchmasters
        || st.live.is_admin(s.discord_id)
        || st.live.is_listed_watchmaster(s.discord_id)
        || can_create(&cfg.discord, s.discord_id, None)
        || (uses_roles(&cfg.discord) && s.can_create)
}

/// Whether this account may be logged in everywhere. Others (when the admin restricts the login, which is
/// the default) can only log in for the visit to one room. During the setup nobody has any rights yet.
pub fn may_log_in(st: &AppState, s: &SessionRow) -> bool {
    !st.setup.done() || !st.live.text().login_watchmasters_only || effective_can_create(st, s)
}

/// Re-checks the Discord role every 10 minutes (refreshing the token when needed).
/// When Discord cannot be asked, the last known value stays and the next check is in 10 minutes.
async fn recheck_role(st: &AppState, mut s: SessionRow) -> SessionRow {
    let now = now_unix() as i64;
    if !uses_roles(&st.cfg.discord) || now - s.role_checked_at < ROLE_RECHECK_SECS {
        return s;
    }
    let discord = st.live.discord(&st.cfg.discord);
    let api = DiscordApi { http: &st.http, cfg: &discord };
    if s.token_expires <= now + 60 {
        match api.refresh(&s.refresh_token).await {
            Ok(t) => {
                s.access_token = t.access_token;
                if !t.refresh_token.is_empty() {
                    s.refresh_token = t.refresh_token;
                }
                s.token_expires = now + t.expires_in;
                let (id, a, r, e) = (s.id.clone(), s.access_token.clone(), s.refresh_token.clone(), s.token_expires);
                let _ = st.db.call(move |c| q::update_session_tokens(c, &id, &a, &r, e)).await;
            }
            Err(e) => tracing::warn!("Discord-Token konnte nicht erneuert werden: {e:#}"),
        }
    }
    match api.check(s.discord_id, &s.access_token).await {
        Ok(v) => s.can_create = v,
        Err(e) => tracing::warn!("Discord-Rollenprüfung fehlgeschlagen: {e:#}"),
    }
    s.role_checked_at = now;
    let (id, v) = (s.id.clone(), s.can_create);
    let _ = st.db.call(move |c| q::update_session_role(c, &id, v, now)).await;
    s
}

/// The session of these request headers, also one that is good for a single room only.
pub async fn any_session(st: &AppState, headers: &HeaderMap) -> Option<SessionRow> {
    let id = cookie(headers, SESSION_COOKIE)?;
    if id.is_empty() || id.len() > 64 {
        return None;
    }
    let now = now_unix() as i64;
    let s = st.db.call(move |c| q::get_session(c, &id, now)).await.ok().flatten()?;
    Some(recheck_role(st, s).await)
}

/// The logged-in session for these request headers, if it counts everywhere.
pub async fn session_from_headers(st: &AppState, headers: &HeaderMap) -> Option<SessionRow> {
    any_session(st, headers).await.filter(|s| may_log_in(st, s))
}

/// The session as it counts in this room, and whether it ends when the visit does.
pub async fn session_in_room(st: &AppState, headers: &HeaderMap, room: i64) -> Option<(SessionRow, bool)> {
    let s = any_session(st, headers).await?;
    if may_log_in(st, &s) {
        return Some((s, false));
    }
    (s.room_id == Some(room)).then_some((s, true))
}

/// Discord identity for a WebSocket join, and the session to end after the visit.
pub async fn discord_identity(st: &AppState, headers: &HeaderMap, room: i64) -> (Option<DiscordIdentity>, Option<String>) {
    match session_in_room(st, headers, room).await {
        Some((s, room_only)) => (Some((s.discord_id, s.name, s.avatar)), room_only.then_some(s.id)),
        None => (None, None),
    }
}

/// How long a room login survives without a connection: a reload or a phone that lost its network
/// must not log anybody out. The leave button logs out at once.
pub const ROOM_LOGIN_GRACE: Duration = Duration::from_secs(300);

/// Open connections of room logins: session id to their number and when the last one closed.
#[derive(Default)]
pub struct RoomLogins(Mutex<HashMap<String, (usize, Instant)>>);

/// One open connection of a room login. When the last one is gone for a while, the session ends.
pub struct RoomLogin {
    st: AppState,
    id: String,
}

impl RoomLogin {
    pub fn open(st: &AppState, id: String) -> RoomLogin {
        let mut map = st.room_logins.0.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(id.clone()).or_insert((0, Instant::now())).0 += 1;
        drop(map);
        RoomLogin { st: st.clone(), id }
    }
}

impl Drop for RoomLogin {
    fn drop(&mut self) {
        let mut map = self.st.room_logins.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = map.get_mut(&self.id) else { return };
        *entry = (entry.0.saturating_sub(1), Instant::now());
        if entry.0 > 0 {
            return;
        }
        drop(map);
        let (st, id) = (self.st.clone(), std::mem::take(&mut self.id));
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        rt.spawn(async move {
            tokio::time::sleep(st.room_login_grace).await;
            {
                let mut map = st.room_logins.0.lock().unwrap_or_else(|e| e.into_inner());
                // back in the room, or left again later: that connection has its own timer
                if !map.get(&id).is_some_and(|(open, left)| *open == 0 && left.elapsed() >= st.room_login_grace) {
                    return;
                }
                map.remove(&id);
            }
            if let Err(e) = st.db.call(move |c| q::delete_session(c, &id)).await {
                tracing::warn!("Raum-Anmeldung beenden: {e:#}");
            }
        });
    }
}

/// The guest owner key from the cookie, if it has the right shape.
pub fn guest_key(headers: &HeaderMap) -> Option<String> {
    cookie(headers, GUEST_COOKIE).filter(|k| k.len() == 22 && k.bytes().all(|b| b.is_ascii_alphanumeric()))
}

pub fn json_error(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(serde_json::json!({ "error": message }))).into_response()
}

/// A logged-in user; rejects with 401 otherwise.
pub struct CurrentUser(pub SessionRow);

/// The logged-in user, if there is one.
pub struct MaybeUser(pub Option<SessionRow>);

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        session_from_headers(st, &parts.headers)
            .await
            .map(CurrentUser)
            .ok_or_else(|| json_error(StatusCode::UNAUTHORIZED, "Nicht angemeldet"))
    }
}

impl FromRequestParts<AppState> for MaybeUser {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        Ok(MaybeUser(session_from_headers(st, &parts.headers).await))
    }
}

/// Origin (or Referer) of the request equals the public URL's origin.
pub fn same_origin(cfg: &Config, headers: &HeaderMap) -> bool {
    let src = headers
        .get(header::ORIGIN)
        .or_else(|| headers.get(header::REFERER))
        .and_then(|v| v.to_str().ok())
        .and_then(|v| url::Url::parse(v).ok());
    src.is_some_and(|u| u.origin() == cfg.public_url.origin())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_parsing() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("a=1; rt_session=abc; b=2"));
        assert_eq!(cookie(&h, "rt_session").as_deref(), Some("abc"));
        assert_eq!(cookie(&h, "rt"), None);
    }
}
