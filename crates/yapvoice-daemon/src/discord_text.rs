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
    discord_captcha::{Captcha, Page},
    log_msg, notify,
    state::Shared,
};

const API: &str = "https://discord.com/api/v9";
const REMOTE_AUTH: &str = "wss://remote-auth-gateway.discord.gg/?v=2";
const CLIENT_BUILD_NUMBER: u64 = 637268;
const LAUNCH_SIGNATURE_MASK: u128 = 0x0080_1010_0810_0800_2081_0040_0100_0800;
const PAGE_SIZE: usize = 25;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

static TLS: OnceLock<Arc<ClientConfig>> = OnceLock::new();
static HTTP: OnceLock<Result<Client, String>> = OnceLock::new();
static LAST_MESSAGE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
static ACTIVE_CHANNEL: OnceLock<Mutex<Option<(PathBuf, String)>>> = OnceLock::new();
static NOTIFIER_STARTED: AtomicBool = AtomicBool::new(false);
static AUTH_BUSY: AtomicBool = AtomicBool::new(false);
static CLIENT_LAUNCH_ID: OnceLock<String> = OnceLock::new();
static LAUNCH_SIGNATURE: OnceLock<String> = OnceLock::new();
static HEARTBEAT_SESSION: Mutex<Option<(std::time::Instant, String)>> = Mutex::new(None);

fn firefox_version() -> u64 {
    const FIRST: u64 = 155;
    const RELEASED: u64 = 1_788_220_800;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(RELEASED);
    FIRST + now.saturating_sub(RELEASED) / 86_400 / 14 - 1
}

fn user_agent() -> &'static str {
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
    if LEARNED_BUILD.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(resp) = client.get("https://discord.com/app").send().await {
        if let Ok(text) = resp.text().await {
            const KEY: &[u8] = br#""BUILD_NUMBER":""#;
            if let Some(at) = text.as_bytes().windows(KEY.len()).position(|w| w == KEY) {
                let digits = &text.as_bytes()[at + KEY.len()..];
                let end = digits.iter().position(|b| !b.is_ascii_digit()).unwrap_or(digits.len());
                if let Ok(num) = std::str::from_utf8(&digits[..end]).unwrap_or("").parse::<u64>() {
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

struct AuthGuard;

impl Drop for AuthGuard {
    fn drop(&mut self) {
        AUTH_BUSY.store(false, Ordering::SeqCst);
    }
}

#[allow(deprecated)]
fn tls_config() -> Result<Arc<ClientConfig>, String> {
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

fn http_client() -> Result<Client, String> {
    HTTP.get_or_init(|| {
        reqwest::Client::builder()
            .https_only(true)
            .user_agent(user_agent())
            .connect_timeout(Duration::from_secs(15))
            .cookie_store(true)
            .use_preconfigured_tls(tls_config()?.as_ref().clone())
            .build()
            .map_err(|_| "HTTPS client initialization failed".to_owned())
    })
    .clone()
}

fn discord_token(dir: &Path) -> Result<String, String> {
    let token = fs::read_to_string(dir.join("discord-token")).map_err(|_| {
        "Discord is not linked yet. Select ADD SERVER and scan the QR code.".to_owned()
    })?;
    let token = token.trim().to_owned();
    if token.is_empty() || token.chars().any(char::is_whitespace) {
        return Err("Stored Discord login is invalid. Link the account again.".into());
    }
    Ok(token)
}

fn super_properties() -> String {
    STANDARD.encode(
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
        .to_string(),
    )
}

fn publish(shared: &Shared, verb: &str, args: &[String]) {
    shared.publish(verb, args);
}

fn publish_qr(shared: &Shared, url: &str) -> Result<(), String> {
    let qr = QrCode::new(url.as_bytes()).map_err(|_| "Could not create QR code".to_owned())?;
    let width = qr.width();
    let bits: String = qr
        .to_colors()
        .iter()
        .map(|color| if *color == QrColor::Dark { '1' } else { '0' })
        .collect();
    publish(shared, "auth_qr", &[width.to_string(), bits]);
    log_msg(&format!("auth QR published ({width}): {url}"));
    Ok(())
}

fn encrypted_bytes(key: &RsaPrivateKey, value: &Value) -> Result<Vec<u8>, String> {
    let encoded = value
        .as_str()
        .ok_or_else(|| "Discord login did not include encrypted data".to_owned())?;
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| "Discord login sent invalid encrypted data".to_owned())?;
    key.decrypt(Oaep::new::<Sha256>(), &bytes)
        .map_err(|_| "Could not decrypt Discord login data".to_owned())
}

fn save_token(dir: &Path, token: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|_| "Could not create Yapfast data directory".to_owned())?;
    let path = dir.join("discord-token");
    let temporary = dir.join("discord-token.tmp");
    fs::write(&temporary, format!("{token}\n"))
        .map_err(|_| "Could not save Discord login".to_owned())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))
            .map_err(|_| "Could not protect Discord login file".to_owned())?;
    }
    fs::rename(&temporary, &path).map_err(|_| "Could not install Discord login file".to_owned())
}

