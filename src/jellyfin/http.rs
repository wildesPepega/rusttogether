//! Admin-only routes: browse and search the Jellyfin libraries, posters, audio tracks, users.

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use super::{JfError, JfItem, default_audio};
use crate::admin::AdminUser;
use crate::app::AppState;
use crate::auth::session::json_error;
use crate::media::http::{MediaQuery, authorize};
use crate::tokens::MediaClaims;
use crate::settings::JellyfinConn;
use crate::youtube::VideoId;

const MAX_QUERY_CHARS: usize = 100;
const MAX_POSTER_BYTES: usize = 5 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/jellyfin/browse", get(browse))
        .route("/api/jellyfin/item/{id}", get(item))
        .route("/api/jellyfin/poster/{id}", get(poster))
        .route("/api/admin/jellyfin/users", post(users))
        .route("/api/admin/jellyfin/quickconnect", post(quick_connect_start))
        .route("/api/admin/jellyfin/quickconnect/poll", post(quick_connect_poll))
}

/// German message, no address and no key.
pub fn error_response(e: &JfError) -> Response {
    let status = match e {
        JfError::NotConfigured | JfError::QuickConnectOff => StatusCode::CONFLICT,
        JfError::NotFound => StatusCode::NOT_FOUND,
        _ => StatusCode::BAD_GATEWAY,
    };
    json_error(status, &e.to_string())
}

pub fn conn(st: &AppState) -> Result<JellyfinConn, Response> {
    st.live.jellyfin().ok_or_else(|| error_response(&JfError::NotConfigured))
}

/// A Jellyfin item id: 32 hex digits, returned in lowercase.
fn item_id(s: &str) -> Option<String> {
    (s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

fn bad_choice() -> Response {
    json_error(StatusCode::BAD_REQUEST, "Ungültige Auswahl")
}

#[derive(Deserialize)]
struct BrowseQuery {
    parent: Option<String>,
    q: Option<String>,
}

async fn browse(State(st): State<AppState>, _admin: AdminUser, Query(bq): Query<BrowseQuery>) -> Response {
    let parent = match bq.parent.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => match item_id(p) {
            Some(p) => Some(p),
            None => return bad_choice(),
        },
        None => None,
    };
    let query: Option<String> = bq.q.map(|q| q.chars().take(MAX_QUERY_CHARS).collect());
    let c = match conn(&st) {
        Ok(c) => c,
        Err(r) => return r,
    };
    match st.jellyfin.browse(&c, parent.as_deref(), query.as_deref()).await {
        Ok((entries, more)) => {
            let items: Vec<_> = entries
                .into_iter()
                .map(|e| {
                    let id = if e.playable { format!("jf-{}", e.id) } else { e.id.clone() };
                    json!({
                        "id": id,
                        "kind": e.kind,
                        "title": e.title,
                        "year": e.year,
                        "duration": e.duration,
                        "playable": e.playable,
                        "poster": format!("api/jellyfin/poster/{}", e.id),
                    })
                })
                .collect();
            Json(json!({ "items": items, "more": more, "audio_per_viewer": c.audio_per_viewer })).into_response()
        }
        Err(e) => error_response(&e),
    }
}

async fn item(State(st): State<AppState>, _admin: AdminUser, Path(id): Path<String>) -> Response {
    let Some(jf) = VideoId::parse(&id).and_then(|v| v.jellyfin().map(|r| r.item.to_string())) else {
        return bad_choice();
    };
    let c = match conn(&st) {
        Ok(c) => c,
        Err(r) => return r,
    };
    match st.jellyfin.item(&c, &jf).await {
        Ok(it) => Json(json!({
            "title": it.title,
            "duration": it.duration,
            "default_audio": default_audio(&it.audio),
            "audio": it.audio,
        }))
        .into_response(),
        Err(e) => error_response(&e),
    }
}

/// Passes a picture of a sensible size through.
pub async fn picture(st: &AppState, c: &JellyfinConn, item: &str) -> Response {
    let resp = match st.jellyfin.raw(c, &format!("/Items/{item}/Images/Primary?maxWidth=480&quality=85")).await {
        Ok(r) => r,
        Err(e) => return error_response(&e),
    };
    let ctype = resp.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    // no SVG: it can carry scripts
    let raster = ["image/jpeg", "image/png", "image/webp", "image/gif", "image/avif"].iter().any(|t| ctype.to_ascii_lowercase().starts_with(t));
    if !raster || resp.content_length().is_some_and(|n| n as usize > MAX_POSTER_BYTES) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match resp.bytes().await {
        Ok(b) if b.len() <= MAX_POSTER_BYTES => {
            ([(header::CONTENT_TYPE, ctype), (header::CACHE_CONTROL, "private, max-age=3600".to_string()), (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string())], b).into_response()
        }
        _ => StatusCode::BAD_GATEWAY.into_response(),
    }
}

async fn poster(State(st): State<AppState>, _admin: AdminUser, Path(id): Path<String>) -> Response {
    let Some(id) = item_id(&id) else {
        return bad_choice();
    };
    match conn(&st) {
        Ok(c) => picture(&st, &c, &id).await,
        Err(r) => r,
    }
}

#[derive(Deserialize)]
struct UsersBody {
    #[serde(default)]
    url: String,
    #[serde(default)]
    key: String,
}

/// The Jellyfin users, so the admin can pick one before saving. Empty fields mean the stored ones.
async fn users(State(st): State<AppState>, _admin: AdminUser, Json(body): Json<UsersBody>) -> Response {
    let stored = st.live.jellyfin_settings();
    let url = if body.url.trim().is_empty() { stored.url.clone() } else { body.url };
    let Some(clean) = crate::admin::clean_jellyfin_url(&url).filter(|u| !u.is_empty()) else {
        return json_error(StatusCode::BAD_REQUEST, "Jellyfin-Adresse ungültig (http:// oder https:// mit Rechnername)");
    };
    // the stored key only ever goes to the address it was entered for
    let key = match body.key.trim() {
        "" if clean == stored.url => stored.key,
        "" => String::new(),
        k => k.to_string(),
    };
    if key.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "Der Jellyfin-API-Schlüssel fehlt");
    }
    let Ok(url) = url::Url::parse(&clean) else {
        return json_error(StatusCode::BAD_REQUEST, "Jellyfin-Adresse ungültig (http:// oder https:// mit Rechnername)");
    };
    let c = JellyfinConn { url, key, user: String::new(), audio_per_viewer: false, max_bitrate: 0 };
    match st.jellyfin.users(&c).await {
        Ok(u) => Json(u).into_response(),
        Err(JfError::NotFound) => json_error(StatusCode::BAD_GATEWAY, "Unter dieser Adresse antwortet kein Jellyfin"),
        Err(e) => json_error(StatusCode::BAD_GATEWAY, &e.to_string()),
    }
}

