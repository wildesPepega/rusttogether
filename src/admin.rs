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
use crate::settings::KEY_CLOUDFLARED;
use crate::limits::{DEFS, LimitDef};
use crate::settings::{JellyfinSettings, KEY_JF_AUDIO, KEY_JF_BITRATE, KEY_JF_KEY, KEY_JF_URL, KEY_JF_USER, KEY_JF_USER_NAME, MAX_JF_BITRATE};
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
pub(crate) async fn payload(st: &AppState) -> anyhow::Result<Value> {
    let text = st.live.text();
    let jf = st.live.jellyfin_settings();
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
            "login_watchmasters_only": text.login_watchmasters_only,
            "klipy_key": text.klipy_key,
            "app_name": text.app_name,
            "events": crate::events::states(&text.events),
            "rate_limits": rate_limits(st),
            "cloudflared": st.live.cloudflared(),
            // set in the configuration under this name
            "cloudflared_fixed": st.cfg.cloudflared.map(|_| "RT_CLOUDFLARED"),
            "youtube_cookies": {
                "stored": st.live.youtube_cookies().map(|c| crate::youtube::cookies::summary(&c, now_unix())),
                "file": cfg.ytdlp.cookies.is_some(),
            },
            "jellyfin": {
                "url": jf.url,
                "key_set": !jf.key.is_empty(),
                "user": jf.user,
                "audio": if jf.audio_per_viewer { "viewer" } else { "room" },
                "bitrate": jf.bitrate,
                "user_name": jf.user_name,
            },
        },
        "emote_sets": text.emote_sets,
        "limits": { "cache_ttl_minutes": MAX_CACHE_TTL_MINUTES, "room_idle_days": MAX_ROOM_IDLE_DAYS },
        "rooms": rooms,
    }))
}

fn rate_limits(st: &AppState) -> Vec<Value> {
    DEFS.iter()
        .map(|d| {
            json!({
                "key": d.key, "title": d.title, "unit": d.unit, "value": st.limits.get(d.limit),
                "default": d.default, "min": d.min, "max": d.max,
                // set in the configuration under this name
                "fixed": st.limits.is_fixed(d.limit).then_some(d.var),
            })
        })
        .collect()
}

/// Checks the wanted rate limits; `None` means back to the default.
fn parse_limits(st: &AppState, wanted: &HashMap<String, Option<u32>>) -> Result<Vec<(&'static LimitDef, Option<u32>)>, String> {
    wanted
        .iter()
        .map(|(key, v)| {
            let d = DEFS.iter().find(|d| d.key == key).ok_or("Dieses Limit gibt es nicht")?;
            if st.limits.is_fixed(d.limit) {
                return Err(format!("„{}“ ist in der Serverkonfiguration festgelegt ({})", d.title, d.var));
            }
            if v.is_some_and(|v| !d.valid(v)) {
                return Err(format!("„{}“ muss zwischen {} und {} liegen", d.title, d.min, d.max));
            }
            Ok((d, *v))
        })
        .collect()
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
    login_watchmasters_only: Option<bool>,
    /// Empty turns GIFs off.
    klipy_key: Option<String>,
    /// Empty: "rusttogether".
    app_name: Option<String>,
    /// Empty disconnects.
    jellyfin_url: Option<String>,
    /// Empty keeps the stored key, "-" deletes it.
    jellyfin_key: Option<String>,
    jellyfin_user: Option<String>,
    /// "room" or "viewer".
    jellyfin_audio: Option<String>,
    /// Mbit/s.
    jellyfin_bitrate: Option<u64>,
    /// Text of a `cookies.txt`, "-" deletes the stored one.
    youtube_cookies: Option<String>,
    /// Seasonal events to switch on or off.
    #[serde(default)]
    events: HashMap<String, bool>,
    /// Only reachable through a cloudflared tunnel.
    cloudflared: Option<bool>,
    /// Key of the limit to its new value, null for the default.
    #[serde(default)]
    rate_limits: HashMap<String, Option<u32>>,
}

