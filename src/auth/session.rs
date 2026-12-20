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

/// Only the operator's Discord account can administer this instance.
pub const ADMIN_ID: u64 = 479277901171392532;

/// Whether the session may create rooms right now: admins, the configured allowlist, WatchMasters added
/// on the admin page, or the Discord role. Changes to any list apply immediately.
pub fn effective_can_create(st: &AppState, s: &SessionRow) -> bool {
    let cfg = &st.cfg;
    st.live.room_creation() != crate::settings::RoomCreation::Watchmasters
        || s.discord_id == ADMIN_ID
        || st.live.is_listed_watchmaster(s.discord_id)
        || can_create(&cfg.discord, s.discord_id, None)
        || (uses_roles(&cfg.discord) && s.can_create)
}

/// Re-checks the Discord role every 10 minutes (refreshing the token when needed).
/// When Discord cannot be asked, the last known value stays and the next check is in 10 minutes.
async fn recheck_role(st: &AppState, mut s: SessionRow) -> SessionRow {
    let now = now_unix() as i64;
    if !uses_roles(&st.cfg.discord) || now - s.role_checked_at < ROLE_RECHECK_SECS {
        return s;
    }
    let api = DiscordApi { http: &st.http, cfg: &st.cfg.discord };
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

/// The logged-in session for these request headers, if any.
pub async fn session_from_headers(st: &AppState, headers: &HeaderMap) -> Option<SessionRow> {
    let id = cookie(headers, SESSION_COOKIE)?;
    if id.is_empty() || id.len() > 64 {
        return None;
    }
    let now = now_unix() as i64;
    let s = st.db.call(move |c| q::get_session(c, &id, now)).await.ok().flatten()?;
    Some(recheck_role(st, s).await)
}

/// Discord identity for a WebSocket join: (user id, display name, avatar hash).
pub async fn discord_identity(st: &AppState, headers: &HeaderMap) -> Option<DiscordIdentity> {
    session_from_headers(st, headers).await.map(|s| (s.discord_id, s.name, s.avatar))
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
