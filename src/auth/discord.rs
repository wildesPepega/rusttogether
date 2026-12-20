use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::config::DiscordConfig;
use crate::tokens::random_token;

/// May this Discord user create rooms? Allowlist, or the configured role in the configured guild.
pub fn can_create(cfg: &DiscordConfig, user_id: u64, roles: Option<&[u64]>) -> bool {
    if cfg.allowed_user_ids.contains(&user_id) {
        return true;
    }
    match (cfg.guild_id, cfg.role_id, roles) {
        (Some(_), Some(role), Some(roles)) => roles.contains(&role),
        _ => false,
    }
}

/// Whether the role check needs the guild member endpoint (and the `guilds.members.read` scope).
pub fn uses_roles(cfg: &DiscordConfig) -> bool {
    cfg.guild_id.is_some() && cfg.role_id.is_some()
}

pub fn authorize_url(cfg: &DiscordConfig, redirect_uri: &str, state: &str) -> String {
    let scope = if uses_roles(cfg) { "identify guilds.members.read" } else { "identify" };
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", &cfg.client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", scope)
        .append_pair("state", state)
        .append_pair("prompt", "none")
        .finish();
    format!("{}?{query}", cfg.authorize_url)
}

#[derive(Debug, Clone, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default = "default_expires")]
    pub expires_in: i64,
}

fn default_expires() -> i64 {
    604_800
}

#[derive(Debug, Clone, Deserialize)]
pub struct DiscordUser {
    pub id: String,
    pub username: String,
    pub global_name: Option<String>,
    pub avatar: Option<String>,
}

impl DiscordUser {
    pub fn display_name(&self) -> &str {
        self.global_name.as_deref().filter(|n| !n.trim().is_empty()).unwrap_or(&self.username)
    }
}

#[derive(Deserialize)]
struct Member {
    #[serde(default)]
    roles: Vec<String>,
}

pub struct DiscordApi<'a> {
    pub http: &'a reqwest::Client,
    pub cfg: &'a DiscordConfig,
}

impl DiscordApi<'_> {
    async fn token(&self, form: &[(&str, &str)]) -> anyhow::Result<TokenResponse> {
        let mut all = vec![("client_id", self.cfg.client_id.as_str()), ("client_secret", self.cfg.client_secret.as_str())];
        all.extend_from_slice(form);
        let resp = self
            .http
            .post(format!("{}/oauth2/token", self.cfg.api_base))
            .form(&all)
            .timeout(Duration::from_secs(15))
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            anyhow::bail!("Discord-Token-Anfrage fehlgeschlagen ({status})");
        }
        Ok(resp.json().await?)
    }

    pub async fn exchange_code(&self, code: &str, redirect_uri: &str) -> anyhow::Result<TokenResponse> {
        self.token(&[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect_uri)]).await
    }

    pub async fn refresh(&self, refresh_token: &str) -> anyhow::Result<TokenResponse> {
        self.token(&[("grant_type", "refresh_token"), ("refresh_token", refresh_token)]).await
    }

    pub async fn me(&self, access_token: &str) -> anyhow::Result<DiscordUser> {
        let resp = self
            .http
            .get(format!("{}/users/@me", self.cfg.api_base))
            .bearer_auth(access_token)
            .timeout(Duration::from_secs(15))
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            anyhow::bail!("Discord-Benutzerabfrage fehlgeschlagen ({status})");
        }
        Ok(resp.json().await?)
    }

    /// Role ids of the user in `guild`; `None` if the user is not a member.
    pub async fn member_roles(&self, access_token: &str, guild: u64) -> anyhow::Result<Option<Vec<u64>>> {
        let resp = self
            .http
            .get(format!("{}/users/@me/guilds/{guild}/member", self.cfg.api_base))
            .bearer_auth(access_token)
            .timeout(Duration::from_secs(15))
            .send()
            .await?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            anyhow::bail!("Discord-Rollenabfrage fehlgeschlagen ({status})");
        }
        let m: Member = resp.json().await?;
        Ok(Some(m.roles.iter().filter_map(|r| r.parse().ok()).collect()))
    }

    /// Full permission check with a valid access token; `Err` when Discord could not be asked.
    pub async fn check(&self, user_id: u64, access_token: &str) -> anyhow::Result<bool> {
        if self.cfg.allowed_user_ids.contains(&user_id) || !uses_roles(self.cfg) {
            return Ok(can_create(self.cfg, user_id, None));
        }
        let guild = self.cfg.guild_id.unwrap_or_default();
        let roles = self.member_roles(access_token, guild).await?;
        Ok(can_create(self.cfg, user_id, roles.as_deref()))
    }
}

const STATE_TTL: Duration = Duration::from_secs(600);

/// Pending OAuth `state` values (single use, 10 minutes), each with the page to return to.
#[derive(Default)]
pub struct OAuthStates(Mutex<HashMap<String, (Instant, Option<String>)>>);

impl OAuthStates {
    pub fn create(&self) -> String {
        self.create_with(None)
    }

    /// `next`: a checked path below the base URL, such as `r/<token>`.
    pub fn create_with(&self, next: Option<String>) -> String {
        let state = random_token();
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        map.retain(|_, (t, _)| now.duration_since(*t) < STATE_TTL);
        if map.len() < 10_000 {
            map.insert(state.clone(), (now, next));
        }
        state
    }

    /// `None` for unknown or expired states, else the page to return to.
    pub fn take(&self, state: &str) -> Option<Option<String>> {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(state).filter(|(t, _)| t.elapsed() < STATE_TTL).map(|(_, next)| next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(allowed: &[u64], guild: Option<u64>, role: Option<u64>) -> DiscordConfig {
        DiscordConfig {
            client_id: "c".into(),
            client_secret: "s".into(),
            api_base: "http://x".into(),
            authorize_url: "http://x/a".into(),
            allowed_user_ids: allowed.to_vec(),
            guild_id: guild,
            role_id: role,
        }
    }

    #[test]
    fn states_single_use() {
        let s = OAuthStates::default();
        let a = s.create();
        assert_eq!(s.take(&a), Some(None));
        assert_eq!(s.take(&a), None);
        assert_eq!(s.take("forged"), None);
        let b = s.create_with(Some("r/abc".into()));
        assert_eq!(s.take(&b), Some(Some("r/abc".into())));
    }

    #[test]
    fn authorize_scopes() {
        let u = authorize_url(&cfg(&[1], None, None), "http://h/auth/callback", "st");
        assert!(u.starts_with("http://x/a?client_id=c&redirect_uri=http%3A%2F%2Fh%2Fauth%2Fcallback"));
        assert!(u.contains("scope=identify&"));
        let u = authorize_url(&cfg(&[], Some(5), Some(6)), "http://h/cb", "st");
        assert!(u.contains("scope=identify+guilds.members.read"));
    }

    #[test]
    fn can_create_rules() {
        assert!(can_create(&cfg(&[1, 2], None, None), 2, None));
        assert!(!can_create(&cfg(&[1, 2], None, None), 3, None));
        assert!(can_create(&cfg(&[], Some(5), Some(6)), 3, Some(&[9, 6])));
        assert!(!can_create(&cfg(&[], Some(5), Some(6)), 3, Some(&[9])));
        assert!(!can_create(&cfg(&[], Some(5), Some(6)), 3, None));
        // a role without a guild cannot be checked
        assert!(!can_create(&cfg(&[], None, Some(6)), 3, Some(&[6])));
    }
}
