//! A small fake Jellyfin server: two libraries, one movie with two audio tracks and subtitles,
//! one series with one episode, HLS playlists and segments. Records every request.
#![allow(dead_code)]
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use serde_json::{Value, json};

pub const KEY: &str = "jfKEYq9Zx7SECRETabc";
/// The token a normal user gets from Quick Connect.
pub const USER_TOKEN: &str = "userTOKENq9Zx7abcdef";
pub const QC_SECRET: &str = "qcSECRETnotForBrowsers42";
pub const QC_CODE: &str = "123456";
pub const USER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa01";
pub const MOVIES: &str = "f0000000000000000000000000000001";
pub const SHOWS: &str = "f0000000000000000000000000000002";
pub const MUSIC: &str = "f0000000000000000000000000000003";
pub const MOVIE: &str = "0123456789abcdef0123456789abcdef";
pub const SERIES: &str = "5e000000000000000000000000000001";
pub const SEASON: &str = "5e000000000000000000000000000002";
pub const EPISODE: &str = "e0000000000000000000000000000001";
/// A collection (BoxSet) holding the movie and the episode.
pub const COLLECTION: &str = "c0000000000000000000000000000001";
pub const SOURCE: &str = "50000000000000000000000000000001";
pub const SEGMENT: &[u8] = b"fake-fmp4-segment";
pub const INIT: &[u8] = b"fake-fmp4-init";

#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    /// Path and query as received.
    pub uri: String,
    pub authorized: bool,
}

#[derive(Default)]
pub struct FakeJellyfin {
    pub seen: Mutex<Vec<Seen>>,
    /// When set, every request gets this status.
    pub fail: Mutex<Option<u16>>,
    /// Segment files served instead of `SEGMENT`/`INIT` (name, e.g. "0.mp4" or "-1.mp4", to bytes).
    pub files: Mutex<HashMap<String, Vec<u8>>>,
    /// The media playlist served for `main.m3u8`, when set.
    pub media_playlist: Mutex<Option<String>>,
    /// Content type for segments and pictures instead of the right one.
    pub content_type: Mutex<Option<String>>,
    /// Quick Connect switched off by the Jellyfin admin.
    pub qc_disabled: std::sync::atomic::AtomicBool,
    /// The user confirmed the code in Jellyfin.
    pub qc_approved: std::sync::atomic::AtomicBool,
}

impl FakeJellyfin {
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
    pub fn paths(&self) -> Vec<String> {
        self.seen().into_iter().map(|s| s.uri).collect()
    }
    pub fn clear(&self) {
        self.seen.lock().unwrap().clear();
    }
}

fn auth_header(h: &HeaderMap) -> &str {
    h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default()
}

fn authorized(h: &HeaderMap) -> bool {
    let auth = auth_header(h);
    auth.starts_with("MediaBrowser ") && (auth.contains(&format!("Token=\"{KEY}\"")) || auth.contains(&format!("Token=\"{USER_TOKEN}\"")))
}

fn admin_key(h: &HeaderMap) -> bool {
    auth_header(h).contains(&format!("Token=\"{KEY}\""))
}

