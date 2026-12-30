mod support;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use rusttogether::app::{AppState, Overrides};
use rusttogether::db::q;
use rusttogether::media::{MediaService, MediaStatus, VideoMeta};
use rusttogether::room::actor::JoinInfo;
use rusttogether::room::protocol::{ClientMsg, ServerMsg};
use rusttogether::sponsorblock::{SegAction, Segment, SegmentSource};
use rusttogether::youtube::shorts::ShortsTopic;
use rusttogether::youtube::{VideoId, YtRef};
use serde_json::{Value, json};
use support::*;
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::tungstenite::Message;

struct FakeMedia {
    tx: broadcast::Sender<(VideoId, MediaStatus)>,
    prepares: AtomicUsize,
}

#[async_trait]
impl MediaService for FakeMedia {
    async fn lookup(&self, r: &YtRef) -> Result<Vec<VideoMeta>, String> {
        match r {
            YtRef::Video(id) => Ok(vec![VideoMeta { id: id.clone(), title: format!("Video {id}"), duration: 100.0 }]),
            YtRef::Playlist(_) => Ok(vec![
                VideoMeta { id: VideoId::parse("aaaaaaaaaaa").unwrap(), title: "A".into(), duration: 100.0 },
                VideoMeta { id: VideoId::parse("bbbbbbbbbbb").unwrap(), title: "B".into(), duration: 100.0 },
            ]),
        }
    }
    async fn shorts(&self, topic: &ShortsTopic, start: usize, count: usize) -> Result<Vec<VideoMeta>, String> {
        match topic.to_string().as_str() {
            "#leer" => Ok(Vec::new()),
            "#fehler" => Err("kaputt".into()),
            "#defekt" => Ok((1..=count).map(|i| short(&format!("defekt{i:05}"))).collect()),
            "#zwei" => Ok(["defekt00001", "short000001", "short000002"].map(short).into()),
            _ => Ok((start..start + count).map(|i| short(&format!("short{i:06}"))).collect()),
        }
    }
    async fn prepare(&self, id: &VideoId) -> MediaStatus {
        self.prepares.fetch_add(1, Ordering::SeqCst);
        self.status(id)
    }
    fn status(&self, id: &VideoId) -> MediaStatus {
        if id.as_str().starts_with("defekt") {
            return MediaStatus::Failed { reason: "kaputt".into() };
        }
        MediaStatus::Streamable
    }
    fn subscribe(&self) -> broadcast::Receiver<(VideoId, MediaStatus)> {
        self.tx.subscribe()
    }
    async fn start_download(&self, _id: &VideoId) -> Result<(), String> {
        Ok(())
    }
    fn cancel_download(&self, _id: &VideoId) {}
}

fn short(id: &str) -> VideoMeta {
    VideoMeta { id: VideoId::parse(id).unwrap(), title: format!("Titel {id}"), duration: 0.0 }
}

struct FakeSegments;

#[async_trait]
impl SegmentSource for FakeSegments {
    async fn segments(&self, _id: &VideoId) -> Vec<Segment> {
        vec![
            Segment { uuid: "sp1".into(), category: "sponsor".into(), action: SegAction::Skip, start: 10.0, end: 12.0 },
            Segment { uuid: "in1".into(), category: "intro".into(), action: SegAction::Skip, start: 50.0, end: 55.0 },
        ]
    }
}

struct Env {
    addr: SocketAddr,
    state: AppState,
    room_id: i64,
    token: String,
    _dir: tempfile::TempDir,
}

const OWNER: u64 = 4242;

async fn env() -> Env {
    env_idle(None).await
}

async fn env_idle(ws_idle: Option<Duration>) -> Env {
    env_with(Overrides { ws_idle, ..Default::default() }).await
}

async fn env_with(ov: Overrides) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Arc::new(test_config(dir.path(), &[]));
    let db = support::ready_db();
    let (tx, _) = broadcast::channel(16);
    let state = AppState::new(
        cfg,
        db.clone(),
        Overrides {
            media: Some(Arc::new(FakeMedia { tx, prepares: AtomicUsize::new(0) })),
            segments: Some(Arc::new(FakeSegments)),
            ready_timeout: Some(Duration::from_millis(200)),
            ..ov
        },
    )
    .await
    .unwrap();
    let cats = vec!["sponsor".to_string(), "selfpromo".to_string(), "interaction".to_string()];
    let room = db.call(move |c| q::create_room(c, OWNER, "Kino", "invitetoken123", &cats)).await.unwrap();
    let addr = spawn_app(state.clone()).await;
    Env { addr, state, room_id: room.id, token: room.invite_token, _dir: dir }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    seen: Vec<Value>,
}

impl Client {
    async fn connect(e: &Env, token: &str, name: &str, client_id: &str) -> Client {
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws/{token}", e.addr)).await.unwrap();
        let mut c = Client { ws, seen: Vec::new() };
        c.send(json!({"t": "hello", "name": name, "client_id": client_id, "tab_id": "tab"})).await;
        c
    }
    async fn connect_pw(e: &Env, name: &str, client_id: &str, password: &str) -> Client {
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws/{}", e.addr, e.token)).await.unwrap();
        let mut c = Client { ws, seen: Vec::new() };
        c.send(json!({"t": "hello", "name": name, "client_id": client_id, "tab_id": "tab", "password": password})).await;
        c
    }
    /// Joins with a login cookie from our own page.
    async fn connect_logged_in(e: &Env, name: &str, client_id: &str, cookie: &str) -> Client {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = format!("ws://{}/ws/{}", e.addr, e.token).into_client_request().unwrap();
        req.headers_mut().insert("cookie", cookie.parse().unwrap());
        req.headers_mut().insert("origin", "http://localhost:8080".parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let mut c = Client { ws, seen: Vec::new() };
        c.send(json!({"t": "hello", "name": name, "client_id": client_id, "tab_id": "tab"})).await;
        c
    }
    async fn send(&mut self, v: Value) {
        self.ws.send(Message::Text(v.to_string().into())).await.unwrap();
    }
    /// Next message matching `pred` within `ms`; other messages are recorded in `seen`.
    async fn expect(&mut self, ms: u64, pred: impl Fn(&Value) -> bool) -> Value {
        self.try_expect(ms, pred).await.unwrap_or_else(|| panic!("no matching message; seen: {:#?}", self.seen.iter().rev().take(8).collect::<Vec<_>>()))
    }
    async fn try_expect(&mut self, ms: u64, pred: impl Fn(&Value) -> bool) -> Option<Value> {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
        loop {
            let msg = match tokio::time::timeout_at(deadline, self.ws.next()).await {
                Err(_) => return None,
                Ok(None) => return None,
                Ok(Some(Err(_))) => return None,
                Ok(Some(Ok(m))) => m,
            };
            if let Message::Text(t) = msg {
                let v: Value = serde_json::from_str(&t).unwrap();
                if pred(&v) {
                    return Some(v);
                }
                self.seen.push(v);
            }
        }
    }
    /// Like `expect`, but also accepts a matching message that already arrived earlier.
    async fn seen_or_expect(&mut self, ms: u64, pred: impl Fn(&Value) -> bool) -> Value {
        if let Some(i) = self.seen.iter().position(&pred) {
            return self.seen.remove(i);
        }
        self.expect(ms, pred).await
    }
    async fn welcome(&mut self) -> Value {
        self.expect(2000, |v| v["t"] == "welcome").await
    }
    async fn closed(&mut self, ms: u64) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
        loop {
            match tokio::time::timeout_at(deadline, self.ws.next()).await {
                Err(_) => return false,
                Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => return true,
                Ok(Some(Ok(_))) => {}
            }
        }
    }
}

fn is(t: &'static str) -> impl Fn(&Value) -> bool {
    move |v| v["t"] == t
}

