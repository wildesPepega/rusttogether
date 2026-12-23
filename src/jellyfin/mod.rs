//! Jellyfin: the admin connects a server on the admin page; admins add its movies and episodes to a
//! room. The key goes to Jellyfin in a header only and never to a browser.

pub mod hls;
pub mod http;
pub mod media;

use std::time::Duration;

use serde::Deserialize;

use crate::settings::JellyfinConn;

/// Sent with every request (Jellyfin names its clients and devices).
const DEVICE: &str = "rusttogether";
const JSON_TIMEOUT: Duration = Duration::from_secs(15);
/// Segments can take a while when Jellyfin transcodes.
const RAW_TIMEOUT: Duration = Duration::from_secs(120);
/// Browsing lists at most this many entries; the rest is reached by search.
const BROWSE_LIMIT: usize = 300;
/// Libraries without videos.
const NO_VIDEO_LIBRARIES: &[&str] = &["music", "books", "photos", "livetv", "playlists"];

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum JfError {
    #[error("Jellyfin ist nicht eingerichtet")]
    NotConfigured,
    #[error("Jellyfin nicht erreichbar")]
    Unreachable,
    #[error("Jellyfin lehnt den Schlüssel ab")]
    Unauthorized,
    #[error("Nicht gefunden")]
    NotFound,
    #[error("Jellyfin antwortet mit Fehler {0}")]
    Status(u16),
    #[error("Jellyfin hat unerwartet geantwortet")]
    Invalid,
    #[error("Quick Connect ist auf diesem Jellyfin ausgeschaltet. Frag den Jellyfin-Admin, ob er es einschaltet.")]
    QuickConnectOff,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct JfUser {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JfKind {
    Folder,
    Series,
    Season,
    Movie,
    Episode,
    Video,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct JfEntry {
    /// The Jellyfin item id (32 lowercase hex).
    pub id: String,
    pub kind: JfKind,
    pub title: String,
    pub year: Option<i32>,
    /// Seconds.
    pub duration: Option<f64>,
    pub playable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct JfTrack {
    /// Jellyfin's stream index (used for `AudioStreamIndex` and subtitle URLs).
    pub index: u32,
    pub lang: String,
    pub name: String,
    pub default: bool,
}

#[derive(Debug, Clone)]
pub struct JfItem {
    pub id: String,
    pub title: String,
    /// Seconds.
    pub duration: f64,
    pub media_source: String,
    pub audio: Vec<JfTrack>,
    /// Text subtitles only (picture subtitles cannot become WebVTT).
    pub subtitles: Vec<JfTrack>,
}

/// German first, else the track Jellyfin marks as default, else the first.
pub fn default_audio(tracks: &[JfTrack]) -> Option<u32> {
    let german = |t: &&JfTrack| matches!(t.lang.to_ascii_lowercase().as_str(), "ger" | "deu" | "de");
    tracks.iter().find(german).or_else(|| tracks.iter().find(|t| t.default)).or(tracks.first()).map(|t| t.index)
}

/// A running Quick Connect sign-in. The secret stays on the server.
#[derive(Debug, Clone)]
pub struct QuickConnect {
    pub secret: String,
    pub code: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct RawQuickConnect {
    secret: String,
    code: String,
    authenticated: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawAuth {
    access_token: String,
    user: RawUser,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawUser {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawList {
    #[serde(default)]
    items: Vec<RawItem>,
    #[serde(default)]
    total_record_count: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct RawItem {
    id: String,
    name: String,
    #[serde(rename = "Type")]
    kind: String,
    collection_type: Option<String>,
    production_year: Option<i32>,
    run_time_ticks: Option<i64>,
    series_name: Option<String>,
    parent_index_number: Option<u32>,
    index_number: Option<u32>,
    media_sources: Vec<RawSource>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct RawSource {
    id: String,
    media_streams: Vec<RawStream>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct RawStream {
    #[serde(rename = "Type")]
    kind: String,
    index: u32,
    language: Option<String>,
    display_title: Option<String>,
    is_default: bool,
    is_text_subtitle_stream: bool,
}

fn seconds(ticks: Option<i64>) -> Option<f64> {
    ticks.filter(|t| *t > 0).map(|t| t as f64 / 10_000_000.0)
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// "Serie – S01E02 – Titel" for episodes, the name otherwise.
fn title(it: &RawItem) -> String {
    if it.kind != "Episode" {
        return it.name.clone();
    }
    let mut parts = Vec::new();
    if let Some(s) = it.series_name.as_deref().filter(|s| !s.is_empty()) {
        parts.push(s.to_string());
    }
    if let (Some(s), Some(e)) = (it.parent_index_number, it.index_number) {
        parts.push(format!("S{s:02}E{e:02}"));
    }
    parts.push(it.name.clone());
    parts.join(" – ")
}

fn entry(it: &RawItem) -> Option<JfEntry> {
    let kind = match it.kind.as_str() {
        "Movie" => JfKind::Movie,
        "Episode" => JfKind::Episode,
        "Video" | "MusicVideo" => JfKind::Video,
        "Series" => JfKind::Series,
        "Season" => JfKind::Season,
        "CollectionFolder" | "Folder" | "UserView" | "BoxSet" | "Playlist" => JfKind::Folder,
        _ => return None,
    };
    if !valid_id(&it.id) || it.collection_type.as_deref().is_some_and(|c| NO_VIDEO_LIBRARIES.contains(&c)) {
        return None;
    }
    Some(JfEntry {
        id: it.id.to_ascii_lowercase(),
        kind,
        title: title(it),
        year: it.production_year,
        duration: seconds(it.run_time_ticks),
        playable: matches!(kind, JfKind::Movie | JfKind::Episode | JfKind::Video),
    })
}

fn track(s: &RawStream) -> JfTrack {
    JfTrack {
        index: s.index,
        lang: s.language.clone().unwrap_or_default(),
        name: s.display_title.clone().unwrap_or_else(|| format!("Spur {}", s.index)),
        default: s.is_default,
    }
}

pub struct Jellyfin {
    http: reqwest::Client,
    /// A Quick Connect sign-in from the admin page that waits for the user.
    pub pending: std::sync::Mutex<Option<http::PendingQuickConnect>>,
}

impl Jellyfin {
    pub fn new(http: reqwest::Client) -> Jellyfin {
        Jellyfin { http, pending: std::sync::Mutex::new(None) }
    }

    /// Jellyfin wants every client described; `token` is the API key or a user's access token.
    fn described(&self, base: &url::Url, method: reqwest::Method, path_and_query: &str, token: Option<&str>) -> reqwest::RequestBuilder {
        let mut auth = format!(
            "MediaBrowser Client=\"{DEVICE}\", Device=\"{DEVICE}\", DeviceId=\"{DEVICE}\", Version=\"{}\"",
            env!("CARGO_PKG_VERSION")
        );
        if let Some(t) = token {
            auth.push_str(&format!(", Token=\"{t}\""));
        }
        let url = format!("{}{}", base.as_str().trim_end_matches('/'), path_and_query);
        self.http.request(method, url).header("Authorization", auth)
    }

    fn request(&self, c: &JellyfinConn, method: reqwest::Method, path_and_query: &str) -> reqwest::RequestBuilder {
        self.described(&c.url, method, path_and_query, Some(&c.key))
    }

    async fn send(rb: reqwest::RequestBuilder) -> Result<reqwest::Response, JfError> {
        // the error text would contain the address: say only what happened
        let resp = rb.send().await.map_err(|_| JfError::Unreachable)?;
        match resp.status().as_u16() {
            200..=299 => Ok(resp),
            401 | 403 => Err(JfError::Unauthorized),
            404 => Err(JfError::NotFound),
            s => Err(JfError::Status(s)),
        }
    }

    async fn json<T: serde::de::DeserializeOwned>(&self, c: &JellyfinConn, path_and_query: &str) -> Result<T, JfError> {
        let resp = Self::send(self.request(c, reqwest::Method::GET, path_and_query).timeout(JSON_TIMEOUT)).await?;
        resp.json().await.map_err(|_| JfError::Invalid)
    }

    fn items_query(c: &JellyfinConn, params: &[(&str, &str)]) -> String {
        let mut q = url::form_urlencoded::Serializer::new(String::new());
        q.append_pair("userId", &c.user);
        for (k, v) in params {
            q.append_pair(k, v);
        }
        format!("/Items?{}", q.finish())
    }

    pub async fn users(&self, c: &JellyfinConn) -> Result<Vec<JfUser>, JfError> {
        let users: Vec<RawUser> = self.json(c, "/Users").await?;
        Ok(users.into_iter().filter(|u| valid_id(&u.id)).map(|u| JfUser { id: u.id.to_ascii_lowercase(), name: u.name }).collect())
    }

    /// The user's libraries that can hold videos.
    pub async fn views(&self, c: &JellyfinConn) -> Result<Vec<JfEntry>, JfError> {
        let q = url::form_urlencoded::Serializer::new(String::new()).append_pair("userId", &c.user).finish();
        let list: RawList = match self.json(c, &format!("/UserViews?{q}")).await {
            // Jellyfin before 10.9
            Err(JfError::NotFound) => self.json(c, &format!("/Users/{}/Views", urlencode(&c.user))).await?,
            r => r?,
        };
        Ok(list.items.iter().filter_map(entry).collect())
    }

    /// The children of a folder, series or season, or the videos and series matching `query`.
    /// The flag says that there are more than were listed.
    pub async fn browse(&self, c: &JellyfinConn, parent: Option<&str>, query: Option<&str>) -> Result<(Vec<JfEntry>, bool), JfError> {
        let limit = BROWSE_LIMIT.to_string();
        let mut params = vec![
            ("SortBy", "ParentIndexNumber,IndexNumber,SortName"),
            ("Limit", limit.as_str()),
            ("EnableImages", "false"),
            ("EnableUserData", "false"),
        ];
        match (parent, query.map(str::trim).filter(|q| !q.is_empty())) {
            (_, Some(q)) => {
                params.extend([("searchTerm", q), ("Recursive", "true"), ("IncludeItemTypes", "Movie,Series,Episode,Video,MusicVideo")]);
                if let Some(p) = parent {
                    params.push(("ParentId", p));
                }
            }
            (Some(p), None) => params.push(("ParentId", p)),
            (None, None) => return Ok((self.views(c).await?, false)),
        }
        let list: RawList = self.json(c, &Self::items_query(c, &params)).await?;
        let more = list.total_record_count.is_some_and(|n| n > list.items.len());
        Ok((list.items.iter().filter_map(entry).collect(), more))
    }

    pub async fn item(&self, c: &JellyfinConn, item: &str) -> Result<JfItem, JfError> {
        let list: RawList = self.json(c, &Self::items_query(c, &[("Ids", item), ("Fields", "MediaSources")])).await?;
        let it = list.items.into_iter().next().ok_or(JfError::NotFound)?;
        let playable = entry(&it).is_some_and(|e| e.playable);
        let source = it.media_sources.first().ok_or(JfError::NotFound)?;
        if !playable {
            return Err(JfError::NotFound);
        }
        let of = |k: &'static str| source.media_streams.iter().filter(move |s| s.kind == k);
        Ok(JfItem {
            id: it.id.to_ascii_lowercase(),
            title: title(&it),
            duration: seconds(it.run_time_ticks).unwrap_or(0.0),
            media_source: source.id.clone(),
            audio: of("Audio").map(track).collect(),
            subtitles: of("Subtitle").filter(|s| s.is_text_subtitle_stream).map(track).collect(),
        })
    }

    /// A GET passed through as it is (playlists, segments, subtitles, pictures).
    pub async fn raw(&self, c: &JellyfinConn, path_and_query: &str) -> Result<reqwest::Response, JfError> {
        Self::send(self.request(c, reqwest::Method::GET, path_and_query).timeout(RAW_TIMEOUT)).await
    }

    /// Starts a Quick Connect sign-in: the code for the user and the secret for us.
    pub async fn quick_connect_start(&self, base: &url::Url) -> Result<QuickConnect, JfError> {
        let enabled: bool = {
            let r = Self::send(self.described(base, reqwest::Method::GET, "/QuickConnect/Enabled", None).timeout(JSON_TIMEOUT)).await?;
            r.json().await.map_err(|_| JfError::Invalid)?
        };
        if !enabled {
            return Err(JfError::QuickConnectOff);
        }
        let post = Self::send(self.described(base, reqwest::Method::POST, "/QuickConnect/Initiate", None).timeout(JSON_TIMEOUT)).await;
        let resp = match post {
            // Jellyfin before 10.9
            Err(JfError::NotFound | JfError::Status(405)) => {
                Self::send(self.described(base, reqwest::Method::GET, "/QuickConnect/Initiate", None).timeout(JSON_TIMEOUT)).await
            }
            Err(JfError::Unauthorized) => Err(JfError::QuickConnectOff),
            r => r,
        }?;
        let qc: RawQuickConnect = resp.json().await.map_err(|_| JfError::Invalid)?;
        if qc.secret.is_empty() || qc.code.is_empty() {
            return Err(JfError::Invalid);
        }
        Ok(QuickConnect { secret: qc.secret, code: qc.code })
    }

    /// `Some((token, user id, user name))` once the user confirmed the code, `None` while waiting.
    pub async fn quick_connect_finish(&self, base: &url::Url, secret: &str) -> Result<Option<(String, String, String)>, JfError> {
        let q = url::form_urlencoded::Serializer::new(String::new()).append_pair("secret", secret).finish();
        let state: RawQuickConnect = {
            let r = Self::send(self.described(base, reqwest::Method::GET, &format!("/QuickConnect/Connect?{q}"), None).timeout(JSON_TIMEOUT)).await?;
            r.json().await.map_err(|_| JfError::Invalid)?
        };
        if !state.authenticated {
            return Ok(None);
        }
        let body = serde_json::json!({ "Secret": secret });
        let r = Self::send(self.described(base, reqwest::Method::POST, "/Users/AuthenticateWithQuickConnect", None).json(&body).timeout(JSON_TIMEOUT)).await?;
        let auth: RawAuth = r.json().await.map_err(|_| JfError::Invalid)?;
        if auth.access_token.is_empty() || !valid_id(&auth.user.id) {
            return Err(JfError::Invalid);
        }
        Ok(Some((auth.access_token, auth.user.id.to_ascii_lowercase(), auth.user.name)))
    }

    /// Ends Jellyfin's transcoding for one play session.
    pub async fn stop(&self, c: &JellyfinConn, play_session: &str) -> Result<(), JfError> {
        let q = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("deviceId", DEVICE)
            .append_pair("playSessionId", play_session)
            .finish();
        Self::send(self.request(c, reqwest::Method::DELETE, &format!("/Videos/ActiveEncodings?{q}")).timeout(JSON_TIMEOUT)).await.map(|_| ())
    }
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(kind: &str) -> RawItem {
        RawItem { id: "0123456789abcdef0123456789abcdef".into(), name: "Pilot".into(), kind: kind.into(), ..Default::default() }
    }

    #[test]
    fn ticks_become_seconds() {
        assert_eq!(seconds(Some(72_000_000_000)), Some(7200.0));
        assert_eq!(seconds(Some(0)), None);
        assert_eq!(seconds(None), None);
    }

    #[test]
    fn episode_titles() {
        let mut e = raw("Episode");
        assert_eq!(title(&e), "Pilot");
        e.series_name = Some("Serie".into());
        e.parent_index_number = Some(1);
        e.index_number = Some(2);
        assert_eq!(title(&e), "Serie – S01E02 – Pilot");
        assert_eq!(title(&raw("Movie")), "Pilot");
    }

    #[test]
    fn odd_items_are_skipped() {
        assert!(entry(&raw("Audio")).is_none());
        let mut bad = raw("Movie");
        bad.id = "../../System/Info".into();
        assert!(entry(&bad).is_none());
        let mut upper = raw("Movie");
        upper.id = upper.id.to_ascii_uppercase();
        assert_eq!(entry(&upper).unwrap().id, "0123456789abcdef0123456789abcdef");
    }

    #[test]
    fn default_audio_rule() {
        let t = |index, lang: &str, default| JfTrack { index, lang: lang.into(), name: String::new(), default };
        assert_eq!(default_audio(&[t(1, "eng", true), t(2, "deu", false)]), Some(2));
        assert_eq!(default_audio(&[t(1, "eng", false), t(2, "fra", true)]), Some(2));
        assert_eq!(default_audio(&[t(4, "eng", false), t(5, "fra", false)]), Some(4));
        assert_eq!(default_audio(&[]), None);
    }
}