/// Quick Connect needs no login, but a client description.
fn quick_connect(f: &FakeJellyfin, method: &str, path: &str, q: &HashMap<String, String>, h: &HeaderMap, body: &str) -> Option<Response> {
    use std::sync::atomic::Ordering::SeqCst;
    let described = auth_header(h).starts_with("MediaBrowser ") && auth_header(h).contains("DeviceId=");
    let r = match (method, path) {
        ("GET", "/QuickConnect/Enabled") => axum::Json(json!(!f.qc_disabled.load(SeqCst))).into_response(),
        ("POST", "/QuickConnect/Initiate") if !described => (StatusCode::BAD_REQUEST, "").into_response(),
        ("POST", "/QuickConnect/Initiate") if f.qc_disabled.load(SeqCst) => (StatusCode::UNAUTHORIZED, "").into_response(),
        ("POST", "/QuickConnect/Initiate") => axum::Json(json!({"Secret": QC_SECRET, "Code": QC_CODE, "Authenticated": false})).into_response(),
        ("GET", "/QuickConnect/Connect") if q.get("secret").map(String::as_str) == Some(QC_SECRET) => {
            axum::Json(json!({"Secret": QC_SECRET, "Code": QC_CODE, "Authenticated": f.qc_approved.load(SeqCst)})).into_response()
        }
        ("GET", "/QuickConnect/Connect") => (StatusCode::NOT_FOUND, "").into_response(),
        ("POST", "/Users/AuthenticateWithQuickConnect") => {
            let ok = serde_json::from_str::<Value>(body).ok().and_then(|v| v["Secret"].as_str().map(|s| s == QC_SECRET)).unwrap_or(false);
            if ok && described && f.qc_approved.load(SeqCst) {
                axum::Json(json!({"AccessToken": USER_TOKEN, "User": {"Id": USER, "Name": "Paula"}})).into_response()
            } else {
                (StatusCode::UNAUTHORIZED, "").into_response()
            }
        }
        _ => return None,
    };
    Some(r)
}

fn query_map(q: &Option<String>) -> HashMap<String, String> {
    url::form_urlencoded::parse(q.as_deref().unwrap_or_default().as_bytes()).into_owned().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect()
}

fn stream(kind: &str, index: u32, lang: &str, title: &str, default: bool, text: bool) -> Value {
    json!({"Type": kind, "Index": index, "Language": lang, "DisplayTitle": title, "IsDefault": default, "IsTextSubtitleStream": text, "Codec": "x"})
}

fn movie() -> Value {
    json!({
        "Id": MOVIE, "Name": "Testfilm", "Type": "Movie", "ProductionYear": 2020, "RunTimeTicks": 72_000_000_000_i64,
        "MediaSources": [{
            "Id": SOURCE,
            "MediaStreams": [
                stream("Video", 0, "und", "1080p H264", true, false),
                stream("Audio", 1, "ger", "Deutsch - AC3 - 5.1", false, false),
                stream("Audio", 2, "eng", "English - AAC - Stereo", true, false),
                stream("Subtitle", 3, "ger", "Deutsch - SUBRIP", false, true),
                stream("Subtitle", 4, "eng", "English - PGSSUB", false, false),
            ]
        }]
    })
}

fn episode() -> Value {
    json!({
        "Id": EPISODE, "Name": "Pilot", "Type": "Episode", "SeriesName": "Testserie", "ParentIndexNumber": 1, "IndexNumber": 2,
        "RunTimeTicks": 15_000_000_000_i64, "ProductionYear": 2021,
        "MediaSources": [{"Id": EPISODE, "MediaStreams": [stream("Audio", 1, "eng", "English", true, false)]}]
    })
}

fn series() -> Value {
    json!({"Id": SERIES, "Name": "Testserie", "Type": "Series", "ProductionYear": 2021})
}

fn season() -> Value {
    json!({"Id": SEASON, "Name": "Staffel 1", "Type": "Season", "IndexNumber": 1, "SeriesName": "Testserie"})
}

fn items(list: Vec<Value>) -> Response {
    let n = list.len();
    axum::Json(json!({"Items": list, "TotalRecordCount": n})).into_response()
}

const MASTER: &str = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=8000000,CODECS=\"avc1.640028,mp4a.40.2\"\nmain.m3u8?MediaSourceId=SRC&PlaySessionId=PS&api_key=KEYX\n";

fn media_playlist() -> String {
    "#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-MAP:URI=\"hls1/main/-1.mp4?PlaySessionId=PS&api_key=KEYX\"\n#EXTINF:6.0,\nhls1/main/0.mp4?PlaySessionId=PS&runtimeTicks=0&ApiKey=KEYX\n#EXT-X-ENDLIST\n".replace("KEYX", KEY)
}

