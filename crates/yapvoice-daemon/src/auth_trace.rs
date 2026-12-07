//! A detailed trace of Discord login attempts, for finding out on the
//! console why a login fails. Each line goes to the daemon log with the time
//! since the attempt started, and to the app as an `auth_log` event so it can
//! be read on the TV.
//!
//! Secrets never appear in full: tokens, tickets and captcha answers are
//! logged as their length and a short prefix at most.

use std::{
    sync::{Arc, Mutex, OnceLock},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use crate::state::Shared;

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
static START: Mutex<Option<Instant>> = Mutex::new(None);

/// Lets trace lines reach connected apps.
pub fn init(shared: Arc<Shared>) {
    let _ = SHARED.set(shared);
}

/// Starts the clock for a new attempt and writes what the login depends on.
pub fn begin(kind: &str) {
    *START.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    log(&format!("===== {kind} login started ====="));
    log(&format!(
        "daemon {} build {} on {}",
        env!("CARGO_PKG_VERSION"),
        option_env!("YAPFAST_BUILD").unwrap_or("local"),
        if std::path::Path::new("/data").is_dir() { "console" } else { "pc" }
    ));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);
    log(&format!(
        "clock {now} = {} (TLS fails if this is far off)",
        crate::discord_store::date_text(now)
    ));
}

/// One trace line.
pub fn log(message: &str) {
    let elapsed = START
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .map(|start| start.elapsed().as_secs_f64())
        .unwrap_or(0.0);
    let line = format!("auth +{elapsed:.3}s {message}");
    crate::log_msg(&line);
    if let Some(shared) = SHARED.get() {
        shared.publish("auth_log", &[format!("+{elapsed:.1}s {message}")]);
    }
}

/// An error with every cause behind it, as "outer: inner: innermost".
pub fn chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let next = cause.to_string();
        if !text.contains(&next) {
            text.push_str(": ");
            text.push_str(&next);
        }
        source = cause.source();
    }
    text
}

/// A secret as its length and first characters.
pub fn secret(value: &str) -> String {
    let head: String = value.chars().take(4).collect();
    format!("<{} chars, starts {head:?}>", value.chars().count())
}

/// Text cut to `most` characters, on one line.
pub fn short(value: &str, most: usize) -> String {
    let flat = value.replace(['\r', '\n'], " ");
    if flat.chars().count() <= most {
        return flat;
    }
    let cut: String = flat.chars().take(most).collect();
    format!("{cut}... ({} chars)", flat.chars().count())
}

/// A JSON body with its secrets replaced, for logging Discord's answers.
pub fn redacted(value: &serde_json::Value) -> String {
    const SECRETS: &[&str] = &[
        "token",
        "encrypted_token",
        "ticket",
        "captcha_rqtoken",
        "captcha_rqdata",
        "captcha_session_id",
        "encrypted_user_payload",
        "encrypted_nonce",
        "encoded_public_key",
        "proof",
    ];
    fn walk(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, item) in map.iter_mut() {
                    if SECRETS.contains(&key.as_str()) {
                        if let Some(text) = item.as_str() {
                            *item = serde_json::Value::String(secret(text));
                        }
                    } else {
                        walk(item);
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(walk),
            _ => {}
        }
    }
    let mut copy = value.clone();
    walk(&mut copy);
    short(&copy.to_string(), 600)
}

/// Resolves the hosts the login talks to, so DNS trouble shows by itself.
pub async fn probe_dns(hosts: &[&str]) {
    for host in hosts {
        let started = Instant::now();
        match tokio::net::lookup_host((*host, 443)).await {
            Ok(addresses) => {
                let list: Vec<String> = addresses.map(|address| address.ip().to_string()).take(4).collect();
                log(&format!(
                    "dns {host} -> {} in {} ms",
                    if list.is_empty() { "nothing".to_owned() } else { list.join(", ") },
                    started.elapsed().as_millis()
                ));
            }
            Err(error) => log(&format!(
                "dns {host} FAILED after {} ms: {}",
                started.elapsed().as_millis(),
                chain(&error)
            )),
        }
    }
}

/// The parts of an HTTP answer worth seeing: status, Cloudflare and rate
/// limit headers, and the names of cookies set.
pub fn response_head(response: &reqwest::Response) -> String {
    let headers = response.headers();
    let mut parts = vec![format!("HTTP {}", response.status().as_u16())];
    for name in [
        "content-type",
        "cf-ray",
        "cf-mitigated",
        "server",
        "retry-after",
        "x-ratelimit-scope",
        "x-ratelimit-remaining",
        "via",
    ] {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok()) {
            parts.push(format!("{name}={}", short(value, 80)));
        }
    }
    let cookies: Vec<String> = headers
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|cookie| cookie.split('=').next().map(str::to_owned))
        .collect();
    if !cookies.is_empty() {
        parts.push(format!("set-cookie[{}]", cookies.join(",")));
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hides_secrets() {
        let body = json!({"encrypted_token": "abcdefgh", "captcha_key": ["invalid-response"], "nested": [{"token": "zzzzzz"}]});
        let text = redacted(&body);
        assert!(!text.contains("abcdefgh"));
        assert!(!text.contains("zzzzzz"));
        assert!(text.contains("invalid-response"));
        assert_eq!(secret("mytoken"), "<7 chars, starts \"myto\">");
    }

    #[test]
    fn writes_error_chains() {
        let inner = std::io::Error::other("connection reset");
        let outer = std::io::Error::other(inner);
        assert!(chain(&outer).contains("connection reset"));
    }
}
