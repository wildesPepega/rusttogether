mod support;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use rusttogether::app::{AppState, Overrides, build_router};
use rusttogether::config::YtdlpConfig;
use rusttogether::media::download::{DownloadEvent, Downloads};
use rusttogether::media::{MediaService, MediaStatus};
use rusttogether::tokens::MediaClaims;
use rusttogether::youtube::VideoId;
use rusttogether::youtube::ytdlp::Ytdlp;
use support::*;
use tokio::sync::mpsc;
use tower::ServiceExt;

const SIZE: usize = 64 * 1024;

/// Writes padded fixture files and a fake yt-dlp script that "downloads" them.
fn fake_ytdlp(dir: &Path, sleep: Option<u32>) -> PathBuf {
    let fix = dir.join("fix");
    std::fs::create_dir_all(&fix).unwrap();
    std::fs::write(fix.join("395.bin"), fake_file("395", SIZE)).unwrap();
    std::fs::write(fix.join("251.bin"), fake_file("251", SIZE)).unwrap();
    let sleep_line = sleep.map(|s| format!("sleep {s}\n")).unwrap_or_default();
    let script = format!(
        r#"#!/bin/sh
out=""
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift;;
  esac
  shift
done
dir=$(dirname "$out")
mkdir -p "$dir"
# like the PyInstaller build: unpacks itself into $TMPDIR
echo "$TMPDIR" > "{fix}/tmpdir"
mkdir -p "$TMPDIR/_MEI1" && echo x > "$TMPDIR/_MEI1/lib.so"
echo "RTPROG 1000 {SIZE} NA 100.0 5 395"
{sleep_line}cp "{fix}/395.bin" "$dir/395.mp4"
echo "RTPROG {SIZE} {SIZE} NA 100.0 0 395"
echo "RTFILE 395|mp4|av01.0.00M.08|none|256|144|90.5|19|$dir/395.mp4"
echo "RTPROG {SIZE} {SIZE} NA 100.0 0 251"
cp "{fix}/251.bin" "$dir/251.webm"
echo "RTFILE 251|webm|none|opus|NA|NA|100.1|19|$dir/251.webm"
exit 0
"#,
        fix = fix.display()
    );
    let p = dir.join(if sleep.is_some() { "yt-dlp-slow" } else { "yt-dlp" });
    std::fs::write(&p, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p
}

fn downloads(dir: &Path, ytdlp: PathBuf) -> Arc<Downloads> {
    let y = Ytdlp::new(YtdlpConfig { path: ytdlp, js_runtime: "node".into(), cookies: None, extra_args: vec![], tmp_dir: dir.join("tmp") });
    Downloads::new(y, "ffmpeg".into(), dir.join("downloads"), 1080, None)
}

async fn collect(mut rx: mpsc::UnboundedReceiver<DownloadEvent>) -> Vec<DownloadEvent> {
    let mut out = Vec::new();
    while let Some(e) = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap() {
        let end = matches!(e, DownloadEvent::Done(_) | DownloadEvent::Failed(_));
        out.push(e);
        if end {
            break;
        }
    }
    out
}

fn vid() -> VideoId {
    VideoId::parse(FIXTURE_ID).unwrap()
}

#[tokio::test]
async fn download_reports_progress_and_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let d = downloads(dir.path(), fake_ytdlp(dir.path(), None));
    let (tx, rx) = mpsc::unbounded_channel();
    d.start(&vid(), tx).unwrap();
    let ev = collect(rx).await;
    let percents: Vec<f32> = ev
        .iter()
        .filter_map(|e| match e {
            DownloadEvent::Progress { percent, .. } => Some(*percent),
            _ => None,
        })
        .collect();
    assert!(!percents.is_empty());
    assert!(percents.iter().all(|p| *p > 0.0 && *p <= 100.0));
    assert!(percents.windows(2).all(|w| w[0] <= w[1]), "{percents:?}");
    let DownloadEvent::Done(tracks) = ev.last().unwrap() else { panic!("{:?}", ev.last()) };
    assert_eq!(tracks.len(), 2);
    let v = tracks.iter().find(|t| t.fmt.itag == "395").unwrap();
    assert_eq!((v.index.init, v.index.index), ((0, 699), (700, 767)));
    assert_eq!(v.fmt.mime, "video/mp4");
    let a = tracks.iter().find(|t| t.fmt.itag == "251").unwrap();
    assert_eq!((a.index.init, a.index.index), ((0, 258), (259, 292)));
    assert_eq!(a.fmt.mime, "audio/webm");
    assert_eq!(a.fmt.family, "opus");
    assert!(d.local(&vid()).is_some());
}

