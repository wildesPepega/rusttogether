use std::time::Duration;

use serde::Deserialize;

use super::ids::{PlaylistId, VideoId};
use super::shorts::ShortsTopic;
use crate::config::YtdlpConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StreamFormat {
    pub itag: String,
    pub kind: TrackKind,
    pub mime: &'static str,
    pub codecs: String,
    pub family: &'static str,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f32>,
    pub bandwidth: u64,
    pub filesize: Option<u64>,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Unix time before which YouTube answers 403 for this URL (TV client); yt-dlp sleeps until then too.
    pub available_at: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct VideoInfo {
    pub id: VideoId,
    pub title: String,
    pub duration: f64,
    pub is_live: bool,
    pub formats: Vec<StreamFormat>,
    pub expires_at: u64,
    pub chapters: Vec<Chapter>,
    pub storyboard: Option<Storyboard>,
    pub subtitles: Vec<Subtitle>,
}

/// A subtitle track as WebVTT. `url` is signed and stays on the server.
#[derive(Debug, Clone, PartialEq)]
pub struct Subtitle {
    pub lang: String,
    pub name: String,
    /// YouTube's automatic captions (only in the spoken language).
    pub auto: bool,
    pub url: String,
}

/// A chapter from the video description, in seconds.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Chapter {
    pub start: f64,
    pub end: f64,
    pub title: String,
}

/// YouTube's preview images for the seek bar: sprite sheets of `rows` × `columns` tiles,
/// one tile every `interval` seconds, sheet after sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct Storyboard {
    pub width: u32,
    pub height: u32,
    pub rows: u32,
    pub columns: u32,
    pub interval: f64,
    pub sheets: Vec<String>,
}

/// Preview tiles wider than this are not worth their bytes in a hover tip.
const STORYBOARD_MAX_WIDTH: u32 = 160;

#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistItem {
    pub id: VideoId,
    pub title: String,
    pub duration: Option<f64>,
}

/// One YouTube search hit.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SearchItem {
    #[serde(rename = "video")]
    pub id: VideoId,
    pub title: String,
    pub duration: Option<f64>,
    pub channel: Option<String>,
    pub views: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub speed: Option<f64>,
    pub eta: Option<u64>,
    pub format_id: String,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum YtdlpError {
    #[error("Video nicht verfügbar: {0}")]
    Unavailable(String),
    #[error("Anmeldung erforderlich (Altersbeschränkung, Mitglieder-Video oder Bot-Schutz)")]
    LoginRequired,
    #[error("Livestreams werden nicht unterstützt")]
    Live,
    #[error("Zeitüberschreitung bei yt-dlp")]
    Timeout,
    #[error("yt-dlp-Fehler: {0}")]
    Failed(String),
}

pub const PROGRESS_TEMPLATE: &str = "download:RTPROG %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s %(progress.speed)s %(progress.eta)s %(info.format_id)s";

#[derive(Deserialize)]
struct RawInfo {
    id: String,
    title: Option<String>,
    duration: Option<f64>,
    is_live: Option<bool>,
    live_status: Option<String>,
    #[serde(default)]
    formats: Vec<RawFormat>,
    chapters: Option<Vec<RawChapter>>,
    subtitles: Option<std::collections::BTreeMap<String, Vec<RawSub>>>,
    automatic_captions: Option<std::collections::BTreeMap<String, Vec<RawSub>>>,
}

#[derive(Deserialize)]
struct RawSub {
    ext: Option<String>,
    url: Option<String>,
    name: Option<String>,
}