fn playing(v: &Value) -> bool {
    v["t"] == "playback" && v["playback"]["playing"] == true
}

fn pos(v: &Value) -> f64 {
    v["playback"]["position"].as_f64().unwrap()
}

async fn add_and_start(a: &mut Client) {
    a.send(json!({"t": "add", "url": "https://youtu.be/jNQXAC9IVRw"})).await;
    a.expect(2000, |v| v["t"] == "playback" && v["playback"]["video"] == FIXTURE_ID).await;
    a.send(json!({"t": "status", "state": "ready", "video": FIXTURE_ID})).await;
    a.expect(2000, playing).await;
}

#[tokio::test]
async fn join_and_welcome() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    let w = a.welcome().await;
    assert_eq!(w["members"].as_array().unwrap().len(), 1);
    assert_eq!(w["name"], "Anna");
    assert_eq!(w["owner"], false);
    assert_eq!(w["room"]["name"], "Kino");
    let claims = e.state.tokens.verify(w["media_token"].as_str().unwrap(), rusttogether::util::now_unix()).unwrap();
    assert_eq!(claims.room, e.room_id);
    let mut b = Client::connect(&e, &e.token, "anna", "cb").await;
    let wb = b.welcome().await;
    let names: Vec<&str> = wb["members"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["Anna", "anna (2)"]);
    a.expect(2000, |v| v["t"] == "members" && v["members"].as_array().unwrap().len() == 2).await;
    a.expect(2000, |v| v["t"] == "log" && v["line"]["text"].as_str().unwrap().contains("ist beigetreten")).await;
}

#[tokio::test]
async fn chat_and_log_are_separate() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    a.send(json!({"t": "chat", "text": "hallo"})).await;
    let m = a.expect(1000, is("chat")).await;
    assert_eq!(m["line"]["from"], "Anna");
    let mut b = Client::connect(&e, &e.token, "Bob", "cb").await;
    let w = b.welcome().await;
    let chat = w["chat"].as_array().unwrap();
    assert_eq!(chat.len(), 1, "{chat:?}");
    assert_eq!(chat[0]["text"], "hallo");
    let log: Vec<&str> = w["log"].as_array().unwrap().iter().map(|l| l["text"].as_str().unwrap()).collect();
    assert!(log.contains(&"Anna ist beigetreten"), "{log:?}");
    assert!(w["log"].as_array().unwrap().iter().all(|l| l["from"].is_null()));
    let line = a.expect(1000, is("log")).await;
    assert_eq!(line["line"]["text"], "Bob ist beigetreten");
    assert!(a.try_expect(300, |v| v["t"] == "chat").await.is_none(), "system lines must not arrive as chat");
}

#[tokio::test]
async fn unknown_room_404() {
    let e = env().await;
    let err = tokio_tungstenite::connect_async(format!("ws://{}/ws/doesnotexist", e.addr)).await.unwrap_err();
    match err {
        tokio_tungstenite::tungstenite::Error::Http(r) => assert_eq!(r.status(), 404),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn invalid_name_rejected() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "   ", "ca").await;
    let err = a.expect(2000, is("error")).await;
    assert_eq!(err["message"], "Bitte gib einen Namen ein.");
    assert!(a.closed(2000).await);
}

#[tokio::test]
async fn member_status_only_appears_with_a_current_video() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    assert!(a.welcome().await["members"][0]["state"].is_null());
    a.send(json!({"t": "add", "url": FIXTURE_ID})).await;
    assert_eq!(a.expect(2000, is("members")).await["members"][0]["state"], "loading");
    a.send(json!({"t": "status", "state": "ready", "video": FIXTURE_ID})).await;
    assert_eq!(a.expect(2000, is("members")).await["members"][0]["state"], "ready");
    a.send(json!({"t": "next"})).await;
    assert!(a.expect(2000, is("members")).await["members"][0]["state"].is_null());
}

#[tokio::test]
async fn add_and_autostart() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    let mut b = Client::connect(&e, &e.token, "Bob", "cb").await;
    b.welcome().await;
    a.send(json!({"t": "add", "url": "https://youtu.be/jNQXAC9IVRw"})).await;
    let pb = a.expect(2000, |v| v["t"] == "playback" && v["playback"]["video"] == FIXTURE_ID).await;
    assert_eq!(pb["playback"]["playing"], false);
    assert_eq!(pb["current"]["title"], format!("Video {FIXTURE_ID}"));
    a.send(json!({"t": "status", "state": "ready", "video": FIXTURE_ID})).await;
    assert!(a.try_expect(100, playing).await.is_none(), "must wait for Bob");
    b.send(json!({"t": "status", "state": "ready", "video": FIXTURE_ID})).await;
    a.expect(150, playing).await;
    b.expect(500, playing).await;
}

#[tokio::test]
async fn seeking_waits_until_everyone_has_loaded() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    add_and_start(&mut a).await;
    let mut b = Client::connect(&e, &e.token, "Bob", "cb").await;
    b.welcome().await;
    let status = |state: &str| json!({"t": "status", "state": state, "video": FIXTURE_ID});
    a.send(json!({"t": "seek", "pos": 30.0})).await;
    let p = a.expect(1000, |v| v["t"] == "playback" && (pos(v) - 30.0).abs() < 0.01).await;
    assert_eq!(p["playback"]["playing"], false);
    a.send(status("ready")).await;
    // still on its way from before the seek: does not count
    b.send(status("playing")).await;
    assert!(a.try_expect(100, playing).await.is_none(), "must wait for Bob");
    b.send(status("ready")).await;
    let p = a.expect(90, playing).await;
    assert!((pos(&p) - 30.0).abs() < 0.01, "nobody missed anything: {p}");

    // somebody who never answers holds the room only for the usual wait
    a.send(json!({"t": "seek", "pos": 40.0})).await;
    a.expect(1000, |v| v["t"] == "playback" && v["playback"]["playing"] == false).await;
    a.expect(1000, playing).await;
}

#[tokio::test]
async fn ready_timeout_starts_anyway() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    let mut b = Client::connect(&e, &e.token, "Bob", "cb").await;
    b.welcome().await;
    a.send(json!({"t": "add", "url": "jNQXAC9IVRw"})).await;
    a.send(json!({"t": "status", "state": "ready", "video": FIXTURE_ID})).await;
    a.expect(1500, playing).await;
}

#[tokio::test]
async fn anyone_controls() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    add_and_start(&mut a).await;
    let mut b = Client::connect(&e, &e.token, "Bob", "cb").await;
    let wb = b.welcome().await;
    assert_eq!(wb["playback"]["playing"], true);
    b.send(json!({"t": "pause"})).await;
    let p = a.expect(1000, |v| v["t"] == "playback" && v["playback"]["playing"] == false).await;
    assert!(pos(&p) < 2.0);
    b.send(json!({"t": "seek", "pos": 30.0})).await;
    let p = a.expect(1000, |v| v["t"] == "playback" && (pos(v) - 30.0).abs() < 0.01).await;
    assert_eq!(p["playback"]["playing"], false);
    a.expect(1000, |v| v["t"] == "log" && v["line"]["text"] == "Bob hat auf 0:30 gespult").await;
}

#[tokio::test]
async fn sponsor_skip_fires() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    add_and_start(&mut a).await;
    let segs = a.seen_or_expect(1000, is("segments")).await;
    assert_eq!(segs["segments"].as_array().unwrap().len(), 1, "intro is not a default category");
    a.send(json!({"t": "seek", "pos": 9.5})).await;
    let s = a.expect(1500, is("skipped")).await;
    assert_eq!((s["from"].as_f64().unwrap(), s["to"].as_f64().unwrap()), (10.0, 12.0));
    assert_eq!(s["uuid"], "sp1");
    let p = a.expect(500, |v| v["t"] == "playback").await;
    assert!((pos(&p) - 12.0).abs() < 0.2, "{p}");
    // intro (50-55) is never skipped
    a.send(json!({"t": "seek", "pos": 49.8})).await;
    assert!(a.try_expect(800, is("skipped")).await.is_none());
}

