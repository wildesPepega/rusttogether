use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;

/// One setting: environment variable, command-line flag and `.env`/TOML key are the same thing.
#[derive(Debug, Clone, Copy)]
pub struct ConfOption {
    pub var: &'static str,
    /// Long flag without the dashes.
    pub flag: &'static str,
    pub value: &'static str,
    pub help: &'static str,
    /// Test seams and endpoints for self-hosted mirrors: not shown in `--help`.
    pub hidden: bool,
}

const fn opt(var: &'static str, flag: &'static str, value: &'static str, help: &'static str) -> ConfOption {
    ConfOption { var, flag, value, help, hidden: false }
}

const fn hidden(var: &'static str, flag: &'static str, value: &'static str, help: &'static str) -> ConfOption {
    ConfOption { var, flag, value, help, hidden: true }
}

/// Every setting the server reads. README.md and .env.example list the same (checked by tests).
pub const OPTIONS: &[ConfOption] = &[
    opt("RT_PUBLIC_URL", "public-url", "URL", "Adresse der Seite im Browser, z. B. https://kino.example.de (Standard: http://localhost:<Port>)"),
    opt("RT_BIND", "bind", "ADDR:PORT", "Adresse und Port, auf denen der Server lauscht (Standard: 0.0.0.0:<Port>)"),
    opt("SERVER_PORT", "port", "PORT", "Port, wenn --bind fehlt (Standard 8080; setzt Pterodactyl automatisch)"),
    opt("RT_DISCORD_CLIENT_ID", "discord-client-id", "ID", "Client ID der Discord-Anwendung (sonst bei der Einrichtung)"),
    opt("RT_DISCORD_CLIENT_SECRET", "discord-client-secret", "SECRET", "Client Secret der Discord-Anwendung (besser in .env als auf der Kommandozeile)"),
    opt("RT_ALLOWED_USER_IDS", "allowed-user-ids", "IDS", "Discord-IDs, die immer Räume erstellen dürfen, durch Komma getrennt"),
    opt("RT_GUILD_ID", "guild-id", "ID", "Discord-Server, dessen Rolle zum Erstellen berechtigt"),
    opt("RT_ROLE_ID", "role-id", "ID", "Rolle auf diesem Discord-Server, die zum Erstellen berechtigt"),
    opt("RT_DATA_DIR", "data-dir", "DIR", "Ordner für Datenbank und Schlüssel (Standard data)"),
    opt("RT_CACHE_DIR", "cache-dir", "DIR", "Ordner für Video-Cache, Vorschaubilder, Untertitel (Standard cache)"),
    opt("RT_CACHE_MAX_GB", "cache-max-gb", "GB", "Höchstgröße des Video-Caches in GB (Standard 20)"),
    opt("RT_CACHE_TTL_MINUTES", "cache-ttl-minutes", "MIN", "Ungenutzte Videos löschen nach so vielen Minuten, 0 = nie (Standard 60; die Einrichtung und /admin überschreiben das)"),
    opt("RT_ROOM_IDLE_DAYS", "room-idle-days", "DAYS", "Leere Räume löschen nach so vielen Tagen, 0 = nie (Standard 30; die Einrichtung und /admin überschreiben das)"),
    opt("RT_MAX_HEIGHT", "max-height", "PIXELS", "Höchste Videoauflösung in Zeilen (Standard 1080)"),
    opt("RT_SPONSORBLOCK_CATEGORIES", "sponsorblock-categories", "LIST", "SponsorBlock-Kategorien neuer Räume (Standard sponsor,selfpromo,interaction)"),
    opt("RT_YTDLP", "ytdlp", "PATH", "yt-dlp (Standard bin/yt-dlp, sonst yt-dlp aus dem PATH)"),
    opt("RT_JS_RUNTIME", "js-runtime", "RUNTIME", "JS-Laufzeit für yt-dlp (Standard deno:bin/deno, sonst deno oder node aus dem PATH)"),
    opt("RT_FFMPEG", "ffmpeg", "PATH", "ffmpeg (Standard bin/ffmpeg, sonst ffmpeg aus dem PATH)"),
    opt("RT_YTDLP_COOKIES", "ytdlp-cookies", "FILE", "cookies.txt für yt-dlp, falls YouTube den Server blockt"),
    opt("RT_YTDLP_EXTRA_ARGS", "ytdlp-extra-args", "ARGS", "Weitere Argumente für yt-dlp"),
    opt("RT_EMOTES", "emotes", "BOOL", "7TV-Emotes im Chat (Standard true)"),
    opt("RT_7TV_EMOTE_SETS", "7tv-emote-sets", "IDS", "Feste 7TV-Emote-Set-IDs, durch Komma getrennt (weitere unter /admin)"),
    opt("RT_SECRET", "secret", "SECRET", "Schlüssel für Medien-Tokens (Standard: erzeugt und in data/ gespeichert)"),
    opt("RT_LOG_DIR", "log-dir", "DIR", "Ordner für logs/latest.log und Archive (Standard logs)"),
    opt("RT_LOG_KEEP_DAYS", "log-keep-days", "DAYS", "Log-Archive löschen nach so vielen Tagen, 0 = nie (Standard 14)"),
    opt("RT_LOG_CHAT", "log-chat", "BOOL", "Chatnachrichten ins Log schreiben (Standard true)"),
    opt("RT_AUTO_UPDATE", "auto-update", "BOOL", "Beim Start neue Version von GitHub installieren (Standard: unter Pterodactyl true, sonst false)"),
    opt("RT_TRUSTED_PROXIES", "trusted-proxies", "LIST", "Reverse-Proxys, denen X-Forwarded-For geglaubt wird: private, none, IPs oder Netze (Standard private)"),
    opt("RT_CLOUDFLARED", "cloudflared", "BOOL", "Der Server ist nur über einen cloudflared-Tunnel erreichbar: Besucher-IP von Cloudflare nehmen (Standard false; gesetzt = unter /admin gesperrt)"),
    opt("RT_LIMIT_JOIN", "limit-join", "N", "Raumbeitritte pro Minute und IP, 0 = aus (Standard 20; gesetzt = unter /admin gesperrt)"),
    opt("RT_LIMIT_PASSWORD", "limit-password", "N", "Falsche Raumpasswörter pro 10 Minuten und IP, 0 = aus (Standard 10; gesetzt = unter /admin gesperrt)"),
    opt("RT_LIMIT_CODE", "limit-code", "N", "Joincode-Eingaben pro Minute und IP, 0 = aus (Standard 20; gesetzt = unter /admin gesperrt)"),
    opt("RT_LIMIT_GUEST_ROOMS", "limit-guest-rooms", "N", "Neue Räume ohne Login pro Stunde und IP, 0 = aus (Standard 5; gesetzt = unter /admin gesperrt)"),
    opt("RT_LIMIT_SEARCH", "limit-search", "N", "YouTube-Suchen pro Minute und Gast, 0 = aus (Standard 10; gesetzt = unter /admin gesperrt)"),
    opt("RT_LIMIT_ADD", "limit-add", "N", "Eingereihte Videos und Links pro Minute und IP, 0 = aus (Standard 30; gesetzt = unter /admin gesperrt)"),
    opt("RT_LIMIT_COMMANDS", "limit-commands", "N", "Befehle im Raum pro Sekunde und Gast, 0 = aus (Standard 10; gesetzt = unter /admin gesperrt)"),
    opt("RT_LIMIT_CHAT", "limit-chat", "N", "Chatnachrichten pro 5 Sekunden und Gast, 0 = aus (Standard 5; gesetzt = unter /admin gesperrt)"),
    opt("RT_LIMIT_REACTIONS", "limit-reactions", "N", "Reaktionen pro 3 Sekunden und Gast, 0 = aus (Standard 5; gesetzt = unter /admin gesperrt)"),
    opt("RT_LIMIT_LOOKUPS", "limit-lookups", "N", "Gleichzeitige yt-dlp-Abfragen, 1 bis 64 (Standard 4; gesetzt = unter /admin gesperrt)"),
    opt("RT_LIMIT_DOWNLOADS", "limit-downloads", "N", "Gleichzeitige Video-Downloads, 1 bis 64 (Standard 2; gesetzt = unter /admin gesperrt)"),
    opt("RUST_LOG", "log-level", "FILTER", "Ausführlichkeit: error, warn, info, debug (Standard info)"),
    hidden("RT_DISCORD_API_BASE", "discord-api-base", "URL", "Discord-API (Standard https://discord.com/api/v10)"),
    hidden("RT_DISCORD_AUTHORIZE_URL", "discord-authorize-url", "URL", "Discord-Anmeldeseite (Standard https://discord.com/oauth2/authorize)"),
    hidden("RT_SPONSORBLOCK_API", "sponsorblock-api", "URL", "SponsorBlock-API (Standard https://sponsor.ajay.app)"),
    hidden("RT_7TV_API", "7tv-api", "URL", "7TV-API (Standard https://7tv.io/v3)"),
    hidden("RT_7TV_CDN", "7tv-cdn", "URL", "7TV-Bilder (Standard https://cdn.7tv.app)"),
];

