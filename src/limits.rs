//! Bandwidth limits shared by all transfers (Preferences → Bandwidth, Transfers window).

use crate::remote::Progress;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub static UPLOAD: Limiter = Limiter::new();
pub static DOWNLOAD: Limiter = Limiter::new();

/// Hands out time slots so that all transfers together stay at or below the limit.
pub struct Limiter {
    /// Bytes per second; 0 = unlimited.
    rate: AtomicU64,
    /// Moment up to which bandwidth has already been handed out.
    until: Mutex<Option<Instant>>,
}

impl Limiter {
    const fn new() -> Self {
        Limiter { rate: AtomicU64::new(0), until: Mutex::new(None) }
    }

    pub fn set(&self, bytes_per_sec: u64) {
        if self.rate.swap(bytes_per_sec, Ordering::Relaxed) != bytes_per_sec {
            *self.until.lock().unwrap() = None;
        }
    }

    pub fn get(&self) -> u64 {
        self.rate.load(Ordering::Relaxed)
    }

    /// How much to send or read at once: small pieces when limited, so the speed is even
    /// and Stop reacts quickly.
    pub fn piece(&self, max: usize) -> usize {
        match self.get() {
            0 => max,
            r => ((r / 8) as usize).clamp(1024.min(max), max),
        }
    }

    /// Wait until `n` more bytes fit within the limit. Returns early when the transfer is
    /// stopped or the limit is changed.
    pub async fn wait(&self, n: usize, prog: &Progress) {
        let rate = self.get();
        if rate == 0 || n == 0 {
            return;
        }
        let end = {
            let mut u = self.until.lock().unwrap();
            let now = Instant::now();
            let end = u.unwrap_or(now).max(now) + Duration::from_secs_f64(n as f64 / rate as f64);
            *u = Some(end);
            end
        };
        loop {
            let now = Instant::now();
            if now >= end || prog.cancelled() || self.get() != rate {
                return;
            }
            tokio::time::sleep((end - now).min(Duration::from_millis(100))).await;
        }
    }
}

/// The choices offered in the menus, in bytes per second.
pub const CHOICES: [u64; 12] = [
    0, 50_000, 100_000, 250_000, 500_000, 1_000_000, 2_000_000, 5_000_000, 10_000_000, 20_000_000, 50_000_000, 100_000_000,
];

pub fn label(rate: u64) -> String {
    match rate {
        0 => "Unlimited".into(),
        r if r < 1_000_000 => format!("{} KB/s", r / 1000),
        r => format!("{} MB/s", (r as f64 / 100_000.0).round() / 10.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(label(0), "Unlimited");
        assert_eq!(label(250_000), "250 KB/s");
        assert_eq!(label(5_000_000), "5 MB/s");
        assert_eq!(label(1_500_000), "1.5 MB/s");
    }

    #[tokio::test]
    async fn keeps_to_the_limit() {
        static L: Limiter = Limiter::new();
        L.set(1_000_000);
        let t0 = Instant::now();
        // Two transfers share the limit: 2 × 250 KB at 1 MB/s takes half a second.
        let one = || async {
            let p = Progress::default();
            for _ in 0..10 {
                L.wait(25_000, &p).await;
            }
        };
        tokio::join!(one(), one());
        let s = t0.elapsed().as_secs_f64();
        assert!((0.45..0.9).contains(&s), "took {s}");
        // Unlimited doesn't wait at all.
        L.set(0);
        let t0 = Instant::now();
        L.wait(100_000_000, &Progress::default()).await;
        assert!(t0.elapsed() < Duration::from_millis(50));
    }
}
