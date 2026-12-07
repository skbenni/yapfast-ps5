use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use futures_util::{SinkExt, StreamExt};
use qrcode::{Color as QrColor, QrCode};
use reqwest::{Client, Method, StatusCode};
use rsa::{
    pkcs8::EncodePublicKey,
    rand_core::{OsRng, RngCore},
    Oaep, RsaPrivateKey,
};
use rustls::{ClientConfig, RootCertStore};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio_tungstenite::{
    connect_async_tls_with_config,
    tungstenite::{
        client::IntoClientRequest,
        http::{header, HeaderValue},
        Message,
    },
    Connector,
};

use crate::{
    auth_trace as trace,
    discord_captcha::{Captcha, Page, TokenPage},
    discord_store::{self, store},
    log_msg, notify,
    state::Shared,
};

const API: &str = "https://discord.com/api/v9";
const REMOTE_AUTH: &str = "wss://remote-auth-gateway.discord.gg/?v=2";
const CLIENT_BUILD_NUMBER: u64 = 637268;
const LAUNCH_SIGNATURE_MASK: u128 = 0x0080_1010_0810_0800_2081_0040_0100_0800;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

static TLS: OnceLock<Arc<ClientConfig>> = OnceLock::new();
static HTTP: OnceLock<Result<Client, String>> = OnceLock::new();
static AUTH_BUSY: AtomicBool = AtomicBool::new(false);
static AUTH_CANCELLED: AtomicBool = AtomicBool::new(false);
static AUTH_CANCEL_NOTIFY: OnceLock<Notify> = OnceLock::new();
static CLIENT_LAUNCH_ID: OnceLock<String> = OnceLock::new();
static LAUNCH_SIGNATURE: OnceLock<String> = OnceLock::new();
static HEARTBEAT_SESSION: Mutex<Option<(std::time::Instant, String)>> = Mutex::new(None);
static TEST_SERVER: OnceLock<Option<String>> = OnceLock::new();
static FINGERPRINT: Mutex<Option<String>> = Mutex::new(None);
static MFA_CODE: Mutex<Option<tokio::sync::mpsc::UnboundedSender<String>>> = Mutex::new(None);
const CANCELLED: &str = "Discord login was cancelled";

fn test_server() -> Option<&'static str> {
    TEST_SERVER
        .get_or_init(|| {
            let value = std::env::var("YAPFAST_DISCORD_TEST_SERVER").ok()?;
            let mut url = reqwest::Url::parse(value.trim()).ok()?;
            let host = url.host_str()?;
            let local = host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|address| address.is_loopback());
            if !local
                || !matches!(url.scheme(), "http" | "https")
                || url.path() != "/"
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return None;
            }
            url.set_path("");
            Some(url.to_string().trim_end_matches('/').to_owned())
        })
        .as_deref()
}

fn api_base() -> String {
    test_server()
        .map(|server| format!("{server}/api/v9"))
        .unwrap_or_else(|| API.to_owned())
}

fn auth_cancel_notify() -> &'static Notify {
    AUTH_CANCEL_NOTIFY.get_or_init(Notify::new)
}

async fn wait_for_auth_cancel() {
    loop {
        auth_cancel_notify().notified().await;
        if AUTH_CANCELLED.load(Ordering::SeqCst) {
            return;
        }
    }
}

pub(crate) fn cancel_login() -> bool {
    trace::log("cancel requested by the app");
    if !AUTH_BUSY.load(Ordering::SeqCst) {
        return false;
    }
    AUTH_CANCELLED.store(true, Ordering::SeqCst);
    if AUTH_BUSY.load(Ordering::SeqCst) {
        auth_cancel_notify().notify_one();
        true
    } else {
        AUTH_CANCELLED.store(false, Ordering::SeqCst);
        false
    }
}

fn firefox_version() -> u64 {
    const FIRST: u64 = 155;
    const RELEASED: u64 = 1_788_220_800;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(RELEASED);
    FIRST + now.saturating_sub(RELEASED) / 86_400 / 14 - 1
}

pub(crate) fn user_agent() -> &'static str {
    static AGENT: OnceLock<String> = OnceLock::new();
    AGENT.get_or_init(|| {
        let version = firefox_version();
        format!(
            "Mozilla/5.0 (X11; Linux x86_64; rv:{version}.0) Gecko/20100101 Firefox/{version}.0"
        )
    })
}

pub(crate) fn uuid(cleared: u128) -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    let mut bits = u128::from_le_bytes(bytes);
    bits = (bits & !(0xf << 76)) | (0x4 << 76);
    bits = (bits & !(0x3 << 62)) | (0x2 << 62);
    bits &= !cleared;
    let hex = format!("{bits:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

fn launch_id() -> &'static str {
    CLIENT_LAUNCH_ID.get_or_init(|| uuid(0))
}

fn launch_signature() -> &'static str {
    LAUNCH_SIGNATURE.get_or_init(|| uuid(LAUNCH_SIGNATURE_MASK))
}

fn heartbeat_session_id() -> String {
    const AGE: Duration = Duration::from_secs(30 * 60);
    let mut session = HEARTBEAT_SESSION
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if session
        .as_ref()
        .is_none_or(|(started, _)| started.elapsed() >= AGE)
    {
        *session = Some((std::time::Instant::now(), uuid(0)));
    }
    session
        .as_ref()
        .map(|(_, id)| id.clone())
        .unwrap_or_default()
}

fn get_timezone() -> &'static str {
    static ZONE: OnceLock<String> = OnceLock::new();
    ZONE.get_or_init(|| {
        iana_time_zone::get_timezone()
            .ok()
            .unwrap_or_else(|| "Europe/Berlin".to_owned())
    })
}

static BUILD_NUMBER: AtomicU64 = AtomicU64::new(0);
static LEARNED_BUILD: AtomicBool = AtomicBool::new(false);

