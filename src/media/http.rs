use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::Deserialize;

use super::manager::RangeError;
use crate::app::AppState;
use crate::tokens::MediaClaims;
use crate::youtube::VideoId;

#[derive(Deserialize)]
pub struct MediaQuery {
    pub t: Option<String>,
    pub v: Option<String>,
    pub a: Option<String>,
    /// Jellyfin: the audio track this viewer picked.
    pub track: Option<String>,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/media/{video}/manifest.mpd", get(manifest))
        .route("/media/{video}/master.m3u8", get(jellyfin_master))
        .route("/media/{video}/hls/{sig}/{enc}", get(crate::jellyfin::http::hls_part))
        .route("/media/{video}/extras", get(extras))
        .route("/media/{video}/sb/{n}", get(storyboard_sheet))
        .route("/media/{video}/subs/{lang}", get(subtitle))
        .route("/media/{video}/{itag}", get(media))
        .route("/thumb/{video}", get(thumb))
}

/// Parses a single `bytes=a-b` / `bytes=a-` range. Suffix and multi ranges are rejected.
/// Parses a single `bytes=a-b` / `bytes=a-` range; `None` for anything else (suffix and multi ranges included).
pub fn parse_range(h: &str) -> Option<(u64, Option<u64>)> {
    let spec = h.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let start: u64 = a.trim().parse().ok()?;
    let end = match b.trim() {
        "" => None,
        b => Some(b.parse::<u64>().ok()?),
    };
    if end.is_some_and(|e| e < start) {
        return None;
    }
    Some((start, end))
}

pub(crate) fn authorize(state: &AppState, video: &str, t: Option<&str>) -> Result<(VideoId, MediaClaims), StatusCode> {
    let vid = VideoId::parse(video).ok_or(StatusCode::NOT_FOUND)?;
    let claims = state.tokens.verify(t.unwrap_or(""), crate::util::now_unix()).ok_or(StatusCode::FORBIDDEN)?;
    if state.access.is_revoked(&claims.sid) || !state.access.allows(claims.room, &vid) {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok((vid, claims))
}

fn list(s: &Option<String>) -> Vec<&str> {
    s.as_deref().map(|s| s.split(',').filter(|x| !x.is_empty()).collect()).unwrap_or_default()
}

/// Only YouTube ids go to yt-dlp and the DASH routes.
fn youtube_only(vid: &VideoId) -> Result<(), StatusCode> {
    if vid.is_youtube() { Ok(()) } else { Err(StatusCode::NOT_FOUND) }
}

async fn jellyfin_master(State(st): State<AppState>, Path(video): Path<String>, Query(q): Query<MediaQuery>) -> Response {
    match authorize(&st, &video, q.t.as_deref()) {
        Ok((vid, claims)) => crate::jellyfin::http::master(&st, &vid, &claims, &q).await,
        Err(s) => s.into_response(),
    }
}

async fn manifest(State(st): State<AppState>, Path(video): Path<String>, Query(q): Query<MediaQuery>) -> Response {
    let (vid, _) = match authorize(&st, &video, q.t.as_deref()) {
        Ok(x) => x,
        Err(s) => return s.into_response(),
    };
    if let Err(s) = youtube_only(&vid) {
        return s.into_response();
    }
    let token = q.t.clone().unwrap_or_default();
    match st.media.manifest(&vid, &list(&q.v), &list(&q.a), &token).await {
        Ok(m) => (
            [(header::CONTENT_TYPE, "application/dash+xml"), (header::CACHE_CONTROL, "no-store")],
            m,
        )
            .into_response(),
        Err(e) => {
            tracing::warn!(video = %vid, "Manifest fehlgeschlagen: {e:#}");
            (StatusCode::CONFLICT, "Video nicht abspielbar").into_response()
        }
    }
}

async fn media(
    State(st): State<AppState>,
    Path((video, itag)): Path<(String, String)>,
    Query(q): Query<MediaQuery>,
    headers: HeaderMap,
) -> Response {
    let (vid, _) = match authorize(&st, &video, q.t.as_deref()) {
        Ok(x) => x,
        Err(s) => return s.into_response(),
    };
    if let Err(s) = youtube_only(&vid) {
        return s.into_response();
    }
    if itag.is_empty() || !itag.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let range = match headers.get(header::RANGE) {
        None => None,
        Some(v) => match v.to_str().ok().and_then(parse_range) {
            Some(r) => Some(r),
            None => return StatusCode::BAD_REQUEST.into_response(),
        },
    };
    let (start, end) = range.unwrap_or((0, None));
    match st.media.range(&vid, &itag, start, end).await {
        Ok(r) => {
            let len = r.end - r.start + 1;
            let mut resp = Response::new(r.body);
            *resp.status_mut() = if range.is_some() { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK };
            let h = resp.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(r.content_type));
            h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
            if range.is_some() {
                let cr = format!("bytes {}-{}/{}", r.start, r.end, r.total);
                h.insert(header::CONTENT_RANGE, HeaderValue::from_str(&cr).expect("ascii"));
            }
            resp
        }
        Err(RangeError::NotFound) => StatusCode::NOT_FOUND.into_response(),
        Err(RangeError::Unsatisfiable { total }) => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{total}"))],
        )
            .into_response(),
        Err(RangeError::Upstream(e)) => {
            tracing::warn!(video = %vid, itag, "Upstream-Fehler: {e}");
            StatusCode::BAD_GATEWAY.into_response()
        }
    }
}

