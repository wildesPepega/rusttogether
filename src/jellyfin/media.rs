//! Jellyfin videos in rooms: lookup and readiness, next to YouTube's `MediaService`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::sync::broadcast;

use super::{JfError, JfItem, Jellyfin, default_audio};
use crate::media::{MediaService, MediaStatus, VideoMeta};
use crate::settings::{JellyfinConn, LiveSettings};
use crate::youtube::shorts::ShortsTopic;
use crate::youtube::{VideoId, YtRef};

/// How long item details (media source, tracks) are reused for playlists.
const ITEM_TTL: Duration = Duration::from_secs(600);

pub struct JellyfinMedia {
    pub jf: Arc<Jellyfin>,
    pub live: Arc<LiveSettings>,
    items: Mutex<HashMap<String, (Instant, JfItem)>>,
    status: Mutex<HashMap<VideoId, MediaStatus>>,
    /// Jellyfin play sessions started per room and video (stopped when the video is done).
    sessions: Mutex<HashMap<(i64, VideoId), HashSet<String>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl JellyfinMedia {
    pub fn new(jf: Arc<Jellyfin>, live: Arc<LiveSettings>) -> JellyfinMedia {
        JellyfinMedia { jf, live, items: Mutex::default(), status: Mutex::default(), sessions: Mutex::default() }
    }

    pub fn conn(&self) -> Result<JellyfinConn, JfError> {
        self.live.jellyfin().ok_or(JfError::NotConfigured)
    }

    /// Item details, from a short-lived cache.
    pub async fn item(&self, c: &JellyfinConn, item: &str) -> Result<JfItem, JfError> {
        if let Some((at, it)) = lock(&self.items).get(item)
            && at.elapsed() < ITEM_TTL
        {
            return Ok(it.clone());
        }
        let it = self.jf.item(c, item).await?;
        let mut items = lock(&self.items);
        items.retain(|_, (at, _)| at.elapsed() < ITEM_TTL);
        items.insert(item.to_string(), (Instant::now(), it.clone()));
        Ok(it)
    }

    /// Queue entries for everything behind a Jellyfin item (see [`Jellyfin::videos`]).
    pub async fn videos(&self, item: &str) -> Result<Vec<VideoMeta>, JfError> {
        let c = self.conn()?;
        let found = self.jf.videos(&c, item).await?;
        let mut items = lock(&self.items);
        let metas = found
            .into_iter()
            .filter_map(|it| {
                let audio = if c.audio_per_viewer { None } else { default_audio(&it.audio) };
                let meta = VideoMeta { id: VideoId::jellyfin_id(&it.id, audio)?, title: it.title.clone(), duration: it.duration };
                items.insert(it.id.clone(), (Instant::now(), it));
                Some(meta)
            })
            .collect::<Vec<_>>();
        if metas.is_empty() {
            return Err(JfError::NotFound);
        }
        Ok(metas)
    }

    /// The entry for a Jellyfin id. In room mode the id carries the audio track (the asked one if
    /// the video has it, else the default); in viewer mode it carries none.
    pub async fn lookup(&self, id: &VideoId) -> Result<VideoMeta, JfError> {
        let r = id.jellyfin().ok_or(JfError::NotFound)?;
        let c = self.conn()?;
        let it = self.item(&c, r.item).await?;
        let audio = if c.audio_per_viewer {
            None
        } else {
            r.audio.filter(|a| it.audio.iter().any(|t| t.index == *a)).or_else(|| default_audio(&it.audio))
        };
        let id = VideoId::jellyfin_id(&it.id, audio).ok_or(JfError::Invalid)?;
        Ok(VideoMeta { id, title: it.title, duration: it.duration })
    }

    pub async fn prepare(&self, id: &VideoId) -> MediaStatus {
        let res = match (id.jellyfin(), self.conn()) {
            (None, _) => Err(JfError::NotFound),
            (_, Err(e)) => Err(e),
            (Some(r), Ok(c)) => self.item(&c, r.item).await.map(|_| ()),
        };
        let status = match res {
            Ok(()) => MediaStatus::Streamable,
            Err(e) => MediaStatus::Failed { reason: e.to_string() },
        };
        lock(&self.status).insert(id.clone(), status.clone());
        status
    }

    pub fn add_session(&self, room: i64, id: &VideoId, session: &str) {
        lock(&self.sessions).entry((room, id.clone())).or_default().insert(session.to_string());
    }

    /// The play sessions of a video in a room, forgotten.
    pub fn take_sessions(&self, room: i64, id: &VideoId) -> Vec<String> {
        lock(&self.sessions).remove(&(room, id.clone())).map(|s| s.into_iter().collect()).unwrap_or_default()
    }

    /// Stops Jellyfin's transcodings of this video for this room (in the background).
    pub fn release(&self, room: i64, id: &VideoId) {
        let sessions = self.take_sessions(room, id);
        let (Ok(c), false) = (self.conn(), sessions.is_empty()) else { return };
        let jf = self.jf.clone();
        tokio::spawn(async move {
            for s in sessions {
                if let Err(e) = jf.stop(&c, &s).await {
                    tracing::debug!("Jellyfin-Umwandlung nicht beendet: {e}");
                }
            }
        });
    }

    pub fn status(&self, id: &VideoId) -> MediaStatus {
        lock(&self.status).get(id).cloned().unwrap_or(MediaStatus::Unknown)
    }
}

/// YouTube to the given service, Jellyfin ids to `JellyfinMedia`.
pub struct RoutedMedia {
    pub youtube: Arc<dyn MediaService>,
    pub jellyfin: Arc<JellyfinMedia>,
}

#[async_trait]
impl MediaService for RoutedMedia {
    async fn lookup(&self, r: &YtRef) -> Result<Vec<VideoMeta>, String> {
        match r {
            YtRef::Video(v) if !v.is_youtube() => self.jellyfin.lookup(v).await.map(|m| vec![m]).map_err(|e| e.to_string()),
            _ => self.youtube.lookup(r).await,
        }
    }
    async fn shorts(&self, topic: &ShortsTopic, start: usize, count: usize) -> Result<Vec<VideoMeta>, String> {
        self.youtube.shorts(topic, start, count).await
    }
    async fn prepare(&self, id: &VideoId) -> MediaStatus {
        if id.is_youtube() { self.youtube.prepare(id).await } else { self.jellyfin.prepare(id).await }
    }
    fn status(&self, id: &VideoId) -> MediaStatus {
        if id.is_youtube() { self.youtube.status(id) } else { self.jellyfin.status(id) }
    }
    fn subscribe(&self) -> broadcast::Receiver<(VideoId, MediaStatus)> {
        self.youtube.subscribe()
    }
    async fn start_download(&self, id: &VideoId) -> Result<(), String> {
        if id.is_youtube() { self.youtube.start_download(id).await } else { Err("Jellyfin-Videos werden nicht heruntergeladen".into()) }
    }
    fn cancel_download(&self, id: &VideoId) {
        if id.is_youtube() {
            self.youtube.cancel_download(id);
        }
    }
    async fn jellyfin_videos(&self, item: &str) -> Result<Vec<VideoMeta>, String> {
        self.jellyfin.videos(item).await.map_err(|e| e.to_string())
    }
    fn released(&self, room: i64, id: &VideoId) {
        if id.is_youtube() {
            self.youtube.released(room, id);
        } else {
            self.jellyfin.release(room, id);
        }
    }
}