#[tokio::test]
async fn manual_seek_into_segment_not_skipped() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    add_and_start(&mut a).await;
    a.seen_or_expect(1000, is("segments")).await;
    a.send(json!({"t": "seek", "pos": 10.5})).await;
    assert!(a.try_expect(1500, is("skipped")).await.is_none());
}

#[tokio::test]
async fn undo_skip() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    add_and_start(&mut a).await;
    a.seen_or_expect(1000, is("segments")).await;
    a.send(json!({"t": "seek", "pos": 9.8})).await;
    a.expect(1500, is("skipped")).await;
    a.send(json!({"t": "undo_skip", "uuid": "sp1"})).await;
    let p = a.expect(1000, |v| v["t"] == "playback" && (pos(v) - 10.0).abs() < 0.05).await;
    assert_eq!(p["playback"]["playing"], true);
    assert!(a.try_expect(1000, is("skipped")).await.is_none());
}

#[tokio::test]
async fn empty_room_pauses() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    add_and_start(&mut a).await;
    a.send(json!({"t": "seek", "pos": 5.0})).await;
    a.expect(1000, |v| v["t"] == "playback" && (pos(v) - 5.0).abs() < 0.01).await;
    a.send(json!({"t": "status", "state": "ready", "video": FIXTURE_ID})).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    a.ws.close(None).await.unwrap();
    drop(a);
    tokio::time::sleep(Duration::from_millis(700)).await;
    let mut c = Client::connect(&e, &e.token, "Carl", "cc").await;
    let w = c.welcome().await;
    assert_eq!(w["playback"]["playing"], false);
    let p = w["playback"]["position"].as_f64().unwrap();
    assert!((5.2..5.8).contains(&p), "{p}");
}

#[tokio::test]
async fn quick_reconnect_of_the_last_viewer_keeps_playing() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    add_and_start(&mut a).await;
    a.send(json!({"t": "seek", "pos": 5.0})).await;
    a.expect(1000, |v| v["t"] == "playback" && (pos(v) - 5.0).abs() < 0.01).await;
    a.ws.close(None).await.unwrap();
    drop(a);
    tokio::time::sleep(Duration::from_millis(500)).await;
    // the same browser comes back (phone switched networks): the room plays on from where it stopped
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    let w = a.welcome().await;
    assert_eq!(w["playback"]["playing"], true);
    let p = w["playback"]["position"].as_f64().unwrap();
    assert!((5.0..5.6).contains(&p), "{p}");
}

/// Joins as the room owner directly through the actor; returns (member id, receiver).
async fn join_owner(e: &Env) -> (rusttogether::room::actor::RoomHandle, u64, mpsc::Receiver<ServerMsg>) {
    let handle = e.state.rooms.handle(e.room_id).await.unwrap();
    let (tx, mut rx) = mpsc::channel::<ServerMsg>(64);
    let info = JoinInfo {
        name: "Paul".into(),
        client_id: "co".into(),
        tab_id: "t".into(),
        discord: Some((OWNER, None)),
        ip: "127.0.0.1".parse().unwrap(),
        guest_key: None,
        admin: false,
    };
    let owner = handle.join(info, tx).await.unwrap();
    match rx.recv().await.unwrap() {
        ServerMsg::Welcome { owner: is_owner, bans, .. } => {
            assert!(is_owner);
            assert_eq!(bans, Some(vec![]), "owners get the ban list");
        }
        other => panic!("{other:?}"),
    }
    (handle, owner, rx)
}

async fn next_bans(rx: &mut mpsc::Receiver<ServerMsg>) -> Vec<rusttogether::room::protocol::BanInfo> {
    loop {
        match tokio::time::timeout(Duration::from_secs(1), rx.recv()).await.unwrap().unwrap() {
            ServerMsg::Bans { bans } => break bans,
            _ => continue,
        }
    }
}

#[tokio::test]
async fn kick_with_reason_lets_people_come_back() {
    let e = env().await;
    let mut b = Client::connect(&e, &e.token, "Bob", "cb").await;
    let wb = b.welcome().await;
    assert!(wb["bans"].is_null(), "guests never see the ban list");
    let b_id = wb["you"].as_u64().unwrap();
    let b_sid = e.state.tokens.verify(wb["media_token"].as_str().unwrap(), rusttogether::util::now_unix()).unwrap().sid;
    let (handle, owner, _rx) = join_owner(&e).await;
    handle.send(owner, ClientMsg::Kick { member: b_id, reason: "  Zu   laut ".into(), ban: false }).await;
    let m = b.expect(1000, is("kicked")).await;
    assert_eq!((m["reason"].as_str(), m["banned"].as_bool()), (Some("Zu laut"), Some(false)));
    assert!(b.closed(1000).await);
    assert!(e.state.access.is_revoked(&b_sid));
    // a kick is no ban
    Client::connect(&e, &e.token, "Bob", "cb").await.welcome().await;
}

#[tokio::test]
async fn ban_and_unban() {
    let e = env().await;
    let mut b = Client::connect(&e, &e.token, "Bob", "cb").await;
    let b_id = b.welcome().await["you"].as_u64().unwrap();
    let (handle, owner, mut rx) = join_owner(&e).await;
    handle.send(owner, ClientMsg::Kick { member: b_id, reason: String::new(), ban: true }).await;
    let m = b.expect(1000, is("kicked")).await;
    assert_eq!((m["reason"].as_str(), m["banned"].as_bool()), (None, Some(true)));
    let bans = next_bans(&mut rx).await;
    assert_eq!(bans.len(), 1);
    assert_eq!((bans[0].name.as_str(), bans[0].reason.as_str()), ("Bob", ""));

    let mut again = Client::connect(&e, &e.token, "Bobby", "cb").await;
    assert_eq!(again.expect(1000, is("error")).await["message"], "Du wurdest aus diesem Raum gebannt.");
    // renewing the link does not lift bans
    e.state.rooms.invite_changed(e.room_id, e.token.clone()).await;
    let mut again = Client::connect(&e, &e.token, "Bobby", "cb").await;
    again.expect(1000, is("error")).await;

    handle.send(owner, ClientMsg::Unban { ban: bans[0].id }).await;
    assert!(next_bans(&mut rx).await.is_empty());
    Client::connect(&e, &e.token, "Bob", "cb").await.welcome().await;
}

#[tokio::test]
async fn bans_survive_restarts_and_show_the_reason() {
    let e = env().await;
    let mut b = Client::connect(&e, &e.token, "Bob", "cb").await;
    let b_id = b.welcome().await["you"].as_u64().unwrap();
    let (handle, owner, mut rx) = join_owner(&e).await;
    handle.send(owner, ClientMsg::Kick { member: b_id, reason: "Spam".into(), ban: true }).await;
    next_bans(&mut rx).await;
    let stored = e.state.db.call({ let id = e.room_id; move |c| q::bans(c, id) }).await.unwrap();
    assert_eq!((stored.len(), stored[0].client_id.as_str(), stored[0].reason.as_str()), (1, "cb", "Spam"));
    // a fresh actor reads them from the database
    e.state.rooms.delete(e.room_id).await;
    let mut again = Client::connect(&e, &e.token, "Bob", "cb").await;
    assert_eq!(again.expect(1000, is("error")).await["message"], "Du wurdest aus diesem Raum gebannt. Grund: Spam");
}

