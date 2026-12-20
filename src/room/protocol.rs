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
    Hello { name: Option<String>, client_id: String, tab_id: String },
    Ping { c: f64 },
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
    /// An emote that flies over everyone's video for a moment.
    React { emote: String },
    Rename { name: String },
    UndoSkip { uuid: String },
    Download { video: String },
    CancelDownload { video: String },
    Kick { member: u64, relink: bool },
    SetCategories { categories: Vec<String> },
    RefreshToken,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RoomInfo {
    pub id: i64,
    pub name: String,
    pub categories: Vec<String>,
    /// Listed for every WatchMaster on their start page.
    pub shared: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MemberInfo {
    pub id: u64,
    pub name: String,
    pub avatar: Option<String>,
    pub owner: bool,
    pub discord: bool,
    pub admin: bool,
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
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HistoryItem {
    pub video: String,
    pub title: String,
    pub duration: f64,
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
    Room { room: RoomInfo },
    Renamed { name: String },
    Kicked,
    Deleted,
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
        let s = serde_json::to_string(&ServerMsg::Kicked).unwrap();
        assert_eq!(s, r#"{"t":"kicked"}"#);
    }
}
