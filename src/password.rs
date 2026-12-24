//! Room passwords: Argon2id hashes, never stored or logged in plain text.

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng};
use argon2::Argon2;

pub const MAX_LEN: usize = 100;

/// Every hash takes ~19 MB and a CPU core for a moment: at most this many at once, the others wait.
static HASHING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// 1 to 100 characters; surrounding whitespace counts like any other character.
pub fn valid(pw: &str) -> bool {
    (1..=MAX_LEN).contains(&pw.chars().count())
}

/// Hashes on a blocking thread (Argon2 is deliberately slow).
pub async fn hash(pw: String) -> anyhow::Result<String> {
    let _turn = HASHING.acquire().await?;
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default().hash_password(pw.as_bytes(), &salt).map(|h| h.to_string()).map_err(|e| anyhow::anyhow!("{e}"))
    })
    .await?
}

pub async fn verify(hash: String, pw: String) -> bool {
    let Ok(_turn) = HASHING.acquire().await else { return false };
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash).is_ok_and(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
    })
    .await
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hash_and_verify() {
        let h = hash("geheim 123".into()).await.unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(!h.contains("geheim"));
        assert!(verify(h.clone(), "geheim 123".into()).await);
        assert!(!verify(h.clone(), "geheim".into()).await);
        assert!(!verify("kaputt".into(), "geheim 123".into()).await);
        assert_ne!(h, hash("geheim 123".into()).await.unwrap(), "salted");
    }

    #[test]
    fn lengths() {
        assert!(!valid(""));
        assert!(valid("a"));
        assert!(valid(&"ä".repeat(100)));
        assert!(!valid(&"a".repeat(101)));
    }
}