fn valid_lang(l: &str) -> bool {
    (1..=20).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The WebVTT url of a track, only from YouTube's own hosts.
fn vtt_url(formats: &[RawSub]) -> Option<(String, Option<String>)> {
    let f = formats.iter().find(|f| f.ext.as_deref() == Some("vtt"))?;
    let url = f.url.clone()?;
    let host = url::Url::parse(&url).ok().filter(|u| u.scheme() == "https")?.host_str()?.to_string();
    (host == "youtube.com" || host.ends_with(".youtube.com")).then(|| (url, f.name.clone()))
}

/// Real subtitles in every language (at most 30), plus automatic captions in the spoken language.
/// Automatic translations are left out: YouTube answers them with 429.
fn subtitles(manual: Option<&std::collections::BTreeMap<String, Vec<RawSub>>>, auto: Option<&std::collections::BTreeMap<String, Vec<RawSub>>>) -> Vec<Subtitle> {
    let clean = |n: Option<String>, lang: &str| {
        let n: String = n.unwrap_or_default().chars().filter(|c| !c.is_control()).take(60).collect();
        if n.trim().is_empty() { lang.to_string() } else { n.trim().to_string() }
    };
    let mut out: Vec<Subtitle> = Vec::new();
    for (lang, formats) in manual.into_iter().flatten() {
        if lang == "live_chat" || !valid_lang(lang) || out.len() >= 30 {
            continue;
        }
        if let Some((url, name)) = vtt_url(formats) {
            out.push(Subtitle { lang: lang.clone(), name: clean(name, lang), auto: false, url });
        }
    }
    for (key, formats) in auto.into_iter().flatten() {
        let Some(lang) = key.strip_suffix("-orig") else { continue };
        if !valid_lang(lang) || out.iter().any(|s| s.lang == lang) {
            continue;
        }
        if let Some((url, name)) = vtt_url(formats) {
            out.push(Subtitle { lang: lang.to_string(), name: clean(name, lang), auto: true, url });
        }
    }
    out
}

#[derive(Deserialize)]
struct RawChapter {
    start_time: Option<f64>,
    end_time: Option<f64>,
    title: Option<String>,
}

#[derive(Deserialize)]
struct RawFragment {
    url: Option<String>,
    duration: Option<f64>,
}

#[derive(Deserialize)]
struct RawFormat {
    format_id: String,
    protocol: Option<String>,
    container: Option<String>,
    vcodec: Option<String>,
    acodec: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<f32>,
    tbr: Option<f64>,
    filesize: Option<u64>,
    has_drm: Option<bool>,
    language_preference: Option<i64>,
    url: Option<String>,
    #[serde(default)]
    http_headers: std::collections::BTreeMap<String, String>,
    available_at: Option<f64>,
    rows: Option<u32>,
    columns: Option<u32>,
    fragments: Option<Vec<RawFragment>>,
}

fn present(c: &Option<String>) -> Option<&str> {
    c.as_deref().filter(|c| !c.is_empty() && *c != "none")
}

pub(crate) fn video_family(codec: &str) -> Option<&'static str> {
    if codec.starts_with("av01") {
        Some("av01")
    } else if codec == "vp9" || codec.starts_with("vp09") {
        Some("vp09")
    } else if codec.starts_with("avc1") {
        Some("avc1")
    } else {
        None
    }
}

pub(crate) fn audio_family(codec: &str) -> Option<&'static str> {
    if codec == "opus" {
        Some("opus")
    } else if codec.starts_with("mp4a") {
        Some("mp4a")
    } else {
        None
    }
}

fn url_expire(url: &str) -> Option<u64> {
    url::Url::parse(url)
        .ok()?
        .query_pairs()
        .find(|(k, _)| k == "expire")
        .and_then(|(_, v)| v.parse().ok())
}

fn convert(f: &RawFormat, max_height: u32) -> Option<StreamFormat> {
    if f.protocol.as_deref() != Some("https") || f.has_drm == Some(true) || f.format_id.contains("drc") {
        return None;
    }
    let container = f.container.as_deref()?;
    if !container.ends_with("_dash") {
        return None;
    }
    let url = f.url.clone()?;
    let webm = container.starts_with("webm");
    let (kind, codecs, family, mime) = match (present(&f.vcodec), present(&f.acodec)) {
        (Some(v), None) => {
            if f.height.unwrap_or(0) > max_height {
                return None;
            }
            (TrackKind::Video, v, video_family(v)?, if webm { "video/webm" } else { "video/mp4" })
        }
        (None, Some(a)) => (TrackKind::Audio, a, audio_family(a)?, if webm { "audio/webm" } else { "audio/mp4" }),
        _ => return None,
    };
    let itag = f.format_id.split('-').next().unwrap_or(&f.format_id).to_string();
    Some(StreamFormat {
        itag,
        kind,
        mime,
        codecs: codecs.to_string(),
        family,
        width: f.width,
        height: f.height,
        fps: f.fps,
        bandwidth: (f.tbr.unwrap_or(0.0) * 1000.0).round() as u64,
        filesize: f.filesize,
        url,
        headers: f.http_headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        available_at: f.available_at.filter(|t| *t > 0.0).map(|t| t.ceil() as u64),
    })
}

fn youtube_image(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https" && u.host_str().is_some_and(|h| h == "i.ytimg.com" || h.ends_with(".ytimg.com"))
    })
}

fn storyboard(f: &RawFormat) -> Option<Storyboard> {
    if f.protocol.as_deref() != Some("mhtml") {
        return None;
    }
    let (width, height, rows, columns) = (f.width?, f.height?, f.rows?, f.columns?);
    if width == 0 || height == 0 || rows == 0 || columns == 0 {
        return None;
    }
    let frags = f.fragments.as_ref().filter(|v| !v.is_empty())?;
    let sheets: Vec<String> = frags.iter().map(|fr| fr.url.clone().filter(|u| youtube_image(u))).collect::<Option<_>>()?;
    let interval = match f.fps.map(f64::from) {
        Some(fps) if fps > 0.0 => 1.0 / fps,
        _ => frags[0].duration? / f64::from(rows * columns),
    };
    (interval.is_finite() && interval > 0.0).then_some(Storyboard { width, height, rows, columns, interval, sheets })
}

/// The largest storyboard up to [`STORYBOARD_MAX_WIDTH`], else the smallest one.
fn pick_storyboard(formats: &[RawFormat]) -> Option<Storyboard> {
    let all: Vec<Storyboard> = formats.iter().filter_map(storyboard).collect();
    let fits = all.iter().filter(|b| b.width <= STORYBOARD_MAX_WIDTH).max_by_key(|b| b.width);
    fits.or_else(|| all.iter().min_by_key(|b| b.width)).cloned()
}

