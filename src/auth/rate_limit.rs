//! A small in-memory rate limiter per client IP address, guarding the login
//! form against automated abuse. Limits per email address live in the
//! database (they must survive restarts and be shared between workers).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::http::HeaderMap;

/// Above this many tracked addresses, expired entries are dropped.
const CLEANUP_THRESHOLD: usize = 10_000;

/// Counts requests per IP address over a fixed window.
#[derive(Debug)]
pub struct IpRateLimiter {
    max_requests: u32,
    window: Duration,
    hits: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}

impl IpRateLimiter {
    /// Allows `max_requests` per IP address and per `window`.
    pub fn new(max_requests: u32, window: Duration) -> Self {
        Self {
            max_requests,
            window,
            hits: Mutex::new(HashMap::new()),
        }
    }

    /// Records a request from `ip`; `false` if it is over the limit.
    pub fn allow(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut hits = self
            .hits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if hits.len() > CLEANUP_THRESHOLD {
            hits.retain(|_, (start, _)| now.duration_since(*start) < self.window);
        }
        let entry = hits.entry(ip).or_insert((now, 0));
        if now.duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        entry.1 = entry.1.saturating_add(1);
        entry.1 <= self.max_requests
    }
}

/// The client's IP address: the last `X-Forwarded-For` entry, which Caddy
/// (the only way in) appends. Without it, all requests share one bucket.
pub fn client_ip(headers: &HeaderMap) -> IpAddr {
    headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.rsplit(',').next())
        .and_then(|last| last.trim().parse().ok())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_over_the_limit_are_refused() {
        let limiter = IpRateLimiter::new(2, Duration::from_secs(60));
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        assert!(limiter.allow(ip));
        assert!(limiter.allow(ip));
        assert!(!limiter.allow(ip));
    }

    #[test]
    fn each_address_has_its_own_budget() {
        let limiter = IpRateLimiter::new(1, Duration::from_secs(60));
        assert!(limiter.allow("203.0.113.7".parse().unwrap()));
        assert!(limiter.allow("203.0.113.8".parse().unwrap()));
    }

    #[test]
    fn budget_resets_after_the_window() {
        let limiter = IpRateLimiter::new(1, Duration::from_millis(20));
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        assert!(limiter.allow(ip));
        std::thread::sleep(Duration::from_millis(30));
        assert!(limiter.allow(ip));
    }

    #[test]
    fn client_ip_is_the_entry_added_by_the_proxy() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            "198.51.100.1, 203.0.113.7".parse().unwrap(),
        );
        assert_eq!(
            client_ip(&headers),
            "203.0.113.7".parse::<IpAddr>().unwrap()
        );
    }
}
