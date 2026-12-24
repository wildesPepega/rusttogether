//! Rate limits: one table for the settings, the admin page and the checks.
//! A limit set in the configuration is fixed; the others can be changed on the admin page.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use crate::db::{Db, q};
use crate::util::RateLimiter;

/// In the order of [`DEFS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Limit {
    Join,
    Password,
    Code,
    GuestRooms,
    Search,
    Add,
    Commands,
    Chat,
    Reactions,
    Lookups,
    Downloads,
}

pub struct LimitDef {
    pub limit: Limit,
    /// Name in the admin API; the database key is `limit_<key>`.
    pub key: &'static str,
    /// Environment variable (listed in `config::OPTIONS`).
    pub var: &'static str,
    pub title: &'static str,
    pub unit: &'static str,
    pub default: u32,
    /// 0 where "0 = no limit" is allowed.
    pub min: u32,
    pub max: u32,
    /// The time the number is for; zero for "at the same time".
    pub per: Duration,
}

pub const COUNT: usize = 11;

const fn rate(limit: Limit, key: &'static str, var: &'static str, title: &'static str, unit: &'static str, default: u32, per: u64) -> LimitDef {
    LimitDef { limit, key, var, title, unit, default, min: 0, max: 10_000, per: Duration::from_secs(per) }
}

const fn parallel(limit: Limit, key: &'static str, var: &'static str, title: &'static str, default: u32) -> LimitDef {
    LimitDef { limit, key, var, title, unit: "gleichzeitig (Server)", default, min: 1, max: 64, per: Duration::ZERO }
}

pub const DEFS: [LimitDef; COUNT] = [
    rate(Limit::Join, "join", "RT_LIMIT_JOIN", "Raumbeitritte", "pro Minute und IP", 20, 60),
    rate(Limit::Password, "password", "RT_LIMIT_PASSWORD", "Falsche Raumpasswörter", "pro 10 Minuten und IP", 10, 600),
    rate(Limit::Code, "code", "RT_LIMIT_CODE", "Joincode-Eingaben", "pro Minute und IP", 20, 60),
    rate(Limit::GuestRooms, "guest_rooms", "RT_LIMIT_GUEST_ROOMS", "Neue Räume ohne Login", "pro Stunde und IP", 5, 3600),
    rate(Limit::Search, "search", "RT_LIMIT_SEARCH", "YouTube-Suchen", "pro Minute und Gast", 10, 60),
    rate(Limit::Add, "add", "RT_LIMIT_ADD", "Videos und Links einreihen", "pro Minute und IP", 30, 60),
    rate(Limit::Commands, "commands", "RT_LIMIT_COMMANDS", "Befehle im Raum (Play, Spulen, Liste)", "pro Sekunde und Gast", 10, 1),
    rate(Limit::Chat, "chat", "RT_LIMIT_CHAT", "Chatnachrichten", "pro 5 Sekunden und Gast", 5, 5),
    rate(Limit::Reactions, "reactions", "RT_LIMIT_REACTIONS", "Reaktionen", "pro 3 Sekunden und Gast", 5, 3),
    parallel(Limit::Lookups, "lookups", "RT_LIMIT_LOOKUPS", "Suchen und Videoabfragen mit yt-dlp", 4),
    parallel(Limit::Downloads, "downloads", "RT_LIMIT_DOWNLOADS", "Video-Downloads", 2),
];

impl Limit {
    pub fn def(self) -> &'static LimitDef {
        &DEFS[self as usize]
    }
}

impl LimitDef {
    pub fn valid(&self, v: u32) -> bool {
        (self.min..=self.max).contains(&v)
    }

    pub fn db_key(&self) -> String {
        format!("limit_{}", self.key)
    }
}

/// Whom a limit counts for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Who {
    Ip(IpAddr),
    Session(String),
}

impl From<IpAddr> for Who {
    /// One IPv6 customer has at least a /64, so that is what counts.
    fn from(ip: IpAddr) -> Who {
        Who::Ip(match ip.to_canonical() {
            IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) >> 64 << 64).into()),
            v4 => v4,
        })
    }
}

impl From<&str> for Who {
    fn from(s: &str) -> Who {
        Who::Session(s.to_string())
    }
}

const PRUNE_AT: usize = 10_000;