/// Jellyfin address: http(s) with a host, stored without a trailing slash; empty = not set.
pub(crate) fn clean_jellyfin_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Some(String::new());
    }
    let u = url::Url::parse(raw).ok()?;
    let ok = matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| !h.is_empty()) && u.query().is_none() && u.fragment().is_none() && u.username().is_empty();
    ok.then(|| u.as_str().trim_end_matches('/').to_string())
}

fn jellyfin_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Applies the Jellyfin fields of a settings update; `Err` carries the message for the admin.
async fn update_jellyfin(st: &AppState, body: &UpdateSettings) -> Result<bool, Response> {
    let bad = |m: &str| Err(json_error(StatusCode::BAD_REQUEST, m));
    if body.jellyfin_url.is_none() && body.jellyfin_key.is_none() && body.jellyfin_user.is_none() && body.jellyfin_audio.is_none() && body.jellyfin_bitrate.is_none() {
        return Ok(false);
    }
    let mut s = st.live.jellyfin_settings();
    if let Some(u) = &body.jellyfin_url {
        match clean_jellyfin_url(u) {
            // the stored key only ever goes to the address it was entered for
            Some(u) if !u.is_empty() && u != s.url && !s.key.is_empty() && body.jellyfin_key.as_deref().is_none_or(|k| k.trim().is_empty()) => {
                return bad("Für eine neue Jellyfin-Adresse bitte den API-Schlüssel neu eingeben");
            }
            Some(u) => s.url = u,
            None => return bad("Jellyfin-Adresse ungültig (http:// oder https:// mit Rechnername)"),
        }
    }
    let (old_key, old_user) = (s.key.clone(), s.user.clone());
    match body.jellyfin_key.as_deref().map(str::trim) {
        None | Some("") => {}
        Some("-") => s.key.clear(),
        Some(k) if jellyfin_token(k) => s.key = k.to_string(),
        Some(_) => return bad("Der Jellyfin-API-Schlüssel enthält ungültige Zeichen"),
    }
    if let Some(u) = body.jellyfin_user.as_deref().map(str::trim) {
        if !u.is_empty() && !(u.len() <= 64 && jellyfin_token(u)) {
            return bad("Jellyfin-Benutzer ungültig");
        }
        s.user = u.to_string();
    }
    match body.jellyfin_audio.as_deref() {
        None => {}
        Some("room") => s.audio_per_viewer = false,
        Some("viewer") => s.audio_per_viewer = true,
        Some(_) => return bad("Tonspur-Modus muss room oder viewer sein"),
    }
    if let Some(b) = body.jellyfin_bitrate {
        if !(1..=MAX_JF_BITRATE).contains(&b) {
            return bad("Die Bitrate muss zwischen 1 und 200 Mbit/s liegen");
        }
        s.bitrate = b;
    }
    if s.key != old_key || s.user != old_user {
        s.user_name.clear();
    }
    save_jellyfin(st, s).await.map_err(internal)?;
    Ok(true)
}

