use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use rusttogether::app::{AppState, Overrides, build_router};
use rusttogether::config::Config;
use rusttogether::db::{Db, q};
use rusttogether::tokens::random_token;
use rusttogether::youtube::ytdlp::Ytdlp;

#[derive(Parser)]
#[command(name = "rusttogether", about = "Watch-Together-Server für YouTube")]
struct Cli {
    /// TOML-Konfigurationsdatei (sonst RT_CONFIG; Umgebungsvariablen haben Vorrang)
    #[arg(long, global = true)]
    config: Option<std::path::PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Server starten (Standard)
    Serve,
    /// Raum anlegen und Einladungslink ausgeben (für Admins und lokale Tests)
    CreateRoom {
        /// Discord-ID des Besitzers
        #[arg(long)]
        owner: u64,
        /// Name des Raums
        #[arg(long)]
        name: String,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let cfg = Arc::new(Config::load(cli.config.as_deref())?);
    match cli.cmd.unwrap_or(Cmd::Serve) {
        Cmd::Serve => {
            rusttogether::logging::init(Some(&cfg.log_dir), cfg.log_keep_days);
            serve(cfg).await
        }
        Cmd::CreateRoom { owner, name } => {
            rusttogether::logging::init(None, 0);
            create_room(cfg, owner, name).await
        }
    }
}

async fn create_room(cfg: Arc<Config>, owner: u64, name: String) -> anyhow::Result<()> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > 60 {
        anyhow::bail!("Der Raumname muss 1 bis 60 Zeichen lang sein");
    }
    std::fs::create_dir_all(&cfg.data_dir)?;
    let db = Db::open(&cfg.data_dir.join("rusttogether.db"))?;
    let cats = cfg.default_categories.clone();
    let room = db.call(move |c| q::create_room(c, owner, &name, &random_token(), &cats)).await?;
    println!("{}", cfg.url(&format!("/r/{}", room.invite_token)));
    Ok(())
}

/// Daily housekeeping: update yt-dlp (the egg also updates on every start) and drop expired sessions.
fn spawn_daily(cfg: Arc<Config>, db: Db) {
    tokio::spawn(async move {
        let ytdlp = Ytdlp::new(cfg.ytdlp.clone());
        let mut tick = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_secs(86_400),
            Duration::from_secs(86_400),
        );
        loop {
            tick.tick().await;
            ytdlp.update().await;
            let now = rusttogether::util::now_unix() as i64;
            match db.call(move |c| q::delete_expired_sessions(c, now)).await {
                Ok(n) if n > 0 => tracing::info!("{n} abgelaufene Sessions gelöscht"),
                Ok(_) => {}
                Err(e) => tracing::warn!("Sessions aufräumen: {e:#}"),
            }
        }
    });
}

async fn serve(cfg: Arc<Config>) -> anyhow::Result<()> {
    tracing::info!("Starte rusttogether {}", env!("CARGO_PKG_VERSION"));
    std::fs::create_dir_all(&cfg.data_dir)?;
    let db = Db::open(&cfg.data_dir.join("rusttogether.db"))?;
    let now = rusttogether::util::now_unix() as i64;
    db.call(move |c| q::delete_expired_sessions(c, now)).await?;
    spawn_daily(cfg.clone(), db.clone());
    let state = AppState::new(cfg.clone(), db, Overrides::default()).await?;
    match state.live.cache_ttl_secs() {
        0 => tracing::info!("Videos bleiben im Cache, bis er voll ist"),
        ttl => tracing::info!("Ungenutzte Videos werden nach {} min gelöscht", ttl / 60),
    }
    match state.live.room_idle_days() {
        0 => tracing::info!("Unbenutzte Räume werden nicht automatisch gelöscht"),
        days => tracing::info!("Räume werden nach {days} Tagen ohne Besuch gelöscht"),
    }
    // every minute: cache; every hour (and at start): unused rooms. Both read the admin settings each time.
    let s = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        let mut n: u64 = 0;
        loop {
            tick.tick().await;
            s.sweep_cache();
            if n.is_multiple_of(60) {
                s.sweep_rooms().await;
            }
            n += 1;
        }
    });
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(cfg.bind).await?;
    let addr = listener.local_addr()?;
    tracing::info!("rusttogether listening on {addr}");
    tracing::info!("Öffentliche Adresse: {}", cfg.public_url);
    axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    tracing::info!("rusttogether stopped");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}