/// Chapters and the seek-bar preview layout. Sheet URLs stay on the server (they are signed);
/// the browser asks for `sb/<n>` instead. A video yt-dlp cannot resolve simply has neither.
async fn extras(State(st): State<AppState>, Path(video): Path<String>, Query(q): Query<MediaQuery>) -> Response {
    let (vid, _) = match authorize(&st, &video, q.t.as_deref()) {
        Ok(x) => x,
        Err(s) => return s.into_response(),
    };
    if !vid.is_youtube() {
        return crate::jellyfin::http::extras(&st, &vid).await;
    }
    let body = match st.media.resolve(&vid).await {
        Ok(info) => serde_json::json!({
            "chapters": info.chapters,
            "storyboard": info.storyboard.as_ref().map(|b| serde_json::json!({
                "width": b.width,
                "height": b.height,
                "rows": b.rows,
                "columns": b.columns,
                "interval": b.interval,
                "sheets": b.sheets.len(),
            })),
            "subtitles": info.subtitles.iter().map(|s| serde_json::json!({ "lang": s.lang, "name": s.name, "auto": s.auto })).collect::<Vec<_>>(),
        }),
        Err(e) => {
            tracing::debug!(video = %vid, "Kapitel/Vorschau nicht verfügbar: {e}");
            serde_json::json!({ "chapters": [], "storyboard": null, "subtitles": [] })
        }
    };
    ([(header::CACHE_CONTROL, "private, max-age=600")], axum::Json(body)).into_response()
}

/// One storyboard sheet, fetched from YouTube once and then served from `cache/storyboards/`.
async fn storyboard_sheet(
    State(st): State<AppState>,
    Path((video, n)): Path<(String, String)>,
    Query(q): Query<MediaQuery>,
) -> Response {
    let (vid, _) = match authorize(&st, &video, q.t.as_deref()) {
        Ok(x) => x,
        Err(s) => return s.into_response(),
    };
    if let Err(s) = youtube_only(&vid) {
        return s.into_response();
    }
    let Ok(n) = n.parse::<usize>() else { return StatusCode::NOT_FOUND.into_response() };
    let path = st.cfg.cache_dir.join("storyboards").join(format!("{vid}-{n}.jpg"));
    let bytes = match tokio::fs::read(&path).await {
        Ok(b) => b,
        Err(_) => {
            let Some(url) = st.media.resolve(&vid).await.ok().and_then(|i| i.storyboard.as_ref()?.sheets.get(n).cloned()) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let fetched = async {
                let resp = st.http.get(&url).timeout(std::time::Duration::from_secs(15)).send().await?;
                anyhow::ensure!(resp.status().is_success(), "Vorschaubild: {}", resp.status());
                Ok::<_, anyhow::Error>(resp.bytes().await?.to_vec())
            }
            .await;
            match fetched {
                Ok(b) => {
                    if let Some(dir) = path.parent() {
                        let _ = tokio::fs::create_dir_all(dir).await;
                    }
                    let _ = tokio::fs::write(&path, &b).await;
                    b
                }
                Err(e) => {
                    tracing::debug!(video = %vid, "Vorschaubild {n}: {e:#}");
                    return StatusCode::BAD_GATEWAY.into_response();
                }
            }
        }
    };
    ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=86400")], bytes).into_response()
}