#[tokio::test]
async fn download_restored_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let d = downloads(dir.path(), fake_ytdlp(dir.path(), None));
    let (tx, rx) = mpsc::unbounded_channel();
    d.start(&vid(), tx).unwrap();
    collect(rx).await;
    let d2 = downloads(dir.path(), fake_ytdlp(dir.path(), None));
    assert!(d2.local(&vid()).is_none());
    d2.scan_existing().await;
    let local = d2.local(&vid()).unwrap();
    assert_eq!(local.tracks.len(), 2);
    assert_eq!(local.duration, 19.0);
}

#[tokio::test]
async fn jellyfin_videos_are_not_downloaded() {
    let dir = tempfile::tempdir().unwrap();
    let d = downloads(dir.path(), fake_ytdlp(dir.path(), None));
    let (tx, _rx) = mpsc::unbounded_channel();
    let jf = VideoId::parse("jf-0123456789abcdef0123456789abcdef").unwrap();
    assert_eq!(d.start(&jf, tx).unwrap_err(), "Jellyfin-Videos werden nicht heruntergeladen");
    assert!(!dir.path().join("fix").join("tmpdir").exists(), "yt-dlp must not run");
}

#[tokio::test]
async fn cancel_removes_dir() {
    let dir = tempfile::tempdir().unwrap();
    let d = downloads(dir.path(), fake_ytdlp(dir.path(), Some(10)));
    let (tx, rx) = mpsc::unbounded_channel();
    d.start(&vid(), tx).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    d.cancel(&vid());
    let ev = collect(rx).await;
    assert!(matches!(ev.last(), Some(DownloadEvent::Failed(r)) if r == "Abgebrochen"), "{:?}", ev.last());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!dir.path().join("downloads").join(FIXTURE_ID).exists());
    assert!(d.local(&vid()).is_none());
    assert_tmp_cleaned(dir.path());
}

#[tokio::test]
async fn only_so_many_downloads_at_once() {
    use rusttogether::limits::{COUNT, Limit, Limits};
    let dir = tempfile::tempdir().unwrap();
    let limits = Arc::new(Limits::new([None; COUNT]));
    limits.set(Limit::Downloads, 1);
    let y = Ytdlp::new(YtdlpConfig {
        path: fake_ytdlp(dir.path(), Some(10)),
        js_runtime: "node".into(),
        cookies: None,
        extra_args: vec![],
        tmp_dir: dir.path().join("tmp"),
    })
    .with_limits(limits);
    let d = Downloads::new(y, "ffmpeg".into(), dir.path().join("downloads"), 1080, None);
    let other = VideoId::parse("aaaaaaaaaaa").unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    d.start(&vid(), tx.clone()).unwrap();
    d.start(&vid(), tx.clone()).unwrap(); // the same one: already running
    assert_eq!(d.start(&other, tx.clone()).unwrap_err(), "Es laufen schon genug Downloads. Versuch es später nochmal.");
    tokio::time::sleep(Duration::from_millis(300)).await;
    d.cancel(&vid());
    assert!(d.start(&vid(), tx.clone()).is_err(), "still cleaning up");
    collect(rx).await;
    d.start(&other, tx).unwrap();
    d.cancel(&other);
}

/// yt-dlp ran with its own temp dir below `tmp/` (not /tmp, a small tmpfs on Pterodactyl) and that dir is gone.
fn assert_tmp_cleaned(dir: &Path) {
    let used = std::fs::read_to_string(dir.join("fix").join("tmpdir")).unwrap();
    let used = Path::new(used.trim());
    assert!(used.starts_with(dir.join("tmp")), "{}", used.display());
    assert!(!used.exists(), "{} still exists", used.display());
}

