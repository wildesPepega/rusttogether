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
/// A search lists at most this many series, movies and videos, and as many episodes.
const SEARCH_LIMIT: usize = 100;
/// A link to a series or collection adds at most this many videos.
pub const LINK_LIMIT: usize = 300;
const VIDEO_TYPES: &str = "Movie,Episode,Video,MusicVideo";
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

/// A movie, episode or video with what playing it needs.
fn video(it: &RawItem) -> Option<JfItem> {
    if !entry(it).is_some_and(|e| e.playable) {
        return None;
    }
    let source = it.media_sources.first()?;
    let of = |k: &'static str| source.media_streams.iter().filter(move |s| s.kind == k);
    Some(JfItem {
        id: it.id.to_ascii_lowercase(),
        title: title(it),
        duration: seconds(it.run_time_ticks).unwrap_or(0.0),
        media_source: source.id.clone(),
        audio: of("Audio").map(track).collect(),
        subtitles: of("Subtitle").filter(|s| s.is_text_subtitle_stream).map(track).collect(),
    })
}

/// Search order: series, then movies, then other videos, then episodes.
fn search_rank(k: JfKind) -> u8 {
    match k {
        JfKind::Series => 0,
        JfKind::Movie => 1,
        JfKind::Video => 2,
        JfKind::Episode => 4,
        _ => 3,
    }
}

/// "Serie S01E02", "Serie s1 e2", "Serie 1x02" or "Serie S01": the series name, the season, maybe the episode.
fn episode_query(q: &str) -> Option<(String, u32, Option<u32>)> {
    let words: Vec<&str> = q.split_whitespace().collect();
    for take in [1, 2] {
        if words.len() <= take {
            continue;
        }
        let tail = words[words.len() - take..].concat().to_ascii_lowercase();
        if let Some((season, episode)) = season_episode(&tail) {
            return Some((words[..words.len() - take].join(" "), season, episode));
        }
    }
    None
}

