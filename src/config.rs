use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct DiscordConfig {
    pub client_id: String,
    pub client_secret: String,
    pub api_base: String,
    pub authorize_url: String,
    pub allowed_user_ids: Vec<u64>,
    pub guild_id: Option<u64>,
    pub role_id: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct YtdlpConfig {
    pub path: PathBuf,
    pub js_runtime: String,
    pub cookies: Option<PathBuf>,
    pub extra_args: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EmoteConfig {
    pub enabled: bool,
    /// 7TV emote-set ids on top of the global set; later sets win on equal names.
    pub sets: Vec<String>,
    pub api_base: String,
    pub cdn_base: String,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub bind: SocketAddr,
    pub public_url: url::Url,
    pub discord: DiscordConfig,
    pub ytdlp: YtdlpConfig,
    pub ffmpeg_path: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub cache_max_bytes: u64,
    pub max_height: u32,
    pub sponsorblock_api: String,
    pub default_categories: Vec<String>,
    pub secret: Option<String>,
    /// Cached and downloaded videos are deleted this long after their last use (0 = never).
    pub cache_ttl_secs: u64,
    pub log_dir: PathBuf,
    pub log_keep_days: u64,
    pub log_chat: bool,
    pub emotes: EmoteConfig,
    /// Rooms nobody joined for this many days are deleted (0 = keep); the admin page can change it.
    pub room_idle_days: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0} fehlt")]
    Missing(&'static str),
    #[error("{0} ist ungültig: {1}")]
    Invalid(&'static str, String),
}

fn toml_to_vars(toml_src: &str) -> Result<HashMap<String, String>, ConfigError> {
    let table: toml::Table = toml_src
        .parse()
        .map_err(|e: toml::de::Error| ConfigError::Invalid("RT_CONFIG", e.to_string()))?;
    let mut out = HashMap::new();
    for (k, v) in table {
        let key = format!("RT_{}", k.to_ascii_uppercase());
        let val = match v {
            toml::Value::String(s) => s,
            toml::Value::Array(a) => a
                .iter()
                .map(|x| match x {
                    toml::Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect::<Vec<_>>()
                .join(","),
            other => other.to_string(),
        };
        out.insert(key, val);
    }
    Ok(out)
}

struct Vars(HashMap<String, String>);

impl Vars {
    fn get(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(|s| s.trim()).filter(|s| !s.is_empty())
    }
    fn string(&self, k: &str, default: &str) -> String {
        self.get(k).unwrap_or(default).to_string()
    }
    fn parse<T: std::str::FromStr>(&self, k: &'static str, default: T) -> Result<T, ConfigError>
    where
        T::Err: std::fmt::Display,
    {
        match self.get(k) {
            None => Ok(default),
            Some(v) => v.parse().map_err(|e: T::Err| ConfigError::Invalid(k, e.to_string())),
        }
    }
    fn opt<T: std::str::FromStr>(&self, k: &'static str) -> Result<Option<T>, ConfigError>
    where
        T::Err: std::fmt::Display,
    {
        match self.get(k) {
            None => Ok(None),
            Some(v) => v.parse().map(Some).map_err(|e: T::Err| ConfigError::Invalid(k, e.to_string())),
        }
    }
    fn flag(&self, k: &'static str, default: bool) -> Result<bool, ConfigError> {
        match self.get(k).map(str::to_ascii_lowercase).as_deref() {
            None => Ok(default),
            Some("1" | "true" | "yes" | "ja" | "on") => Ok(true),
            Some("0" | "false" | "no" | "nein" | "off") => Ok(false),
            Some(other) => Err(ConfigError::Invalid(k, format!("„{other}“ ist weder true noch false"))),
        }
    }
    fn list(&self, k: &str, default: &str) -> Vec<String> {
        self.get(k)
            .unwrap_or(default)
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }
}

impl Config {
    /// Builds the config from environment-style variables, optionally layered over a TOML file
    /// (TOML keys are the variable names without the `RT_` prefix, lower case). Variables win.
    pub fn from_vars(vars: &HashMap<String, String>, toml: Option<&str>) -> Result<Config, ConfigError> {
        let mut merged = match toml {
            Some(t) => toml_to_vars(t)?,
            None => HashMap::new(),
        };
        for (k, v) in vars {
            if !v.trim().is_empty() {
                merged.insert(k.clone(), v.clone());
            }
        }
        let v = Vars(merged);

        let public_url: url::Url = v
            .get("RT_PUBLIC_URL")
            .ok_or(ConfigError::Missing("RT_PUBLIC_URL"))?
            .parse()
            .map_err(|e: url::ParseError| ConfigError::Invalid("RT_PUBLIC_URL", e.to_string()))?;
        if public_url.scheme() != "http" && public_url.scheme() != "https" {
            return Err(ConfigError::Invalid("RT_PUBLIC_URL", "nur http/https".into()));
        }

        let bind = match v.get("RT_BIND") {
            Some(b) => b.parse().map_err(|e: std::net::AddrParseError| ConfigError::Invalid("RT_BIND", e.to_string()))?,
            None => {
                let port: u16 = v.parse("SERVER_PORT", 8080)?;
                SocketAddr::from(([0, 0, 0, 0], port))
            }
        };

        let mut allowed_user_ids = Vec::new();
        for id in v.list("RT_ALLOWED_USER_IDS", "") {
            allowed_user_ids.push(
                id.parse::<u64>()
                    .map_err(|e| ConfigError::Invalid("RT_ALLOWED_USER_IDS", format!("{id}: {e}")))?,
            );
        }

        let extra_args = match v.get("RT_YTDLP_EXTRA_ARGS") {
            Some(s) => shell_words::split(s).map_err(|e| ConfigError::Invalid("RT_YTDLP_EXTRA_ARGS", e.to_string()))?,
            None => Vec::new(),
        };

        let cache_gb: u64 = v.parse("RT_CACHE_MAX_GB", 20)?;
        if cache_gb == 0 {
            return Err(ConfigError::Invalid("RT_CACHE_MAX_GB", "muss mindestens 1 sein".into()));
        }
        let max_height: u32 = v.parse("RT_MAX_HEIGHT", 1080)?;
        if max_height < 144 {
            return Err(ConfigError::Invalid("RT_MAX_HEIGHT", "muss mindestens 144 sein".into()));
        }

        let emote_sets = v.list("RT_7TV_EMOTE_SETS", "");
        if let Some(bad) = emote_sets.iter().find(|s| s.len() > 40 || !s.bytes().all(|b| b.is_ascii_alphanumeric())) {
            return Err(ConfigError::Invalid("RT_7TV_EMOTE_SETS", format!("„{bad}“ ist keine 7TV-Emote-Set-ID")));
        }
        let ttl_minutes: u64 = v.parse("RT_CACHE_TTL_MINUTES", 60)?;

        Ok(Config {
            bind,
            public_url,
            discord: DiscordConfig {
                client_id: v.string("RT_DISCORD_CLIENT_ID", ""),
                client_secret: v.string("RT_DISCORD_CLIENT_SECRET", ""),
                api_base: v.string("RT_DISCORD_API_BASE", "https://discord.com/api/v10").trim_end_matches('/').to_string(),
                authorize_url: v.string("RT_DISCORD_AUTHORIZE_URL", "https://discord.com/oauth2/authorize"),
                allowed_user_ids,
                guild_id: v.opt("RT_GUILD_ID")?,
                role_id: v.opt("RT_ROLE_ID")?,
            },
            ytdlp: YtdlpConfig {
                path: PathBuf::from(v.string("RT_YTDLP", "bin/yt-dlp")),
                js_runtime: v.string("RT_JS_RUNTIME", "deno:bin/deno"),
                cookies: v.get("RT_YTDLP_COOKIES").map(PathBuf::from),
                extra_args,
            },
            ffmpeg_path: PathBuf::from(v.string("RT_FFMPEG", "bin/ffmpeg")),
            data_dir: PathBuf::from(v.string("RT_DATA_DIR", "data")),
            cache_dir: PathBuf::from(v.string("RT_CACHE_DIR", "cache")),
            cache_max_bytes: cache_gb * 1_000_000_000,
            max_height,
            sponsorblock_api: v.string("RT_SPONSORBLOCK_API", "https://sponsor.ajay.app").trim_end_matches('/').to_string(),
            default_categories: v.list("RT_SPONSORBLOCK_CATEGORIES", "sponsor,selfpromo,interaction"),
            secret: v.get("RT_SECRET").map(str::to_string),
            cache_ttl_secs: ttl_minutes.saturating_mul(60),
            log_dir: PathBuf::from(v.string("RT_LOG_DIR", "logs")),
            log_keep_days: v.parse("RT_LOG_KEEP_DAYS", 14)?,
            log_chat: v.flag("RT_LOG_CHAT", true)?,
            emotes: EmoteConfig {
                enabled: v.flag("RT_EMOTES", true)?,
                sets: emote_sets,
                api_base: v.string("RT_7TV_API", "https://7tv.io/v3").trim_end_matches('/').to_string(),
                cdn_base: v.string("RT_7TV_CDN", "https://cdn.7tv.app").trim_end_matches('/').to_string(),
            },
            room_idle_days: v.parse("RT_ROOM_IDLE_DAYS", 30)?,
        })
    }

    /// Loads from the process environment plus an optional TOML file: `config_path` (CLI `--config`)
    /// or else the file named by `RT_CONFIG`. Environment variables win over the file.
    pub fn load(config_path: Option<&std::path::Path>) -> anyhow::Result<Config> {
        let vars: HashMap<String, String> = std::env::vars().collect();
        let path = config_path
            .map(|p| p.to_path_buf())
            .or_else(|| vars.get("RT_CONFIG").filter(|s| !s.trim().is_empty()).map(PathBuf::from));
        let toml = match path {
            Some(path) => Some(
                std::fs::read_to_string(&path)
                    .map_err(|e| anyhow::anyhow!("Konfigurationsdatei {} nicht lesbar: {e}", path.display()))?,
            ),
            None => None,
        };
        Ok(Config::from_vars(&vars, toml.as_deref())?)
    }

    pub fn secure_cookies(&self) -> bool {
        self.public_url.scheme() == "https"
    }

    /// Absolute URL for an app path (`/r/abc`), honouring a sub-path in the public URL.
    pub fn url(&self, path: &str) -> String {
        let base = self.public_url.as_str().trim_end_matches('/');
        format!("{base}/{}", path.trim_start_matches('/'))
    }

    /// Path prefix of the public URL ("" or "/wt"), used for cookie paths and redirects.
    pub fn base_path(&self) -> String {
        self.public_url.path().trim_end_matches('/').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn minimal_config_defaults() {
        let c = Config::from_vars(&vars(&[("RT_PUBLIC_URL", "https://w.example")]), None).unwrap();
        assert_eq!(c.bind, "0.0.0.0:8080".parse::<SocketAddr>().unwrap());
        assert_eq!(c.max_height, 1080);
        assert_eq!(c.cache_max_bytes, 20 * 1_000_000_000);
        assert_eq!(c.default_categories, vec!["sponsor", "selfpromo", "interaction"]);
        assert!(c.secure_cookies());
        assert_eq!(c.ytdlp.js_runtime, "deno:bin/deno");
        assert_eq!(c.discord.api_base, "https://discord.com/api/v10");
        assert_eq!(c.url("/r/abc"), "https://w.example/r/abc");
    }

    #[test]
    fn http_url_not_secure_and_subpath_kept() {
        let c = Config::from_vars(&vars(&[("RT_PUBLIC_URL", "http://h.example/wt/")]), None).unwrap();
        assert!(!c.secure_cookies());
        assert_eq!(c.url("/r/abc"), "http://h.example/wt/r/abc");
    }

    #[test]
    fn server_port_used_when_bind_unset() {
        let c = Config::from_vars(&vars(&[("RT_PUBLIC_URL", "https://w.example"), ("SERVER_PORT", "25565")]), None).unwrap();
        assert_eq!(c.bind.port(), 25565);
        let c = Config::from_vars(
            &vars(&[("RT_PUBLIC_URL", "https://w.example"), ("SERVER_PORT", "25565"), ("RT_BIND", "127.0.0.1:9")]),
            None,
        )
        .unwrap();
        assert_eq!(c.bind.port(), 9);
    }

    #[test]
    fn allowlist_parses_mixed_separators() {
        let c = Config::from_vars(&vars(&[("RT_PUBLIC_URL", "https://w.example"), ("RT_ALLOWED_USER_IDS", "1, 2 3")]), None).unwrap();
        assert_eq!(c.discord.allowed_user_ids, vec![1, 2, 3]);
        assert!(Config::from_vars(&vars(&[("RT_PUBLIC_URL", "https://w.example"), ("RT_ALLOWED_USER_IDS", "x")]), None).is_err());
    }

    #[test]
    fn missing_public_url_errors() {
        assert!(Config::from_vars(&vars(&[]), None).is_err());
    }

    #[test]
    fn empty_string_is_unset() {
        let c = Config::from_vars(&vars(&[("RT_PUBLIC_URL", "https://w.example"), ("RT_GUILD_ID", ""), ("RT_YTDLP_COOKIES", "")]), None).unwrap();
        assert_eq!(c.discord.guild_id, None);
        assert_eq!(c.ytdlp.cookies, None);
    }

    #[test]
    fn env_overrides_toml() {
        let t = "max_height = 720\npublic_url = \"https://t.example\"";
        let c = Config::from_vars(&vars(&[("RT_MAX_HEIGHT", "480")]), Some(t)).unwrap();
        assert_eq!(c.max_height, 480);
        let c = Config::from_vars(&vars(&[]), Some(t)).unwrap();
        assert_eq!(c.max_height, 720);
        assert_eq!(c.public_url.as_str(), "https://t.example/");
    }

    #[test]
    fn retention_logging_and_emote_options() {
        let c = Config::from_vars(&vars(&[("RT_PUBLIC_URL", "https://w.example")]), None).unwrap();
        assert_eq!(c.cache_ttl_secs, 3600);
        assert_eq!(c.log_dir, PathBuf::from("logs"));
        assert_eq!(c.log_keep_days, 14);
        assert!(c.log_chat);
        assert!(c.emotes.enabled);
        assert!(c.emotes.sets.is_empty());
        assert_eq!(c.emotes.api_base, "https://7tv.io/v3");
        assert_eq!(c.emotes.cdn_base, "https://cdn.7tv.app");
        assert_eq!(c.room_idle_days, 30);
        let c = Config::from_vars(
            &vars(&[
                ("RT_PUBLIC_URL", "https://w.example"),
                ("RT_CACHE_TTL_MINUTES", "0"),
                ("RT_LOG_CHAT", "false"),
                ("RT_EMOTES", "false"),
                ("RT_7TV_EMOTE_SETS", "01ABC, 01DEF"),
                ("RT_ROOM_IDLE_DAYS", "0"),
            ]),
            None,
        )
        .unwrap();
        assert_eq!(c.cache_ttl_secs, 0);
        assert!(!c.log_chat);
        assert!(!c.emotes.enabled);
        assert_eq!(c.emotes.sets, vec!["01ABC", "01DEF"]);
        assert_eq!(c.room_idle_days, 0);
        assert!(Config::from_vars(&vars(&[("RT_PUBLIC_URL", "https://w.example"), ("RT_7TV_EMOTE_SETS", "../x")]), None).is_err());
    }

    #[test]
    fn extra_args_shell_split() {
        let c = Config::from_vars(
            &vars(&[("RT_PUBLIC_URL", "https://w.example"), ("RT_YTDLP_EXTRA_ARGS", "--extractor-args \"youtube:player_client=tv\"")]),
            None,
        )
        .unwrap();
        assert_eq!(c.ytdlp.extra_args, vec!["--extractor-args", "youtube:player_client=tv"]);
    }
}
