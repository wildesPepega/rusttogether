//! First start: until an admin is set and the basic settings are saved, the server only offers the
//! setup page. Using it needs the code that the console prints at every start.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::extract::{Query, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::app::AppState;
use crate::auth::session::{CurrentUser, MaybeUser, json_error};
use crate::db::{Db, q};
use crate::settings::{
    KEY_ADMINS, KEY_APP_NAME, KEY_CACHE_TTL, KEY_DISCORD_ID, KEY_DISCORD_SECRET, KEY_KLIPY, KEY_ROOM_CREATION, KEY_ROOM_IDLE,
    KEY_SETUP_DONE, MAX_CACHE_TTL_MINUTES, MAX_ROOM_IDLE_DAYS, RoomCreation,
};
use crate::util::RateLimiter;
use crate::web::PeerIp;

const CODE_CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const WRONG_CODE: &str = "Der Einrichtungscode stimmt nicht. Er steht in der Server-Konsole.";
const TOO_MANY: &str = "Zu viele falsche Codes. Warte ein paar Minuten.";

pub struct Setup {
    code: String,
    done: AtomicBool,
    /// Wrong codes per IP: 20 per 10 minutes.
    attempts: Mutex<HashMap<IpAddr, RateLimiter>>,
}

fn normalize(code: &str) -> String {
    code.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect()
}

impl Setup {
    pub async fn load(db: &Db) -> anyhow::Result<Setup> {
        let done = db.call(|c| q::setting(c, KEY_SETUP_DONE)).await?.as_deref() == Some("1");
        let mut rng = rand::rng();
        let raw: String = (0..12)
            .map(|_| {
                use rand::RngExt;
                CODE_CHARS[rng.random_range(0..CODE_CHARS.len())] as char
            })
            .collect();
        let code = format!("{}-{}-{}", &raw[..4], &raw[4..8], &raw[8..]);
        Ok(Setup { code, done: AtomicBool::new(done), attempts: Mutex::new(HashMap::new()) })
    }

    /// The code as the console shows it (`ABCD-EFGH-JKLM`).
    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn done(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }

    pub(crate) fn set_done(&self, done: bool) {
        self.done.store(done, Ordering::Relaxed);
    }