/// A subtitle track as WebVTT, fetched from YouTube once and then served from `cache/subs/`.
async fn subtitle(State(st): State<AppState>, Path((video, lang)): Path<(String, String)>, Query(q): Query<MediaQuery>) -> Response {
    let (vid, _) = match authorize(&st, &video, q.t.as_deref()) {
        Ok(x) => x,
        Err(s) => return s.into_response(),
    };
    if !vid.is_youtube() {
        return crate::jellyfin::http::subtitle(&st, &vid, &lang).await;
    }
    if lang.is_empty() || lang.len() > 20 || !lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = st.cfg.cache_dir.join("subs").join(format!("{vid}.{lang}.vtt"));
    let text = match tokio::fs::read(&path).await {
        Ok(b) => b,
        Err(_) => {
            let Some(url) = st.media.resolve(&vid).await.ok().and_then(|i| i.subtitles.iter().find(|s| s.lang == lang).map(|s| s.url.clone()))
            else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let fetched = async {
                let resp = st.http.get(&url).timeout(std::time::Duration::from_secs(15)).send().await?;
                anyhow::ensure!(resp.status().is_success(), "Untertitel: {}", resp.status());
                let b = resp.bytes().await?;
                anyhow::ensure!(b.len() <= 4_000_000 && b.starts_with(b"WEBVTT"), "Untertitel: keine WebVTT-Datei");
                Ok::<_, anyhow::Error>(b.to_vec())
            }
            .await;
            match fetched {
                Ok(b) => {
                    if let Some(dir) = path.parent() {
                        let _ = tokio::fs::create_dir_all(dir).await;
                    }
                    let _ = tokio::fs::write(&path, &b).await;
                    b
                }
                Err(e) => {
                    tracing::debug!(video = %vid, "Untertitel {lang}: {e:#}");
                    return StatusCode::BAD_GATEWAY.into_response();
                }
            }
        }
    };
    ([(header::CONTENT_TYPE, "text/vtt; charset=utf-8"), (header::CACHE_CONTROL, "private, max-age=86400")], text).into_response()
}

/// Thumbnails for any video (search hits too) – a valid room token is enough.
async fn thumb(State(st): State<AppState>, Path(video): Path<String>, Query(q): Query<MediaQuery>) -> Response {
    let Some(vid) = VideoId::parse(&video) else { return StatusCode::NOT_FOUND.into_response() };
    if !vid.is_youtube() {
        // Jellyfin pictures only for videos of this room
        return match authorize(&st, &video, q.t.as_deref()) {
            Ok((vid, _)) => crate::jellyfin::http::thumb(&st, &vid).await,
            Err(s) => s.into_response(),
        };
    }
    match st.tokens.verify(q.t.as_deref().unwrap_or(""), crate::util::now_unix()) {
        Some(c) if !st.access.is_revoked(&c.sid) => {}
        _ => return StatusCode::FORBIDDEN.into_response(),
    }
    let path = st.cfg.cache_dir.join("thumbs").join(format!("{vid}.jpg"));
    let bytes = match tokio::fs::read(&path).await {
        Ok(b) => b,
        Err(_) => {
            let fetched = async {
                let resp = st.http.get(vid.thumb_url()).timeout(std::time::Duration::from_secs(15)).send().await?;
                anyhow::ensure!(resp.status().is_success(), "Thumbnail: {}", resp.status());
                Ok::<_, anyhow::Error>(resp.bytes().await?.to_vec())
            }
            .await;
            match fetched {
                Ok(b) => {
                    if let Some(dir) = path.parent() {
                        let _ = tokio::fs::create_dir_all(dir).await;
                    }
                    let _ = tokio::fs::write(&path, &b).await;
                    b
                }
                Err(e) => {
                    tracing::debug!("Thumbnail {vid}: {e:#}");
                    return StatusCode::NOT_FOUND.into_response();
                }
            }
        }
    };
    ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=86400")], bytes).into_response()
}

#[cfg(test)]
mod tests {
    use super::parse_range;

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-99"), Some((0, Some(99))));
        assert_eq!(parse_range("bytes=5-"), Some((5, None)));
        assert!(parse_range("bytes=-5").is_none());
        assert!(parse_range("bytes=1-2,3-4").is_none());
        assert!(parse_range("bytes=abc").is_none());
        assert!(parse_range("items=0-1").is_none());
        assert!(parse_range("bytes=9-1").is_none());
    }
}
