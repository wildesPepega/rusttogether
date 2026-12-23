use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{KeyInit, Mac};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

type HmacSha256 = hmac::Hmac<Sha256>;

const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// 22 random base62 characters (~131 bit).
pub fn random_token() -> String {
    let mut rng = rand::rng();
    (0..22).map(|_| BASE62[rng.random_range(0..BASE62.len())] as char).collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaClaims {
    pub room: i64,
    pub sid: String,
    pub exp: u64,
}

#[derive(Clone)]
pub struct MediaTokenKey([u8; 32]);

impl MediaTokenKey {
    pub fn from_bytes(b: [u8; 32]) -> Self {
        MediaTokenKey(b)
    }

    fn mac(&self) -> HmacSha256 {
        <HmacSha256 as KeyInit>::new_from_slice(&self.0).expect("HMAC accepts any key length")
    }

    pub fn sign(&self, c: &MediaClaims) -> String {
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(c).expect("claims serialize"));
        let mut mac = self.mac();
        mac.update(payload.as_bytes());
        let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        format!("{payload}.{sig}")
    }

    fn tag_bytes(&self, context: &str, data: &str) -> [u8; 16] {
        let mut mac = self.mac();
        mac.update(context.as_bytes());
        mac.update(&[0]);
        mac.update(data.as_bytes());
        let full = mac.finalize().into_bytes();
        let mut out = [0; 16];
        out.copy_from_slice(&full[..16]);
        out
    }

    /// A short signature (128 bit, URL-safe) of `data` for one purpose.
    pub fn tag(&self, context: &str, data: &str) -> String {
        URL_SAFE_NO_PAD.encode(self.tag_bytes(context, data))
    }

    /// Compares in constant time.
    pub fn check_tag(&self, context: &str, data: &str, tag: &str) -> bool {
        let Ok(given) = URL_SAFE_NO_PAD.decode(tag) else { return false };
        let want = self.tag_bytes(context, data);
        given.len() == want.len() && given.iter().zip(want.iter()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }

    /// Returns the claims if the signature is valid and `now < exp`.
    pub fn verify(&self, token: &str, now: u64) -> Option<MediaClaims> {
        let (payload, sig) = token.split_once('.')?;
        let sig = URL_SAFE_NO_PAD.decode(sig).ok()?;
        let mut mac = self.mac();
        mac.update(payload.as_bytes());
        mac.verify_slice(&sig).ok()?;
        let claims: MediaClaims = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
        (now < claims.exp).then_some(claims)
    }
}

/// Key from `RT_SECRET` (SHA-256 of it) or from `data_dir/secret.key`, created on first use.
pub fn load_or_create_key(secret: Option<&str>, data_dir: &Path) -> anyhow::Result<MediaTokenKey> {
    if let Some(s) = secret.filter(|s| !s.is_empty()) {
        return Ok(MediaTokenKey(Sha256::digest(s.as_bytes()).into()));
    }
    let path = data_dir.join("secret.key");
    if let Ok(bytes) = std::fs::read(&path)
        && let Ok(arr) = <[u8; 32]>::try_from(bytes.as_slice()) {
            return Ok(MediaTokenKey(arr));
        }
    std::fs::create_dir_all(data_dir)?;
    let mut key = [0u8; 32];
    rand::fill(&mut key);
    std::fs::write(&path, key)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(MediaTokenKey(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_bind_context_and_data() {
        let k = MediaTokenKey::from_bytes([7; 32]);
        let t = k.tag("hls", "jf-a\n/Videos/a/main.m3u8");
        assert_eq!(t.len(), 22);
        assert!(k.check_tag("hls", "jf-a\n/Videos/a/main.m3u8", &t));
        assert!(!k.check_tag("hls", "jf-a\n/Videos/b/main.m3u8", &t));
        assert!(!k.check_tag("other", "jf-a\n/Videos/a/main.m3u8", &t));
        assert!(!k.check_tag("hls", "jf-a\n/Videos/a/main.m3u8", ""));
        assert!(!k.check_tag("hls", "jf-a\n/Videos/a/main.m3u8", &t[..10]));
        assert!(!MediaTokenKey::from_bytes([8; 32]).check_tag("hls", "jf-a\n/Videos/a/main.m3u8", &t));
    }

    #[test]
    fn token_is_22_base62() {
        let t = random_token();
        assert_eq!(t.len(), 22);
        assert!(t.bytes().all(|b| BASE62.contains(&b)));
    }

    #[test]
    fn tokens_differ() {
        assert_ne!(random_token(), random_token());
    }

    #[test]
    fn media_token_roundtrip() {
        let k = MediaTokenKey::from_bytes([7; 32]);
        let c = MediaClaims { room: 7, sid: "s".into(), exp: 100 };
        let t = k.sign(&c);
        assert_eq!(k.verify(&t, 99), Some(c.clone()));
        assert_eq!(k.verify(&t, 101), None);
        let mut bad = t.clone();
        let last = bad.pop().unwrap();
        bad.push(if last == 'A' { 'B' } else { 'A' });
        assert_eq!(k.verify(&bad, 99), None);
        let other = MediaTokenKey::from_bytes([8; 32]);
        assert_eq!(other.verify(&t, 99), None);
        assert_eq!(k.verify("garbage", 0), None);
        assert_eq!(k.verify("", 0), None);
    }

    #[test]
    fn key_persists() {
        let dir = tempfile::tempdir().unwrap();
        let a = load_or_create_key(None, dir.path()).unwrap();
        let b = load_or_create_key(None, dir.path()).unwrap();
        assert_eq!(a.0, b.0);
        assert!(dir.path().join("secret.key").exists());
        let c = load_or_create_key(Some("pw"), dir.path()).unwrap();
        let d = load_or_create_key(Some("pw"), dir.path()).unwrap();
        assert_eq!(c.0, d.0);
        assert_ne!(c.0, a.0);
    }
}