async fn handle(State(f): State<Arc<FakeJellyfin>>, method: Method, uri: Uri, RawQuery(q): RawQuery, h: HeaderMap, body: String) -> Response {
    let ok = authorized(&h);
    f.seen.lock().unwrap().push(Seen { method: method.to_string(), uri: uri.to_string(), authorized: ok });
    if let Some(code) = *f.fail.lock().unwrap() {
        return (StatusCode::from_u16(code).unwrap(), "fail").into_response();
    }
    let path = uri.path().to_string();
    // pictures need no key in Jellyfin
    let forced = f.content_type.lock().unwrap().clone();
    if path.starts_with("/Items/") && path.ends_with("/Images/Primary") {
        return ([("content-type", forced.unwrap_or("image/jpeg".into()))], b"jpeg".to_vec()).into_response();
    }
    let qm = query_map(&q);
    if let Some(r) = quick_connect(&f, method.as_str(), &path, &qm, &h, &body) {
        return r;
    }
    if !ok {
        return (StatusCode::UNAUTHORIZED, "").into_response();
    }
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method.as_str(), segs.as_slice()) {
        ("GET", ["Users"]) if !admin_key(&h) => (StatusCode::FORBIDDEN, "").into_response(),
        ("GET", ["Users"]) => axum::Json(json!([{"Id": USER, "Name": "Paula"}])).into_response(),
        ("GET", ["UserViews"]) => items(vec![
            json!({"Id": MOVIES, "Name": "Filme", "Type": "CollectionFolder", "CollectionType": "movies"}),
            json!({"Id": SHOWS, "Name": "Serien", "Type": "CollectionFolder", "CollectionType": "tvshows"}),
            json!({"Id": MUSIC, "Name": "Musik", "Type": "CollectionFolder", "CollectionType": "music"}),
        ]),
        ("GET", ["Items"]) => {
            if qm.get("userid").map(String::as_str) != Some(USER) {
                return (StatusCode::BAD_REQUEST, "userId").into_response();
            }
            if let Some(ids) = qm.get("ids") {
                return match ids.as_str() {
                    MOVIE => items(vec![movie()]),
                    EPISODE => items(vec![episode()]),
                    SERIES => items(vec![series()]),
                    SEASON => items(vec![season()]),
                    COLLECTION => items(vec![json!({"Id": COLLECTION, "Name": "Sammlung", "Type": "BoxSet"})]),
                    _ => items(vec![]),
                };
            }
            // like Jellyfin: the search looks at names only, and at types and parents
            let types: Option<Vec<String>> = qm.get("includeitemtypes").map(|t| t.split(',').map(str::to_string).collect());
            let under = |v: &Value| -> bool {
                let id = v["Id"].as_str().unwrap();
                match qm.get("parentid").map(String::as_str) {
                    None => true,
                    Some(MOVIES) => id == MOVIE,
                    Some(SHOWS) => [SERIES, SEASON, EPISODE].contains(&id),
                    Some(SERIES) => [SEASON, EPISODE].contains(&id),
                    Some(SEASON) => id == EPISODE,
                    Some(COLLECTION) => [MOVIE, EPISODE].contains(&id),
                    Some(_) => false,
                }
            };
            let wanted = |v: &Value| -> bool {
                types.as_ref().is_none_or(|t| t.iter().any(|t| t == v["Type"].as_str().unwrap()))
                    && qm.get("parentindexnumber").is_none_or(|n| v["ParentIndexNumber"].as_u64().map(|x| x.to_string()).as_deref() == Some(n.as_str()))
            };
            if let Some(term) = qm.get("searchterm") {
                let all = [movie(), episode(), series(), json!({"Id": "a0000000000000000000000000000009", "Name": "Testlied", "Type": "Audio"})];
                let t = term.to_lowercase();
                return items(all.into_iter().filter(|v| v["Name"].as_str().unwrap().to_lowercase().contains(&t) && wanted(v) && under(v)).collect());
            }
            if qm.get("recursive").map(String::as_str) == Some("true") {
                let all = [movie(), episode(), series(), season()];
                return items(all.into_iter().filter(|v| wanted(v) && under(v)).collect());
            }
            match qm.get("parentid").map(String::as_str) {
                Some(MOVIES) => items(vec![movie()]),
                Some(SHOWS) => items(vec![json!({"Id": SERIES, "Name": "Testserie", "Type": "Series", "ProductionYear": 2021})]),
                Some(SERIES) => items(vec![json!({"Id": SEASON, "Name": "Staffel 1", "Type": "Season", "IndexNumber": 1})]),
                Some(SEASON) => items(vec![episode()]),
                _ => items(vec![]),
            }
        }
        ("GET", ["Videos", id, "master.m3u8"]) if *id == MOVIE || *id == EPISODE => {
            ([("content-type", "application/vnd.apple.mpegurl")], MASTER.replace("KEYX", KEY)).into_response()
        }
        ("GET", ["Videos", id, "main.m3u8"]) if *id == MOVIE || *id == EPISODE => {
            let body = f.media_playlist.lock().unwrap().clone().unwrap_or_else(media_playlist);
            ([("content-type", "application/vnd.apple.mpegurl")], body).into_response()
        }
        ("GET", ["Videos", id, "hls1", "main", name]) if *id == MOVIE || *id == EPISODE => {
            if let Some(b) = f.files.lock().unwrap().get(*name) {
                return ([("content-type", "video/mp4")], b.clone()).into_response();
            }
            let body = if *name == "-1.mp4" { INIT } else { SEGMENT };
            ([("content-type", forced.unwrap_or("video/mp4".into()))], body.to_vec()).into_response()
        }
        ("GET", ["Videos", id, _source, "Subtitles", index, "0", "Stream.vtt"]) if *id == MOVIE => {
            ([("content-type", "text/vtt")], format!("WEBVTT\n\n00:00.000 --> 00:01.000\nUntertitel {index}\n")).into_response()
        }
        ("DELETE", ["Videos", "ActiveEncodings"]) => StatusCode::NO_CONTENT.into_response(),
        _ => (StatusCode::NOT_FOUND, "").into_response(),
    }
}

