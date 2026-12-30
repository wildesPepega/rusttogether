//! Settings the admin can change while the server runs: extra WatchMasters and retention times.
//! Stored in the database; the environment only supplies the defaults.

use std::collections::HashSet;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::config::Config;
use crate::db::{Db, q};

pub const KEY_CACHE_TTL: &str = "cache_ttl_minutes";
pub const KEY_ROOM_IDLE: &str = "room_idle_days";
pub const KEY_CLOUDFLARED: &str = "cloudflared";
/// "0": every Discord account may log in, not only WatchMasters.
pub const KEY_LOGIN_RESTRICTED: &str = "login_watchmasters_only";
/// JSON: event id to on/off, as far as the admin changed it.
pub const KEY_EVENTS: &str = "events";
/// Text of a `cookies.txt`. It is a login to a Google account and never leaves the server.
pub const KEY_YT_COOKIES: &str = "youtube_cookies";
pub const KEY_ROOM_CREATION: &str = "room_creation";
pub const KEY_KLIPY: &str = "klipy_key";
/// Shown instead of "rusttogether" in the page; empty = the default.
pub const KEY_APP_NAME: &str = "app_name";
pub const DEFAULT_APP_NAME: &str = "rusttogether";
pub const MAX_APP_NAME_CHARS: usize = 40;

/// Trims and joins inner whitespace. `None` for names that are too long or contain control characters.
pub fn clean_app_name(name: &str) -> Option<String> {
    if name.chars().any(|c| c.is_control() && !matches!(c, ' ' | '\t')) {
        return None;
    }
    let clean = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (clean.chars().count() <= MAX_APP_NAME_CHARS).then_some(clean)
}
pub const KEY_EMOTE_SETS: &str = "emote_sets";
/// Comma-separated Discord ids, set by the first-start setup.
pub const KEY_ADMINS: &str = "admin_ids";
pub const KEY_SETUP_DONE: &str = "setup_done";
/// The Discord app, when it was entered during the setup instead of the configuration.
pub const KEY_DISCORD_ID: &str = "discord_client_id";
pub const KEY_DISCORD_SECRET: &str = "discord_client_secret";
/// The Jellyfin server (admin page). The key never leaves the server.
pub const KEY_JF_URL: &str = "jellyfin_url";
pub const KEY_JF_KEY: &str = "jellyfin_key";
pub const KEY_JF_USER: &str = "jellyfin_user";
/// Shown on the admin page after a Quick Connect sign-in.
pub const KEY_JF_USER_NAME: &str = "jellyfin_user_name";
/// `room` (one audio track for everybody, chosen when adding) or `viewer` (everybody picks).
pub const KEY_JF_AUDIO: &str = "jellyfin_audio";
/// Mbit/s.
pub const KEY_JF_BITRATE: &str = "jellyfin_bitrate";
pub const DEFAULT_JF_BITRATE: u64 = 8;
pub const MAX_JF_BITRATE: u64 = 200;

/// Jellyfin as stored; empty strings mean "not set".
#[derive(Debug, Clone, Default)]
pub struct JellyfinSettings {
    pub url: String,
    pub key: String,
    pub user: String,
    pub audio_per_viewer: bool,
    /// Mbit/s.
    pub bitrate: u64,
    /// The Jellyfin user's name, when known (Quick Connect).
    pub user_name: String,
}

/// A usable Jellyfin connection.
#[derive(Debug, Clone)]
pub struct JellyfinConn {
    pub url: url::Url,
    pub key: String,
    pub user: String,
    pub audio_per_viewer: bool,
    /// bit/s.
    pub max_bitrate: u64,
}

/// At most this many extra 7TV emote sets.
pub const MAX_EMOTE_SETS: usize = 20;

/// Who may create rooms, set on the admin page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoomCreation {
    /// Admin, configured and added WatchMasters, Discord role.
    Watchmasters,
    /// Everybody logged in with Discord.
    Discord,
    /// Everybody, also without login (the room then belongs to the browser).
    Everyone,
}

impl RoomCreation {
    pub fn as_str(self) -> &'static str {
        match self {
            RoomCreation::Watchmasters => "watchmasters",
            RoomCreation::Discord => "discord",
            RoomCreation::Everyone => "everyone",
        }
    }

    fn parse(s: &str) -> Option<RoomCreation> {
        serde_json::from_value(serde_json::Value::String(s.to_string())).ok()
    }
}