    /// Case, spaces and dashes do not matter. Wrong codes are limited per IP.
    fn check(&self, input: Option<&str>, ip: IpAddr) -> Result<(), Response> {
        let mut map = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 10_000 {
            map.clear();
        }
        let limit = map.entry(ip).or_insert_with(|| RateLimiter::new(20, Duration::from_secs(600)));
        if !limit.peek(Instant::now()) {
            return Err(json_error(StatusCode::TOO_MANY_REQUESTS, TOO_MANY));
        }
        let given = normalize(input.unwrap_or(""));
        let want = normalize(&self.code);
        let same = given.len() == want.len() && given.bytes().zip(want.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
        if same {
            Ok(())
        } else {
            limit.check(Instant::now());
            Err(json_error(StatusCode::FORBIDDEN, WRONG_CODE))
        }
    }
}

/// Sets the setup back: the next start asks for an admin and the basic settings again.
/// A running server uses `AppState::reopen_setup` instead.
pub fn reset(db: &Db) -> anyhow::Result<()> {
    db.call_blocking(|c| {
        q::delete_setting(c, KEY_SETUP_DONE)?;
        q::delete_setting(c, KEY_ADMINS)
    })
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/setup", get(status))
        .route("/api/setup/discord", post(discord_app))
        .route("/api/setup/admin", post(claim_admin))
        .route("/api/setup/finish", post(finish))
}

fn see_other(location: String) -> Response {
    (StatusCode::SEE_OTHER, [(header::LOCATION, location)]).into_response()
}

/// Before the setup only the setup itself, static files, login and health checks answer.
/// Afterwards the setup is gone.
pub async fn gate(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let setup_api = path == "/api/setup" || path.starts_with("/api/setup/");
    if st.setup.done() {
        if path == "/setup" {
            return see_other(st.cfg.url("/"));
        }
        if setup_api {
            return json_error(StatusCode::NOT_FOUND, "Der Server ist schon eingerichtet.");
        }
        return next.run(req).await;
    }
    let open = path == "/setup"
        || setup_api
        || path == "/healthz"
        || path == "/api/me"
        || ["/static/", "/auth/", "/avatar/"].iter().any(|p| path.starts_with(p));
    if open {
        return next.run(req).await;
    }
    if req.method() == Method::GET && (path == "/" || path == "/admin" || path.starts_with("/r/")) {
        return see_other(st.cfg.url("/setup"));
    }
    json_error(StatusCode::SERVICE_UNAVAILABLE, "Der Server wird gerade eingerichtet. Schau gleich nochmal vorbei.")
}

#[derive(Deserialize)]
struct CodeQuery {
    code: Option<String>,
}

fn internal(e: anyhow::Error) -> Response {
    tracing::error!("Einrichtung: {e:#}");
    json_error(StatusCode::INTERNAL_SERVER_ERROR, "Interner Fehler")
}

/// What the setup page shows. Never the client secret.
async fn state_json(st: &AppState, me: Option<&crate::db::SessionRow>) -> Result<serde_json::Value, Response> {
    let known = st.db.call(|c| q::known_users(c, crate::util::now_unix() as i64, 500)).await.map_err(internal)?;
    let person = |id: u64| {
        let (name, avatar) = known
            .iter()
            .find(|(k, _, _)| *k == id)
            .map(|(_, n, a)| (Some(n.clone()), a.as_ref().map(|h| st.cfg.url(&format!("/avatar/{id}/{h}")))))
            .unwrap_or((None, None));
        json!({ "id": id.to_string(), "name": name, "avatar": avatar })
    };
    let from_config = !st.cfg.discord.client_id.is_empty() && !st.cfg.discord.client_secret.is_empty();
    let discord = st.live.discord(&st.cfg.discord);
    let text = st.live.text();
    Ok(json!({
        "public_url": st.cfg.url("/"),
        "public_url_defaulted": st.cfg.public_url_defaulted,
        "discord": {
            "configured": !discord.client_id.is_empty() && !discord.client_secret.is_empty(),
            "from_config": from_config,
            "client_id": discord.client_id,
            "redirect_url": st.cfg.url("/auth/callback"),
        },
        "me": match me {
            Some(s) => json!({ "logged_in": true, "id": s.discord_id.to_string(), "name": s.name,
                "avatar": s.avatar.as_ref().map(|h| st.cfg.url(&format!("/avatar/{}/{h}", s.discord_id))) }),
            None => json!({ "logged_in": false }),
        },
        "admin": st.live.admins().first().map(|id| person(*id)),
        "settings": {
            "room_creation": text.room_creation,
            "cache_ttl_minutes": st.live.cache_ttl_secs() / 60,
            "room_idle_days": st.live.room_idle_days(),
            "klipy_key": text.klipy_key,
            "app_name": text.app_name,
        },
        "limits": { "cache_ttl_minutes": MAX_CACHE_TTL_MINUTES, "room_idle_days": MAX_ROOM_IDLE_DAYS },
    }))
}

async fn reply(st: &AppState, me: Option<&crate::db::SessionRow>) -> Response {
    match state_json(st, me).await {
        Ok(v) => ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response(),
        Err(r) => r,
    }
}

async fn status(State(st): State<AppState>, PeerIp(ip): PeerIp, Query(qs): Query<CodeQuery>, MaybeUser(me): MaybeUser) -> Response {
    if let Err(r) = st.setup.check(qs.code.as_deref(), ip) {
        return r;
    }
    reply(&st, me.as_ref()).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscordApp {
    client_id: String,
    client_secret: String,
}

async fn discord_app(
    State(st): State<AppState>,
    PeerIp(ip): PeerIp,
    Query(qs): Query<CodeQuery>,
    MaybeUser(me): MaybeUser,
    Json(body): Json<DiscordApp>,
) -> Response {
    if let Err(r) = st.setup.check(qs.code.as_deref(), ip) {
        return r;
    }
    if !st.cfg.discord.client_id.is_empty() && !st.cfg.discord.client_secret.is_empty() {
        return json_error(StatusCode::CONFLICT, "Die Discord-Anwendung kommt aus der Serverkonfiguration.");
    }
    let id = body.client_id.trim().to_string();
    let secret = body.client_secret.trim().to_string();
    if !(15..=20).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_digit()) {
        return json_error(StatusCode::BAD_REQUEST, "Die Client ID besteht aus 15 bis 20 Ziffern.");
    }
    if !(8..=128).contains(&secret.len()) || !secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return json_error(StatusCode::BAD_REQUEST, "Das sieht nicht wie ein Client Secret aus.");
    }
    let (i, s) = (id.clone(), secret.clone());
    if let Err(e) = st
        .db
        .call(move |c| {
            q::set_setting(c, KEY_DISCORD_ID, &i)?;
            q::set_setting(c, KEY_DISCORD_SECRET, &s)
        })
        .await
    {
        return internal(e);
    }
    st.live.set_discord_app(id, secret);
    tracing::info!("Discord-Anwendung gespeichert");
    reply(&st, me.as_ref()).await
}

