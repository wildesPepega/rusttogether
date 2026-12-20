use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use bytes::Bytes;
use futures::future::{BoxFuture, FutureExt, Shared};

use crate::youtube::VideoId;

pub const CHUNK_SIZE: u64 = 1 << 20;

#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct ChunkKey {
    pub video: VideoId,
    pub itag: String,
    pub index: u64,
}

type SharedFetch = Shared<BoxFuture<'static, Result<Bytes, Arc<anyhow::Error>>>>;

struct Entry {
    size: u64,
    last: u64,
    video: String,
    is_dir: bool,
}

#[derive(Default)]
struct Index {
    entries: HashMap<PathBuf, Entry>,
    used: u64,
    clock: u64,
}

pub struct ChunkCache {
    dir: PathBuf,
    max_bytes: u64,
    index: Mutex<Index>,
    inflight: Mutex<HashMap<ChunkKey, SharedFetch>>,
    pinned: RwLock<HashSet<VideoId>>,
}

impl ChunkCache {
    /// Opens the cache under `dir/chunks` and rebuilds the index from disk (oldest mtime = least recent).
    pub async fn open(dir: PathBuf, max_bytes: u64) -> anyhow::Result<Arc<Self>> {
        let chunks = dir.join("chunks");
        tokio::fs::create_dir_all(&chunks).await?;
        let found = tokio::task::spawn_blocking(move || scan_chunks(&chunks)).await??;
        let mut index = Index::default();
        for (path, size, video) in found {
            index.clock += 1;
            index.used += size;
            index.entries.insert(path, Entry { size, last: index.clock, video, is_dir: false });
        }
        Ok(Arc::new(ChunkCache {
            dir,
            max_bytes,
            index: Mutex::new(index),
            inflight: Mutex::new(HashMap::new()),
            pinned: RwLock::new(HashSet::new()),
        }))
    }