#[tokio::test]
async fn non_owner_cannot_kick() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    let wa = a.welcome().await;
    let mut b = Client::connect(&e, &e.token, "Bob", "cb").await;
    b.welcome().await;
    b.send(json!({"t": "kick", "member": wa["you"], "ban": true, "reason": "x"})).await;
    let err = b.expect(1000, is("error")).await;
    assert_eq!(err["message"], "Nur der Raumbesitzer darf das");
}

#[tokio::test]
async fn chat_rate_limited() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    for i in 0..6 {
        a.send(json!({"t": "chat", "text": format!("hallo {i}")})).await;
    }
    for i in 0..5 {
        let m = a.expect(1000, |v| v["t"] == "chat" && v["line"]["from"] == "Anna").await;
        assert_eq!(m["line"]["text"], format!("hallo {i}"));
    }
    let err = a.expect(1000, is("error")).await;
    assert_eq!(err["message"], "Nicht so schnell!");
}

#[tokio::test]
async fn invalid_url_error() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    a.send(json!({"t": "add", "url": "https://evil.com"})).await;
    let err = a.expect(1000, is("error")).await;
    assert_eq!(err["message"], "Ungültiger YouTube-Link");
}

#[tokio::test]
async fn end_advances_queue() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    add_and_start(&mut a).await;
    a.send(json!({"t": "add", "url": "https://youtu.be/aaaaaaaaaaa"})).await;
    a.expect(2000, |v| v["t"] == "queue" && v["queue"].as_array().unwrap().len() == 1).await;
    a.send(json!({"t": "seek", "pos": 99.5})).await;
    a.send(json!({"t": "ended", "video": FIXTURE_ID})).await;
    let p = a.expect(2000, |v| v["t"] == "playback" && v["playback"]["video"] == "aaaaaaaaaaa").await;
    assert_eq!(p["playback"]["playing"], false);
    let h = a.expect(2000, is("history")).await;
    assert_eq!(h["history"][0]["video"], FIXTURE_ID);
    a.expect(2000, |v| v["t"] == "queue" && v["queue"].as_array().unwrap().is_empty()).await;
}

#[tokio::test]
async fn playlist_add_queues_all() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    a.send(json!({"t": "add", "url": "https://www.youtube.com/playlist?list=PLabcdefghij"})).await;
    a.expect(2000, |v| v["t"] == "playback" && v["playback"]["video"] == "aaaaaaaaaaa").await;
    let qm = a.expect(2000, |v| v["t"] == "queue" && v["queue"].as_array().unwrap().len() == 1).await;
    assert_eq!(qm["queue"][0]["video"], "bbbbbbbbbbb");
    a.expect(2000, |v| v["t"] == "log" && v["line"]["text"] == "Anna hat 2 Videos hinzugefügt").await;
}

#[tokio::test]
async fn ping_pong() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    a.send(json!({"t": "ping", "c": 123.0})).await;
    let p = a.expect(1000, is("pong")).await;
    assert_eq!(p["c"], 123.0);
    assert!(p["s"].as_f64().unwrap() > 1.7e9);
}

#[tokio::test]
async fn media_token_allows_room_videos() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    a.send(json!({"t": "add", "url": "jNQXAC9IVRw"})).await;
    a.expect(2000, |v| v["t"] == "playback" && v["playback"]["video"] == FIXTURE_ID).await;
    assert!(e.state.access.allows(e.room_id, &VideoId::parse(FIXTURE_ID).unwrap()));
    assert!(!e.state.access.allows(e.room_id, &VideoId::parse("zzzzzzzzzzz").unwrap()));
}

async fn connect_with(e: &Env, cookie: &str, origin: &str) -> Client {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut req = format!("ws://{}/ws/{}", e.addr, e.token).into_client_request().unwrap();
    req.headers_mut().insert("cookie", cookie.parse().unwrap());
    req.headers_mut().insert("origin", origin.parse().unwrap());
    let (ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let mut c = Client { ws, seen: Vec::new() };
    c.send(json!({"t": "hello", "name": "Gast", "client_id": "co", "tab_id": "t"})).await;
    c
}

async fn connect_owner(e: &Env) -> Client {
    let now = rusttogether::util::now_unix() as i64;
    let s = rusttogether::db::SessionRow {
        id: "sess123".into(),
        discord_id: OWNER,
        name: "Paul".into(),
        avatar: Some("0123456789abcdef0123456789abcdef".into()),
        access_token: "a".into(),
        refresh_token: "r".into(),
        token_expires: now + 3600,
        can_create: true,
        role_checked_at: now,
        expires_at: now + 3600,
        room_id: Some(e.room_id),
    };
    e.state.db.call(move |c| q::insert_session(c, &s)).await.unwrap();
    connect_with(e, "rt_session=sess123", "http://localhost:8080").await
}

#[tokio::test]
async fn chat_keeps_the_senders_avatar_when_the_name_is_reused() {
    let e = env().await;
    let mut owner = connect_owner(&e).await;
    let w = owner.welcome().await;
    owner.send(json!({"t": "chat", "text": "Hi!"})).await;
    let original = owner.expect(1000, is("chat")).await;
    assert_eq!(original["line"]["avatar"], w["members"][0]["avatar"]);
    owner.send(json!({"t": "rename", "name": "Anderer Name"})).await;
    owner.expect(1000, is("renamed")).await;
    let mut guest = Client::connect(&e, &e.token, "Paul", "guest").await;
    let welcome = guest.welcome().await;
    assert_eq!(welcome["chat"][0], original["line"]);
    assert_eq!(welcome["chat"][0]["from"], welcome["name"]);
    guest.send(json!({"t": "chat", "text": "Hallo", "avatar": "fremdes Bild"})).await;
    assert!(owner.expect(1000, is("chat")).await["line"]["avatar"].is_null());
}

#[tokio::test]
async fn discord_session_identifies_owner() {
    let e = env().await;
    let mut a = connect_owner(&e).await;
    let w = a.welcome().await;
    assert_eq!(w["owner"], true);
    assert_eq!(w["name"], "Paul");
    assert_eq!(w["members"][0]["admin"], false);
    assert!(w["invite"].as_str().unwrap().ends_with("/r/invitetoken123"));
    assert_eq!(w["members"][0]["avatar"], "http://localhost:8080/avatar/4242/0123456789abcdef0123456789abcdef");
    // a foreign page must not borrow the owner's cookie
    let mut b = connect_with(&e, "rt_session=sess123", "https://evil.example").await;
    let w = b.welcome().await;
    assert_eq!(w["owner"], false);
    assert_eq!(w["name"], "Gast");
}

#[tokio::test]
async fn room_login_ends_after_the_visit() {
    let e = env_with(Overrides { room_login_grace: Some(Duration::from_millis(400)), ..Default::default() }).await;
    let alive = async || e.state.db.call(|c| q::get_session(c, "sess123", 0)).await.unwrap().is_some();
    let mut a = connect_owner(&e).await;
    assert_eq!(a.welcome().await["name"], "Paul");
    // a reload: gone and back within the grace period
    drop(a);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut a = connect_with(&e, "rt_session=sess123", "http://localhost:8080").await;
    assert_eq!(a.welcome().await["name"], "Paul");
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(alive().await, "still in the room");
    drop(a);
    for _ in 0..40 {
        if !alive().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!alive().await, "left for good");
    let mut a = connect_with(&e, "rt_session=sess123", "http://localhost:8080").await;
    assert_eq!(a.welcome().await["name"], "Gast");
}

#[tokio::test]
async fn admin_badge_comes_only_from_the_discord_session() {
    let e = env().await;
    let now = rusttogether::util::now_unix() as i64;
    let session = rusttogether::db::SessionRow {
        id: "admin_login".into(),
        discord_id: support::TEST_ADMIN,
        name: "Paul".into(),
        avatar: None,
        access_token: "a".into(),
        refresh_token: "r".into(),
        token_expires: now + 3600,
        can_create: true,
        role_checked_at: now,
        expires_at: now + 3600,
        room_id: None,
    };
    e.state.db.call(move |c| q::insert_session(c, &session)).await.unwrap();
    let mut guest = Client::connect(&e, &e.token, "Admin", "ca").await;
    assert_eq!(guest.welcome().await["members"][0]["admin"], false);
    let mut admin = connect_with(&e, "rt_session=admin_login", "http://localhost:8080").await;
    let welcome = admin.welcome().await;
    assert_eq!(welcome["owner"], false);
    assert_eq!(welcome["members"][1]["admin"], true);
    let update = guest.expect(2000, is("members")).await;
    assert_eq!(update["members"], welcome["members"]);
    let mut other = connect_with(&e, "rt_session=admin_login", "https://evil.example").await;
    assert_eq!(other.welcome().await["members"][2]["admin"], false);
}

#[tokio::test]
async fn invite_change_reaches_members() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    let w = a.welcome().await;
    assert_eq!(w["room"]["id"], e.room_id);
    assert!(w["invite"].is_null(), "guests get the link only when it changes");
    e.state.rooms.invite_changed(e.room_id, "neuertoken".into()).await;
    let inv = a.expect(1000, is("invite")).await;
    assert_eq!(inv["url"], "http://localhost:8080/r/neuertoken");
}