fn chapters(raw: Option<&Vec<RawChapter>>) -> Vec<Chapter> {
    raw.into_iter()
        .flatten()
        .filter_map(|c| {
            let (start, end) = (c.start_time?, c.end_time?);
            let title: String = c.title.as_deref().unwrap_or("").trim().chars().filter(|ch| !ch.is_control()).take(200).collect();
            (start.is_finite() && end.is_finite() && start >= 0.0 && end > start).then_some(Chapter { start, end, title })
        })
        .take(500)
        .collect()
}

/// Parses `yt-dlp -J` output and keeps only plain-HTTPS DASH tracks usable by the proxy.
pub fn parse_info_json(json: &str, max_height: u32) -> Result<VideoInfo, YtdlpError> {
    let raw: RawInfo = serde_json::from_str(json).map_err(|e| YtdlpError::Failed(format!("ungültige Ausgabe: {e}")))?;
    if raw.is_live == Some(true) || matches!(raw.live_status.as_deref(), Some("is_live" | "is_upcoming")) {
        return Err(YtdlpError::Live);
    }
    let id = VideoId::parse(&raw.id).ok_or_else(|| YtdlpError::Failed("ungültige Video-ID".into()))?;
    // itag -> (language preference, format)
    let mut best: Vec<(i64, StreamFormat)> = Vec::new();
    for f in &raw.formats {
        let Some(sf) = convert(f, max_height) else { continue };
        let pref = f.language_preference.unwrap_or(-1000);
        match best.iter_mut().find(|(_, b)| b.itag == sf.itag) {
            Some(slot) if slot.0 < pref => *slot = (pref, sf),
            Some(_) => {}
            None => best.push((pref, sf)),
        }
    }
    let formats: Vec<StreamFormat> = best.into_iter().map(|(_, f)| f).collect();
    let now = crate::util::now_unix();
    let expires_at = formats.iter().filter_map(|f| url_expire(&f.url)).min().unwrap_or(now + 5 * 3600);
    Ok(VideoInfo {
        id,
        title: raw.title.unwrap_or_else(|| "Unbenanntes Video".into()),
        duration: raw.duration.unwrap_or(0.0),
        is_live: false,
        formats,
        expires_at,
        chapters: chapters(raw.chapters.as_ref()),
        storyboard: pick_storyboard(&raw.formats),
        subtitles: subtitles(raw.subtitles.as_ref(), raw.automatic_captions.as_ref()),
    })
}

/// Parses `yt-dlp -J --flat-playlist` output.
pub fn parse_flat_playlist(json: &str, limit: usize) -> Vec<PlaylistItem> {
    #[derive(Deserialize)]
    struct Flat {
        #[serde(default)]
        entries: Vec<FlatEntry>,
    }
    #[derive(Deserialize)]
    struct FlatEntry {
        id: Option<String>,
        title: Option<String>,
        duration: Option<f64>,
    }
    let Ok(flat) = serde_json::from_str::<Flat>(json) else { return Vec::new() };
    flat.entries
        .into_iter()
        .filter_map(|e| {
            let id = VideoId::parse(e.id.as_deref()?)?;
            let title = e.title.unwrap_or_default();
            if title == "[Private video]" || title == "[Deleted video]" {
                return None;
            }
            Some(PlaylistItem { id, title, duration: e.duration })
        })
        .take(limit)
        .collect()
}

/// Parses `yt-dlp -J --flat-playlist ytsearchN:…` output: videos only, no live streams.
pub fn parse_search(json: &str, limit: usize) -> Vec<SearchItem> {
    #[derive(Deserialize)]
    struct Flat {
        #[serde(default)]
        entries: Vec<Hit>,
    }
    #[derive(Deserialize)]
    struct Hit {
        id: Option<String>,
        ie_key: Option<String>,
        title: Option<String>,
        duration: Option<f64>,
        channel: Option<String>,
        uploader: Option<String>,
        view_count: Option<u64>,
        live_status: Option<String>,
    }
    let Ok(flat) = serde_json::from_str::<Flat>(json) else { return Vec::new() };
    flat.entries
        .into_iter()
        .filter(|h| h.ie_key.as_deref().is_none_or(|k| k == "Youtube"))
        .filter(|h| !matches!(h.live_status.as_deref(), Some("is_live" | "is_upcoming")))
        .filter_map(|h| {
            Some(SearchItem {
                id: VideoId::parse(h.id.as_deref()?)?,
                title: h.title.unwrap_or_default(),
                duration: h.duration,
                channel: h.channel.or(h.uploader),
                views: h.view_count,
            })
        })
        .take(limit)
        .collect()
}

fn na_num(s: &str) -> Option<f64> {
    if s == "NA" || s == "None" { None } else { s.parse::<f64>().ok() }
}