pub async fn link(shared: Arc<Shared>, dir: PathBuf) -> Result<(), String> {
    if AUTH_BUSY.swap(true, Ordering::SeqCst) {
        log_msg("auth: link already in progress, ignoring duplicate");
        return Ok(());
    }
    let _guard = AuthGuard;
    log_msg("auth: starting Discord QR link");
    publish(&shared, "auth_status", &["CONNECTING".into()]);
    let client = http_client().map_err(|e| e.to_string())?;
    learn_build_number(&client).await;
    let key = tokio::task::spawn_blocking(|| RsaPrivateKey::new(&mut OsRng, 2048))
        .await
        .map_err(|_| "Could not create Discord login key".to_owned())?
        .map_err(|_| "Could not create Discord login key".to_owned())?;
    let public = key
        .to_public_key()
        .to_public_key_der()
        .map_err(|_| "Could not encode Discord login key".to_owned())?;
    let mut request = REMOTE_AUTH
        .into_client_request()
        .map_err(|_| "Could not prepare Discord login connection".to_owned())?;
    request.headers_mut().insert(
        header::USER_AGENT,
        HeaderValue::from_str(user_agent())
            .map_err(|_| "Could not prepare Discord login connection".to_owned())?,
    );
    request.headers_mut().insert(
        header::ORIGIN,
        HeaderValue::from_static("https://discord.com"),
    );
    let connector = Connector::Rustls(tls_config()?);
    let (mut socket, _) = connect_async_tls_with_config(request, None, false, Some(connector))
        .await
        .map_err(|_| "Could not connect to Discord login service".to_owned())?;
    let mut heartbeat = tokio::time::interval(Duration::from_secs(40));
    heartbeat.tick().await;

    loop {
        let next = tokio::select! {
            _ = heartbeat.tick() => {
                socket.send(Message::Text(json!({"op": "heartbeat"}).to_string().into()))
                    .await.map_err(|_| "Discord login connection ended".to_owned())?;
                continue;
            }
            message = socket.next() => message,
        };
        let text = match next {
            Some(Ok(Message::Text(text))) => text.to_string(),
            Some(Ok(Message::Close(_))) | None => return Err("Discord QR code expired".into()),
            Some(Ok(_)) => continue,
            Some(Err(_)) => return Err("Discord login connection ended".into()),
        };
        let message: Value = serde_json::from_str(&text)
            .map_err(|_| "Discord sent an unreadable login response".to_owned())?;
        match message["op"].as_str().unwrap_or_default() {
            "hello" => {
                if let Some(interval) = message["heartbeat_interval"].as_u64() {
                    let interval = Duration::from_millis(interval.max(1000));
                    heartbeat = tokio::time::interval(interval);
                    heartbeat.tick().await;
                }
                let init = json!({
                    "op": "init",
                    "encoded_public_key": STANDARD.encode(public.as_bytes())
                });
                socket
                    .send(Message::Text(init.to_string().into()))
                    .await
                    .map_err(|_| "Discord login connection ended".to_owned())?;
            }
            "nonce_proof" => {
                let nonce = encrypted_bytes(&key, &message["encrypted_nonce"])?;
                let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(&nonce));
                let response = json!({"op": "nonce_proof", "proof": proof});
                socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .map_err(|_| "Discord login connection ended".to_owned())?;
            }
            "pending_remote_init" => {
                let fingerprint = message["fingerprint"]
                    .as_str()
                    .ok_or_else(|| "Discord did not provide a QR code".to_owned())?;
                let url = format!("https://discord.com/ra/{fingerprint}");
                publish_qr(&shared, &url)?;
                publish(&shared, "auth_status", &["SCAN WITH DISCORD MOBILE".into()]);
                notify("Yapfast", "Scan the QR code to link Discord");
            }
            "pending_ticket" => {
                let payload = encrypted_bytes(&key, &message["encrypted_user_payload"])?;
                let identity = String::from_utf8_lossy(&payload);
                let name = identity.split(':').nth(3).unwrap_or("Discord user");
                log_msg(&format!("auth: scanned by {name}"));
                publish(&shared, "auth_status", &[format!("SCANNED {name}")]);
            }
            "pending_login" => {
                let ticket = message["ticket"]
                    .as_str()
                    .ok_or_else(|| "Discord did not provide a login ticket".to_owned())?;
                log_msg("auth: trading login ticket");
                let encrypted = solve_login(ticket, &shared, &mut socket, &mut heartbeat).await?;
                log_msg("auth: login token received");
                let token = String::from_utf8(encrypted_bytes(&key, &Value::String(encrypted))?)
                    .map_err(|_| "Discord returned an invalid login".to_owned())?;
                if token.is_empty() || token.chars().any(char::is_whitespace) {
                    return Err("Discord returned an invalid login".into());
                }
                let _ = socket.close(None).await;
                save_token(&dir, &token)?;
                start_notification_poller(shared.clone());
                publish(&shared, "auth_qr", &["0".into(), String::new()]);
                publish(&shared, "auth_status", &["LINKED".into()]);
                notify("Yapfast", "Discord account linked");
                return Ok(());
            }
            "pending_finish" => {
                let token = String::from_utf8(encrypted_bytes(&key, &message["encrypted_token"])?)
                    .map_err(|_| "Discord returned an invalid login".to_owned())?;
                let _ = socket.close(None).await;
                save_token(&dir, &token)?;
                start_notification_poller(shared.clone());
                publish(&shared, "auth_qr", &["0".into(), String::new()]);
                publish(&shared, "auth_status", &["LINKED".into()]);
                notify("Yapfast", "Discord account linked");
                return Ok(());
            }
            "cancel" => return Err("Discord login was cancelled".into()),
            _ => {}
        }
    }
}

