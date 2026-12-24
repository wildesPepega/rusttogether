use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension, params};

#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

#[derive(Debug, Clone, PartialEq)]
pub struct SessionRow {
    pub id: String,
    pub discord_id: u64,
    pub name: String,
    pub avatar: Option<String>,
    pub access_token: String,
    pub refresh_token: String,
    pub token_expires: i64,
    pub can_create: bool,
    pub role_checked_at: i64,
    pub expires_at: i64,
    /// Logged in for this room only (see `auth::session::may_log_in`).
    pub room_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoomRow {
    pub id: i64,
    pub owner_id: u64,
    pub name: String,
    pub invite_token: String,
    pub categories: Vec<String>,
    pub current: Option<StoredEntry>,
    pub position: f64,
    pub banned: Vec<String>,
    /// Listed for every WatchMaster, not only the owner.
    pub shared: bool,
    /// The owner's Discord display name, as of their last visit to the room list.
    pub owner_name: String,
    /// Shown in the public room list on the start page.
    pub listed: bool,
    /// Argon2 hash; set means everybody but owner and admin types the password to get in.
    pub password_hash: Option<String>,
    /// Six characters to join without the link, see [`new_join_code`].
    pub join_code: String,
    /// Rooms made without Discord login belong to this browser key (`owner_id` is then 0).
    pub owner_guest: Option<String>,
}

/// A person banned from a room: recognized by Discord id when they had one, else by browser id.
#[derive(Debug, Clone, PartialEq)]
pub struct BanRow {
    pub id: i64,
    pub discord_id: Option<u64>,
    pub client_id: String,
    pub name: String,
    pub reason: String,
    pub created_at: i64,
}

/// Join codes use no characters that are easy to mix up (0/O, 1/I).
const CODE_CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
pub const JOIN_CODE_LEN: usize = 6;

pub fn new_join_code(rng: &mut impl rand::Rng) -> String {
    use rand::RngExt;
    (0..JOIN_CODE_LEN).map(|_| CODE_CHARS[rng.random_range(0..CODE_CHARS.len())] as char).collect()
}

pub fn valid_join_code(code: &str) -> bool {
    code.len() == JOIN_CODE_LEN && code.bytes().all(|b| CODE_CHARS.contains(&b))
}

/// What people type: any case, spaces and dashes allowed.
pub fn normalize_join_code(input: &str) -> Option<String> {
    let code: String = input.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_ascii_uppercase();
    valid_join_code(&code).then_some(code)
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredEntry {
    pub video: String,
    pub title: String,
    pub duration: f64,
    pub added_by: String,
}

const SCHEMA_V1: &str = "
CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    discord_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    avatar TEXT,
    access_token TEXT NOT NULL,
    refresh_token TEXT NOT NULL,
    token_expires INTEGER NOT NULL,
    can_create INTEGER NOT NULL,
    role_checked_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE TABLE rooms (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    invite_token TEXT NOT NULL UNIQUE,
    categories TEXT NOT NULL,
    current_video TEXT,
    current_title TEXT,
    current_duration REAL,
    current_added_by TEXT,
    position REAL NOT NULL DEFAULT 0,
    banned TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
);
CREATE INDEX rooms_owner ON rooms(owner_id);
CREATE TABLE queue (
    room_id INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
    pos INTEGER NOT NULL,
    video TEXT NOT NULL,
    title TEXT NOT NULL,
    duration REAL NOT NULL,
    added_by TEXT NOT NULL,
    PRIMARY KEY (room_id, pos)
);
CREATE TABLE history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    room_id INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
    video TEXT NOT NULL,
    title TEXT NOT NULL,
    duration REAL NOT NULL,
    added_by TEXT NOT NULL,
    played_at INTEGER NOT NULL
);
CREATE INDEX history_room ON history(room_id, id);
CREATE TABLE sponsor_cache (
    video TEXT PRIMARY KEY,
    json TEXT NOT NULL,
    fetched_at INTEGER NOT NULL
);
";

const SCHEMA_V2: &str = "
ALTER TABLE rooms ADD COLUMN shared INTEGER NOT NULL DEFAULT 0;
ALTER TABLE rooms ADD COLUMN owner_name TEXT NOT NULL DEFAULT '';
";

const SCHEMA_V3: &str = "
ALTER TABLE rooms ADD COLUMN last_used_at INTEGER NOT NULL DEFAULT 0;
-- Previous versions never tracked visits. Give existing rooms a full grace period.
UPDATE rooms SET last_used_at = strftime('%s','now');
CREATE TABLE watchmasters (
    discord_id INTEGER PRIMARY KEY,
    note TEXT NOT NULL DEFAULT '',
    added_at INTEGER NOT NULL
);
CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

const SCHEMA_V4: &str = "
ALTER TABLE rooms ADD COLUMN listed INTEGER NOT NULL DEFAULT 0;
ALTER TABLE rooms ADD COLUMN password_hash TEXT;
ALTER TABLE rooms ADD COLUMN join_code TEXT;
ALTER TABLE rooms ADD COLUMN owner_guest TEXT;
CREATE UNIQUE INDEX rooms_join_code ON rooms(join_code);
CREATE INDEX rooms_owner_guest ON rooms(owner_guest);
CREATE TABLE bans (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    room_id INTEGER NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
    discord_id INTEGER,
    client_id TEXT NOT NULL,
    name TEXT NOT NULL,
    reason TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX bans_room ON bans(room_id);
-- earlier versions kept banned browser ids in a JSON list
INSERT INTO bans (room_id, client_id, name, reason, created_at)
    SELECT rooms.id, j.value, '', '', strftime('%s','now') FROM rooms, json_each(rooms.banned) j;
UPDATE rooms SET banned = '[]';
";

const SCHEMA_V5: &str = "
ALTER TABLE sessions ADD COLUMN room_id INTEGER;
";

/// Gives every room without a join code a fresh unique one.
fn fill_join_codes(c: &Connection) -> rusqlite::Result<()> {
    let ids: Vec<i64> = c.prepare("SELECT id FROM rooms WHERE join_code IS NULL")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let mut rng = rand::rng();
    for id in ids {
        loop {
            match c.execute("UPDATE rooms SET join_code = ?2 WHERE id = ?1", params![id, new_join_code(&mut rng)]) {
                Ok(_) => break,
                Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => continue,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

fn migrate(c: &mut Connection) -> rusqlite::Result<()> {
    c.execute_batch("PRAGMA foreign_keys=ON;")?;
    let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if v < 1 {
        let tx = c.transaction()?;
        tx.execute_batch(SCHEMA_V1)?;
        tx.execute_batch("PRAGMA user_version = 1;")?;
        tx.commit()?;
    }
    if v < 2 {
        let tx = c.transaction()?;
        tx.execute_batch(SCHEMA_V2)?;
        tx.execute_batch("PRAGMA user_version = 2;")?;
        tx.commit()?;
    }
    if v < 3 {
        let tx = c.transaction()?;
        tx.execute_batch(SCHEMA_V3)?;
        tx.execute_batch("PRAGMA user_version = 3;")?;
        tx.commit()?;
    }
    if v < 4 {
        let tx = c.transaction()?;
        tx.execute_batch(SCHEMA_V4)?;
        fill_join_codes(&tx)?;
        tx.execute_batch("PRAGMA user_version = 4;")?;
        tx.commit()?;
    }
    if v < 5 {
        let tx = c.transaction()?;
        tx.execute_batch(SCHEMA_V5)?;
        tx.execute_batch("PRAGMA user_version = 5;")?;
        tx.commit()?;
    }
    Ok(())
}

impl Db {
    pub fn open(path: &Path) -> anyhow::Result<Db> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Sessions, Discord tokens and the Jellyfin key are in there. SQLite gives its -wal and -shm
        // files the same permissions; ones left from an earlier start may still be open to all.
        for suffix in ["", "-wal", "-shm"] {
            let mut p = path.as_os_str().to_owned();
            p.push(suffix);
            let p = Path::new(&p);
            if (suffix.is_empty() || p.exists())
                && let Err(e) = crate::util::make_private(p)
            {
                tracing::warn!("{} ist für andere lesbar: {e}", p.display());
            }
        }
        let mut c = Connection::open(path)?;
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;")?;
        migrate(&mut c)?;
        Ok(Db(Arc::new(Mutex::new(c))))
    }

    pub fn open_memory() -> anyhow::Result<Db> {
        let mut c = Connection::open_in_memory()?;
        migrate(&mut c)?;
        Ok(Db(Arc::new(Mutex::new(c))))
    }

    /// For the command line, outside the async runtime.
    pub fn call_blocking<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> anyhow::Result<T> {
        let conn = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Ok(f(&conn)?)
    }

    pub async fn call<T, F>(&self, f: F) -> anyhow::Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
    {
        let inner = self.0.clone();
        let res = tokio::task::spawn_blocking(move || {
            let conn = inner.lock().unwrap_or_else(|e| e.into_inner());
            f(&conn)
        })
        .await?;
        Ok(res?)
    }
}

pub mod q {
    use super::*;

    fn json_list(v: &[String]) -> String {
        serde_json::to_string(v).expect("string list serializes")
    }

    fn parse_list(s: String) -> Vec<String> {
        serde_json::from_str(&s).unwrap_or_default()
    }

    const SESSION_COLS: &str = "id, discord_id, name, avatar, access_token, refresh_token, token_expires, can_create, role_checked_at, expires_at, room_id";
    const ROOM_COLS: &str =
        "id, owner_id, name, invite_token, categories, current_video, current_title, current_duration, current_added_by, position, banned, shared, owner_name, listed, password_hash, \
         COALESCE(join_code, ''), owner_guest";

    fn session_row(r: &rusqlite::Row) -> rusqlite::Result<SessionRow> {
        Ok(SessionRow {
            id: r.get(0)?,
            discord_id: r.get::<_, i64>(1)? as u64,
            name: r.get(2)?,
            avatar: r.get(3)?,
            access_token: r.get(4)?,
            refresh_token: r.get(5)?,
            token_expires: r.get(6)?,
            can_create: r.get(7)?,
            role_checked_at: r.get(8)?,
            expires_at: r.get(9)?,
            room_id: r.get(10)?,
        })
    }

    fn room_row(r: &rusqlite::Row) -> rusqlite::Result<RoomRow> {
        Ok(RoomRow {
            id: r.get(0)?,
            owner_id: r.get::<_, i64>(1)? as u64,
            name: r.get(2)?,
            invite_token: r.get(3)?,
            categories: parse_list(r.get(4)?),
            current: match r.get::<_, Option<String>>(5)? {
                Some(video) => Some(StoredEntry {
                    video,
                    title: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                    duration: r.get::<_, Option<f64>>(7)?.unwrap_or(0.0),
                    added_by: r.get::<_, Option<String>>(8)?.unwrap_or_default(),
                }),
                None => None,
            },
            position: r.get(9)?,
            banned: parse_list(r.get(10)?),
            shared: r.get(11)?,
            owner_name: r.get(12)?,
            listed: r.get(13)?,
            password_hash: r.get(14)?,
            join_code: r.get(15)?,
            owner_guest: r.get(16)?,
        })
    }

    fn entry_row(r: &rusqlite::Row) -> rusqlite::Result<StoredEntry> {
        Ok(StoredEntry { video: r.get(0)?, title: r.get(1)?, duration: r.get(2)?, added_by: r.get(3)? })
    }

    pub fn insert_session(c: &Connection, s: &SessionRow) -> rusqlite::Result<()> {
        c.execute(
            &format!("INSERT INTO sessions ({SESSION_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"),
            params![
                s.id,
                s.discord_id as i64,
                s.name,
                s.avatar,
                s.access_token,
                s.refresh_token,
                s.token_expires,
                s.can_create,
                s.role_checked_at,
                s.expires_at,
                s.room_id
            ],
        )?;
        Ok(())
    }

    /// Returns the session if it exists and `now < expires_at`.
    pub fn get_session(c: &Connection, id: &str, now: i64) -> rusqlite::Result<Option<SessionRow>> {
        c.query_row(
            &format!("SELECT {SESSION_COLS} FROM sessions WHERE id = ?1 AND expires_at > ?2"),
            params![id, now],
            session_row,
        )
        .optional()
    }

    pub fn update_session_tokens(c: &Connection, id: &str, access: &str, refresh: &str, expires: i64) -> rusqlite::Result<()> {
        c.execute(
            "UPDATE sessions SET access_token = ?2, refresh_token = ?3, token_expires = ?4 WHERE id = ?1",
            params![id, access, refresh, expires],
        )?;
        Ok(())
    }

    pub fn update_session_role(c: &Connection, id: &str, can_create: bool, checked_at: i64) -> rusqlite::Result<()> {
        c.execute(
            "UPDATE sessions SET can_create = ?2, role_checked_at = ?3 WHERE id = ?1",
            params![id, can_create, checked_at],
        )?;
        Ok(())
    }

    pub fn delete_session(c: &Connection, id: &str) -> rusqlite::Result<()> {
        c.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn delete_expired_sessions(c: &Connection, now: i64) -> rusqlite::Result<usize> {
        c.execute("DELETE FROM sessions WHERE expires_at <= ?1", params![now])
    }

    pub fn create_room(c: &Connection, owner: u64, name: &str, token: &str, cats: &[String]) -> rusqlite::Result<RoomRow> {
        insert_room(c, owner, None, name, token, cats)
    }

    /// A room made without Discord login, managed from the browser that holds `guest`.
    pub fn create_guest_room(c: &Connection, guest: &str, name: &str, token: &str, cats: &[String]) -> rusqlite::Result<RoomRow> {
        insert_room(c, 0, Some(guest), name, token, cats)
    }

    fn insert_room(c: &Connection, owner: u64, guest: Option<&str>, name: &str, token: &str, cats: &[String]) -> rusqlite::Result<RoomRow> {
        c.execute(
            "INSERT INTO rooms (owner_id, owner_guest, name, invite_token, categories, last_used_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, strftime('%s','now'))",
            params![owner as i64, guest, name, token, json_list(cats)],
        )?;
        let id = c.last_insert_rowid();
        fill_join_codes(c)?;
        Ok(room_by_id(c, id)?.expect("just inserted"))
    }

    pub fn room_by_code(c: &Connection, code: &str) -> rusqlite::Result<Option<RoomRow>> {
        c.query_row(&format!("SELECT {ROOM_COLS} FROM rooms WHERE join_code = ?1"), params![code], room_row).optional()
    }

    /// Fails with a constraint error when another room has the code.
    pub fn set_join_code(c: &Connection, id: i64, code: &str) -> rusqlite::Result<()> {
        c.execute("UPDATE rooms SET join_code = ?2 WHERE id = ?1", params![id, code])?;
        Ok(())
    }

    pub fn set_listed(c: &Connection, id: i64, listed: bool) -> rusqlite::Result<()> {
        c.execute("UPDATE rooms SET listed = ?2 WHERE id = ?1", params![id, listed])?;
        Ok(())
    }

    pub fn set_password_hash(c: &Connection, id: i64, hash: Option<&str>) -> rusqlite::Result<()> {
        c.execute("UPDATE rooms SET password_hash = ?2 WHERE id = ?1", params![id, hash])?;
        Ok(())
    }

    /// The public room list, oldest first.
    pub fn listed_rooms(c: &Connection) -> rusqlite::Result<Vec<RoomRow>> {
        let mut st = c.prepare(&format!("SELECT {ROOM_COLS} FROM rooms WHERE listed = 1 ORDER BY id"))?;
        st.query_map([], room_row)?.collect()
    }

    pub fn rooms_by_guest(c: &Connection, guest: &str) -> rusqlite::Result<Vec<RoomRow>> {
        let mut st = c.prepare(&format!("SELECT {ROOM_COLS} FROM rooms WHERE owner_guest = ?1 ORDER BY id"))?;
        st.query_map(params![guest], room_row)?.collect()
    }

    pub fn add_ban(c: &Connection, room: i64, discord: Option<u64>, client_id: &str, name: &str, reason: &str, now: i64) -> rusqlite::Result<i64> {
        c.execute(
            "INSERT INTO bans (room_id, discord_id, client_id, name, reason, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![room, discord.map(|d| d as i64), client_id, name, reason, now],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn bans(c: &Connection, room: i64) -> rusqlite::Result<Vec<BanRow>> {
        let mut st = c.prepare(
            "SELECT id, discord_id, client_id, name, reason, created_at FROM bans WHERE room_id = ?1 ORDER BY id",
        )?;
        st.query_map(params![room], |r| {
            Ok(BanRow {
                id: r.get(0)?,
                discord_id: r.get::<_, Option<i64>>(1)?.map(|d| d as u64),
                client_id: r.get(2)?,
                name: r.get(3)?,
                reason: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?
        .collect()
    }

    pub fn remove_ban(c: &Connection, room: i64, ban: i64) -> rusqlite::Result<bool> {
        Ok(c.execute("DELETE FROM bans WHERE room_id = ?1 AND id = ?2", params![room, ban])? > 0)
    }

    pub fn room_by_token(c: &Connection, token: &str) -> rusqlite::Result<Option<RoomRow>> {
        c.query_row(&format!("SELECT {ROOM_COLS} FROM rooms WHERE invite_token = ?1"), params![token], room_row)
            .optional()
    }

    pub fn room_by_id(c: &Connection, id: i64) -> rusqlite::Result<Option<RoomRow>> {
        c.query_row(&format!("SELECT {ROOM_COLS} FROM rooms WHERE id = ?1"), params![id], room_row)
            .optional()
    }

    pub fn rooms_by_owner(c: &Connection, owner: u64) -> rusqlite::Result<Vec<RoomRow>> {
        let mut st = c.prepare(&format!("SELECT {ROOM_COLS} FROM rooms WHERE owner_id = ?1 AND owner_id != 0 ORDER BY id"))?;
        st.query_map(params![owner as i64], room_row)?.collect()
    }

    /// Rooms other WatchMasters have shared, oldest first.
    pub fn shared_rooms_except(c: &Connection, owner: u64) -> rusqlite::Result<Vec<RoomRow>> {
        let mut st = c.prepare(&format!("SELECT {ROOM_COLS} FROM rooms WHERE shared = 1 AND owner_id != ?1 ORDER BY id"))?;
        st.query_map(params![owner as i64], room_row)?.collect()
    }

    pub fn set_shared(c: &Connection, id: i64, shared: bool) -> rusqlite::Result<()> {
        c.execute("UPDATE rooms SET shared = ?2 WHERE id = ?1", params![id, shared])?;
        Ok(())
    }

    pub fn set_owner_name(c: &Connection, owner: u64, name: &str) -> rusqlite::Result<()> {
        c.execute("UPDATE rooms SET owner_name = ?2 WHERE owner_id = ?1", params![owner as i64, name])?;
        Ok(())
    }

    /// Marks the room as used at `now` (someone joined or the last person left).
    pub fn touch_room(c: &Connection, id: i64, now: i64) -> rusqlite::Result<()> {
        c.execute("UPDATE rooms SET last_used_at = ?2 WHERE id = ?1", params![id, now])?;
        Ok(())
    }

    /// Rooms last used before `before` (unix seconds): (id, name).
    pub fn idle_rooms(c: &Connection, before: i64) -> rusqlite::Result<Vec<(i64, String)>> {
        let mut st = c.prepare("SELECT id, name FROM rooms WHERE last_used_at < ?1 ORDER BY id")?;
        st.query_map(params![before], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    }

    pub fn delete_if_idle(c: &Connection, id: i64, before: i64) -> rusqlite::Result<bool> {
        Ok(c.execute("DELETE FROM rooms WHERE id = ?1 AND last_used_at < ?2", params![id, before])? > 0)
    }

    pub fn count_rooms(c: &Connection) -> rusqlite::Result<i64> {
        c.query_row("SELECT COUNT(*) FROM rooms", [], |r| r.get(0))
    }

    /// WatchMasters added on the admin page: (discord id, note, added at), oldest first.
    pub fn watchmasters(c: &Connection) -> rusqlite::Result<Vec<(u64, String, i64)>> {
        let mut st = c.prepare("SELECT discord_id, note, added_at FROM watchmasters ORDER BY added_at, discord_id")?;
        st.query_map([], |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?)))?.collect()
    }

    /// Adds a WatchMaster; an existing entry keeps its date and gets the new note.
    pub fn add_watchmaster(c: &Connection, id: u64, note: &str, now: i64) -> rusqlite::Result<()> {
        c.execute(
            "INSERT INTO watchmasters (discord_id, note, added_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(discord_id) DO UPDATE SET note = excluded.note",
            params![id as i64, note, now],
        )?;
        Ok(())
    }

    pub fn remove_watchmaster(c: &Connection, id: u64) -> rusqlite::Result<bool> {
        Ok(c.execute("DELETE FROM watchmasters WHERE discord_id = ?1", params![id as i64])? > 0)
    }

    pub fn setting(c: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
        c.query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get(0)).optional()
    }

    pub fn delete_setting(c: &Connection, key: &str) -> rusqlite::Result<()> {
        c.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    pub fn set_setting(c: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
        c.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Discord accounts with a session, newest login first: (id, name, avatar hash) from their newest session.
    pub fn known_users(c: &Connection, now: i64, limit: usize) -> rusqlite::Result<Vec<(u64, String, Option<String>)>> {
        let mut st = c.prepare(
            "SELECT discord_id, name, avatar FROM (
                SELECT discord_id, name, avatar, expires_at,
                       ROW_NUMBER() OVER (PARTITION BY discord_id ORDER BY expires_at DESC, rowid DESC) AS rank
                FROM sessions WHERE expires_at > ?1
             ) WHERE rank = 1 ORDER BY expires_at DESC LIMIT ?2",
        )?;
        st.query_map(params![now, limit as i64], |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?)))?.collect()
    }

    pub fn delete_room(c: &Connection, id: i64) -> rusqlite::Result<()> {
        c.execute("DELETE FROM rooms WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn set_invite_token(c: &Connection, id: i64, token: &str) -> rusqlite::Result<()> {
        c.execute("UPDATE rooms SET invite_token = ?2 WHERE id = ?1", params![id, token])?;
        Ok(())
    }

    pub fn set_categories(c: &Connection, id: i64, cats: &[String]) -> rusqlite::Result<()> {
        c.execute("UPDATE rooms SET categories = ?2 WHERE id = ?1", params![id, json_list(cats)])?;
        Ok(())
    }

    pub fn save_playback(c: &Connection, id: i64, current: Option<&StoredEntry>, pos: f64) -> rusqlite::Result<()> {
        c.execute(
            "UPDATE rooms SET current_video = ?2, current_title = ?3, current_duration = ?4, current_added_by = ?5, position = ?6 WHERE id = ?1",
            params![
                id,
                current.map(|e| e.video.as_str()),
                current.map(|e| e.title.as_str()),
                current.map(|e| e.duration),
                current.map(|e| e.added_by.as_str()),
                pos
            ],
        )?;
        Ok(())
    }

    pub fn set_banned(c: &Connection, id: i64, banned: &[String]) -> rusqlite::Result<()> {
        c.execute("UPDATE rooms SET banned = ?2 WHERE id = ?1", params![id, json_list(banned)])?;
        Ok(())
    }

    pub fn load_queue(c: &Connection, room: i64) -> rusqlite::Result<Vec<StoredEntry>> {
        let mut st = c.prepare("SELECT video, title, duration, added_by FROM queue WHERE room_id = ?1 ORDER BY pos")?;
        st.query_map(params![room], entry_row)?.collect()
    }

    pub fn replace_queue(c: &Connection, room: i64, entries: &[StoredEntry]) -> rusqlite::Result<()> {
        c.execute_batch("SAVEPOINT rq")?;
        let res = (|| {
            c.execute("DELETE FROM queue WHERE room_id = ?1", params![room])?;
            let mut st = c.prepare(
                "INSERT INTO queue (room_id, pos, video, title, duration, added_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (i, e) in entries.iter().enumerate() {
                st.execute(params![room, i as i64, e.video, e.title, e.duration, e.added_by])?;
            }
            Ok(())
        })();
        match res {
            Ok(()) => c.execute_batch("RELEASE rq"),
            Err(e) => {
                let _ = c.execute_batch("ROLLBACK TO rq; RELEASE rq");
                Err(e)
            }
        }
    }

    /// Appends to the room history and keeps only the newest 50 entries.
    pub fn push_history(c: &Connection, room: i64, e: &StoredEntry, played_at: i64) -> rusqlite::Result<()> {
        c.execute(
            "INSERT INTO history (room_id, video, title, duration, added_by, played_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![room, e.video, e.title, e.duration, e.added_by, played_at],
        )?;
        c.execute(
            "DELETE FROM history WHERE room_id = ?1 AND id NOT IN (SELECT id FROM history WHERE room_id = ?1 ORDER BY id DESC LIMIT 50)",
            params![room],
        )?;
        Ok(())
    }

    /// Newest first.
    pub fn load_history(c: &Connection, room: i64) -> rusqlite::Result<Vec<StoredEntry>> {
        let mut st = c.prepare(
            "SELECT video, title, duration, added_by FROM history WHERE room_id = ?1 ORDER BY id DESC LIMIT 50",
        )?;
        st.query_map(params![room], entry_row)?.collect()
    }

    pub fn sponsor_get(c: &Connection, video: &str, min_fetched_at: i64) -> rusqlite::Result<Option<String>> {
        c.query_row(
            "SELECT json FROM sponsor_cache WHERE video = ?1 AND fetched_at >= ?2",
            params![video, min_fetched_at],
            |r| r.get(0),
        )
        .optional()
    }

    pub fn sponsor_put(c: &Connection, video: &str, json: &str, fetched_at: i64) -> rusqlite::Result<()> {
        c.execute(
            "INSERT INTO sponsor_cache (video, json, fetched_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(video) DO UPDATE SET json = excluded.json, fetched_at = excluded.fetched_at",
            params![video, json, fetched_at],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::q::*;
    use super::*;

    fn session(id: &str, exp: i64) -> SessionRow {
        SessionRow {
            id: id.into(),
            discord_id: 42,
            name: "Paul".into(),
            avatar: Some("abc".into()),
            access_token: "a".into(),
            refresh_token: "r".into(),
            token_expires: 10,
            can_create: true,
            role_checked_at: 5,
            expires_at: exp,
            room_id: None,
        }
    }

    #[test]
    fn only_the_owner_can_read_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let db = Db::open(&path).unwrap();
        db.call_blocking(|c| set_setting(c, "k", "v")).unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir.path().join("a.db-wal")), 0o600);
        drop(db);
        // one from an older version
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let db = Db::open(&path).unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(db.call_blocking(|c| setting(c, "k")).unwrap().as_deref(), Some("v"));
    }

    fn entry(v: &str) -> StoredEntry {
        StoredEntry { video: v.into(), title: format!("T {v}"), duration: 12.5, added_by: "Anna".into() }
    }

    #[tokio::test]
    async fn session_roundtrip_and_expiry() {
        let db = Db::open_memory().unwrap();
        db.call(|c| insert_session(c, &session("s1", 100))).await.unwrap();
        let got = db.call(|c| get_session(c, "s1", 50)).await.unwrap();
        assert_eq!(got, Some(session("s1", 100)));
        assert_eq!(db.call(|c| get_session(c, "s1", 100)).await.unwrap(), None);
        db.call(|c| update_session_role(c, "s1", false, 77)).await.unwrap();
        db.call(|c| update_session_tokens(c, "s1", "a2", "r2", 99)).await.unwrap();
        let got = db.call(|c| get_session(c, "s1", 50)).await.unwrap().unwrap();
        assert!(!got.can_create);
        assert_eq!(got.role_checked_at, 77);
        assert_eq!((got.access_token.as_str(), got.refresh_token.as_str(), got.token_expires), ("a2", "r2", 99));
        db.call(|c| delete_session(c, "s1")).await.unwrap();
        assert_eq!(db.call(|c| get_session(c, "s1", 50)).await.unwrap(), None);
    }

    #[tokio::test]
    async fn room_crud() {
        let db = Db::open_memory().unwrap();
        let cats = vec!["sponsor".to_string()];
        let r = db.call(move |c| create_room(c, 42, "Kino", "tok1", &cats)).await.unwrap();
        assert_eq!(r.name, "Kino");
        assert_eq!(r.categories, vec!["sponsor"]);
        assert_eq!(r.current, None);
        assert!(r.banned.is_empty());
        let by_tok = db.call(|c| room_by_token(c, "tok1")).await.unwrap().unwrap();
        assert_eq!(by_tok.id, r.id);
        let id = r.id;
        db.call(move |c| set_invite_token(c, id, "tok2")).await.unwrap();
        assert!(db.call(|c| room_by_token(c, "tok1")).await.unwrap().is_none());
        assert!(db.call(|c| room_by_token(c, "tok2")).await.unwrap().is_some());
        db.call(move |c| save_playback(c, id, Some(&entry("jNQXAC9IVRw")), 12.5)).await.unwrap();
        db.call(move |c| set_banned(c, id, &["cid".to_string()])).await.unwrap();
        db.call(move |c| set_categories(c, id, &["intro".to_string(), "sponsor".to_string()])).await.unwrap();
        let r2 = db.call(move |c| room_by_id(c, id)).await.unwrap().unwrap();
        assert_eq!(r2.current, Some(entry("jNQXAC9IVRw")));
        assert_eq!(r2.position, 12.5);
        assert_eq!(r2.banned, vec!["cid"]);
        assert_eq!(r2.categories, vec!["intro", "sponsor"]);
        assert_eq!(db.call(|c| rooms_by_owner(c, 42)).await.unwrap().len(), 1);
        assert_eq!(db.call(|c| rooms_by_owner(c, 7)).await.unwrap().len(), 0);
        db.call(move |c| delete_room(c, id)).await.unwrap();
        assert!(db.call(move |c| room_by_id(c, id)).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn queue_replace_keeps_order() {
        let db = Db::open_memory().unwrap();
        let r = db.call(|c| create_room(c, 1, "R", "t", &[])).await.unwrap();
        let id = r.id;
        db.call(move |c| replace_queue(c, id, &[entry("b"), entry("a"), entry("c")])).await.unwrap();
        let q = db.call(move |c| load_queue(c, id)).await.unwrap();
        assert_eq!(q.iter().map(|e| e.video.as_str()).collect::<Vec<_>>(), vec!["b", "a", "c"]);
        assert_eq!(q[0], entry("b"));
        db.call(move |c| replace_queue(c, id, &[entry("x")])).await.unwrap();
        assert_eq!(db.call(move |c| load_queue(c, id)).await.unwrap(), vec![entry("x")]);
    }

    #[tokio::test]
    async fn history_trims_to_50() {
        let db = Db::open_memory().unwrap();
        let r = db.call(|c| create_room(c, 1, "R", "t", &[])).await.unwrap();
        let id = r.id;
        db.call(move |c| {
            for i in 0..55 {
                push_history(c, id, &entry(&format!("v{i}")), i)?;
            }
            Ok(())
        })
        .await
        .unwrap();
        let h = db.call(move |c| load_history(c, id)).await.unwrap();
        assert_eq!(h.len(), 50);
        assert_eq!(h[0].video, "v54");
        assert_eq!(h[49].video, "v5");
    }

    #[tokio::test]
    async fn delete_room_cascades() {
        let db = Db::open_memory().unwrap();
        let r = db.call(|c| create_room(c, 1, "R", "t", &[])).await.unwrap();
        let id = r.id;
        db.call(move |c| {
            replace_queue(c, id, &[entry("a")])?;
            push_history(c, id, &entry("b"), 1)?;
            delete_room(c, id)
        })
        .await
        .unwrap();
        let n: i64 = db
            .call(|c| c.query_row("SELECT (SELECT COUNT(*) FROM queue) + (SELECT COUNT(*) FROM history)", [], |r| r.get(0)))
            .await
            .unwrap();
        assert_eq!(n, 0);
    }

    #[tokio::test]
    async fn sponsor_cache_age() {
        let db = Db::open_memory().unwrap();
        db.call(|c| sponsor_put(c, "v", "[]", 100)).await.unwrap();
        assert_eq!(db.call(|c| sponsor_get(c, "v", 50)).await.unwrap().as_deref(), Some("[]"));
        assert_eq!(db.call(|c| sponsor_get(c, "v", 150)).await.unwrap(), None);
        db.call(|c| sponsor_put(c, "v", "[1]", 200)).await.unwrap();
        assert_eq!(db.call(|c| sponsor_get(c, "v", 150)).await.unwrap().as_deref(), Some("[1]"));
    }

    #[test]
    fn open_file_twice_migrates_once() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.db");
        Db::open(&p).unwrap();
        Db::open(&p).unwrap();
    }

    #[test]
    fn v1_database_keeps_rooms_private_after_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("old.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(SCHEMA_V1).unwrap();
            c.execute_batch("PRAGMA user_version = 1;").unwrap();
            c.execute("INSERT INTO rooms (owner_id, name, invite_token, categories) VALUES (7, 'Alt', 'tok', '[]')", []).unwrap();
        }
        let db = Db::open(&p).unwrap();
        let c = db.0.lock().unwrap();
        let r = q::room_by_token(&c, "tok").unwrap().unwrap();
        assert_eq!(r.name, "Alt");
        assert!(!r.shared);
        assert_eq!(r.owner_name, "");
        q::set_shared(&c, r.id, true).unwrap();
        q::set_owner_name(&c, 7, "Anna").unwrap();
        assert!(q::shared_rooms_except(&c, 7).unwrap().is_empty());
        let shared = q::shared_rooms_except(&c, 8).unwrap();
        assert_eq!((shared.len(), shared[0].owner_name.as_str()), (1, "Anna"));
    }

    #[test]
    fn v2_database_gives_existing_rooms_a_full_retention_period() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("v2.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(SCHEMA_V1).unwrap();
            c.execute_batch(SCHEMA_V2).unwrap();
            c.execute_batch("PRAGMA user_version = 2;").unwrap();
            c.execute(
                "INSERT INTO rooms (owner_id, name, invite_token, categories, created_at) VALUES (7, 'Alt', 'tok', '[]', 1000)",
                [],
            )
            .unwrap();
        }
        let db = Db::open(&p).unwrap();
        let c = db.0.lock().unwrap();
        let id = q::room_by_token(&c, "tok").unwrap().unwrap().id;
        let now = crate::util::now_unix() as i64;
        assert!(q::idle_rooms(&c, now - 60).unwrap().is_empty());
        assert_eq!(q::idle_rooms(&c, now + 60).unwrap(), vec![(id, "Alt".to_string())]);
    }

    #[test]
    fn idle_rooms_follow_last_use() {
        let db = Db::open_memory().unwrap();
        let c = db.0.lock().unwrap();
        let a = q::create_room(&c, 1, "A", "ta", &[]).unwrap();
        let b = q::create_room(&c, 1, "B", "tb", &[]).unwrap();
        q::touch_room(&c, a.id, 100).unwrap();
        q::touch_room(&c, b.id, 500).unwrap();
        assert_eq!(q::idle_rooms(&c, 200).unwrap(), vec![(a.id, "A".to_string())]);
        q::touch_room(&c, a.id, 900).unwrap();
        assert!(q::idle_rooms(&c, 200).unwrap().is_empty());
        assert!(!q::delete_if_idle(&c, a.id, 200).unwrap());
        assert!(q::room_by_id(&c, a.id).unwrap().is_some());
        // freshly created rooms are not idle
        let fresh = q::create_room(&c, 1, "C", "tc", &[]).unwrap();
        let now = crate::util::now_unix() as i64;
        assert!(!q::idle_rooms(&c, now - 60).unwrap().iter().any(|(id, _)| *id == fresh.id));
    }

    #[test]
    fn watchmasters_and_settings() {
        let db = Db::open_memory().unwrap();
        let c = db.0.lock().unwrap();
        assert!(q::watchmasters(&c).unwrap().is_empty());
        q::add_watchmaster(&c, 42, "Kumpel", 10).unwrap();
        q::add_watchmaster(&c, 7, "", 20).unwrap();
        // adding again only updates the note
        q::add_watchmaster(&c, 42, "Bester Kumpel", 30).unwrap();
        let wm = q::watchmasters(&c).unwrap();
        assert_eq!(wm, vec![(42, "Bester Kumpel".to_string(), 10), (7, String::new(), 20)]);
        assert!(q::remove_watchmaster(&c, 42).unwrap());
        assert!(!q::remove_watchmaster(&c, 42).unwrap());
        assert_eq!(q::watchmasters(&c).unwrap().len(), 1);

        assert_eq!(q::setting(&c, "x").unwrap(), None);
        q::set_setting(&c, "x", "5").unwrap();
        q::set_setting(&c, "x", "6").unwrap();
        assert_eq!(q::setting(&c, "x").unwrap().as_deref(), Some("6"));
    }

    #[test]
    fn known_discord_users_from_sessions() {
        let db = Db::open_memory().unwrap();
        let c = db.0.lock().unwrap();
        let s = |id: &str, uid: u64, name: &str, exp: i64| SessionRow {
            id: id.into(),
            discord_id: uid,
            name: name.into(),
            avatar: Some("h".into()),
            access_token: String::new(),
            refresh_token: String::new(),
            token_expires: 0,
            can_create: false,
            role_checked_at: 0,
            expires_at: exp,
            room_id: None,
        };
        q::insert_session(&c, &s("a", 1, "Alt", 100)).unwrap();
        q::insert_session(&c, &s("b", 1, "Neu", 300)).unwrap();
        q::insert_session(&c, &s("c", 2, "Zwei", 200)).unwrap();
        let users = q::known_users(&c, 0, 10).unwrap();
        assert_eq!(
            users,
            vec![(1, "Neu".to_string(), Some("h".to_string())), (2, "Zwei".to_string(), Some("h".to_string()))]
        );
        assert_eq!(q::known_users(&c, 0, 1).unwrap().len(), 1);
        assert!(q::known_users(&c, 300, 10).unwrap().is_empty());
    }

    #[test]
    fn v3_rooms_get_codes_and_old_bans_move_over() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("v3.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(SCHEMA_V1).unwrap();
            c.execute_batch(SCHEMA_V2).unwrap();
            c.execute_batch(SCHEMA_V3).unwrap();
            c.execute_batch("PRAGMA user_version = 3;").unwrap();
            for (name, tok) in [("A", "ta"), ("B", "tb")] {
                c.execute(
                    "INSERT INTO rooms (owner_id, name, invite_token, categories, banned) VALUES (7, ?1, ?2, '[]', '[\"cid1\"]')",
                    params![name, tok],
                )
                .unwrap();
            }
        }
        let db = Db::open(&p).unwrap();
        let c = db.0.lock().unwrap();
        let a = q::room_by_token(&c, "ta").unwrap().unwrap();
        let b = q::room_by_token(&c, "tb").unwrap().unwrap();
        assert!(valid_join_code(&a.join_code), "{}", a.join_code);
        assert_ne!(a.join_code, b.join_code);
        assert!(!a.listed && a.password_hash.is_none() && a.owner_guest.is_none());
        let bans = q::bans(&c, a.id).unwrap();
        assert_eq!(bans.len(), 1);
        assert_eq!((bans[0].client_id.as_str(), bans[0].discord_id), ("cid1", None));
    }

    #[test]
    fn join_codes_listing_password_and_guest_owners() {
        let db = Db::open_memory().unwrap();
        let c = db.0.lock().unwrap();
        let r = q::create_room(&c, 1, "Kino", "tok", &[]).unwrap();
        assert!(valid_join_code(&r.join_code));
        assert_eq!(q::room_by_code(&c, &r.join_code).unwrap().unwrap().id, r.id);
        q::set_join_code(&c, r.id, "ABC234").unwrap();
        assert_eq!(q::room_by_code(&c, "ABC234").unwrap().unwrap().id, r.id);
        assert!(q::room_by_code(&c, &r.join_code).unwrap().is_none());

        assert!(q::listed_rooms(&c).unwrap().is_empty());
        q::set_listed(&c, r.id, true).unwrap();
        q::set_password_hash(&c, r.id, Some("hash")).unwrap();
        let listed = q::listed_rooms(&c).unwrap();
        assert_eq!((listed.len(), listed[0].password_hash.as_deref()), (1, Some("hash")));
        q::set_password_hash(&c, r.id, None).unwrap();
        assert!(q::room_by_id(&c, r.id).unwrap().unwrap().password_hash.is_none());

        let g = q::create_guest_room(&c, "guestkey", "Gast", "tg", &[]).unwrap();
        assert_eq!((g.owner_id, g.owner_guest.as_deref()), (0, Some("guestkey")));
        assert_eq!(q::rooms_by_guest(&c, "guestkey").unwrap().len(), 1);
        assert!(q::rooms_by_guest(&c, "other").unwrap().is_empty());
        assert!(q::rooms_by_owner(&c, 0).unwrap().is_empty(), "guest rooms belong to nobody's Discord account");
    }

    #[test]
    fn bans_roundtrip() {
        let db = Db::open_memory().unwrap();
        let c = db.0.lock().unwrap();
        let r = q::create_room(&c, 1, "Kino", "tok", &[]).unwrap();
        let id = q::add_ban(&c, r.id, Some(42), "cid", "Anna", "Spam", 10).unwrap();
        q::add_ban(&c, r.id, None, "cid2", "Bob", "", 20).unwrap();
        let bans = q::bans(&c, r.id).unwrap();
        assert_eq!(bans.len(), 2);
        assert_eq!(bans[0], BanRow { id, discord_id: Some(42), client_id: "cid".into(), name: "Anna".into(), reason: "Spam".into(), created_at: 10 });
        assert!(q::remove_ban(&c, r.id, id).unwrap());
        assert!(!q::remove_ban(&c, r.id, id).unwrap());
        let other = q::create_room(&c, 1, "Zwei", "tok2", &[]).unwrap();
        assert!(!q::remove_ban(&c, other.id, bans[1].id).unwrap(), "only bans of this room");
        q::delete_room(&c, r.id).unwrap();
        assert!(q::bans(&c, r.id).unwrap().is_empty());
    }

    #[test]
    fn join_code_normalizing() {
        assert_eq!(normalize_join_code(" abc-234 "), Some("ABC234".into()));
        assert_eq!(normalize_join_code("abc 234"), Some("ABC234".into()));
        assert_eq!(normalize_join_code("ABC23"), None);
        assert_eq!(normalize_join_code("ABC2340"), None);
        assert_eq!(normalize_join_code("ABC10O"), None, "0, 1, O and I are not used");
        let mut rng = rand::rng();
        for _ in 0..50 {
            assert!(valid_join_code(&new_join_code(&mut rng)));
        }
    }
}
