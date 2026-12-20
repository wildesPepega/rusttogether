use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

use super::cache::ChunkCache;
use crate::youtube::VideoId;

/// Which videos each room may stream, which sessions are revoked, and which videos are pinned in the cache.
#[derive(Default)]
pub struct AccessList {
    rooms: RwLock<HashMap<i64, HashSet<VideoId>>>,
    current: RwLock<HashMap<i64, VideoId>>,
    revoked: RwLock<HashMap<String, u64>>,
    cache: Option<Arc<ChunkCache>>,
}

fn w<T>(l: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(|e| e.into_inner())
}

fn r<T>(l: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|e| e.into_inner())
}

impl AccessList {
    pub fn new(cache: Option<Arc<ChunkCache>>) -> Self {
        AccessList { cache, ..Default::default() }
    }

    pub fn set_room(&self, room: i64, videos: HashSet<VideoId>) {
        w(&self.rooms).insert(room, videos);
    }

    pub fn remove_room(&self, room: i64) {
        w(&self.rooms).remove(&room);
        w(&self.current).remove(&room);
        self.sync_pins();
    }

    pub fn allows(&self, room: i64, video: &VideoId) -> bool {
        r(&self.rooms).get(&room).is_some_and(|s| s.contains(video))
    }

    pub fn set_current(&self, room: i64, video: Option<VideoId>) {
        match video {
            Some(v) => w(&self.current).insert(room, v),
            None => w(&self.current).remove(&room),
        };
        self.sync_pins();
    }

    pub fn pinned(&self) -> HashSet<VideoId> {
        r(&self.current).values().cloned().collect()
    }

    fn sync_pins(&self) {
        if let Some(c) = &self.cache {
            c.set_pinned(self.pinned());
        }
    }

    /// Marks a media session as revoked until `until` (the token's expiry).
    pub fn revoke(&self, sid: &str, until: u64) {
        let now = crate::util::now_unix();
        let mut rev = w(&self.revoked);
        rev.retain(|_, t| *t > now);
        rev.insert(sid.to_string(), until);
    }

    pub fn is_revoked(&self, sid: &str) -> bool {
        r(&self.revoked).contains_key(sid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_and_revocation() {
        let a = AccessList::new(None);
        let v = VideoId::parse("jNQXAC9IVRw").unwrap();
        assert!(!a.allows(1, &v));
        a.set_room(1, HashSet::from([v.clone()]));
        assert!(a.allows(1, &v));
        assert!(!a.allows(2, &v));
        a.set_current(1, Some(v.clone()));
        assert_eq!(a.pinned(), HashSet::from([v.clone()]));
        a.remove_room(1);
        assert!(!a.allows(1, &v));
        assert!(a.pinned().is_empty());
        a.revoke("s", u64::MAX);
        assert!(a.is_revoked("s"));
        assert!(!a.is_revoked("t"));
    }
}
