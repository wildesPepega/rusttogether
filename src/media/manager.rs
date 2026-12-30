use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use bytes::Bytes;
use futures::future::{BoxFuture, FutureExt, Shared};
use futures::{StreamExt, stream};
use tokio::sync::broadcast;

use super::cache::{CHUNK_SIZE, ChunkCache, ChunkKey};
use super::download::{CANCELLED, DownloadEvent, Downloads, LocalVideo};
use super::mpd::{MpdTrack, build_mpd, pick_families};
use super::probe::{IndexInfo, probe_with};
use super::{MediaService, MediaStatus, Resolver, VideoMeta};
use crate::youtube::ytdlp::{PlaylistItem, SearchItem, StreamFormat, TrackKind, VideoInfo, YtdlpError};
use crate::youtube::shorts::ShortsTopic;
use rand::seq::SliceRandom;
use crate::youtube::{VideoId, YtRef};

pub const NOT_STREAMABLE: &str = "Dieses Video kann gerade nicht gestreamt werden.";
const READ_AHEAD: u64 = 2;
/// YouTube normally answers within half a second; a connection that is silent for longer stays silent.
const UPSTREAM_STALL: Duration = Duration::from_millis(2500);
const UPSTREAM_ATTEMPTS: u32 = 3;
const NO_ANSWER: &str = "Upstream antwortet nicht";
const PROBE_PARALLEL: usize = 8;
/// Once every codec has a track that works, the other qualities get this long.
const PROBE_GRACE: Duration = Duration::from_millis(700);
/// Longer than one retry of a stalled request.
const PROBE_MISSING_CODEC: Duration = Duration::from_secs(3);

/// Feed URL, first item, number of items.
type PageKey = (String, usize, usize);

pub struct RangeBody {
    pub start: u64,
    pub end: u64,
    pub total: u64,
    pub content_type: &'static str,
    pub body: Body,
}

#[derive(Debug)]
pub enum RangeError {
    NotFound,
    Unsatisfiable { total: u64 },
    Upstream(String),
}

enum FetchError {
    Expired,
    Stalled,
    Other(String),
}

type SharedInfo = Shared<BoxFuture<'static, Result<Arc<VideoInfo>, YtdlpError>>>;
type SharedStatus = Shared<BoxFuture<'static, MediaStatus>>;

/// About 100 KB each, and a room with Shorts gets a new one every few seconds.
const MAX_INFOS: usize = 300;

