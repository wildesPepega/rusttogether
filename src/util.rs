use std::time::{Duration, Instant};

/// Current UNIX time in seconds (millisecond precision).
pub fn now_secs() -> f64 {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    (d.as_millis() as f64) / 1000.0
}

/// Current UNIX time in whole seconds.
pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Creates the file if needed; only the owner may read and write it.
pub fn make_private(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let f = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(path)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))
}

/// Token bucket.
pub struct RateLimiter {
    capacity: u32,
    per: Duration,
    tokens: f64,
    last: Option<Instant>,
}

impl RateLimiter {
    pub fn new(capacity: u32, per: Duration) -> Self {
        RateLimiter { capacity, per, tokens: capacity as f64, last: None }
    }

    fn refill(&mut self, now: Instant) {
        if let Some(last) = self.last {
            let elapsed = now.saturating_duration_since(last).as_secs_f64();
            let rate = self.capacity as f64 / self.per.as_secs_f64();
            self.tokens = (self.tokens + elapsed * rate).min(self.capacity as f64);
        }
        self.last = Some(now);
    }

    /// Changes how many are allowed; what was used up stays used up.
    pub fn set_capacity(&mut self, capacity: u32) {
        if capacity != self.capacity {
            self.tokens = (self.tokens + f64::from(capacity) - f64::from(self.capacity)).max(0.0);
            self.capacity = capacity;
        }
    }

    /// Nothing is used up: the same as a new one.
    pub fn is_full(&mut self, now: Instant) -> bool {
        self.refill(now);
        self.tokens >= f64::from(self.capacity)
    }

    /// Undoes one `check`.
    pub fn refund(&mut self) {
        self.tokens = (self.tokens + 1.0).min(f64::from(self.capacity));
    }

    /// Whether a `check` would pass, without using anything up.
    pub fn peek(&mut self, now: Instant) -> bool {
        self.refill(now);
        self.tokens >= 1.0
    }

    pub fn check(&mut self, now: Instant) -> bool {
        self.refill(now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peek_uses_nothing() {
        let t0 = Instant::now();
        let mut r = RateLimiter::new(1, Duration::from_secs(10));
        assert!(r.peek(t0));
        assert!(r.peek(t0));
        assert!(r.check(t0));
        assert!(!r.peek(t0));
    }

    #[test]
    fn rate_limiter_refills() {
        let t0 = Instant::now();
        let mut r = RateLimiter::new(2, Duration::from_secs(1));
        assert!(r.check(t0));
        assert!(r.check(t0));
        assert!(!r.check(t0));
        assert!(r.check(t0 + Duration::from_secs(1)));
    }

    #[test]
    fn now_secs_is_unix() {
        let n = now_secs();
        assert!(n > 1_700_000_000.0 && n < 4_000_000_000.0);
    }
}