    fn path(&self, key: &ChunkKey) -> anyhow::Result<PathBuf> {
        anyhow::ensure!(
            !key.itag.is_empty() && key.itag.bytes().all(|b| b.is_ascii_alphanumeric()),
            "ungültiges itag"
        );
        Ok(self.dir.join("chunks").join(key.video.as_str()).join(&key.itag).join(key.index.to_string()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn touch(&self, path: &PathBuf) -> bool {
        let mut idx = self.lock();
        idx.clock += 1;
        let clock = idx.clock;
        match idx.entries.get_mut(path) {
            Some(e) => {
                e.last = clock;
                true
            }
            None => false,
        }
    }

    fn forget(&self, path: &PathBuf) {
        let mut idx = self.lock();
        if let Some(e) = idx.entries.remove(path) {
            idx.used -= e.size;
        }
    }

    fn insert(&self, path: PathBuf, size: u64, video: &VideoId, is_dir: bool) {
        let victims = {
            let mut idx = self.lock();
            idx.clock += 1;
            let clock = idx.clock;
            if let Some(old) = idx.entries.insert(path, Entry { size, last: clock, video: video.as_str().to_string(), is_dir }) {
                idx.used -= old.size;
            }
            idx.used += size;
            self.collect_victims(&mut idx)
        };
        for (p, is_dir) in victims {
            let res = if is_dir { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            if let Err(e) = res
                && e.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("Cache-Eintrag {} nicht löschbar: {e}", p.display());
                }
        }
    }

    /// Removes least-recently-used unpinned entries from the index until the size limit holds.
    fn collect_victims(&self, idx: &mut Index) -> Vec<(PathBuf, bool)> {
        let pinned = self.pinned.read().unwrap_or_else(|e| e.into_inner());
        let mut victims = Vec::new();
        while idx.used > self.max_bytes {
            let candidate = idx
                .entries
                .iter()
                .filter(|(_, e)| !pinned.iter().any(|p| p.as_str() == e.video))
                .min_by_key(|(_, e)| e.last)
                .map(|(p, _)| p.clone());
            let Some(path) = candidate else { break };
            let e = idx.entries.remove(&path).expect("present");
            idx.used -= e.size;
            victims.push((path, e.is_dir));
        }
        victims
    }

    /// Returns the cached chunk or runs `fetch` once for all concurrent callers and stores the result.
    /// The fetch runs in its own task, so a caller that goes away does not cancel it.
    pub async fn get_or_fetch<F, Fut>(self: &Arc<Self>, key: ChunkKey, fetch: F) -> anyhow::Result<Bytes>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = anyhow::Result<Bytes>> + Send + 'static,
    {
        let path = self.path(&key)?;
        if self.touch(&path) {
            match tokio::fs::read(&path).await {
                Ok(b) => return Ok(Bytes::from(b)),
                Err(_) => self.forget(&path),
            }
        }
        let shared = {
            let mut inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = inflight.get(&key) {
                s.clone()
            } else {
                let fut = fetch();
                let this = self.clone();
                let k = key.clone();
                let p = path.clone();
                let handle = tokio::spawn(async move {
                    let res = async {
                        let bytes = fut.await?;
                        this.store(&k, &p, &bytes).await?;
                        Ok::<_, anyhow::Error>(bytes)
                    }
                    .await;
                    this.inflight.lock().unwrap_or_else(|e| e.into_inner()).remove(&k);
                    res.map_err(Arc::new)
                });
                let s: SharedFetch = async move {
                    match handle.await {
                        Ok(r) => r,
                        Err(e) => Err(Arc::new(anyhow::anyhow!("Abruf abgebrochen: {e}"))),
                    }
                }
                .boxed()
                .shared();
                inflight.insert(key.clone(), s.clone());
                s
            }
        };
        shared.await.map_err(|e| anyhow::anyhow!("{e:#}"))
    }

    async fn store(&self, key: &ChunkKey, path: &PathBuf, bytes: &Bytes) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let tmp = path.with_extension(format!("tmp{}", crate::tokens::random_token()));
        tokio::fs::write(&tmp, bytes).await?;
        tokio::fs::rename(&tmp, path).await?;
        self.insert(path.clone(), bytes.len() as u64, &key.video, false);
        Ok(())
    }

    pub fn contains(&self, key: &ChunkKey) -> bool {
        match self.path(key) {
            Ok(p) => self.lock().entries.contains_key(&p),
            Err(_) => false,
        }
    }

    pub fn set_pinned(&self, videos: HashSet<VideoId>) {
        *self.pinned.write().unwrap_or_else(|e| e.into_inner()) = videos;
    }

    /// Accounts a whole directory (e.g. a finished download) as one evictable entry.
    pub fn register_external(&self, video: &VideoId, path: PathBuf, size: u64) {
        self.insert(path, size, video, true);
    }

    pub fn used_bytes(&self) -> u64 {
        self.lock().used
    }
}

/// Lists `chunks/<video>/<itag>/<index>` files as (path, size, video), oldest first.
fn scan_chunks(root: &std::path::Path) -> anyhow::Result<Vec<(PathBuf, u64, String)>> {
    let mut out = Vec::new();
    for v in std::fs::read_dir(root)? {
        let v = v?;
        if !v.file_type()?.is_dir() {
            continue;
        }
        let video = v.file_name().to_string_lossy().into_owned();
        for i in std::fs::read_dir(v.path())? {
            let i = i?;
            if !i.file_type()?.is_dir() {
                continue;
            }
            for f in std::fs::read_dir(i.path())? {
                let f = f?;
                let name = f.file_name().to_string_lossy().into_owned();
                if name.parse::<u64>().is_err() {
                    let _ = std::fs::remove_file(f.path()); // leftover temp file
                    continue;
                }
                let md = f.metadata()?;
                let mtime = md.modified().unwrap_or(std::time::UNIX_EPOCH);
                out.push((f.path(), md.len(), video.clone(), mtime));
            }
        }
    }
    out.sort_by_key(|x| x.3);
    Ok(out.into_iter().map(|(p, s, v, _)| (p, s, v)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    fn vid(c: char) -> VideoId {
        VideoId::parse(&c.to_string().repeat(11)).unwrap()
    }

    fn key(c: char, i: u64) -> ChunkKey {
        ChunkKey { video: vid(c), itag: "251".into(), index: i }
    }

    fn mib(fill: u8) -> Bytes {
        Bytes::from(vec![fill; CHUNK_SIZE as usize])
    }

    #[tokio::test]
    async fn miss_then_hit() {
        let dir = tempfile::tempdir().unwrap();
        let c = ChunkCache::open(dir.path().to_path_buf(), 100 << 20).await.unwrap();
        let n = Arc::new(AtomicUsize::new(0));
        for _ in 0..2 {
            let n2 = n.clone();
            let b = c
                .get_or_fetch(key('a', 0), move || async move {
                    n2.fetch_add(1, Ordering::SeqCst);
                    Ok(Bytes::from_static(b"hello"))
                })
                .await
                .unwrap();
            assert_eq!(&b[..], b"hello");
        }
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert!(c.contains(&key('a', 0)));
        assert_eq!(c.used_bytes(), 5);
    }

    #[tokio::test]
    async fn concurrent_gets_fetch_once() {
        let dir = tempfile::tempdir().unwrap();
        let c = ChunkCache::open(dir.path().to_path_buf(), 100 << 20).await.unwrap();
        let n = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..20 {
            let c = c.clone();
            let n = n.clone();
            handles.push(tokio::spawn(async move {
                c.get_or_fetch(key('b', 3), move || async move {
                    n.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    Ok(Bytes::from_static(b"data"))
                })
                .await
                .unwrap()
            }));
        }
        for h in handles {
            assert_eq!(&h.await.unwrap()[..], b"data");
        }
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn fetch_error_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let c = ChunkCache::open(dir.path().to_path_buf(), 100 << 20).await.unwrap();
        let r = c.get_or_fetch(key('c', 0), || async { anyhow::bail!("upstream kaputt") }).await;
        assert!(r.unwrap_err().to_string().contains("upstream kaputt"));
        assert!(!c.contains(&key('c', 0)));
        let r = c.get_or_fetch(key('c', 0), || async { Ok(Bytes::from_static(b"ok")) }).await.unwrap();
        assert_eq!(&r[..], b"ok");
    }

    #[tokio::test]
    async fn lru_eviction_respects_pins() {
        let dir = tempfile::tempdir().unwrap();
        let c = ChunkCache::open(dir.path().to_path_buf(), 3 * CHUNK_SIZE).await.unwrap();
        c.set_pinned([vid('a')].into());
        for (i, ch) in ['a', 'b', 'c', 'd'].into_iter().enumerate() {
            c.get_or_fetch(key(ch, 0), move || async move { Ok(mib(i as u8)) }).await.unwrap();
        }
        assert!(c.contains(&key('a', 0)));
        assert!(!c.contains(&key('b', 0)));
        assert!(c.contains(&key('c', 0)));
        assert!(c.contains(&key('d', 0)));
        assert_eq!(c.used_bytes(), 3 * CHUNK_SIZE);
        assert!(!dir.path().join("chunks").join("bbbbbbbbbbb").join("251").join("0").exists());
    }

    #[tokio::test]
    async fn external_entries_evicted_as_unit() {
        let dir = tempfile::tempdir().unwrap();
        let c = ChunkCache::open(dir.path().to_path_buf(), 2 * CHUNK_SIZE).await.unwrap();
        let ext = dir.path().join("downloads").join("eeeeeeeeeee");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("x"), b"1").unwrap();
        c.register_external(&vid('e'), ext.clone(), CHUNK_SIZE);
        c.get_or_fetch(key('f', 0), || async { Ok(mib(1)) }).await.unwrap();
        c.get_or_fetch(key('g', 0), || async { Ok(mib(2)) }).await.unwrap();
        assert!(!ext.exists());
        assert_eq!(c.used_bytes(), 2 * CHUNK_SIZE);
    }

    #[tokio::test]
    async fn reopen_rebuilds_index() {
        let dir = tempfile::tempdir().unwrap();
        {
            let c = ChunkCache::open(dir.path().to_path_buf(), 100 << 20).await.unwrap();
            c.get_or_fetch(key('h', 7), || async { Ok(Bytes::from_static(b"abc")) }).await.unwrap();
        }
        let c = ChunkCache::open(dir.path().to_path_buf(), 100 << 20).await.unwrap();
        assert!(c.contains(&key('h', 7)));
        assert_eq!(c.used_bytes(), 3);
        let r = c.get_or_fetch(key('h', 7), || async { anyhow::bail!("should be cached") }).await.unwrap();
        assert_eq!(&r[..], b"abc");
    }
}