/// The oldest ones (they expire first) make room; whoever still needs one resolves it again.
fn remember(infos: &mut HashMap<VideoId, Arc<VideoInfo>>, id: VideoId, info: Arc<VideoInfo>) {
    infos.insert(id, info);
    while infos.len() > MAX_INFOS {
        let Some(oldest) = infos.iter().min_by_key(|(_, i)| i.expires_at).map(|(id, _)| id.clone()) else { return };
        infos.remove(&oldest);
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct MediaManager {
    me: Weak<MediaManager>,
    resolver: Arc<dyn Resolver>,
    http: reqwest::Client,
    cache: Arc<ChunkCache>,
    downloads: Arc<Downloads>,
    infos: Mutex<HashMap<VideoId, Arc<VideoInfo>>>,
    resolving: Mutex<HashMap<VideoId, SharedInfo>>,
    indexes: Mutex<HashMap<(VideoId, String), IndexInfo>>,
    totals: Mutex<HashMap<(VideoId, String), u64>>,
    preparing: Mutex<HashMap<VideoId, SharedStatus>>,
    statuses: Mutex<HashMap<VideoId, MediaStatus>>,
    searches: Mutex<SearchCache>,
    shorts_pages: Mutex<HashMap<PageKey, (std::time::Instant, Vec<PlaylistItem>)>>,
    tx: broadcast::Sender<(VideoId, MediaStatus)>,
}

const SEARCH_CACHE_TTL: Duration = Duration::from_secs(600);
/// These lists hardly change within an hour.
const SHORTS_CACHE_TTL: Duration = Duration::from_secs(3600);

/// Lower-cased query → (when, hits).
type SearchCache = HashMap<String, (std::time::Instant, Arc<Vec<SearchItem>>)>;

impl MediaManager {
    pub fn new(resolver: Arc<dyn Resolver>, http: reqwest::Client, cache: Arc<ChunkCache>, downloads: Arc<Downloads>) -> Arc<Self> {
        let (tx, _) = broadcast::channel(256);
        Arc::new_cyclic(|me| MediaManager {
            me: me.clone(),
            resolver,
            http,
            cache,
            downloads,
            infos: Mutex::new(HashMap::new()),
            resolving: Mutex::new(HashMap::new()),
            indexes: Mutex::new(HashMap::new()),
            totals: Mutex::new(HashMap::new()),
            preparing: Mutex::new(HashMap::new()),
            statuses: Mutex::new(HashMap::new()),
            searches: Mutex::new(HashMap::new()),
            shorts_pages: Mutex::new(HashMap::new()),
            tx,
        })
    }

    /// YouTube search; equal queries (ignoring case) within 10 minutes are answered from memory.
    pub async fn search(&self, query: &str) -> Result<Arc<Vec<SearchItem>>, YtdlpError> {
        let key = query.to_lowercase();
        if let Some((at, hits)) = lock(&self.searches).get(&key)
            && at.elapsed() < SEARCH_CACHE_TTL {
                return Ok(hits.clone());
            }
        let hits = Arc::new(self.resolver.search(query).await?);
        let mut cache = lock(&self.searches);
        cache.retain(|_, (at, _)| at.elapsed() < SEARCH_CACHE_TTL);
        if cache.len() >= 500 {
            cache.clear();
        }
        cache.insert(key, (std::time::Instant::now(), hits.clone()));
        Ok(hits)
    }

    fn me(&self) -> Arc<Self> {
        self.me.upgrade().expect("MediaManager alive")
    }

    fn set_status(&self, id: &VideoId, s: MediaStatus) {
        let changed = lock(&self.statuses).insert(id.clone(), s.clone()).as_ref() != Some(&s);
        if changed {
            let _ = self.tx.send((id.clone(), s));
        }
    }

    /// Cached resolve; one yt-dlp run per video at a time. Entries go stale 30 min before URL expiry.
    pub async fn resolve(&self, id: &VideoId) -> Result<Arc<VideoInfo>, YtdlpError> {
        if let Some(info) = lock(&self.infos).get(id)
            && crate::util::now_unix() + 1800 < info.expires_at {
                return Ok(info.clone());
            }
        let shared = {
            let mut resolving = lock(&self.resolving);
            match resolving.get(id) {
                Some(s) => s.clone(),
                None => {
                    let me = self.me();
                    let vid = id.clone();
                    let handle = tokio::spawn(async move {
                        let res = me.resolver.resolve(&vid).await.map(Arc::new);
                        if let Ok(info) = &res {
                            remember(&mut lock(&me.infos), vid.clone(), info.clone());
                        }
                        lock(&me.resolving).remove(&vid);
                        res
                    });
                    let s: SharedInfo = async move { handle.await.unwrap_or_else(|e| Err(YtdlpError::Failed(e.to_string()))) }
                        .boxed()
                        .shared();
                    resolving.insert(id.clone(), s.clone());
                    s
                }
            }
        };
        shared.await
    }

    /// Re-resolves after an expired URL unless someone already replaced `old`.
    async fn refresh(&self, id: &VideoId, old: &Arc<VideoInfo>) -> Result<Arc<VideoInfo>, YtdlpError> {
        {
            let mut infos = lock(&self.infos);
            if let Some(cur) = infos.get(id) {
                if !Arc::ptr_eq(cur, old) {
                    return Ok(cur.clone());
                }
                infos.remove(id);
            }
        }
        tracing::info!(video = %id, "Stream-URLs abgelaufen, löse neu auf");
        self.resolve(id).await
    }

    async fn fetch_range(&self, f: &StreamFormat, start: u64, end: u64) -> Result<(Bytes, Option<u64>), FetchError> {
        // TV-client URLs are only valid from `available_at` on (YouTube answers 403 before; yt-dlp waits too).
        if let Some(at) = f.available_at {
            let wait = at as f64 + 0.2 - crate::util::now_secs();
            if wait > 0.0 {
                tokio::time::sleep(Duration::from_secs_f64(wait.min(30.0))).await;
            }
        }
        for attempt in 1..UPSTREAM_ATTEMPTS {
            let began = std::time::Instant::now();
            match self.request_range(f, start, end, UPSTREAM_STALL).await {
                Err(FetchError::Stalled) => {
                    tracing::debug!(itag = %f.itag, start, attempt, "YouTube antwortet seit {:.1} s nicht, neuer Versuch", began.elapsed().as_secs_f32());
                }
                r => return r,
            }
        }
        self.request_range(f, start, end, Duration::from_secs(30)).await
    }

    async fn request_range(&self, f: &StreamFormat, start: u64, end: u64, stall: Duration) -> Result<(Bytes, Option<u64>), FetchError> {
        let mut req = self
            .http
            .get(&f.url)
            .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
            .timeout(Duration::from_secs(30));
        for (k, v) in &f.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let other = |e: reqwest::Error| FetchError::Other(e.to_string());
        let mut resp = tokio::time::timeout(stall, req.send()).await.map_err(|_| FetchError::Stalled)?.map_err(other)?;
        let status = resp.status();
        if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::GONE {
            return Err(FetchError::Expired);
        }
        if !status.is_success() {
            return Err(FetchError::Other(format!("Upstream antwortet mit {status}")));
        }
        let total = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit('/').next())
            .and_then(|t| t.parse().ok());
        let full = status == reqwest::StatusCode::OK;
        let mut body = Vec::new();
        while let Some(part) = tokio::time::timeout(stall, resp.chunk()).await.map_err(|_| FetchError::Stalled)?.map_err(other)? {
            body.extend_from_slice(&part);
        }
        let bytes = Bytes::from(body);
        if full {
            // server ignored the range
            let s = (start as usize).min(bytes.len());
            let e = ((end + 1) as usize).min(bytes.len());
            return Ok((bytes.slice(s..e), Some(bytes.len() as u64)));
        }
        Ok((bytes, total))
    }

    fn format(info: &VideoInfo, itag: &str) -> Option<StreamFormat> {
        info.formats.iter().find(|f| f.itag == itag).cloned()
    }

    /// Fetches `start..=end` of a track, re-resolving once if the URL expired.
    async fn fetch_track_range(&self, id: &VideoId, itag: &str, start: u64, end: u64) -> anyhow::Result<(Bytes, Option<u64>)> {
        let info = self.resolve(id).await?;
        let f = Self::format(&info, itag).ok_or_else(|| anyhow::anyhow!("Spur {itag} nicht vorhanden"))?;
        match self.fetch_range(&f, start, end).await {
            Ok(r) => Ok(r),
            Err(FetchError::Other(e)) => anyhow::bail!(e),
            Err(FetchError::Stalled) => anyhow::bail!(NO_ANSWER),
            Err(FetchError::Expired) => {
                let info = self.refresh(id, &info).await?;
                let f = Self::format(&info, itag).ok_or_else(|| anyhow::anyhow!("Spur {itag} nicht mehr vorhanden"))?;
                match self.fetch_range(&f, start, end).await {
                    Ok(r) => Ok(r),
                    Err(FetchError::Expired) => anyhow::bail!("Upstream verweigert den Zugriff (403)"),
                    Err(FetchError::Other(e)) => anyhow::bail!(e),
                    Err(FetchError::Stalled) => anyhow::bail!(NO_ANSWER),
                }
            }
        }
    }

    async fn probe_format(&self, id: &VideoId, f: &StreamFormat) -> anyhow::Result<IndexInfo> {
        let key = (id.clone(), f.itag.clone());
        if let Some(i) = lock(&self.indexes).get(&key) {
            return Ok(*i);
        }
        let webm = f.mime.ends_with("webm");
        let idx = probe_with(webm, |off, len| {
            let me = self.me();
            let id = id.clone();
            let itag = f.itag.clone();
            async move { Ok(me.fetch_track_range(&id, &itag, off, off + len - 1).await?.0) }
        })
        .await?;
        lock(&self.indexes).insert(key, idx);
        Ok(idx)
    }

    async fn do_prepare(&self, id: VideoId) -> MediaStatus {
        self.set_status(&id, MediaStatus::Resolving);
        let info = match self.resolve(&id).await {
            Ok(i) => i,
            Err(e) => {
                let s = MediaStatus::Failed { reason: e.to_string() };
                self.set_status(&id, s.clone());
                return s;
            }
        };
        let (done, mut results) = tokio::sync::mpsc::unbounded_channel();
        let (me, vid, formats) = (self.me(), id.clone(), info.formats.clone());
        // goes on after the video counts as ready: later manifests then have the slow tracks too
        tokio::spawn(async move {
            stream::iter(formats)
                .for_each_concurrent(PROBE_PARALLEL, |f| {
                    let (me, vid, done) = (&me, &vid, &done);
                    async move {
                        match me.probe_format(vid, &f).await {
                            Ok(_) => {
                                let _ = done.send((f.kind, f.family));
                            }
                            Err(e) => tracing::debug!(video = %vid, itag = %f.itag, "Probe fehlgeschlagen: {e:#}"),
                        }
                    }
                })
                .await;
        });
        // browsers differ in the codecs they play, so one track of each has to work
        let mut missing: HashSet<_> = info.formats.iter().map(|f| (f.kind, f.family)).collect();
        let mut ok = HashSet::new();
        let mut deadline = None;
        loop {
            let next = match deadline {
                None => results.recv().await,
                Some(at) => tokio::time::timeout_at(at, results.recv()).await.unwrap_or(None),
            };
            let Some((kind, family)) = next else { break };
            ok.insert(kind);
            let was_missing = missing.remove(&(kind, family));
            let now = tokio::time::Instant::now();
            if missing.is_empty() && was_missing {
                deadline = Some(now + PROBE_GRACE);
            } else if ok.len() == 2 && deadline.is_none() {
                deadline = Some(now + PROBE_MISSING_CODEC);
            }
        }
        let s = if ok.contains(&TrackKind::Video) && ok.contains(&TrackKind::Audio) {
            MediaStatus::Streamable
        } else {
            MediaStatus::NotStreamable { reason: NOT_STREAMABLE.into() }
        };
        self.set_status(&id, s.clone());
        s
    }

    async fn prepare_inner(&self, id: &VideoId) -> MediaStatus {
        if self.downloads.local(id).is_some() {
            self.set_status(id, MediaStatus::Downloaded);
            return MediaStatus::Downloaded;
        }
        if let Some(s @ MediaStatus::Downloading { .. }) = lock(&self.statuses).get(id).cloned() {
            return s;
        }
        let fresh = lock(&self.infos)
            .get(id)
            .is_some_and(|i| crate::util::now_unix() + 1800 < i.expires_at);
        if fresh
            && let Some(s @ MediaStatus::Streamable) = lock(&self.statuses).get(id).cloned() {
                return s;
            }
        let shared = {
            let mut preparing = lock(&self.preparing);
            match preparing.get(id) {
                Some(s) => s.clone(),
                None => {
                    let me = self.me();
                    let vid = id.clone();
                    let handle = tokio::spawn(async move {
                        let s = me.do_prepare(vid.clone()).await;
                        lock(&me.preparing).remove(&vid);
                        s
                    });
                    let s: SharedStatus = async move {
                        handle.await.unwrap_or_else(|e| MediaStatus::Failed { reason: e.to_string() })
                    }
                    .boxed()
                    .shared();
                    preparing.insert(id.clone(), s.clone());
                    s
                }
            }
        };
        shared.await
    }

    fn tracks(&self, info: &VideoInfo, token: &str) -> Vec<MpdTrack> {
        let idx = lock(&self.indexes);
        info.formats
            .iter()
            .filter_map(|f| {
                idx.get(&(info.id.clone(), f.itag.clone())).map(|i| MpdTrack {
                    fmt: f.clone(),
                    index: *i,
                    url: format!("{}?t={token}", f.itag),
                })
            })
            .collect()
    }

    /// DASH manifest with one video and one audio family chosen from the client's preferences.
    pub async fn manifest(&self, id: &VideoId, video_pref: &[&str], audio_pref: &[&str], token: &str) -> anyhow::Result<String> {
        if let Some(local) = self.downloads.local(id) {
            let tracks: Vec<MpdTrack> = local
                .tracks
                .iter()
                .map(|t| MpdTrack { fmt: t.fmt.clone(), index: t.index, url: format!("{}?t={token}", t.fmt.itag) })
                .collect();
            let (v, a) = pick_families(&tracks, video_pref, audio_pref);
            return Ok(build_mpd(local.duration, &tracks, v, a));
        }
        let status = self.prepare_inner(id).await;
        anyhow::ensure!(status == MediaStatus::Streamable, "Video nicht abspielbar: {status:?}");
        let info = self.resolve(id).await?;
        let tracks = self.tracks(&info, token);
        let (v, a) = pick_families(&tracks, video_pref, audio_pref);
        Ok(build_mpd(info.duration, &tracks, v, a))
    }

    async fn total(&self, id: &VideoId, itag: &str, f: &StreamFormat) -> anyhow::Result<u64> {
        if let Some(s) = f.filesize {
            return Ok(s);
        }
        let key = (id.clone(), itag.to_string());
        if let Some(t) = lock(&self.totals).get(&key) {
            return Ok(*t);
        }
        let (_, total) = self.fetch_track_range(id, itag, 0, 0).await?;
        let t = total.ok_or_else(|| anyhow::anyhow!("Dateigröße unbekannt"))?;
        lock(&self.totals).insert(key, t);
        Ok(t)
    }

    async fn chunk(&self, id: &VideoId, itag: &str, index: u64, total: u64) -> anyhow::Result<Bytes> {
        let key = ChunkKey { video: id.clone(), itag: itag.to_string(), index };
        let me = self.me();
        let (vid, it) = (id.clone(), itag.to_string());
        let start = index * CHUNK_SIZE;
        let end = (start + CHUNK_SIZE).min(total) - 1;
        self.cache
            .get_or_fetch(key, move || async move {
                let (bytes, _) = me.fetch_track_range(&vid, &it, start, end).await?;
                anyhow::ensure!(bytes.len() as u64 == end - start + 1, "unvollständiger Chunk vom Upstream");
                Ok(bytes)
            })
            .await
    }

    fn prefetch(&self, id: &VideoId, itag: &str, after: u64, total: u64) {
        let last = (total - 1) / CHUNK_SIZE;
        for i in (after + 1)..=(after + READ_AHEAD).min(last) {
            let key = ChunkKey { video: id.clone(), itag: itag.to_string(), index: i };
            if self.cache.contains(&key) {
                continue;
            }
            let me = self.me();
            let (vid, it) = (id.clone(), itag.to_string());
            tokio::spawn(async move {
                if let Err(e) = me.chunk(&vid, &it, i, total).await {
                    tracing::debug!(video = %vid, itag = %it, chunk = i, "Vorladen fehlgeschlagen: {e:#}");
                }
            });
        }
    }

    /// Deletes cached chunks and downloads unused for `max_age` seconds (videos playing in an active
    /// room are pinned). A deleted download turns back into "Herunterladen".
    pub fn sweep(&self, max_age: u64) {
        self.sweep_at(max_age, crate::util::now_unix());
    }

    pub fn sweep_at(&self, max_age: u64, now: u64) {
        let gone = self.cache.sweep_expired(max_age, now);
        if !gone.is_empty() {
            tracing::info!("{} Video(s) aus dem Cache gelöscht (länger als {} min ungenutzt)", gone.len(), max_age / 60);
        }
        for id in gone {
            let was_downloaded = lock(&self.statuses).get(&id) == Some(&MediaStatus::Downloaded);
            if was_downloaded && self.downloads.local(&id).is_none() {
                self.set_status(&id, MediaStatus::NotStreamable { reason: NOT_STREAMABLE.into() });
            }
        }
    }

    /// Streams `start..=end` (end defaults to the last byte) of a track through the chunk cache.
    pub async fn range(&self, id: &VideoId, itag: &str, start: u64, end: Option<u64>) -> Result<RangeBody, RangeError> {
        if let Some(local) = self.downloads.local(id) {
            self.cache.touch_video(id, crate::util::now_unix());
            return local_range(&local, itag, start, end).await;
        }
        let info = self.resolve(id).await.map_err(|e| RangeError::Upstream(e.to_string()))?;
        let f = Self::format(&info, itag).ok_or(RangeError::NotFound)?;
        let total = self.total(id, itag, &f).await.map_err(|e| RangeError::Upstream(format!("{e:#}")))?;
        if total == 0 || start >= total {
            return Err(RangeError::Unsatisfiable { total });
        }
        let end = end.unwrap_or(total - 1).min(total - 1);
        if end < start {
            return Err(RangeError::Unsatisfiable { total });
        }
        let first = start / CHUNK_SIZE;
        let last = end / CHUNK_SIZE;
        // fetch the first chunk before answering so upstream errors become a proper status code
        let first_bytes = self.chunk(id, itag, first, total).await.map_err(|e| RangeError::Upstream(format!("{e:#}")))?;
        self.prefetch(id, itag, first, total);
        let me = self.me();
        let (vid, it) = (id.clone(), itag.to_string());
        let slice = move |i: u64, b: Bytes| -> Bytes {
            let base = i * CHUNK_SIZE;
            let s = (start.max(base) - base) as usize;
            let e = ((end.min(base + CHUNK_SIZE - 1) - base) as usize + 1).min(b.len());
            b.slice(s.min(e)..e)
        };
        let head = stream::once(futures::future::ready(Ok::<Bytes, std::io::Error>(slice(first, first_bytes))));
        let rest = stream::iter((first + 1)..=last).then(move |i| {
            let me = me.clone();
            let vid = vid.clone();
            let it = it.clone();
            async move {
                let b = me.chunk(&vid, &it, i, total).await.map_err(|e| std::io::Error::other(format!("{e:#}")))?;
                me.prefetch(&vid, &it, i, total);
                Ok(slice(i, b))
            }
        });
        Ok(RangeBody { start, end, total, content_type: f.mime, body: Body::from_stream(head.chain(rest)) })
    }
}

/// Serves `start..=end` of a downloaded track straight from disk.
async fn local_range(local: &LocalVideo, itag: &str, start: u64, end: Option<u64>) -> Result<RangeBody, RangeError> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let t = local.tracks.iter().find(|t| t.fmt.itag == itag).ok_or(RangeError::NotFound)?;
    let total = tokio::fs::metadata(&t.path).await.map_err(|_| RangeError::NotFound)?.len();
    if total == 0 || start >= total {
        return Err(RangeError::Unsatisfiable { total });
    }
    let end = end.unwrap_or(total - 1).min(total - 1);
    let mut file = tokio::fs::File::open(&t.path).await.map_err(|e| RangeError::Upstream(e.to_string()))?;
    file.seek(std::io::SeekFrom::Start(start)).await.map_err(|e| RangeError::Upstream(e.to_string()))?;
    let reader = file.take(end - start + 1);
    let body = stream::unfold(reader, |mut r| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match r.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), r))
            }
            Err(e) => Some((Err(e), r)),
        }
    });
    Ok(RangeBody { start, end, total, content_type: t.fmt.mime, body: Body::from_stream(body) })
}

