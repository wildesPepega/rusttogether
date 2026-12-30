use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc, oneshot};

use super::logic::{Playback, Queue, QueueEntry, SkipOutcome, SkipState, skip_outcome};
use super::protocol::{BanInfo, ChatLine, Gif, ClientMsg, HistoryItem, MediaEntry, MemberInfo, MemberState, RoomInfo, ServerMsg, ShortsInfo};
use super::shorts::{PAGE, Resume, Shorts};
use crate::config::Config;
use crate::db::{BanRow, Db, RoomRow, StoredEntry, q};
use crate::media::{AccessList, MediaService, MediaStatus, VideoMeta};
use crate::limits::{Limit, Limits};
use crate::names::{dedupe_name, validate_name};
use crate::sponsorblock::{ALL_CATEGORIES, Segment, SegmentSource, filter_for_room};
use crate::tokens::{MediaClaims, MediaTokenKey, random_token};
use crate::util::{RateLimiter, now_secs, now_unix};
use crate::youtube::shorts::ShortsTopic;
use crate::youtube::{VideoId, YtRef, parse_youtube_url};

pub const CLOSED: &str = "Der Raum wird gerade neu gestartet. Bitte lade die Seite neu.";
pub const BANNED: &str = "Du wurdest aus diesem Raum gebannt.";
const REASON_MAX: usize = 200;

/// Kick and ban reasons: whitespace collapsed, no control characters, at most 200 characters.
fn clean_reason(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).take(REASON_MAX).collect()
}

fn ban_info(b: &BanRow) -> BanInfo {
    BanInfo { id: b.id, name: b.name.clone(), reason: b.reason.clone(), at: b.created_at, discord: b.discord_id.is_some() }
}
const TOKEN_LIFETIME: u64 = 12 * 3600;
const CHAT_RING: usize = 100;
const LOG_RING: usize = 200;
const HISTORY_MAX: usize = 50;
const QUEUE_MAX: usize = 500;
const JELLYFIN_ADMINS_ONLY: &str = "Nur Admins können Jellyfin-Videos hinzufügen";
const IDLE_SHUTDOWN: Duration = Duration::from_secs(60);
/// The last viewer of a playing room who comes back this fast (a phone switching networks) finds it still playing.
const RESUME_GRACE: Duration = Duration::from_secs(15);
const PERSIST_EVERY: Duration = Duration::from_secs(5);
const END_GRACE: f64 = 1.0;

pub struct RoomDeps {
    pub db: Db,
    pub limits: Arc<Limits>,
    /// Who is admin now (for Jellyfin videos).
    pub live: Arc<crate::settings::LiveSettings>,
    pub media: Arc<dyn MediaService>,
    pub segments: Arc<dyn SegmentSource>,
    pub access: Arc<AccessList>,
    pub tokens: Arc<MediaTokenKey>,
    pub cfg: Arc<Config>,
    pub ready_timeout: Duration,
}

#[derive(Debug, Clone)]
pub struct JoinInfo {
    pub name: String,
    pub client_id: String,
    pub tab_id: String,
    /// Discord user id and avatar hash of a logged-in user.
    pub discord: Option<(u64, Option<String>)>,
    pub ip: IpAddr,
    /// Browser key of people without Discord login who created rooms.
    pub guest_key: Option<String>,
    /// A logged-in admin of this server.
    pub admin: bool,
}

enum Cmd {
    Join { info: JoinInfo, out: mpsc::Sender<ServerMsg>, reply: oneshot::Sender<Result<u64, String>> },
    Leave { member: u64 },
    Client { member: u64, msg: ClientMsg },
    Lookup { member: u64, by: String, result: Result<Vec<VideoMeta>, String> },
    Prepared { video: VideoId, status: MediaStatus },
    Segments { video: VideoId, segments: Vec<Segment> },
    ShortsPage { run: u64, result: Result<Vec<VideoMeta>, String> },
    /// `duration` is `None` for one that does not play.
    ShortsPrepared { run: u64, video: VideoId, duration: Option<f64> },
    InviteChanged { token: String },
    SharedChanged { shared: bool },
    /// Settings changed in the database (listed, password, join code): read the room again.
    Reload,
    /// The admin changed the Jellyfin settings.
    JellyfinChanged,
    Delete,
}

#[derive(Clone)]
pub struct RoomHandle {
    tx: mpsc::Sender<Cmd>,
    online: Arc<AtomicUsize>,
}

impl RoomHandle {
    pub async fn join(&self, info: JoinInfo, out: mpsc::Sender<ServerMsg>) -> Result<u64, String> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(Cmd::Join { info, out, reply }).await.map_err(|_| CLOSED.to_string())?;
        rx.await.map_err(|_| CLOSED.to_string())?
    }

    pub async fn send(&self, member: u64, msg: ClientMsg) {
        let _ = self.tx.send(Cmd::Client { member, msg }).await;
    }

    pub async fn leave(&self, member: u64) {
        let _ = self.tx.send(Cmd::Leave { member }).await;
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    pub fn online(&self) -> usize {
        self.online.load(Ordering::SeqCst)
    }
}

pub struct Rooms {
    deps: Arc<RoomDeps>,
    handles: AsyncMutex<HashMap<i64, RoomHandle>>,
}

impl Rooms {
    pub fn new(deps: RoomDeps) -> Arc<Self> {
        Arc::new(Rooms { deps: Arc::new(deps), handles: AsyncMutex::new(HashMap::new()) })
    }

    /// Handle of the room's actor, starting it from the database if it is not running.
    pub async fn handle(self: &Arc<Self>, room_id: i64) -> anyhow::Result<RoomHandle> {
        let mut handles = self.handles.lock().await;
        if let Some(h) = handles.get(&room_id)
            && !h.is_closed() {
                return Ok(h.clone());
            }
        let db = self.deps.db.clone();
        let (row, queue, history, bans) = db
            .call(move |c| {
                Ok((q::room_by_id(c, room_id)?, q::load_queue(c, room_id)?, q::load_history(c, room_id)?, q::bans(c, room_id)?))
            })
            .await?;
        let row = row.ok_or_else(|| anyhow::anyhow!("Raum existiert nicht"))?;
        let (tx, rx) = mpsc::channel(256);
        let online = Arc::new(AtomicUsize::new(0));
        let actor = Actor::new(self.deps.clone(), row, queue, history, bans, tx.clone(), online.clone());
        tokio::spawn(actor.run(rx));
        let h = RoomHandle { tx, online };
        handles.insert(room_id, h.clone());
        Ok(h)
    }

    /// Tells a running room that it was deleted; access is revoked either way.
    pub async fn delete(&self, room_id: i64) {
        if let Some(h) = self.handles.lock().await.remove(&room_id) {
            let _ = h.tx.send(Cmd::Delete).await;
        }
        self.deps.access.remove_room(room_id);
    }

    /// Exclude new actors while checking the timestamp again. A running actor may
    /// already have a join queued, even if its online counter is still zero.
    pub async fn delete_if_idle(&self, room_id: i64, before: i64) -> anyhow::Result<bool> {
        let mut handles = self.handles.lock().await;
        if handles.get(&room_id).is_some_and(|h| !h.is_closed()) {
            return Ok(false);
        }
        let deleted = self.deps.db.call(move |c| q::delete_if_idle(c, room_id, before)).await?;
        if deleted {
            handles.remove(&room_id);
            self.deps.access.remove_room(room_id);
        }
        Ok(deleted)
    }

    pub async fn invite_changed(&self, room_id: i64, token: String) {
        if let Some(h) = self.handles.lock().await.get(&room_id) {
            let _ = h.tx.send(Cmd::InviteChanged { token }).await;
        }
    }

