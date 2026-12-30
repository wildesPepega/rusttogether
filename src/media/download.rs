use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use super::cache::ChunkCache;
use super::probe::{IndexInfo, probe_with};
use crate::limits::Limit;
use crate::youtube::VideoId;
use crate::youtube::ytdlp::{PROGRESS_TEMPLATE, StreamFormat, TrackKind, Ytdlp, audio_family, classify_error, parse_progress_line, video_family};

pub const RTFILE_TEMPLATE: &str =
    "after_move:RTFILE %(format_id)s|%(ext)s|%(vcodec)s|%(acodec)s|%(width)s|%(height)s|%(tbr)s|%(duration)s|%(filepath)s";
pub const CANCELLED: &str = "Abgebrochen";

#[derive(Debug, Clone)]
pub struct LocalTrack {
    pub fmt: StreamFormat,
    pub path: PathBuf,
    pub index: IndexInfo,
}

#[derive(Debug, Clone)]
pub struct LocalVideo {
    pub duration: f64,
    pub tracks: Vec<LocalTrack>,
}

#[derive(Debug, Clone)]
pub enum DownloadEvent {
    Progress { percent: f32, speed: Option<f64>, eta: Option<u64> },
    Done(Vec<LocalTrack>),
    Failed(String),
}

/// One `RTFILE` line printed by yt-dlp after a format finished downloading.
#[derive(Debug, Clone, PartialEq)]
pub struct RtFile {
    pub format_id: String,
    pub ext: String,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub tbr: Option<f64>,
    pub duration: Option<f64>,
    pub path: PathBuf,
}

fn na<T: std::str::FromStr>(s: &str) -> Option<T> {
    if s == "NA" || s == "none" || s.is_empty() { None } else { s.parse().ok() }
}

pub fn parse_rtfile_line(line: &str) -> Option<RtFile> {
    let rest = line.trim().strip_prefix("RTFILE ")?;
    let parts: Vec<&str> = rest.splitn(9, '|').collect();
    if parts.len() != 9 {
        return None;
    }
    Some(RtFile {
        format_id: parts[0].to_string(),
        ext: parts[1].to_string(),
        vcodec: na(parts[2]),
        acodec: na(parts[3]),
        width: na(parts[4]),
        height: na(parts[5]),
        tbr: na(parts[6]),
        duration: na(parts[7]),
        path: PathBuf::from(parts[8]),
    })
}

/// Serialized form of a downloaded video (`tracks.json`).
#[derive(Serialize, Deserialize)]
struct Stored {
    duration: f64,
    tracks: Vec<StoredTrack>,
}

#[derive(Serialize, Deserialize)]
struct StoredTrack {
    itag: String,
    video: bool,
    mime: String,
    codecs: String,
    family: String,
    width: Option<u32>,
    height: Option<u32>,
    bandwidth: u64,
    file: String,
    index: IndexInfo,
}

fn static_mime(video: bool, webm: bool) -> &'static str {
    match (video, webm) {
        (true, true) => "video/webm",
        (true, false) => "video/mp4",
        (false, true) => "audio/webm",
        (false, false) => "audio/mp4",
    }
}

fn static_family(f: &str) -> Option<&'static str> {
    ["av01", "vp09", "avc1", "opus", "mp4a"].into_iter().find(|x| *x == f)
}

fn track_to_stored(t: &LocalTrack) -> StoredTrack {
    StoredTrack {
        itag: t.fmt.itag.clone(),
        video: t.fmt.kind == TrackKind::Video,
        mime: t.fmt.mime.to_string(),
        codecs: t.fmt.codecs.clone(),
        family: t.fmt.family.to_string(),
        width: t.fmt.width,
        height: t.fmt.height,
        bandwidth: t.fmt.bandwidth,
        file: t.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
        index: t.index,
    }
}

fn stored_to_track(dir: &Path, s: StoredTrack) -> Option<LocalTrack> {
    let path = dir.join(&s.file);
    let size = std::fs::metadata(&path).ok()?.len();
    Some(LocalTrack {
        fmt: StreamFormat {
            itag: s.itag,
            kind: if s.video { TrackKind::Video } else { TrackKind::Audio },
            mime: static_mime(s.video, s.mime.ends_with("webm")),
            codecs: s.codecs,
            family: static_family(&s.family)?,
            width: s.width,
            height: s.height,
            fps: None,
            bandwidth: s.bandwidth,
            filesize: Some(size),
            url: String::new(),
            headers: Vec::new(),
            available_at: None,
        },
        path,
        index: s.index,
    })
}