pub(crate) fn start_notification_poller(shared: Arc<Shared>) {
    if NOTIFIER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.tick().await;
        loop {
            interval.tick().await;
            let active = ACTIVE_CHANNEL
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone();
            if let Some((dir, channel)) = active {
                let _ = messages(&dir, &shared, &channel).await;
            }
        }
    });
}

enum LoginError {
    Captcha(Captcha),
    Failed(String),
}

async fn solve_login(
    ticket: &str,
    shared: &Shared,
    socket: &mut Socket,
    heartbeat: &mut tokio::time::Interval,
) -> Result<String, String> {
    const TRIES: usize = 10;
    let mut ticket = ticket.to_owned();
    let mut solved: Option<(Captcha, String)> = None;
    for tries in 0..=TRIES {
        if solved.is_some() {
            if let Some(encrypted) =
                pending_finish(socket, &mut ticket, Duration::from_secs(2)).await?
            {
                return Ok(encrypted);
            }
        }
        let answer = solved
            .as_ref()
            .map(|(captcha, solution)| (captcha, solution.as_str()));
        match remote_auth_login(&ticket, answer).await {
            Ok(token) => return Ok(token),
            Err(LoginError::Failed(message)) => {
                if solved.is_some() && message.contains("HTTP 404") {
                    if let Some(encrypted) =
                        pending_finish(socket, &mut ticket, Duration::from_secs(10)).await?
                    {
                        return Ok(encrypted);
                    }
                }
                return Err(message);
            }
            Err(LoginError::Captcha(captcha)) => {
                if tries == TRIES {
                    return Err("Discord did not accept the captcha. Try again.".into());
                }
                let page = Page::serve(&captcha).await?;
                log_msg(&format!("auth: captcha page at {}", page.url));
                publish_qr(shared, &page.url)?;
                publish(shared, "auth_status", &["SOLVE CAPTCHA ON PHONE".into()]);
                notify("Yapfast", "Solve the Discord captcha on your phone");
                let solution = page.solution();
                tokio::pin!(solution);
                let solution = loop {
                    tokio::select! {
                        solution = &mut solution => break solution?,
                        _ = heartbeat.tick() => {
                            socket
                                .send(Message::Text(json!({"op": "heartbeat"}).to_string().into()))
                                .await
                                .map_err(|_| "Discord login connection ended".to_owned())?;
                        }
                        message = socket.next() => match message {
                            Some(Ok(Message::Text(text))) => {
                                let value: Value =
                                    serde_json::from_str(&text).unwrap_or(Value::Null);
                                let op = value["op"].as_str().unwrap_or_default();
                                log_msg(&format!("auth: gateway op {op} during captcha"));
                                match op {
                                    "pending_finish" => {
                                        let encrypted = value["encrypted_token"]
                                            .as_str()
                                            .ok_or_else(|| {
                                                "Discord returned an invalid login".to_owned()
                                            })?;
                                        return Ok(encrypted.to_owned());
                                    }
                                    "pending_login" => {
                                        if let Some(next) = value["ticket"].as_str() {
                                            log_msg("auth: Discord issued a new login ticket");
                                            ticket = next.to_owned();
                                        }
                                    }
                                    "cancel" => return Err("Discord login was cancelled".into()),
                                    _ => {}
                                }
                            }
                            Some(Ok(Message::Close(_))) | None => {
                                return Err("Discord QR code expired".into());
                            }
                            Some(Err(_)) => {
                                return Err("Discord login connection ended".into());
                            }
                            _ => {}
                        },
                    }
                };
                log_msg(&format!(
                    "auth: captcha solution received ({} chars)",
                    solution.len()
                ));
                publish(shared, "auth_qr", &["0".into(), String::new()]);
                publish(shared, "auth_status", &["CHECKING CAPTCHA".into()]);
                solved = Some((captcha, solution));
            }
        }
    }
    unreachable!("the last captcha returns")
}