// ---- playback for room members (media token + room access, like YouTube) ----

fn is_media_type(t: &str) -> bool {
    let t = t.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    t.starts_with("video/") || t.starts_with("audio/") || t == "application/mp4" || t == "application/octet-stream"
}

/// Context of the signatures in rewritten playlist links.
const HLS_TAG: &str = "jellyfin-hls";
const MAX_PLAYLIST_BYTES: usize = 2 * 1024 * 1024;
const MAX_SUBTITLE_BYTES: usize = 4 * 1024 * 1024;
const AUDIO_BITRATE: u64 = 192_000;

fn hls_response(body: String) -> Response {
    ([(header::CONTENT_TYPE, "application/vnd.apple.mpegurl"), (header::CACHE_CONTROL, "no-store")], body).into_response()
}

/// The audio track to play: room mode the one in the id, viewer mode the asked one; else the default.
fn audio_index(c: &JellyfinConn, fixed: Option<u32>, asked: Option<&str>, item: &JfItem) -> Option<u32> {
    let has = |i: &u32| item.audio.iter().any(|t| t.index == *i);
    let asked = if c.audio_per_viewer { asked.and_then(|t| t.parse::<u32>().ok()).filter(has) } else { None };
    asked.or(fixed.filter(has)).or_else(|| default_audio(&item.audio))
}

/// One Jellyfin transcoding per room, video, track and codecs.
fn play_session(room: i64, vid: &VideoId, audio: Option<u32>, vcodec: &str, acodec: &str, copy: bool) -> String {
    use sha2::Digest;
    let h = sha2::Sha256::digest(format!("{room}\n{vid}\n{audio:?}\n{vcodec}\n{acodec}\n{copy}"));
    hex::encode(h)[..32].to_string()
}

