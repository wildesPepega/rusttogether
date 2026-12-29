//! Self-update against a fake GitHub: latest tag by redirect, binary plus .sha256, checked before replacing.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use axum::Router;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use rusttogether::update::{self, UpdateError};
use sha2::{Digest, Sha256};

const NEW: &str = "#!/bin/sh\necho \"rusttogether 9.9.9\"\n";

/// A child forked by one test briefly inherits the binary another is still writing; starting that one then fails with ETXTBSY.
static STARTS_BINARY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Serves releases/latest -> tag v9.9.9 and its assets; `bin` and `sum` override what is served.
async fn fake_github(bin: &'static str, sum: Option<String>) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let tag_url = format!("{base}/releases/tag/v9.9.9");
    let sum = sum.unwrap_or_else(|| format!("{}  rusttogether-linux-x86_64\n", hex::encode(Sha256::digest(bin.as_bytes()))));
    let app = Router::new()
        .route("/releases/latest", get(move || async move { (StatusCode::FOUND, [(header::LOCATION, tag_url)]).into_response() }))
        .route("/releases/download/v9.9.9/rusttogether-linux-x86_64", get(move || async move { bin }))
        .route("/releases/download/v9.9.9/rusttogether-linux-x86_64.sha256", get(move || async move { sum }));
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    base
}

fn old_exe(dir: &Path) -> std::path::PathBuf {
    let p = dir.join("rusttogether");
    std::fs::write(&p, "old").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn leftovers(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n != "rusttogether").collect()
}

#[tokio::test]
async fn a_newer_release_replaces_the_binary() {
    let _guard = STARTS_BINARY.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let exe = old_exe(dir.path());
    let base = fake_github(NEW, None).await;
    assert_eq!(update::install(&base, &exe, "0.2.2").await.unwrap(), Some("v9.9.9".to_string()));
    assert_eq!(std::fs::read_to_string(&exe).unwrap(), NEW);
    assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777, 0o755);
    assert!(leftovers(dir.path()).is_empty(), "{:?}", leftovers(dir.path()));
}

#[tokio::test]
async fn the_same_or_an_older_release_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let exe = old_exe(dir.path());
    let base = fake_github(NEW, None).await;
    assert_eq!(update::install(&base, &exe, "9.9.9").await.unwrap(), None);
    assert_eq!(update::install(&base, &exe, "10.0.0").await.unwrap(), None);
    assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
}

#[tokio::test]
async fn a_wrong_checksum_keeps_the_old_binary() {
    let dir = tempfile::tempdir().unwrap();
    let exe = old_exe(dir.path());
    let base = fake_github(NEW, Some(format!("{}  rusttogether-linux-x86_64\n", "0".repeat(64)))).await;
    assert!(matches!(update::install(&base, &exe, "0.2.2").await, Err(UpdateError::Checksum)));
    assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
    assert!(leftovers(dir.path()).is_empty(), "{:?}", leftovers(dir.path()));
}

#[tokio::test]
async fn a_binary_that_does_not_report_the_release_version_is_not_installed() {
    let _guard = STARTS_BINARY.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let exe = old_exe(dir.path());
    let base = fake_github("#!/bin/sh\necho \"rusttogether 1.0.0\"\n", None).await;
    assert!(matches!(update::install(&base, &exe, "0.2.2").await, Err(UpdateError::Broken(_))));
    assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
    assert!(leftovers(dir.path()).is_empty(), "{:?}", leftovers(dir.path()));
}

#[test]
fn versions_compare_numerically() {
    assert!(update::newer("v0.2.10", "0.2.9"));
    assert!(update::newer("v1.0.0", "0.9.9"));
    assert!(!update::newer("v0.2.2", "0.2.2"));
    assert!(!update::newer("v0.1.0", "0.2.2"));
    assert!(!update::newer("latest", "0.2.2"));
    assert!(!update::newer("v0.2", "0.2.2"));
}

#[test]
fn when_to_update() {
    let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
    // explicit setting wins
    assert!(update::enabled(Some(true), &env(&[])));
    assert!(!update::enabled(Some(false), &env(&[("P_SERVER_UUID", "x")])));
    // the egg's variable, then Pterodactyl as the default
    assert!(!update::enabled(None, &env(&[("P_SERVER_UUID", "x"), ("AUTO_UPDATE", "false")])));
    assert!(update::enabled(None, &env(&[("P_SERVER_UUID", "x")])));
    assert!(!update::enabled(None, &env(&[])));
    // a version pinned in the egg is never replaced
    assert!(!update::enabled(Some(true), &env(&[("RUSTTOGETHER_VERSION", "v0.2.1")])));
    assert!(update::enabled(Some(true), &env(&[("RUSTTOGETHER_VERSION", "latest")])));
}
