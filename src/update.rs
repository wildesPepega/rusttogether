//! Self-update from GitHub Releases at start.
//!
//! Pterodactyl copies an egg's startup command into a server when it is created and never again, so servers
//! made with an older egg have no update step in their startup. The binary therefore updates itself: it asks
//! GitHub for the latest release, downloads the Linux binary and its .sha256, checks both and that the new
//! binary reports the release version, replaces itself and starts again with the same arguments.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

pub const REPO: &str = "https://github.com/wildesPepega/rusttogether";
const ASSET: &str = "rusttogether-linux-x86_64";

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("GitHub nicht erreichbar: {0}")]
    Http(String),
    #[error("keine Release-Version gefunden")]
    NoTag,
    #[error("Prüfsumme stimmt nicht")]
    Checksum,
    #[error("neue Version startet nicht richtig: {0}")]
    Broken(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Whether to update: RT_AUTO_UPDATE, else the egg's AUTO_UPDATE, else on under Pterodactyl.
/// A version pinned in the egg (RUSTTOGETHER_VERSION other than latest) is never replaced.
pub fn enabled(setting: Option<bool>, env: &dyn Fn(&str) -> Option<String>) -> bool {
    let pinned = env("RUSTTOGETHER_VERSION").map(|v| v.trim().to_string()).filter(|v| !v.is_empty() && v != "latest");
    if pinned.is_some() {
        return false;
    }
    if let Some(s) = setting {
        return s;
    }
    if let Some(v) = env("AUTO_UPDATE").filter(|v| !v.trim().is_empty()) {
        return v.trim().eq_ignore_ascii_case("true");
    }
    env("P_SERVER_UUID").is_some_and(|v| !v.is_empty())
}

fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u64>().ok());
    let v = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(v)
}

/// `tag` (v1.2.3) is a newer version than `current` (1.2.3).
pub fn newer(tag: &str, current: &str) -> bool {
    matches!((parse_version(tag), parse_version(current)), (Some(t), Some(c)) if t > c)
}

async fn latest_tag(base: &str) -> Result<String, UpdateError> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| UpdateError::Http(e.to_string()))?;
    let res = client.get(format!("{base}/releases/latest")).send().await.map_err(|e| UpdateError::Http(e.to_string()))?;
    let location = res.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).ok_or(UpdateError::NoTag)?;
    let tag = location.rsplit_once("/tag/").map(|(_, t)| t.trim_end_matches('/')).ok_or(UpdateError::NoTag)?;
    parse_version(tag).map(|_| tag.to_string()).ok_or(UpdateError::NoTag)
}

async fn fetch(client: &reqwest::Client, url: &str) -> Result<bytes::Bytes, UpdateError> {
    let res = client.get(url).send().await.map_err(|e| UpdateError::Http(e.to_string()))?;
    let res = res.error_for_status().map_err(|e| UpdateError::Http(e.to_string()))?;
    res.bytes().await.map_err(|e| UpdateError::Http(e.to_string()))
}

/// Removes the downloaded file unless it was moved into place.
struct Pending(Option<PathBuf>);

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Replaces `exe` with the latest release from `base` when it is newer than `current`.
/// Returns the installed tag, or None when nothing newer exists.
pub async fn install(base: &str, exe: &Path, current: &str) -> Result<Option<String>, UpdateError> {
    let tag = latest_tag(base).await?;
    if !newer(&tag, current) {
        return Ok(None);
    }
    let client = reqwest::Client::builder().timeout(Duration::from_secs(300)).build().map_err(|e| UpdateError::Http(e.to_string()))?;
    let url = format!("{base}/releases/download/{tag}/{ASSET}");
    let sum = fetch(&client, &format!("{url}.sha256")).await?;
    let want = String::from_utf8_lossy(&sum).split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
    let bin = fetch(&client, &url).await?;
    if hex::encode(Sha256::digest(&bin)) != want {
        return Err(UpdateError::Checksum);
    }
    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "rusttogether".into());
    let new = exe.with_file_name(format!("{name}.new"));
    let mut pending = Pending(Some(new.clone()));
    std::fs::write(&new, &bin)?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
    }
    let out = tokio::process::Command::new(&new)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| UpdateError::Broken(e.to_string()))?;
    let reported = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if reported != format!("rusttogether {}", tag.trim_start_matches('v')) {
        return Err(UpdateError::Broken(reported));
    }
    std::fs::rename(&new, exe)?;
    pending.0 = None;
    Ok(Some(tag))
}

/// At start: install a newer release and run it in place of this process. Errors are logged; the
/// current version then keeps running.
pub async fn at_start(setting: Option<bool>) {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) || !enabled(setting, &|k| std::env::var(k).ok()) {
        return;
    }
    // read before replacing: afterwards /proc/self/exe names the deleted old file
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return tracing::warn!("Autoupdate: eigener Pfad unbekannt: {e}"),
    };
    let current = env!("CARGO_PKG_VERSION");
    match tokio::time::timeout(Duration::from_secs(360), install(REPO, &exe, current)).await {
        Err(_) => tracing::warn!("Autoupdate: Zeitüberschreitung, starte Version {current}"),
        Ok(Err(e)) => tracing::warn!("Autoupdate fehlgeschlagen ({e}), starte Version {current}"),
        Ok(Ok(None)) => tracing::info!("Autoupdate: Version {current} ist aktuell"),
        Ok(Ok(Some(tag))) => {
            tracing::info!("Autoupdate: {tag} installiert, starte neu");
            use std::os::unix::process::CommandExt;
            let err = std::process::Command::new(&exe).args(std::env::args_os().skip(1)).exec();
            tracing::warn!("Autoupdate: Neustart fehlgeschlagen ({err}), läuft mit Version {current} weiter");
        }
    }
}
