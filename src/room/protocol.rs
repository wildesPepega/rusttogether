use serde::{Deserialize, Serialize};

use super::logic::{Playback, QueueEntry};
use crate::media::MediaStatus;
use crate::sponsorblock::Segment;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberState {
    Loading,
    Ready,
    Playing,
    Buffering,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    Hello {
        name: Option<String>,
        client_id: String,
        tab_id: String,
        /// For rooms with a password.
        #[serde(default)]
        password: Option<String>,
    },
    Ping { c: f64 },
    /// This viewer found all Easter eggs.
    Egg,
    Play,
    Pause,
    Seek { pos: f64 },
    Next,
    PlayNow { entry: u64 },
    Add { url: String },
    Remove { entry: u64 },
    Move { entry: u64, to: usize },
    Requeue { video: String },
    Status { state: MemberState, video: Option<String> },
    Ended { video: String },
    Chat { text: String },
    /// A GIF the sender picked from KLIPY (the browser searched KLIPY directly).
    Gif { slug: String, url: String, width: u32, height: u32 },
    /// An emote that flies over everyone's video for a moment.
    React { emote: String },
    Rename { name: String },
    UndoSkip { uuid: String },
    Download { video: String },
    CancelDownload { video: String },
    /// Owner or admin removes someone, optionally for good (`ban`), with an optional reason.
    Kick {
        member: u64,
        #[serde(default)]
        reason: String,
        #[serde(default)]
        ban: bool,
    },
    Unban { ban: i64 },
    SetCategories { categories: Vec<String> },
    RefreshToken,
    /// This viewer picked another Jellyfin audio track and reloads: everyone waits for them.
    AudioSwitch,
    /// Starts the Shorts for everyone, or changes their topic (`#tag`, `@channel`, empty for `#shorts`).
    Shorts { topic: String },
    /// `from` is the Short the sender saw: if the room has moved on, somebody else was faster.
    ShortsStep {
        from: String,
        #[serde(default)]
        back: bool,
    },
    ShortsEnd,
}

