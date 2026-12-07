use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};
use yapvoice_proto::{parse, parse_flag, unescape, Line, MAX_LINE, PROTOCOL_VERSION};

use crate::{
    config::Config,
    log_msg,
    state::{CallState, Shared},
    voice::{from_env, VoiceBackend, VoiceEvent},
};

/// Apps connected now, for choosing between in-app and console notices.
static APPS: AtomicUsize = AtomicUsize::new(0);

#[allow(dead_code)]
pub fn app_connected() -> bool {
    APPS.load(Ordering::SeqCst) > 0
}

/// Commands the Discord text backend answers.
const TEXT_VERBS: &[&str] = &[
    "me", "guilds", "dms", "friends", "channels", "history", "older", "pins", "message", "edit",
    "delete", "react", "typing", "ack", "open_dm", "set_status", "focus", "friend_accept",
    "logout", "image",
];

pub struct Server {
    pub shared: Arc<Shared>,
    pub config: Arc<Config>,
    pub backend: Arc<Mutex<Box<dyn VoiceBackend>>>,
    pub events: std::sync::mpsc::Sender<VoiceEvent>,
    pub clients: Arc<AtomicUsize>,
}

impl Server {
    pub fn new(
        shared: Arc<Shared>,
        config: Arc<Config>,
        events: std::sync::mpsc::Sender<VoiceEvent>,
    ) -> Self {
        let backend = Arc::new(Mutex::new(from_env(&config.dir)));
        Self {
            shared,
            config,
            backend,
            events,
            clients: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub async fn serve(self, listener: TcpListener) {
        loop {
            let (stream, peer) = match listener.accept().await {
                Ok(pair) => pair,
                Err(error) => {
                    log_msg(&format!("accept failed: {error}"));
                    continue;
                }
            };
            let state = self.shared.clone();
            let config = self.config.clone();
            let backend = self.backend.clone();
            let events = self.events.clone();
            let clients = self.clients.clone();
            tokio::spawn(async move {
                if let Err(error) = handle(
                    stream,
                    peer.to_string(),
                    state,
                    config,
                    backend,
                    events,
                    clients,
                )
                .await
                {
                    log_msg(&format!("client {peer} ended: {error}"));
                }
            });
        }
    }
}

async fn handle(
    stream: tokio::net::TcpStream,
    peer: String,
    shared: Arc<Shared>,
    config: Arc<Config>,
    backend: Arc<Mutex<Box<dyn VoiceBackend>>>,
    events: std::sync::mpsc::Sender<VoiceEvent>,
    clients: Arc<AtomicUsize>,
) -> Result<(), String> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();

    let hello = match timeout(Duration::from_secs(10), lines.next_line()).await {
        Ok(Ok(Some(line))) => line,
        Ok(Ok(None)) => return Ok(()),
        Ok(Err(error)) => return Err(error.to_string()),
        Err(_) => return Err("hello timeout".into()),
    };
    let parsed = parse(&hello).ok_or("malformed hello")?;
    let mut args = parsed.args.into_iter();
    let version = args.next().and_then(|v| v.parse::<u32>().ok());
    let token = args.next().unwrap_or_default();
    let client = args.next().unwrap_or_default();
    let refusal = if parsed.verb != "hello" || token != config.token {
        Some(("auth", "bad hello".to_owned()))
    } else if version != Some(PROTOCOL_VERSION) {
        Some((
            "version",
            format!("daemon speaks protocol {PROTOCOL_VERSION}; update the app and the daemon together"),
        ))
    } else {
        None
    };
    if let Some((code, message)) = refusal {
        let _ = writer
            .write_all(Line::error(parsed.seq, code, &message).as_bytes())
            .await;
        let _ = writer.write_all(b"\n").await;
        return Err("authentication failed".into());
    }
    log_msg(&format!("client {peer} ({client}) authenticated"));
    let _ = writer
        .write_all(
            format!(
                "S {} ok {} {}\n",
                parsed.seq,
                env!("CARGO_PKG_VERSION"),
                std::process::id()
            )
            .as_bytes(),
        )
        .await;
    for line in shared.snapshot() {
        let _ = writer.write_all(format!("{line}\n").as_bytes()).await;
    }
    #[cfg(feature = "discord-text")]
    if crate::discord_text::has_saved_token(&config.dir) {
        let line = Line::event("auth_status", &["LINKED".into()]);
        let _ = writer.write_all(format!("{line}\n").as_bytes()).await;
    }
    let _ = writer.flush().await;

    clients.fetch_add(1, Ordering::SeqCst);
    APPS.fetch_add(1, Ordering::SeqCst);
    let mut subscription = shared.subscribe();

    let result = loop {
        tokio::select! {
            incoming = lines.next_line() => {
                match incoming {
                    Ok(Some(line)) => {
                        if line.len() > MAX_LINE {
                            break Err("line too long".into());
                        }
                        let Some(command) = parse(&line) else { continue };
                        for reply in run(shared.clone(), &config, &backend, &events, command) {
                            if writer.write_all(format!("{reply}\n").as_bytes()).await.is_err() {
                                break;
                            }
                        }
                        let _ = writer.flush().await;
                    }
                    Ok(None) => break Ok(()),
                    Err(error) => break Err(error.to_string()),
                }
            }
            event = subscription.recv() => {
                match event {
                    Ok(line) => {
                        if writer.write_all(format!("{line}\n").as_bytes()).await.is_err() {
                            break Ok(());
                        }
                        let _ = writer.flush().await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break Ok(()),
                }
            }
        }
    };

    APPS.fetch_sub(1, Ordering::SeqCst);
    let remaining = clients.fetch_sub(1, Ordering::SeqCst) - 1;
    if remaining == 0 && !config.keep_call_without_app {
        if let Ok(mut backend) = backend.lock() {
            let _ = backend.leave();
        }
        shared.set(CallState::Idle);
    }
    if let Err(error) = &result {
        log_msg(&format!("client {peer}: {error}"));
    }
    result
}

#[cfg(feature = "discord-text")]
fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 20 && value.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(feature = "discord-text")]
fn auth_cancelled(shared: &Shared) {
    shared.publish("auth_qr", &["0".into(), String::new()]);
    shared.publish("auth_url", &[String::new()]);
    shared.publish("auth_status", &["CANCELLED".into()]);
}

fn run(
    shared: Arc<Shared>,
    config: &Config,
    backend: &Arc<Mutex<Box<dyn VoiceBackend>>>,
    events: &std::sync::mpsc::Sender<VoiceEvent>,
    command: Line,
) -> Vec<String> {
    let seq = command.seq;
    if TEXT_VERBS.contains(&command.verb.as_str()) {
        #[cfg(feature = "discord-text")]
        return text_command(&shared, config, command);
        #[cfg(not(feature = "discord-text"))]
        return vec![Line::error(seq, "unsupported", "Discord backend is not enabled")];
    }
    match command.verb.as_str() {
        #[cfg(feature = "discord-text")]
        "auth_start" => {
            let shared = shared.clone();
            let dir = config.dir.clone();
            tokio::spawn(async move {
                match crate::discord_text::link(shared.clone(), dir).await {
                    Ok(()) => crate::log_msg("auth: link completed"),
                    Err(error) if error == "Discord login was cancelled" => {
                        crate::log_msg("auth: QR login cancelled");
                        auth_cancelled(&shared);
                    }
                    Err(error) => {
                        crate::log_msg(&format!("auth: link failed: {error}"));
                        crate::notify("Yapfast Discord", &error);
                        shared.publish("auth_error", &[error]);
                    }
                }
            });
            vec![Line::reply(seq, true)]
        }
        #[cfg(feature = "discord-text")]
        "auth_token" => {
            let Some(token) = command.args.first().map(|value| unescape(value)) else {
                return vec![Line::error(seq, "argument", "Discord token is required")];
            };
            let shared = shared.clone();
            let dir = config.dir.clone();
            tokio::spawn(async move {
                match crate::discord_text::link_token(shared.clone(), dir, token).await {
                    Ok(()) => crate::log_msg("auth: token login completed"),
                    Err(error) if error == "Discord login was cancelled" => {
                        crate::log_msg("auth: token login cancelled");
                        auth_cancelled(&shared);
                    }
                    Err(error) => {
                        crate::log_msg(&format!("auth: token login failed: {error}"));
                        crate::notify("Yapfast Discord", &error);
                        shared.publish("auth_error", &[error]);
                    }
                }
            });
            vec![Line::reply(seq, true)]
        }
        #[cfg(not(feature = "discord-text"))]
        "auth_token" => vec![Line::error(
            seq,
            "unsupported",
            "Discord backend is not enabled",
        )],
        #[cfg(feature = "discord-text")]
        "auth_token_page" => {
            let shared = shared.clone();
            let dir = config.dir.clone();
            tokio::spawn(async move {
                match crate::discord_text::link_token_page(shared.clone(), dir).await {
                    Ok(()) => crate::log_msg("auth: token page login completed"),
                    Err(error) if error == "Discord login was cancelled" => {
                        crate::log_msg("auth: token page login cancelled");
                        auth_cancelled(&shared);
                    }
                    Err(error) => {
                        crate::log_msg(&format!("auth: token page login failed: {error}"));
                        crate::notify("Yapfast Discord", &error);
                        shared.publish("auth_error", &[error]);
                    }
                }
            });
            vec![Line::reply(seq, true)]
        }
        #[cfg(not(feature = "discord-text"))]
        "auth_token_page" => vec![Line::error(
            seq,
            "unsupported",
            "Discord backend is not enabled",
        )],
        #[cfg(feature = "discord-text")]
        "auth_password" => {
            let (Some(login), Some(password)) = (
                command.args.first().map(|value| unescape(value)),
                command.args.get(1).map(|value| unescape(value)),
            ) else {
                return vec![Line::error(seq, "argument", "e-mail and password are required")];
            };
            let shared = shared.clone();
            let dir = config.dir.clone();
            tokio::spawn(async move {
                match crate::discord_text::link_password(shared.clone(), dir, login, password).await {
                    Ok(()) => crate::log_msg("auth: password login completed"),
                    Err(error) if error == "Discord login was cancelled" => {
                        crate::log_msg("auth: password login cancelled");
                        auth_cancelled(&shared);
                    }
                    Err(error) => {
                        crate::log_msg(&format!("auth: password login failed: {error}"));
                        crate::notify("Yapfast Discord", &error);
                        shared.publish("auth_error", &[error]);
                    }
                }
            });
            vec![Line::reply(seq, true)]
        }
        #[cfg(feature = "discord-text")]
        "auth_mfa" => {
            let Some(code) = command.args.first().map(|value| unescape(value)) else {
                return vec![Line::error(seq, "argument", "a code is required")];
            };
            if crate::discord_text::submit_mfa(code) {
                vec![Line::reply(seq, true)]
            } else {
                vec![Line::error(seq, "auth", "no login is waiting for a code")]
            }
        }
        #[cfg(feature = "discord-text")]
        "auth_cancel" => {
            if !crate::discord_text::cancel_login() {
                auth_cancelled(&shared);
            }
            vec![Line::reply(seq, true)]
        }
        #[cfg(not(feature = "discord-text"))]
        "auth_start" => vec![Line::error(
            seq,
            "unsupported",
            "Discord backend is not enabled",
        )],
        "status" => shared.snapshot(),
        "ping" => vec![format!(
            "S {seq} ok {}",
            command.args.first().map(String::as_str).unwrap_or("0")
        )],
        "join" => {
            let mut guild = command
                .args
                .first()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let mut channel = command
                .args
                .get(1)
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let mut name = command.args.get(2).map(|v| unescape(v)).unwrap_or_default();
            if channel == 0 {
                let (last_guild, last_channel) = config.last_channel_public();
                guild = last_guild;
                channel = last_channel;
            }
            // A call in a direct message has no server: guild is 0 there.
            if channel == 0 {
                return vec![Line::error(seq, "no_channel", "no channel to join")];
            }
            if name.is_empty() {
                name = format!("CHANNEL {channel}");
            }
            shared.set_call(guild, channel, &name);
            let joined = match backend.lock() {
                Ok(mut backend) => backend.join(guild, channel, events.clone()),
                Err(_) => Err("voice backend poisoned".into()),
            };
            match joined {
                Ok(()) => {
                    config.save_last_channel(guild, channel);
                    log_msg(&format!("joined guild {guild} channel {channel}"));
                    vec![Line::reply(seq, true)]
                }
                Err(error) => {
                    shared.set(CallState::Idle);
                    vec![Line::error(seq, "join", &error)]
                }
            }
        }
        "leave" => {
            let left = match backend.lock() {
                Ok(mut backend) => backend.leave(),
                Err(_) => Err("voice backend poisoned".into()),
            };
            shared.set(CallState::Idle);
            let _ = events.send(VoiceEvent::State(CallState::Idle));
            match left {
                Ok(()) => {
                    log_msg("left the call");
                    vec![Line::reply(seq, true)]
                }
                Err(error) => vec![Line::error(seq, "leave", &error)],
            }
        }
        "mute" => {
            let muted = parse_flag(command.args.first().map(String::as_str).unwrap_or("0"));
            if let Ok(mut backend) = backend.lock() {
                let _ = backend.set_muted(muted);
            }
            shared.set_muted(muted);
            vec![Line::reply(seq, true)]
        }
        "deafen" => {
            let deafened = parse_flag(command.args.first().map(String::as_str).unwrap_or("0"));
            if let Ok(mut backend) = backend.lock() {
                let _ = backend.set_deafened(deafened);
            }
            shared.set_deafened(deafened);
            vec![Line::reply(seq, true)]
        }
        "volume" => {
            let user_id = command
                .args
                .first()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let volume = command
                .args
                .get(1)
                .and_then(|v| v.parse().ok())
                .unwrap_or(100);
            let volume = volume.clamp(0, 200);
            if let Ok(mut backend) = backend.lock() {
                let _ = backend.set_volume(user_id, volume);
            }
            shared.set_volume(user_id, volume);
            vec![Line::reply(seq, true)]
        }
        "whoami" => vec![Line::reply(seq, true)],
        // A newer daemon takes the port over: answer, then end this process.
        "quit" => {
            log_msg("quitting: a newer daemon asked for the port");
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                std::process::exit(0);
            });
            vec![Line::reply(seq, true)]
        }
        other => vec![Line::error(
            seq,
            "unknown",
            &format!("unknown verb {other}"),
        )],
    }
}

