//! Admin page API: WatchMasters and retention settings, changed while the server runs.
//! Only the operator can access this API. Discord ids travel as strings
//! (they do not fit into a JavaScript number).

use std::collections::HashMap;

use axum::extract::{FromRequestParts, Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::AppState;
use crate::auth::session::{CurrentUser, json_error};
use crate::db::q;
use crate::settings::{KEY_APP_NAME, KEY_EMOTE_SETS, KEY_KLIPY, KEY_ROOM_CREATION, MAX_EMOTE_SETS, RoomCreation, KEY_CACHE_TTL, KEY_ROOM_IDLE, MAX_CACHE_TTL_MINUTES, MAX_ROOM_IDLE_DAYS};
use crate::util::now_unix;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/admin", get(overview))
        .route("/api/admin/watchmasters", post(add_watchmaster))
        .route("/api/admin/watchmasters/{id}", delete(remove_watchmaster))
        .route("/api/admin/settings", axum::routing::patch(update_settings))
        .route("/api/admin/emote-sets", post(add_emote_source))
        .route("/api/admin/emote-sets/{kind}/{id}", delete(remove_emote_source))
}

/// A logged-in admin; 401 without login, 403 for everybody else.
pub struct AdminUser;

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(s) = CurrentUser::from_request_parts(parts, st).await?;
        if st.live.is_admin(s.discord_id) {
            Ok(AdminUser)
        } else {
            Err(json_error(StatusCode::FORBIDDEN, "Nur für Admins"))
        }
    }
}

/// Discord ids are 15 to 20 digits; shorter ones are almost certainly typos.
fn parse_discord_id(s: &str) -> Option<u64> {
    let s = s.trim();
    if !(15..=20).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u64>().ok().filter(|id| *id > 0)
}

/// Notes: trimmed, inner whitespace collapsed, at most 60 characters, no control characters.
fn clean_note(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect()
}

fn internal(e: anyhow::Error) -> Response {
    tracing::error!("Admin: {e:#}");
    json_error(StatusCode::INTERNAL_SERVER_ERROR, "Interner Fehler")
}

/// Everything the admin page shows.
async fn payload(st: &AppState) -> anyhow::Result<Value> {
    let text = st.live.text();
    let (known, listed, rooms) = st
        .db
        .call(|c| Ok((q::known_users(c, now_unix() as i64, 500)?, q::watchmasters(c)?, q::count_rooms(c)?)))
        .await?;
    let by_id: HashMap<u64, (String, Option<String>)> = known.iter().map(|(id, name, av)| (*id, (name.clone(), av.clone()))).collect();
    let person = |id: u64| {
        let (name, avatar) = match by_id.get(&id) {
            Some((n, av)) => (Some(n.clone()), av.as_ref().map(|h| st.cfg.url(&format!("/avatar/{id}/{h}")))),
            None => (None, None),
        };
        json!({ "id": id.to_string(), "name": name, "avatar": avatar })
    };
    let cfg = &st.cfg;
    let configured = &cfg.discord.allowed_user_ids;
    let watchmasters: Vec<Value> = listed
        .iter()
        .map(|(id, note, added)| {
            let mut p = person(*id);
            p["note"] = json!(note);
            p["added_at"] = json!(added);
            p
        })
        .collect();
    let has_rights = |id: &u64| st.live.is_admin(*id) || configured.contains(id) || listed.iter().any(|(l, _, _)| l == id);
    let others: Vec<Value> = known
        .iter()
        .filter(|(id, _, _)| !has_rights(id))
        .take(30)
        .map(|(id, _, _)| person(*id))
        .collect();
    Ok(json!({
        "admins": st.live.admins().into_iter().map(person).collect::<Vec<_>>(),
        "configured": configured.iter().map(|id| person(*id)).collect::<Vec<_>>(),
        "watchmasters": watchmasters,
        "known": others,
        "roles": crate::auth::discord::uses_roles(&cfg.discord),
        "settings": {
            "cache_ttl_minutes": st.live.cache_ttl_secs() / 60,
            "room_idle_days": st.live.room_idle_days(),
            "room_creation": text.room_creation,
            "klipy_key": text.klipy_key,
            "app_name": text.app_name,
        },
        "emote_sets": text.emote_sets,
        "limits": { "cache_ttl_minutes": MAX_CACHE_TTL_MINUTES, "room_idle_days": MAX_ROOM_IDLE_DAYS },
        "rooms": rooms,
    }))
}