/// Stores the Jellyfin settings and uses them from now on.
pub(crate) async fn save_jellyfin(st: &AppState, s: JellyfinSettings) -> anyhow::Result<()> {
    let stored = s.clone();
    st.db
        .call(move |c| {
            let tx = c.unchecked_transaction()?;
            for (k, v) in [(KEY_JF_URL, &stored.url), (KEY_JF_KEY, &stored.key), (KEY_JF_USER, &stored.user), (KEY_JF_USER_NAME, &stored.user_name)] {
                if v.is_empty() {
                    q::delete_setting(&tx, k)?;
                } else {
                    q::set_setting(&tx, k, v)?;
                }
            }
            q::set_setting(&tx, KEY_JF_AUDIO, if stored.audio_per_viewer { "viewer" } else { "room" })?;
            q::set_setting(&tx, KEY_JF_BITRATE, &stored.bitrate.to_string())?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    let connected = !s.url.is_empty() && !s.key.is_empty();
    tracing::info!("Jellyfin {}", if connected { format!("eingerichtet: {}", s.url) } else { "getrennt".to_string() });
    st.live.set_jellyfin(s);
    st.rooms.jellyfin_changed().await;
    Ok(())
}

/// KLIPY app keys: letters, digits, `-` and `_`, at most 100 characters (they end up in the page).
pub(crate) fn valid_klipy_key(k: &str) -> bool {
    k.len() <= 100 && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

async fn store_text(st: &AppState) -> anyhow::Result<()> {
    let t = st.live.text();
    let sets = serde_json::to_string(&t.emote_sets)?;
    let events = serde_json::to_string(&t.events)?;
    st.db
        .call(move |c| {
            q::set_setting(c, KEY_ROOM_CREATION, t.room_creation.as_str())?;
            q::set_setting(c, crate::settings::KEY_LOGIN_RESTRICTED, if t.login_watchmasters_only { "1" } else { "0" })?;
            q::set_setting(c, KEY_KLIPY, &t.klipy_key)?;
            q::set_setting(c, crate::settings::KEY_EVENTS, &events)?;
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
    if !body.events.keys().all(|id| crate::events::exists(id)) {
        return json_error(StatusCode::BAD_REQUEST, "Dieses Event gibt es nicht");
    }
    let tunnel = body.cloudflared;
    if tunnel.is_some() && st.cfg.cloudflared.is_some() {
        return json_error(StatusCode::BAD_REQUEST, "Der Tunnel ist in der Serverkonfiguration festgelegt (RT_CLOUDFLARED)");
    }
    let cookies = match body.youtube_cookies.as_deref().map(str::trim) {
        None => None,
        Some("-") => Some(None),
        Some(text) => match crate::youtube::cookies::clean(text, now_unix()) {
            Some(c) => Some(Some(c)),
            None => return json_error(StatusCode::BAD_REQUEST, "Darin stehen keine gültigen YouTube-Cookies. Gebraucht wird der Inhalt einer cookies.txt im Netscape-Format."),
        },
    };
    let limits = match parse_limits(&st, &body.rate_limits) {
        Ok(l) => l,
        Err(m) => return json_error(StatusCode::BAD_REQUEST, &m),
    };
    // checked last among the inputs, so a rejected request changes nothing
    if let Err(r) = update_jellyfin(&st, &body).await {
        return r;
    }
    if body.room_creation.is_some() || key.is_some() || name.is_some() || body.login_watchmasters_only.is_some() || !body.events.is_empty() {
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
            if let Some(v) = body.login_watchmasters_only {
                t.login_watchmasters_only = v;
            }
            t.events.extend(body.events);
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
    let live_limits = st.limits.clone();
    let changed: Vec<String> = limits.iter().map(|(d, v)| format!("{} {}", d.title, v.unwrap_or(d.default))).collect();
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
            if let Some(on) = tunnel {
                q::set_setting(&tx, KEY_CLOUDFLARED, if on { "true" } else { "false" })?;
            }
            match &cookies {
                Some(Some(text)) => q::set_setting(&tx, crate::settings::KEY_YT_COOKIES, text)?,
                Some(None) => q::delete_setting(&tx, crate::settings::KEY_YT_COOKIES)?,
                None => {}
            }
            for (d, v) in &limits {
                match v {
                    Some(v) => q::set_setting(&tx, &d.db_key(), &v.to_string())?,
                    None => q::delete_setting(&tx, &d.db_key())?,
                }
            }
            tx.commit()?;
            if let Some(c) = cookies {
                tracing::info!("YouTube-Cookies {}", if c.is_some() { "gespeichert" } else { "gelöscht" });
                live.set_youtube_cookies(c);
            }
            if let Some(on) = tunnel {
                live.set_cloudflared(on);
            }
            for (d, v) in limits {
                live_limits.set(d.limit, v.unwrap_or(d.default));
            }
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
    if let Some(on) = tunnel {
        tracing::info!("cloudflared-Tunnel: {}", if on { "an" } else { "aus" });
    }
    if !changed.is_empty() {
        tracing::info!("Limits geändert: {}", changed.join(", "));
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