async fn learn_build_number(client: &Client) {
    if LEARNED_BUILD.load(Ordering::Relaxed) || test_server().is_some() {
        return;
    }
    let response = tokio::time::timeout(Duration::from_secs(20), client.get("https://discord.com/app").send()).await;
    let resp = match response {
        Ok(Ok(resp)) => {
            trace::log(&format!("<- discord.com/app {}", trace::response_head(&resp)));
            Some(resp)
        }
        Ok(Err(error)) => {
            trace::log(&format!("discord.com/app FAILED: {} | {error:?}", trace::chain(&error)));
            None
        }
        Err(_) => {
            trace::log("discord.com/app TIMED OUT after 20 s");
            None
        }
    };
    if let Some(resp) = resp {
        if let Ok(text) = resp.text().await {
            const KEY: &[u8] = br#""BUILD_NUMBER":""#;
            if let Some(at) = text.as_bytes().windows(KEY.len()).position(|w| w == KEY) {
                let digits = &text.as_bytes()[at + KEY.len()..];
                let end = digits
                    .iter()
                    .position(|b| !b.is_ascii_digit())
                    .unwrap_or(digits.len());
                if let Ok(num) = std::str::from_utf8(&digits[..end])
                    .unwrap_or("")
                    .parse::<u64>()
                {
                    if num > 0 {
                        BUILD_NUMBER.store(num, Ordering::Relaxed);
                        LEARNED_BUILD.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
    }
}

fn current_build_number() -> u64 {
    let n = BUILD_NUMBER.load(Ordering::Relaxed);
    if n == 0 {
        CLIENT_BUILD_NUMBER
    } else {
        n
    }
}

/// Writes what every login depends on, and checks DNS for its hosts.
async fn trace_environment(client: &Client) {
    trace::log(&format!("user agent: {}", user_agent()));
    trace::log(&format!(
        "time zone {} | locale en-US | launch id {} | cookies dir ok",
        get_timezone(),
        launch_id()
    ));
    trace::probe_dns(&["remote-auth-gateway.discord.gg", "discord.com", "js.hcaptcha.com"]).await;
    let started = std::time::Instant::now();
    learn_build_number(client).await;
    trace::log(&format!(
        "client build number {} ({}) after {} ms",
        current_build_number(),
        if LEARNED_BUILD.load(Ordering::Relaxed) { "read from discord.com/app" } else { "built-in fallback" },
        started.elapsed().as_millis()
    ));
    learn_fingerprint(client).await;
}

/// The fingerprint anonymous requests carry in `X-Fingerprint`, once known.
fn fingerprint() -> Option<String> {
    FINGERPRINT.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Asks Discord for this device's fingerprint, as the web client does before
/// anyone signs in. The answer also sets the device cookies. Login requests
/// without either are asked for a captcha far more often, and a captcha is
/// what lets a QR login's ticket run out.
async fn learn_fingerprint(client: &Client) {
    let url = format!("{}/experiments?with_guild_experiments=true", api_base());
    let started = std::time::Instant::now();
    let response = client
        .get(&url)
        .header("X-Super-Properties", super_properties())
        .header("X-Discord-Locale", "en-US")
        .header("X-Discord-Timezone", get_timezone())
        .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .send()
        .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            trace::log(&format!(
                "experiments FAILED after {} ms: {}",
                started.elapsed().as_millis(),
                trace::chain(&error)
            ));
            return;
        }
    };
    let head = trace::response_head(&response);
    let body: Value = response.json().await.unwrap_or(Value::Null);
    let found = body["fingerprint"]
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    trace::log(&format!(
        "<- experiments {head} in {} ms; fingerprint {}",
        started.elapsed().as_millis(),
        found.as_deref().map_or_else(|| "none".to_owned(), trace::secret)
    ));
    if found.is_some() {
        *FINGERPRINT.lock().unwrap_or_else(|p| p.into_inner()) = found;
    }
}

/// Starts a login. One still running from before (the app was closed or
/// restarted in the middle of it) is cancelled first, so a new attempt is
/// never refused because of a forgotten one.
async fn claim_auth() -> Result<AuthGuard, String> {
    if AUTH_BUSY.swap(true, Ordering::SeqCst) {
        log_msg("auth: a login is still running; cancelling it for the new one");
        let mut freed = false;
        for _ in 0..80 {
            AUTH_CANCELLED.store(true, Ordering::SeqCst);
            auth_cancel_notify().notify_waiters();
            tokio::time::sleep(Duration::from_millis(100)).await;
            if !AUTH_BUSY.swap(true, Ordering::SeqCst) {
                freed = true;
                break;
            }
        }
        if !freed {
            return Err("Discord login is already running".into());
        }
    }
    AUTH_CANCELLED.store(false, Ordering::SeqCst);
    Ok(AuthGuard)
}

struct AuthGuard;

impl Drop for AuthGuard {
    fn drop(&mut self) {
        AUTH_CANCELLED.store(false, Ordering::SeqCst);
        AUTH_BUSY.store(false, Ordering::SeqCst);
    }
}

#[allow(deprecated)]
pub(crate) fn tls_config() -> Result<Arc<ClientConfig>, String> {
    if let Some(config) = TLS.get() {
        return Ok(config.clone());
    }
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = Arc::new(
        ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );
    let _ = TLS.set(config.clone());
    Ok(config)
}

fn new_http_client() -> Result<Client, String> {
    reqwest::Client::builder()
        .https_only(test_server().is_none())
        .user_agent(user_agent())
        .connect_timeout(Duration::from_secs(15))
        .cookie_provider(crate::discord_cookies::jar())
        .use_preconfigured_tls(tls_config()?.as_ref().clone())
        .build()
        .map_err(|_| "HTTPS client initialization failed".to_owned())
}

fn http_client() -> Result<Client, String> {
    HTTP.get_or_init(new_http_client).clone()
}

pub(crate) fn init_cookies(dir: &Path) {
    crate::discord_cookies::keep_in(dir.join("discord-cookies.json"), test_server().is_some());
}

fn discord_token(dir: &Path) -> Result<String, String> {
    let token = fs::read_to_string(dir.join("discord-token")).map_err(|_| {
        "Discord is not linked yet. Log in from the Yapfast app first.".to_owned()
    })?;
    let token = token.trim().to_owned();
    if token.is_empty() || token.chars().any(char::is_whitespace) {
        return Err("Stored Discord login is invalid. Link the account again.".into());
    }
    Ok(token)
}

pub(crate) fn has_saved_token(dir: &Path) -> bool {
    fs::read_to_string(dir.join("discord-token"))
        .map(|token| {
            let token = token.trim();
            !token.is_empty() && !token.chars().any(char::is_whitespace)
        })
        .unwrap_or(false)
}

fn super_properties() -> String {
    STANDARD.encode(properties().to_string())
}

/// The client properties Discord expects in X-Super-Properties and in the
/// gateway's identify.
pub(crate) fn properties() -> Value {
        json!({
            "os": "Linux",
            "browser": "Firefox",
            "device": "",
            "system_locale": "en-US",
            "has_client_mods": false,
            "browser_user_agent": user_agent(),
            "browser_version": format!("{}.0", firefox_version()),
            "os_version": "",
            "referrer": "",
            "referring_domain": "",
            "referrer_current": "",
            "referring_domain_current": "",
            "release_channel": "stable",
            "client_build_number": current_build_number(),
            "client_event_source": null,
            "client_launch_id": launch_id(),
            "launch_signature": launch_signature(),
            "client_heartbeat_session_id": heartbeat_session_id()
        })
}

fn publish(shared: &Shared, verb: &str, args: &[String]) {
    shared.publish(verb, args);
}

fn publish_qr(shared: &Shared, url: &str) -> Result<(), String> {
    publish_qr_inner(shared, url, true)
}

fn publish_token_qr(shared: &Shared, url: &str) -> Result<(), String> {
    publish_qr_inner(shared, url, false)
}

fn publish_qr_inner(shared: &Shared, url: &str, log_url: bool) -> Result<(), String> {
    let qr = QrCode::new(url.as_bytes()).map_err(|_| "Could not create QR code".to_owned())?;
    let width = qr.width();
    let bits: String = qr
        .to_colors()
        .iter()
        .map(|color| if *color == QrColor::Dark { '1' } else { '0' })
        .collect();
    publish(shared, "auth_qr", &[width.to_string(), bits]);
    publish(shared, "auth_url", &[url.to_owned()]);
    if log_url {
        log_msg(&format!("auth QR published ({width}): {url}"));
    } else {
        log_msg(&format!("auth token page QR published ({width})"));
    }
    Ok(())
}

fn clear_qr(shared: &Shared) {
    publish(shared, "auth_qr", &["0".into(), String::new()]);
    publish(shared, "auth_url", &[String::new()]);
}

fn encrypted_bytes(key: &RsaPrivateKey, value: &Value) -> Result<Vec<u8>, String> {
    let encoded = value
        .as_str()
        .ok_or_else(|| {
            trace::log(&format!("expected encrypted data, got {value}"));
            "Discord login did not include encrypted data".to_owned()
        })?;
    let bytes = STANDARD.decode(encoded).map_err(|error| {
        trace::log(&format!("encrypted data is not base64: {error}"));
        "Discord login sent invalid encrypted data".to_owned()
    })?;
    key.decrypt(Oaep::new::<Sha256>(), &bytes).map_err(|error| {
        trace::log(&format!("RSA decrypt FAILED ({} bytes): {error}", bytes.len()));
        "Could not decrypt Discord login data".to_owned()
    })
}

pub(crate) fn save_token(dir: &Path, token: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|_| "Could not create Yapfast data directory".to_owned())?;
    let path = dir.join("discord-token");
    let temporary = dir.join("discord-token.tmp");
    fs::write(&temporary, format!("{token}\n")).map_err(|error| {
        trace::log(&format!("writing {} FAILED: {error}", temporary.display()));
        "Could not save Discord login".to_owned()
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))
            .map_err(|_| "Could not protect Discord login file".to_owned())?;
    }
    fs::rename(&temporary, &path).map_err(|_| "Could not install Discord login file".to_owned())?;
    trace::log(&format!("login saved to {}", path.display()));
    Ok(())
}

pub async fn link(shared: Arc<Shared>, dir: PathBuf) -> Result<(), String> {
    let _guard = claim_auth().await?;
    trace::begin("QR");
    let client = new_http_client().inspect_err(|error| trace::log(&format!("HTTPS client FAILED: {error}")))?;
    tokio::select! {
        _ = trace_environment(&client) => {}
        _ = wait_for_auth_cancel() => {
            return Err("Discord login was cancelled".into());
        }
    }
    drop(client);
    const QR_RESTARTS: usize = 2;
    for restart in 0..=QR_RESTARTS {
        match qr_login_attempt(shared.clone(), &dir).await? {
            QrAttempt::Linked => return Ok(()),
            QrAttempt::RestartQr if restart < QR_RESTARTS => {
                log_msg(
                    "auth: Discord invalidated the ticket after captcha; restarting with a new QR",
                );
                publish(&shared, "auth_status", &["RESTARTING QR LOGIN".into()]);
                notify("Yapfast", "Scan the new Discord QR code to finish linking");
            }
            QrAttempt::RestartQr => {
                trace::log("giving up after the QR restarts");
                return Err(
                    "Discord rejected the ticket after captcha. Start a new QR login.".into(),
                );
            }
        }
    }
    unreachable!("QR restart loop returns")
}

enum QrAttempt {
    Linked,
    RestartQr,
}

async fn qr_login_attempt(shared: Arc<Shared>, dir: &Path) -> Result<QrAttempt, String> {
    publish(&shared, "auth_status", &["CONNECTING".into()]);
    trace::log("step 1/6: making a 2048-bit RSA key");
    let started = std::time::Instant::now();
    let key = tokio::select! {
        key = tokio::task::spawn_blocking(|| RsaPrivateKey::new(&mut OsRng, 2048)) => {
            match key {
                Ok(Ok(key)) => key,
                Ok(Err(error)) => {
                    trace::log(&format!("RSA key FAILED: {}", trace::chain(&error)));
                    return Err("Could not create Discord login key".into());
                }
                Err(error) => {
                    trace::log(&format!("RSA key task FAILED: {}", trace::chain(&error)));
                    return Err("Could not create Discord login key".into());
                }
            }
        }
        _ = wait_for_auth_cancel() => {
            trace::log("cancelled while making the key");
            return Err("Discord login was cancelled".into());
        }
    };
    trace::log(&format!("RSA key ready in {} ms", started.elapsed().as_millis()));
    let public = key
        .to_public_key()
        .to_public_key_der()
        .map_err(|error| {
            trace::log(&format!("public key encoding FAILED: {error}"));
            "Could not encode Discord login key".to_owned()
        })?;
    let remote_auth_url = match test_server() {
        Some(server) => format!(
            "{}/remote-auth/?v=2",
            server
                .replacen("https://", "wss://", 1)
                .replacen("http://", "ws://", 1)
        ),
        None => REMOTE_AUTH.to_owned(),
    };
    trace::log(&format!("step 2/6: opening {remote_auth_url}"));
    let mut request = remote_auth_url
        .into_client_request()
        .map_err(|error| {
            trace::log(&format!("bad login URL: {}", trace::chain(&error)));
            "Could not prepare Discord login connection".to_owned()
        })?;
    request.headers_mut().insert(
        header::USER_AGENT,
        HeaderValue::from_str(user_agent())
            .map_err(|_| "Could not prepare Discord login connection".to_owned())?,
    );
    request.headers_mut().insert(
        header::ORIGIN,
        HeaderValue::from_static("https://discord.com"),
    );
    let connector = if request.uri().scheme_str() == Some("ws") {
        Connector::Plain
    } else {
        Connector::Rustls(tls_config()?)
    };
    let started = std::time::Instant::now();
    let (mut socket, response) = tokio::select! {
        result = tokio::time::timeout(
            Duration::from_secs(30),
            connect_async_tls_with_config(request, None, false, Some(connector)),
        ) => {
            match result {
                Ok(Ok(pair)) => pair,
                Ok(Err(error)) => {
                    trace::log(&format!(
                        "websocket connect FAILED after {} ms: {} | {error:?}",
                        started.elapsed().as_millis(),
                        trace::chain(&error)
                    ));
                    return Err(format!("Could not connect to Discord login service: {}", trace::chain(&error)));
                }
                Err(_) => {
                    trace::log("websocket connect TIMED OUT after 30 s");
                    return Err("Could not connect to Discord login service: timed out".into());
                }
            }
        }
        _ = wait_for_auth_cancel() => {
            trace::log("cancelled while connecting");
            return Err("Discord login was cancelled".into());
        }
    };
    trace::log(&format!(
        "websocket open in {} ms (HTTP {})",
        started.elapsed().as_millis(),
        response.status().as_u16()
    ));
    let mut heartbeat = tokio::time::interval(Duration::from_secs(40));
    heartbeat.tick().await;
    let mut beats = 0u32;

    loop {
        let next = tokio::select! {
            _ = wait_for_auth_cancel() => {
                trace::log("cancelled while waiting for Discord");
                return Err("Discord login was cancelled".into());
            }
            _ = heartbeat.tick() => {
                beats += 1;
                trace::log(&format!("-> heartbeat #{beats}"));
                if let Err(error) = socket.send(Message::Text(json!({"op": "heartbeat"}).to_string().into())).await {
                    trace::log(&format!("heartbeat send FAILED: {}", trace::chain(&error)));
                    return Err("Discord login connection ended".into());
                }
                continue;
            }
            message = socket.next() => message,
        };
        let text = match next {
            Some(Ok(Message::Text(text))) => text.to_string(),
            Some(Ok(Message::Close(frame))) => {
                let (code, reason) = frame
                    .map(|frame| (u16::from(frame.code), frame.reason.to_string()))
                    .unwrap_or((0, String::new()));
                trace::log(&format!("<- CLOSE code {code} reason {reason:?}"));
                return Err(format!("Discord QR code expired (closed {code} {reason})"));
            }
            None => {
                trace::log("<- connection ended without a close frame");
                return Err("Discord QR code expired".into());
            }
            Some(Ok(other)) => {
                trace::log(&format!("<- non-text frame ({} bytes)", other.len()));
                continue;
            }
            Some(Err(error)) => {
                trace::log(&format!("<- socket ERROR: {} | {error:?}", trace::chain(&error)));
                return Err(format!("Discord login connection ended: {}", trace::chain(&error)));
            }
        };
        let message: Value = match serde_json::from_str(&text) {
            Ok(message) => message,
            Err(error) => {
                trace::log(&format!("<- unreadable message ({error}): {}", trace::short(&text, 200)));
                return Err("Discord sent an unreadable login response".into());
            }
        };
        let op = message["op"].as_str().unwrap_or_default().to_owned();
        if op != "heartbeat_ack" {
            trace::log(&format!("<- {op}: {}", trace::redacted(&message)));
        }
        match op.as_str() {
            "hello" => {
                if let Some(interval) = message["heartbeat_interval"].as_u64() {
                    let interval = Duration::from_millis(interval.max(1000));
                    heartbeat = tokio::time::interval(interval);
                    heartbeat.tick().await;
                }
                trace::log(&format!(
                    "step 3/6: -> init (public key {} bytes); login times out after {} s",
                    public.as_bytes().len(),
                    message["timeout_ms"].as_u64().unwrap_or(0) / 1000
                ));
                let init = json!({
                    "op": "init",
                    "encoded_public_key": STANDARD.encode(public.as_bytes())
                });
                socket
                    .send(Message::Text(init.to_string().into()))
                    .await
                    .map_err(|error| {
                        trace::log(&format!("init send FAILED: {}", trace::chain(&error)));
                        "Discord login connection ended".to_owned()
                    })?;
            }
            "nonce_proof" => {
                let nonce = encrypted_bytes(&key, &message["encrypted_nonce"])?;
                let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(&nonce));
                trace::log(&format!("-> nonce_proof (nonce {} bytes decrypted)", nonce.len()));
                let response = json!({"op": "nonce_proof", "proof": proof});
                socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .map_err(|error| {
                        trace::log(&format!("nonce_proof send FAILED: {}", trace::chain(&error)));
                        "Discord login connection ended".to_owned()
                    })?;
            }
            "pending_remote_init" => {
                let fingerprint = message["fingerprint"]
                    .as_str()
                    .ok_or_else(|| "Discord did not provide a QR code".to_owned())?;
                let url = format!("https://discord.com/ra/{fingerprint}");
                trace::log("step 4/6: QR code shown, waiting for the phone to scan");
                publish_qr(&shared, &url)?;
                publish(&shared, "auth_status", &["SCAN WITH DISCORD MOBILE".into()]);
                notify("Yapfast", "Scan the QR code to link Discord");
            }
            "pending_ticket" => {
                let payload = encrypted_bytes(&key, &message["encrypted_user_payload"])?;
                let identity = String::from_utf8_lossy(&payload);
                let name = identity.split(':').nth(3).unwrap_or("Discord user");
                trace::log(&format!(
                    "step 5/6: scanned by {name:?} ({} fields); confirm on the phone",
                    identity.split(':').count()
                ));
                publish(&shared, "auth_status", &[format!("SCANNED {name}")]);
            }
            "pending_login" => {
                let ticket = message["ticket"]
                    .as_str()
                    .ok_or_else(|| "Discord did not provide a login ticket".to_owned())?;
                trace::log(&format!(
                    "step 6/6: confirmed on the phone; trading ticket {}",
                    trace::secret(ticket)
                ));
                let client = new_http_client()?;
                let encrypted =
                    match trade_ticket(&client, ticket, &mut socket, &mut heartbeat, &shared)
                        .await?
                    {
                        TicketTrade::Token(encrypted) => encrypted,
                        TicketTrade::RestartQr => {
                            trace::log("ticket died after the captcha: starting over with a new QR");
                            let _ = socket.close(None).await;
                            clear_qr(&shared);
                            return Ok(QrAttempt::RestartQr);
                        }
                    };
                trace::log(&format!("encrypted login received ({} chars)", encrypted.len()));
                let token = String::from_utf8(encrypted_bytes(&key, &Value::String(encrypted))?)
                    .map_err(|_| {
                        trace::log("decrypted login is not UTF-8");
                        "Discord returned an invalid login".to_owned()
                    })?;
                if token.is_empty() || token.chars().any(char::is_whitespace) {
                    trace::log(&format!("decrypted login looks wrong: {}", trace::secret(&token)));
                    return Err("Discord returned an invalid login".into());
                }
                trace::log(&format!("login decrypted: {}", trace::secret(&token)));
                let _ = socket.close(None).await;
                save_token(dir, &token)?;
                start_session(shared.clone(), dir);
                clear_qr(&shared);
                publish(&shared, "auth_status", &["LINKED".into()]);
                notify("Yapfast", "Discord account linked");
                trace::log("===== LINKED =====");
                return Ok(QrAttempt::Linked);
            }
            "pending_finish" => {
                let token = String::from_utf8(encrypted_bytes(&key, &message["encrypted_token"])?)
                    .map_err(|_| "Discord returned an invalid login".to_owned())?;
                trace::log(&format!("login received directly (protocol v1): {}", trace::secret(&token)));
                let _ = socket.close(None).await;
                save_token(dir, &token)?;
                start_session(shared.clone(), dir);
                clear_qr(&shared);
                publish(&shared, "auth_status", &["LINKED".into()]);
                notify("Yapfast", "Discord account linked");
                trace::log("===== LINKED =====");
                return Ok(QrAttempt::Linked);
            }
            "cancel" => {
                trace::log("the phone cancelled the login");
                return Err("Discord login was cancelled".into());
            }
            "heartbeat_ack" => {}
            other => trace::log(&format!("(ignored op {other:?})")),
        }
    }
}

