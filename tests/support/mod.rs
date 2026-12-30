#![allow(dead_code)]
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use async_trait::async_trait;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use rusttogether::config::Config;
use rusttogether::media::Resolver;
use rusttogether::youtube::ytdlp::{Chapter, PlaylistItem, SearchItem, Storyboard, Subtitle, VideoInfo, YtdlpError, parse_info_json};
use rusttogether::youtube::shorts::ShortsTopic;
use rusttogether::youtube::{PlaylistId, VideoId};

pub mod jellyfin;

pub const FIXTURE_ID: &str = "jNQXAC9IVRw";

pub fn fixture_path(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

pub fn fixture_info_json() -> String {
    std::fs::read_to_string(fixture_path("ytdlp_info.json")).unwrap()
}

fn head_for(itag: &str) -> &'static str {
    match itag {
        "395" | "133" | "134" | "160" => "mp4_av1_395_head.bin",
        "140" | "139" => "m4a_aac_140_head.bin",
        "278" | "242" => "webm_vp9_278_head.bin",
        _ => "webm_opus_251_head.bin",
    }
}

/// Fixture head padded with deterministic bytes to `len`.
pub fn fake_file(itag: &str, len: usize) -> Vec<u8> {
    let mut b = std::fs::read(fixture_path(head_for(itag))).unwrap();
    b.truncate(len);
    let start = b.len();
    b.extend((start..len).map(|i| (i % 251) as u8));
    b
}

/// Files for every itag of the fixture, sized like the fixture's `filesize`.
pub fn fixture_files() -> HashMap<String, Vec<u8>> {
    let info = parse_info_json(&fixture_info_json(), 1080).unwrap();
    info.formats
        .iter()
        .map(|f| (f.itag.clone(), fake_file(&f.itag, f.filesize.unwrap() as usize)))
        .collect()
}

#[derive(Default)]
pub struct FakeStats {
    pub hits: Mutex<HashMap<String, usize>>,
    fail_next: AtomicUsize,
    /// Like YouTube's TV client URLs: 403 before this unix time.
    pub not_before: std::sync::atomic::AtomicU64,
    stall_next: AtomicUsize,
    stall_itag: Mutex<Option<String>>,
}

impl FakeStats {
    pub fn hits(&self, itag: &str) -> usize {
        *self.hits.lock().unwrap().get(itag).unwrap_or(&0)
    }
    pub fn total(&self) -> usize {
        self.hits.lock().unwrap().values().sum()
    }
    pub fn fail_next(&self, n: usize) {
        self.fail_next.store(n, Ordering::SeqCst);
    }
    pub fn stall_itag(&self, itag: &str) {
        *self.stall_itag.lock().unwrap() = Some(itag.into());
    }
    pub fn stall_next(&self, n: usize) {
        self.stall_next.store(n, Ordering::SeqCst);
    }
}

struct Upstream {
    files: HashMap<String, Vec<u8>>,
    stats: Arc<FakeStats>,
}