async fn claim_admin(State(st): State<AppState>, PeerIp(ip): PeerIp, Query(qs): Query<CodeQuery>, CurrentUser(me): CurrentUser) -> Response {
    if let Err(r) = st.setup.check(qs.code.as_deref(), ip) {
        return r;
    }
    let id = me.discord_id;
    if let Err(e) = st.db.call(move |c| q::set_setting(c, KEY_ADMINS, &id.to_string())).await {
        return internal(e);
    }
    st.live.set_admins(vec![id]);
    tracing::info!("{} ({id}) ist jetzt Admin", me.name);
    reply(&st, Some(&me)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Basics {
    room_creation: RoomCreation,
    cache_ttl_minutes: u64,
    room_idle_days: u64,
    #[serde(default)]
    klipy_key: String,
    #[serde(default)]
    app_name: String,
}

async fn finish(
    State(st): State<AppState>,
    PeerIp(ip): PeerIp,
    Query(qs): Query<CodeQuery>,
    CurrentUser(me): CurrentUser,
    body: axum::body::Bytes,
) -> Response {
    if let Err(r) = st.setup.check(qs.code.as_deref(), ip) {
        return r;
    }
    let Ok(b) = serde_json::from_slice::<Basics>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Ungültige Einstellungen");
    };
    if st.live.admins().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Leg zuerst einen Admin fest.");
    }
    if !st.live.is_admin(me.discord_id) {
        return json_error(StatusCode::FORBIDDEN, "Nur der Admin kann die Einrichtung abschließen.");
    }
    if b.cache_ttl_minutes > MAX_CACHE_TTL_MINUTES {
        return json_error(StatusCode::BAD_REQUEST, "Videos können höchstens 7 Tage aufgehoben werden");
    }
    if b.room_idle_days > MAX_ROOM_IDLE_DAYS {
        return json_error(StatusCode::BAD_REQUEST, "Räume können höchstens 365 Tage aufgehoben werden");
    }
    let key = b.klipy_key.trim().to_string();
    if !crate::admin::valid_klipy_key(&key) {
        return json_error(StatusCode::BAD_REQUEST, "Der KLIPY-Schlüssel enthält ungültige Zeichen");
    }
    let Some(name) = crate::settings::clean_app_name(&b.app_name) else {
        return json_error(StatusCode::BAD_REQUEST, "Der Name darf höchstens 40 Zeichen lang sein und nur eine Zeile haben");
    };
    let (ttl, idle, creation, k, n) = (b.cache_ttl_minutes, b.room_idle_days, b.room_creation, key.clone(), name.clone());
    if let Err(e) = st
        .db
        .call(move |c| {
            q::set_setting(c, KEY_CACHE_TTL, &ttl.to_string())?;
            q::set_setting(c, KEY_ROOM_IDLE, &idle.to_string())?;
            q::set_setting(c, KEY_ROOM_CREATION, creation.as_str())?;
            q::set_setting(c, KEY_KLIPY, &k)?;
            q::set_setting(c, KEY_APP_NAME, &n)?;
            q::set_setting(c, KEY_SETUP_DONE, "1")
        })
        .await
    {
        return internal(e);
    }
    st.live.set_cache_ttl_minutes(ttl);
    st.live.set_room_idle_days(idle);
    st.live.update_text(|t| {
        t.room_creation = creation;
        t.klipy_key = key;
        t.app_name = name;
    });
    st.setup.set_done(true);
    tracing::info!("Einrichtung abgeschlossen. Admin: {} ({})", me.name, me.discord_id);
    Json(json!({ "ok": true, "url": st.cfg.url("/") })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn codes_are_new_each_start_and_forgiving() {
        let db = Db::open_memory().unwrap();
        let a = Setup::load(&db).await.unwrap();
        let b = Setup::load(&db).await.unwrap();
        assert_ne!(a.code(), b.code());
        assert_eq!(a.code().len(), 14);
        assert!(!a.done());
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        assert!(a.check(Some(&a.code().to_lowercase().replace('-', " ")), ip).is_ok());
        assert!(a.check(Some(b.code()), ip).is_err());
        assert!(a.check(None, ip).is_err());
        db.call(|c| q::set_setting(c, KEY_SETUP_DONE, "1")).await.unwrap();
        assert!(Setup::load(&db).await.unwrap().done());
        reset(&db).unwrap();
        assert!(!Setup::load(&db).await.unwrap().done());
    }
}