enum LoginError {
    Captcha(Captcha),
    InvalidTicket,
    Cancelled,
    Failed(String),
}

enum TicketTrade {
    Token(String),
    RestartQr,
}

async fn trade_ticket(
    client: &Client,
    ticket: &str,
    socket: &mut Socket,
    heartbeat: &mut tokio::time::Interval,
    shared: &Shared,
) -> Result<TicketTrade, String> {
    const TRIES: usize = 3;
    let mut solved: Option<(Captcha, String)> = None;
    for shown in 0..=TRIES {
        let solution = solved.as_ref().map(|(c, s)| (c, s.as_str()));
        trace::log(&format!(
            "ticket trade attempt {} ({})",
            shown + 1,
            if solution.is_some() { "with captcha answer" } else { "no captcha" }
        ));
        match remote_auth_login(client, ticket, solution).await {
            Ok(encrypted) => return Ok(TicketTrade::Token(encrypted)),
            Err(LoginError::InvalidTicket) if solved.is_some() => {
                return Ok(TicketTrade::RestartQr);
            }
            Err(LoginError::InvalidTicket) => {
                return Err("Discord rejected the login ticket before captcha".into());
            }
            Err(LoginError::Cancelled) => {
                trace::log("cancelled during the ticket trade");
                return Err("Discord login was cancelled".into());
            }
            Err(LoginError::Captcha(captcha)) => {
                if shown == TRIES {
                    trace::log("giving up: Discord kept asking for a captcha");
                    return Err("Discord did not accept the captcha. Try again.".into());
                }
                let page = Page::serve(&captcha).await?;
                trace::log(&format!("captcha page for the phone: {}", page.url));
                publish_qr(shared, &page.url)?;
                publish(shared, "auth_status", &["SOLVE CAPTCHA ON PHONE".into()]);
                notify("Yapfast", "Solve the Discord captcha on your phone");
                let solution = page.solution();
                tokio::pin!(solution);
                let mut open = true;
                let waited = std::time::Instant::now();
                let sol = loop {
                    tokio::select! {
                        _ = wait_for_auth_cancel() => {
                            trace::log("cancelled while waiting for the captcha");
                            return Err("Discord login was cancelled".into());
                        }
                        solution = &mut solution => match solution {
                            Ok(solution) => break solution,
                            Err(error) => {
                                trace::log(&format!("captcha page ended: {error}"));
                                return Err(error);
                            }
                        },
                        _ = heartbeat.tick(), if open => {
                            open = socket
                                .send(Message::Text(json!({"op": "heartbeat"}).to_string().into()))
                                .await
                                .is_ok();
                            trace::log(&format!("-> heartbeat during captcha ({})", if open { "ok" } else { "FAILED: login socket closed" }));
                        }
                        message = socket.next(), if open => {
                            match &message {
                                Some(Ok(Message::Text(text))) => {
                                    let value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
                                    if value["op"] != "heartbeat_ack" {
                                        trace::log(&format!("<- during captcha: {}", trace::redacted(&value)));
                                    }
                                }
                                Some(Ok(Message::Close(frame))) => trace::log(&format!(
                                    "<- login socket CLOSED during captcha: {:?}",
                                    frame.as_ref().map(|f| (u16::from(f.code), f.reason.to_string()))
                                )),
                                Some(Err(error)) => trace::log(&format!("<- login socket ERROR during captcha: {}", trace::chain(error))),
                                None => trace::log("<- login socket ended during captcha"),
                                Some(Ok(_)) => {}
                            }
                            open = matches!(message, Some(Ok(Message::Text(_) | Message::Ping(_) | Message::Pong(_))));
                        }
                    }
                };
                trace::log(&format!(
                    "captcha answer received after {} s: {}",
                    waited.elapsed().as_secs(),
                    trace::secret(&sol)
                ));
                solved = Some((captcha, sol));
                clear_qr(shared);
                publish(shared, "auth_status", &["CHECKING CAPTCHA".into()]);
            }
            Err(LoginError::Failed(msg)) => return Err(msg),
        }
    }
    unreachable!("last captcha returns")
}