/// Where settings come from, strongest first: flags, environment, `.env` file, TOML file.
#[derive(Debug, Default)]
pub struct Sources {
    pub flags: HashMap<String, String>,
    pub env: HashMap<String, String>,
    /// Read when it exists; a missing file is fine.
    pub dotenv: Option<PathBuf>,
    pub toml: Option<String>,
}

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
    /// TMPDIR for yt-dlp runs (the standalone build unpacks ~85 MB per run there). Not /tmp: on Pterodactyl
    /// that is a 100 MB tmpfs, two parallel runs overflow it.
    pub tmp_dir: PathBuf,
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
    /// No public URL was configured; http://localhost:<port> is used.
    pub public_url_defaulted: bool,
    /// tracing filter (`RUST_LOG`).
    pub log_filter: String,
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
    /// Self-update at start; None = decided by the environment (see update::enabled).
    pub auto_update: Option<bool>,
    pub emotes: EmoteConfig,
    /// Rooms nobody joined for this many days are deleted (0 = keep); the admin page can change it.
    pub room_idle_days: u64,
    /// Rate limits set here are fixed, in the order of `limits::DEFS`.
    pub limits: [Option<u32>; crate::limits::COUNT],
    pub trusted_proxies: crate::proxy::TrustedProxies,
    /// Behind a cloudflared tunnel; `None`: the admin page decides.
    pub cloudflared: Option<bool>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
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
        debug_assert!(OPTIONS.iter().any(|o| o.var == k), "{k} fehlt in config::OPTIONS");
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

        let bind = match v.get("RT_BIND") {
            Some(b) => b.parse().map_err(|e: std::net::AddrParseError| ConfigError::Invalid("RT_BIND", e.to_string()))?,
            None => {
                let port: u16 = v.parse("SERVER_PORT", 8080)?;
                SocketAddr::from(([0, 0, 0, 0], port))
            }
        };
        let public_url_defaulted = v.get("RT_PUBLIC_URL").is_none();
        let public_url: url::Url = v
            .get("RT_PUBLIC_URL")
            .map(str::to_string)
            .unwrap_or_else(|| format!("http://localhost:{}", bind.port()))
            .parse()
            .map_err(|e: url::ParseError| ConfigError::Invalid("RT_PUBLIC_URL", e.to_string()))?;
        if public_url.scheme() != "http" && public_url.scheme() != "https" {
            return Err(ConfigError::Invalid("RT_PUBLIC_URL", "nur http/https".into()));
        }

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
        let mut limits = [None; crate::limits::COUNT];
        for (slot, d) in limits.iter_mut().zip(&crate::limits::DEFS) {
            *slot = v.opt(d.var)?;
            if slot.is_some_and(|n| !d.valid(n)) {
                return Err(ConfigError::Invalid(d.var, format!("muss zwischen {} und {} liegen", d.min, d.max)));
            }
        }
        let trusted_proxies = crate::proxy::TrustedProxies::parse(&v.list("RT_TRUSTED_PROXIES", "private"))
            .map_err(|bad| ConfigError::Invalid("RT_TRUSTED_PROXIES", format!("„{bad}“ ist weder private noch none noch eine IP oder ein Netz")))?;

        Ok(Config {
            bind,
            public_url,
            public_url_defaulted,
            log_filter: v.string("RUST_LOG", "info"),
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
                tmp_dir: PathBuf::from(v.string("RT_DATA_DIR", "data")).join("tmp"),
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
            auto_update: match v.get("RT_AUTO_UPDATE") {
                None => None,
                Some(_) => Some(v.flag("RT_AUTO_UPDATE", false)?),
            },
            emotes: EmoteConfig {
                enabled: v.flag("RT_EMOTES", true)?,
                sets: emote_sets,
                api_base: v.string("RT_7TV_API", "https://7tv.io/v3").trim_end_matches('/').to_string(),
                cdn_base: v.string("RT_7TV_CDN", "https://cdn.7tv.app").trim_end_matches('/').to_string(),
            },
            room_idle_days: v.parse("RT_ROOM_IDLE_DAYS", 30)?,
            limits,
            trusted_proxies,
            cloudflared: v.get("RT_CLOUDFLARED").map(|_| v.flag("RT_CLOUDFLARED", false)).transpose()?,
        })
    }

    /// Merges the sources (flags > environment > `.env` > TOML) and builds the config.
    pub fn from_sources(src: Sources) -> anyhow::Result<Config> {
        let mut vars: HashMap<String, String> = HashMap::new();
        if let Some(path) = &src.dotenv
            && path.exists()
        {
            let items = dotenvy::from_path_iter(path)
                .map_err(|e| anyhow::anyhow!("{} nicht lesbar: {e}", path.display()))?;
            for item in items {
                let (k, v) = item.map_err(|e| anyhow::anyhow!("{} ist fehlerhaft: {e}", path.display()))?;
                vars.insert(k, v);
            }
        }
        for layer in [src.env, src.flags] {
            for (k, v) in layer {
                if !v.trim().is_empty() {
                    vars.insert(k, v);
                }
            }
        }
        Ok(Config::from_vars(&vars, src.toml.as_deref())?)
    }

    /// The real start: process environment, `env_file` (default `.env` in the working directory),
    /// the TOML file from `--config` or `RT_CONFIG`, and the command-line flags. Then the helper
    /// programs: the bundled ones in `bin/`, else those on the PATH.
    pub fn load(config_path: Option<&std::path::Path>, env_file: Option<&std::path::Path>, flags: HashMap<String, String>) -> anyhow::Result<Config> {
        let env: HashMap<String, String> = std::env::vars().collect();
        let path = config_path
            .map(|p| p.to_path_buf())
            .or_else(|| env.get("RT_CONFIG").filter(|s| !s.trim().is_empty()).map(PathBuf::from));
        let toml = match path {
            Some(path) => Some(
                std::fs::read_to_string(&path)
                    .map_err(|e| anyhow::anyhow!("Konfigurationsdatei {} nicht lesbar: {e}", path.display()))?,
            ),
            None => None,
        };
        let dotenv = env_file.map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from(".env"));
        let explicit = |k: &str| flags.get(k).or_else(|| env.get(k)).filter(|v| !v.trim().is_empty()).cloned();
        let (ytdlp_set, ffmpeg_set, js_set) = (explicit("RT_YTDLP"), explicit("RT_FFMPEG"), explicit("RT_JS_RUNTIME"));
        let mut cfg = Config::from_sources(Sources { flags, env: env.clone(), dotenv: Some(dotenv.clone()), toml })?;
        // values from .env or the TOML file count as explicit too
        let configured = |set: Option<String>, current: &std::path::Path, default: &str| {
            set.or_else(|| (current != std::path::Path::new(default)).then(|| current.display().to_string()))
        };
        let dirs: Vec<PathBuf> = env.get("PATH").map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
        let ytdlp = configured(ytdlp_set, &cfg.ytdlp.path, "bin/yt-dlp");
        cfg.ytdlp.path = PathBuf::from(pick_tool(ytdlp.as_deref(), std::path::Path::new("bin/yt-dlp"), &["yt-dlp"], &dirs));
        let ffmpeg = configured(ffmpeg_set, &cfg.ffmpeg_path, "bin/ffmpeg");
        cfg.ffmpeg_path = PathBuf::from(pick_tool(ffmpeg.as_deref(), std::path::Path::new("bin/ffmpeg"), &["ffmpeg"], &dirs));
        let js = js_set.or_else(|| (cfg.ytdlp.js_runtime != "deno:bin/deno").then(|| cfg.ytdlp.js_runtime.clone()));
        cfg.ytdlp.js_runtime = js_runtime(js.as_deref(), std::path::Path::new("bin/deno"), &dirs);
        Ok(cfg)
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