fn season_episode(t: &str) -> Option<(u32, Option<u32>)> {
    let num = |s: &str| -> Option<u32> { (!s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten() };
    if let Some(rest) = t.strip_prefix('s') {
        return match rest.split_once('e') {
            Some((s, e)) => Some((num(s)?, Some(num(e)?))),
            None => Some((num(rest)?, None)),
        };
    }
    let (s, e) = t.split_once('x')?;
    Some((num(s)?, Some(num(e)?)))
}

/// The item a link from Jellyfin's web app points at (`…/web/#/details?id=…`), whatever the host.
pub fn link_item(link: &str) -> Option<String> {
    let u = url::Url::parse(link.trim()).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let route = u.fragment()?.trim_start_matches(['!', '/']);
    let (_, query) = route.split_once('?')?;
    let id = url::form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == "id")?.1.replace('-', "");
    valid_id(&id).then(|| id.to_ascii_lowercase())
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
            (_, Some(q)) => return self.search(c, parent, q).await,
            (Some(p), None) => params.push(("ParentId", p)),
            (None, None) => return Ok((self.views(c).await?, false)),
        }
        let list: RawList = self.json(c, &Self::items_query(c, &params)).await?;
        let more = list.total_record_count.is_some_and(|n| n > list.items.len());
        Ok((list.items.iter().filter_map(entry).collect(), more))
    }

    /// Names only, like Jellyfin searches: series, movies and videos first, then episodes.
    /// "Serie S01E02" finds that episode of every series with that name.
    async fn search(&self, c: &JellyfinConn, parent: Option<&str>, q: &str) -> Result<(Vec<JfEntry>, bool), JfError> {
        if let Some((name, season, episode)) = episode_query(q)
            && let Some(found) = self.episodes_by_number(c, parent, &name, season, episode).await?
        {
            return Ok((found, false));
        }
        let limit = SEARCH_LIMIT.to_string();
        let query = |types: &'static str| {
            let mut params = vec![("searchTerm", q), ("Recursive", "true"), ("IncludeItemTypes", types), ("Limit", limit.as_str()), ("SortBy", "SortName"), ("EnableImages", "false"), ("EnableUserData", "false")];
            if let Some(p) = parent {
                params.push(("ParentId", p));
            }
            Self::items_query(c, &params)
        };
        let (q_titles, q_episodes) = (query("Series,Movie,Video,MusicVideo"), query("Episode"));
        let (titles, episodes) = tokio::join!(self.json::<RawList>(c, &q_titles), self.json::<RawList>(c, &q_episodes));
        let (titles, episodes) = (titles?, episodes?);
        let more = [&titles, &episodes].iter().any(|l| l.total_record_count.is_some_and(|n| n > l.items.len()));
        let mut seen = std::collections::HashSet::new();
        let mut found: Vec<JfEntry> = titles.items.iter().chain(&episodes.items).filter_map(entry).filter(|e| seen.insert(e.id.clone())).collect();
        found.sort_by_key(|e| search_rank(e.kind));
        Ok((found, more))
    }

    /// `None` when no series has that name.
    async fn episodes_by_number(&self, c: &JellyfinConn, parent: Option<&str>, name: &str, season: u32, episode: Option<u32>) -> Result<Option<Vec<JfEntry>>, JfError> {
        let mut params = vec![("searchTerm", name), ("Recursive", "true"), ("IncludeItemTypes", "Series"), ("Limit", "5")];
        if let Some(p) = parent {
            params.push(("ParentId", p));
        }
        let series: RawList = self.json(c, &Self::items_query(c, &params)).await?;
        if series.items.is_empty() {
            return Ok(None);
        }
        let season_s = season.to_string();
        let limit = BROWSE_LIMIT.to_string();
        let mut found = Vec::new();
        for s in series.items.iter().filter(|s| valid_id(&s.id)) {
            let params = [
                ("ParentId", s.id.as_str()),
                ("Recursive", "true"),
                ("IncludeItemTypes", "Episode"),
                ("ParentIndexNumber", season_s.as_str()),
                ("SortBy", "ParentIndexNumber,IndexNumber"),
                ("Limit", limit.as_str()),
                ("EnableImages", "false"),
                ("EnableUserData", "false"),
            ];
            let eps: RawList = self.json(c, &Self::items_query(c, &params)).await?;
            found.extend(
                eps.items
                    .iter()
                    .filter(|e| e.parent_index_number == Some(season) && episode.is_none_or(|n| e.index_number == Some(n)))
                    .filter_map(entry),
            );
        }
        Ok(Some(found))
    }

    pub async fn item(&self, c: &JellyfinConn, item: &str) -> Result<JfItem, JfError> {
        let list: RawList = self.json(c, &Self::items_query(c, &[("Ids", item), ("Fields", "MediaSources")])).await?;
        list.items.first().and_then(video).ok_or(JfError::NotFound)
    }

    /// The videos an item stands for: itself, or the episodes of a series or season, or what a
    /// collection or playlist holds (at most [`LINK_LIMIT`]).
    pub async fn videos(&self, c: &JellyfinConn, item: &str) -> Result<Vec<JfItem>, JfError> {
        let list: RawList = self.json(c, &Self::items_query(c, &[("Ids", item), ("Fields", "MediaSources")])).await?;
        let it = list.items.first().ok_or(JfError::NotFound)?;
        if let Some(v) = video(it) {
            return Ok(vec![v]);
        }
        let limit = LINK_LIMIT.to_string();
        let mut params = vec![("ParentId", item), ("Recursive", "true"), ("IncludeItemTypes", VIDEO_TYPES), ("Fields", "MediaSources"), ("Limit", limit.as_str())];
        match it.kind.as_str() {
            "Series" | "Season" => params.push(("SortBy", "ParentIndexNumber,IndexNumber,SortName")),
            "BoxSet" | "Folder" | "CollectionFolder" => params.push(("SortBy", "ProductionYear,SortName")),
            // a playlist keeps its own order
            "Playlist" => {}
            _ => return Err(JfError::NotFound),
        }
        let children: RawList = self.json(c, &Self::items_query(c, &params)).await?;
        Ok(children.items.iter().filter_map(video).collect())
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