async fn remote_auth_login(
    client: &Client,
    ticket: &str,
    solved: Option<(&Captcha, &str)>,
) -> Result<String, LoginError> {
    let body = json!({"ticket": ticket});
    let url = format!("{}/users/@me/remote-auth/login", api_base());
    let mut request = client
        .post(&url)
        .header("X-Super-Properties", super_properties())
        .header("X-Discord-Locale", "en-US")
        .header("X-Discord-Timezone", get_timezone())
        .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .json(&body);
    let mut sent = vec!["X-Super-Properties", "X-Discord-Locale", "X-Discord-Timezone"];
    if let Some(fingerprint) = fingerprint() {
        sent.push("X-Fingerprint");
        request = request.header("X-Fingerprint", fingerprint);
    }
    if let Some((captcha, solution)) = solved {
        for (name, value) in captcha.headers(solution) {
            sent.push(name);
            request = request.header(name, value);
        }
    }
    trace::log(&format!(
        "-> POST {url} headers [{}] build {} tz {}",
        sent.join(", "),
        current_build_number(),
        get_timezone()
    ));
    let started = std::time::Instant::now();
    let response = tokio::select! {
        response = request.send() => {
            response.map_err(|error| {
                trace::log(&format!("POST FAILED after {} ms: {} | {error:?}", started.elapsed().as_millis(), trace::chain(&error)));
                LoginError::Failed(format!("Could not exchange Discord login ticket: {}", trace::chain(&error)))
            })?
        }
        _ = wait_for_auth_cancel() => {
            return Err(LoginError::Cancelled);
        }
    };
    let status = response.status();
    trace::log(&format!(
        "<- {} in {} ms",
        trace::response_head(&response),
        started.elapsed().as_millis()
    ));
    let text = tokio::select! {
        text = response.text() => text.unwrap_or_default(),
        _ = wait_for_auth_cancel() => {
            return Err(LoginError::Cancelled);
        }
    };
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if value.is_null() {
        trace::log(&format!("<- body (not JSON): {}", trace::short(&text, 300)));
    } else {
        trace::log(&format!("<- body: {}", trace::redacted(&value)));
    }
    if !status.is_success() {
        if let Some(captcha) = Captcha::from_body(&value) {
            trace::log(&format!(
                "Discord wants hCaptcha: sitekey {} errors {} rqdata {} rqtoken {} session {}",
                captcha.sitekey,
                value["captcha_key"],
                captcha.rqdata.as_deref().map_or("no".into(), |v| format!("{} chars", v.len())),
                captcha.rqtoken.as_deref().map_or("no".into(), |v| format!("{} chars", v.len())),
                if captcha.session_id.is_some() { "yes" } else { "no" },
            ));
            return Err(LoginError::Captcha(captcha));
        }
        if status == StatusCode::NOT_FOUND && value["code"].as_u64() == Some(20042) {
            trace::log("ticket is no longer valid (code 20042)");
            return Err(LoginError::InvalidTicket);
        }
        let message = value["message"]
            .as_str()
            .filter(|message| !message.is_empty())
            .unwrap_or({
                if text.is_empty() {
                    "no details"
                } else {
                    text.as_str()
                }
            });
        trace::log(&format!("login REFUSED: {message} (code {})", value["code"]));
        return Err(LoginError::Failed(format!(
            "Discord login was refused: {} (HTTP {})",
            trace::short(message, 160),
            status.as_u16()
        )));
    }
    value["encrypted_token"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| {
            trace::log("success answer without encrypted_token");
            LoginError::Failed("Discord did not return a login token".to_owned())
        })
}

/// Hands a two-factor code to the password login waiting for one. False
/// when no login waits.
pub(crate) fn submit_mfa(code: String) -> bool {
    match MFA_CODE.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        Some(sender) => sender.send(code).is_ok(),
        None => false,
    }
}

/// Logs in with an e-mail address (or phone number) and password, as
/// discord.com/login does. Unlike a QR login, nothing runs out while the
/// captcha is solved: the same request is simply sent again with the answer.
/// An account with two-factor login then asks for a code, typed on the
/// console. The password is never written anywhere.
pub async fn link_password(
    shared: Arc<Shared>,
    dir: PathBuf,
    login: String,
    password: String,
) -> Result<(), String> {
    let _guard = claim_auth().await?;
    trace::begin("e-mail and password");
    let login = login.trim().to_owned();
    trace::log(&format!(
        "login {} | password <{} chars>",
        trace::secret(&login),
        password.chars().count()
    ));
    if login.is_empty() || password.is_empty() {
        return Err("Enter your e-mail address and your password".into());
    }
    publish(&shared, "auth_status", &["CONNECTING".into()]);
    let client = new_http_client().inspect_err(|error| trace::log(&format!("HTTPS client FAILED: {error}")))?;
    tokio::select! {
        _ = trace_environment(&client) => {}
        _ = wait_for_auth_cancel() => return Err(CANCELLED.into()),
    }
    let body = json!({
        "login": login,
        "password": password,
        "undelete": false,
        "login_source": null,
        "gift_code_sku_id": null,
    });
    drop(password);
    publish(&shared, "auth_status", &["CHECKING PASSWORD".into()]);
    let answer = match auth_post(&client, &shared, "/auth/login", &body).await? {
        Ok(answer) => answer,
        Err((status, value)) => return Err(login_refusal(&value, status)),
    };
    drop(body);
    if let Some(token) = answer["token"].as_str().filter(|token| !token.is_empty()) {
        trace::log("password accepted: Discord handed over the login");
        return complete_token_login(shared, dir, token.to_owned()).await;
    }
    if answer["mfa"].as_bool() == Some(true) {
        let ticket = answer["ticket"]
            .as_str()
            .filter(|ticket| !ticket.is_empty())
            .ok_or("Discord asked for a two-factor code but sent no ticket")?
            .to_owned();
        trace::log(&format!(
            "two-factor login: authenticator {} | backup codes {} | sms {}",
            answer["totp"], answer["backup"], answer["sms"]
        ));
        let token = mfa_login(&client, &shared, &ticket).await?;
        return complete_token_login(shared, dir, token).await;
    }
    trace::log("Discord's answer has neither a login nor a two-factor ticket");
    Err("Discord did not hand over a login".into())
}