#[tokio::test]
async fn sharing_reaches_open_rooms() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    let w = a.welcome().await;
    assert_eq!(w["room"]["shared"], false);
    e.state.rooms.shared_changed(e.room_id, true).await;
    let m = a.expect(1000, is("room")).await;
    assert_eq!(m["room"]["shared"], true);
}

#[tokio::test]
async fn reactions_reach_everyone_but_stay_out_of_chat() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    let mut b = Client::connect(&e, &e.token, "Bob", "cb").await;
    b.welcome().await;
    a.send(json!({"t": "react", "emote": "Pog"})).await;
    let m = b.expect(1000, is("reaction")).await;
    assert_eq!((m["from"].as_str(), m["emote"].as_str()), (Some("Anna"), Some("Pog")));
    a.expect(1000, is("reaction")).await;
    for bad in ["", "zwei Worte", &"x".repeat(101)] {
        a.send(json!({"t": "react", "emote": bad})).await;
    }
    assert!(b.try_expect(300, |v| v["t"] == "reaction").await.is_none(), "bad names are dropped");
    assert!(b.try_expect(100, |v| v["t"] == "chat").await.is_none(), "reactions are not chat");
    let w = Client::connect(&e, &e.token, "Cleo", "cc").await.welcome().await;
    assert!(w["chat"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn reactions_are_throttled() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    for _ in 0..20 {
        a.send(json!({"t": "react", "emote": "Pog"})).await;
    }
    let mut got = 0;
    while a.try_expect(300, |v| v["t"] == "reaction").await.is_some() {
        got += 1;
    }
    assert!((1..=6).contains(&got), "{got} reactions got through");
}

#[tokio::test]
async fn cleanup_spares_rooms_in_use() {
    let e = env().await;
    let id = e.room_id;
    e.state.db.call(move |c| rusttogether::db::q::touch_room(c, id, 0)).await.unwrap();
    e.state.live.set_room_idle_days(1);
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    // Simulate a visit longer than the idle period.
    e.state.db.call(move |c| rusttogether::db::q::touch_room(c, id, 0)).await.unwrap();
    // someone is inside: never deleted
    assert!(e.state.sweep_rooms().await.is_empty());
    // the join counts as use, also after leaving
    drop(a);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = rusttogether::util::now_unix() as i64 - 60;
    let idle = e.state.db.call(move |c| rusttogether::db::q::idle_rooms(c, before)).await.unwrap();
    assert!(idle.is_empty(), "{idle:?}");
    assert!(e.state.sweep_rooms().await.is_empty());
}

#[tokio::test]
async fn password_protected_rooms() {
    let e = env().await;
    let hash = rusttogether::password::hash("Popcorn!".into()).await.unwrap();
    let id = e.room_id;
    e.state.db.call(move |c| q::set_password_hash(c, id, Some(&hash))).await.unwrap();
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    let m = a.expect(1000, is("password_required")).await;
    assert_eq!(m["wrong"], false);
    assert!(a.closed(1000).await);
    // the slow hashing of debug builds is shared with the other tests
    let mut a = Client::connect_pw(&e, "Anna", "ca", "popcorn!").await;
    assert_eq!(a.expect(20_000, is("password_required")).await["wrong"], true);
    Client::connect_pw(&e, "Anna", "ca", "Popcorn!").await.expect(20_000, is("welcome")).await;
}

#[tokio::test]
async fn password_guessing_is_limited() {
    let e = env().await;
    let hash = rusttogether::password::hash("richtig".into()).await.unwrap();
    let id = e.room_id;
    e.state.db.call(move |c| q::set_password_hash(c, id, Some(&hash))).await.unwrap();
    let mut limited = false;
    for i in 0..12 {
        let mut a = Client::connect_pw(&e, "Anna", &format!("c{i}"), "falsch").await;
        let m = a.expect(20_000, |v| v["t"] == "password_required" || v["t"] == "error").await;
        if m["t"] == "error" {
            assert_eq!(m["message"], "Zu viele falsche Passwörter. Warte ein paar Minuten.");
            limited = true;
            break;
        }
    }
    assert!(limited);
    // even the right password waits now
    let mut a = Client::connect_pw(&e, "Anna", "cz", "richtig").await;
    assert_eq!(a.expect(3000, is("error")).await["t"], "error");
}

#[tokio::test]
async fn parallel_guesses_count_too() {
    let e = env().await;
    let hash = rusttogether::password::hash("richtig".into()).await.unwrap();
    let id = e.room_id;
    e.state.db.call(move |c| q::set_password_hash(c, id, Some(&hash))).await.unwrap();
    let tries = futures::future::join_all((0..16).map(|i| {
        let e = &e;
        async move {
            let mut a = Client::connect_pw(e, "Anna", &format!("c{i}"), "falsch").await;
            a.expect(20_000, |v| v["t"] == "password_required" || v["t"] == "error").await["t"] == "password_required"
        }
    }))
    .await;
    assert_eq!(tries.iter().filter(|checked| **checked).count(), 10);
}

#[tokio::test]
async fn right_passwords_are_not_counted() {
    let e = env().await;
    let hash = rusttogether::password::hash("richtig".into()).await.unwrap();
    let id = e.room_id;
    e.state.db.call(move |c| q::set_password_hash(c, id, Some(&hash))).await.unwrap();
    for i in 0..12 {
        Client::connect_pw(&e, "Anna", &format!("c{i}"), "richtig").await.expect(20_000, is("welcome")).await;
    }
}

#[tokio::test]
async fn silent_connections_are_dropped() {
    let e = env_idle(Some(Duration::from_millis(600))).await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    // never read again, so its pings stay unanswered
    let dead = Client::connect(&e, &e.token, "Tot", "cd").await;
    let left = |v: &Value| v["t"] == "members" && v["members"].as_array().unwrap().len() == 1;
    a.expect(2000, |v| v["t"] == "members" && v["members"].as_array().unwrap().len() == 2).await;
    a.expect(3000, left).await;
    drop(dead);
    // Anna says nothing either, but her side answers the pings
    assert!(a.try_expect(1500, |_| false).await.is_none());
    a.send(json!({"t": "chat", "text": "noch da"})).await;
    a.expect(1000, is("chat")).await;
}

#[tokio::test]
async fn a_member_that_lost_messages_is_disconnected() {
    let e = env().await;
    let (handle, owner, _rx) = join_owner(&e).await;
    let (tx, mut slow) = mpsc::channel::<ServerMsg>(4);
    let info = JoinInfo {
        name: "Lahm".into(),
        client_id: "cl".into(),
        tab_id: "t".into(),
        discord: None,
        ip: "127.0.0.1".parse().unwrap(),
        guest_key: None,
        admin: false,
    };
    handle.join(info, tx).await.unwrap();
    assert_eq!(handle.online(), 2);
    for _ in 0..4 {
        handle.send(owner, ClientMsg::Chat { text: "hallo".into() }).await;
    }
    for _ in 0..100 {
        if handle.online() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(handle.online(), 1);
    // what fit into the buffer, then the end: the connection closes
    let end = tokio::time::timeout(Duration::from_secs(1), async { while slow.recv().await.is_some() {} }).await;
    assert!(end.is_ok());
}

#[tokio::test]
async fn chat_limit_follows_the_admin() {
    use rusttogether::limits::Limit;
    let e = env().await;
    e.state.limits.set(Limit::Chat, 2);
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    let mut say = async |ok: bool| {
        a.send(json!({"t": "chat", "text": "hallo"})).await;
        let m = a.expect(1000, |v| v["t"] == "chat" || v["t"] == "error").await;
        assert_eq!(m["t"] == "chat", ok, "{m}");
    };
    say(true).await;
    say(true).await;
    say(false).await;
    e.state.limits.set(Limit::Chat, 0);
    for _ in 0..8 {
        say(true).await;
    }
}

#[tokio::test]
async fn adding_videos_is_limited() {
    let e = env().await;
    e.state.limits.set(rusttogether::limits::Limit::Add, 1);
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    let add = json!({"t": "add", "url": "https://youtu.be/jNQXAC9IVRw"});
    a.send(add.clone()).await;
    a.send(add).await;
    assert_eq!(a.expect(1000, is("error")).await["message"], "Zu viele neue Videos – warte kurz");
}

#[tokio::test]
async fn everyone_sees_who_found_the_eggs() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    assert_eq!(a.welcome().await["members"][0]["egg"], false);
    let mut b = Client::connect(&e, &e.token, "Ben", "cb").await;
    b.welcome().await;
    a.send(json!({"t": "egg"})).await;
    let m = b.expect(1000, is("members")).await;
    let egg = |name: &str| m["members"].as_array().unwrap().iter().find(|x| x["name"] == name).unwrap()["egg"].clone();
    assert_eq!((egg("Anna"), egg("Ben")), (json!(true), json!(false)));
}

#[tokio::test]
async fn gifs_in_chat_only_from_klipy() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    let gif = |url: &str| json!({"t": "gif", "slug": "dancing-cat-123", "url": url, "width": 220, "height": 160});
    a.send(gif("https://static.klipy.com/ii/abc/dancing.webp")).await;
    let m = a.expect(1000, is("chat")).await;
    assert_eq!(m["line"]["text"], "");
    assert_eq!(m["line"]["gif"], json!({"slug": "dancing-cat-123", "url": "https://static.klipy.com/ii/abc/dancing.webp", "width": 220, "height": 160}));
    for bad in ["http://static.klipy.com/x.gif", "https://klipy.com.evil.example/x.gif", "https://evil.example/x.gif", "javascript:alert(1)"] {
        a.send(gif(bad)).await;
        assert_eq!(a.expect(1000, |v| v["t"] == "error" || v["t"] == "chat").await["t"], "error", "{bad}");
    }
    a.send(json!({"t": "gif", "slug": "a b", "url": "https://static.klipy.com/x.gif", "width": 1, "height": 1})).await;
    assert_eq!(a.expect(1000, |v| v["t"] == "error" || v["t"] == "chat").await["t"], "error");
    // late joiners see it in the chat history
    let w = Client::connect(&e, &e.token, "Bob", "cb").await.welcome().await;
    assert_eq!(w["chat"][0]["gif"]["slug"], "dancing-cat-123");
    // plain messages carry no gif field
    a.send(json!({"t": "chat", "text": "hi"})).await;
    let m = a.expect(1000, |v| v["t"] == "chat" && v["line"]["text"] == "hi").await;
    assert!(m["line"].get("gif").is_none());
}