#[async_trait]
impl MediaService for MediaManager {
    async fn lookup(&self, r: &YtRef) -> Result<Vec<VideoMeta>, String> {
        match r {
            YtRef::Video(id) => {
                let info = self.resolve(id).await.map_err(|e| e.to_string())?;
                Ok(vec![VideoMeta { id: id.clone(), title: info.title.clone(), duration: info.duration }])
            }
            YtRef::Playlist(p) => {
                let items = self.resolver.playlist(p).await.map_err(|e| e.to_string())?;
                Ok(items
                    .into_iter()
                    .map(|i| VideoMeta { id: i.id, title: i.title, duration: i.duration.unwrap_or(0.0) })
                    .collect())
            }
        }
    }

    async fn shorts(&self, topic: &ShortsTopic, start: usize, count: usize) -> Result<Vec<VideoMeta>, String> {
        let key = (topic.url(), start, count);
        let known = lock(&self.shorts_pages).get(&key).filter(|(at, _)| at.elapsed() < SHORTS_CACHE_TTL).map(|(_, items)| items.clone());
        let mut items = match known {
            Some(items) => items,
            None => {
                let items = self.resolver.shorts(topic, start, count).await.map_err(|e| e.to_string())?;
                let mut pages = lock(&self.shorts_pages);
                pages.retain(|_, (at, _)| at.elapsed() < SHORTS_CACHE_TTL);
                if pages.len() < 200 && !items.is_empty() {
                    pages.insert(key, (std::time::Instant::now(), items.clone()));
                }
                items
            }
        };
        // YouTube lists a hashtag in the same order every time; a channel starts with its newest
        if matches!(topic, ShortsTopic::Hashtag(_)) {
            items.shuffle(&mut rand::rng());
            items.sort_by_key(|i| self.status(&i.id) != MediaStatus::Streamable);
        }
        Ok(items.into_iter().map(|i| VideoMeta { id: i.id, title: i.title, duration: i.duration.unwrap_or(0.0) }).collect())
    }

