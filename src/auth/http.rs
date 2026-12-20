use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;

use super::discord::{DiscordApi, authorize_url};
use super::session::{OAUTH_COOKIE, SESSION_COOKIE, SESSION_DAYS, cookie, set_cookie};
use crate::app::AppState;
use crate::db::{SessionRow, q};
use crate::tokens::random_token;
use crate::util::now_unix;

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

async fn login(State(st): State<AppState>) -> Response {
    let state = st.oauth_states.create();
    let loc = authorize_url(&st.cfg.discord, &redirect_uri(&st), &state);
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
    if qs.error.is_some() {
        // e.g. the user pressed "Abbrechen" on Discord's page
        return see_other(&st.cfg.url("/"));
    }
    let (Some(code), Some(state)) = (qs.code, qs.state) else {
        return text_error(StatusCode::BAD_REQUEST, "Ungültige Anmeldeantwort von Discord.");
    };
    if cookie(&headers, OAUTH_COOKIE).as_deref() != Some(state.as_str()) || !st.oauth_states.take(&state) {
        return text_error(
            StatusCode::BAD_REQUEST,
            "Die Anmeldung ist abgelaufen oder ungültig. Bitte versuche es erneut.",
        );
    }
    let api = DiscordApi { http: &st.http, cfg: &st.cfg.discord };
    let result = async {
        let tok = api.exchange_code(&code, &redirect_uri(&st)).await?;
        let user = api.me(&tok.access_token).await?;
        let id: u64 = user.id.parse()?;
        let allowed = api.check(id, &tok.access_token).await.unwrap_or(false);
        anyhow::Ok((tok, user, id, allowed))
    }
    .await;
    let (tok, user, id, allowed) = match result {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("Discord-Anmeldung fehlgeschlagen: {e:#}");
            return text_error(StatusCode::BAD_GATEWAY, "Die Anmeldung bei Discord ist fehlgeschlagen. Bitte versuche es erneut.");
        }
    };
    let now = now_unix() as i64;
    let session = SessionRow {
        id: random_token(),
        discord_id: id,
        name: user.display_name().to_string(),
        avatar: user.avatar.clone(),
        access_token: tok.access_token,
        refresh_token: tok.refresh_token,
        token_expires: now + tok.expires_in,
        can_create: allowed,
        role_checked_at: now,
        expires_at: now + SESSION_DAYS * 86_400,
    };
    let sid = session.id.clone();
    if let Err(e) = st.db.call(move |c| q::insert_session(c, &session)).await {
        tracing::error!("Session speichern: {e:#}");
        return text_error(StatusCode::INTERNAL_SERVER_ERROR, "Interner Fehler");
    }
    let mut resp = see_other(&st.cfg.url("/"));
    let h = resp.headers_mut();
    h.append(header::SET_COOKIE, set_cookie(&st.cfg, SESSION_COOKIE, &sid, "/", SESSION_DAYS * 86_400));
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
