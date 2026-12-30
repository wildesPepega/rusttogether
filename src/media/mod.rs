pub mod access;
pub mod cache;
pub mod download;
pub mod http;
pub mod manager;
pub mod mpd;
pub mod probe;

use async_trait::async_trait;
use serde::Serialize;
use tokio::sync::broadcast;

use crate::youtube::ytdlp::{PlaylistItem, SearchItem, VideoInfo, Ytdlp, YtdlpError};
use crate::youtube::shorts::ShortsTopic;
use crate::youtube::{PlaylistId, VideoId, YtRef};

pub use access::AccessList;
pub use manager::MediaManager;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MediaStatus {
    Unknown,
    Resolving,
    Streamable,
    NotStreamable { reason: String },
    Downloading { percent: f32, speed: Option<f64>, eta: Option<u64> },
    Downloaded,
    Failed { reason: String },
}

impl MediaStatus {
    pub fn playable(&self) -> bool {
        matches!(self, MediaStatus::Streamable | MediaStatus::Downloaded)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VideoMeta {
    pub id: VideoId,
    pub title: String,
    pub duration: f64,
}

#[async_trait]
pub trait Resolver: Send + Sync {
    async fn resolve(&self, id: &VideoId) -> Result<VideoInfo, YtdlpError>;
    async fn playlist(&self, id: &PlaylistId) -> Result<Vec<PlaylistItem>, YtdlpError>;
    async fn search(&self, query: &str) -> Result<Vec<SearchItem>, YtdlpError>;
    async fn shorts(&self, topic: &ShortsTopic, start: usize, count: usize) -> Result<Vec<PlaylistItem>, YtdlpError>;
}

/// The real resolver: yt-dlp with the configured maximum height.
pub struct YtdlpResolver {
    pub ytdlp: Ytdlp,
    pub max_height: u32,
}

pub const PLAYLIST_LIMIT: usize = 200;
pub const SEARCH_LIMIT: usize = 12;

#[async_trait]
impl Resolver for YtdlpResolver {
    async fn resolve(&self, id: &VideoId) -> Result<VideoInfo, YtdlpError> {
        self.ytdlp.resolve(id, self.max_height).await
    }
    async fn playlist(&self, id: &PlaylistId) -> Result<Vec<PlaylistItem>, YtdlpError> {
        self.ytdlp.playlist(id, PLAYLIST_LIMIT).await
    }
    async fn search(&self, query: &str) -> Result<Vec<SearchItem>, YtdlpError> {
        self.ytdlp.search(query, SEARCH_LIMIT).await
    }
    async fn shorts(&self, topic: &ShortsTopic, start: usize, count: usize) -> Result<Vec<PlaylistItem>, YtdlpError> {
        self.ytdlp.shorts(topic, start, count).await
    }
}

#[async_trait]
pub trait MediaService: Send + Sync {
    async fn lookup(&self, r: &YtRef) -> Result<Vec<VideoMeta>, String>;
    /// `count` Shorts of a topic from the `start`-th on; their duration is 0 (unknown).
    async fn shorts(&self, topic: &ShortsTopic, start: usize, count: usize) -> Result<Vec<VideoMeta>, String>;
    async fn prepare(&self, id: &VideoId) -> MediaStatus;
    fn status(&self, id: &VideoId) -> MediaStatus;
    fn subscribe(&self) -> broadcast::Receiver<(VideoId, MediaStatus)>;
    async fn start_download(&self, id: &VideoId) -> Result<(), String>;
    fn cancel_download(&self, id: &VideoId);
    /// The room is done with this video (Jellyfin stops transcoding it).
    fn released(&self, _room: i64, _id: &VideoId) {}
    /// The videos behind a Jellyfin item from a link (a movie, or a series' episodes, ...).
    async fn jellyfin_videos(&self, _item: &str) -> Result<Vec<VideoMeta>, String> {
        Err("Jellyfin ist nicht eingerichtet".into())
    }
}