async fn reply(st: &AppState) -> Response {
    match payload(st).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => internal(e),
    }
}

async fn overview(State(st): State<AppState>, _admin: AdminUser) -> Response {
    reply(&st).await
}

#[derive(Deserialize)]
struct AddWatchmaster {
    id: String,
    #[serde(default)]
    note: String,
}

async fn add_watchmaster(State(st): State<AppState>, _admin: AdminUser, Json(body): Json<AddWatchmaster>) -> Response {
    let Some(id) = parse_discord_id(&body.id) else {
        return json_error(StatusCode::BAD_REQUEST, "Das ist keine Discord-ID (15 bis 20 Ziffern)");
    };
    if st.live.is_admin(id) || st.cfg.discord.allowed_user_ids.contains(&id) {
        return json_error(StatusCode::BAD_REQUEST, "Dieses Konto darf bereits Räume erstellen");
    }
    let note = clean_note(&body.note);
    let now = now_unix() as i64;
    // Update the live copy while still holding the DB lock, in commit order.
    let live = st.live.clone();
    if let Err(e) = st
        .db
        .call(move |c| {
            q::add_watchmaster(c, id, &note, now)?;
            live.set_watchmaster(id, true);
            Ok(())
        })
        .await
    {
        return internal(e);
    }
    tracing::info!("WatchMaster {id} hinzugefügt");
    reply(&st).await
}