#[tokio::test]
async fn second_start_is_noop() {
    let dir = tempfile::tempdir().unwrap();
    let d = downloads(dir.path(), fake_ytdlp(dir.path(), Some(1)));
    let (tx, rx) = mpsc::unbounded_channel();
    d.start(&vid(), tx.clone()).unwrap();
    d.start(&vid(), tx).unwrap();
    let ev = collect(rx).await;
    assert!(matches!(ev.last(), Some(DownloadEvent::Done(_))));
}

#[tokio::test]
async fn remux_when_index_missing() {
    if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
        eprintln!("ffmpeg fehlt, Test übersprungen");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let ts = dir.path().join("in.ts");
    let st = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=d=2:s=320x240", "-c:v", "libx264", "-f", "mpegts"])
        .arg(&ts)
        .status()
        .unwrap();
    assert!(st.success());
    let file = rusttogether::media::download::RtFile {
        format_id: "137".into(),
        ext: "ts".into(),
        vcodec: Some("avc1.64001f".into()),
        acodec: None,
        width: Some(320),
        height: Some(240),
        tbr: Some(100.0),
        duration: Some(2.0),
        path: ts,
    };
    let t = rusttogether::media::download::finalize_file(Path::new("ffmpeg"), file).await.unwrap();
    assert_eq!(t.fmt.mime, "video/mp4");
    assert!(t.path.extension().unwrap() == "mp4");
    assert!(t.index.index.0 > t.index.init.1);
}