    pub async fn settings_changed(&self, room_id: i64) {
        if let Some(h) = self.handles.lock().await.get(&room_id) {
            let _ = h.tx.send(Cmd::Reload).await;
        }
    }

    pub async fn shared_changed(&self, room_id: i64, shared: bool) {
        if let Some(h) = self.handles.lock().await.get(&room_id) {
            let _ = h.tx.send(Cmd::SharedChanged { shared }).await;
        }
    }

    /// Tells every running room about new Jellyfin settings.
    pub async fn jellyfin_changed(&self) {
        let handles: Vec<RoomHandle> = self.handles.lock().await.values().cloned().collect();
        for h in handles {
            let _ = h.tx.send(Cmd::JellyfinChanged).await;
        }
    }

    pub async fn online_count(&self, room_id: i64) -> usize {
        self.handles.lock().await.get(&room_id).filter(|h| !h.is_closed()).map(|h| h.online()).unwrap_or(0)
    }
}

struct Member {
    id: u64,
    name: String,
    avatar: Option<String>,
    client_id: String,
    discord: bool,
    discord_id: Option<u64>,
    admin: bool,
    owner: bool,
    egg: bool,
    sid: String,
    exp: u64,
    state: MemberState,
    ready_for: Option<VideoId>,
    out: mpsc::Sender<ServerMsg>,
    ip: IpAddr,
    cmd_limit: Option<RateLimiter>,
    chat_limit: Option<RateLimiter>,
    react_limit: Option<RateLimiter>,
    /// Its messages piled up and one got lost: it has to connect again to see the right state.
    lagging: AtomicBool,
}

impl Member {
    fn send(&self, msg: ServerMsg) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.out.try_send(msg) {
            self.lagging.store(true, Ordering::Relaxed);
        }
    }

    fn info(&self, has_video: bool) -> MemberInfo {
        MemberInfo {
            id: self.id,
            name: self.name.clone(),
            avatar: self.avatar.clone(),
            owner: self.owner,
            discord: self.discord,
            admin: self.admin,
            egg: self.egg,
            state: has_video.then_some(self.state),
        }
    }
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

fn category_name(c: &str) -> &str {
    match c {
        "sponsor" => "Sponsor",
        "selfpromo" => "Eigenwerbung",
        "interaction" => "Interaktionserinnerung",
        "intro" => "Intro",
        "outro" => "Abspann",
        "preview" => "Vorschau",
        "filler" => "Füllmaterial",
        "music_offtopic" => "Nicht-Musik-Teil",
        other => other,
    }
}

fn to_entry(e: &QueueEntry) -> StoredEntry {
    StoredEntry { video: e.video.as_str().to_string(), title: e.title.clone(), duration: e.duration, added_by: e.added_by.clone() }
}

struct Actor {
    deps: Arc<RoomDeps>,
    row: RoomRow,
    self_tx: mpsc::Sender<Cmd>,
    online: Arc<AtomicUsize>,
    members: BTreeMap<u64, Member>,
    next_member: u64,
    pb: Playback,
    current: Option<QueueEntry>,
    queue: Queue,
    history: VecDeque<HistoryItem>,
    chat: VecDeque<ChatLine>,
    log: VecDeque<ChatLine>,
    segments: Vec<Segment>,
    skip: SkipState,
    media_status: HashMap<VideoId, MediaStatus>,
    start_pending: bool,
    /// `start_pending` interrupts a running video (seek, audio switch) instead of starting a new one.
    hold: bool,
    start_deadline: Option<Instant>,
    last_persist: Instant,
    empty_since: Option<Instant>,
    /// Set when the room paused because its last viewer left: that viewer's client id and when.
    resume_for: Option<(String, Instant)>,
    exit: bool,
    bans: Vec<BanRow>,
    shorts: Option<Shorts>,
    /// Asked for, but none is ready yet; the room goes on with what it has.
    shorts_next: Option<Shorts>,
    shorts_run: u64,
    shorts_seen: HashSet<VideoId>,
}

impl Actor {
    fn new(
        deps: Arc<RoomDeps>,
        row: RoomRow,
        queue: Vec<StoredEntry>,
        history: Vec<StoredEntry>,
        bans: Vec<BanRow>,
        self_tx: mpsc::Sender<Cmd>,
        online: Arc<AtomicUsize>,
    ) -> Self {
        let now = now_secs();
        let mut a = Actor {
            deps,
            self_tx,
            online,
            members: BTreeMap::new(),
            next_member: 0,
            pb: Playback::new(now),
            current: None,
            queue: Queue::from_stored(queue),
            history: history
                .into_iter()
                .map(|e| HistoryItem { video: e.video, title: e.title, duration: e.duration })
                .collect(),
            chat: VecDeque::new(),
            log: VecDeque::new(),
            segments: Vec::new(),
            skip: SkipState::default(),
            media_status: HashMap::new(),
            start_pending: false,
            hold: false,
            start_deadline: None,
            last_persist: Instant::now(),
            empty_since: Some(Instant::now()),
            resume_for: None,
            exit: false,
            row,
            bans,
            shorts: None,
            shorts_next: None,
            shorts_run: 0,
            shorts_seen: HashSet::new(),
        };
        if let Some(cur) = a.row.current.clone()
            && let Some(video) = VideoId::parse(&cur.video) {
                let entry = QueueEntry { id: 0, video: video.clone(), title: cur.title, duration: cur.duration, added_by: cur.added_by };
                a.pb.load(video.clone(), entry.duration, now);
                a.pb.seek(a.row.position, now);
                a.current = Some(entry);
                a.spawn_prepare(video.clone());
                a.spawn_segments(video);
            }
        a.sync_access();
        a
    }

    async fn run(mut self, mut rx: mpsc::Receiver<Cmd>) {
        let mut media_rx = Some(self.deps.media.subscribe());
        loop {
            let wake = self.next_wake();
            tokio::select! {
                cmd = rx.recv() => match cmd {
                    Some(c) => self.handle(c).await,
                    None => break,
                },
                ev = recv_media(&mut media_rx) => {
                    if let Some((v, s)) = ev {
                        self.on_media(v, s);
                    }
                }
                _ = tokio::time::sleep_until(wake.into()) => {}
            }
            self.tick().await;
            if self.exit {
                break;
            }
        }
    }

    // ---------- helpers ----------

    fn room_segments(&self) -> Vec<Segment> {
        filter_for_room(&self.segments, &self.row.categories)
    }

    fn is_moderator(&self, id: u64) -> bool {
        self.members.get(&id).is_some_and(|m| m.owner || m.admin)
    }

    fn ban_list(&self) -> Vec<BanInfo> {
        self.bans.iter().rev().map(ban_info).collect()
    }

    /// The ban list changed: owners and admins in the room get the new one.
    fn send_bans(&self) {
        let bans = self.ban_list();
        for m in self.members.values().filter(|m| m.owner || m.admin) {
            m.send(ServerMsg::Bans { bans: bans.clone() });
        }
    }

    fn send_to(&self, id: u64, msg: ServerMsg) {
        if let Some(m) = self.members.get(&id) {
            m.send(msg);
        }
    }

    fn broadcast(&self, msg: ServerMsg) {
        for m in self.members.values() {
            m.send(msg.clone());
        }
    }

    fn error(&self, id: u64, message: &str) {
        self.send_to(id, ServerMsg::Error { message: message.to_string() });
    }