pub async fn fake_jellyfin() -> (String, Arc<FakeJellyfin>) {
    let f = Arc::new(FakeJellyfin::default());
    let app = Router::new().route("/", get(|| async { "" })).fallback(any(handle)).with_state(f.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{addr}"), f)
}

/// The connection to the fake, as the admin page would store it.
pub fn conn(base: &str, audio_per_viewer: bool) -> rusttogether::settings::JellyfinConn {
    rusttogether::settings::JellyfinConn {
        url: url::Url::parse(base).unwrap(),
        key: KEY.into(),
        user: USER.into(),
        audio_per_viewer,
        max_bitrate: 8_000_000,
    }
}

/// Stores the fake as the server's Jellyfin, as the admin page would.
pub fn store(state: &rusttogether::app::AppState, base: &str, audio_per_viewer: bool) {
    state.live.set_jellyfin(rusttogether::settings::JellyfinSettings {
        url: base.into(),
        key: KEY.into(),
        user: USER.into(),
        audio_per_viewer,
        bitrate: 8,
        user_name: String::new(),
    });
}

/// A login session for `discord_id`; the value for a `cookie` header.
pub fn session_cookie(db: &rusttogether::db::Db, discord_id: u64) -> String {
    let id = format!("testsession{discord_id}");
    let row = rusttogether::db::SessionRow {
        id: id.clone(),
        discord_id,
        name: format!("user{discord_id}"),
        avatar: None,
        access_token: "a".into(),
        refresh_token: "r".into(),
        token_expires: i64::MAX / 2,
        can_create: true,
        role_checked_at: i64::MAX / 2,
        expires_at: i64::MAX / 2,
        room_id: None,
    };
    db.call_blocking(move |c| rusttogether::db::q::insert_session(c, &row)).unwrap();
    format!("rt_session={id}")
}