async fn pending_finish(
    socket: &mut Socket,
    ticket: &mut String,
    wait: Duration,
) -> Result<Option<String>, String> {
    let deadline = tokio::time::sleep(wait);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => return Ok(None),
            message = socket.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                    let op = value["op"].as_str().unwrap_or_default();
                    log_msg(&format!("auth: gateway op {op} while finishing login"));
                    match op {
                        "pending_finish" => {
                            let encrypted = value["encrypted_token"]
                                .as_str()
                                .ok_or_else(|| "Discord returned an invalid login".to_owned())?;
                            return Ok(Some(encrypted.to_owned()));
                        }
                        "pending_login" => {
                            if let Some(next) = value["ticket"].as_str() {
                                log_msg("auth: Discord issued a new login ticket");
                                *ticket = next.to_owned();
                            }
                        }
                        "cancel" => return Err("Discord login was cancelled".into()),
                        _ => {}
                    }
                }
                Some(Ok(Message::Close(_))) | None => {
                    log_msg("auth: Discord closed the login connection");
                    return Ok(None);
                }
                Some(Err(_)) => {
                    log_msg("auth: Discord login connection dropped");
                    return Ok(None);
                }
                _ => {}
            },
        }
    }
}

async fn remote_auth_login(
    ticket: &str,
    solved: Option<(&Captcha, &str)>,
) -> Result<String, LoginError> {
    let client = http_client().map_err(LoginError::Failed)?;
    let body = json!({"ticket": ticket});
    let mut request = client
        .post(format!("{API}/users/@me/remote-auth/login"))
        .header("X-Super-Properties", super_properties())
        .header("X-Discord-Locale", "en-US")
        .header("X-Discord-Timezone", get_timezone())
        .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .header(header::ORIGIN, "https://discord.com")
        .json(&body);
    if let Some((captcha, solution)) = solved {
        for (name, value) in captcha.headers(solution) {
            request = request.header(name, value);
        }
    }
    let response = request
        .send()
        .await
        .map_err(|_| LoginError::Failed("Could not exchange Discord login ticket".to_owned()))?;
    let status = response.status();
    let cookies = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .count();
    let text = response.text().await.unwrap_or_default();
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    log_msg(&format!(
        "auth: login POST returned HTTP {} ({cookies} cookies)",
        status.as_u16()
    ));
    if !status.is_success() {
        if let Some(captcha) = Captcha::from_body(&value) {
            log_msg(&format!(
                "auth: Discord asked for hCaptcha (rqdata={}, rqtoken={}, session={})",
                captcha.rqdata.is_some(),
                captcha.rqtoken.is_some(),
                captcha.session_id.is_some()
            ));
            return Err(LoginError::Captcha(captcha));
        }
        let message = value["message"]
            .as_str()
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| {
                if text.is_empty() {
                    "no details"
                } else {
                    text.as_str()
                }
            });
        return Err(LoginError::Failed(format!(
            "Discord login was refused: {message} (HTTP {})",
            status.as_u16()
        )));
    }
    value["encrypted_token"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| LoginError::Failed("Discord did not return a login token".to_owned()))
}

