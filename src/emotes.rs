//! 7TV emotes for the chat: the global set plus configured sets, served through this server so
//! the page needs no third-party requests (CSP stays `'self'`, guests' IPs stay private).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde::{Deserialize, Serialize};

use crate::config::EmoteConfig;

const LIST_TTL: Duration = Duration::from_secs(6 * 3600);
const RETRY_AFTER: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Emote {
    pub name: String,
    pub id: String,
    /// Zero-width emotes are drawn on top of the emote before them.
    pub zw: bool,
}

/// Emote ids are 7TV ULIDs/ObjectIds: short and alphanumeric (also keeps them safe as file names).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Parses a 7TV v3 emote set (`GET /v3/emote-sets/{id}`).
pub fn parse_set(json: &str) -> Vec<Emote> {
    #[derive(Deserialize)]
    struct Set {
        #[serde(default)]
        emotes: Vec<Active>,
    }
    #[derive(Deserialize)]
    struct Active {
        id: String,
        name: String,
        #[serde(default)]
        flags: u32,
    }
    let Ok(set) = serde_json::from_str::<Set>(json) else { return Vec::new() };
    set.emotes
        .into_iter()
        .filter(|e| valid_id(&e.id) && !e.name.is_empty() && e.name.chars().count() <= 100 && !e.name.chars().any(char::is_whitespace))
        .map(|e| Emote { name: e.name, id: e.id, zw: e.flags & 1 == 1 })
        .collect()
}

/// Configured sets first (earlier sets win), then the global emotes whose names are still free.
pub fn merge(sets: Vec<Vec<Emote>>, global: Vec<Emote>) -> Vec<Emote> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for e in sets.into_iter().flatten().chain(global) {
        if seen.insert(e.name.clone()) {
            out.push(e);
        }
    }
    out
}

struct Loaded {
    at: Instant,
    ttl: Duration,
    list: Arc<Vec<Emote>>,
}

pub struct Emotes {
    http: reqwest::Client,
    cfg: EmoteConfig,
    dir: PathBuf,
    loaded: Mutex<Option<Loaded>>,
    loading: tokio::sync::Mutex<()>,
}

impl Emotes {
    pub fn new(http: reqwest::Client, cfg: EmoteConfig, dir: PathBuf) -> Self {
        Emotes { http, cfg, dir, loaded: Mutex::new(None), loading: tokio::sync::Mutex::new(()) }
    }

    fn cached(&self) -> Option<Arc<Vec<Emote>>> {
        let g = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref().filter(|l| l.at.elapsed() < l.ttl).map(|l| l.list.clone())
    }

    async fn fetch_set(&self, id: &str) -> anyhow::Result<Vec<Emote>> {
        let url = format!("{}/emote-sets/{id}", self.cfg.api_base);
        let resp = self.http.get(&url).timeout(Duration::from_secs(15)).send().await?;
        anyhow::ensure!(resp.status().is_success(), "{url}: {}", resp.status());
        Ok(parse_set(&resp.text().await?))
    }

    /// The emote list, refreshed every 6 hours; when 7TV is unreachable the last list stays.
    pub async fn list(&self) -> Arc<Vec<Emote>> {
        if !self.cfg.enabled {
            return Arc::new(Vec::new());
        }
        if let Some(l) = self.cached() {
            return l;
        }
        let _guard = self.loading.lock().await;
        if let Some(l) = self.cached() {
            return l;
        }
        let global = self.fetch_set("global").await;
        let mut sets = Vec::new();
        let mut failed = global.is_err();
        if let Err(e) = &global {
            tracing::warn!("7TV-Emotes nicht ladbar: {e:#}");
        }
        for id in &self.cfg.sets {
            match self.fetch_set(id).await {
                Ok(s) => sets.push(s),
                Err(e) => {
                    failed = true;
                    tracing::warn!("7TV-Emote-Set {id} nicht ladbar: {e:#}");
                }
            }
        }
        let fresh = merge(sets, global.unwrap_or_default());
        let mut g = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        let list = match (&*g, fresh.is_empty()) {
            (Some(old), true) => old.list.clone(), // keep what we had
            _ => Arc::new(fresh),
        };
        if !failed {
            tracing::info!("{} 7TV-Emotes geladen", list.len());
        }
        *g = Some(Loaded { at: Instant::now(), ttl: if failed { RETRY_AFTER } else { LIST_TTL }, list: list.clone() });
        list
    }

    /// The emote picture (2x WebP) from disk or 7TV; `None` for ids that are not in the list.
    pub async fn image(&self, id: &str) -> Option<Bytes> {
        if !valid_id(id) || !self.list().await.iter().any(|e| e.id == id) {
            return None;
        }
        let path = self.dir.join(format!("{id}.webp"));
        if let Ok(b) = tokio::fs::read(&path).await {
            return Some(Bytes::from(b));
        }
        let url = format!("{}/emote/{id}/2x.webp", self.cfg.cdn_base);
        let fetched = async {
            let resp = self.http.get(&url).timeout(Duration::from_secs(15)).send().await?;
            anyhow::ensure!(resp.status().is_success(), "{url}: {}", resp.status());
            Ok::<_, anyhow::Error>(resp.bytes().await?)
        }
        .await;
        match fetched {
            Ok(b) => {
                let _ = tokio::fs::create_dir_all(&self.dir).await;
                let tmp = path.with_extension(format!("tmp{}", crate::tokens::random_token()));
                if tokio::fs::write(&tmp, &b).await.is_ok() {
                    let _ = tokio::fs::rename(&tmp, &path).await;
                }
                Some(b)
            }
            Err(e) => {
                tracing::debug!("Emote {id}: {e:#}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_validated() {
        assert!(valid_id("01FHPDFPMG000DWASEV07BSCYM"));
        assert!(valid_id("60ae958e229664e8667aea38"));
        assert!(!valid_id(""));
        assert!(!valid_id("../etc"));
        assert!(!valid_id(&"a".repeat(41)));
    }
}