    async fn prepare(&self, id: &VideoId) -> MediaStatus {
        self.prepare_inner(id).await
    }

    fn status(&self, id: &VideoId) -> MediaStatus {
        lock(&self.statuses).get(id).cloned().unwrap_or(MediaStatus::Unknown)
    }

    fn subscribe(&self) -> broadcast::Receiver<(VideoId, MediaStatus)> {
        self.tx.subscribe()
    }

    async fn start_download(&self, id: &VideoId) -> Result<(), String> {
        if self.downloads.local(id).is_some() {
            self.set_status(id, MediaStatus::Downloaded);
            return Ok(());
        }
        if self.downloads.is_running(id) {
            // says so when the running one is being cancelled
            return self.downloads.start(id, tokio::sync::mpsc::unbounded_channel().0);
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        self.downloads.start(id, tx)?;
        self.set_status(id, MediaStatus::Downloading { percent: 0.0, speed: None, eta: None });
        let me = self.me();
        let vid = id.clone();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    DownloadEvent::Progress { percent, speed, eta } => {
                        me.set_status(&vid, MediaStatus::Downloading { percent, speed, eta })
                    }
                    DownloadEvent::Done(_) => {
                        me.set_status(&vid, MediaStatus::Downloaded);
                        break;
                    }
                    DownloadEvent::Failed(r) if r == CANCELLED => {
                        me.set_status(&vid, MediaStatus::NotStreamable { reason: NOT_STREAMABLE.into() });
                        break;
                    }
                    DownloadEvent::Failed(r) => {
                        me.set_status(&vid, MediaStatus::Failed { reason: format!("Download fehlgeschlagen: {r}") });
                        break;
                    }
                }
            }
        });
        Ok(())
    }

    fn cancel_download(&self, id: &VideoId) {
        self.downloads.cancel(id);
    }
}