struct Buckets {
    map: HashMap<(Limit, Who), RateLimiter>,
    prune_at: usize,
}

pub struct Limits {
    values: [AtomicU32; COUNT],
    fixed: [Option<u32>; COUNT],
    buckets: Mutex<Buckets>,
    lookups: Mutex<usize>,
    /// A lookup ended or the limit changed.
    lookups_changed: Notify,
}

impl Limits {
    pub fn new(fixed: [Option<u32>; COUNT]) -> Limits {
        Limits {
            values: std::array::from_fn(|i| AtomicU32::new(fixed[i].unwrap_or(DEFS[i].default))),
            fixed,
            buckets: Mutex::new(Buckets { map: HashMap::new(), prune_at: PRUNE_AT }),
            lookups: Mutex::new(0),
            lookups_changed: Notify::new(),
        }
    }

    /// Configuration first, then the database (admin page), then the defaults.
    pub async fn load(fixed: [Option<u32>; COUNT], db: &Db) -> anyhow::Result<Limits> {
        let limits = Limits::new(fixed);
        let stored = db.call(|c| DEFS.iter().map(|d| q::setting(c, &d.db_key())).collect::<Result<Vec<_>, _>>()).await?;
        for (d, v) in DEFS.iter().zip(stored) {
            if let Some(v) = v.and_then(|v| v.parse().ok()).filter(|v| d.valid(*v)) {
                limits.set(d.limit, v);
            }
        }
        Ok(limits)
    }

    pub fn get(&self, l: Limit) -> u32 {
        self.values[l as usize].load(Ordering::Relaxed)
    }

    /// Set by the configuration, so the admin page cannot change it.
    pub fn is_fixed(&self, l: Limit) -> bool {
        self.fixed[l as usize].is_some()
    }

    /// Applies at once, also to people already counted. A fixed limit stays as it is.
    pub fn set(&self, l: Limit, v: u32) {
        if !self.is_fixed(l) {
            self.values[l as usize].store(v, Ordering::Relaxed);
            self.lookups_changed.notify_waiters();
        }
    }

    /// Uses one up; false when nothing is left.
    pub fn allow(&self, l: Limit, who: impl Into<Who>) -> bool {
        let capacity = self.get(l);
        if capacity == 0 {
            return true;
        }
        let now = Instant::now();
        let mut b = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if b.map.len() >= b.prune_at {
            // only full buckets go: nobody gets a fresh start because many others came
            b.map.retain(|_, r| !r.is_full(now));
            b.prune_at = PRUNE_AT.max(b.map.len() * 2);
        }
        let r = b.map.entry((l, who.into())).or_insert_with(|| RateLimiter::new(capacity, l.def().per));
        r.set_capacity(capacity);
        r.check(now)
    }

    /// Gives one back (the password was right).
    pub fn refund(&self, l: Limit, who: impl Into<Who>) {
        let mut b = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = b.map.get_mut(&(l, who.into())) {
            r.refund();
        }
    }

    /// The same check with a limiter the caller keeps (per person in a room).
    pub fn allow_own(&self, l: Limit, own: &mut Option<RateLimiter>) -> bool {
        let capacity = self.get(l);
        if capacity == 0 {
            return true;
        }
        let r = own.get_or_insert_with(|| RateLimiter::new(capacity, l.def().per));
        r.set_capacity(capacity);
        r.check(Instant::now())
    }

    /// Waits until fewer than the allowed number of yt-dlp lookups run.
    pub async fn lookup(self: &Arc<Self>) -> LookupPass {
        loop {
            let mut changed = std::pin::pin!(self.lookups_changed.notified());
            changed.as_mut().enable();
            let max = self.get(Limit::Lookups) as usize;
            {
                let mut running = self.lookups.lock().unwrap_or_else(|e| e.into_inner());
                if *running < max {
                    *running += 1;
                    return LookupPass(self.clone());
                }
            }
            changed.await;
        }
    }
}

/// Dropped when the lookup is over.
pub struct LookupPass(Arc<Limits>);