/// Is a helper program there? `spec` is a path (`bin/ffmpeg`), a name on the PATH (`ffmpeg`) or a
/// yt-dlp runtime spec (`deno:bin/deno`, `node`).
pub fn tool_available(spec: &str, dirs: &[PathBuf]) -> bool {
    let spec = spec.split_once(':').map_or(spec, |(_, p)| p);
    if spec.contains('/') { executable(std::path::Path::new(spec)) } else { on_path(spec, dirs) }
}

fn executable(p: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn on_path(name: &str, dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|d| executable(&d.join(name)))
}

/// A helper program: the configured path, else the bundled one, else one on the PATH, else the
/// bundled path anyway (the start check then says what is missing).
pub fn pick_tool(explicit: Option<&str>, bundled: &std::path::Path, names: &[&str], dirs: &[PathBuf]) -> String {
    if let Some(e) = explicit {
        return e.to_string();
    }
    if executable(bundled) {
        return bundled.display().to_string();
    }
    names.iter().find(|n| on_path(n, dirs)).map(|n| n.to_string()).unwrap_or_else(|| bundled.display().to_string())
}

/// yt-dlp's `--js-runtimes` value: configured, bundled deno, deno or node from the PATH.
pub fn js_runtime(explicit: Option<&str>, bundled_deno: &std::path::Path, dirs: &[PathBuf]) -> String {
    if let Some(e) = explicit {
        return e.to_string();
    }
    if executable(bundled_deno) {
        return format!("deno:{}", bundled_deno.display());
    }
    ["deno", "node"]
        .iter()
        .find(|n| on_path(n, dirs))
        .map(|n| n.to_string())
        .unwrap_or_else(|| format!("deno:{}", bundled_deno.display()))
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
    fn public_url_defaults_to_localhost() {
        let c = Config::from_vars(&vars(&[]), None).unwrap();
        assert_eq!(c.public_url.as_str(), "http://localhost:8080/");
        assert!(c.public_url_defaulted);
        let c = Config::from_vars(&vars(&[("SERVER_PORT", "9000")]), None).unwrap();
        assert_eq!(c.public_url.as_str(), "http://localhost:9000/");
        let c = Config::from_vars(&vars(&[("RT_BIND", "127.0.0.1:7000")]), None).unwrap();
        assert_eq!(c.public_url.as_str(), "http://localhost:7000/");
        let c = Config::from_vars(&vars(&[("RT_PUBLIC_URL", "https://w.example")]), None).unwrap();
        assert!(!c.public_url_defaulted);
        assert!(Config::from_vars(&vars(&[("RT_PUBLIC_URL", "ftp://w.example")]), None).is_err());
    }

    #[test]
    fn options_table_is_consistent() {
        let mut flags = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        for o in OPTIONS {
            assert!(flags.insert(o.flag), "flag twice: {}", o.flag);
            assert!(names.insert(o.var), "variable twice: {}", o.var);
            assert!(o.flag.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'), "{}", o.flag);
            assert!(!o.help.is_empty(), "{}", o.var);
        }
        // every variable from_vars reads is in the table (Vars::get checks this in debug builds)
        Config::from_vars(&vars(&[]), None).unwrap();
    }

    #[test]
    fn sources_in_order_flag_env_dotenv_toml() {
        let dir = tempfile::tempdir().unwrap();
        let dotenv = dir.path().join(".env");
        std::fs::write(
            &dotenv,
            "# comment\nRT_MAX_HEIGHT=720\nexport RT_CACHE_MAX_GB=\"5\"\nRT_LOG_KEEP_DAYS=3\nRT_ROOM_IDLE_DAYS=9\n",
        )
        .unwrap();
        let toml = "max_height = 480\ncache_max_gb = 7\nlog_keep_days = 4\nroom_idle_days = 8\nmax_height_unused = 1";
        let c = Config::from_sources(Sources {
            flags: vars(&[("RT_MAX_HEIGHT", "1440")]),
            env: vars(&[("RT_CACHE_MAX_GB", "2")]),
            dotenv: Some(dotenv.clone()),
            toml: Some(toml.to_string()),
        })
        .unwrap();
        assert_eq!(c.max_height, 1440, "flag wins");
        assert_eq!(c.cache_max_bytes, 2_000_000_000, "then the environment");
        assert_eq!(c.log_keep_days, 3, "then .env");
        assert_eq!(c.room_idle_days, 9, ".env over the TOML file");
        // a missing .env file is fine, a broken one is not
        assert!(Config::from_sources(Sources { dotenv: Some(dir.path().join("nope")), ..Sources::default() }).is_ok());
        std::fs::write(&dotenv, "RT_MAX_HEIGHT=\"unterminated\n").unwrap();
        assert!(Config::from_sources(Sources { dotenv: Some(dotenv), ..Sources::default() }).is_err());
    }

    #[test]
    fn log_filter_from_rust_log() {
        assert_eq!(Config::from_vars(&vars(&[]), None).unwrap().log_filter, "info");
        assert_eq!(Config::from_vars(&vars(&[("RUST_LOG", "debug")]), None).unwrap().log_filter, "debug");
    }

    #[test]
    fn tools_fall_back_to_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let path = dir.path().join("path");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        let exe = |p: &std::path::Path| {
            std::fs::write(p, "#!/bin/sh\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let dirs = vec![path.clone()];
        // nothing anywhere: keep the default, the start check reports it
        assert_eq!(pick_tool(None, &bin.join("yt-dlp"), &["yt-dlp"], &dirs), bin.join("yt-dlp").display().to_string());
        exe(&path.join("yt-dlp"));
        assert_eq!(pick_tool(None, &bin.join("yt-dlp"), &["yt-dlp"], &dirs), "yt-dlp");
        // the bundled one wins over the PATH, an explicit setting over both
        exe(&bin.join("yt-dlp"));
        assert_eq!(pick_tool(None, &bin.join("yt-dlp"), &["yt-dlp"], &dirs), bin.join("yt-dlp").display().to_string());
        assert_eq!(pick_tool(Some("/opt/yt"), &bin.join("yt-dlp"), &["yt-dlp"], &dirs), "/opt/yt");
        // JS runtime: bundled deno, else deno or node from the PATH
        assert_eq!(js_runtime(None, &bin.join("deno"), &dirs), format!("deno:{}", bin.join("deno").display()));
        exe(&path.join("node"));
        assert_eq!(js_runtime(None, &bin.join("deno"), &dirs), "node");
        exe(&path.join("deno"));
        assert_eq!(js_runtime(None, &bin.join("deno"), &dirs), "deno");
        exe(&bin.join("deno"));
        assert_eq!(js_runtime(None, &bin.join("deno"), &dirs), format!("deno:{}", bin.join("deno").display()));
        assert_eq!(js_runtime(Some("node"), &bin.join("deno"), &dirs), "node");
        assert!(tool_available("node", &dirs));
        assert!(tool_available(&format!("deno:{}", bin.join("deno").display()), &dirs));
        assert!(!tool_available("ffmpeg", &dirs));
        assert!(!tool_available(&bin.join("ffmpeg").display().to_string(), &dirs));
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
    fn rate_limits_and_proxies() {
        let c = Config::from_vars(&vars(&[]), None).unwrap();
        assert!(c.limits.iter().all(Option::is_none));
        assert_eq!(c.cloudflared, None);
        let c = Config::from_vars(&vars(&[("RT_CLOUDFLARED", "false")]), None).unwrap();
        assert_eq!(c.cloudflared, Some(false));
        let c = Config::from_vars(&vars(&[("RT_LIMIT_CHAT", "0"), ("RT_LIMIT_DOWNLOADS", "3")]), None).unwrap();
        assert_eq!(c.limits[crate::limits::Limit::Chat as usize], Some(0));
        assert_eq!(c.limits[crate::limits::Limit::Downloads as usize], Some(3));
        for (k, v) in [("RT_LIMIT_DOWNLOADS", "0"), ("RT_LIMIT_JOIN", "-1"), ("RT_LIMIT_JOIN", "10001"), ("RT_TRUSTED_PROXIES", "private,nix")] {
            assert!(Config::from_vars(&vars(&[(k, v)]), None).is_err(), "{k}={v}");
        }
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
