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

/// An emote source added on the admin page: a fixed 7TV emote set, or a 7TV profile whose active
/// set is used (it follows the streamer's changes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmoteSource {
    /// `set` or `user`.
    pub kind: String,
    pub id: String,
    /// Display name, looked up when added.
    pub name: String,
}

/// Reads what the admin pasted: a 7TV link (`7tv.app/emote-sets/<id>`, `7tv.app/users/<id>`) or a bare set id.
pub fn parse_source(input: &str) -> Option<(String, String)> {
    let s = input.trim().trim_end_matches('/');
    let path = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s)
        .trim_start_matches("www.");
    let (kind, id) = if let Some(rest) = path.strip_prefix("7tv.app/") {
        let (seg, id) = rest.split_once('/')?;
        let id = id.split(['?', '#', '/']).next()?;
        match seg {
            "emote-sets" => ("set", id),
            "users" => ("user", id),
            _ => return None,
        }
    } else if path.contains('/') || path.contains('.') {
        return None;
    } else {
        ("set", path)
    };
    valid_id(id).then(|| (kind.to_string(), id.to_string()))
}

/// The active emote set of a 7TV user (`GET /v3/users/{id}`): the first connection that has one.
pub fn parse_user(json: &str) -> Option<(String, Option<String>)> {
    #[derive(Deserialize)]
    struct User {
        #[serde(default)]
        display_name: String,
        #[serde(default)]
        connections: Vec<Conn>,
    }
    #[derive(Deserialize)]
    struct Conn {
        emote_set_id: Option<String>,
    }
    let u: User = serde_json::from_str(json).ok()?;
    let set = u.connections.into_iter().filter_map(|c| c.emote_set_id).find(|id| valid_id(id));
    Some((u.display_name, set))
}

struct Loaded {
    at: Instant,
    ttl: Duration,
    list: Arc<Vec<Emote>>,
}

pub struct Emotes {
    http: reqwest::Client,
    cfg: EmoteConfig,
    extra: Mutex<Vec<EmoteSource>>,
    dir: PathBuf,
    loaded: Mutex<Option<Loaded>>,
    loading: tokio::sync::Mutex<()>,
}

impl Emotes {
    pub fn new(http: reqwest::Client, cfg: EmoteConfig, dir: PathBuf) -> Self {
        Emotes { http, cfg, dir, extra: Mutex::new(Vec::new()), loaded: Mutex::new(None), loading: tokio::sync::Mutex::new(()) }
    }

    /// Sources from the admin page; the list is loaded again on the next request.
    pub fn set_sources(&self, sources: Vec<EmoteSource>) {
        *self.extra.lock().unwrap_or_else(|e| e.into_inner()) = sources;
        *self.loaded.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    async fn get_json(&self, path: &str) -> anyhow::Result<String> {
        let url = format!("{}{path}", self.cfg.api_base);
        let resp = self.http.get(&url).timeout(Duration::from_secs(15)).send().await?;
        anyhow::ensure!(resp.status().is_success(), "{url}: {}", resp.status());
        Ok(resp.text().await?)
    }

    /// Checks a pasted source with 7TV and returns it with its display name.
    pub async fn resolve(&self, input: &str) -> Result<EmoteSource, String> {
        let Some((kind, id)) = parse_source(input) else {
            return Err("Das ist kein 7TV-Link. Kopier den Link eines 7TV-Profils oder Emote-Sets.".into());
        };
        let fail = |e: anyhow::Error| {
            tracing::debug!("7TV {kind} {id}: {e:#}");
            "7TV kennt diesen Link nicht oder ist gerade nicht erreichbar.".to_string()
        };
        if kind == "user" {
            let json = self.get_json(&format!("/users/{id}")).await.map_err(fail)?;
            let (name, set) = parse_user(&json).ok_or("7TV hat unerwartet geantwortet.")?;
            if set.is_none() {
                return Err(format!("{name} hat bei 7TV kein aktives Emote-Set."));
            }
            return Ok(EmoteSource { kind, id, name });
        }
        #[derive(Deserialize)]
        struct Named {
            #[serde(default)]
            name: String,
        }
        let json = self.get_json(&format!("/emote-sets/{id}")).await.map_err(fail)?;
        let name = serde_json::from_str::<Named>(&json).map(|n| n.name).unwrap_or_default();
        Ok(EmoteSource { kind, id, name })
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
        let extra = self.extra.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut ids: Vec<String> = Vec::new();
        for src in &extra {
            if src.kind == "user" {
                match self.get_json(&format!("/users/{}", src.id)).await.map(|j| parse_user(&j).and_then(|u| u.1)) {
                    Ok(Some(set)) => ids.push(set),
                    Ok(None) => tracing::warn!("7TV-Profil {} hat kein aktives Emote-Set", src.name),
                    Err(e) => {
                        failed = true;
                        tracing::warn!("7TV-Profil {} nicht ladbar: {e:#}", src.name);
                    }
                }
            } else {
                ids.push(src.id.clone());
            }
        }
        ids.extend(self.cfg.sets.iter().cloned());
        for id in &ids {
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
    fn sources_from_links() {
        let set = |id: &str| Some(("set".to_string(), id.to_string()));
        let user = |id: &str| Some(("user".to_string(), id.to_string()));
        assert_eq!(parse_source("https://7tv.app/emote-sets/01JBFJ7JMP7ND89794FJBV34JV"), set("01JBFJ7JMP7ND89794FJBV34JV"));
        assert_eq!(parse_source(" 7tv.app/users/01FE9DRF000009TR6M9N941CYW/ "), user("01FE9DRF000009TR6M9N941CYW"));
        assert_eq!(parse_source("https://www.7tv.app/users/01FE9DRF000009TR6M9N941CYW?tab=emotes"), user("01FE9DRF000009TR6M9N941CYW"));
        assert_eq!(parse_source("01JBFJ7JMP7ND89794FJBV34JV"), set("01JBFJ7JMP7ND89794FJBV34JV"));
        assert_eq!(parse_source("https://evil.example/emote-sets/abc"), None);
        assert_eq!(parse_source("https://7tv.app/emotes/abc"), None);
        assert_eq!(parse_source("https://7tv.app/users/../x"), None);
        assert_eq!(parse_source(""), None);
    }

    #[test]
    fn active_set_of_a_user() {
        let json = r#"{"id":"u1","display_name":"Streamer","connections":[
            {"platform":"TWITCH","emote_set_id":null},{"platform":"KICK","emote_set_id":"01JBFJ7JMP7ND89794FJBV34JV"}]}"#;
        assert_eq!(parse_user(json), Some(("Streamer".into(), Some("01JBFJ7JMP7ND89794FJBV34JV".into()))));
        assert_eq!(parse_user(r#"{"display_name":"Leer","connections":[]}"#), Some(("Leer".into(), None)));
        assert_eq!(parse_user("kaputt"), None);
    }

    #[test]
    fn ids_validated() {
        assert!(valid_id("01FHPDFPMG000DWASEV07BSCYM"));
        assert!(valid_id("60ae958e229664e8667aea38"));
        assert!(!valid_id(""));
        assert!(!valid_id("../etc"));
        assert!(!valid_id(&"a".repeat(41)));
    }
}