    fn push_chat(&mut self, from: String, avatar: Option<String>, text: String, gif: Option<Gif>) {
        if self.deps.cfg.log_chat {
            match &gif {
                Some(g) => tracing::info!(target: "rusttogether::chat", "[{}] <{from}> [GIF {}]", self.row.name, g.slug),
                None => tracing::info!(target: "rusttogether::chat", "[{}] <{from}> {text}", self.row.name),
            }
        }
        let line = ChatLine { ts: now_secs(), from: Some(from), avatar, text, gif };
        self.chat.push_back(line.clone());
        while self.chat.len() > CHAT_RING {
            self.chat.pop_front();
        }
        self.broadcast(ServerMsg::Chat { line });
    }

    /// A room event: goes to the room's log tab and the server console.
    fn system(&mut self, text: String) {
        tracing::info!("[{}] {text}", self.row.name);
        let line = ChatLine { ts: now_secs(), from: None, avatar: None, text, gif: None };
        self.log.push_back(line.clone());
        while self.log.len() > LOG_RING {
            self.log.pop_front();
        }
        self.broadcast(ServerMsg::Log { line });
    }

    fn name_of(&self, id: u64) -> String {
        self.members.get(&id).map(|m| m.name.clone()).unwrap_or_else(|| "Jemand".into())
    }

    fn members_info(&self) -> Vec<MemberInfo> {
        self.members.values().map(|m| m.info(self.current.is_some())).collect()
    }

    fn broadcast_members(&self) {
        self.broadcast(ServerMsg::Members { members: self.members_info() });
    }

    fn broadcast_playback(&self) {
        self.broadcast(ServerMsg::Playback { playback: self.pb.clone(), current: self.current.clone() });
    }

    fn broadcast_queue(&self) {
        self.broadcast(ServerMsg::Queue { queue: self.queue.entries.clone() });
    }

    fn room_info(&self) -> RoomInfo {
        RoomInfo {
            id: self.row.id,
            name: self.row.name.clone(),
            categories: self.row.categories.clone(),
            shared: self.row.shared,
            listed: self.row.listed,
            password: self.row.password_hash.is_some(),
        }
    }

    fn invite_url(&self) -> String {
        self.deps.cfg.url(&format!("/r/{}", self.row.invite_token))
    }

    fn status_of(&self, v: &VideoId) -> MediaStatus {
        self.media_status.get(v).cloned().unwrap_or_else(|| self.deps.media.status(v))
    }

    fn media_entries(&self) -> Vec<MediaEntry> {
        let mut seen = HashSet::new();
        self.current
            .iter()
            .chain(self.queue.entries.iter())
            .filter(|e| seen.insert(e.video.clone()))
            .map(|e| MediaEntry { video: e.video.as_str().to_string(), status: self.status_of(&e.video) })
            .collect()
    }

    /// An admin of this server, checked now (admins can change while the room runs).
    fn site_admin(&self, member: u64) -> bool {
        self.members.get(&member).and_then(|m| m.discord_id).is_some_and(|d| self.deps.live.is_admin(d))
    }

    fn send_jellyfin(&self, member: u64) {
        let enabled = self.deps.live.jellyfin().is_some() && self.site_admin(member);
        let audio_per_viewer = self.deps.live.jellyfin_settings().audio_per_viewer;
        self.send_to(member, ServerMsg::Jellyfin { enabled, audio_per_viewer });
    }

    fn in_room(&self, v: &VideoId) -> bool {
        self.current.as_ref().is_some_and(|c| &c.video == v) || self.queue.entries.iter().any(|e| &e.video == v)
    }

    fn sync_access(&self) {
        let mut set: HashSet<VideoId> = self.queue.entries.iter().map(|e| e.video.clone()).collect();
        if let Some(s) = &self.shorts {
            set.extend(s.resume.iter().map(|r| r.entry.video.clone()));
            // browsers load the next one ahead, and slow ones still finish requests for the previous one
            set.extend(s.next().into_iter().chain(s.previous()).map(|m| m.id.clone()));
        }
        set.extend(self.current.iter().map(|c| c.video.clone()));
        set.extend(self.history.iter().filter_map(|h| VideoId::parse(&h.video)));
        self.deps.access.set_room(self.row.id, set);
        self.deps.access.set_current(self.row.id, self.current.as_ref().map(|c| c.video.clone()));
    }

    fn sign_token(&self, sid: &str) -> (String, u64) {
        let exp = now_unix() + TOKEN_LIFETIME;
        (self.deps.tokens.sign(&MediaClaims { room: self.row.id, sid: sid.to_string(), exp }), exp)
    }

    fn spawn_prepare(&self, video: VideoId) {
        let media = self.deps.media.clone();
        let tx = self.self_tx.clone();
        tokio::spawn(async move {
            let status = media.prepare(&video).await;
            let _ = tx.send(Cmd::Prepared { video, status }).await;
        });
    }

    fn spawn_segments(&self, video: VideoId) {
        let src = self.deps.segments.clone();
        let tx = self.self_tx.clone();
        tokio::spawn(async move {
            let segments = src.segments(&video).await;
            let _ = tx.send(Cmd::Segments { video, segments }).await;
        });
    }

    fn prefetch_next(&self) {
        if let Some(e) = self.queue.entries.first() {
            let media = self.deps.media.clone();
            let v = e.video.clone();
            tokio::spawn(async move {
                media.prepare(&v).await;
            });
        }
    }

    async fn persist_queue(&self) {
        let id = self.row.id;
        let entries = self.queue.to_stored();
        let _ = self.deps.db.call(move |c| q::replace_queue(c, id, &entries)).await;
    }

    async fn persist_playback(&mut self) {
        let id = self.row.id;
        // after a restart the room goes on with its normal video
        let (cur, pos) = match &self.shorts {
            Some(s) => (s.resume.as_ref().map(|r| to_entry(&r.entry)), s.resume.as_ref().map_or(0.0, |r| r.position)),
            None => (self.current.as_ref().map(to_entry), self.pb.position_at(now_secs())),
        };
        self.last_persist = Instant::now();
        let _ = self.deps.db.call(move |c| q::save_playback(c, id, cur.as_ref(), pos)).await;
    }

    /// Records that the room is in use, for the automatic cleanup of unused rooms.
    async fn touch(&self) {
        let (id, now) = (self.row.id, now_unix() as i64);
        if let Err(e) = self.deps.db.call(move |c| q::touch_room(c, id, now)).await {
            tracing::warn!("Letzte Nutzung von Raum {id} speichern: {e:#}");
        }
    }

    async fn push_history(&mut self, e: QueueEntry) {
        let item = HistoryItem { video: e.video.as_str().to_string(), title: e.title.clone(), duration: e.duration };
        self.history.push_front(item);
        self.history.truncate(HISTORY_MAX);
        let id = self.row.id;
        let st = to_entry(&e);
        let at = now_unix() as i64;
        let _ = self.deps.db.call(move |c| q::push_history(c, id, &st, at)).await;
        self.broadcast(ServerMsg::History { history: self.history.iter().cloned().collect() });
    }

    // ---------- playback flow ----------

    /// Replaces the current video with `entry` (paused at 0, waiting for everyone to be ready).
    async fn load_entry(&mut self, entry: QueueEntry) {
        let prev = self.current.take();
        let video = entry.video.clone();
        self.begin(entry);
        if let Some(p) = prev {
            if p.video != video {
                self.deps.media.released(self.row.id, &p.video);
            }
            self.push_history(p).await;
        }
        self.sync_access();
        self.persist_playback().await;
        self.prefetch_next();
    }

    fn ready_deadline(&self) -> Instant {
        // Shorts are over before a slow viewer would be ready
        Instant::now() + if self.shorts.is_some() { self.deps.ready_timeout / 3 } else { self.deps.ready_timeout }
    }

