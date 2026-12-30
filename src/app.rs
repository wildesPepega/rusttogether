use std::sync::Arc;
use std::time::Duration;

use axum::{Router, routing::get};

use crate::config::Config;
use crate::db::{Db, q};
use crate::media::cache::ChunkCache;
use crate::media::download::Downloads;
use crate::media::{AccessList, MediaManager, MediaService, Resolver, YtdlpResolver};
use crate::room::actor::{RoomDeps, Rooms};
use crate::sponsorblock::{SegmentSource, SponsorBlock};
use crate::tokens::{MediaTokenKey, load_or_create_key};
use crate::youtube::ytdlp::Ytdlp;

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<Config>,
    pub db: Db,
    pub http: reqwest::Client,
    pub tokens: Arc<MediaTokenKey>,
    pub access: Arc<AccessList>,
    pub cache: Arc<ChunkCache>,
    pub media: Arc<MediaManager>,
    pub rooms: Arc<Rooms>,
    pub limits: Arc<crate::limits::Limits>,
    /// A room connection that says nothing for this long is dead.
    pub ws_idle: Duration,
    pub oauth_states: Arc<crate::auth::discord::OAuthStates>,
    pub room_logins: Arc<crate::auth::session::RoomLogins>,
    pub room_login_grace: Duration,
    pub emotes: Arc<crate::emotes::Emotes>,
    pub live: Arc<crate::settings::LiveSettings>,
    pub setup: Arc<crate::setup::Setup>,
    pub jellyfin: Arc<crate::jellyfin::Jellyfin>,
    pub jf_media: Arc<crate::jellyfin::media::JellyfinMedia>,
}

/// Test seams; production passes `Overrides::default()`.
#[derive(Default)]
pub struct Overrides {
    pub resolver: Option<Arc<dyn Resolver>>,
    pub media: Option<Arc<dyn MediaService>>,
    pub segments: Option<Arc<dyn SegmentSource>>,
    pub ready_timeout: Option<Duration>,
    pub ws_idle: Option<Duration>,
    pub room_login_grace: Option<Duration>,
}

impl AppState {
    pub async fn new(cfg: Arc<Config>, db: Db, ov: Overrides) -> anyhow::Result<AppState> {
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .user_agent(concat!("rusttogether/", env!("CARGO_PKG_VERSION")))
            .build()?;
        let tokens = Arc::new(load_or_create_key(cfg.secret.as_deref(), &cfg.data_dir)?);
        let cache = ChunkCache::open(cfg.cache_dir.clone(), cfg.cache_max_bytes).await?;
        let access = Arc::new(AccessList::new(Some(cache.clone())));
        let limits = Arc::new(crate::limits::Limits::load(cfg.limits, &db).await?);
        let live = Arc::new(crate::settings::LiveSettings::load(&cfg, &db).await?);
        let ytdlp = Ytdlp::new(cfg.ytdlp.clone()).with_limits(limits.clone()).with_live(live.clone());
        let resolver: Arc<dyn Resolver> = match ov.resolver {
            Some(r) => r,
            None => Arc::new(YtdlpResolver { ytdlp: ytdlp.clone(), max_height: cfg.max_height }),
        };
        let downloads = Downloads::new(
            ytdlp,
            cfg.ffmpeg_path.clone(),
            cfg.cache_dir.join("downloads"),
            cfg.max_height,
            Some(cache.clone()),
        );
        downloads.scan_existing().await;
        // over HTTP/2 the retry of a stalled request would go through the same stalled connection
        let media_http = reqwest::Client::builder()
            .http1_only()
            .connect_timeout(std::time::Duration::from_secs(10))
            .user_agent(concat!("rusttogether/", env!("CARGO_PKG_VERSION")))
            .build()?;
        let media = MediaManager::new(resolver, media_http, cache.clone(), downloads);
        let segments: Arc<dyn SegmentSource> = match ov.segments {
            Some(s) => s,
            None => Arc::new(SponsorBlock { http: http.clone(), base: cfg.sponsorblock_api.clone(), db: db.clone() }),
        };
        let jellyfin = Arc::new(crate::jellyfin::Jellyfin::new(http.clone()));
        let jf_media = Arc::new(crate::jellyfin::media::JellyfinMedia::new(jellyfin.clone(), live.clone()));
        let routed = crate::jellyfin::media::RoutedMedia { youtube: ov.media.unwrap_or_else(|| media.clone()), jellyfin: jf_media.clone() };
        let rooms = Rooms::new(RoomDeps {
            db: db.clone(),
            limits: limits.clone(),
            live: live.clone(),
            media: Arc::new(routed),
            segments,
            access: access.clone(),
            tokens: tokens.clone(),
            cfg: cfg.clone(),
            ready_timeout: ov.ready_timeout.unwrap_or(Duration::from_secs(5)),
        });
        let emote_sources = live.text().emote_sets;
        let emotes = Arc::new(crate::emotes::Emotes::new(http.clone(), cfg.emotes.clone(), cfg.cache_dir.join("emotes")));
        emotes.set_sources(emote_sources);
        let setup = Arc::new(crate::setup::Setup::load(&db).await?);
        Ok(AppState { cfg, db, http, tokens, access, cache, media, rooms, emotes, live, setup, jellyfin, jf_media,
            limits,
            ws_idle: ov.ws_idle.unwrap_or(Duration::from_secs(90)),
            oauth_states: Arc::default(),
            room_logins: Arc::default(),
            room_login_grace: ov.room_login_grace.unwrap_or(crate::auth::session::ROOM_LOGIN_GRACE),
        })
    }