/// Waits for two-factor codes from the console until Discord takes one.
async fn mfa_login(client: &Client, shared: &Shared, ticket: &str) -> Result<String, String> {
    struct Waiting;
    impl Drop for Waiting {
        fn drop(&mut self) {
            *MFA_CODE.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
    }
    let (sender, mut codes) = tokio::sync::mpsc::unbounded_channel::<String>();
    *MFA_CODE.lock().unwrap_or_else(|p| p.into_inner()) = Some(sender);
    let _waiting = Waiting;
    publish(shared, "auth_status", &["ENTER 2FA CODE".into()]);
    notify("Yapfast", "Enter your two-factor code");
    loop {
        let code = tokio::select! {
            code = codes.recv() => code.ok_or("The two-factor entry ended")?,
            _ = wait_for_auth_cancel() => {
                trace::log("cancelled while waiting for the two-factor code");
                return Err(CANCELLED.into());
            }
        };
        let code: String = code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
        let authenticator = code.len() == 6 && code.chars().all(|c| c.is_ascii_digit());
        trace::log(&format!(
            "two-factor code entered: {} chars, {}",
            code.len(),
            if authenticator { "authenticator code" } else { "backup code" }
        ));
        publish(shared, "auth_status", &["CHECKING CODE".into()]);
        let path = if authenticator { "/auth/mfa/totp" } else { "/auth/mfa/backup" };
        let body = json!({"code": code, "ticket": ticket, "login_source": null, "gift_code_sku_id": null});
        match auth_post(client, shared, path, &body).await? {
            Ok(answer) => {
                return answer["token"]
                    .as_str()
                    .filter(|token| !token.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| "Discord took the code but sent no login".to_owned());
            }
            Err((_, value)) if value["code"].as_u64() == Some(60008) => {
                trace::log("Discord says the code is wrong; waiting for another");
                publish(shared, "auth_status", &["WRONG 2FA CODE".into()]);
            }
            Err((status, value)) => return Err(login_refusal(&value, status)),
        }
    }
}

/// Posts `body` to one of Discord's sign-in endpoints, showing a captcha on
/// the phone each time Discord asks for one and sending the same request
/// again with the answer. The outer error ends the login; the inner one is
/// Discord's refusal, with its body.
async fn auth_post(
    client: &Client,
    shared: &Shared,
    path: &str,
    body: &Value,
) -> Result<Result<Value, (StatusCode, Value)>, String> {
    const TRIES: usize = 3;
    let url = format!("{}{path}", api_base());
    let mut solved: Option<(Captcha, String)> = None;
    for shown in 0..=TRIES {
        let mut request = client
            .post(&url)
            .header("X-Super-Properties", super_properties())
            .header("X-Discord-Locale", "en-US")
            .header("X-Discord-Timezone", get_timezone())
            .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
            .header(header::REFERER, "https://discord.com/login")
            .json(body);
        if let Some(fingerprint) = fingerprint() {
            request = request.header("X-Fingerprint", fingerprint);
        }
        if let Some((captcha, solution)) = &solved {
            for (name, value) in captcha.headers(solution) {
                request = request.header(name, value);
            }
        }
        trace::log(&format!(
            "-> POST {path} (attempt {}{}, fingerprint {})",
            shown + 1,
            if solved.is_some() { ", with captcha answer" } else { "" },
            if fingerprint().is_some() { "yes" } else { "no" }
        ));
        let started = std::time::Instant::now();
        let response = tokio::select! {
            response = request.send() => response.map_err(|error| {
                trace::log(&format!("POST FAILED after {} ms: {}", started.elapsed().as_millis(), trace::chain(&error)));
                format!("Could not reach Discord: {}", trace::chain(&error))
            })?,
            _ = wait_for_auth_cancel() => return Err(CANCELLED.into()),
        };
        let status = response.status();
        trace::log(&format!("<- {} in {} ms", trace::response_head(&response), started.elapsed().as_millis()));
        let text = tokio::select! {
            text = response.text() => text.unwrap_or_default(),
            _ = wait_for_auth_cancel() => return Err(CANCELLED.into()),
        };
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        trace::log(&format!(
            "<- body: {}",
            if value.is_null() { trace::short(&text, 300) } else { trace::redacted(&value) }
        ));
        if status.is_success() {
            return Ok(Ok(value));
        }
        let Some(captcha) = Captcha::from_body(&value) else {
            return Ok(Err((status, value)));
        };
        if shown == TRIES {
            trace::log("giving up: Discord kept asking for a captcha");
            return Err("Discord did not accept the captcha. Try again.".into());
        }
        let solution = captcha_on_phone(shared, &captcha).await?;
        solved = Some((captcha, solution));
    }
    unreachable!("the last captcha returns")
}

/// Shows `captcha` on the phone through the QR code and waits for its answer.
async fn captcha_on_phone(shared: &Shared, captcha: &Captcha) -> Result<String, String> {
    let page = Page::serve(captcha).await?;
    trace::log(&format!("captcha page for the phone: {}", page.url));
    publish_qr(shared, &page.url)?;
    publish(shared, "auth_status", &["SOLVE CAPTCHA ON PHONE".into()]);
    notify("Yapfast", "Solve the Discord captcha on your phone");
    let waited = std::time::Instant::now();
    let solution = tokio::select! {
        solution = page.solution() => solution.inspect_err(|error| trace::log(&format!("captcha page ended: {error}")))?,
        _ = wait_for_auth_cancel() => {
            trace::log("cancelled while waiting for the captcha");
            return Err(CANCELLED.into());
        }
    };
    trace::log(&format!(
        "captcha answer received after {} s: {}",
        waited.elapsed().as_secs(),
        trace::secret(&solution)
    ));
    clear_qr(shared);
    publish(shared, "auth_status", &["CHECKING CAPTCHA".into()]);
    Ok(solution)
}

/// What to tell the person when Discord refuses a sign-in.
fn login_refusal(value: &Value, status: StatusCode) -> String {
    let mut codes = Vec::new();
    let mut messages = Vec::new();
    if let Some(fields) = value["errors"].as_object() {
        for field in fields.values() {
            for error in field["_errors"].as_array().into_iter().flatten() {
                codes.push(error["code"].as_str().unwrap_or_default().to_owned());
                messages.push(error["message"].as_str().unwrap_or_default().to_owned());
            }
        }
    }
    trace::log(&format!(
        "login REFUSED: HTTP {} code {} field errors {:?}",
        status.as_u16(),
        value["code"],
        codes
    ));
    if codes.iter().any(|code| code == "ACCOUNT_LOGIN_VERIFICATION_EMAIL") {
        return "New login location: Discord sent you an e-mail. Approve the login there, then log in again.".into();
    }
    if codes.iter().any(|code| code == "INVALID_LOGIN") {
        return "The e-mail address or the password is wrong.".into();
    }
    if let Some(message) = messages.iter().find(|message| !message.is_empty()) {
        return message.clone();
    }
    match value["message"].as_str().filter(|message| !message.is_empty()) {
        Some(message) => format!("Discord refused the login: {message}"),
        None => format!("Discord refused the login (HTTP {})", status.as_u16()),
    }
}

pub async fn link_token(shared: Arc<Shared>, dir: PathBuf, input: String) -> Result<(), String> {
    let _guard = claim_auth().await?;
    trace::begin("token (typed)");
    let token = clean_token(&input).inspect_err(|error| trace::log(error))?;
    complete_token_login(shared, dir, token).await
}

pub async fn link_token_page(shared: Arc<Shared>, dir: PathBuf) -> Result<(), String> {
    let _guard = claim_auth().await?;
    trace::begin("token page");
    let page = TokenPage::serve().await.inspect_err(|error| trace::log(error))?;
    trace::log(&format!("token page at {}", page.url));
    publish_token_qr(&shared, &page.url)?;
    publish(
        &shared,
        "auth_status",
        &["OPEN TOKEN PAGE IN BROWSER".into()],
    );
    notify("Yapfast", "Open the QR or link to paste your Discord token");
    let input = tokio::select! {
        input = page.token() => input.inspect_err(|error| trace::log(error))?,
        _ = wait_for_auth_cancel() => {
            trace::log("cancelled while waiting for the token page");
            return Err("Discord login was cancelled".into());
        }
    };
    clear_qr(&shared);
    trace::log(&format!("token received from the page: {}", trace::secret(&input)));
    let token = clean_token(&input).inspect_err(|error| trace::log(error))?;
    complete_token_login(shared, dir, token).await
}

fn clean_token(input: &str) -> Result<String, String> {
    let token = input.trim().trim_matches(['"', '\'']).trim();
    if token.is_empty() || token.len() > 4096 || token.chars().any(char::is_whitespace) {
        return Err("That doesn't look like a Discord token".into());
    }
    Ok(token.to_owned())
}

async fn complete_token_login(
    shared: Arc<Shared>,
    dir: PathBuf,
    token: String,
) -> Result<(), String> {
    trace::log(&format!("checking token {}", trace::secret(&token)));
    publish(&shared, "auth_status", &["CHECKING TOKEN".into()]);
    let client = new_http_client().inspect_err(|error| trace::log(&format!("HTTPS client FAILED: {error}")))?;
    tokio::select! {
        _ = trace_environment(&client) => {}
        _ = wait_for_auth_cancel() => {
            return Err("Discord login was cancelled".into());
        }
    }
    validate_token(&client, &shared, &token).await?;
    if AUTH_CANCELLED.load(Ordering::SeqCst) {
        return Err("Discord login was cancelled".into());
    }
    save_token(&dir, &token)?;
    start_session(shared.clone(), &dir);
    clear_qr(&shared);
    publish(&shared, "auth_status", &["LINKED".into()]);
    notify("Yapfast", "Discord account linked");
    trace::log("===== LINKED =====");
    Ok(())
}

async fn validate_token(client: &Client, shared: &Shared, token: &str) -> Result<(), String> {
    const TRIES: usize = 3;
    let mut solved: Option<(Captcha, String)> = None;
    for shown in 0..=TRIES {
        let mut request = client
            .get(format!("{}/users/@me", api_base()))
            .header("Authorization", token)
            .header("X-Super-Properties", super_properties())
            .header("X-Discord-Locale", "en-US")
            .header("X-Discord-Timezone", get_timezone())
            .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9");
        if let Some((captcha, solution)) = &solved {
            for (name, value) in captcha.headers(solution) {
                request = request.header(name, value);
            }
        }
        trace::log(&format!("-> GET /users/@me (attempt {})", shown + 1));
        let started = std::time::Instant::now();
        let response = tokio::select! {
            response = request.send() => {
                response.map_err(|error| {
                    trace::log(&format!("GET /users/@me FAILED: {} | {error:?}", trace::chain(&error)));
                    format!("Could not reach Discord to check the token: {}", trace::chain(&error))
                })?
            }
            _ = wait_for_auth_cancel() => {
                return Err("Discord login was cancelled".into());
            }
        };
        let status = response.status();
        trace::log(&format!("<- {} in {} ms", trace::response_head(&response), started.elapsed().as_millis()));
        let text = tokio::select! {
            text = response.text() => {
                text.map_err(|_| "Discord returned an unreadable token response".to_owned())?
            }
            _ = wait_for_auth_cancel() => {
                return Err("Discord login was cancelled".into());
            }
        };
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status.is_success() {
            trace::log(&format!(
                "token belongs to {:?} (id {})",
                value["username"].as_str().unwrap_or("?"),
                value["id"].as_str().unwrap_or("?")
            ));
        } else {
            trace::log(&format!("<- body: {}", trace::redacted(&value)));
        }
        if status.is_success() {
            if AUTH_CANCELLED.load(Ordering::SeqCst) {
                return Err("Discord login was cancelled".into());
            }
            return Ok(());
        }
        if let Some(captcha) = Captcha::from_body(&value) {
            if shown == TRIES {
                return Err("Discord did not accept the captcha. Try again.".into());
            }
            trace::log(&format!("Discord wants hCaptcha for the token check: errors {}", value["captcha_key"]));
            let page = Page::serve(&captcha).await?;
            trace::log(&format!("captcha page for the phone: {}", page.url));
            publish_qr(shared, &page.url)?;
            publish(shared, "auth_status", &["SOLVE CAPTCHA ON PHONE".into()]);
            let solution = tokio::select! {
                solution = page.solution() => solution.inspect_err(|error| trace::log(error))?,
                _ = wait_for_auth_cancel() => {
                    return Err("Discord login was cancelled".into());
                }
            };
            solved = Some((captcha, solution));
            clear_qr(shared);
            publish(shared, "auth_status", &["CHECKING TOKEN".into()]);
            continue;
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err("Discord didn't accept that token".into());
        }
        let message = value["message"].as_str().unwrap_or("no details");
        return Err(format!(
            "Discord couldn't check the token: {message} (HTTP {})",
            status.as_u16()
        ));
    }
    unreachable!("last captcha returns")
}


// ------------------------------------------------------------ app requests
//
// The gateway keeps the account's servers, DMs, friends and read states in
// the store. Before it is ready (or when it cannot connect) the same lists
// come from Discord's REST API into the store, so every request reads one
// source.

pub(crate) fn stored_token(dir: &Path) -> Result<String, String> {
    discord_token(dir)
}

/// Starts the live session for a saved login.
pub(crate) fn start_session(shared: Arc<Shared>, dir: &Path) {
    if has_saved_token(dir) && test_server().is_none() {
        crate::discord_gateway::start(shared, dir.to_path_buf());
    }
}

fn publish_lines(shared: &Shared, lines: Vec<(String, Vec<String>)>) {
    for (verb, args) in lines {
        shared.publish(&verb, &args);
    }
}

static BOOTSTRAP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Fills the store from REST unless the gateway already did.
async fn ensure_loaded(dir: &Path) -> Result<(), String> {
    if store().ready || store().me.is_some() {
        return Ok(());
    }
    let _busy = BOOTSTRAP.lock().await;
    if store().ready || store().me.is_some() {
        return Ok(());
    }
    let token = discord_token(dir)?;
    let me = request(Method::GET, "/users/@me", &token, None).await?;
    let guilds = request(Method::GET, "/users/@me/guilds?limit=200", &token, None).await?;
    let private = request(Method::GET, "/users/@me/channels", &token, None).await?;
    let relationships = request(Method::GET, "/users/@me/relationships", &token, None)
        .await
        .unwrap_or(Value::Array(vec![]));
    let mut store = store();
    if store.ready {
        return Ok(());
    }
    store.me = discord_store::User::from_value(&me);
    store.learn_user(&me);
    if store.status.is_empty() {
        store.status = "online".into();
    }
    store.guilds = guilds
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(discord_store::guild_from)
        .collect();
    store.private.clear();
    for channel in private.as_array().into_iter().flatten() {
        for user in channel["recipients"].as_array().into_iter().flatten() {
            store.learn_user(user);
        }
        if let Some(channel) = discord_store::private_from(channel) {
            store.private.push(channel);
        }
    }
    store.relationships.clear();
    for relationship in relationships.as_array().into_iter().flatten() {
        store.relationship(relationship);
    }
    Ok(())
}

pub async fn me(dir: &Path, shared: &Shared) -> Result<(), String> {
    ensure_loaded(dir).await?;
    let line = crate::discord_gateway::me_line(&store());
    if let Some(line) = line {
        shared.publish("me", &line);
    }
    let state = if crate::discord_gateway::ready() { "ready" } else { "connecting" };
    shared.publish("gateway", &[state.into()]);
    Ok(())
}

pub async fn guilds(dir: &Path, shared: &Shared) -> Result<(), String> {
    ensure_loaded(dir).await?;
    let lines = store().guild_lines();
    publish_lines(shared, lines);
    Ok(())
}

pub async fn dms(dir: &Path, shared: &Shared) -> Result<(), String> {
    ensure_loaded(dir).await?;
    let lines = store().dm_lines();
    publish_lines(shared, lines);
    Ok(())
}

pub async fn friends(dir: &Path, shared: &Shared) -> Result<(), String> {
    ensure_loaded(dir).await?;
    let lines = store().friend_lines();
    publish_lines(shared, lines);
    Ok(())
}

pub async fn channels(dir: &Path, shared: &Shared, guild: &str) -> Result<(), String> {
    ensure_loaded(dir).await?;
    let missing = store()
        .guild(guild)
        .is_none_or(|known| known.channels.is_empty());
    if missing {
        let token = discord_token(dir)?;
        let value = request(Method::GET, &format!("/guilds/{guild}/channels"), &token, None).await?;
        let list: Vec<discord_store::Channel> = value
            .as_array()
            .ok_or_else(|| "Discord returned an invalid channel list".to_owned())?
            .iter()
            .filter_map(discord_store::channel_from)
            .collect();
        let mut store = store();
        match store.guilds.iter_mut().find(|known| known.id == guild) {
            Some(known) => known.channels = list,
            None => store.guilds.push(discord_store::Guild {
                id: guild.to_owned(),
                channels: list,
                ..Default::default()
            }),
        }
    }
    let lines = store().channel_lines(guild);
    match lines {
        Some(lines) => publish_lines(shared, lines),
        None => {
            shared.publish("channels_begin", &[guild.to_owned()]);
            shared.publish("channels_end", &[guild.to_owned()]);
        }
    }
    Ok(())
}

const PAGE: usize = 50;

fn publish_messages(shared: &Shared, channel: &str, mode: &str, list: &[Value], more: bool) {
    let rows: Vec<Vec<String>> = {
        let store = store();
        list.iter()
            .filter_map(|message| discord_store::message_fields(message, store.me_id(), Some(&store)))
            .collect()
    };
    shared.publish("messages_begin", &[channel.to_owned(), mode.to_owned()]);
    for fields in rows {
        let mut args = Vec::with_capacity(fields.len() + 1);
        args.push(channel.to_owned());
        args.extend(fields);
        shared.publish("message", &args);
    }
    shared.publish(
        "messages_end",
        &[channel.to_owned(), discord_store::flag(more)],
    );
}

async fn fetch_messages(dir: &Path, channel: &str, before: Option<&str>) -> Result<Vec<Value>, String> {
    let token = discord_token(dir)?;
    let path = match before {
        Some(before) => format!("/channels/{channel}/messages?limit={PAGE}&before={before}"),
        None => format!("/channels/{channel}/messages?limit={PAGE}"),
    };
    let value = request(Method::GET, &path, &token, None).await?;
    let mut list = match value {
        Value::Array(list) => list,
        _ => return Err("Discord returned an invalid message list".into()),
    };
    list.reverse();
    let mut store = store();
    for message in &list {
        store.learn_user(&message["author"]);
    }
    Ok(list)
}

pub async fn messages(dir: &Path, shared: &Shared, channel: &str) -> Result<(), String> {
    let list = fetch_messages(dir, channel, None).await?;
    let more = list.len() >= PAGE;
    store().messages = Some((channel.to_owned(), list.clone()));
    publish_messages(shared, channel, "replace", &list, more);
    Ok(())
}

pub async fn older(dir: &Path, shared: &Shared, channel: &str, before: &str) -> Result<(), String> {
    let list = fetch_messages(dir, channel, Some(before)).await?;
    let more = list.len() >= PAGE;
    {
        let mut store = store();
        if let Some((open, cached)) = store.messages.as_mut() {
            if open == channel {
                let mut joined = list.clone();
                joined.append(cached);
                *cached = joined;
            }
        }
    }
    publish_messages(shared, channel, "older", &list, more);
    Ok(())
}

pub async fn pins(dir: &Path, shared: &Shared, channel: &str) -> Result<(), String> {
    let token = discord_token(dir)?;
    let list = match request(
        Method::GET,
        &format!("/channels/{channel}/messages/pins?limit={PAGE}"),
        &token,
        None,
    )
    .await
    {
        Ok(value) => value["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| item["message"].clone())
            .collect::<Vec<_>>(),
        Err(_) => request(Method::GET, &format!("/channels/{channel}/pins"), &token, None)
            .await?
            .as_array()
            .cloned()
            .unwrap_or_default(),
    };
    let rows: Vec<Vec<String>> = {
        let store = store();
        list.iter()
            .filter_map(|message| discord_store::message_fields(message, store.me_id(), Some(&store)))
            .collect()
    };
    shared.publish("pins_begin", &[channel.to_owned()]);
    for fields in rows {
        let mut args = vec![channel.to_owned()];
        args.extend(fields);
        shared.publish("pin", &args);
    }
    shared.publish("pins_end", &[channel.to_owned()]);
    Ok(())
}

/// A message this account sent or changed: into the open channel's cache
/// and to the app at once, before the gateway echoes it.
fn upsert_own(shared: &Shared, channel: &str, message: &Value) {
    if message["id"].as_str().is_none() {
        return;
    }
    let fields = {
        let mut store = store();
        if let Some((open, cached)) = store.messages.as_mut() {
            if open == channel {
                match cached.iter_mut().find(|known| known["id"] == message["id"]) {
                    Some(known) => *known = message.clone(),
                    None => cached.push(message.clone()),
                }
            }
        }
        if let Some(id) = message["id"].as_str() {
            let id = discord_store::snowflake(&Value::String(id.to_owned()));
            store.message_created(channel, id, true, false);
        }
        discord_store::message_fields(message, store.me_id(), Some(&store))
    };
    if let Some(fields) = fields {
        let mut args = vec![channel.to_owned()];
        args.extend(fields);
        shared.publish("message_up", &args);
    }
}

fn check_content(content: &str) -> Result<&str, String> {
    let content = content.trim();
    if content.is_empty() {
        return Err("Message is empty".into());
    }
    if content.chars().count() > 2000 {
        return Err("Discord messages can be at most 2000 characters".into());
    }
    Ok(content)
}

fn nonce() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default();
    (millis.saturating_sub(1_420_070_400_000) << 22).to_string()
}

pub async fn send_message(
    dir: &Path,
    shared: &Shared,
    channel: &str,
    content: &str,
    reply_to: Option<&str>,
) -> Result<(), String> {
    let content = check_content(content)?;
    let token = discord_token(dir)?;
    let mut body = json!({"content": content, "nonce": nonce(), "tts": false, "flags": 0});
    if let Some(reply) = reply_to {
        body["message_reference"] = json!({"channel_id": channel, "message_id": reply});
    }
    let value = request(
        Method::POST,
        &format!("/channels/{channel}/messages"),
        &token,
        Some(body),
    )
    .await?;
    upsert_own(shared, channel, &value);
    crate::discord_gateway::publish_unread(shared, channel);
    Ok(())
}

pub async fn edit_message(
    dir: &Path,
    shared: &Shared,
    channel: &str,
    message: &str,
    content: &str,
) -> Result<(), String> {
    let content = check_content(content)?;
    let token = discord_token(dir)?;
    let value = request(
        Method::PATCH,
        &format!("/channels/{channel}/messages/{message}"),
        &token,
        Some(json!({"content": content})),
    )
    .await?;
    upsert_own(shared, channel, &value);
    Ok(())
}

pub async fn delete_message(dir: &Path, shared: &Shared, channel: &str, message: &str) -> Result<(), String> {
    let token = discord_token(dir)?;
    request(
        Method::DELETE,
        &format!("/channels/{channel}/messages/{message}"),
        &token,
        None,
    )
    .await?;
    if let Some((open, cached)) = store().messages.as_mut() {
        if open == channel {
            cached.retain(|known| known["id"].as_str() != Some(message));
        }
    }
    shared.publish("message_del", &[channel.to_owned(), message.to_owned()]);
    Ok(())
}

pub async fn react(
    dir: &Path,
    shared: &Shared,
    channel: &str,
    message: &str,
    emoji: &str,
    add: bool,
) -> Result<(), String> {
    if emoji.is_empty() || emoji.len() > 64 {
        return Err("Invalid reaction".into());
    }
    let token = discord_token(dir)?;
    let encoded: String = url::form_urlencoded::byte_serialize(emoji.as_bytes()).collect();
    let method = if add { Method::PUT } else { Method::DELETE };
    request(
        method,
        &format!("/channels/{channel}/messages/{message}/reactions/{encoded}/@me?location=Message&type=0"),
        &token,
        None,
    )
    .await?;
    if !crate::discord_gateway::ready() {
        let me = store().me_id().to_owned();
        let event = json!({"user_id": me, "emoji": {"id": null, "name": emoji}});
        crate::discord_gateway::change_cached(shared, channel, message, |cached| {
            crate::discord_gateway::apply_reaction(cached, &event, &me, add)
        });
    }
    Ok(())
}

/// Rings everyone in a DM or group DM call who isn't in it yet.
pub async fn ring(dir: &Path, channel: &str) -> Result<(), String> {
    let token = discord_token(dir)?;
    let body = serde_json::json!({ "recipients": null });
    request(Method::POST, &format!("/channels/{channel}/call/ring"), &token, Some(body)).await?;
    Ok(())
}

pub async fn typing(dir: &Path, channel: &str) -> Result<(), String> {
    let token = discord_token(dir)?;
    request(Method::POST, &format!("/channels/{channel}/typing"), &token, None).await?;
    Ok(())
}

pub async fn ack(dir: &Path, shared: &Shared, channel: &str, message: &str) -> Result<(), String> {
    let id = discord_store::snowflake(&Value::String(message.to_owned()));
    {
        let store = store();
        if store.reads.get(channel).is_some_and(|read| read.last >= id && read.mentions == 0) {
            return Ok(());
        }
    }
    let token = discord_token(dir)?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default();
    let days = millis.saturating_sub(1_420_070_400_000) / 86_400_000;
    request(
        Method::POST,
        &format!("/channels/{channel}/messages/{message}/ack"),
        &token,
        Some(json!({"token": null, "last_viewed": days})),
    )
    .await?;
    store().ack(channel, id);
    crate::discord_gateway::publish_unread(shared, channel);
    Ok(())
}

pub async fn open_dm(dir: &Path, shared: &Shared, user: &str) -> Result<(), String> {
    let existing = store()
        .private
        .iter()
        .find(|known| known.kind == 1 && known.recipients.len() == 1 && known.recipients[0] == user)
        .map(|known| known.id.clone());
    let channel = match existing {
        Some(channel) => channel,
        None => {
            let token = discord_token(dir)?;
            let value = request(
                Method::POST,
                "/users/@me/channels",
                &token,
                Some(json!({"recipients": [user]})),
            )
            .await?;
            let mut store = store();
            for recipient in value["recipients"].as_array().into_iter().flatten() {
                store.learn_user(recipient);
            }
            let private = discord_store::private_from(&value)
                .ok_or_else(|| "Discord did not open the conversation".to_owned())?;
            let id = private.id.clone();
            store.private.retain(|known| known.id != id);
            store.private.push(private);
            id
        }
    };
    let lines = store().dm_lines();
    publish_lines(shared, lines);
    shared.publish("dm_open", &[channel]);
    Ok(())
}

pub async fn set_status(dir: &Path, shared: &Shared, status: &str) -> Result<(), String> {
    if !matches!(status, "online" | "idle" | "dnd" | "invisible") {
        return Err("Unknown status".into());
    }
    let line = {
        let mut store = store();
        store.status = status.to_owned();
        crate::discord_gateway::me_line(&store)
    };
    crate::discord_gateway::send(3, crate::discord_gateway::presence(status));
    if let Some(line) = line {
        shared.publish("me", &line);
    }
    // Keeps the choice for other sessions too; older accounts take it here.
    let token = discord_token(dir)?;
    let _ = request(
        Method::PATCH,
        "/users/@me/settings",
        &token,
        Some(json!({"status": status})),
    )
    .await;
    Ok(())
}

pub fn focus(guild: &str, channel: &str) {
    let guild = if guild == "0" { "" } else { guild };
    let channel = if channel == "0" { "" } else { channel };
    let changed = {
        let mut store = store();
        let changed = store.focus.0 != guild;
        store.focus = (guild.to_owned(), channel.to_owned());
        if store.messages.as_ref().is_some_and(|(open, _)| open != channel) {
            store.messages = None;
        }
        changed
    };
    if changed {
        crate::discord_gateway::subscribe(guild);
    }
}

pub async fn answer_friend(dir: &Path, shared: &Shared, user: &str, accept: bool) -> Result<(), String> {
    let token = discord_token(dir)?;
    let context = STANDARD.encode(json!({"location": "Friends"}).to_string());
    let path = format!("/users/@me/relationships/{user}");
    let result = if accept {
        request_with(
            Method::PUT,
            &path,
            &token,
            Some(json!({"confirm_stranger_request": true})),
            &[("X-Context-Properties", context.as_str())],
        )
        .await
    } else {
        request_with(
            Method::DELETE,
            &path,
            &token,
            None,
            &[("X-Context-Properties", context.as_str())],
        )
        .await
    };
    result?;
    if !crate::discord_gateway::ready() {
        let lines = {
            let mut store = store();
            if accept {
                store.relationship(&json!({"id": user, "type": 1}));
            } else {
                store.remove_relationship(user);
            }
            store.friend_lines()
        };
        publish_lines(shared, lines);
    }
    Ok(())
}

/// Signs this login out of Discord and forgets it.
pub async fn logout(dir: &Path, shared: &Shared) -> Result<(), String> {
    if let Ok(token) = discord_token(dir) {
        let _ = request(
            Method::POST,
            "/auth/logout",
            &token,
            Some(json!({"provider": null, "voip_provider": null})),
        )
        .await;
    }
    crate::discord_gateway::stop();
    let _ = fs::remove_file(dir.join("discord-token"));
    shared.publish("gateway", &["offline".into()]);
    shared.publish("auth_status", &["LOGGED OUT".into()]);
    log_msg("auth: logged out");
    Ok(())
}

// ------------------------------------------------------------------ images

const IMAGE_SIZE: u32 = 64;
const IMAGE_BACKGROUND: (u32, u32, u32) = (0x1f, 0x23, 0x31);
/// A decoded picture: width, height and RRGGBB hex.
type Picture = (u32, u32, String);
static IMAGE_CACHE: OnceLock<Mutex<HashMap<String, Picture>>> = OnceLock::new();
static IMAGE_DOWNLOADS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();

fn image_url(kind: &str, id: &str, hash: &str) -> Option<String> {
    let safe = |value: &str| {
        !value.is_empty()
            && value.len() <= 64
            && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    };
    if !safe(id) || !safe(hash) {
        return None;
    }
    match kind {
        "guild" => Some(format!("https://cdn.discordapp.com/icons/{id}/{hash}.png?size={IMAGE_SIZE}")),
        "user" => Some(format!("https://cdn.discordapp.com/avatars/{id}/{hash}.png?size={IMAGE_SIZE}")),
        _ => None,
    }
}

pub async fn image(shared: &Shared, kind: &str, id: &str, hash: &str) -> Result<(), String> {
    let key = format!("{kind}:{id}:{hash}");
    let cached = IMAGE_CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(&key)
        .cloned();
    let (width, height, pixels) = match cached {
        Some(found) => found,
        None => {
            if test_server().is_some() {
                return Ok(());
            }
            let url = image_url(kind, id, hash).ok_or_else(|| "invalid image".to_owned())?;
            let _permit = IMAGE_DOWNLOADS
                .get_or_init(|| tokio::sync::Semaphore::new(6))
                .acquire()
                .await
                .map_err(|_| "image downloads stopped".to_owned())?;
            let bytes = download(&url).await.ok_or_else(|| "image download failed".to_owned())?;
            let decoded = decode_image(&bytes).ok_or_else(|| "image could not be read".to_owned())?;
            let mut cache = IMAGE_CACHE
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if cache.len() > 400 {
                cache.clear();
            }
            cache.insert(key.clone(), decoded.clone());
            decoded
        }
    };
    shared.publish(
        "image",
        &[key, width.to_string(), height.to_string(), pixels],
    );
    Ok(())
}

async fn download(url: &str) -> Option<Vec<u8>> {
    const LIMIT: usize = 512 * 1024;
    let client = http_client().ok()?;
    let response = tokio::time::timeout(Duration::from_secs(12), client.get(url).send())
        .await
        .ok()?
        .ok()?;
    if !response.status().is_success() || response.content_length().is_some_and(|length| length > LIMIT as u64) {
        return None;
    }
    let bytes = tokio::time::timeout(Duration::from_secs(12), response.bytes())
        .await
        .ok()?
        .ok()?;
    (bytes.len() <= LIMIT).then(|| bytes.to_vec())
}

/// A PNG scaled to at most 64x64 with a box filter, as RRGGBB hex over the
/// app's card colour.
fn decode_image(bytes: &[u8]) -> Option<Picture> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    if info.width == 0 || info.height == 0 || info.width > 2048 || info.height > 2048 {
        return None;
    }
    let width = info.width as usize;
    let height = info.height as usize;
    let mut output = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut output).ok()?;
    let source = &output[..frame.buffer_size()];
    let channels = match frame.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
        png::ColorType::Indexed => return None,
    };
    let stride = frame.line_size;
    let scale = (width.max(height) as f32 / IMAGE_SIZE as f32).max(1.0);
    let out_w = ((width as f32 / scale).round() as usize).clamp(1, IMAGE_SIZE as usize);
    let out_h = ((height as f32 / scale).round() as usize).clamp(1, IMAGE_SIZE as usize);
    let mut encoded = String::with_capacity(out_w * out_h * 6);
    for oy in 0..out_h {
        let y0 = oy * height / out_h;
        let y1 = ((oy + 1) * height / out_h).max(y0 + 1);
        for ox in 0..out_w {
            let x0 = ox * width / out_w;
            let x1 = ((ox + 1) * width / out_w).max(x0 + 1);
            let (mut r, mut g, mut b, mut count) = (0u32, 0u32, 0u32, 0u32);
            for y in y0..y1 {
                for x in x0..x1 {
                    let at = y * stride + x * channels;
                    let pixel = &source[at..at + channels];
                    let (pr, pg, pb, alpha) = match channels {
                        4 => (pixel[0], pixel[1], pixel[2], pixel[3]),
                        3 => (pixel[0], pixel[1], pixel[2], 255),
                        2 => (pixel[0], pixel[0], pixel[0], pixel[1]),
                        _ => (pixel[0], pixel[0], pixel[0], 255),
                    };
                    let alpha = alpha as u32;
                    let blend = |channel: u8, back: u32| (channel as u32 * alpha + back * (255 - alpha) + 127) / 255;
                    r += blend(pr, IMAGE_BACKGROUND.0);
                    g += blend(pg, IMAGE_BACKGROUND.1);
                    b += blend(pb, IMAGE_BACKGROUND.2);
                    count += 1;
                }
            }
            encoded.push_str(&format!("{:02x}{:02x}{:02x}", r / count, g / count, b / count));
        }
    }
    Some((out_w as u32, out_h as u32, encoded))
}