async fn playlist_text(resp: reqwest::Response) -> Result<String, JfError> {
    if resp.content_length().is_some_and(|n| n as usize > MAX_PLAYLIST_BYTES) {
        return Err(JfError::Invalid);
    }
    let b = resp.bytes().await.map_err(|_| JfError::Unreachable)?;
    let s = String::from_utf8(b.to_vec()).map_err(|_| JfError::Invalid)?;
    if b.len() > MAX_PLAYLIST_BYTES || !s.trim_start_matches('\u{feff}').starts_with("#EXTM3U") {
        return Err(JfError::Invalid);
    }
    Ok(s)
}

fn sign_for<'a>(st: &'a AppState, vid: &'a VideoId) -> impl Fn(&str) -> String + 'a {
    move |p: &str| st.tokens.tag(HLS_TAG, &format!("{vid}\n{p}"))
}

/// `/media/jf-…/master.m3u8`: Jellyfin's master playlist for this room, rewritten.
pub async fn master(st: &AppState, vid: &VideoId, claims: &MediaClaims, q: &MediaQuery) -> Response {
    let Some(r) = vid.jellyfin() else { return StatusCode::NOT_FOUND.into_response() };
    let c = match conn(st) {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let item = match st.jf_media.item(&c, r.item).await {
        Ok(i) => i,
        Err(e) => return error_response(&e),
    };
    let has = |list: &Option<String>, x: &str| list.as_deref().unwrap_or_default().split(',').any(|c| c == x);
    // H.264 first: Jellyfin encodes to the first codec, the others are only copied
    let vcodec = if has(&q.v, "av01") { "h264,av1" } else { "h264" };
    let acodec = if has(&q.a, "opus") { "aac,opus" } else { "aac" };
    let audio = audio_index(&c, r.audio, q.track.as_deref(), &item);
    let bitrate = c.max_bitrate.max(AUDIO_BITRATE * 2);
    let dir = format!("/Videos/{}/", r.item);
    let request = |copy: bool| {
        let session = play_session(claims.room, vid, audio, vcodec, acodec, copy);
        let mut p = url::form_urlencoded::Serializer::new(String::new());
        p.append_pair("MediaSourceId", &item.media_source)
            .append_pair("PlaySessionId", &session)
            .append_pair("DeviceId", "rusttogether")
            .append_pair("VideoCodec", vcodec)
            .append_pair("AudioCodec", acodec)
            .append_pair("MaxStreamingBitrate", &bitrate.to_string())
            .append_pair("VideoBitrate", &(bitrate - AUDIO_BITRATE).to_string())
            .append_pair("AudioBitrate", &AUDIO_BITRATE.to_string())
            .append_pair("TranscodingMaxAudioChannels", "2")
            .append_pair("SegmentContainer", "mp4")
            .append_pair("BreakOnNonKeyFrames", "true")
            .append_pair("RequireAvc", "false");
        if !copy {
            p.append_pair("AllowVideoStreamCopy", "false");
        }
        if let Some(a) = audio {
            p.append_pair("AudioStreamIndex", &a.to_string());
        }
        (session, format!("{dir}master.m3u8?{}", p.finish()))
    };
    let fetch = async |path: &str| playlist_text(st.jellyfin.raw(&c, path).await?).await;
    let text = async {
        // Copied video is cut at key frames. When Jellyfin does not know them it lists guessed times, and
        // the picture ends up seconds away from the player's clock, differently after every seek. Listing
        // the segments does not start a transcoding, so look first.
        let (session, path) = request(true);
        let t = fetch(&path).await?;
        let variant = super::hls::first_uri(&t).ok_or(JfError::Invalid)?;
        let variant = super::hls::upstream_path(&dir, variant);
        if !super::hls::allowed(&variant, r.item) {
            return Err(JfError::Invalid);
        }
        if !super::hls::equal_segments(&fetch(&variant).await?) {
            st.jf_media.add_session(claims.room, vid, &session);
            return Ok(t);
        }
        let (session, path) = request(false);
        st.jf_media.add_session(claims.room, vid, &session);
        fetch(&path).await
    }
    .await;
    match text {
        Ok(t) => {
            let token = q.t.clone().unwrap_or_default();
            hls_response(super::hls::rewrite_playlist(&t, &dir, "hls/", &token, sign_for(st, vid)))
        }
        Err(e) => {
            tracing::debug!(video = %vid, "Jellyfin-Playlist: {e}");
            error_response(&e)
        }
    }
}

/// `/media/jf-…/hls/<sig>/<path>`: a playlist (rewritten) or segment from Jellyfin, only with a valid signature.
pub async fn hls_part(
    State(st): State<AppState>,
    Path((video, sig, enc)): Path<(String, String, String)>,
    Query(q): Query<MediaQuery>,
) -> Response {
    let (vid, _) = match authorize(&st, &video, q.t.as_deref()) {
        Ok(x) => x,
        Err(s) => return s.into_response(),
    };
    let Some(r) = vid.jellyfin() else { return StatusCode::NOT_FOUND.into_response() };
    let Some(path) = super::hls::decode_path(&enc) else { return StatusCode::NOT_FOUND.into_response() };
    if !st.tokens.check_tag(HLS_TAG, &format!("{vid}\n{path}"), &sig) || !super::hls::allowed(&path, r.item) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let c = match conn(&st) {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let resp = match st.jellyfin.raw(&c, &path).await {
        Ok(r) => r,
        Err(e) => {
            tracing::debug!(video = %vid, "Jellyfin-Abruf: {e}");
            return error_response(&e);
        }
    };
    let file = path.split('?').next().unwrap_or_default();
    if file.ends_with(".m3u8") {
        let dir = &file[..file.rfind('/').map_or(0, |i| i + 1)];
        return match playlist_text(resp).await {
            Ok(t) => hls_response(super::hls::rewrite_playlist(&t, dir, "../", q.t.as_deref().unwrap_or_default(), sign_for(&st, &vid))),
            Err(e) => error_response(&e),
        };
    }
    // only media types: whatever else Jellyfin sends must not become a page on our origin
    let ctype = resp.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let ctype = if is_media_type(ctype) { ctype.to_string() } else { "application/octet-stream".to_string() };
    let mut out = axum::response::Response::builder()
        .status(StatusCode::OK)
        .header(header::CACHE_CONTROL, "private, max-age=600")
        .header(header::CONTENT_TYPE, ctype)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if let Some(v) = resp.headers().get(header::CONTENT_LENGTH) {
        out = out.header(header::CONTENT_LENGTH, v.clone());
    }
    out.body(axum::body::Body::from_stream(resp.bytes_stream())).unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

/// No chapters and no storyboard; text subtitles; the audio tracks when every viewer picks one.
pub async fn extras(st: &AppState, vid: &VideoId) -> Response {
    let empty = json!({ "chapters": [], "storyboard": null, "subtitles": [], "audio": [], "default_audio": null });
    let item = match (vid.jellyfin(), conn(st)) {
        (Some(r), Ok(c)) => st.jf_media.item(&c, r.item).await.ok().map(|i| (c, i)),
        _ => None,
    };
    let body = match item {
        Some((c, it)) => json!({
            "chapters": [],
            "storyboard": null,
            "subtitles": it.subtitles.iter().map(|s| json!({ "lang": s.index.to_string(), "name": s.name, "auto": false })).collect::<Vec<_>>(),
            "audio": if c.audio_per_viewer { json!(it.audio) } else { json!([]) },
            "default_audio": vid.jellyfin().and_then(|r| r.audio).filter(|a| it.audio.iter().any(|t| t.index == *a)).or_else(|| default_audio(&it.audio)),
        }),
        None => empty,
    };
    // asked again when the admin switches the audio mode
    ([(header::CACHE_CONTROL, "no-cache")], Json(body)).into_response()
}

/// A text subtitle as WebVTT; `index` is Jellyfin's stream index.
pub async fn subtitle(st: &AppState, vid: &VideoId, index: &str) -> Response {
    let (Some(r), Ok(index)) = (vid.jellyfin(), index.parse::<u32>()) else { return StatusCode::NOT_FOUND.into_response() };
    let c = match conn(st) {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let it = match st.jf_media.item(&c, r.item).await {
        Ok(i) => i,
        Err(e) => return error_response(&e),
    };
    if !it.subtitles.iter().any(|s| s.index == index) || item_id(&it.media_source).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let fetched = async {
        let resp = st.jellyfin.raw(&c, &format!("/Videos/{}/{}/Subtitles/{index}/0/Stream.vtt", r.item, it.media_source)).await?;
        let b = resp.bytes().await.map_err(|_| JfError::Unreachable)?;
        let ok = b.len() <= MAX_SUBTITLE_BYTES && b.strip_prefix("\u{feff}".as_bytes()).unwrap_or(&b).starts_with(b"WEBVTT");
        if ok { Ok(b) } else { Err(JfError::Invalid) }
    }
    .await;
    match fetched {
        Ok(b) => ([(header::CONTENT_TYPE, "text/vtt; charset=utf-8"), (header::CACHE_CONTROL, "private, max-age=3600")], b).into_response(),
        Err(e) => error_response(&e),
    }
}

/// The poster of a Jellyfin video in this room.
pub async fn thumb(st: &AppState, vid: &VideoId) -> Response {
    let Some(r) = vid.jellyfin() else { return StatusCode::NOT_FOUND.into_response() };
    match conn(st) {
        Ok(c) => picture(st, &c, r.item).await,
        Err(resp) => resp,
    }
}

/// Jellyfin forgets a Quick Connect code after a few minutes.
const QUICK_CONNECT_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// The one Quick Connect sign-in that may be running (the secret never leaves the server).
pub struct PendingQuickConnect {
    url: url::Url,
    secret: String,
    started: std::time::Instant,
}

#[derive(Deserialize)]
struct QuickConnectBody {
    url: String,
}

/// Starts a sign-in as a normal Jellyfin user: returns the code to confirm in Jellyfin.
async fn quick_connect_start(State(st): State<AppState>, _admin: AdminUser, Json(body): Json<QuickConnectBody>) -> Response {
    let Some(url) = crate::admin::clean_jellyfin_url(&body.url).filter(|u| !u.is_empty()).and_then(|u| url::Url::parse(&u).ok()) else {
        return json_error(StatusCode::BAD_REQUEST, "Jellyfin-Adresse ungültig (http:// oder https:// mit Rechnername)");
    };
    match st.jellyfin.quick_connect_start(&url).await {
        Ok(qc) => {
            *st.jellyfin.pending.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(PendingQuickConnect { url, secret: qc.secret, started: std::time::Instant::now() });
            Json(json!({ "code": qc.code })).into_response()
        }
        Err(JfError::NotFound) => json_error(StatusCode::BAD_GATEWAY, "Unter dieser Adresse antwortet kein Jellyfin"),
        Err(e) => error_response(&e),
    }
}

/// `waiting` until the user confirmed the code; then stores the sign-in and answers `done`.
async fn quick_connect_poll(State(st): State<AppState>, _admin: AdminUser) -> Response {
    let pending = {
        let mut p = st.jellyfin.pending.lock().unwrap_or_else(|e| e.into_inner());
        if p.as_ref().is_some_and(|x| x.started.elapsed() > QUICK_CONNECT_TTL) {
            *p = None;
            return json_error(StatusCode::GONE, "Der Code ist abgelaufen. Starte die Anmeldung neu.");
        }
        p.as_ref().map(|x| (x.url.clone(), x.secret.clone()))
    };
    let Some((url, secret)) = pending else {
        return json_error(StatusCode::CONFLICT, "Es läuft keine Quick-Connect-Anmeldung");
    };
    match st.jellyfin.quick_connect_finish(&url, &secret).await {
        Ok(None) => Json(json!({ "state": "waiting" })).into_response(),
        Ok(Some((token, user, name))) => {
            *st.jellyfin.pending.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let mut s = st.live.jellyfin_settings();
            s.url = url.as_str().trim_end_matches('/').to_string();
            s.key = token;
            s.user = user;
            s.user_name = name;
            if let Err(e) = crate::admin::save_jellyfin(&st, s).await {
                tracing::error!("Jellyfin speichern: {e:#}");
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Speichern fehlgeschlagen");
            }
            let mut reply = match crate::admin::payload(&st).await {
                Ok(v) => v,
                Err(_) => json!({}),
            };
            reply["state"] = json!("done");
            Json(reply).into_response()
        }
        Err(e) => error_response(&e),
    }
}
