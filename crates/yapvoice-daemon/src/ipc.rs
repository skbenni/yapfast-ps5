use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};
use yapvoice_proto::{Line, MAX_LINE, PROTOCOL_VERSION, parse, parse_flag, unescape};

use crate::{
    config::Config,
    log_msg,
    state::{CallState, Shared},
    voice::{VoiceBackend, VoiceEvent, from_env},
};

pub struct Server {
    pub shared: Arc<Shared>,
    pub config: Arc<Config>,
    pub backend: Arc<Mutex<Box<dyn VoiceBackend>>>,
    pub events: std::sync::mpsc::Sender<VoiceEvent>,
    pub clients: Arc<AtomicUsize>,
}

impl Server {
    pub fn new(shared: Arc<Shared>, config: Arc<Config>, events: std::sync::mpsc::Sender<VoiceEvent>) -> Self {
        Self {
            shared,
            config,
            backend: Arc::new(Mutex::new(from_env())),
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
                if let Err(error) = handle(stream, peer.to_string(), state, config, backend, events, clients).await {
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
    if parsed.verb != "hello" || version != Some(PROTOCOL_VERSION) || token != config.token {
        let _ = writer.write_all(Line::error(parsed.seq, "auth", "bad hello").as_bytes()).await;
        let _ = writer.write_all(b"\n").await;
        return Err("authentication failed".into());
    }
    log_msg(&format!("client {peer} ({client}) authenticated"));
    let _ = writer
        .write_all(format!("S {} ok {} {}\n", parsed.seq, env!("CARGO_PKG_VERSION"), std::process::id()).as_bytes())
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
        "auth_token" => vec![Line::error(seq, "unsupported", "Discord backend is not enabled")],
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
        "auth_token_page" => vec![Line::error(seq, "unsupported", "Discord backend is not enabled")],
        #[cfg(feature = "discord-text")]
        "auth_cancel" => {
            if !crate::discord_text::cancel_login() {
                auth_cancelled(&shared);
            }
            vec![Line::reply(seq, true)]
        }
        #[cfg(not(feature = "discord-text"))]
        "auth_start" => vec![Line::error(seq, "unsupported", "Discord backend is not enabled")],
        #[cfg(feature = "discord-text")]
        "guilds" => {
            let shared = shared.clone();
            let dir = config.dir.clone();
            tokio::spawn(async move {
                if let Err(error) = crate::discord_text::guilds(&dir, &shared).await {
                    shared.publish("text_error", &[error]);
                }
            });
            vec![Line::reply(seq, true)]
        }
        #[cfg(not(feature = "discord-text"))]
        "guilds" => vec![Line::error(seq, "unsupported", "Discord backend is not enabled")],
        #[cfg(feature = "discord-text")]
        "channels" => {
            let Some(guild) = command.args.first().filter(|id| valid_id(id)) else {
                return vec![Line::error(seq, "argument", "invalid server id")];
            };
            let guild = guild.clone();
            let shared = shared.clone();
            let dir = config.dir.clone();
            tokio::spawn(async move {
                if let Err(error) = crate::discord_text::channels(&dir, &shared, &guild).await {
                    shared.publish("text_error", &[error]);
                }
            });
            vec![Line::reply(seq, true)]
        }
        #[cfg(not(feature = "discord-text"))]
        "channels" => vec![Line::error(seq, "unsupported", "Discord backend is not enabled")],
        #[cfg(feature = "discord-text")]
        "history" => {
            let Some(channel) = command.args.first().filter(|id| valid_id(id)) else {
                return vec![Line::error(seq, "argument", "invalid channel id")];
            };
            let channel = channel.clone();
            let shared = shared.clone();
            let dir = config.dir.clone();
            tokio::spawn(async move {
                if let Err(error) = crate::discord_text::messages(&dir, &shared, &channel).await {
                    shared.publish("text_error", &[error]);
                }
            });
            vec![Line::reply(seq, true)]
        }
        #[cfg(not(feature = "discord-text"))]
        "history" => vec![Line::error(seq, "unsupported", "Discord backend is not enabled")],
        #[cfg(feature = "discord-text")]
        "message" => {
            let Some(channel) = command.args.first().filter(|id| valid_id(id)) else {
                return vec![Line::error(seq, "argument", "invalid channel id")];
            };
            let Some(content) = command.args.get(1).map(|value| unescape(value)) else {
                return vec![Line::error(seq, "argument", "message content is missing")];
            };
            let channel = channel.clone();
            let shared = shared.clone();
            let dir = config.dir.clone();
            tokio::spawn(async move {
                if let Err(error) =
                    crate::discord_text::send_message(&dir, &shared, &channel, &content).await
                {
                    shared.publish("text_error", &[error]);
                }
            });
            vec![Line::reply(seq, true)]
        }
        #[cfg(not(feature = "discord-text"))]
        "message" => vec![Line::error(seq, "unsupported", "Discord backend is not enabled")],
        "status" => shared.snapshot(),
        "ping" => vec![format!("S {seq} ok {}", command.args.first().map(String::as_str).unwrap_or("0"))],
        "join" => {
            let mut guild = command.args.first().and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut channel = command.args.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut name = command.args.get(2).map(|v| unescape(v)).unwrap_or_default();
            if channel == 0 {
                let (last_guild, last_channel) = config.last_channel_public();
                guild = last_guild;
                channel = last_channel;
            }
            if guild == 0 || channel == 0 {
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
            let user_id = command.args.first().and_then(|v| v.parse().ok()).unwrap_or(0);
            let volume = command.args.get(1).and_then(|v| v.parse().ok()).unwrap_or(100);
            let volume = volume.clamp(0, 200);
            if let Ok(mut backend) = backend.lock() {
                let _ = backend.set_volume(user_id, volume);
            }
            shared.set_volume(user_id, volume);
            vec![Line::reply(seq, true)]
        }
        "whoami" => vec![Line::reply(seq, true)],
        other => vec![Line::error(seq, "unknown", &format!("unknown verb {other}"))],
    }
}