async fn probe_file(path: &Path, webm: bool) -> anyhow::Result<IndexInfo> {
    probe_with(webm, |off, len| {
        let path = path.to_path_buf();
        async move {
            let mut f = tokio::fs::File::open(&path).await?;
            f.seek(std::io::SeekFrom::Start(off)).await?;
            let mut buf = Vec::with_capacity(len as usize);
            f.take(len).read_to_end(&mut buf).await?;
            Ok(bytes::Bytes::from(buf))
        }
    })
    .await
}

/// Remuxes (no re-encode) into a fragmented MP4 with a global `sidx` at the start.
pub async fn remux_to_fmp4(ffmpeg: &Path, input: &Path, output: &Path) -> anyhow::Result<()> {
    let out = tokio::process::Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-i"])
        .arg(input)
        .args(["-map", "0", "-c", "copy", "-f", "mp4", "-movflags", "frag_keyframe+empty_moov+default_base_moof+global_sidx"])
        .arg(output)
        .stdin(std::process::Stdio::null())
        .output()
        .await?;
    anyhow::ensure!(out.status.success(), "ffmpeg: {}", String::from_utf8_lossy(&out.stderr).trim());
    Ok(())
}

/// Probes a downloaded file (remuxing it first if it has no usable index) and describes it as a track.
pub async fn finalize_file(ffmpeg: &Path, f: RtFile) -> anyhow::Result<LocalTrack> {
    let (video, codecs, family) = match (&f.vcodec, &f.acodec) {
        (Some(v), None) => (true, v.clone(), video_family(v)),
        (None, Some(a)) => (false, a.clone(), audio_family(a)),
        _ => anyhow::bail!("Datei {} hat keine einzelne Spur", f.format_id),
    };
    let family = family.ok_or_else(|| anyhow::anyhow!("Codec {codecs} wird nicht unterstützt"))?;
    let ext = f.ext.to_ascii_lowercase();
    let webm = ext == "webm";
    let direct = if matches!(ext.as_str(), "mp4" | "m4a" | "webm") { probe_file(&f.path, webm).await.ok() } else { None };
    let (path, index, mime, codecs) = match direct {
        Some(i) => (f.path.clone(), i, static_mime(video, webm), codecs),
        None => {
            let out = f.path.with_file_name(format!("{}.remux.mp4", f.format_id));
            remux_to_fmp4(ffmpeg, &f.path, &out).await?;
            let index = probe_file(&out, false).await?;
            let _ = tokio::fs::remove_file(&f.path).await;
            let codecs = if family == "vp09" && !codecs.starts_with("vp09") { "vp09.00.50.08".to_string() } else { codecs };
            (out, index, static_mime(video, false), codecs)
        }
    };
    let size = tokio::fs::metadata(&path).await?.len();
    let itag = f.format_id.split('-').next().unwrap_or(&f.format_id).to_string();
    Ok(LocalTrack {
        fmt: StreamFormat {
            itag,
            kind: if video { TrackKind::Video } else { TrackKind::Audio },
            mime,
            codecs,
            family,
            width: f.width,
            height: f.height,
            fps: None,
            bandwidth: (f.tbr.unwrap_or(0.0) * 1000.0).round() as u64,
            filesize: Some(size),
            url: String::new(),
            headers: Vec::new(),
            available_at: None,
        },
        path,
        index,
    })
}

