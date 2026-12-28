//! Retry policy for GitLab requests (ADR-0005, PLAN-0004).

use std::time::{Duration, SystemTime};

use reqwest::header::HeaderMap;
use reqwest::{Method, StatusCode};

/// What to retry and how long to wait.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            base_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(30),
        }
    }
}

/// Whether the method may be repeated safely after the server may have processed it.
pub fn is_idempotent(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

impl RetryPolicy {
    /// Should a response with `status` be retried?
    pub fn retry_status(&self, method: &Method, status: StatusCode) -> bool {
        match status {
            // A 429 was refused before processing, so any method is safe to retry (ADR-0021).
            StatusCode::TOO_MANY_REQUESTS => true,
            StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT => is_idempotent(method),
            _ => false,
        }
    }

    /// Should a transport error be retried? Non-idempotent requests are retried only when the
    /// connection was never established (the request cannot have been processed).
    pub fn retry_transport(&self, method: &Method, error: &reqwest::Error) -> bool {
        if error.is_connect() {
            return true;
        }
        is_idempotent(method) && (error.is_timeout() || error.is_request())
    }

    /// Delay before attempt `attempt + 1` (attempt starts at 1), honoring `Retry-After` and
    /// `RateLimit-Reset` when present.
    pub fn delay(&self, attempt: u32, headers: Option<&HeaderMap>, now: SystemTime) -> Duration {
        if let Some(h) = headers
            && let Some(d) = server_delay(h, now)
        {
            return d.min(Duration::from_secs(300));
        }
        let exp = self
            .base_delay
            .saturating_mul(1u32 << attempt.saturating_sub(1).min(16));
        let capped = exp.min(self.max_delay);
        // Jitter keeps parallel clients from retrying in lockstep (ADR-0021).
        let jitter_ms = (capped.as_millis() as u64 / 4).max(1);
        let nanos = now
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64)
            .unwrap_or(0);
        capped + Duration::from_millis(nanos % jitter_ms)
    }
}

fn server_delay(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    if let Some(v) = headers.get("retry-after").and_then(|v| v.to_str().ok()) {
        let v = v.trim();
        if let Ok(secs) = v.parse::<u64>() {
            return Some(Duration::from_secs(secs));
        }
        if let Ok(at) = httpdate_parse(v) {
            return Some(at.duration_since(now).unwrap_or(Duration::ZERO));
        }
    }
    let reset = headers
        .get("ratelimit-reset")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())?;
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(reset);
    Some(at.duration_since(now).unwrap_or(Duration::ZERO))
}

fn httpdate_parse(text: &str) -> Result<SystemTime, ()> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    let [_, day, mon, year, time, "GMT"] = parts.as_slice() else {
        return Err(());
    };
    let day: u64 = day.parse().map_err(|_| ())?;
    let year: i64 = year.parse().map_err(|_| ())?;
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|m| m == mon)
    .ok_or(())? as i64
        + 1;
    let t: Vec<u64> = time
        .split(':')
        .map(|p| p.parse().map_err(|_| ()))
        .collect::<Result<_, _>>()?;
    let [h, m, sec] = t.as_slice() else {
        return Err(());
    };
    let (y, mth) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * mth + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    if days < 0 {
        return Err(());
    }
    let secs = days as u64 * 86_400 + h * 3600 + m * 60 + sec;
    Ok(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    fn time_at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn retry_after_accepts_seconds_and_dates() {
        let p = RetryPolicy::default();
        let mut h = HeaderMap::new();
        h.insert("retry-after", HeaderValue::from_static("7"));
        assert_eq!(p.delay(1, Some(&h), time_at(1000)), Duration::from_secs(7));

        let mut h = HeaderMap::new();
        h.insert(
            "retry-after",
            HeaderValue::from_static("Sun, 06 Nov 1994 08:49:37 GMT"),
        );
        assert_eq!(
            p.delay(1, Some(&h), time_at(784_111_777 - 3)),
            Duration::from_secs(3)
        );
    }

    #[test]
    fn rate_limit_reset_sets_the_delay() {
        let p = RetryPolicy::default();
        let mut h = HeaderMap::new();
        h.insert("ratelimit-reset", HeaderValue::from_static("1010"));
        assert_eq!(p.delay(1, Some(&h), time_at(1000)), Duration::from_secs(10));
    }

    #[test]
    fn delay_grows_exponentially_up_to_the_cap() {
        let p = RetryPolicy::default();
        let d1 = p.delay(1, None, time_at(0));
        let d3 = p.delay(3, None, time_at(0));
        let d10 = p.delay(10, None, time_at(0));
        assert!(d1 >= Duration::from_secs(1) && d1 <= Duration::from_millis(1250));
        assert!(d3 >= Duration::from_secs(4) && d3 <= Duration::from_secs(5));
        assert!(d10 >= Duration::from_secs(30) && d10 <= Duration::from_millis(37_500));
    }

    #[test]
    fn only_safe_statuses_are_retried() {
        let p = RetryPolicy::default();
        assert!(p.retry_status(&Method::GET, StatusCode::SERVICE_UNAVAILABLE));
        assert!(!p.retry_status(&Method::POST, StatusCode::SERVICE_UNAVAILABLE));
        assert!(p.retry_status(&Method::POST, StatusCode::TOO_MANY_REQUESTS));
        assert!(!p.retry_status(&Method::GET, StatusCode::INTERNAL_SERVER_ERROR));
    }
}
