use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::db::{Db, q};
use crate::youtube::VideoId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SegAction {
    Skip,
    Mute,
    Full,
    Poi,
    Chapter,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub uuid: String,
    pub category: String,
    pub action: SegAction,
    pub start: f64,
    pub end: f64,
}

pub const ALL_CATEGORIES: [&str; 8] = ["sponsor", "selfpromo", "interaction", "intro", "outro", "preview", "filler", "music_offtopic"];

const CACHE_SECS: i64 = 3600;

/// First 4 hex characters of SHA-256(video id), for the privacy-preserving lookup.
pub fn hash_prefix(id: &VideoId) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(id.as_str().as_bytes()))[..4].to_string()
}

#[derive(Deserialize)]
struct RawVideo {
    #[serde(rename = "videoID")]
    video_id: String,
    #[serde(default)]
    segments: Vec<RawSegment>,
}

#[derive(Deserialize)]
struct RawSegment {
    category: String,
    #[serde(rename = "actionType")]
    action_type: String,
    segment: (f64, f64),
    #[serde(rename = "UUID")]
    uuid: String,
}

/// Picks the segments of `id` from a hash-prefix response, sorted by start. Unknown action types are dropped.
pub fn parse_hash_response(json: &str, id: &VideoId) -> Vec<Segment> {
    let Ok(videos) = serde_json::from_str::<Vec<RawVideo>>(json) else { return Vec::new() };
    let mut out: Vec<Segment> = videos
        .into_iter()
        .filter(|v| v.video_id == id.as_str())
        .flat_map(|v| v.segments)
        .filter_map(|s| {
            let action = match s.action_type.as_str() {
                "skip" => SegAction::Skip,
                "mute" => SegAction::Mute,
                "full" => SegAction::Full,
                "poi" => SegAction::Poi,
                "chapter" => SegAction::Chapter,
                _ => return None,
            };
            let (start, end) = s.segment;
            (start.is_finite() && end.is_finite() && end >= start)
                .then_some(Segment { uuid: s.uuid, category: s.category, action, start, end })
        })
        .collect();
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

pub fn filter_for_room(segs: &[Segment], cats: &[String]) -> Vec<Segment> {
    segs.iter().filter(|s| cats.contains(&s.category)).cloned().collect()
}

#[async_trait]
pub trait SegmentSource: Send + Sync {
    async fn segments(&self, id: &VideoId) -> Vec<Segment>;
}

pub struct SponsorBlock {
    pub http: reqwest::Client,
    pub base: String,
    pub db: Db,
}

#[async_trait]
impl SegmentSource for SponsorBlock {
    /// Never fails: network errors yield no segments (not cached), 404 yields no segments (cached).
    async fn segments(&self, id: &VideoId) -> Vec<Segment> {
        // SponsorBlock only knows YouTube videos
        if !id.is_youtube() {
            return Vec::new();
        }
        let now = crate::util::now_unix() as i64;
        let vid = id.as_str().to_string();
        if let Ok(Some(json)) = self.db.call(move |c| q::sponsor_get(c, &vid, now - CACHE_SECS)).await
            && let Ok(segs) = serde_json::from_str(&json) {
                return segs;
            }
        let cats = serde_json::to_string(&ALL_CATEGORIES).expect("serializes");
        let url = format!("{}/api/skipSegments/{}", self.base.trim_end_matches('/'), hash_prefix(id));
        let resp = self
            .http
            .get(&url)
            .query(&[("categories", cats.as_str()), ("actionTypes", r#"["skip","mute","full","poi"]"#)])
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await;
        let segs = match resp {
            Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => Vec::new(),
            Ok(r) if r.status().is_success() => match r.text().await {
                Ok(body) => parse_hash_response(&body, id),
                Err(e) => {
                    tracing::warn!("SponsorBlock: {e}");
                    return Vec::new();
                }
            },
            Ok(r) => {
                tracing::warn!("SponsorBlock antwortet mit {}", r.status());
                return Vec::new();
            }
            Err(e) => {
                tracing::warn!("SponsorBlock nicht erreichbar: {e}");
                return Vec::new();
            }
        };
        let json = serde_json::to_string(&segs).expect("serializes");
        let vid = id.as_str().to_string();
        let _ = self.db.call(move |c| q::sponsor_put(c, &vid, &json, now)).await;
        segs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn vid() -> VideoId {
        VideoId::parse("jNQXAC9IVRw").unwrap()
    }

    fn response() -> String {
        serde_json::json!([
            {"videoID": "zzzzzzzzzzz", "hash": "x", "segments": [{"category": "sponsor", "actionType": "skip", "segment": [1.0, 2.0], "UUID": "other"}]},
            {"videoID": "jNQXAC9IVRw", "hash": "y", "segments": [
                {"category": "intro", "actionType": "skip", "segment": [50.0, 55.0], "UUID": "u3"},
                {"category": "sponsor", "actionType": "skip", "segment": [10.0, 12.0], "UUID": "u1"},
                {"category": "music_offtopic", "actionType": "mute", "segment": [20.0, 25.5], "UUID": "u2"},
                {"category": "poi_highlight", "actionType": "poi", "segment": [30.0, 30.0], "UUID": "u4"},
                {"category": "sponsor", "actionType": "weird", "segment": [1.0, 3.0], "UUID": "u5"}
            ]}
        ])
        .to_string()
    }

    #[test]
    fn hash_prefix_known() {
        let full = hex::encode(Sha256::digest(b"jNQXAC9IVRw"));
        assert_eq!(hash_prefix(&vid()), full[..4]);
        assert_eq!(hash_prefix(&vid()).len(), 4);
    }

    #[test]
    fn parses_and_filters() {
        let s = parse_hash_response(&response(), &vid());
        assert_eq!(s.iter().map(|x| x.uuid.as_str()).collect::<Vec<_>>(), vec!["u1", "u2", "u4", "u3"]);
        assert_eq!(s[0], Segment { uuid: "u1".into(), category: "sponsor".into(), action: SegAction::Skip, start: 10.0, end: 12.0 });
        assert_eq!(s[1].action, SegAction::Mute);
        assert_eq!(s[2].action, SegAction::Poi);
        assert!(parse_hash_response("nonsense", &vid()).is_empty());
    }

    #[test]
    fn filter_by_room_categories() {
        let s = parse_hash_response(&response(), &vid());
        let f = filter_for_room(&s, &["sponsor".into(), "music_offtopic".into()]);
        assert_eq!(f.iter().map(|x| x.uuid.as_str()).collect::<Vec<_>>(), vec!["u1", "u2"]);
    }

    async fn fake_server(status: u16, body: String) -> (String, Arc<AtomicUsize>) {
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let app = axum::Router::new().route(
            "/api/skipSegments/{prefix}",
            axum::routing::get(move |axum::extract::Path(p): axum::extract::Path<String>| {
                let h = h.clone();
                let body = body.clone();
                async move {
                    assert_eq!(p.len(), 4);
                    h.fetch_add(1, Ordering::SeqCst);
                    (axum::http::StatusCode::from_u16(status).unwrap(), body)
                }
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}"), hits)
    }

    #[tokio::test]
    async fn fetch_uses_cache() {
        let (base, hits) = fake_server(200, response()).await;
        let sb = SponsorBlock { http: reqwest::Client::new(), base, db: Db::open_memory().unwrap() };
        assert_eq!(sb.segments(&vid()).await.len(), 4);
        assert_eq!(sb.segments(&vid()).await.len(), 4);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn jellyfin_videos_are_never_looked_up() {
        let (base, hits) = fake_server(200, response()).await;
        let sb = SponsorBlock { http: reqwest::Client::new(), base, db: Db::open_memory().unwrap() };
        let jf = VideoId::parse("jf-0123456789abcdef0123456789abcdef").unwrap();
        assert!(sb.segments(&jf).await.is_empty());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn not_found_is_empty() {
        let (base, hits) = fake_server(404, "Not Found".into()).await;
        let sb = SponsorBlock { http: reqwest::Client::new(), base, db: Db::open_memory().unwrap() };
        assert!(sb.segments(&vid()).await.is_empty());
        assert!(sb.segments(&vid()).await.is_empty());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn network_error_is_empty_and_not_cached() {
        let sb = SponsorBlock { http: reqwest::Client::new(), base: "http://127.0.0.1:9".into(), db: Db::open_memory().unwrap() };
        assert!(sb.segments(&vid()).await.is_empty());
        let cached = sb.db.call(|c| q::sponsor_get(c, "jNQXAC9IVRw", 0)).await.unwrap();
        assert!(cached.is_none());
    }
}
