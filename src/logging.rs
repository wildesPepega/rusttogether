//! Console and file logging in the style of Log4J server consoles:
//! `[12:34:56] [Room/INFO]: text`. The file goes to `<log_dir>/latest.log`; on start the previous
//! one is packed into `<date>-<n>.log.gz` and archives older than the keep period are removed.

use std::fmt;
use std::io::IsTerminal;
use std::path::Path;
use std::sync::Mutex;

use tracing::{Event, Level, Subscriber};
use tracing_subscriber::fmt::format::{self, FormatEvent, FormatFields};
use tracing_subscriber::fmt::FmtContext;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;

/// Short component name for a tracing target.
pub fn component(target: &str) -> &str {
    let Some(rest) = target.strip_prefix("rusttogether") else {
        return target.split("::").next().unwrap_or(target);
    };
    let rest = rest.trim_start_matches("::");
    let starts = |p: &str| rest == p || rest.starts_with(&format!("{p}::"));
    if starts("room") {
        "Room"
    } else if starts("chat") {
        "Chat"
    } else if starts("media::download") {
        "Download"
    } else if starts("media") {
        "Media"
    } else if starts("youtube") {
        "yt-dlp"
    } else if starts("auth") {
        "Auth"
    } else if starts("sponsorblock") {
        "SponsorBlock"
    } else if starts("emotes") {
        "Emotes"
    } else if starts("web") {
        "Web"
    } else if starts("db") {
        "DB"
    } else if starts("setup") {
        "Setup"
    } else {
        "Server"
    }
}

const RESET: &str = "\x1b[0m";
const GRAY: &str = "\x1b[90m";

fn component_color(component: &str) -> &'static str {
    match component {
        "Server" => "\x1b[96m",                        // cyan
        "Setup" => "\x1b[93m",                         // yellow
        "Room" => "\x1b[94m",                          // blue
        "Chat" => "\x1b[95m",                          // magenta
        "Media" | "Download" | "yt-dlp" => "\x1b[36m", // teal
        "Auth" | "Web" | "DB" => "\x1b[35m",           // purple
        "Emotes" | "SponsorBlock" => "\x1b[32m",       // green
        _ => RESET,
    }
}

/// One finished log line without the trailing newline.
pub fn render(time: &str, component: &str, level: &Level, text: &str, ansi: bool) -> String {
    if !ansi {
        return format!("[{time}] [{component}/{level}]: {text}");
    }
    let source = component_color(component);
    let (severity, message) = match *level {
        Level::ERROR => ("\x1b[1;91m", "\x1b[91m"),
        Level::WARN => ("\x1b[1;93m", "\x1b[93m"),
        Level::INFO => ("\x1b[92m", ""),
        Level::DEBUG => ("\x1b[36m", ""),
        Level::TRACE => (GRAY, GRAY),
    };
    format!("{GRAY}[{time}]{RESET} [{source}{component}{RESET}/{severity}{level}{RESET}]: {message}{text}{RESET}")
}

/// Packs `latest.log` into `<date>-<n>.log.gz` and deletes archives older than `keep_days`
/// (0 keeps them all). The date is the day `latest.log` was last written.
pub fn rotate(dir: &Path, today: chrono::NaiveDate, keep_days: u64) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let latest = dir.join("latest.log");
    if let Ok(md) = std::fs::metadata(&latest) {
        if md.len() > 0 {
            let written: chrono::DateTime<chrono::Local> = md.modified()?.into();
            let date = written.date_naive().format("%Y-%m-%d").to_string();
            let target = (1..)
                .map(|n| dir.join(format!("{date}-{n}.log.gz")))
                .find(|p| !p.exists())
                .expect("unbounded range");
            let mut input = std::fs::File::open(&latest)?;
            let tmp = target.with_extension("gz.tmp");
            let mut gz = flate2::write::GzEncoder::new(std::fs::File::create(&tmp)?, flate2::Compression::default());
            std::io::copy(&mut input, &mut gz)?;
            gz.finish()?;
            std::fs::rename(&tmp, &target)?;
        }
        std::fs::remove_file(&latest)?;
    }
    if keep_days == 0 {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".log.gz") else { continue };
        let Some(date) = stem.get(..10).and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()) else {
            continue;
        };
        if (today - date).num_days() > keep_days as i64 {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// Event formatter producing [`render`] lines with local time.
pub struct Log4j {
    pub ansi: bool,
}

impl<S, N> FormatEvent<S, N> for Log4j
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, mut writer: format::Writer<'_>, event: &Event<'_>) -> fmt::Result {
        let meta = event.metadata();
        let mut text = String::new();
        ctx.format_fields(format::Writer::new(&mut text), event)?;
        let time = chrono::Local::now().format("%H:%M:%S").to_string();
        writeln!(writer, "{}", render(&time, component(meta.target()), meta.level(), &text, self.ansi))
    }
}

/// Colors on a terminal and in the Pterodactyl console (which renders ANSI), never with NO_COLOR.
fn console_ansi() -> bool {
    std::env::var_os("NO_COLOR").is_none()
        && (std::io::stdout().is_terminal() || std::env::var_os("P_SERVER_UUID").is_some())
}