mod jellyfin_rooms {
    use super::*;
    use support::jellyfin::{COLLECTION, EPISODE, MOVIE, SERIES, fake_jellyfin, session_cookie, store};

    fn playback_of(video: String) -> impl Fn(&Value) -> bool {
        move |v: &Value| v["t"] == "playback" && v["playback"]["video"] == video.as_str()
    }

    async fn admin_and_guest(e: &Env) -> (Client, Client) {
        let cookie = session_cookie(&e.state.db, TEST_ADMIN);
        let mut admin = Client::connect_logged_in(e, "Admin", "cadmin", &cookie).await;
        admin.welcome().await;
        let mut guest = Client::connect(e, &e.token, "Gast", "cguest").await;
        guest.welcome().await;
        (admin, guest)
    }

    #[tokio::test]
    async fn only_admins_add_jellyfin_videos() {
        let e = env().await;
        let (base, fake) = fake_jellyfin().await;
        store(&e.state, &base, false);
        let (mut admin, mut guest) = admin_and_guest(&e).await;
        guest.send(json!({"t": "add", "url": format!("jf-{MOVIE}")})).await;
        let err = guest.expect(2000, |v| v["t"] == "error").await;
        assert_eq!(err["message"], "Nur Admins können Jellyfin-Videos hinzufügen");
        assert!(fake.seen().is_empty(), "Jellyfin must not be asked");

        // room mode: the German track is stored with the entry
        admin.send(json!({"t": "add", "url": format!("jf-{MOVIE}")})).await;
        let pb = admin.expect(3000, playback_of(format!("jf-{MOVIE}-a1"))).await;
        assert_eq!(pb["current"]["title"], "Testfilm");
        assert_eq!(pb["current"]["duration"], 7200.0);
        // a chosen track stays; one the video does not have becomes the default
        admin.send(json!({"t": "add", "url": format!("jf-{EPISODE}-a7")})).await;
        let q = admin.expect(3000, |v| v["t"] == "queue" && v["queue"].as_array().unwrap().len() == 1).await;
        assert_eq!(q["queue"][0]["video"], format!("jf-{EPISODE}-a1"));
        assert_eq!(q["queue"][0]["title"], "Testserie – S01E02 – Pilot");
        admin.send(json!({"t": "add", "url": format!("jf-{MOVIE}-a2")})).await;
        let q = admin.expect(3000, |v| v["t"] == "queue" && v["queue"].as_array().unwrap().len() == 2).await;
        assert_eq!(q["queue"][1]["video"], format!("jf-{MOVIE}-a2"));
        let _ = guest;
    }

    #[tokio::test]
    async fn admins_add_from_jellyfin_links() {
        let e = env().await;
        let (base, _fake) = fake_jellyfin().await;
        store(&e.state, &base, false);
        let (mut admin, mut guest) = admin_and_guest(&e).await;
        let link = |id: &str| format!("https://jellyfin.public.example/web/#/details?id={id}&serverId=abc");
        guest.send(json!({"t": "add", "url": link(COLLECTION)})).await;
        let err = guest.expect(2000, |v| v["t"] == "error").await;
        assert_eq!(err["message"], "Nur Admins können Jellyfin-Videos hinzufügen");

        // a collection: everything in it, in its order, each with the German track
        admin.send(json!({"t": "add", "url": link(COLLECTION)})).await;
        admin.expect(3000, playback_of(format!("jf-{MOVIE}-a1"))).await;
        let q = admin.expect(3000, |v| v["t"] == "queue" && v["queue"].as_array().unwrap().len() == 1).await;
        assert_eq!(q["queue"][0]["video"], format!("jf-{EPISODE}-a1"));
        // a series: its episodes
        admin.send(json!({"t": "add", "url": link(SERIES)})).await;
        let q = admin.expect(3000, |v| v["t"] == "queue" && v["queue"].as_array().unwrap().len() == 2).await;
        assert_eq!(q["queue"][1]["video"], format!("jf-{EPISODE}-a1"));
        admin.send(json!({"t": "add", "url": link("f00000000000000000000000000000ff")})).await;
        let err = admin.expect(3000, |v| v["t"] == "error").await;
        assert!(err["message"].as_str().unwrap().ends_with("Nicht gefunden"), "{err}");
    }

