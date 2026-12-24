use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;

use super::discord::{DiscordApi, authorize_url};
use super::session::{OAUTH_COOKIE, SESSION_COOKIE, SESSION_DAYS, cookie, may_log_in, set_cookie};
use crate::app::AppState;
use crate::db::{SessionRow, q};
use crate::tokens::random_token;
use crate::util::now_unix;

/// A login for one room ends with the visit; this is for those the server lost track of (a restart).
const ROOM_LOGIN_SECS: i64 = 86_400;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/login", get(login))
        .route("/auth/callback", get(callback))
        .route("/auth/logout", post(logout))
}

fn redirect_uri(st: &AppState) -> String {
    st.cfg.url("/auth/callback")
}

fn see_other(location: &str) -> Response {
    (StatusCode::SEE_OTHER, [(header::LOCATION, location.to_string())]).into_response()
}

fn text_error(status: StatusCode, msg: &str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], msg.to_string()).into_response()
}

#[derive(Deserialize)]
struct LoginQuery {
    next: Option<String>,
}

/// Pages a login may return to: a room link `r/<token>`. Anything else goes to the start page.
fn safe_next(next: &str) -> Option<String> {
    if next == "setup" {
        return Some(next.to_string());
    }
    let token = next.strip_prefix("r/")?;
    let ok = (1..=64).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then(|| next.to_string())
}

async fn login(State(st): State<AppState>, Query(qs): Query<LoginQuery>) -> Response {
    let state = st.oauth_states.create_with(qs.next.as_deref().and_then(safe_next));
    let discord = st.live.discord(&st.cfg.discord);
    if discord.client_id.is_empty() || discord.client_secret.is_empty() {
        st.oauth_states.take(&state);
        return text_error(StatusCode::SERVICE_UNAVAILABLE, "Der Discord-Login ist auf diesem Server noch nicht eingerichtet.");
    }
    let loc = authorize_url(&discord, &redirect_uri(&st), &state);
    let mut resp = see_other(&loc);
    resp.headers_mut().append(header::SET_COOKIE, set_cookie(&st.cfg, OAUTH_COOKIE, &state, "/auth", 600));
    resp
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn callback(State(st): State<AppState>, headers: HeaderMap, Query(qs): Query<CallbackQuery>) -> Response {
    let take_state = |state: &str| {
        if cookie(&headers, OAUTH_COOKIE).as_deref() == Some(state) {
            st.oauth_states.take(state)
        } else {
            None
        }
    };
    if qs.error.is_some() {
        // e.g. the user pressed "Abbrechen" on Discord's page: back to where they came from
        let next = qs.state.as_deref().and_then(take_state).flatten();
        return see_other(&st.cfg.url(&next.map(|n| format!("/{n}")).unwrap_or_else(|| "/".into())));
    }
    let (Some(code), Some(state)) = (qs.code, qs.state) else {
        return text_error(StatusCode::BAD_REQUEST, "Ungültige Anmeldeantwort von Discord.");
    };
    // the cookie is checked first, so a request without it cannot use up somebody's state
    let next = match take_state(&state) {
        Some(next) => next,
        None => {
            return text_error(
                StatusCode::BAD_REQUEST,
                "Die Anmeldung ist abgelaufen oder ungültig. Bitte versuche es erneut.",
            );
        }
    };
    let discord = st.live.discord(&st.cfg.discord);
    let api = DiscordApi { http: &st.http, cfg: &discord };
    let result = async {
        let tok = api.exchange_code(&code, &redirect_uri(&st)).await?;
        let user = api.me(&tok.access_token).await?;
        let id: u64 = user.id.parse()?;
        let allowed = api.check(id, &tok.access_token).await;
        anyhow::Ok((tok, user, id, allowed))
    }
    .await;
    let (tok, user, id, role) = match result {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("Discord-Anmeldung fehlgeschlagen: {e:#}");
            return text_error(StatusCode::BAD_GATEWAY, "Die Anmeldung bei Discord ist fehlgeschlagen. Bitte versuche es erneut.");
        }
    };
    let now = now_unix() as i64;
    let mut session = SessionRow {
        id: random_token(),
        discord_id: id,
        name: user.display_name().to_string(),
        avatar: user.avatar.clone(),
        access_token: tok.access_token,
        refresh_token: tok.refresh_token,
        token_expires: now + tok.expires_in,
        can_create: *role.as_ref().unwrap_or(&false),
        role_checked_at: now,
        expires_at: now + SESSION_DAYS * 86_400,
        room_id: None,
    };
    let mut lifetime = SESSION_DAYS * 86_400;
    if !may_log_in(&st, &session) {
        let room = match next.as_deref().and_then(|n| n.strip_prefix("r/")).map(str::to_string) {
            Some(token) => st.db.call(move |c| q::room_by_token(c, &token)).await.ok().flatten(),
            None => None,
        };
        let Some(room) = room else {
            if let Err(e) = role {
                tracing::warn!("Discord-Rollenprüfung fehlgeschlagen: {e:#}");
                return text_error(StatusCode::BAD_GATEWAY, "Discord konnte deine Rolle gerade nicht prüfen. Bitte versuche es erneut.");
            }
            tracing::info!("Discord-Login abgelehnt: {} ({id}) ist kein WatchMaster", session.name);
            // the start page explains it
            let mut resp = see_other(&st.cfg.url(&format!("/?login_denied={id}")));
            resp.headers_mut().append(header::SET_COOKIE, set_cookie(&st.cfg, OAUTH_COOKIE, "", "/auth", 0));
            return resp;
        };
        session.room_id = Some(room.id);
        lifetime = ROOM_LOGIN_SECS;
        session.expires_at = now + lifetime;
    }
    let sid = session.id.clone();
    if let Err(e) = st.db.call(move |c| q::insert_session(c, &session)).await {
        tracing::error!("Session speichern: {e:#}");
        return text_error(StatusCode::INTERNAL_SERVER_ERROR, "Interner Fehler");
    }
    let back = next.map(|n| format!("/{n}")).unwrap_or_else(|| "/".into());
    let mut resp = see_other(&st.cfg.url(&back));
    let h = resp.headers_mut();
    h.append(header::SET_COOKIE, set_cookie(&st.cfg, SESSION_COOKIE, &sid, "/", lifetime));
    h.append(header::SET_COOKIE, set_cookie(&st.cfg, OAUTH_COOKIE, "", "/auth", 0));
    resp
}

async fn logout(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(id) = cookie(&headers, SESSION_COOKIE) {
        let _ = st.db.call(move |c| q::delete_session(c, &id)).await;
    }
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut().append(header::SET_COOKIE, set_cookie(&st.cfg, SESSION_COOKIE, "", "/", 0));
    resp
}