/// Installs console logging and, with `file_dir`, `latest.log` there (after rotating the old one).
/// `RUST_LOG` sets the levels (default `info`).
/// `filter` is a `RUST_LOG`-style directive such as `info` or `info,rusttogether=debug`.
pub fn init(file_dir: Option<&Path>, keep_days: u64, filter: &str) {
    let filter = tracing_subscriber::EnvFilter::try_new(filter).unwrap_or_else(|_| "info".into());
    let console = tracing_subscriber::fmt::layer().event_format(Log4j { ansi: console_ansi() }).with_writer(std::io::stdout);
    let mut file_error = None;
    let file = file_dir.and_then(|dir| {
        let today = chrono::Local::now().date_naive();
        let opened = rotate(dir, today, keep_days).and_then(|()| {
            std::fs::OpenOptions::new().create(true).append(true).open(dir.join("latest.log"))
        });
        match opened {
            Ok(f) => Some(tracing_subscriber::fmt::layer().event_format(Log4j { ansi: false }).with_writer(Mutex::new(f))),
            Err(e) => {
                file_error = Some(format!("Log-Datei in {} nicht nutzbar: {e}", dir.display()));
                None
            }
        }
    });
    tracing_subscriber::registry().with(filter).with(console).with(file).init();
    if let Some(e) = file_error {
        tracing::warn!("{e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn components_from_targets() {
        assert_eq!(component("rusttogether::room::actor"), "Room");
        assert_eq!(component("rusttogether::room::ws"), "Room");
        assert_eq!(component("rusttogether::chat"), "Chat");
        assert_eq!(component("rusttogether::media::download"), "Download");
        assert_eq!(component("rusttogether::media::manager"), "Media");
        assert_eq!(component("rusttogether::youtube::ytdlp"), "yt-dlp");
        assert_eq!(component("rusttogether::auth::http"), "Auth");
        assert_eq!(component("rusttogether::sponsorblock"), "SponsorBlock");
        assert_eq!(component("rusttogether::emotes"), "Emotes");
        assert_eq!(component("rusttogether::web"), "Web");
        assert_eq!(component("rusttogether"), "Server");
        assert_eq!(component("hyper::proto"), "hyper");
    }

    #[test]
    fn plain_and_colored_lines() {
        assert_eq!(render("12:34:56", "Room", &Level::INFO, "Paul ist beigetreten", false), "[12:34:56] [Room/INFO]: Paul ist beigetreten");
        assert_eq!(render("01:02:03", "Media", &Level::WARN, "kaputt", false), "[01:02:03] [Media/WARN]: kaputt");
        for (level, code) in [(Level::ERROR, "91"), (Level::WARN, "93")] {
            let line = render("01:02:03", "Media", &level, "kaputt", true);
            assert!(line.contains(&format!("\x1b[1;{code}m{level}{RESET}")));
            assert!(line.ends_with(&format!("\x1b[{code}mkaputt{RESET}")));
        }
    }

    #[test]
    fn info_highlights_the_source_and_keeps_the_startup_marker_intact() {
        let marker = "rusttogether listening on 0.0.0.0:25565";
        for (source, code) in [("Server", "96"), ("Room", "94"), ("Chat", "95")] {
            let line = render("12:34:56", source, &Level::INFO, marker, true);
            assert!(line.contains(&format!("\x1b[{code}m{source}{RESET}")));
            assert!(line.ends_with(&format!("\x1b[92mINFO{RESET}]: {marker}{RESET}")));
            let plain = render("12:34:56", source, &Level::INFO, marker, false);
            assert_eq!(plain, format!("[12:34:56] [{source}/INFO]: {marker}"));
        }
    }

    #[test]
    fn rotation_packs_and_prunes() {
        let dir = tempfile::tempdir().unwrap();
        let today = chrono::Local::now().date_naive();
        std::fs::write(dir.path().join("latest.log"), "erste Sitzung\n").unwrap();
        rotate(dir.path(), today, 14).unwrap();
        let first = dir.path().join(format!("{}-1.log.gz", today.format("%Y-%m-%d")));
        assert!(first.exists());
        assert!(!dir.path().join("latest.log").exists());
        let mut text = String::new();
        flate2::read::GzDecoder::new(std::fs::File::open(&first).unwrap()).read_to_string(&mut text).unwrap();
        assert_eq!(text, "erste Sitzung\n");

        std::fs::write(dir.path().join("latest.log"), "zweite\n").unwrap();
        let old = dir.path().join("2020-01-01-1.log.gz");
        std::fs::write(&old, "alt").unwrap();
        std::fs::write(dir.path().join("notizen.txt"), "bleibt").unwrap();
        rotate(dir.path(), today, 14).unwrap();
        assert!(dir.path().join(format!("{}-2.log.gz", today.format("%Y-%m-%d"))).exists());
        assert!(!old.exists());
        assert!(dir.path().join("notizen.txt").exists());

        rotate(dir.path(), today, 14).unwrap(); // nothing to pack: no error
    }
}