/// An entry of the room's ban list (only owners and admins get it).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BanInfo {
    pub id: i64,
    pub name: String,
    pub reason: String,
    pub at: i64,
    /// Recognized by Discord account (else only by browser).
    pub discord: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RoomInfo {
    pub id: i64,
    pub name: String,
    pub categories: Vec<String>,
    /// Listed for every WatchMaster on their start page.
    pub shared: bool,
    /// In the public room list.
    pub listed: bool,
    /// Joining needs a password.
    pub password: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MemberInfo {
    pub id: u64,
    pub name: String,
    pub avatar: Option<String>,
    pub owner: bool,
    pub discord: bool,
    pub admin: bool,
    /// Found all Easter eggs.
    pub egg: bool,
    /// There is no playback status while the room has no video.
    pub state: Option<MemberState>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChatLine {
    pub ts: f64,
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gif: Option<Gif>,
}

/// A KLIPY GIF in the chat: the media URL exactly as KLIPY delivered it (only KLIPY hosts).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Gif {
    pub slug: String,
    pub url: String,
    pub width: u32,
    pub height: u32,
}

impl Gif {
    /// `None` unless the URL is https on klipy.com (or a subdomain) and the rest looks sane.
    pub fn checked(slug: String, url: String, width: u32, height: u32) -> Option<Gif> {
        let ok_slug = (1..=200).contains(&slug.len()) && slug.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let u = url::Url::parse(&url).ok().filter(|_| url.len() <= 1000)?;
        let host = u.host_str()?;
        let ok_url = u.scheme() == "https" && (host == "klipy.com" || host.ends_with(".klipy.com")) && u.port().is_none();
        let ok_size = (1..=4000).contains(&width) && (1..=4000).contains(&height);
        (ok_slug && ok_url && ok_size).then_some(Gif { slug, url, width, height })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HistoryItem {
    pub video: String,
    pub title: String,
    pub duration: f64,
}

/// `None` in the messages: the room does not watch Shorts.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShortsInfo {
    /// `None` while the first ones are on their way.
    pub topic: Option<String>,
    pub loading: bool,
    /// There is one before the current one.
    pub back: bool,
    /// Ready to be loaded ahead.
    pub next: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MediaEntry {
    pub video: String,
    pub status: MediaStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
// Welcome is sent once per join; boxing it would only complicate matching.
#[allow(clippy::large_enum_variant)]
pub enum ServerMsg {
    Welcome {
        /// The server's build: a page from another one reloads itself.
        build: String,
        you: u64,
        owner: bool,
        name: String,
        room: RoomInfo,
        members: Vec<MemberInfo>,
        playback: Playback,
        current: Option<QueueEntry>,
        queue: Vec<QueueEntry>,
        history: Vec<HistoryItem>,
        chat: Vec<ChatLine>,
        /// Room events (joins, playback actions) – kept apart from the chat.
        log: Vec<ChatLine>,
        media_token: String,
        token_exp: u64,
        server_time: f64,
        media: Vec<MediaEntry>,
        segments: Vec<Segment>,
        invite: Option<String>,
        /// Only for owners and admins.
        bans: Option<Vec<BanInfo>>,
        /// Only for owners and admins.
        join_code: Option<String>,
        shorts: Option<ShortsInfo>,
    },
    Pong { c: f64, s: f64 },
    Playback { playback: Playback, current: Option<QueueEntry> },
    Queue { queue: Vec<QueueEntry> },
    History { history: Vec<HistoryItem> },
    Members { members: Vec<MemberInfo> },
    Chat { line: ChatLine },
    Log { line: ChatLine },
    Reaction { from: String, emote: String },
    Segments { video: String, segments: Vec<Segment> },
    Media { video: String, status: MediaStatus },
    Skipped { uuid: String, category: String, from: f64, to: f64 },
    Token { media_token: String, token_exp: u64 },
    Invite { url: String },
    /// New join code (only owners and admins get it).
    JoinCode { code: String },
    Room { room: RoomInfo },
    Renamed { name: String },
    Kicked { reason: Option<String>, banned: bool },
    /// The room has a password and none or a wrong one came with the hello.
    PasswordRequired { wrong: bool },
    Bans { bans: Vec<BanInfo> },
    Deleted,
    Shorts { shorts: Option<ShortsInfo> },
    /// What the room needs to know about Jellyfin; `enabled` is only ever true for site admins.
    Jellyfin { enabled: bool, audio_per_viewer: bool },
    Error { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_msgs_parse() {
        let m: ClientMsg = serde_json::from_str(r#"{"t":"seek","pos":12.5}"#).unwrap();
        assert_eq!(m, ClientMsg::Seek { pos: 12.5 });
        let m: ClientMsg = serde_json::from_str(r#"{"t":"status","state":"ready","video":"jNQXAC9IVRw"}"#).unwrap();
        assert_eq!(m, ClientMsg::Status { state: MemberState::Ready, video: Some("jNQXAC9IVRw".into()) });
        let m: ClientMsg = serde_json::from_str(r#"{"t":"refresh_token"}"#).unwrap();
        assert_eq!(m, ClientMsg::RefreshToken);
        assert!(serde_json::from_str::<ClientMsg>(r#"{"t":"nope"}"#).is_err());
    }

    #[test]
    fn server_msgs_tagged() {
        let s = serde_json::to_string(&ServerMsg::Pong { c: 1.0, s: 2.0 }).unwrap();
        assert_eq!(s, r#"{"t":"pong","c":1.0,"s":2.0}"#);
        let s = serde_json::to_string(&ServerMsg::Kicked { reason: None, banned: true }).unwrap();
        assert_eq!(s, r#"{"t":"kicked","reason":null,"banned":true}"#);
        let m: ClientMsg = serde_json::from_str(r#"{"t":"kick","member":3}"#).unwrap();
        assert_eq!(m, ClientMsg::Kick { member: 3, reason: String::new(), ban: false });
    }
}