/// Settings that are text: who creates rooms, the KLIPY key, extra 7TV emote sets.
#[derive(Debug, Clone)]
pub struct TextSettings {
    pub room_creation: RoomCreation,
    pub klipy_key: String,
    pub emote_sets: Vec<crate::emotes::EmoteSource>,
    /// Empty: `DEFAULT_APP_NAME`.
    pub app_name: String,
    /// Only people who may create rooms can log in; others only for the visit to one room.
    pub login_watchmasters_only: bool,
    /// Seasonal events the admin switched on or off.
    pub events: std::collections::BTreeMap<String, bool>,
}
/// Upper bounds the admin page accepts: one week for videos, one year for rooms.
pub const MAX_CACHE_TTL_MINUTES: u64 = 7 * 24 * 60;
pub const MAX_ROOM_IDLE_DAYS: u64 = 365;

pub struct LiveSettings {
    cache_ttl_secs: AtomicU64,
    room_idle_days: AtomicU64,
    cloudflared: AtomicBool,
    watchmasters: RwLock<HashSet<u64>>,
    text: RwLock<TextSettings>,
    admins: RwLock<Vec<u64>>,
    /// Discord client id and secret from the setup (used only when the configuration has none).
    discord_app: RwLock<(String, String)>,
    jellyfin: RwLock<JellyfinSettings>,
    youtube_cookies: RwLock<Option<String>>,
}

pub fn parse_ids(s: &str) -> Vec<u64> {
    s.split(',').filter_map(|p| p.trim().parse().ok()).filter(|id| *id > 0).collect()
}

fn stored(db_value: Option<String>, default: u64, max: u64) -> u64 {
    db_value
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v <= max)
        .unwrap_or(default)
}

impl LiveSettings {
    /// Database values where present, else the configured defaults.
    pub async fn load(cfg: &Config, db: &Db) -> anyhow::Result<LiveSettings> {
        let ((ttl, idle, wm, creation, klipy, sets), (admins, app_id, app_secret, app_name, tunnel, events, restricted), jf, cookies) = db
            .call(|c| {
                Ok((
                    (
                        q::setting(c, KEY_CACHE_TTL)?,
                        q::setting(c, KEY_ROOM_IDLE)?,
                        q::watchmasters(c)?,
                        q::setting(c, KEY_ROOM_CREATION)?,
                        q::setting(c, KEY_KLIPY)?,
                        q::setting(c, KEY_EMOTE_SETS)?,
                    ),
                    (
                        q::setting(c, KEY_ADMINS)?,
                        q::setting(c, KEY_DISCORD_ID)?,
                        q::setting(c, KEY_DISCORD_SECRET)?,
                        q::setting(c, KEY_APP_NAME)?,
                        q::setting(c, KEY_CLOUDFLARED)?,
                        q::setting(c, KEY_EVENTS)?,
                        q::setting(c, KEY_LOGIN_RESTRICTED)?,
                    ),
                    (
                        q::setting(c, KEY_JF_URL)?,
                        q::setting(c, KEY_JF_KEY)?,
                        q::setting(c, KEY_JF_USER)?,
                        q::setting(c, KEY_JF_AUDIO)?,
                        q::setting(c, KEY_JF_BITRATE)?,
                        q::setting(c, KEY_JF_USER_NAME)?,
                    ),
                    q::setting(c, KEY_YT_COOKIES)?,
                ))
            })
            .await?;
        let text = TextSettings {
            room_creation: creation.as_deref().and_then(RoomCreation::parse).unwrap_or(RoomCreation::Watchmasters),
            klipy_key: klipy.unwrap_or_default(),
            emote_sets: sets.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
            app_name: app_name.as_deref().and_then(clean_app_name).unwrap_or_default(),
            login_watchmasters_only: restricted.as_deref() != Some("0"),
            events: events.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
        };
        let ttl_minutes = stored(ttl, cfg.cache_ttl_secs / 60, MAX_CACHE_TTL_MINUTES.max(cfg.cache_ttl_secs / 60));
        let idle_days = stored(idle, cfg.room_idle_days, MAX_ROOM_IDLE_DAYS.max(cfg.room_idle_days));
        Ok(LiveSettings {
            cache_ttl_secs: AtomicU64::new(ttl_minutes.saturating_mul(60)),
            room_idle_days: AtomicU64::new(idle_days),
            cloudflared: AtomicBool::new(cfg.cloudflared.unwrap_or(tunnel.as_deref() == Some("true"))),
            watchmasters: RwLock::new(wm.into_iter().map(|(id, _, _)| id).collect()),
            text: RwLock::new(text),
            admins: RwLock::new(admins.as_deref().map(parse_ids).unwrap_or_default()),
            discord_app: RwLock::new((app_id.unwrap_or_default(), app_secret.unwrap_or_default())),
            jellyfin: RwLock::new(JellyfinSettings {
                url: jf.0.unwrap_or_default(),
                key: jf.1.unwrap_or_default(),
                user: jf.2.unwrap_or_default(),
                audio_per_viewer: jf.3.as_deref() == Some("viewer"),
                bitrate: stored(jf.4, DEFAULT_JF_BITRATE, MAX_JF_BITRATE).max(1),
                user_name: jf.5.unwrap_or_default(),
            }),
            youtube_cookies: RwLock::new(cookies),
        })
    }