    fn begin(&mut self, entry: QueueEntry) {
        let now = now_secs();
        self.pb.load(entry.video.clone(), entry.duration, now);
        let video = entry.video.clone();
        self.current = Some(entry);
        self.skip.reset();
        self.segments.clear();
        for m in self.members.values_mut() {
            m.ready_for = None;
            m.state = MemberState::Loading;
        }
        self.start_pending = true;
        self.hold = false;
        self.start_deadline = None;
        if self.status_of(&video).playable() {
            self.start_deadline = Some(self.ready_deadline());
        }
        self.spawn_prepare(video.clone());
        if self.shorts.is_none() {
            self.spawn_segments(video);
        }
        self.broadcast_playback();
        self.broadcast_members();
    }

    async fn advance(&mut self) {
        match self.queue.pop_front() {
            Some(next) => {
                self.load_entry(next).await;
                self.broadcast_queue();
                self.persist_queue().await;
            }
            None => {
                if let Some(prev) = self.current.take() {
                    self.show_nothing();
                    self.deps.media.released(self.row.id, &prev.video);
                    self.push_history(prev).await;
                    self.sync_access();
                    self.persist_playback().await;
                }
            }
        }
    }

    async fn at_end(&mut self) {
        if self.shorts.is_some() {
            self.pb.seek(0.0, now_secs());
            self.broadcast_playback();
        } else {
            self.advance().await;
        }
    }

    fn show_nothing(&mut self) {
        self.current = None;
        self.pb = Playback::new(now_secs());
        self.start_pending = false;
        self.start_deadline = None;
        self.segments.clear();
        self.broadcast_playback();
        self.broadcast_members();
    }

    // ---------- Shorts ----------

    fn shorts_info(&self) -> Option<ShortsInfo> {
        if self.shorts.is_none() && self.shorts_next.is_none() {
            return None;
        }
        let s = self.shorts.as_ref();
        Some(ShortsInfo {
            topic: s.map(|s| s.topic.to_string()),
            loading: self.shorts_next.is_some() || s.is_some_and(|s| s.waiting),
            back: s.is_some_and(|s| s.previous().is_some()),
            next: s.and_then(|s| s.next()).map(|m| m.id.as_str().to_string()),
        })
    }

    fn broadcast_shorts(&self) {
        self.broadcast(ServerMsg::Shorts { shorts: self.shorts_info() });
    }

    fn fill_shorts(&self, s: &mut Shorts) {
        let run = s.run;
        if let Some(start) = s.page_to_fetch() {
            let (topic, media, tx) = (s.topic.clone(), self.deps.media.clone(), self.self_tx.clone());
            tokio::spawn(async move {
                let result = media.shorts(&topic, start, PAGE).await;
                let _ = tx.send(Cmd::ShortsPage { run, result }).await;
            });
        }
        for video in s.start_preparing() {
            let (media, tx) = (self.deps.media.clone(), self.self_tx.clone());
            tokio::spawn(async move {
                let meta = media.lookup(&YtRef::Video(video.clone())).await.ok().and_then(|m| m.into_iter().next());
                let duration = match meta {
                    Some(m) if media.prepare(&video).await.playable() => Some(m.duration),
                    _ => None,
                };
                let _ = tx.send(Cmd::ShortsPrepared { run, video, duration }).await;
            });
        }
    }

    fn shorts_of(&mut self, run: u64) -> Option<&mut Shorts> {
        [&mut self.shorts, &mut self.shorts_next].into_iter().flatten().find(|s| s.run == run)
    }

    async fn on_shorts_page(&mut self, run: u64, result: Result<Vec<VideoMeta>, String>) {
        let mut seen = std::mem::take(&mut self.shorts_seen);
        let mut failed = None;
        if let Some(s) = self.shorts_of(run) {
            match result {
                Ok(page) if page.is_empty() && s.is_empty() => failed = Some(format!("Keine Shorts gefunden für {}", s.topic)),
                Ok(page) => s.append(page, &mut seen),
                Err(e) => {
                    s.fetch_failed();
                    if s.waiting && s.next().is_none() {
                        failed = Some(format!("Shorts konnten nicht geladen werden: {e}"));
                    }
                }
            }
        }
        self.shorts_seen = seen;
        match failed {
            Some(message) => self.shorts_failed(run, message).await,
            None => self.go_on_with_shorts(run).await,
        }
    }

    async fn on_short_prepared(&mut self, run: u64, video: VideoId, duration: Option<f64>) {
        let Some(s) = self.shorts_of(run) else { return };
        s.prepared(&video, duration);
        if s.waiting && s.refused() {
            self.shorts_failed(run, "YouTube liefert gerade keine Shorts. Versuch es später nochmal.".into()).await;
        } else {
            self.go_on_with_shorts(run).await;
        }
    }

    async fn shorts_failed(&mut self, run: u64, message: String) {
        self.broadcast(ServerMsg::Error { message });
        if self.shorts_next.as_ref().is_some_and(|s| s.run == run) {
            self.shorts_next = None;
            self.broadcast_shorts();
        } else {
            self.end_shorts().await;
        }
    }

    async fn go_on_with_shorts(&mut self, run: u64) {
        if self.shorts_next.as_ref().is_some_and(|s| s.run == run && s.next().is_some()) {
            self.start_shorts();
        }
        if self.shorts.as_ref().is_some_and(|s| s.run == run) {
            if self.shorts.as_ref().is_some_and(|s| s.waiting) {
                self.next_short().await;
            } else {
                self.shorts_changed();
            }
        } else if let Some(mut s) = self.shorts_next.take() {
            self.fill_shorts(&mut s);
            self.shorts_next = Some(s);
        }
    }

    fn offer_again(&mut self, s: &Shorts) {
        for id in s.unwatched() {
            self.shorts_seen.remove(id);
        }
    }

    fn start_shorts(&mut self) {
        let Some(mut next) = self.shorts_next.take() else { return };
        match self.shorts.take() {
            Some(old) => {
                self.offer_again(&old);
                self.system(format!("{} hat die Shorts auf {} umgestellt", next.by, next.topic));
                next.resume = old.resume;
            }
            None => {
                self.system(format!("{} hat Shorts gestartet ({})", next.by, next.topic));
                next.resume = self.current.clone().map(|entry| Resume {
                    entry,
                    position: self.pb.position_at(now_secs()),
                    playing: self.pb.playing || self.start_pending,
                });
            }
        }
        self.shorts = Some(next);
    }

    fn shorts_changed(&mut self) {
        let before = self.shorts.as_ref().and_then(|s| s.next()).map(|m| m.id.clone());
        if let Some(mut s) = self.shorts.take() {
            self.fill_shorts(&mut s);
            self.shorts = Some(s);
        }
        if before.is_some() || self.shorts.as_ref().is_some_and(|s| s.waiting) {
            self.sync_access();
        }
        self.broadcast_shorts();
    }

    async fn next_short(&mut self) {
        match self.shorts.as_mut().and_then(|s| s.step()) {
            Some(m) => self.play_short(m).await,
            None => self.shorts_changed(),
        }
        if self.shorts.as_ref().is_some_and(|s| s.waiting && s.refused()) {
            let run = self.shorts.as_ref().map_or(0, |s| s.run);
            self.shorts_failed(run, "YouTube liefert gerade keine Shorts. Versuch es später nochmal.".into()).await;
        }
    }