pub async fn guilds(dir: &Path, shared: &Shared) -> Result<(), String> {
    let token = discord_token(dir)?;
    let value = request(
        Method::GET,
        "/users/@me/guilds?with_counts=true",
        &token,
        None,
    )
    .await?;
    let list = value
        .as_array()
        .ok_or_else(|| "Discord returned an invalid server list".to_owned())?;
    publish(shared, "guilds_begin", &[]);
    for guild in list {
        let (Some(id), Some(name)) = (guild["id"].as_str(), guild["name"].as_str()) else {
            continue;
        };
        publish(shared, "guild", &[id.to_owned(), name.to_owned()]);
    }
    publish(shared, "guilds_end", &[]);
    Ok(())
}

pub async fn channels(dir: &Path, shared: &Shared, guild: &str) -> Result<(), String> {
    let token = discord_token(dir)?;
    let value = request(
        Method::GET,
        &format!("/guilds/{guild}/channels"),
        &token,
        None,
    )
    .await?;
    let list = value
        .as_array()
        .ok_or_else(|| "Discord returned an invalid channel list".to_owned())?;
    publish(shared, "channels_begin", &[guild.to_owned()]);
    for channel in list {
        let (Some(id), Some(name)) = (channel["id"].as_str(), channel["name"].as_str()) else {
            continue;
        };
        let kind = channel["type"].as_i64().unwrap_or(-1);
        if !matches!(kind, 0 | 2 | 5 | 13 | 15 | 16) {
            continue;
        }
        let voice = matches!(kind, 2 | 13);
        publish(
            shared,
            "channel",
            &[
                id.to_owned(),
                name.to_owned(),
                if voice { "voice" } else { "text" }.to_owned(),
            ],
        );
    }
    publish(shared, "channels_end", &[]);
    Ok(())
}