/// Parses one line produced by [`PROGRESS_TEMPLATE`].
pub fn parse_progress_line(line: &str) -> Option<Progress> {
    let mut it = line.split_whitespace();
    if it.next()? != "RTPROG" {
        return None;
    }
    let downloaded = na_num(it.next()?)?;
    let total = na_num(it.next()?);
    let estimate = na_num(it.next()?);
    let speed = na_num(it.next()?);
    let eta = na_num(it.next()?);
    let format_id = it.next()?.to_string();
    Some(Progress {
        downloaded: downloaded as u64,
        total: total.or(estimate).map(|t| t as u64),
        speed,
        eta: eta.map(|e| e as u64),
        format_id,
    })
}

/// Maps yt-dlp's stderr to a user-facing error.
pub fn classify_error(stderr: &str) -> YtdlpError {
    let last_error = stderr
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix("ERROR:").map(|e| e.trim().to_string()));
    let lower = stderr.to_lowercase();
    if lower.contains("sign in to confirm") || lower.contains("members-only") || lower.contains("join this channel") {
        return YtdlpError::LoginRequired;
    }
    if lower.contains("live event") || lower.contains("premieres in") {
        return YtdlpError::Live;
    }
    let msg = last_error.unwrap_or_else(|| "unbekannter Fehler".into());
    let short: String = msg.chars().take(200).collect();
    if lower.contains("video unavailable") || lower.contains("private video") || lower.contains("removed") {
        return YtdlpError::Unavailable(short);
    }
    YtdlpError::Failed(short)
}