/// Starts a Discord request in the background; its answer comes as events,
/// and a failure as `text_error`.
#[cfg(feature = "discord-text")]
fn spawn_text<F>(shared: &Arc<Shared>, task: F)
where
    F: std::future::Future<Output = Result<(), String>> + Send + 'static,
{
    let shared = shared.clone();
    tokio::spawn(async move {
        if let Err(error) = task.await {
            log_msg(&format!("discord: {error}"));
            shared.publish("text_error", &[error]);
        }
    });
}

#[cfg(feature = "discord-text")]
fn text_command(shared: &Arc<Shared>, config: &Config, command: Line) -> Vec<String> {
    use crate::discord_text as text;

    let seq = command.seq;
    let arg = |index: usize| command.args.get(index).map(|value| unescape(value)).unwrap_or_default();
    let id = |index: usize| Some(arg(index)).filter(|value| valid_id(value));
    let bad = |what: &str| vec![Line::error(seq, "argument", &format!("invalid {what}"))];
    let dir = config.dir.clone();
    let sh = shared.clone();
    match command.verb.as_str() {
        "me" => spawn_text(shared, async move { text::me(&dir, &sh).await }),
        "guilds" => spawn_text(shared, async move { text::guilds(&dir, &sh).await }),
        "dms" => spawn_text(shared, async move { text::dms(&dir, &sh).await }),
        "friends" => spawn_text(shared, async move { text::friends(&dir, &sh).await }),
        "channels" => {
            let Some(guild) = id(0) else { return bad("server id") };
            spawn_text(shared, async move { text::channels(&dir, &sh, &guild).await });
        }
        "history" => {
            let Some(channel) = id(0) else { return bad("channel id") };
            spawn_text(shared, async move { text::messages(&dir, &sh, &channel).await });
        }
        "older" => {
            let (Some(channel), Some(before)) = (id(0), id(1)) else { return bad("message id") };
            spawn_text(shared, async move { text::older(&dir, &sh, &channel, &before).await });
        }
        "pins" => {
            let Some(channel) = id(0) else { return bad("channel id") };
            spawn_text(shared, async move { text::pins(&dir, &sh, &channel).await });
        }
        "message" => {
            let Some(channel) = id(0) else { return bad("channel id") };
            let content = arg(1);
            let reply = id(2);
            spawn_text(shared, async move {
                text::send_message(&dir, &sh, &channel, &content, reply.as_deref()).await
            });
        }
        "edit" => {
            let (Some(channel), Some(message)) = (id(0), id(1)) else { return bad("message id") };
            let content = arg(2);
            spawn_text(shared, async move {
                text::edit_message(&dir, &sh, &channel, &message, &content).await
            });
        }
        "delete" => {
            let (Some(channel), Some(message)) = (id(0), id(1)) else { return bad("message id") };
            spawn_text(shared, async move { text::delete_message(&dir, &sh, &channel, &message).await });
        }
        "react" => {
            let (Some(channel), Some(message)) = (id(0), id(1)) else { return bad("message id") };
            let emoji = arg(2);
            let add = parse_flag(&arg(3));
            spawn_text(shared, async move {
                text::react(&dir, &sh, &channel, &message, &emoji, add).await
            });
        }
        "typing" => {
            let Some(channel) = id(0) else { return bad("channel id") };
            spawn_text(shared, async move { text::typing(&dir, &channel).await });
        }
        "ack" => {
            let (Some(channel), Some(message)) = (id(0), id(1)) else { return bad("message id") };
            spawn_text(shared, async move { text::ack(&dir, &sh, &channel, &message).await });
        }
        "open_dm" => {
            let Some(user) = id(0) else { return bad("user id") };
            spawn_text(shared, async move { text::open_dm(&dir, &sh, &user).await });
        }
        "set_status" => {
            let status = arg(0);
            spawn_text(shared, async move { text::set_status(&dir, &sh, &status).await });
        }
        "focus" => {
            let guild = arg(0);
            let channel = arg(1);
            let valid = |value: &str| value == "0" || valid_id(value);
            if !valid(&guild) || !valid(&channel) {
                return bad("focus");
            }
            text::focus(&guild, &channel);
        }
        "friend_accept" => {
            let Some(user) = id(0) else { return bad("user id") };
            let accept = parse_flag(&arg(1));
            spawn_text(shared, async move { text::answer_friend(&dir, &sh, &user, accept).await });
        }
        "logout" => spawn_text(shared, async move { text::logout(&dir, &sh).await }),
        "image" => {
            let (kind, user, hash) = (arg(0), arg(1), arg(2));
            if !matches!(kind.as_str(), "guild" | "user") || !valid_id(&user) {
                return bad("image");
            }
            // Failed downloads stay quiet: the app shows initials instead.
            tokio::spawn(async move {
                let _ = text::image(&sh, &kind, &user, &hash).await;
            });
        }
        other => return vec![Line::error(seq, "unknown", &format!("unknown verb {other}"))],
    }
    vec![Line::reply(seq, true)]
}