    #[tokio::test]
    async fn rooms_hear_at_once_when_the_admin_changes_jellyfin() {
        let e = env().await;
        let (base, _fake) = fake_jellyfin().await;
        store(&e.state, &base, false);
        let cookie = session_cookie(&e.state.db, TEST_ADMIN);
        let mut admin = Client::connect_logged_in(&e, "Admin", "cadmin", &cookie).await;
        admin.welcome().await;
        let mut guest = Client::connect(&e, &e.token, "Gast", "cguest").await;
        guest.welcome().await;
        let jf = |enabled: bool, viewer: bool| move |v: &Value| v["t"] == "jellyfin" && v["enabled"] == enabled && v["audio_per_viewer"] == viewer;
        admin.expect(2000, jf(true, false)).await;
        // others never learn whether Jellyfin is there
        guest.expect(2000, jf(false, false)).await;

        let patch = |body: Value| {
            reqwest::Client::new()
                .patch(format!("http://{}/api/admin/settings", e.addr))
                .header("cookie", &cookie)
                .header("origin", "http://localhost:8080")
                .json(&body)
                .send()
        };
        assert_eq!(patch(json!({"jellyfin_audio": "viewer"})).await.unwrap().status(), 200);
        admin.expect(2000, jf(true, true)).await;
        guest.expect(2000, jf(false, true)).await;
        assert_eq!(patch(json!({"jellyfin_url": "", "jellyfin_key": "-", "jellyfin_user": ""})).await.unwrap().status(), 200);
        admin.expect(2000, jf(false, true)).await;
    }

    #[tokio::test]
    async fn switching_the_audio_track_pauses_for_everyone() {
        let e = env().await;
        let (base, _fake) = fake_jellyfin().await;
        store(&e.state, &base, true);
        let (mut admin, mut guest) = admin_and_guest(&e).await;
        let video = format!("jf-{MOVIE}");
        admin.send(json!({"t": "add", "url": video})).await;
        admin.expect(3000, playback_of(video.clone())).await;
        for c in [&mut admin, &mut guest] {
            c.send(json!({"t": "status", "state": "ready", "video": video})).await;
        }
        let playing = |on: bool| move |v: &Value| v["t"] == "playback" && v["playback"]["playing"] == on;
        admin.expect(3000, playing(true)).await;

        guest.send(json!({"t": "audio_switch"})).await;
        admin.expect(2000, playing(false)).await;
        let line = admin.expect(2000, |v| v["t"] == "log" && v["line"]["text"].as_str().unwrap().contains("wechselt die Tonspur")).await;
        assert!(line["line"]["text"].as_str().unwrap().starts_with("Gast"));
        // a new transcoding takes longer than a normal start: the usual wait (200 ms here) is not the end
        assert!(admin.try_expect(400, playing(true)).await.is_none());
        guest.send(json!({"t": "status", "state": "ready", "video": video})).await;
        admin.expect(2000, playing(true)).await;

        // paused before: stays paused
        admin.send(json!({"t": "pause"})).await;
        admin.expect(2000, playing(false)).await;
        guest.send(json!({"t": "audio_switch"})).await;
        guest.send(json!({"t": "status", "state": "ready", "video": video})).await;
        assert!(admin.try_expect(800, playing(true)).await.is_none());
    }