async fn remove_watchmaster(State(st): State<AppState>, _admin: AdminUser, Path(id): Path<String>) -> Response {
    let Some(id) = parse_discord_id(&id) else {
        return json_error(StatusCode::NOT_FOUND, "Diesen WatchMaster gibt es nicht");
    };
    let live = st.live.clone();
    match st
        .db
        .call(move |c| {
            let removed = q::remove_watchmaster(c, id)?;
            live.set_watchmaster(id, false);
            Ok(removed)
        })
        .await
    {
        Ok(true) => {}
        Ok(false) => return json_error(StatusCode::NOT_FOUND, "Diesen WatchMaster gibt es nicht"),
        Err(e) => return internal(e),
    }
    tracing::info!("WatchMaster {id} entfernt");
    reply(&st).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateSettings {
    cache_ttl_minutes: Option<u64>,
    room_idle_days: Option<u64>,
    room_creation: Option<RoomCreation>,
    /// Empty turns GIFs off.
    klipy_key: Option<String>,
    /// Empty: "rusttogether".
    app_name: Option<String>,
}

/// KLIPY app keys: letters, digits, `-` and `_`, at most 100 characters (they end up in the page).
pub(crate) fn valid_klipy_key(k: &str) -> bool {
    k.len() <= 100 && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

async fn store_text(st: &AppState) -> anyhow::Result<()> {
    let t = st.live.text();
    let sets = serde_json::to_string(&t.emote_sets)?;
    st.db
        .call(move |c| {
            q::set_setting(c, KEY_ROOM_CREATION, t.room_creation.as_str())?;
            q::set_setting(c, KEY_KLIPY, &t.klipy_key)?;
            q::set_setting(c, KEY_APP_NAME, &t.app_name)?;
            q::set_setting(c, KEY_EMOTE_SETS, &sets)
        })
        .await
}

#[derive(Deserialize)]
struct AddEmoteSource {
    source: String,
}

async fn add_emote_source(State(st): State<AppState>, _admin: AdminUser, Json(body): Json<AddEmoteSource>) -> Response {
    if st.live.text().emote_sets.len() >= MAX_EMOTE_SETS {
        return json_error(StatusCode::BAD_REQUEST, "Mehr als 20 Emote-Sets gehen nicht");
    }
    let src = match st.emotes.resolve(&body.source).await {
        Ok(s) => s,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, &msg),
    };
    if st.live.text().emote_sets.iter().any(|s| s.kind == src.kind && s.id == src.id) {
        return json_error(StatusCode::BAD_REQUEST, "Das ist schon eingetragen");
    }
    tracing::info!("7TV-Emotes von „{}“ hinzugefügt", src.name);
    st.live.update_text(|t| t.emote_sets.push(src));
    if let Err(e) = store_text(&st).await {
        return internal(e);
    }
    st.emotes.set_sources(st.live.text().emote_sets);
    reply(&st).await
}

async fn remove_emote_source(State(st): State<AppState>, _admin: AdminUser, Path((kind, id)): Path<(String, String)>) -> Response {
    let mut removed = false;
    st.live.update_text(|t| {
        let before = t.emote_sets.len();
        t.emote_sets.retain(|s| !(s.kind == kind && s.id == id));
        removed = t.emote_sets.len() != before;
    });
    if !removed {
        return json_error(StatusCode::NOT_FOUND, "Dieses Emote-Set ist nicht eingetragen");
    }
    if let Err(e) = store_text(&st).await {
        return internal(e);
    }
    st.emotes.set_sources(st.live.text().emote_sets);
    reply(&st).await
}

async fn update_settings(State(st): State<AppState>, _admin: AdminUser, Json(body): Json<UpdateSettings>) -> Response {
    if body.cache_ttl_minutes.is_some_and(|m| m > MAX_CACHE_TTL_MINUTES) {
        return json_error(StatusCode::BAD_REQUEST, "Videos können höchstens 7 Tage aufgehoben werden");
    }
    if body.room_idle_days.is_some_and(|d| d > MAX_ROOM_IDLE_DAYS) {
        return json_error(StatusCode::BAD_REQUEST, "Räume können höchstens 365 Tage ungenutzt bleiben");
    }
    let key = body.klipy_key.as_deref().map(str::trim);
    if key.is_some_and(|k| !valid_klipy_key(k)) {
        return json_error(StatusCode::BAD_REQUEST, "Der KLIPY-Schlüssel enthält ungültige Zeichen");
    }
    let name = match body.app_name.as_deref().map(crate::settings::clean_app_name) {
        Some(None) => return json_error(StatusCode::BAD_REQUEST, "Der Name darf höchstens 40 Zeichen lang sein und nur eine Zeile haben"),
        Some(Some(n)) => Some(n),
        None => None,
    };
    if body.room_creation.is_some() || key.is_some() || name.is_some() {
        let (creation, key) = (body.room_creation, key.map(str::to_string));
        if let Some(n) = &name {
            tracing::info!("Name der Seite: {}", if n.is_empty() { crate::settings::DEFAULT_APP_NAME } else { n });
        }
        st.live.update_text(|t| {
            if let Some(n) = name {
                t.app_name = n;
            }
            if let Some(c) = creation {
                t.room_creation = c;
            }
            if let Some(k) = key {
                t.klipy_key = k;
            }
        });
        if let Err(e) = store_text(&st).await {
            return internal(e);
        }
        if let Some(c) = creation {
            tracing::info!("Räume erstellen dürfen jetzt: {}", c.as_str());
        }
    }
    let (ttl, idle) = (body.cache_ttl_minutes, body.room_idle_days);
    let live = st.live.clone();
    let res = st
        .db
        .call(move |c| {
            let tx = c.unchecked_transaction()?;
            if let Some(m) = ttl {
                q::set_setting(&tx, KEY_CACHE_TTL, &m.to_string())?;
            }
            if let Some(d) = idle {
                q::set_setting(&tx, KEY_ROOM_IDLE, &d.to_string())?;
            }
            tx.commit()?;
            if let Some(m) = ttl {
                live.set_cache_ttl_minutes(m);
            }
            if let Some(d) = idle {
                live.set_room_idle_days(d);
            }
            Ok(())
        })
        .await;
    if let Err(e) = res {
        return internal(e);
    }
    if let Some(m) = ttl {
        tracing::info!("Videos werden jetzt nach {m} min gelöscht (0 = nie)");
    }
    if let Some(d) = idle {
        tracing::info!("Räume werden jetzt nach {d} Tagen ohne Besuch gelöscht (0 = nie)");
    }
    reply(&st).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discord_ids() {
        assert_eq!(parse_discord_id(" 479277901171392532 "), Some(479277901171392532));
        assert_eq!(parse_discord_id("12345"), None);
        assert_eq!(parse_discord_id("4792779011713925x2"), None);
        assert_eq!(parse_discord_id("99999999999999999999"), None);
        assert_eq!(parse_discord_id("000000000000000000"), None);
    }

    #[test]
    fn notes() {
        assert_eq!(clean_note("  Bester \t Kumpel "), "Bester Kumpel");
        assert_eq!(clean_note(&"x".repeat(80)).len(), 60);
        assert_eq!(clean_note("a\u{7}b"), "ab");
    }
}