    /// Back to the first-start setup without a restart (console command `reset-setup`).
    pub async fn reopen_setup(&self) -> anyhow::Result<()> {
        self.db
            .call(|c| {
                q::delete_setting(c, crate::settings::KEY_SETUP_DONE)?;
                q::delete_setting(c, crate::settings::KEY_ADMINS)
            })
            .await?;
        self.live.set_admins(Vec::new());
        self.setup.set_done(false);
        Ok(())
    }

    /// Deletes cached videos and pictures unused for the configured time (0 = keep).
    pub fn sweep_cache(&self) {
        let ttl = self.live.cache_ttl_secs();
        if ttl == 0 {
            return;
        }
        self.media.sweep(ttl);
        for dir in ["thumbs", "storyboards", "subs"] {
            crate::media::cache::prune_old_files(&self.cfg.cache_dir.join(dir), Duration::from_secs(ttl));
        }
    }

    /// Deletes rooms nobody joined for the configured number of days (0 = keep); rooms with people inside stay.
    /// Returns the names of the deleted rooms.
    pub async fn sweep_rooms(&self) -> Vec<String> {
        let days = self.live.room_idle_days();
        if days == 0 {
            return Vec::new();
        }
        let before = crate::util::now_unix().saturating_sub(days.saturating_mul(86_400)) as i64;
        let idle = match self.db.call(move |c| q::idle_rooms(c, before)).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("Unbenutzte Räume suchen: {e:#}");
                return Vec::new();
            }
        };
        let mut deleted = Vec::new();
        for (id, name) in idle {
            if self.live.room_idle_days() != days {
                break;
            }
            match self.rooms.delete_if_idle(id, before).await {
                Ok(false) => continue,
                Ok(true) => {
                    tracing::info!("Raum „{name}“ gelöscht: seit {days} Tagen nicht benutzt");
                    deleted.push(name);
                }
                Err(e) => tracing::warn!("Raum {id} löschen: {e:#}"),
            }
        }
        deleted
    }
}

impl AppState {
    /// The visitor's address, as far as our own proxies vouch for it.
    pub fn client_ip(&self, headers: &axum::http::HeaderMap, peer: std::net::SocketAddr) -> std::net::IpAddr {
        self.cfg.trusted_proxies.client_ip(headers, peer, self.live.cloudflared())
    }
}

pub fn build_router(state: AppState) -> Router {
    let router = Router::new()
        .route("/healthz", get(crate::web::healthz))
        .merge(crate::media::http::routes())
        .merge(crate::jellyfin::http::routes())
        .merge(crate::room::ws::routes())
        .merge(crate::auth::http::routes())
        .merge(crate::web::api_routes())
        .merge(crate::admin::routes())
        .merge(crate::setup::routes())
        .merge(crate::web::page_routes());
    let router = crate::web::with_csrf(router, &state);
    router.layer(axum::middleware::from_fn_with_state(state.clone(), crate::setup::gate)).with_state(state)
}