/// Removes what yt-dlp runs left in `dir` when the server itself was killed.
pub fn clean_tmp(dir: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if e.file_name().to_string_lossy().starts_with("run-") {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/**
 * One yt-dlp process: its private TMPDIR and its process group. The standalone yt-dlp unpacks ~85 MB
 * into TMPDIR on every start and runs the real Python process as a child; a SIGKILL to the starter
 * leaves both behind. Dropping a run that did not finish kills the whole group, then the dir goes.
 * Keep it alive until the child is gone: create it before the child, so it drops after it.
 */
pub struct YtdlpRun {
    dir: Option<std::path::PathBuf>,
    group: Option<i32>,
}

impl YtdlpRun {
    pub fn started(&mut self, child: &tokio::process::Child) {
        self.group = child.id().and_then(|p| i32::try_from(p).ok());
    }

    /// A file only we can read, removed together with the run.
    fn private_file(&self, name: &str, content: &str) -> std::io::Result<std::path::PathBuf> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let path = self.dir.as_ref().ok_or(std::io::ErrorKind::NotFound)?.join(name);
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?.write_all(content.as_bytes())?;
        Ok(path)
    }

    /// The process exited by itself (and was reaped): nothing to kill any more.
    pub fn finished(&mut self) {
        self.group = None;
    }
}

impl Drop for YtdlpRun {
    fn drop(&mut self) {
        if let Some(g) = self.group.take().filter(|g| *g > 1) {
            // SAFETY: plain syscall; the group was created for this child by process_group(0)
            unsafe {
                libc::kill(-g, libc::SIGKILL);
            }
        }
        if let Some(d) = self.dir.take() {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

#[derive(Clone)]
pub struct Ytdlp {
    pub cfg: YtdlpConfig,
    /// How many lookups and downloads may run at once; without it there is no limit.
    pub limits: Option<std::sync::Arc<crate::limits::Limits>>,
    /// Holds the cookies from the admin page.
    pub live: Option<std::sync::Arc<crate::settings::LiveSettings>>,
}

impl Ytdlp {
    pub fn new(cfg: YtdlpConfig) -> Self {
        Ytdlp { cfg, limits: None, live: None }
    }

    pub fn with_limits(mut self, limits: std::sync::Arc<crate::limits::Limits>) -> Self {
        self.limits = Some(limits);
        self
    }

    pub fn with_live(mut self, live: std::sync::Arc<crate::settings::LiveSettings>) -> Self {
        self.live = Some(live);
        self
    }

    /// A yt-dlp command in its own process group with a private TMPDIR below `tmp_dir`.
    pub fn command(&self) -> (tokio::process::Command, YtdlpRun) {
        let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = self.cfg.tmp_dir.join(format!("run-{}-{n}", std::process::id()));
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        let mut cmd = tokio::process::Command::new(&self.cfg.path);
        cmd.process_group(0);
        let dir = match std::fs::create_dir_all(&dir) {
            Ok(()) => {
                cmd.env("TMPDIR", &dir);
                Some(dir)
            }
            Err(e) => {
                tracing::warn!("Temp-Ordner für yt-dlp nicht anlegbar ({}): {e}", dir.display());
                None
            }
        };
        (cmd, YtdlpRun { dir, group: None })
    }

    pub fn base_args(&self) -> Vec<String> {
        let mut a: Vec<String> = vec!["--ignore-config".into(), "--no-warnings".into(), "--js-runtimes".into(), self.cfg.js_runtime.clone()];
        a.extend(self.cfg.extra_args.iter().cloned());
        a
    }

    /// Cookies for this run: those from the admin page, else the configured file.
    pub fn cookie_args(&self, run: &YtdlpRun) -> Vec<String> {
        let file = match self.live.as_ref().and_then(|l| l.youtube_cookies()) {
            // yt-dlp writes its cookie file back when it exits. With a file per run, parallel runs cannot
            // damage each other's, and a login YouTube rejects does not replace the stored one.
            Some(text) => match run.private_file("cookies.txt", &text) {
                Ok(p) => Some(p),
                Err(e) => {
                    tracing::warn!("Cookies für yt-dlp nicht schreibbar: {e}");
                    None
                }
            },
            None => self.cfg.cookies.clone(),
        };
        file.map(|f| vec!["--cookies".into(), f.to_string_lossy().into_owned()]).unwrap_or_default()
    }

    async fn run_json(&self, args: Vec<String>, timeout: Duration) -> Result<String, YtdlpError> {
        let _turn = match &self.limits {
            Some(l) => Some(l.lookup().await),
            None => None,
        };
        let (mut cmd, mut run) = self.command();
        cmd.args(self.cookie_args(&run))
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let child = cmd.spawn().map_err(|e| YtdlpError::Failed(format!("yt-dlp konnte nicht gestartet werden: {e}")))?;
        run.started(&child);
        let out = match tokio::time::timeout(timeout, child.wait_with_output()).await {
            Err(_) => return Err(YtdlpError::Timeout),
            Ok(Err(e)) => return Err(YtdlpError::Failed(e.to_string())),
            Ok(Ok(o)) => o,
        };
        run.finished();
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            tracing::warn!(args = ?args, "yt-dlp failed: {}", stderr.trim());
            return Err(classify_error(&stderr));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub async fn resolve(&self, id: &VideoId, max_height: u32) -> Result<VideoInfo, YtdlpError> {
        let mut args = self.base_args();
        args.extend(["-J".into(), "--no-playlist".into(), id.watch_url()]);
        let json = self.run_json(args, Duration::from_secs(60)).await?;
        parse_info_json(&json, max_height)
    }

    pub async fn playlist(&self, id: &PlaylistId, limit: usize) -> Result<Vec<PlaylistItem>, YtdlpError> {
        let mut args = self.base_args();
        args.extend(["-J".into(), "--flat-playlist".into(), "--playlist-end".into(), limit.to_string(), id.url()]);
        let json = self.run_json(args, Duration::from_secs(60)).await?;
        Ok(parse_flat_playlist(&json, limit))
    }

    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchItem>, YtdlpError> {
        let mut args = self.base_args();
        // `--` keeps the query from ever being read as an option
        args.extend(["-J".into(), "--flat-playlist".into(), "--".into(), format!("ytsearch{}:{query}", limit + 4)]);
        let json = self.run_json(args, Duration::from_secs(30)).await?;
        Ok(parse_search(&json, limit))
    }

    /// `count` Shorts of a topic, from the `start`-th on (counted from 1).
    pub async fn shorts(&self, topic: &ShortsTopic, start: usize, count: usize) -> Result<Vec<PlaylistItem>, YtdlpError> {
        let mut args = self.base_args();
        args.extend(["-J".into(), "--flat-playlist".into(), "--playlist-items".into(), format!("{start}:{}", start + count - 1), topic.url()]);
        let json = self.run_json(args, Duration::from_secs(60)).await?;
        Ok(parse_flat_playlist(&json, count))
    }

    /// Self-update of the standalone binary; failures are only logged.
    pub async fn update(&self) {
        let (mut cmd, mut run) = self.command();
        let res = cmd.arg("-U").stdin(std::process::Stdio::null()).output().await;
        run.finished();
        match res {
            Ok(o) => tracing::info!("yt-dlp -U: {}", String::from_utf8_lossy(&o.stdout).trim()),
            Err(e) => tracing::warn!("yt-dlp -U fehlgeschlagen: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Needs network and a real yt-dlp: `RT_TEST_YTDLP=/path/yt-dlp cargo test -- --ignored live_resolve`
    #[tokio::test]
    #[ignore]
    async fn live_resolve() {
        let path = std::env::var("RT_TEST_YTDLP").expect("RT_TEST_YTDLP");
        let y = Ytdlp::new(YtdlpConfig { path: path.into(), js_runtime: "node".into(), cookies: None, extra_args: vec![], tmp_dir: std::env::temp_dir() });
        let info = y.resolve(&VideoId::parse("jNQXAC9IVRw").unwrap(), 1080).await.unwrap();
        assert!(!info.formats.is_empty());
        assert!(info.formats.iter().any(|f| f.kind == TrackKind::Audio));
    }

    fn fixture() -> String {
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ytdlp_info.json")).unwrap()
    }

    #[test]
    fn parses_fixture() {
        let info = parse_info_json(&fixture(), 1080).unwrap();
        assert_eq!(info.id.as_str(), "jNQXAC9IVRw");
        assert_eq!(info.title, "Me at the zoo");
        assert_eq!(info.duration, 19.0);
        let itags: BTreeSet<&str> = info.formats.iter().map(|f| f.itag.as_str()).collect();
        let want: BTreeSet<&str> = ["395", "242", "278", "133", "134", "160", "249", "250", "251", "139", "140"].into();
        assert_eq!(itags, want);
        let f = |i: &str| info.formats.iter().find(|f| f.itag == i).unwrap();
        assert_eq!(f("395").family, "av01");
        assert_eq!(f("395").mime, "video/mp4");
        assert!(f("395").codecs.starts_with("av01."));
        assert_eq!(f("395").filesize, Some(223779));
        assert_eq!(f("395").kind, TrackKind::Video);
        assert_eq!(f("278").family, "vp09");
        assert_eq!(f("278").mime, "video/webm");
        assert_eq!(f("133").family, "avc1");
        assert_eq!(f("251").family, "opus");
        assert_eq!(f("251").mime, "audio/webm");
        assert_eq!(f("251").kind, TrackKind::Audio);
        assert_eq!(f("140").family, "mp4a");
        assert_eq!(f("140").mime, "audio/mp4");
        assert_eq!(f("140").codecs, "mp4a.40.2");
        assert!(f("140").bandwidth > 120_000 && f("140").bandwidth < 140_000);
        assert_eq!(info.expires_at, 1797743330);
    }

    #[test]
    fn subtitles_parsed() {
        let base = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ytdlp_info.json")).unwrap();
        let mut v: serde_json::Value = serde_json::from_str(&base).unwrap();
        let track = |lang: &str, host: &str| {
            serde_json::json!([
                {"ext": "json3", "url": format!("https://{host}/api/timedtext?lang={lang}&fmt=json3"), "name": "x"},
                {"ext": "vtt", "url": format!("https://{host}/api/timedtext?lang={lang}&fmt=vtt"), "name": format!("Name {lang}")}
            ])
        };
        v["subtitles"] = serde_json::json!({
            "de": track("de", "www.youtube.com"),
            "en": track("en", "www.youtube.com"),
            "live_chat": track("live_chat", "www.youtube.com"),
            "fr": track("fr", "evil.example"),
            "../x": track("x", "www.youtube.com"),
        });
        v["automatic_captions"] = serde_json::json!({
            "en-orig": track("en", "www.youtube.com"),
            "de": track("de", "www.youtube.com"),
            "ja-orig": track("ja", "www.youtube.com"),
        });
        let info = parse_info_json(&v.to_string(), 1080).unwrap();
        let got: Vec<(&str, &str, bool)> = info.subtitles.iter().map(|s| (s.lang.as_str(), s.name.as_str(), s.auto)).collect();
        // real ones first; automatic only in the original language, translations are not offered
        assert_eq!(got, vec![("de", "Name de", false), ("en", "Name en", false), ("ja", "Name ja", true)]);
        assert!(info.subtitles[0].url.ends_with("fmt=vtt"));
    }

    #[test]
    fn chapters_and_storyboard_parsed() {
        let sb = |id: &str, w: u32, h: u32, rows: u32, cols: u32, fps: f64, n: usize, host: &str| {
            let frags: Vec<String> = (0..n)
                .map(|i| format!(r#"{{"url": "https://{host}/sb/aaaaaaaaaaa/storyboard3_L1/M{i}.jpg?sqp=x&sigh=y", "duration": 124.0}}"#))
                .collect();
            format!(
                r#"{{"format_id": "{id}", "format_note": "storyboard", "protocol": "mhtml", "ext": "mhtml", "width": {w}, "height": {h}, "rows": {rows}, "columns": {cols}, "fps": {fps}, "fragments": [{}]}}"#,
                frags.join(",")
            )
        };
        let json = format!(
            r#"{{"id": "aaaaaaaaaaa", "title": "T", "duration": 635.0, "chapters": [
                {{"start_time": 0.0, "end_time": 120.5, "title": "Intro"}},
                {{"start_time": 120.5, "end_time": 635.0, "title": "Hauptteil"}}],
              "formats": [{}, {}, {}, {}]}}"#,
            sb("sb3", 48, 27, 10, 10, 0.157, 1, "i.ytimg.com"),
            sb("sb2", 80, 45, 10, 10, 0.2016, 2, "i.ytimg.com"),
            sb("sb1", 160, 90, 5, 5, 0.2016, 6, "i.ytimg.com"),
            sb("sb0", 320, 180, 3, 3, 0.2016, 15, "i.ytimg.com"),
        );
        let info = parse_info_json(&json, 1080).unwrap();
        assert_eq!(info.chapters, vec![
            Chapter { start: 0.0, end: 120.5, title: "Intro".into() },
            Chapter { start: 120.5, end: 635.0, title: "Hauptteil".into() },
        ]);
        let b = info.storyboard.expect("storyboard");
        assert_eq!((b.width, b.height, b.rows, b.columns), (160, 90, 5, 5), "the 160 px board is the one for previews");
        assert!((b.interval - 1.0 / 0.2016).abs() < 1e-6);
        assert_eq!(b.sheets.len(), 6);
        assert!(b.sheets[5].contains("/M5.jpg"));
        assert!(info.formats.is_empty(), "storyboards are no playable tracks");

        // only YouTube's image host is fetched; no chapters is fine
        let json = format!(r#"{{"id": "aaaaaaaaaaa", "duration": 10.0, "formats": [{}]}}"#, sb("sb1", 160, 90, 5, 5, 0.5, 1, "evil.example"));
        let info = parse_info_json(&json, 1080).unwrap();
        assert!(info.storyboard.is_none());
        assert!(info.chapters.is_empty());
    }

    #[test]
    fn search_results_parsed() {
        let json = r#"{"_type": "playlist", "entries": [
            {"id": "z-Xl9tGqH14", "ie_key": "Youtube", "title": "Blender Tutorial", "duration": 15550, "channel": "Blender Guru", "view_count": 3262095, "live_status": null},
            {"id": "UC123", "ie_key": "YoutubeTab", "title": "Ein Kanal"},
            {"id": "jNQXAC9IVRw", "ie_key": "Youtube", "title": "Live!", "live_status": "is_live"},
            {"id": "aaaaaaaaaaa", "title": "Ohne Angaben", "duration": null},
            {"id": "bbbbbbbbbbb", "title": "Zu viel"}
        ]}"#;
        let r = parse_search(json, 2);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].id.as_str(), "z-Xl9tGqH14");
        assert_eq!(r[0].title, "Blender Tutorial");
        assert_eq!(r[0].duration, Some(15550.0));
        assert_eq!(r[0].channel.as_deref(), Some("Blender Guru"));
        assert_eq!(r[0].views, Some(3262095));
        assert_eq!(r[1].id.as_str(), "aaaaaaaaaaa");
        assert_eq!(r[1].channel, None);
        assert!(parse_search("kaputt", 5).is_empty());
        let v = serde_json::to_value(&r[0]).unwrap();
        assert_eq!(v["video"], "z-Xl9tGqH14");
    }

    #[test]
    fn available_at_parsed() {
        let mut v: serde_json::Value = serde_json::from_str(&fixture()).unwrap();
        for f in v["formats"].as_array_mut().unwrap() {
            if f["format_id"] == "251" {
                f["available_at"] = serde_json::json!(1797732849);
            }
        }
        let info = parse_info_json(&v.to_string(), 1080).unwrap();
        let f = |id: &str| info.formats.iter().find(|f| f.itag == id).unwrap().clone();
        assert_eq!(f("251").available_at, Some(1797732849));
        assert_eq!(f("140").available_at, None);
    }

    #[test]
    fn max_height_filters() {
        let info = parse_info_json(&fixture(), 144).unwrap();
        let v: BTreeSet<&str> = info.formats.iter().filter(|f| f.kind == TrackKind::Video).map(|f| f.itag.as_str()).collect();
        assert_eq!(v, ["160", "278"].into());
    }

    #[test]
    fn live_rejected() {
        let mut j: serde_json::Value = serde_json::from_str(&fixture()).unwrap();
        j["is_live"] = true.into();
        assert_eq!(parse_info_json(&j.to_string(), 1080).unwrap_err(), YtdlpError::Live);
        let mut j: serde_json::Value = serde_json::from_str(&fixture()).unwrap();
        j["live_status"] = "is_upcoming".into();
        assert_eq!(parse_info_json(&j.to_string(), 1080).unwrap_err(), YtdlpError::Live);
    }

    #[test]
    fn multilang_audio_keeps_preferred() {
        let j = serde_json::json!({
            "id": "jNQXAC9IVRw", "title": "t", "duration": 5.0,
            "formats": [
                {"format_id": "251-0", "ext": "webm", "protocol": "https", "container": "webm_dash", "vcodec": "none", "acodec": "opus", "tbr": 100.0, "language_preference": -1, "url": "https://u/a?expire=10"},
                {"format_id": "251-1", "ext": "webm", "protocol": "https", "container": "webm_dash", "vcodec": "none", "acodec": "opus", "tbr": 100.0, "language_preference": 10, "url": "https://u/b?expire=10"},
                {"format_id": "251-drc", "ext": "webm", "protocol": "https", "container": "webm_dash", "vcodec": "none", "acodec": "opus", "tbr": 100.0, "url": "https://u/c?expire=10"}
            ]
        });
        let info = parse_info_json(&j.to_string(), 1080).unwrap();
        assert_eq!(info.formats.len(), 1);
        assert_eq!(info.formats[0].itag, "251");
        assert_eq!(info.formats[0].url, "https://u/b?expire=10");
    }

    #[test]
    fn progress_lines() {
        assert_eq!(
            parse_progress_line("RTPROG 1024 2048 NA 512.5 3 395"),
            Some(Progress { downloaded: 1024, total: Some(2048), speed: Some(512.5), eta: Some(3), format_id: "395".into() })
        );
        assert_eq!(
            parse_progress_line("RTPROG 10 NA 4000.0 NA NA 251"),
            Some(Progress { downloaded: 10, total: Some(4000), speed: None, eta: None, format_id: "251".into() })
        );
        assert_eq!(parse_progress_line("[download] 5%"), None);
        assert_eq!(parse_progress_line("RTPROG x"), None);
    }

    #[test]
    fn classifies_errors() {
        assert_eq!(
            classify_error("WARNING: x\nERROR: [youtube] abc: Sign in to confirm your age. This video may be inappropriate"),
            YtdlpError::LoginRequired
        );
        assert_eq!(classify_error("ERROR: [youtube] abc: Sign in to confirm you’re not a bot"), YtdlpError::LoginRequired);
        assert!(matches!(
            classify_error("ERROR: [youtube] abc: Video unavailable. This video has been removed by the uploader"),
            YtdlpError::Unavailable(_)
        ));
        assert!(matches!(classify_error("ERROR: [youtube] abc: Private video"), YtdlpError::Unavailable(_)));
        assert_eq!(
            classify_error("WARNING: a\nERROR: something weird happened\n"),
            YtdlpError::Failed("something weird happened".into())
        );
        assert_eq!(classify_error(""), YtdlpError::Failed("unbekannter Fehler".into()));
    }

    #[test]
    fn flat_playlist_skips_private() {
        let j = serde_json::json!({"entries": [
            {"id": "jNQXAC9IVRw", "title": "A", "duration": 19.0},
            {"id": "aaaaaaaaaaa", "title": "[Private video]"},
            {"id": "bad", "title": "B"},
            {"id": "bbbbbbbbbbb", "title": "C"}
        ]});
        let items = parse_flat_playlist(&j.to_string(), 200);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], PlaylistItem { id: VideoId::parse("jNQXAC9IVRw").unwrap(), title: "A".into(), duration: Some(19.0) });
        assert_eq!(items[1].duration, None);
        assert_eq!(parse_flat_playlist(&j.to_string(), 1).len(), 1);
        assert!(parse_flat_playlist("not json", 5).is_empty());
    }

    fn fake(dir: &std::path::Path, body: &str) -> Ytdlp {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("yt-dlp");
        std::fs::write(&p, format!("#!/bin/sh\necho \"$TMPDIR\" > {}/used\nmkdir -p \"$TMPDIR/_MEI1\"\n{body}\n", dir.display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        Ytdlp::new(YtdlpConfig { path: p, js_runtime: "node".into(), cookies: None, extra_args: vec![], tmp_dir: dir.join("tmp") })
    }

    fn used_tmp(dir: &std::path::Path) -> std::path::PathBuf {
        std::fs::read_to_string(dir.join("used")).unwrap().trim().into()
    }

    #[tokio::test]
    async fn each_run_gets_its_own_temp_dir_which_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let y = fake(dir.path(), "echo '{}'");
        assert_eq!(y.run_json(vec![], Duration::from_secs(5)).await.unwrap().trim(), "{}");
        let used = used_tmp(dir.path());
        assert!(used.starts_with(dir.path().join("tmp")), "{}", used.display());
        assert!(!used.exists());
    }

    #[tokio::test]
    async fn a_timed_out_run_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let y = fake(dir.path(), "sleep 5");
        assert!(matches!(y.run_json(vec![], Duration::from_millis(300)).await, Err(YtdlpError::Timeout)));
        let used = used_tmp(dir.path());
        assert!(used.starts_with(dir.path().join("tmp")), "{}", used.display());
        assert!(!used.exists());
    }

    #[tokio::test]
    async fn a_timed_out_run_takes_its_children_along() {
        // the standalone yt-dlp is a starter process with the real Python process as its child
        let dir = tempfile::tempdir().unwrap();
        let y = fake(dir.path(), &format!("sleep 30 &\necho $! > {}/child\nwait", dir.path().display()));
        assert!(matches!(y.run_json(vec![], Duration::from_millis(500)).await, Err(YtdlpError::Timeout)));
        let child = std::fs::read_to_string(dir.path().join("child")).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let alive = std::path::Path::new(&format!("/proc/{}", child.trim())).exists()
            && !std::fs::read_to_string(format!("/proc/{}/stat", child.trim())).unwrap_or_default().contains(") Z ");
        assert!(!alive, "child {} still running", child.trim());
    }

    #[test]
    fn clean_tmp_removes_leftovers_of_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join("tmp");
        std::fs::create_dir_all(tmp.join("run-1/_MEI1")).unwrap();
        clean_tmp(&tmp);
        assert!(!tmp.join("run-1").exists());
    }

    #[test]
    fn args_include_runtime_and_configured_cookies() {
        let y = Ytdlp::new(YtdlpConfig {
            path: "bin/yt-dlp".into(),
            js_runtime: "node".into(),
            cookies: Some("cookies.txt".into()),
            extra_args: vec!["--foo".into()],
            tmp_dir: "data/tmp".into(),
        });
        assert_eq!(
            y.base_args(),
            vec!["--ignore-config", "--no-warnings", "--js-runtimes", "node", "--foo"]
        );
        assert_eq!(y.cookie_args(&YtdlpRun { dir: None, group: None }), vec!["--cookies", "cookies.txt"]);
    }
}