fn dir_size(p: &Path) -> u64 {
    std::fs::read_dir(p)
        .map(|rd| rd.filter_map(|e| e.ok()).filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum())
        .unwrap_or(0)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Downloads {
    ytdlp: Ytdlp,
    ffmpeg: PathBuf,
    dir: PathBuf,
    max_height: u32,
    cache: Option<Arc<ChunkCache>>,
    /// `None` while a cancelled download still cleans up.
    running: Mutex<HashMap<VideoId, Option<oneshot::Sender<()>>>>,
    done: Mutex<HashMap<VideoId, LocalVideo>>,
}

impl Downloads {
    pub fn new(ytdlp: Ytdlp, ffmpeg: PathBuf, dir: PathBuf, max_height: u32, cache: Option<Arc<ChunkCache>>) -> Arc<Self> {
        Arc::new(Downloads {
            ytdlp,
            ffmpeg,
            dir,
            max_height,
            cache,
            running: Mutex::new(HashMap::new()),
            done: Mutex::new(HashMap::new()),
        })
    }

    pub fn format_selector(&self) -> String {
        let h = self.max_height;
        format!(
            "bv[vcodec^=avc1][height<={h}]/bv[height<={h}],bv[vcodec~='^(vp0?9|av01)'][height<={h}]/bv[height<={h}],ba[acodec=opus]/ba,ba[acodec^=mp4a]/ba"
        )
    }

    /// The finished download, if all its files still exist.
    pub fn local(&self, id: &VideoId) -> Option<LocalVideo> {
        let mut done = lock(&self.done);
        let v = done.get(id)?;
        if v.tracks.iter().all(|t| t.path.exists()) {
            Some(v.clone())
        } else {
            done.remove(id);
            None
        }
    }

    pub fn is_running(&self, id: &VideoId) -> bool {
        lock(&self.running).contains_key(id)
    }

    /// Restores finished downloads from `tracks.json` files after a restart.
    pub async fn scan_existing(&self) {
        let Ok(mut rd) = tokio::fs::read_dir(&self.dir).await else { return };
        while let Ok(Some(e)) = rd.next_entry().await {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(id) = VideoId::parse(&name) else { continue };
            let vdir = e.path();
            let Ok(json) = tokio::fs::read_to_string(vdir.join("tracks.json")).await else {
                let _ = tokio::fs::remove_dir_all(&vdir).await; // unfinished download
                continue;
            };
            let Ok(stored) = serde_json::from_str::<Stored>(&json) else { continue };
            let tracks: Vec<LocalTrack> = stored.tracks.into_iter().filter_map(|s| stored_to_track(&vdir, s)).collect();
            if tracks.is_empty() {
                continue;
            }
            if let Some(c) = &self.cache {
                c.register_external(&id, vdir.clone(), dir_size(&vdir));
            }
            lock(&self.done).insert(id, LocalVideo { duration: stored.duration, tracks });
        }
    }

    /// Starts a download unless one is already running for this video.
    pub fn start(self: &Arc<Self>, id: &VideoId, on: mpsc::UnboundedSender<DownloadEvent>) -> Result<(), String> {
        if !id.is_youtube() {
            return Err("Jellyfin-Videos werden nicht heruntergeladen".into());
        }
        if let Some(v) = self.local(id) {
            let _ = on.send(DownloadEvent::Done(v.tracks));
            return Ok(());
        }
        let cancel_rx = {
            let mut running = lock(&self.running);
            match running.get(id) {
                Some(Some(_)) => return Ok(()),
                Some(None) => return Err("Der Download wird gerade abgebrochen. Versuch es gleich nochmal.".into()),
                None => {}
            }
            let max = self.ytdlp.limits.as_ref().map_or(usize::MAX, |l| l.get(Limit::Downloads) as usize);
            if running.len() >= max {
                return Err("Es laufen schon genug Downloads. Versuch es später nochmal.".into());
            }
            let (tx, rx) = oneshot::channel();
            running.insert(id.clone(), Some(tx));
            rx
        };
        let me = self.clone();
        let vid = id.clone();
        tokio::spawn(async move {
            let vdir = me.dir.join(vid.as_str());
            let res = me.run(&vid, &vdir, &on, cancel_rx).await;
            if res.is_err() {
                let _ = tokio::fs::remove_dir_all(&vdir).await;
            }
            // only now may the same video start again in this folder
            lock(&me.running).remove(&vid);
            match res {
                Ok(v) => {
                    let _ = on.send(DownloadEvent::Done(v.tracks));
                }
                Err(e) => {
                    let _ = on.send(DownloadEvent::Failed(e));
                }
            }
        });
        Ok(())
    }

    pub fn cancel(&self, id: &VideoId) {
        if let Some(tx) = lock(&self.running).get_mut(id).and_then(Option::take) {
            let _ = tx.send(());
        }
    }

    async fn run(
        &self,
        id: &VideoId,
        vdir: &Path,
        on: &mpsc::UnboundedSender<DownloadEvent>,
        mut cancel: oneshot::Receiver<()>,
    ) -> Result<LocalVideo, String> {
        let _ = tokio::fs::remove_dir_all(vdir).await;
        tokio::fs::create_dir_all(vdir).await.map_err(|e| e.to_string())?;
        let mut args = self.ytdlp.base_args();
        args.extend([
            "--newline".into(),
            "--progress".into(),
            "--no-simulate".into(),
            "--no-playlist".into(),
            "--progress-template".into(),
            PROGRESS_TEMPLATE.into(),
            "--print".into(),
            RTFILE_TEMPLATE.into(),
            "-f".into(),
            self.format_selector(),
            "-o".into(),
            vdir.join("%(format_id)s.%(ext)s").to_string_lossy().into_owned(),
            id.watch_url(),
        ]);
        let (mut cmd, mut run) = self.ytdlp.command();
        let mut child = cmd
            .args(self.ytdlp.cookie_args(&run))
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("yt-dlp konnte nicht gestartet werden: {e}"))?;
        run.started(&child);
        let stderr = child.stderr.take().expect("piped");
        let err_task = tokio::spawn(async move {
            let mut s = String::new();
            let _ = BufReader::new(stderr).read_to_string(&mut s).await;
            s
        });
        let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
        const PARTS: f32 = 4.0;
        let mut fractions: Vec<(String, f32)> = Vec::new();
        let mut last_percent = 0.0f32;
        let mut files: Vec<RtFile> = Vec::new();
        loop {
            tokio::select! {
                _ = &mut cancel => {
                    let _ = child.kill().await;
                    return Err(CANCELLED.into());
                }
                line = lines.next_line() => match line {
                    Ok(Some(l)) => {
                        if let Some(p) = parse_progress_line(&l) {
                            let frac = p.total.filter(|t| *t > 0).map(|t| (p.downloaded as f32 / t as f32).min(1.0)).unwrap_or(0.0);
                            match fractions.iter_mut().find(|(f, _)| *f == p.format_id) {
                                Some(slot) => slot.1 = slot.1.max(frac),
                                None => fractions.push((p.format_id.clone(), frac)),
                            }
                            let parts = PARTS.max(fractions.len() as f32);
                            let percent = (fractions.iter().map(|(_, f)| f).sum::<f32>() / parts * 100.0).clamp(0.1, 100.0);
                            if percent >= last_percent + 0.5 || (percent > last_percent && percent >= 100.0) {
                                last_percent = percent;
                                let _ = on.send(DownloadEvent::Progress { percent, speed: p.speed, eta: p.eta });
                            }
                        } else if let Some(f) = parse_rtfile_line(&l)
                            && !files.iter().any(|x| x.format_id == f.format_id) {
                                files.push(f);
                            }
                    }
                    Ok(None) | Err(_) => break,
                },
            }
        }
        let status = tokio::select! {
            _ = &mut cancel => {
                let _ = child.kill().await;
                return Err(CANCELLED.into());
            }
            s = child.wait() => s.map_err(|e| e.to_string())?,
        };
        run.finished();
        let stderr = err_task.await.unwrap_or_default();
        if !status.success() {
            return Err(classify_error(&stderr).to_string());
        }
        let mut tracks = Vec::new();
        let mut duration = 0.0f64;
        for f in files {
            duration = duration.max(f.duration.unwrap_or(0.0));
            match finalize_file(&self.ffmpeg, f.clone()).await {
                Ok(t) => tracks.push(t),
                Err(e) => tracing::warn!(video = %id, format = %f.format_id, "Datei unbrauchbar: {e:#}"),
            }
        }
        let has = |k: TrackKind| tracks.iter().any(|t| t.fmt.kind == k);
        if !has(TrackKind::Video) || !has(TrackKind::Audio) {
            return Err("Download unvollständig (Bild oder Ton fehlt)".into());
        }
        if last_percent < 100.0 {
            let _ = on.send(DownloadEvent::Progress { percent: 100.0, speed: None, eta: Some(0) });
        }
        let stored = Stored { duration, tracks: tracks.iter().map(track_to_stored).collect() };
        let json = serde_json::to_string(&stored).map_err(|e| e.to_string())?;
        tokio::fs::write(vdir.join("tracks.json"), json).await.map_err(|e| e.to_string())?;
        if let Some(c) = &self.cache {
            c.register_external(id, vdir.to_path_buf(), dir_size(vdir));
        }
        let v = LocalVideo { duration, tracks };
        lock(&self.done).insert(id.clone(), v.clone());
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtfile_lines() {
        let f = parse_rtfile_line("RTFILE 251|webm|none|opus|NA|NA|100.1|19|/x/a b|c.webm").unwrap();
        assert_eq!(f.format_id, "251");
        assert_eq!(f.vcodec, None);
        assert_eq!(f.acodec.as_deref(), Some("opus"));
        assert_eq!(f.duration, Some(19.0));
        assert_eq!(f.path, PathBuf::from("/x/a b|c.webm"));
        assert!(parse_rtfile_line("RTPROG 1 2").is_none());
    }
}