// ------------------------------------------------------------------- HTTP

async fn request(method: Method, path: &str, token: &str, body: Option<Value>) -> Result<Value, String> {
    request_with(method, path, token, body, &[]).await
}

async fn request_with(
    method: Method,
    path: &str,
    token: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> Result<Value, String> {
    for attempt in 0..3 {
        let mut builder = http_client()?
            .request(method.clone(), format!("{}{path}", api_base()))
            .timeout(Duration::from_secs(20))
            .header("Authorization", token)
            .header("X-Super-Properties", super_properties())
            .header("X-Discord-Locale", "en-US")
            .header("X-Discord-Timezone", get_timezone())
            .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        if let Some(body) = &body {
            builder = builder.json(body);
        } else if matches!(method, Method::POST | Method::PUT | Method::PATCH) {
            builder = builder.header(header::CONTENT_LENGTH, "0");
        }
        let response = builder
            .send()
            .await
            .map_err(|_| "Could not reach Discord".to_owned())?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let value: Value = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        };
        if status == StatusCode::TOO_MANY_REQUESTS && attempt < 2 {
            let wait = value["retry_after"].as_f64().unwrap_or(1.0).clamp(0.1, 10.0);
            tokio::time::sleep(Duration::from_secs_f64(wait)).await;
            continue;
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err("Discord login expired. Link the account again.".into());
        }
        if !status.is_success() {
            return Err(match value["message"].as_str() {
                Some(message) => format!("Discord: {message}"),
                None => format!("Discord request failed (HTTP {})", status.as_u16()),
            });
        }
        if value.is_null() && !text.trim().is_empty() {
            return Err("Discord returned an unreadable response".into());
        }
        return Ok(value);
    }
    Err("Discord is busy; try again shortly".into())
}