    pub fn youtube_cookies(&self) -> Option<String> {
        self.youtube_cookies.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_youtube_cookies(&self, text: Option<String>) {
        *self.youtube_cookies.write().unwrap_or_else(|e| e.into_inner()) = text;
    }

    pub fn jellyfin_settings(&self) -> JellyfinSettings {
        self.jellyfin.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_jellyfin(&self, s: JellyfinSettings) {
        *self.jellyfin.write().unwrap_or_else(|e| e.into_inner()) = s;
    }

    /// The Jellyfin connection, when address, key and user are all set.
    pub fn jellyfin(&self) -> Option<JellyfinConn> {
        let s = self.jellyfin_settings();
        if s.key.is_empty() || s.user.is_empty() {
            return None;
        }
        let url = url::Url::parse(&s.url).ok()?;
        Some(JellyfinConn { url, key: s.key, user: s.user, audio_per_viewer: s.audio_per_viewer, max_bitrate: s.bitrate * 1_000_000 })
    }

    pub fn is_admin(&self, id: u64) -> bool {
        self.admins.read().unwrap_or_else(|e| e.into_inner()).contains(&id)
    }

    pub fn admins(&self) -> Vec<u64> {
        self.admins.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_admins(&self, ids: Vec<u64>) {
        *self.admins.write().unwrap_or_else(|e| e.into_inner()) = ids;
    }

    /// The Discord app: from the configuration, else the one entered during the setup.
    pub fn discord(&self, cfg: &crate::config::DiscordConfig) -> crate::config::DiscordConfig {
        let mut d = cfg.clone();
        if d.client_id.is_empty() || d.client_secret.is_empty() {
            let (id, secret) = self.discord_app.read().unwrap_or_else(|e| e.into_inner()).clone();
            d.client_id = id;
            d.client_secret = secret;
        }
        d
    }

    pub fn set_discord_app(&self, id: String, secret: String) {
        *self.discord_app.write().unwrap_or_else(|e| e.into_inner()) = (id, secret);
    }

    /// Cached videos and pictures are deleted this long after their last use (0 = keep).
    pub fn cache_ttl_secs(&self) -> u64 {
        self.cache_ttl_secs.load(Ordering::Relaxed)
    }

    /// Rooms nobody joined for this many days are deleted (0 = keep).
    pub fn room_idle_days(&self) -> u64 {
        self.room_idle_days.load(Ordering::Relaxed)
    }

    /// Visitors come through a cloudflared tunnel.
    pub fn cloudflared(&self) -> bool {
        self.cloudflared.load(Ordering::Relaxed)
    }

    pub fn set_cloudflared(&self, on: bool) {
        self.cloudflared.store(on, Ordering::Relaxed);
    }

    pub fn set_cache_ttl_minutes(&self, minutes: u64) {
        self.cache_ttl_secs.store(minutes.saturating_mul(60), Ordering::Relaxed);
    }

    pub fn set_room_idle_days(&self, days: u64) {
        self.room_idle_days.store(days, Ordering::Relaxed);
    }

    pub fn text(&self) -> TextSettings {
        self.text.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The name the page shows: the one from the setup or the admin page, else "rusttogether".
    pub fn app_name(&self) -> String {
        let t = self.text.read().unwrap_or_else(|e| e.into_inner());
        if t.app_name.is_empty() { DEFAULT_APP_NAME.to_string() } else { t.app_name.clone() }
    }

    pub fn room_creation(&self) -> RoomCreation {
        self.text.read().unwrap_or_else(|e| e.into_inner()).room_creation
    }

    pub fn update_text(&self, f: impl FnOnce(&mut TextSettings)) {
        f(&mut self.text.write().unwrap_or_else(|e| e.into_inner()));
    }

    /// Added on the admin page (not the configured allowlist).
    pub fn is_listed_watchmaster(&self, id: u64) -> bool {
        self.watchmasters.read().unwrap_or_else(|e| e.into_inner()).contains(&id)
    }

    pub fn set_watchmaster(&self, id: u64, listed: bool) {
        let mut set = self.watchmasters.write().unwrap_or_else(|e| e.into_inner());
        if listed {
            set.insert(id);
        } else {
            set.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_values_fall_back_to_defaults() {
        assert_eq!(stored(None, 60, 100), 60);
        assert_eq!(stored(Some("15".into()), 60, 100), 15);
        assert_eq!(stored(Some("0".into()), 60, 100), 0);
        assert_eq!(stored(Some("nope".into()), 60, 100), 60);
        assert_eq!(stored(Some("101".into()), 60, 100), 60);
    }
}