async fn videoplayback(State(u): State<Arc<Upstream>>, Query(q): Query<HashMap<String, String>>, headers: HeaderMap) -> Response {
    let itag = q.get("itag").cloned().unwrap_or_default();
    *u.stats.hits.lock().unwrap().entry(itag.clone()).or_default() += 1;
    if rusttogether::util::now_unix() < u.stats.not_before.load(Ordering::SeqCst) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if u.stats.fail_next.load(Ordering::SeqCst) > 0 {
        u.stats.fail_next.fetch_sub(1, Ordering::SeqCst);
        return StatusCode::FORBIDDEN.into_response();
    }
    if u.stats.stall_itag.lock().unwrap().as_ref() == Some(&itag) {
        std::future::pending::<()>().await;
    }
    if u.stats.stall_next.load(Ordering::SeqCst) > 0 {
        u.stats.stall_next.fetch_sub(1, Ordering::SeqCst);
        std::future::pending::<()>().await;
    }
    let Some(file) = u.files.get(&itag) else { return StatusCode::NOT_FOUND.into_response() };
    let total = file.len();
    let range = headers.get("range").and_then(|v| v.to_str().ok()).and_then(|r| r.strip_prefix("bytes="));
    let (a, b) = match range.and_then(|r| r.split_once('-')) {
        Some((a, b)) => {
            let a: usize = a.parse().unwrap();
            let b: usize = if b.is_empty() { total - 1 } else { b.parse::<usize>().unwrap().min(total - 1) };
            (a, b)
        }
        None => return (StatusCode::OK, file.clone()).into_response(),
    };
    if a >= total {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    (
        StatusCode::PARTIAL_CONTENT,
        [("content-range", format!("bytes {a}-{b}/{total}"))],
        file[a..=b].to_vec(),
    )
        .into_response()
}

/// Storyboard sheets: `sheet-<name>` as the image bytes, counted as hits on "sb".
async fn storyboard_sheet(State(u): State<Arc<Upstream>>, axum::extract::Path(name): axum::extract::Path<String>) -> Response {
    *u.stats.hits.lock().unwrap().entry("sb".into()).or_default() += 1;
    ([("content-type", "image/jpeg")], format!("sheet-{name}")).into_response()
}

/// Subtitles: `de.vtt` is WebVTT, everything else an HTML error page; counted as hits on "subs".
async fn subtitle(State(u): State<Arc<Upstream>>, axum::extract::Path(name): axum::extract::Path<String>) -> Response {
    *u.stats.hits.lock().unwrap().entry("subs".into()).or_default() += 1;
    match name.as_str() {
        "de.vtt" => ([("content-type", "text/vtt")], "WEBVTT\n\n00:00.000 --> 00:01.000\nHallo").into_response(),
        _ => ([("content-type", "text/html")], "<html>Sorry</html>").into_response(),
    }
}

pub async fn fake_upstream(files: HashMap<String, Vec<u8>>) -> (SocketAddr, Arc<FakeStats>) {
    let stats = Arc::new(FakeStats::default());
    let app = axum::Router::new()
        .route("/videoplayback", get(videoplayback))
        .route("/sb/{name}", get(storyboard_sheet))
        .route("/subs/{name}", get(subtitle))
        .with_state(Arc::new(Upstream { files, stats: stats.clone() }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (addr, stats)
}

/// Resolver returning the fixture info for any id, URLs pointing at the fake upstream.
pub struct FakeResolver {
    pub upstream: SocketAddr,
    pub sizes: HashMap<String, u64>,
    pub calls: AtomicUsize,
    pub hls_only: bool,
    pub duration: Option<f64>,
    pub available_at: Option<u64>,
    pub search_calls: AtomicUsize,
    /// Give every video two chapters and a two-sheet storyboard served by the fake upstream.
    pub storyboard: bool,
}

impl FakeResolver {
    pub fn new(upstream: SocketAddr, files: &HashMap<String, Vec<u8>>) -> Self {
        FakeResolver {
            upstream,
            sizes: files.iter().map(|(k, v)| (k.clone(), v.len() as u64)).collect(),
            calls: AtomicUsize::new(0),
            hls_only: false,
            duration: None,
            available_at: None,
            search_calls: AtomicUsize::new(0),
            storyboard: false,
        }
    }
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl Resolver for FakeResolver {
    async fn resolve(&self, id: &VideoId) -> Result<VideoInfo, YtdlpError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut info = parse_info_json(&fixture_info_json(), 1080).unwrap();
        if id.as_str() != FIXTURE_ID {
            info.title = format!("Video {id}");
        }
        info.id = id.clone();
        if let Some(d) = self.duration {
            info.duration = d;
        }
        if self.hls_only {
            info.formats.clear();
        }
        for f in &mut info.formats {
            f.url = format!("http://{}/videoplayback?itag={}&expire=1797743330", self.upstream, f.itag);
            if let Some(s) = self.sizes.get(&f.itag) {
                f.filesize = Some(*s);
            }
            f.available_at = self.available_at;
        }
        info.expires_at = rusttogether::util::now_unix() + 6 * 3600;
        if self.storyboard {
            info.chapters = vec![
                Chapter { start: 0.0, end: 8.0, title: "Elefanten".into() },
                Chapter { start: 8.0, end: 19.0, title: "Rüssel".into() },
            ];
            info.storyboard = Some(Storyboard {
                width: 160,
                height: 90,
                rows: 5,
                columns: 5,
                interval: 5.0,
                sheets: (0..2).map(|n| format!("http://{}/sb/{n}.jpg", self.upstream)).collect(),
            });
            info.subtitles = ["de", "en"]
                .iter()
                .map(|l| Subtitle {
                    lang: l.to_string(),
                    name: if *l == "de" { "Deutsch".into() } else { "English (Original)".into() },
                    auto: *l == "en",
                    url: format!("http://{}/subs/{l}.vtt", self.upstream),
                })
                .collect();
        }
        Ok(info)
    }

    async fn search(&self, query: &str) -> Result<Vec<SearchItem>, YtdlpError> {
        self.search_calls.fetch_add(1, Ordering::SeqCst);
        if query == "kaputt" {
            return Err(YtdlpError::Failed("Suche kaputt".into()));
        }
        Ok(vec![
            SearchItem { id: VideoId::parse(FIXTURE_ID).unwrap(), title: format!("Treffer für {query}"), duration: Some(19.0), channel: Some("jawed".into()), views: Some(1) },
            SearchItem { id: VideoId::parse("ccccccccccc").unwrap(), title: "Zweiter".into(), duration: None, channel: None, views: None },
        ])
    }

    async fn shorts(&self, topic: &ShortsTopic, start: usize, count: usize) -> Result<Vec<PlaylistItem>, YtdlpError> {
        let _ = topic;
        Ok((start..start + count).map(|i| PlaylistItem { id: VideoId::parse(&format!("short{i:06}")).unwrap(), title: format!("Short {i}"), duration: None }).collect())
    }

    async fn playlist(&self, _id: &PlaylistId) -> Result<Vec<PlaylistItem>, YtdlpError> {
        Ok(vec![
            PlaylistItem { id: VideoId::parse("aaaaaaaaaaa").unwrap(), title: "A".into(), duration: Some(100.0) },
            PlaylistItem { id: VideoId::parse("bbbbbbbbbbb").unwrap(), title: "B".into(), duration: None },
        ])
    }
}

pub fn test_config(dir: &std::path::Path, extra: &[(&str, &str)]) -> Config {
    let mut vars: HashMap<String, String> = [
        ("RT_PUBLIC_URL", "http://localhost:8080"),
        ("RT_DATA_DIR", dir.join("data").to_str().unwrap()),
        ("RT_CACHE_DIR", dir.join("cache").to_str().unwrap()),
        ("RT_SPONSORBLOCK_API", "http://127.0.0.1:9"),
        ("RT_DISCORD_CLIENT_ID", "cid"),
        ("RT_DISCORD_CLIENT_SECRET", "secret"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    for (k, v) in extra {
        vars.insert(k.to_string(), v.to_string());
    }
    Config::from_vars(&vars, None).unwrap()
}

/// The Discord id the tests use as admin.
pub const TEST_ADMIN: u64 = 479277901171392532;

/// An in-memory database of a server that went through the first-start setup.
#[allow(dead_code)]
pub fn ready_db() -> rusttogether::db::Db {
    let db = rusttogether::db::Db::open_memory().unwrap();
    db.call_blocking(|c| {
        rusttogether::db::q::set_setting(c, rusttogether::settings::KEY_ADMINS, &TEST_ADMIN.to_string())?;
        rusttogether::db::q::set_setting(c, rusttogether::settings::KEY_SETUP_DONE, "1")
    })
    .unwrap();
    db
}

pub async fn spawn_app(state: rusttogether::app::AppState) -> SocketAddr {
    let app = rusttogether::app::build_router(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(l, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap()
    });
    addr
}