#[tokio::test]
async fn manager_serves_downloaded_video() {
    let dir = tempfile::tempdir().unwrap();
    let files = fixture_files();
    let (addr, _stats) = fake_upstream(files.clone()).await;
    let mut r = FakeResolver::new(addr, &files);
    r.hls_only = true;
    let script = fake_ytdlp(dir.path(), None);
    let cfg = Arc::new(test_config(dir.path(), &[("RT_YTDLP", script.to_str().unwrap())]));
    let state = AppState::new(cfg, support::ready_db(), Overrides { resolver: Some(Arc::new(r)), ..Default::default() })
        .await
        .unwrap();
    state.access.set_room(1, HashSet::from([vid()]));
    let mut sub = state.media.subscribe();
    assert!(matches!(state.media.prepare(&vid()).await, MediaStatus::NotStreamable { .. }));
    state.media.start_download(&vid()).await.unwrap();
    let mut saw_progress = false;
    loop {
        let (v, s) = tokio::time::timeout(Duration::from_secs(10), sub.recv()).await.unwrap().unwrap();
        assert_eq!(v, vid());
        match s {
            MediaStatus::Downloading { .. } => saw_progress = true,
            MediaStatus::Downloaded => break,
            MediaStatus::NotStreamable { .. } | MediaStatus::Resolving => {}
            other => panic!("{other:?}"),
        }
    }
    assert!(saw_progress);
    assert_eq!(state.media.prepare(&vid()).await, MediaStatus::Downloaded);
    let t = state.tokens.sign(&MediaClaims { room: 1, sid: "s".into(), exp: rusttogether::util::now_unix() + 60 });
    let resp = build_router(state.clone())
        .oneshot(Request::builder().uri(format!("/media/{FIXTURE_ID}/manifest.mpd?t={t}&v=av01&a=opus")).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let m = String::from_utf8(resp.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(m.contains("indexRange=\"700-767\"") && m.contains("indexRange=\"259-292\""), "{m}");
    assert!(m.contains("PT19.000S"));
    let resp = build_router(state.clone())
        .oneshot(
            Request::builder()
                .uri(format!("/media/{FIXTURE_ID}/251?t={t}"))
                .header("range", "bytes=100-199")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(resp.headers()["content-range"], format!("bytes 100-199/{SIZE}"));
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body.to_vec(), fake_file("251", SIZE)[100..200].to_vec());
}

#[tokio::test]
async fn unused_download_expires() {
    let dir = tempfile::tempdir().unwrap();
    let files = fixture_files();
    let (addr, _stats) = fake_upstream(files.clone()).await;
    let mut r = FakeResolver::new(addr, &files);
    r.hls_only = true;
    let script = fake_ytdlp(dir.path(), None);
    let cfg = Arc::new(test_config(dir.path(), &[("RT_YTDLP", script.to_str().unwrap())]));
    let state = AppState::new(cfg, support::ready_db(), Overrides { resolver: Some(Arc::new(r)), ..Default::default() })
        .await
        .unwrap();
    state.access.set_room(1, HashSet::from([vid()]));
    let mut sub = state.media.subscribe();
    assert!(matches!(state.media.prepare(&vid()).await, MediaStatus::NotStreamable { .. }));
    state.media.start_download(&vid()).await.unwrap();
    loop {
        let (_, s) = tokio::time::timeout(Duration::from_secs(10), sub.recv()).await.unwrap().unwrap();
        if s == MediaStatus::Downloaded {
            break;
        }
    }
    let vdir = dir.path().join("cache").join("downloads").join(FIXTURE_ID);
    assert!(vdir.exists(), "{}", vdir.display());
    let now = rusttogether::util::now_unix();
    // reading the download counts as use
    state.media.range(&vid(), "251", 0, Some(9)).await.unwrap();
    state.media.sweep_at(3600, now + 3500);
    assert!(vdir.exists());
    assert_eq!(state.media.status(&vid()), MediaStatus::Downloaded);
    state.media.sweep_at(3600, now + 7300);
    assert!(!vdir.exists());
    assert!(matches!(state.media.status(&vid()), MediaStatus::NotStreamable { .. }));
    let (v, s) = tokio::time::timeout(Duration::from_secs(2), sub.recv()).await.unwrap().unwrap();
    assert_eq!(v, vid());
    assert!(matches!(s, MediaStatus::NotStreamable { .. }), "{s:?}");
}

/// Lookup and download both get the stored cookies in a file of their own, which is gone afterwards.
#[tokio::test]
async fn cookies_from_the_admin_page_reach_ytdlp() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("seen");
    let script = dir.path().join("yt-dlp");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
while [ $# -gt 0 ]; do
  if [ "$1" = --cookies ]; then
    echo "$2 $(stat -c %a "$2") $(cat "$2")" >> "{0}"
    echo overwritten > "$2"
  fi
  shift
done
exit 1
"#,
            seen.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let cfg = test_config(dir.path(), &[]);
    let live = Arc::new(rusttogether::settings::LiveSettings::load(&cfg, &ready_db()).await.unwrap());
    let configured = dir.path().join("configured.txt");
    std::fs::write(&configured, "from-config").unwrap();
    let y = Ytdlp::new(YtdlpConfig {
        path: script,
        js_runtime: "node".into(),
        cookies: Some(configured),
        extra_args: vec![],
        tmp_dir: dir.path().join("tmp"),
    })
    .with_live(live.clone());
    let d = Downloads::new(y.clone(), "ffmpeg".into(), dir.path().join("downloads"), 1080, None);
    let id = VideoId::parse("jNQXAC9IVRw").unwrap();

    live.set_youtube_cookies(Some("from-admin".into()));
    let _ = y.resolve(&id, 1080).await;
    let (tx, rx) = mpsc::unbounded_channel();
    d.start(&id, tx).unwrap();
    collect(rx).await;
    live.set_youtube_cookies(None);
    let _ = y.resolve(&id, 1080).await;

    let seen = std::fs::read_to_string(seen).unwrap();
    let runs: Vec<Vec<&str>> = seen.lines().map(|l| l.split(' ').collect()).collect();
    assert_eq!(runs.len(), 3, "{seen}");
    assert_ne!(runs[0][0], runs[1][0]);
    for r in &runs[..2] {
        assert_eq!(r[1..], ["600", "from-admin"]);
        assert!(!Path::new(r[0]).exists(), "{} was left behind", r[0]);
    }
    assert_eq!(runs[2][2], "from-config");
}