impl Drop for LookupPass {
    fn drop(&mut self) {
        *self.0.lookups.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.0.lookups_changed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn table_matches_enum_and_options() {
        for (i, d) in DEFS.iter().enumerate() {
            assert_eq!(d.limit as usize, i, "{}", d.key);
            assert!(d.valid(d.default));
            assert!(crate::config::OPTIONS.iter().any(|o| o.var == d.var), "{} fehlt in OPTIONS", d.var);
        }
    }

    #[test]
    fn counts_per_person_and_limit() {
        let l = Limits::new([None; COUNT]);
        for _ in 0..10 {
            assert!(l.allow(Limit::Password, ip("9.9.9.9")));
        }
        assert!(!l.allow(Limit::Password, ip("9.9.9.9")));
        assert!(!l.allow(Limit::Password, ip("::ffff:9.9.9.9")), "same address");
        assert!(l.allow(Limit::Password, ip("9.9.9.8")));
        assert!(l.allow(Limit::Code, ip("9.9.9.9")));
        l.refund(Limit::Password, ip("9.9.9.9"));
        assert!(l.allow(Limit::Password, ip("9.9.9.9")));
        assert!(!l.allow(Limit::Password, ip("9.9.9.9")));
    }

    #[test]
    fn an_ipv6_network_counts_as_one() {
        let l = Limits::new([None; COUNT]);
        l.set(Limit::Code, 1);
        assert!(l.allow(Limit::Code, ip("2001:db8:1:2::1")));
        assert!(!l.allow(Limit::Code, ip("2001:db8:1:2:ffff::9")));
        assert!(l.allow(Limit::Code, ip("2001:db8:1:3::1")));
    }

    #[test]
    fn changes_apply_at_once_and_zero_is_off() {
        let l = Limits::new([None; COUNT]);
        l.set(Limit::Chat, 1);
        assert!(l.allow(Limit::Chat, "a"));
        assert!(!l.allow(Limit::Chat, "a"));
        l.set(Limit::Chat, 3);
        assert!(l.allow(Limit::Chat, "a") && l.allow(Limit::Chat, "a"));
        assert!(!l.allow(Limit::Chat, "a"));
        l.set(Limit::Chat, 0);
        assert!((0..100).all(|_| l.allow(Limit::Chat, "a")));
    }

    #[test]
    fn many_strangers_do_not_reset_anyone() {
        let l = Limits::new([None; COUNT]);
        l.set(Limit::Password, 1);
        assert!(l.allow(Limit::Password, "victim"));
        for i in 0..PRUNE_AT + 5 {
            l.allow(Limit::Password, format!("s{i}").as_str());
        }
        assert!(!l.allow(Limit::Password, "victim"));
    }

    #[tokio::test]
    async fn configuration_beats_database_beats_default() {
        let db = Db::open_memory().unwrap();
        db.call(|c| {
            q::set_setting(c, "limit_chat", "7")?;
            q::set_setting(c, "limit_join", "7")?;
            q::set_setting(c, "limit_lookups", "0")
        })
        .await
        .unwrap();
        let mut fixed = [None; COUNT];
        fixed[Limit::Chat as usize] = Some(9);
        let l = Limits::load(fixed, &db).await.unwrap();
        assert_eq!(l.get(Limit::Chat), 9);
        assert!(l.is_fixed(Limit::Chat));
        l.set(Limit::Chat, 1);
        assert_eq!(l.get(Limit::Chat), 9, "fixed");
        assert_eq!(l.get(Limit::Join), 7);
        assert_eq!(l.get(Limit::Lookups), 4, "out of range in the database");
    }

    #[tokio::test]
    async fn lookups_wait_for_a_free_place() {
        let l = Arc::new(Limits::new([None; COUNT]));
        l.set(Limit::Lookups, 1);
        let first = l.lookup().await;
        let short = Duration::from_millis(30);
        assert!(tokio::time::timeout(short, l.lookup()).await.is_err());
        let l2 = l.clone();
        let waiting = tokio::spawn(async move { l2.lookup().await });
        tokio::time::sleep(short).await;
        assert!(!waiting.is_finished());
        l.set(Limit::Lookups, 2);
        let second = tokio::time::timeout(Duration::from_secs(1), waiting).await.unwrap().unwrap();
        assert!(tokio::time::timeout(short, l.lookup()).await.is_err());
        drop(first);
        tokio::time::timeout(Duration::from_secs(1), l.lookup()).await.unwrap();
        drop(second);
    }
}