    async fn play_short(&mut self, m: VideoMeta) {
        let Some(topic) = self.shorts.as_ref().map(|s| s.topic.to_string()) else { return };
        let entry = QueueEntry { id: self.queue.new_id(), video: m.id, title: m.title, duration: m.duration, added_by: topic };
        // browsers only know the status of videos in the room; without it they would show "wird vorbereitet"
        self.broadcast(ServerMsg::Media { video: entry.video.as_str().to_string(), status: self.status_of(&entry.video) });
        if let Some(p) = self.current.take().filter(|p| p.video != entry.video) {
            self.deps.media.released(self.row.id, &p.video);
            self.media_status.remove(&p.video);
        }
        self.sync_access();
        self.shorts_changed();
        self.begin(entry);
        self.sync_access();
        self.persist_playback().await;
    }

    async fn step_short(&mut self, back: bool) {
        let Some(s) = self.shorts.as_mut().filter(|s| s.may_step()) else { return };
        if !back {
            self.next_short().await;
        } else if let Some(m) = s.step_back() {
            self.play_short(m).await;
        }
    }

    async fn skip_broken_short(&mut self) {
        let broken = |s: MediaStatus| matches!(s, MediaStatus::Failed { .. } | MediaStatus::NotStreamable { .. });
        if !self.current.as_ref().is_some_and(|c| broken(self.status_of(&c.video))) {
            return;
        }
        let Some(s) = self.shorts.as_mut().filter(|s| !s.waiting) else { return };
        s.drop_current();
        self.next_short().await;
    }

    /// Back to the video that was on before, at the same position.
    async fn end_shorts(&mut self) {
        self.shorts_next = None;
        let Some(s) = self.shorts.take() else {
            self.broadcast_shorts();
            return;
        };
        self.offer_again(&s);
        self.broadcast_shorts();
        if let Some(c) = self.current.take() {
            self.deps.media.released(self.row.id, &c.video);
            self.media_status.remove(&c.video);
        }
        if let Some(r) = s.resume {
            self.begin(r.entry);
            self.pb.seek(r.position, now_secs());
            if !r.playing {
                self.start_pending = false;
                self.start_deadline = None;
            }
            self.broadcast_playback();
        } else if let Some(next) = self.queue.pop_front() {
            self.begin(next);
            self.broadcast_queue();
            self.persist_queue().await;
        } else {
            self.show_nothing();
        }
        self.sync_access();
        self.persist_playback().await;
        self.prefetch_next();
    }

    fn maybe_start(&mut self) {
        if !self.start_pending || self.members.is_empty() {
            return;
        }
        let Some(cur) = self.current.as_ref().map(|c| c.video.clone()) else { return };
        if !self.status_of(&cur).playable() {
            return;
        }
        let all_ready = self.members.values().all(|m| m.ready_for.as_ref() == Some(&cur));
        let timed_out = self.start_deadline.is_some_and(|d| Instant::now() >= d);
        if all_ready || timed_out {
            self.start_pending = false;
            self.start_deadline = None;
            self.pb.play(now_secs());
            self.broadcast_playback();
        }
    }

    /// Pauses a running video until everyone is ready, `wait` at most. A paused video stays paused.
    fn hold(&mut self, now: f64, wait: Duration) {
        if !self.pb.playing && !(self.start_pending && self.hold) {
            return;
        }
        self.pb.pause(now);
        self.start_pending = true;
        self.hold = true;
        self.start_deadline = Some(Instant::now() + wait);
    }

    async fn do_skip(&mut self, seg: Segment) {
        let now = now_secs();
        let from = self.pb.position_at(now);
        match skip_outcome(&seg, self.pb.duration) {
            SkipOutcome::SeekTo(to) => {
                self.pb.seek(to, now);
                self.broadcast(ServerMsg::Skipped { uuid: seg.uuid.clone(), category: seg.category.clone(), from: seg.start, to });
                self.broadcast_playback();
            }
            SkipOutcome::Advance => {
                self.broadcast(ServerMsg::Skipped { uuid: seg.uuid.clone(), category: seg.category.clone(), from: seg.start, to: self.pb.duration });
                self.advance().await;
            }
        }
        let secs = (seg.end - from.max(seg.start)).max(0.0).round();
        self.system(format!("{} übersprungen ({secs} s)", category_name(&seg.category)));
    }

    fn next_wake(&self) -> Instant {
        let now_i = Instant::now();
        let now = now_secs();
        let mut wake = now_i + Duration::from_secs(3600);
        let mut consider = |secs_from_now: f64| {
            let d = Duration::from_secs_f64(secs_from_now.clamp(0.0, 3600.0));
            wake = wake.min(now_i + d);
        };
        if self.pb.playing && self.pb.video.is_some() {
            let pos = self.pb.position_at(now);
            if let Some(seg) = self.skip.next_skip(&self.room_segments(), pos) {
                consider(seg.start - pos);
            }
            if self.pb.duration > 0.0 {
                let raw = self.pb.position + (now - self.pb.updated_at);
                consider(self.pb.duration + END_GRACE - raw);
            }
            consider((self.last_persist + PERSIST_EVERY).saturating_duration_since(now_i).as_secs_f64());
        }
        if let Some(d) = self.start_deadline {
            consider(d.saturating_duration_since(now_i).as_secs_f64());
        }
        if let Some(e) = self.empty_since {
            consider((e + IDLE_SHUTDOWN).saturating_duration_since(now_i).as_secs_f64());
        }
        wake
    }

    async fn tick(&mut self) {
        while let Some(id) = self.members.values().find(|m| m.lagging.load(Ordering::Relaxed)).map(|m| m.id) {
            tracing::debug!("[{}] {} kommt nicht mehr mit und wird neu verbunden", self.row.name, self.name_of(id));
            self.leave(id).await;
        }
        let now = now_secs();
        if self.pb.playing && self.pb.video.is_some() {
            let pos = self.pb.position_at(now);
            let due = self.skip.next_skip(&self.room_segments(), pos).filter(|s| s.start <= pos + 0.05).cloned();
            if let Some(seg) = due {
                self.do_skip(seg).await;
            } else if self.pb.duration > 0.0 && self.pb.position + (now - self.pb.updated_at) >= self.pb.duration + END_GRACE {
                self.at_end().await;
            } else if self.last_persist.elapsed() >= PERSIST_EVERY {
                self.persist_playback().await;
            }
        }
        self.skip_broken_short().await;
        self.maybe_start();
        if self.members.is_empty() && self.empty_since.is_some_and(|e| e.elapsed() >= IDLE_SHUTDOWN) {
            self.persist_playback().await;
            // an empty room no longer holds its video in the cache
            self.deps.access.set_current(self.row.id, None);
            tracing::info!("[{}] Raum ist leer und schläft", self.row.name);
            self.exit = true;
        }
    }

    fn on_media(&mut self, video: VideoId, status: MediaStatus) {
        if !self.in_room(&video) {
            return;
        }
        self.media_status.insert(video.clone(), status.clone());
        let is_current = self.current.as_ref().is_some_and(|c| c.video == video);
        if is_current && status.playable() && self.start_pending && self.start_deadline.is_none() {
            self.start_deadline = Some(self.ready_deadline());
        }
        self.broadcast(ServerMsg::Media { video: video.as_str().to_string(), status });
        self.maybe_start();
    }

    // ---------- commands ----------