    #[tokio::test]
    async fn jellyfin_stops_transcoding_when_the_video_is_done() {
        let e = env().await;
        let (base, fake) = fake_jellyfin().await;
        store(&e.state, &base, true);
        let cookie = session_cookie(&e.state.db, TEST_ADMIN);
        let mut admin = Client::connect_logged_in(&e, "Admin", "cadmin", &cookie).await;
        let token = admin.welcome().await["media_token"].as_str().unwrap().to_string();
        let video = format!("jf-{MOVIE}");
        admin.send(json!({"t": "add", "url": video})).await;
        admin.expect(3000, playback_of(video.clone())).await;
        let mut sessions = Vec::new();
        for track in ["1", "2"] {
            let url = format!("http://{}/media/{video}/master.m3u8?t={token}&v=avc1&a=mp4a&track={track}", e.addr);
            assert_eq!(reqwest::get(&url).await.unwrap().status(), 200);
            let uri = fake.paths().into_iter().rev().find(|p| p.contains("master.m3u8")).unwrap();
            let u = url::Url::parse(&format!("http://x{uri}")).unwrap();
            sessions.push(u.query_pairs().find(|(k, _)| k == "PlaySessionId").unwrap().1.into_owned());
        }
        admin.send(json!({"t": "next"})).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let stopped: Vec<String> = fake
                .seen()
                .into_iter()
                .filter(|s| s.method == "DELETE" && s.uri.starts_with("/Videos/ActiveEncodings?deviceId=rusttogether&playSessionId="))
                .map(|s| s.uri.rsplit('=').next().unwrap().to_string())
                .collect();
            if sessions.iter().all(|s| stopped.contains(s)) {
                assert_eq!(stopped.len(), 2);
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "stopped only {stopped:?} of {sessions:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    #[tokio::test]
    async fn viewer_mode_stores_no_track() {
        let e = env().await;
        let (base, _fake) = fake_jellyfin().await;
        store(&e.state, &base, true);
        let (mut admin, _guest) = admin_and_guest(&e).await;
        admin.send(json!({"t": "add", "url": format!("jf-{MOVIE}-a2")})).await;
        admin.expect(3000, playback_of(format!("jf-{MOVIE}"))).await;
    }

    #[tokio::test]
    async fn only_admins_requeue_jellyfin_videos() {
        let e = env().await;
        let (base, _fake) = fake_jellyfin().await;
        store(&e.state, &base, false);
        let (mut admin, mut guest) = admin_and_guest(&e).await;
        let id = format!("jf-{MOVIE}-a1");
        admin.send(json!({"t": "add", "url": format!("jf-{MOVIE}")})).await;
        admin.expect(3000, playback_of(id.clone())).await;
        admin.send(json!({"t": "next"})).await;
        guest.expect(3000, |v| v["t"] == "history" && v["history"].as_array().unwrap().iter().any(|h| h["video"] == id.as_str())).await;
        guest.send(json!({"t": "requeue", "video": id})).await;
        let err = guest.expect(2000, |v| v["t"] == "error").await;
        assert_eq!(err["message"], "Nur Admins können Jellyfin-Videos hinzufügen");
        admin.send(json!({"t": "requeue", "video": id})).await;
        admin.expect(3000, playback_of(id.clone())).await;
    }

    #[tokio::test]
    async fn jellyfin_gone_marks_the_video_failed_and_youtube_still_plays() {
        let e = env().await;
        let (base, _fake) = fake_jellyfin().await;
        store(&e.state, &base, false);
        let (mut admin, _guest) = admin_and_guest(&e).await;
        admin.send(json!({"t": "add", "url": format!("jf-{MOVIE}")})).await;
        admin.expect(3000, playback_of(format!("jf-{MOVIE}-a1"))).await;
        admin.send(json!({"t": "add", "url": format!("jf-{EPISODE}")})).await;
        admin.expect(3000, |v| v["t"] == "queue" && v["queue"].as_array().unwrap().len() == 1).await;
        e.state.live.set_jellyfin(Default::default());
        admin.send(json!({"t": "next"})).await;
        let ep = format!("jf-{EPISODE}-a1");
        let m = admin.expect(3000, |v| v["t"] == "media" && v["video"] == ep.as_str() && v["status"]["state"] == "failed").await;
        assert_eq!(m["status"]["reason"], "Jellyfin ist nicht eingerichtet");
        // "try again" checks Jellyfin again instead of downloading
        store(&e.state, &base, false);
        admin.send(json!({"t": "download", "video": ep})).await;
        admin.expect(3000, |v| v["t"] == "media" && v["video"] == ep.as_str() && v["status"]["state"] == "streamable").await;
        admin.send(json!({"t": "add", "url": FIXTURE_ID})).await;
        admin.send(json!({"t": "next"})).await;
        admin.expect(3000, playback_of(FIXTURE_ID.to_string())).await;
    }
}

fn plays(video: &'static str) -> impl Fn(&Value) -> bool {
    move |v| v["t"] == "playback" && v["playback"]["video"] == video
}

async fn shorts(c: &mut Client, topic: &str) {
    c.send(json!({"t": "shorts", "topic": topic})).await;
}

async fn swipe(c: &mut Client, from: &str, back: bool) {
    c.send(json!({"t": "shorts_step", "from": from, "back": back})).await;
}

/// The server ignores a second step within half a second.
async fn next_step() {
    tokio::time::sleep(Duration::from_millis(550)).await;
}

#[tokio::test]
async fn shorts_scroll_for_everyone_and_the_video_comes_back() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    add_and_start(&mut a).await;
    a.send(json!({"t": "seek", "pos": 30.0})).await;
    a.expect(1500, |v| playing(v) && pos(v) >= 30.0).await;
    let mut b = Client::connect(&e, &e.token, "Bob", "cb").await;
    assert_eq!(b.welcome().await["shorts"], Value::Null);

    shorts(&mut a, "").await;
    b.expect(1000, |v| v["t"] == "shorts" && v["shorts"]["topic"] == "#shorts" && v["shorts"]["back"] == false).await;
    let p = b.expect(1000, plays("short000001")).await;
    assert_eq!(p["current"]["title"], "Titel short000001");
    let p = b.expect(1000, |v| plays("short000001")(v) && v["playback"]["duration"] == 100.0).await;
    assert_eq!(p["current"]["duration"], 100.0, "the length follows from the lookup");

    next_step().await;
    swipe(&mut a, "short000001", false).await;
    swipe(&mut b, "short000001", false).await;
    b.expect(1000, plays("short000002")).await;
    assert!(b.try_expect(300, plays("short000003")).await.is_none(), "two people at the same time move the room by one");
    next_step().await;
    swipe(&mut b, "short000001", false).await;
    assert!(b.try_expect(300, plays("short000003")).await.is_none(), "a step from an old one does not count");
    swipe(&mut b, "short000002", true).await;
    b.expect(1000, plays("short000001")).await;

    let mut c = Client::connect(&e, &e.token, "Cem", "cc").await;
    let w = c.welcome().await;
    assert_eq!((&w["shorts"]["topic"], &w["current"]["video"]), (&json!("#shorts"), &json!("short000001")));
    assert!(w["history"].as_array().unwrap().is_empty(), "Shorts stay out of the history");

    a.send(json!({"t": "shorts_end"})).await;
    let p = c.expect(1000, |v| plays(FIXTURE_ID)(v) && pos(v) >= 30.0).await;
    assert!(pos(&p) < 32.0, "{p}");
    c.expect(1000, playing).await;
    assert_eq!(c.seen.iter().rfind(|v| v["t"] == "shorts").unwrap()["shorts"], Value::Null);
}

#[tokio::test]
async fn a_short_repeats_instead_of_ending() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    shorts(&mut a, "#cats").await;
    a.expect(1500, |v| playing(v) && v["playback"]["duration"] == 100.0).await;
    a.send(json!({"t": "seek", "pos": 99.5})).await;
    a.expect(1500, |v| playing(v) && pos(v) > 99.0).await;
    a.send(json!({"t": "ended", "video": "short000001"})).await;
    let p = a.expect(1000, playing).await;
    assert_eq!((&p["playback"]["video"], pos(&p)), (&json!("short000001"), 0.0));
}

#[tokio::test]
async fn shorts_without_results_leave_the_room_alone() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    add_and_start(&mut a).await;
    for topic in ["#leer", "#fehler", "a/b"] {
        shorts(&mut a, topic).await;
        a.expect(1000, is("error")).await;
        assert!(a.try_expect(100, is("playback")).await.is_none(), "{topic}");
    }
    assert!(a.seen.iter().rfind(|v| v["t"] == "shorts").unwrap()["shorts"].is_null());
}

#[tokio::test]
async fn broken_shorts_are_skipped_and_a_dead_topic_changes_nothing() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    shorts(&mut a, "#zwei").await;
    a.expect(1500, plays("short000001")).await;
    a.expect(1500, playing).await;

    a.seen.clear();
    shorts(&mut a, "#defekt").await;
    let err = a.expect(2000, is("error")).await;
    assert!(err["message"].as_str().unwrap().contains("keine Shorts"), "{err}");
    next_step().await;
    swipe(&mut a, "short000001", false).await;
    a.expect(1500, plays("short000002")).await;
    assert!(!a.seen.iter().any(|v| v["playback"]["video"].as_str().is_some_and(|v| v.starts_with("defekt"))));
}

#[tokio::test]
async fn browsers_may_load_the_next_short_ahead_and_finish_the_previous_one() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    shorts(&mut a, "").await;
    a.expect(1500, plays("short000001")).await;
    a.expect(1500, |v| v["t"] == "shorts" && v["shorts"]["next"] == "short000002").await;
    let allows = |id: &str| e.state.access.allows(e.room_id, &VideoId::parse(id).unwrap());
    assert!(allows("short000002"));
    next_step().await;
    swipe(&mut a, "short000001", false).await;
    a.expect(1500, plays("short000002")).await;
    assert!(allows("short000001"));
}

#[tokio::test]
async fn a_second_start_goes_on_with_the_unwatched_shorts() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    shorts(&mut a, "").await;
    a.expect(1500, plays("short000001")).await;
    a.send(json!({"t": "shorts_end"})).await;
    a.expect(1000, |v| v["t"] == "shorts" && v["shorts"].is_null()).await;
    shorts(&mut a, "").await;
    a.expect(1500, plays("short000002")).await;
}

#[tokio::test]
async fn playing_from_the_queue_leaves_the_shorts() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    shorts(&mut a, "").await;
    a.expect(1500, plays("short000001")).await;
    a.send(json!({"t": "add", "url": FIXTURE_ID})).await;
    let q = a.expect(1000, |v| v["t"] == "queue" && !v["queue"].as_array().unwrap().is_empty()).await;
    a.send(json!({"t": "play_now", "entry": q["queue"][0]["id"]})).await;
    a.expect(1000, |v| v["t"] == "shorts" && v["shorts"].is_null()).await;
    a.expect(1000, plays(FIXTURE_ID)).await;
}

#[tokio::test]
async fn a_restart_goes_back_to_the_normal_video() {
    let e = env().await;
    let mut a = Client::connect(&e, &e.token, "Anna", "ca").await;
    a.welcome().await;
    add_and_start(&mut a).await;
    shorts(&mut a, "").await;
    a.expect(1500, |v| plays("short000001")(v) && playing(v)).await;
    let id = e.room_id;
    let row = e.state.db.call(move |c| q::room_by_id(c, id)).await.unwrap().unwrap();
    assert_eq!(row.current.unwrap().video, FIXTURE_ID);
}