pub async fn messages(dir: &Path, shared: &Shared, channel: &str) -> Result<(), String> {
    *ACTIVE_CHANNEL
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) =
        Some((dir.to_path_buf(), channel.to_owned()));
    let token = discord_token(dir)?;
    let value = request(
        Method::GET,
        &format!("/channels/{channel}/messages?limit={PAGE_SIZE}"),
        &token,
        None,
    )
    .await?;
    let mut list = value
        .as_array()
        .cloned()
        .ok_or_else(|| "Discord returned an invalid message list".to_owned())?;
    list.reverse();
    publish(shared, "messages_begin", &[channel.to_owned()]);
    let mut latest = None;
    let mut latest_author = None;
    for message in list {
        let (Some(id), Some(content)) = (message["id"].as_str(), message["content"].as_str())
        else {
            continue;
        };
        let author = message["author"]["global_name"]
            .as_str()
            .or_else(|| message["author"]["username"].as_str())
            .unwrap_or("UNKNOWN");
        let timestamp = message["timestamp"].as_str().unwrap_or("");
        publish(
            shared,
            "message",
            &[
                id.to_owned(),
                author.to_owned(),
                timestamp.to_owned(),
                content.to_owned(),
            ],
        );
        latest = Some(id.to_owned());
        latest_author = Some(author.to_owned());
    }
    publish(shared, "messages_end", &[]);
    if let (Some(id), Some(author)) = (latest, latest_author) {
        let previous = LAST_MESSAGE
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get(channel)
            .cloned();
        if previous.as_ref().is_some_and(|previous| previous != &id) {
            notify("Yapfast message", &format!("New message from {author}"));
        }
        remember_message(channel, &id);
    }
    Ok(())
}

pub async fn send_message(
    dir: &Path,
    shared: &Shared,
    channel: &str,
    content: &str,
) -> Result<(), String> {
    let content = content.trim();
    if content.is_empty() {
        return Err("Message is empty".into());
    }
    if content.len() > 2000 {
        return Err("Discord messages can be at most 2000 bytes".into());
    }
    let token = discord_token(dir)?;
    let value = request(
        Method::POST,
        &format!("/channels/{channel}/messages"),
        &token,
        Some(json!({"content": content})),
    )
    .await?;
    if let (Some(id), Some(author), Some(body)) = (
        value["id"].as_str(),
        value["author"]["username"].as_str(),
        value["content"].as_str(),
    ) {
        remember_message(channel, id);
        publish(
            shared,
            "message",
            &[
                id.to_owned(),
                author.to_owned(),
                value["timestamp"].as_str().unwrap_or("").to_owned(),
                body.to_owned(),
            ],
        );
    }
    Ok(())
}

fn remember_message(channel: &str, message: &str) {
    LAST_MESSAGE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .insert(channel.to_owned(), message.to_owned());
}

async fn request(
    method: Method,
    path: &str,
    token: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let mut builder = http_client()?
        .request(method, format!("{API}{path}"))
        .header("Authorization", token)
        .header("X-Super-Properties", super_properties())
        .header("X-Discord-Locale", "en-US")
        .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9");
    if let Some(body) = body {
        builder = builder.json(&body);
    }
    let response = builder
        .send()
        .await
        .map_err(|_| "Could not reach Discord".to_owned())?;
    let status = response.status();
    let value: Value = response
        .json()
        .await
        .map_err(|_| "Discord returned an unreadable response".to_owned())?;
    if status == StatusCode::UNAUTHORIZED {
        return Err("Discord login expired. Link the account again.".into());
    }
    if !status.is_success() {
        return Err(format!("Discord request failed (HTTP {})", status.as_u16()));
    }
    Ok(value)
}
