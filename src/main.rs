use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::{Arg, CommandFactory, FromArgMatches, Parser, Subcommand};
use rusttogether::app::{AppState, Overrides, build_router};
use rusttogether::config::{Config, OPTIONS};
use rusttogether::db::{Db, q};
use rusttogether::tokens::random_token;
use rusttogether::youtube::ytdlp::Ytdlp;

#[derive(Parser)]
#[command(
    name = "rusttogether",
    version,
    about = "Watch-Together-Server für YouTube",
    after_help = "Jede Option geht auch als Umgebungsvariable oder als Zeile in .env, z. B. RT_PUBLIC_URL=https://kino.example.de.\n\
                  Vorrang: Kommandozeile, dann Umgebung, dann .env, dann die Datei aus --config."
)]
struct Cli {
    /// TOML-Konfigurationsdatei (sonst RT_CONFIG)
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,
    /// .env-Datei (Standard: .env im aktuellen Ordner, falls vorhanden)
    #[arg(long, global = true, value_name = "FILE")]
    env_file: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Server starten (Standard)
    Serve,
    /// Einrichtung zurücksetzen: beim nächsten Start Admin und Grundeinstellungen neu festlegen
    ResetSetup,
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

/// Parses the command line; every entry of `config::OPTIONS` is a flag, before or after the subcommand.
fn parse_cli() -> (Cli, HashMap<String, String>) {
    let mut cmd = Cli::command();
    for o in OPTIONS {
        cmd = cmd.arg(Arg::new(o.var).long(o.flag).value_name(o.value).help(o.help).hide(o.hidden).global(true));
    }
    let matches = cmd.get_matches();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    let sub = matches.subcommand().map(|(_, m)| m);
    let mut flags = HashMap::new();
    for o in OPTIONS {
        if let Some(v) = sub.and_then(|m| m.get_one::<String>(o.var)).or_else(|| matches.get_one::<String>(o.var)) {
            flags.insert(o.var.to_string(), v.clone());
        }
    }
    (cli, flags)
}

fn main() -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let res = rt.block_on(run());
    // database writes may finish, but nothing keeps a stopped server alive
    rt.shutdown_timeout(Duration::from_secs(2));
    res
}

async fn run() -> anyhow::Result<()> {
    let (cli, flags) = parse_cli();
    let cfg = Arc::new(Config::load(cli.config.as_deref(), cli.env_file.as_deref(), flags)?);
    match cli.cmd.unwrap_or(Cmd::Serve) {
        Cmd::Serve => {
            rusttogether::logging::init(Some(&cfg.log_dir), cfg.log_keep_days, &cfg.log_filter);
            serve(cfg).await
        }
        Cmd::ResetSetup => {
            std::fs::create_dir_all(&cfg.data_dir)?;
            let db = Db::open(&cfg.data_dir.join("rusttogether.db"))?;
            rusttogether::setup::reset(&db)?;
            println!("Einrichtung zurückgesetzt. Starte den Server neu; der Einrichtungslink steht dann in der Konsole.");
            Ok(())
        }
        Cmd::CreateRoom { owner, name } => {
            rusttogether::logging::init(None, 0, &cfg.log_filter);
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

/// Says early which helper programs are missing, instead of failing at the first video.
fn check_tools(cfg: &Config) {
    let dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let tools = [
        ("yt-dlp", cfg.ytdlp.path.display().to_string()),
        ("ffmpeg", cfg.ffmpeg_path.display().to_string()),
        ("JS-Laufzeit (deno oder node)", cfg.ytdlp.js_runtime.clone()),
    ];
    for (name, spec) in tools {
        if rusttogether::config::tool_available(&spec, &dirs) {
            tracing::info!("{name}: {spec}");
        } else {
            tracing::warn!("{name} nicht gefunden ({spec}). Installieren oder scripts/install-tools.sh ausführen.");
        }
    }
}

async fn serve(cfg: Arc<Config>) -> anyhow::Result<()> {
    tracing::info!("Starte rusttogether {}", env!("CARGO_PKG_VERSION"));
    rusttogether::update::at_start(cfg.auto_update).await;
    if cfg.public_url_defaulted {
        tracing::warn!("RT_PUBLIC_URL ist nicht gesetzt: nehme {}. Für Zugriff von anderen Geräten die Adresse aus der Browserzeile eintragen.", cfg.public_url);
    }
    check_tools(&cfg);
    std::fs::create_dir_all(&cfg.data_dir)?;
    // yt-dlp temp dirs of runs that were still going when the server last stopped
    rusttogether::youtube::ytdlp::clean_tmp(&cfg.ytdlp.tmp_dir);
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
    let setup = state.setup.clone();
    spawn_console(state.clone());
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(cfg.bind).await?;
    let addr = listener.local_addr()?;
    tracing::info!("rusttogether listening on {addr}");
    tracing::info!("Öffentliche Adresse: {}", cfg.public_url);
    if !setup.done() {
        announce_setup(&cfg, &setup);
    }
    let (stop, mut stopping) = tokio::sync::watch::channel(false);
    let server = axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            let _ = stop.send(true);
        });
    tokio::select! {
        r = server => r?,
        // a slow or dead connection must not hold up the stop
        _ = async {
            if stopping.wait_for(|s| *s).await.is_err() {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(Duration::from_secs(4)).await;
        } => tracing::info!("Offene Verbindungen getrennt"),
    }
    tracing::info!("rusttogether stopped");
    Ok(())
}

fn announce_setup(cfg: &Config, setup: &rusttogether::setup::Setup) {
    let link = cfg.url(&format!("/setup?code={}", setup.code()));
    tracing::warn!(target: "rusttogether::setup", "Der Server ist noch nicht eingerichtet.");
    tracing::warn!(target: "rusttogether::setup", "Öffne diesen Link im Browser: {link}");
    tracing::warn!(target: "rusttogether::setup", "Einrichtungscode: {} (gilt bis zum nächsten Neustart)", setup.code());
}

/// Commands typed into the console (terminal or Pterodactyl): `reset-setup`, `setup`, `help`.
fn spawn_console(state: AppState) {
    // A thread of its own: the runtime would wait for tokio's stdin at the end, and Pterodactyl never closes it.
    let (tx, mut lines) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        while let Some(line) = lines.recv().await {
            match line.trim() {
                "" => {}
                "reset-setup" => match state.reopen_setup().await {
                    Ok(()) => {
                        tracing::warn!(target: "rusttogether::setup", "Einrichtung zurückgesetzt. Bis sie abgeschlossen ist, zeigt die Seite nur die Einrichtung.");
                        announce_setup(&state.cfg, &state.setup);
                    }
                    Err(e) => tracing::error!("Einrichtung zurücksetzen: {e:#}"),
                },
                "setup" if !state.setup.done() => announce_setup(&state.cfg, &state.setup),
                "setup" => tracing::info!("Der Server ist eingerichtet. Neu einrichten: reset-setup"),
                other => tracing::info!("Unbekannter Befehl „{other}“. Befehle: setup (Einrichtungslink zeigen), reset-setup (Admin und Grundeinstellungen neu festlegen)"),
            }
        }
    });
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