    async fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Join { info, out, reply } => {
                let r = self.join(info, out).await;
                let _ = reply.send(r);
            }
            Cmd::Leave { member } => self.leave(member).await,
            Cmd::Client { member, msg } => {
                if self.members.contains_key(&member) {
                    self.client(member, msg).await;
                }
            }
            Cmd::Lookup { member, by, result } => self.on_lookup(member, by, result).await,
            Cmd::Prepared { video, status } => self.on_media(video, status),
            Cmd::ShortsPage { run, result } => self.on_shorts_page(run, result).await,
            Cmd::ShortsPrepared { run, video, duration } => self.on_short_prepared(run, video, duration).await,
            Cmd::Segments { video, segments } => {
                if self.current.as_ref().is_some_and(|c| c.video == video) {
                    self.segments = segments;
                    // a person already watching inside a segment (e.g. after a restart) keeps watching it
                    if !self.start_pending {
                        let pos = self.pb.position_at(now_secs());
                        let segs = self.room_segments();
                        self.skip.on_manual_seek(&segs, pos);
                    }
                    self.broadcast(ServerMsg::Segments { video: video.as_str().to_string(), segments: self.room_segments() });
                }
            }
            Cmd::InviteChanged { token } => {
                self.row.invite_token = token;
                // members who are inside keep their access across reconnects
                self.broadcast(ServerMsg::Invite { url: self.invite_url() });
            }
            Cmd::Reload => {
                let id = self.row.id;
                if let Ok(Some(row)) = self.deps.db.call(move |c| q::room_by_id(c, id)).await {
                    let code_changed = row.join_code != self.row.join_code;
                    self.row.shared = row.shared;
                    self.row.listed = row.listed;
                    self.row.password_hash = row.password_hash;
                    self.row.join_code = row.join_code;
                    self.broadcast(ServerMsg::Room { room: self.room_info() });
                    if code_changed {
                        for m in self.members.values().filter(|m| m.owner || m.admin) {
                            m.send(ServerMsg::JoinCode { code: self.row.join_code.clone() });
                        }
                    }
                }
            }
            Cmd::JellyfinChanged => {
                let ids: Vec<u64> = self.members.keys().copied().collect();
                for id in ids {
                    self.send_jellyfin(id);
                }
            }
            Cmd::SharedChanged { shared } => {
                self.row.shared = shared;
                self.broadcast(ServerMsg::Room { room: self.room_info() });
            }
            Cmd::Delete => {
                for m in self.members.values() {
                    m.send(ServerMsg::Deleted);
                    self.deps.access.revoke(&m.sid, m.exp);
                }
                self.members.clear();
                self.deps.access.remove_room(self.row.id);
                self.online.store(0, Ordering::SeqCst);
                self.exit = true;
            }
        }
    }

    async fn join(&mut self, info: JoinInfo, out: mpsc::Sender<ServerMsg>) -> Result<u64, String> {
        let uid = info.discord.as_ref().map(|(uid, _)| *uid);
        let owner = uid.is_some_and(|u| u == self.row.owner_id && u != 0)
            || (self.row.owner_guest.is_some() && self.row.owner_guest == info.guest_key);
        let admin = info.admin && uid.is_some();
        if !owner && !admin
            && let Some(b) = self.bans.iter().find(|b| b.client_id == info.client_id || (b.discord_id.is_some() && b.discord_id == uid))
        {
            return Err(if b.reason.is_empty() { BANNED.into() } else { format!("{BANNED} Grund: {}", b.reason) });
        }
        if let Some((client, since)) = self.resume_for.take()
            && client == info.client_id
            && since.elapsed() < RESUME_GRACE
            && self.current.is_some()
            && !self.pb.playing
        {
            self.pb.play(now_secs());
        }
        let taken: Vec<&str> = self.members.values().map(|m| m.name.as_str()).collect();
        let name = dedupe_name(&info.name, &taken);
        self.next_member += 1;
        let id = self.next_member;
        let sid = random_token();
        let (token, exp) = self.sign_token(&sid);
        let avatar = info
            .discord
            .as_ref()
            .and_then(|(uid, hash)| hash.as_ref().map(|h| self.deps.cfg.url(&format!("/avatar/{uid}/{h}"))));
        let member = Member {
            id,
            name: name.clone(),
            avatar,
            client_id: info.client_id,
            discord: info.discord.is_some(),
            discord_id: uid,
            admin,
            owner,
            egg: false,
            sid,
            exp,
            state: MemberState::Loading,
            ready_for: None,
            out,
            ip: info.ip,
            cmd_limit: None,
            chat_limit: None,
            react_limit: None,
            lagging: AtomicBool::new(false),
        };
        self.members.insert(id, member);
        self.online.store(self.members.len(), Ordering::SeqCst);
        self.empty_since = None;
        self.touch().await;
        let welcome = ServerMsg::Welcome {
            build: crate::web::build_id().to_string(),
            you: id,
            owner,
            name: name.clone(),
            room: self.room_info(),
            members: self.members_info(),
            playback: self.pb.clone(),
            current: self.current.clone(),
            queue: self.queue.entries.clone(),
            history: self.history.iter().cloned().collect(),
            chat: self.chat.iter().cloned().collect(),
            log: self.log.iter().cloned().collect(),
            media_token: token,
            token_exp: exp,
            server_time: now_secs(),
            media: self.media_entries(),
            segments: self.room_segments(),
            invite: owner.then(|| self.invite_url()),
            bans: (owner || admin).then(|| self.ban_list()),
            join_code: (owner || admin).then(|| self.row.join_code.clone()),
            shorts: self.shorts_info(),
        };
        self.send_to(id, welcome);
        self.send_jellyfin(id);
        for m in self.members.values().filter(|m| m.id != id) {
            m.send(ServerMsg::Members { members: self.members_info() });
        }
        self.system(format!("{name} ist beigetreten"));
        Ok(id)
    }

    async fn leave(&mut self, member: u64) {
        let Some(m) = self.members.remove(&member) else { return };
        self.online.store(self.members.len(), Ordering::SeqCst);
        self.broadcast_members();
        self.system(format!("{} hat den Raum verlassen", m.name));
        if self.members.is_empty() {
            let holding = self.start_pending && self.hold;
            if self.pb.playing || holding {
                if holding {
                    self.start_pending = false;
                    self.start_deadline = None;
                }
                self.pb.pause(now_secs());
                self.resume_for = Some((m.client_id.clone(), Instant::now()));
            }
            self.empty_since = Some(Instant::now());
            self.persist_playback().await;
            self.touch().await;
        } else {
            self.maybe_start();
        }
    }

    async fn on_lookup(&mut self, member: u64, by: String, result: Result<Vec<VideoMeta>, String>) {
        let metas = match result {
            Ok(m) if m.is_empty() => {
                self.error(member, "Keine Videos gefunden");
                return;
            }
            Ok(m) => m,
            Err(e) => {
                self.error(member, &format!("Video konnte nicht geladen werden: {e}"));
                return;
            }
        };
        let room_left = QUEUE_MAX.saturating_sub(self.queue.entries.len());
        if room_left == 0 {
            self.error(member, "Die Warteschlange ist voll");
            return;
        }
        let count = metas.len().min(room_left);
        let first_title = metas[0].title.clone();
        for m in metas.into_iter().take(count) {
            self.queue.push(m.id, m.title, m.duration, by.clone());
        }
        if self.current.is_none() {
            if let Some(e) = self.queue.pop_front() {
                self.load_entry(e).await;
            }
        } else {
            self.prefetch_next();
        }
        self.broadcast_queue();
        self.persist_queue().await;
        self.sync_access();
        if count == 1 {
            self.system(format!("{by} hat „{first_title}“ hinzugefügt"));
        } else {
            self.system(format!("{by} hat {count} Videos hinzugefügt"));
        }
    }

    async fn client(&mut self, id: u64, msg: ClientMsg) {
        let now = now_secs();
        let is_control = !matches!(
            msg,
            ClientMsg::Chat { .. }
                | ClientMsg::React { .. }
                | ClientMsg::Status { .. }
                | ClientMsg::RefreshToken
                | ClientMsg::Ping { .. }
                | ClientMsg::Hello { .. }
        );
        if is_control {
            let ok = self.members.get_mut(&id).is_some_and(|m| self.deps.limits.allow_own(Limit::Commands, &mut m.cmd_limit));
            if !ok {
                self.error(id, "Zu viele Befehle");
                return;
            }
        }
        if matches!(msg, ClientMsg::Add { .. }) && !self.members.get(&id).is_some_and(|m| self.deps.limits.allow(Limit::Add, m.ip)) {
            self.error(id, "Zu viele neue Videos – warte kurz");
            return;
        }
        let name = self.name_of(id);
        match msg {
            ClientMsg::Hello { .. } | ClientMsg::Ping { .. } => {}
            ClientMsg::Egg => {
                if self.members.get_mut(&id).is_some_and(|m| !std::mem::replace(&mut m.egg, true)) {
                    self.broadcast_members();
                }
            }
            ClientMsg::Play => {
                if self.pb.video.is_some() && !self.pb.playing {
                    self.start_pending = false;
                    self.start_deadline = None;
                    self.pb.play(now);
                    self.broadcast_playback();
                    self.system(format!("{name} hat die Wiedergabe gestartet"));
                }
            }
            ClientMsg::Pause => {
                if self.pb.playing || self.start_pending {
                    self.start_pending = false;
                    self.start_deadline = None;
                    self.pb.pause(now);
                    self.broadcast_playback();
                    self.persist_playback().await;
                    self.system(format!("{name} hat pausiert"));
                }
            }
            ClientMsg::Seek { pos } => {
                if self.pb.video.is_some() && pos.is_finite() {
                    // everyone loads the new position before it goes on: nobody misses anything
                    self.hold(now, self.deps.ready_timeout);
                    if self.start_pending {
                        for m in self.members.values_mut() {
                            m.ready_for = None;
                        }
                    }
                    self.pb.seek(pos, now);
                    let segs = self.room_segments();
                    self.skip.on_manual_seek(&segs, self.pb.position);
                    self.broadcast_playback();
                    self.system(format!("{name} hat auf {} gespult", fmt_time(self.pb.position)));
                }
            }
            ClientMsg::Next if self.shorts.is_some() => self.step_short(false).await,
            ClientMsg::Next => {
                if self.current.is_some() {
                    self.system(format!("{name} hat das Video übersprungen"));
                    self.advance().await;
                }
            }
            ClientMsg::PlayNow { entry } => {
                if let Some(e) = self.queue.take(entry) {
                    let title = e.title.clone();
                    self.shorts_next = None;
                    if let Some(s) = self.shorts.take() {
                        self.offer_again(&s);
                        if let Some(c) = self.current.take() {
                            self.deps.media.released(self.row.id, &c.video);
                        }
                        if let Some(r) = s.resume {
                            self.push_history(r.entry).await;
                        }
                        self.broadcast_shorts();
                    }
                    self.load_entry(e).await;
                    self.broadcast_queue();
                    self.persist_queue().await;
                    self.system(format!("{name} spielt „{title}“ jetzt ab"));
                }
            }
            ClientMsg::Add { url } if crate::jellyfin::link_item(&url).is_some() => {
                if !self.site_admin(id) {
                    self.error(id, JELLYFIN_ADMINS_ONLY);
                    return;
                }
                let item = crate::jellyfin::link_item(&url).unwrap_or_default();
                let media = self.deps.media.clone();
                let tx = self.self_tx.clone();
                tokio::spawn(async move {
                    let result = media.jellyfin_videos(&item).await;
                    let _ = tx.send(Cmd::Lookup { member: id, by: name, result }).await;
                });
            }
            ClientMsg::Add { url } => match VideoId::parse(url.trim()).filter(|v| !v.is_youtube()).map(YtRef::Video).or_else(|| parse_youtube_url(&url)) {
                None => self.error(id, "Ungültiger YouTube-Link"),
                Some(YtRef::Video(v)) if !v.is_youtube() && !self.site_admin(id) => self.error(id, JELLYFIN_ADMINS_ONLY),
                Some(r) => {
                    let media = self.deps.media.clone();
                    let tx = self.self_tx.clone();
                    tokio::spawn(async move {
                        let result = media.lookup(&r).await;
                        let _ = tx.send(Cmd::Lookup { member: id, by: name, result }).await;
                    });
                }
            },
            ClientMsg::Remove { entry } => {
                if let Some(e) = self.queue.remove(entry) {
                    self.broadcast_queue();
                    self.persist_queue().await;
                    self.sync_access();
                    self.system(format!("{name} hat „{}“ entfernt", e.title));
                }
            }
            ClientMsg::Move { entry, to } => {
                self.queue.move_to(entry, to);
                self.broadcast_queue();
                self.persist_queue().await;
                self.prefetch_next();
            }
            ClientMsg::Requeue { video } => {
                let item = self.history.iter().find(|h| h.video == video).cloned();
                if let (Some(h), Some(v)) = (item, VideoId::parse(&video)) {
                    if !v.is_youtube() && !self.site_admin(id) {
                        self.error(id, JELLYFIN_ADMINS_ONLY);
                        return;
                    }
                    self.on_lookup(id, name, Ok(vec![VideoMeta { id: v, title: h.title, duration: h.duration }])).await;
                }
            }
            ClientMsg::AudioSwitch => {
                let jellyfin = self.current.as_ref().is_some_and(|c| !c.video.is_youtube());
                if !jellyfin {
                    return;
                }
                if self.pb.playing {
                    // everyone waits until this viewer is back; longer than usual because Jellyfin
                    // begins a new transcoding
                    self.hold(now, self.deps.ready_timeout * 3);
                    self.broadcast_playback();
                    self.persist_playback().await;
                }
                if let Some(m) = self.members.get_mut(&id) {
                    m.ready_for = None;
                    m.state = MemberState::Loading;
                }
                self.broadcast_members();
                self.system(format!("{name} wechselt die Tonspur, alle warten kurz"));
            }
            ClientMsg::Shorts { topic } => {
                let Some(topic) = ShortsTopic::parse(&topic) else {
                    self.error(id, "Das geht nicht als Thema. Nimm einen Hashtag wie #katzen oder einen Kanal wie @name.");
                    return;
                };
                if !self.members.get(&id).is_some_and(|m| self.deps.limits.allow(Limit::Add, m.ip)) {
                    self.error(id, "Zu viele neue Videos – warte kurz");
                    return;
                }
                self.shorts_run += 1;
                let mut next = Shorts::new(topic, self.shorts_run, name);
                self.fill_shorts(&mut next);
                self.shorts_next = Some(next);
                self.broadcast_shorts();
            }
            ClientMsg::ShortsStep { from, back } => {
                if self.current.as_ref().is_some_and(|c| c.video.as_str() == from) {
                    self.step_short(back).await;
                }
            }
            ClientMsg::ShortsEnd => {
                if self.shorts.is_some() {
                    self.system(format!("{name} hat die Shorts beendet"));
                }
                self.end_shorts().await;
            }
            ClientMsg::Status { state, video } => {
                let cur = self.current.as_ref().map(|c| c.video.clone());
                let mut changed = false;
                if let Some(m) = self.members.get_mut(&id) {
                    changed = m.state != state;
                    m.state = state;
                    let matches = video.as_deref().is_some() && video.as_deref() == cur.as_ref().map(|v| v.as_str());
                    // during a hold everyone is paused: "playing" is from before it
                    let holding = self.start_pending && self.hold;
                    if (state == MemberState::Ready || (state == MemberState::Playing && !holding)) && matches {
                        m.ready_for = cur;
                    }
                }
                if changed {
                    self.broadcast_members();
                }
                self.maybe_start();
            }
            ClientMsg::Ended { video } => {
                let matches = self.current.as_ref().is_some_and(|c| c.video.as_str() == video);
                if matches && self.pb.duration > 0.0 && self.pb.position_at(now) >= self.pb.duration - 1.0 {
                    self.at_end().await;
                }
            }
            ClientMsg::React { emote } => {
                // clients only draw names they know as emotes, so the server checks the shape only
                let valid = !emote.is_empty() && emote.chars().count() <= 100 && !emote.chars().any(|c| c.is_whitespace() || c.is_control());
                // too fast: dropped without a message, nobody needs an error toast for this
                if valid && self.members.get_mut(&id).is_some_and(|m| self.deps.limits.allow_own(Limit::Reactions, &mut m.react_limit)) {
                    self.broadcast(ServerMsg::Reaction { from: name, emote });
                }
            }
            ClientMsg::Chat { text } => {
                let text = text.trim().to_string();
                if text.is_empty() {
                    return;
                }
                if text.chars().count() > 500 {
                    self.error(id, "Nachricht zu lang (höchstens 500 Zeichen)");
                    return;
                }
                let Some(member) = self.members.get_mut(&id) else { return };
                if !self.deps.limits.allow_own(Limit::Chat, &mut member.chat_limit) {
                    self.error(id, "Nicht so schnell!");
                    return;
                }
                let avatar = member.avatar.clone();
                self.push_chat(name, avatar, text, None);
            }
            ClientMsg::Gif { slug, url, width, height } => {
                let Some(gif) = Gif::checked(slug, url, width, height) else {
                    self.error(id, "Dieses GIF geht nicht");
                    return;
                };
                let Some(member) = self.members.get_mut(&id) else { return };
                if !self.deps.limits.allow_own(Limit::Chat, &mut member.chat_limit) {
                    self.error(id, "Nicht so schnell!");
                    return;
                }
                let avatar = member.avatar.clone();
                self.push_chat(name, avatar, String::new(), Some(gif));
            }
            ClientMsg::Rename { name: new } => match validate_name(&new) {
                Err(e) => self.error(id, &e.to_string()),
                Ok(new) => {
                    let taken: Vec<&str> = self.members.values().filter(|m| m.id != id).map(|m| m.name.as_str()).collect();
                    let new = dedupe_name(&new, &taken);
                    if new != name {
                        if let Some(m) = self.members.get_mut(&id) {
                            m.name = new.clone();
                        }
                        self.send_to(id, ServerMsg::Renamed { name: new.clone() });
                        self.broadcast_members();
                        self.system(format!("{name} heißt jetzt {new}"));
                    }
                }
            },
            ClientMsg::UndoSkip { uuid } => {
                if let Some(seg) = self.segments.iter().find(|s| s.uuid == uuid).cloned() {
                    self.skip.suppress(&uuid);
                    if self.current.is_some() {
                        self.pb.seek(seg.start, now);
                        self.broadcast_playback();
                        self.system(format!("{name} hat das Überspringen rückgängig gemacht"));
                    }
                }
            }
            ClientMsg::Download { video } => match VideoId::parse(&video).filter(|v| self.in_room(v)) {
                None => self.error(id, "Video nicht im Raum"),
                // Jellyfin videos are not downloaded: "try again" asks Jellyfin again
                Some(v) if !v.is_youtube() => self.spawn_prepare(v),
                Some(v) => {
                    if let Err(e) = self.deps.media.start_download(&v).await {
                        self.error(id, &e);
                    } else {
                        self.system(format!("{name} lädt ein Video herunter"));
                    }
                }
            },
            ClientMsg::CancelDownload { video } => {
                if let Some(v) = VideoId::parse(&video).filter(|v| self.in_room(v)) {
                    self.deps.media.cancel_download(&v);
                }
            }
            ClientMsg::Kick { member, reason, ban } => {
                if !self.is_moderator(id) {
                    self.error(id, "Nur der Raumbesitzer darf das");
                    return;
                }
                if member == id || self.is_moderator(member) {
                    return;
                }
                let Some(target) = self.members.remove(&member) else { return };
                let reason = clean_reason(&reason);
                target.send(ServerMsg::Kicked { reason: (!reason.is_empty()).then(|| reason.clone()), banned: ban });
                self.deps.access.revoke(&target.sid, target.exp);
                self.online.store(self.members.len(), Ordering::SeqCst);
                if ban {
                    let (rid, did, cid, tname, r, now) =
                        (self.row.id, target.discord_id, target.client_id.clone(), target.name.clone(), reason.clone(), now_unix() as i64);
                    match self.deps.db.call(move |c| q::add_ban(c, rid, did, &cid, &tname, &r, now)).await {
                        Ok(ban_id) => self.bans.push(BanRow {
                            id: ban_id,
                            discord_id: target.discord_id,
                            client_id: target.client_id.clone(),
                            name: target.name.clone(),
                            reason: reason.clone(),
                            created_at: now,
                        }),
                        Err(e) => tracing::warn!("Bann speichern: {e:#}"),
                    }
                    self.send_bans();
                }
                self.broadcast_members();
                let verb = if ban { "gebannt" } else { "aus dem Raum entfernt" };
                match reason.is_empty() {
                    true => self.system(format!("{} wurde {verb}", target.name)),
                    false => self.system(format!("{} wurde {verb} ({reason})", target.name)),
                }
                self.maybe_start();
            }
            ClientMsg::Unban { ban } => {
                if !self.is_moderator(id) {
                    self.error(id, "Nur der Raumbesitzer darf das");
                    return;
                }
                let rid = self.row.id;
                if let Ok(true) = self.deps.db.call(move |c| q::remove_ban(c, rid, ban)).await
                    && let Some(pos) = self.bans.iter().position(|b| b.id == ban)
                {
                    let b = self.bans.remove(pos);
                    self.send_bans();
                    self.system(format!("Bann für {} aufgehoben", if b.name.is_empty() { "jemanden" } else { &b.name }));
                }
            }
            ClientMsg::SetCategories { categories } => {
                if !self.members.get(&id).is_some_and(|m| m.owner) {
                    self.error(id, "Nur der Raumbesitzer darf das");
                    return;
                }
                let mut cats: Vec<String> = Vec::new();
                for c in categories {
                    if ALL_CATEGORIES.contains(&c.as_str()) && !cats.contains(&c) {
                        cats.push(c);
                    }
                }
                let rid = self.row.id;
                let c2 = cats.clone();
                let _ = self.deps.db.call(move |c| q::set_categories(c, rid, &c2)).await;
                self.row.categories = cats;
                self.broadcast(ServerMsg::Room { room: self.room_info() });
                if let Some(cur) = &self.current {
                    self.broadcast(ServerMsg::Segments { video: cur.video.as_str().to_string(), segments: self.room_segments() });
                }
            }
            ClientMsg::RefreshToken => {
                if let Some(sid) = self.members.get(&id).map(|m| m.sid.clone()) {
                    let (token, exp) = self.sign_token(&sid);
                    if let Some(m) = self.members.get_mut(&id) {
                        m.exp = exp;
                    }
                    self.send_to(id, ServerMsg::Token { media_token: token, token_exp: exp });
                }
            }
        }
    }
}

async fn recv_media(rx: &mut Option<broadcast::Receiver<(VideoId, MediaStatus)>>) -> Option<(VideoId, MediaStatus)> {
    loop {
        let Some(r) = rx.as_mut() else { return std::future::pending().await };
        match r.recv().await {
            Ok(ev) => return Some(ev),
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => *rx = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fmt_time;

    #[test]
    fn time_format() {
        assert_eq!(fmt_time(30.0), "0:30");
        assert_eq!(fmt_time(754.0), "12:34");
        assert_eq!(fmt_time(3661.0), "1:01:01");
    }
}
