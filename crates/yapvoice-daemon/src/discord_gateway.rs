//! A Discord gateway session in the daemon, as the web client keeps one:
//! live messages, typing, presences, voice states and read states for the
//! app, and console notifications while a game runs.

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc;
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
    discord_store::{self, message_fields, snowflake, store, Store},
    log_msg,
    state::Shared,
};

const URL: &str = "wss://gateway.discord.gg";
const QUERY: &str = "/?encoding=json&v=9&compress=zlib-stream";
const CAPABILITIES: u64 = 1734653;
const MAX_PAYLOAD: usize = 64 << 20;
const FLUSHED: [u8; 4] = [0x00, 0x00, 0xff, 0xff];
const CACHED_MESSAGES: usize = 300;

static RUNNING: AtomicBool = AtomicBool::new(false);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static COMMANDS: Mutex<Option<mpsc::UnboundedSender<(u64, Value)>>> = Mutex::new(None);

/// Where the voice engine hears about its own voice state and voice server.
static VOICE_TAP: Mutex<Option<mpsc::UnboundedSender<(String, Value)>>> = Mutex::new(None);

pub(crate) type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

enum Ended {
    /// Try again, resuming when the session allows it.
    Retry(String),
    /// Stop: the login no longer works.
    Fatal(String),
    /// Stopped on purpose.
    Stopped,
}

struct Resume {
    session: String,
    sequence: Option<u64>,
    url: String,
}

/// Starts the session unless one runs.
pub fn start(shared: Arc<Shared>, dir: PathBuf) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let generation = GENERATION.load(Ordering::SeqCst);
    tokio::spawn(run(shared, dir, generation));
}

/// Ends the session, as logging out does.
pub fn stop() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    RUNNING.store(false, Ordering::SeqCst);
    *COMMANDS.lock().unwrap_or_else(|p| p.into_inner()) = None;
    let mut store = store();
    *store = Store::default();
}

/// Sends a gateway command; false without a session.
pub fn send(op: u64, data: Value) -> bool {
    COMMANDS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .is_some_and(|commands| commands.send((op, data)).is_ok())
}

/// Sends VOICE_STATE_UPDATE and VOICE_SERVER_UPDATE to the voice engine,
/// or stops with None.
pub fn tap_voice(sender: Option<mpsc::UnboundedSender<(String, Value)>>) {
    *VOICE_TAP.lock().unwrap_or_else(|p| p.into_inner()) = sender;
}

/// This account's id, once READY named it.
pub fn my_id() -> Option<String> {
    store().me.as_ref().map(|me| me.id.clone())
}

/// The name Discord shows for a user this session has seen.
pub fn user_name(id: &str) -> Option<String> {
    let store = store();
    if let Some(me) = store.me.as_ref().filter(|me| me.id == id) {
        return Some(me.display().to_owned());
    }
    store.users.get(id).map(|user| user.display().to_owned())
}

pub fn ready() -> bool {
    store().ready
}

/// Asks for typing and presence events in the server the app shows.
pub fn subscribe(guild: &str) {
    if guild.is_empty() || guild == "0" {
        return;
    }
    let mut subscriptions = serde_json::Map::new();
    subscriptions.insert(
        guild.to_owned(),
        json!({"typing": true, "activities": true, "threads": false}),
    );
    send(37, json!({"subscriptions": subscriptions}));
}

pub fn presence(status: &str) -> Value {
    json!({"status": status, "since": 0, "activities": [], "afk": false})
}

async fn run(shared: Arc<Shared>, dir: PathBuf, generation: u64) {
    let mut backoff = Duration::from_secs(2);
    let mut resume: Option<Resume> = None;
    loop {
        if GENERATION.load(Ordering::SeqCst) != generation {
            break;
        }
        let Ok(token) = crate::discord_text::stored_token(&dir) else {
            break;
        };
        shared.publish("gateway", &["connecting".into()]);
        let started = Instant::now();
        let ended = session(&shared, &dir, &token, &mut resume, generation).await;
        store().ready = false;
        *COMMANDS.lock().unwrap_or_else(|p| p.into_inner()) = None;
        match ended {
            Ended::Stopped => break,
            Ended::Fatal(error) => {
                log_msg(&format!("gateway: {error}"));
                shared.publish("gateway", &["offline".into()]);
                shared.publish("text_error", &[error]);
                break;
            }
            Ended::Retry(error) => {
                log_msg(&format!("gateway: {error}; reconnecting"));
                shared.publish("gateway", &["connecting".into()]);
            }
        }
        if started.elapsed() > Duration::from_secs(60) {
            backoff = Duration::from_secs(2);
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
    if GENERATION.load(Ordering::SeqCst) == generation {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

pub(crate) async fn open(url: &str) -> Result<Socket, String> {
    let mut request = url
        .into_client_request()
        .map_err(|_| "bad gateway address".to_owned())?;
    let agent = HeaderValue::from_str(crate::discord_text::user_agent())
        .map_err(|_| "bad user agent".to_owned())?;
    request.headers_mut().insert(header::USER_AGENT, agent);
    request
        .headers_mut()
        .insert(header::ORIGIN, HeaderValue::from_static("https://discord.com"));
    let connector = if request.uri().scheme_str() == Some("ws") {
        Connector::Plain
    } else {
        Connector::Rustls(crate::discord_text::tls_config()?)
    };
    let (socket, _) = tokio::time::timeout(
        Duration::from_secs(20),
        connect_async_tls_with_config(request, None, false, Some(connector)),
    )
    .await
    .map_err(|_| "gateway connection timed out".to_owned())?
    .map_err(|error| format!("could not reach the gateway: {error}"))?;
    Ok(socket)
}

#[derive(Default)]
struct Inflater {
    zlib: Option<flate2::Decompress>,
    partial: Vec<u8>,
}

impl Inflater {
    fn push(&mut self, data: &[u8]) -> Result<Option<Value>, String> {
        if self.partial.len() + data.len() > MAX_PAYLOAD {
            return Err("gateway payload too large".into());
        }
        self.partial.extend_from_slice(data);
        if !self.partial.ends_with(&FLUSHED) {
            return Ok(None);
        }
        let zlib = self.zlib.get_or_insert_with(|| flate2::Decompress::new(true));
        let mut out = Vec::with_capacity(self.partial.len() * 4);
        let mut input = &self.partial[..];
        loop {
            if out.len() == out.capacity() {
                if out.len() >= MAX_PAYLOAD {
                    return Err("gateway payload too large".into());
                }
                out.reserve((input.len() * 4).clamp(16 << 10, MAX_PAYLOAD));
            }
            let before_in = zlib.total_in();
            let before_out = out.len();
            zlib.decompress_vec(input, &mut out, flate2::FlushDecompress::Sync)
                .map_err(|_| "could not inflate gateway data".to_owned())?;
            let used = (zlib.total_in() - before_in) as usize;
            input = &input[used..];
            let room = out.len() < out.capacity();
            if input.is_empty() && room {
                break;
            }
            if used == 0 && out.len() == before_out && room {
                return Err("gateway stream stopped".into());
            }
        }
        self.partial.clear();
        if self.partial.capacity() > 256 << 10 {
            self.partial = Vec::new();
        }
        serde_json::from_slice(&out)
            .map(Some)
            .map_err(|_| "unreadable gateway payload".into())
    }
}

async fn session(
    shared: &Arc<Shared>,
    dir: &std::path::Path,
    token: &str,
    resume: &mut Option<Resume>,
    generation: u64,
) -> Ended {
    let url = resume
        .as_ref()
        .map(|r| r.url.clone())
        .unwrap_or_else(|| format!("{URL}{QUERY}"));
    let mut socket = match open(&url).await {
        Ok(socket) => socket,
        Err(error) => return Ended::Retry(error),
    };
    let mut inflater = Inflater::default();
    let (commands, mut receiver) = mpsc::unbounded_channel::<(u64, Value)>();
    let mut interval = Duration::from_secs(41);
    let mut sequence: Option<u64> = resume.as_ref().and_then(|r| r.sequence);
    let mut acked = true;
    let mut heartbeat = tokio::time::interval(interval);
    heartbeat.tick().await;
    let mut greeted = false;

    loop {
        if GENERATION.load(Ordering::SeqCst) != generation {
            let _ = socket.close(None).await;
            return Ended::Stopped;
        }
        let payload = tokio::select! {
            _ = heartbeat.tick(), if greeted => {
                if !acked {
                    return Ended::Retry("heartbeat was not acknowledged".into());
                }
                acked = false;
                if write(&mut socket, 1, json!(sequence)).await.is_err() {
                    return Ended::Retry("connection lost".into());
                }
                continue;
            }
            command = receiver.recv() => {
                if let Some((op, data)) = command {
                    if write(&mut socket, op, data).await.is_err() {
                        return Ended::Retry("connection lost".into());
                    }
                }
                continue;
            }
            _ = tokio::time::sleep(Duration::from_secs(5)) => continue,
            message = socket.next() => message,
        };
        let mut value = match payload {
            Some(Ok(Message::Binary(data))) => match inflater.push(&data) {
                Ok(Some(value)) => value,
                Ok(None) => continue,
                Err(error) => return Ended::Retry(error),
            },
            Some(Ok(Message::Text(text))) => match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(_) => continue,
            },
            Some(Ok(Message::Close(frame))) => {
                let code = frame.as_ref().map(|f| u16::from(f.code)).unwrap_or(1000);
                let reason = frame.map(|f| f.reason.to_string()).unwrap_or_default();
                return match code {
                    4004 => Ended::Fatal("Discord login expired. Link the account again.".into()),
                    4010..=4014 => Ended::Fatal(format!("Discord closed the session ({code})")),
                    4007 | 4009 => {
                        *resume = None;
                        Ended::Retry(format!("session ended ({code})"))
                    }
                    _ => Ended::Retry(format!("gateway closed ({code} {reason})")),
                };
            }
            Some(Ok(_)) => continue,
            Some(Err(error)) => return Ended::Retry(format!("gateway error: {error}")),
            None => return Ended::Retry("gateway closed".into()),
        };
        match value["op"].as_u64() {
            Some(10) => {
                interval = Duration::from_millis(
                    value["d"]["heartbeat_interval"].as_u64().unwrap_or(41_250).max(1000),
                );
                heartbeat = tokio::time::interval_at(
                    tokio::time::Instant::now() + interval.mul_f64(0.5),
                    interval,
                );
                greeted = true;
                let sent = if let Some(previous) = resume.as_ref() {
                    write(
                        &mut socket,
                        6,
                        json!({"token": token, "session_id": previous.session, "seq": sequence}),
                    )
                    .await
                } else {
                    let status = store().status.clone();
                    write(
                        &mut socket,
                        2,
                        json!({
                            "token": token,
                            "capabilities": CAPABILITIES,
                            "properties": crate::discord_text::properties(),
                            "presence": presence(if status.is_empty() { "online" } else { &status }),
                            "compress": false,
                            "client_state": {"guild_versions": {}},
                        }),
                    )
                    .await
                };
                if sent.is_err() {
                    return Ended::Retry("connection lost".into());
                }
                *COMMANDS.lock().unwrap_or_else(|p| p.into_inner()) = Some(commands.clone());
            }
            Some(11) => acked = true,
            Some(1) => {
                if write(&mut socket, 1, json!(sequence)).await.is_err() {
                    return Ended::Retry("connection lost".into());
                }
            }
            Some(7) => return Ended::Retry("Discord asked to reconnect".into()),
            Some(9) => {
                if !value["d"].as_bool().unwrap_or(false) {
                    *resume = None;
                }
                tokio::time::sleep(Duration::from_millis(1500)).await;
                return Ended::Retry("session invalidated".into());
            }
            Some(0) => {
                if let Some(s) = value["s"].as_u64() {
                    sequence = Some(s);
                    if let Some(previous) = resume.as_mut() {
                        previous.sequence = Some(s);
                    }
                }
                let kind = value["t"].as_str().unwrap_or_default().to_owned();
                let mut data = value["d"].take();
                if kind == "READY" {
                    if let Some(session) = data["session_id"].as_str() {
                        let base = data["resume_gateway_url"].as_str().unwrap_or(URL);
                        *resume = Some(Resume {
                            session: session.to_owned(),
                            sequence,
                            url: format!("{}{QUERY}", base.trim_end_matches('/')),
                        });
                    }
                    if let Some(refreshed) = data["auth_token"].as_str() {
                        let _ = crate::discord_text::save_token(dir, refreshed);
                    }
                }
                dispatch(shared, &kind, &mut data);
            }
            _ => {}
        }
    }
}

async fn write(socket: &mut Socket, op: u64, data: Value) -> Result<(), ()> {
    let text = json!({"op": op, "d": data}).to_string();
    tokio::time::timeout(Duration::from_secs(10), socket.send(Message::Text(text.into())))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}

fn publish_lines(shared: &Shared, lines: Vec<(String, Vec<String>)>) {
    for (verb, args) in lines {
        shared.publish(&verb, &args);
    }
}

pub fn me_line(store: &Store) -> Option<Vec<String>> {
    let me = store.me.as_ref()?;
    Some(vec![
        me.id.clone(),
        me.display().to_owned(),
        me.username.clone(),
        me.avatar.clone().unwrap_or_default(),
        if store.status.is_empty() { "online".into() } else { store.status.clone() },
    ])
}

/// Sends the app a channel's and its server's unread state.
pub fn publish_unread(shared: &Shared, channel: &str) {
    let store = store();
    if let Some(private) = store.private.iter().find(|p| p.id == channel) {
        let (unread, mentions) = store.unread(channel, private.last_message);
        shared.publish(
            "channel_unread",
            &[channel.to_owned(), discord_store::flag(unread), mentions.to_string()],
        );
        return;
    }
    if let Some(guild) = store.guild_of_channel(channel) {
        if let Some(known) = guild.channels.iter().find(|c| c.id == channel) {
            let (unread, mentions) = store.unread(channel, known.last_message);
            shared.publish(
                "channel_unread",
                &[channel.to_owned(), discord_store::flag(unread), mentions.to_string()],
            );
        }
        let (unread, mentions) = store.guild_unread(guild);
        shared.publish(
            "guild_unread",
            &[guild.id.clone(), discord_store::flag(unread), mentions.to_string()],
        );
    }
}

fn publish_voice(shared: &Shared, guild: &str) {
    let lines = store().voice_lines(guild);
    shared.publish("voice_begin", &[guild.to_owned()]);
    publish_lines(shared, lines);
    shared.publish("voice_end", &[guild.to_owned()]);
}

fn publish_message(shared: &Shared, channel: &str, message: &Value) {
    let fields = {
        let store = store();
        message_fields(message, store.me_id(), Some(&store))
    };
    if let Some(fields) = fields {
        let mut args = vec![channel.to_owned()];
        args.extend(fields);
        shared.publish("message_up", &args);
    }
}

/// Changes a cached message of the open channel and sends it to the app.
pub(crate) fn change_cached(shared: &Shared, channel: &str, id: &str, change: impl FnOnce(&mut Value)) {
    let updated = {
        let mut store = store();
        let Some((open, messages)) = store.messages.as_mut() else {
            return;
        };
        if open != channel {
            return;
        }
        let Some(message) = messages.iter_mut().find(|m| m["id"].as_str() == Some(id)) else {
            return;
        };
        change(message);
        message.clone()
    };
    publish_message(shared, channel, &updated);
}

pub(crate) fn apply_reaction(message: &mut Value, data: &Value, me: &str, add: bool) {
    let emoji = &data["emoji"];
    let same = |reaction: &Value| match emoji["id"].as_str() {
        Some(id) => reaction["emoji"]["id"].as_str() == Some(id),
        None => reaction["emoji"]["id"].is_null() && reaction["emoji"]["name"] == emoji["name"],
    };
    let mine = data["user_id"].as_str() == Some(me);
    if !message["reactions"].is_array() {
        message["reactions"] = json!([]);
    }
    let Some(list) = message["reactions"].as_array_mut() else {
        return;
    };
    match list.iter().position(same) {
        Some(index) => {
            let count = list[index]["count"].as_u64().unwrap_or(1);
            let count = if add { count + 1 } else { count.saturating_sub(1) };
            if count == 0 {
                list.remove(index);
            } else {
                list[index]["count"] = json!(count);
                if mine {
                    list[index]["me"] = json!(add);
                }
            }
        }
        None if add => list.push(json!({"emoji": emoji.clone(), "count": 1, "me": mine})),
        None => {}
    }
}

fn notify_message(shared: &Shared, data: &Value, channel: &str) {
    let (title, body, quiet) = {
        let store = store();
        let author = data["member"]["nick"]
            .as_str()
            .or_else(|| data["author"]["global_name"].as_str())
            .or_else(|| data["author"]["username"].as_str())
            .unwrap_or("Someone")
            .to_owned();
        let dm = data["guild_id"].is_null();
        if !store.notifies(data, discord_store::now_ms()) {
            return;
        }
        let text = discord_store::readable(data["content"].as_str().unwrap_or_default(), data, Some(&store));
        let body: String = if text.is_empty() { "Sent an attachment".into() } else { text.chars().take(140).collect() };
        let title = if dm {
            author
        } else {
            let place = store
                .channel_name(channel)
                .map(|name| format!(" in #{name}"))
                .unwrap_or_default();
            format!("{author}{place}")
        };
        let quiet = store.status == "dnd";
        (title, body, quiet)
    };
    if quiet {
        return;
    }
    if crate::ipc::app_connected() {
        shared.publish("notify", &[title, body, channel.to_owned()]);
    } else {
        crate::notify(&title, &body);
    }
}

fn dispatch(shared: &Arc<Shared>, kind: &str, data: &mut Value) {
    if kind == "VOICE_SERVER_UPDATE" || kind == "VOICE_STATE_UPDATE" {
        if let Some(tap) = VOICE_TAP.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            let _ = tap.send((kind.to_owned(), data.clone()));
        }
    }
    match kind {
        "READY" => {
            let (me, guilds, dms, friends, focus) = {
                let mut store = store();
                store.load_ready(data);
                (
                    me_line(&store),
                    store.guild_lines(),
                    store.dm_lines(),
                    store.friend_lines(),
                    store.focus.clone(),
                )
            };
            log_msg("gateway: ready");
            if let Some(me) = me {
                shared.publish("me", &me);
            }
            publish_lines(shared, guilds);
            publish_lines(shared, dms);
            publish_lines(shared, friends);
            shared.publish("gateway", &["ready".into()]);
            if !focus.0.is_empty() && focus.0 != "0" {
                subscribe(&focus.0);
                if let Some(lines) = store().channel_lines(&focus.0) {
                    publish_lines(shared, lines);
                }
            }
        }
        "READY_SUPPLEMENTAL" => {
            let (dms, friends, focus) = {
                let mut store = store();
                store.load_supplemental(data);
                (store.dm_lines(), store.friend_lines(), store.focus.0.clone())
            };
            publish_lines(shared, dms);
            publish_lines(shared, friends);
            if !focus.is_empty() {
                publish_voice(shared, &focus);
            }
        }
        "RESUMED" => {
            store().ready = true;
            shared.publish("gateway", &["ready".into()]);
        }
        "MESSAGE_CREATE" => {
            let Some(channel) = data["channel_id"].as_str().map(str::to_owned) else {
                return;
            };
            let id = snowflake(&data["id"]);
            let cached = {
                let mut store = store();
                store.learn_user(&data["author"]);
                let me = store.me_id().to_owned();
                let mine = data["author"]["id"].as_str() == Some(me.as_str());
                let mentions_me = !mine && store.mentions_me(data);
                let known_dm = store.private.iter().any(|p| p.id == channel);
                if data["guild_id"].is_null() && !known_dm {
                    if let Some(user) = data["author"]["id"].as_str() {
                        store.private.push(discord_store::Private {
                            id: channel.clone(),
                            kind: 1,
                            recipients: vec![user.to_owned()],
                            last_message: id,
                            ..Default::default()
                        });
                    }
                }
                store.message_created(&channel, id, mine, mentions_me);
                let mut cached = false;
                if let Some((open, messages)) = store.messages.as_mut() {
                    if *open == channel {
                        if !messages.iter().any(|m| m["id"] == data["id"]) {
                            messages.push(data.clone());
                            if messages.len() > CACHED_MESSAGES {
                                messages.remove(0);
                            }
                        }
                        cached = true;
                    }
                }
                cached
            };
            if cached {
                publish_message(shared, &channel, data);
            }
            publish_unread(shared, &channel);
            if data["guild_id"].is_null() {
                let lines = store().dm_lines();
                publish_lines(shared, lines);
            }
            let mine = data["author"]["id"].as_str() == Some(store().me_id());
            if !mine {
                notify_message(shared, data, &channel);
            }
        }
        "MESSAGE_UPDATE" => {
            let (Some(channel), Some(id)) = (data["channel_id"].as_str(), data["id"].as_str()) else {
                return;
            };
            let (channel, id) = (channel.to_owned(), id.to_owned());
            let patch = data.clone();
            change_cached(shared, &channel, &id, |message| {
                if let (Some(target), Some(fields)) = (message.as_object_mut(), patch.as_object()) {
                    for (key, value) in fields {
                        target.insert(key.clone(), value.clone());
                    }
                }
            });
        }
        "MESSAGE_DELETE" => {
            let (Some(channel), Some(id)) = (data["channel_id"].as_str(), data["id"].as_str()) else {
                return;
            };
            {
                let mut store = store();
                if let Some((open, messages)) = store.messages.as_mut() {
                    if open == channel {
                        messages.retain(|m| m["id"].as_str() != Some(id));
                    }
                }
            }
            shared.publish("message_del", &[channel.to_owned(), id.to_owned()]);
        }
        "MESSAGE_REACTION_ADD" | "MESSAGE_REACTION_REMOVE" => {
            let (Some(channel), Some(id)) = (data["channel_id"].as_str(), data["message_id"].as_str())
            else {
                return;
            };
            let me = store().me_id().to_owned();
            let add = kind == "MESSAGE_REACTION_ADD";
            let event = data.clone();
            change_cached(shared, channel, id, |message| apply_reaction(message, &event, &me, add));
        }
        "TYPING_START" => {
            let Some(channel) = data["channel_id"].as_str() else {
                return;
            };
            let Some(user) = data["user_id"].as_str() else {
                return;
            };
            let name = {
                let store = store();
                if store.focus.1 != channel || user == store.me_id() {
                    return;
                }
                data["member"]["nick"]
                    .as_str()
                    .or_else(|| data["member"]["user"]["global_name"].as_str())
                    .or_else(|| data["member"]["user"]["username"].as_str())
                    .map(str::to_owned)
                    .or_else(|| store.user_name(user))
                    .unwrap_or_else(|| "Someone".into())
            };
            shared.publish("typing", &[channel.to_owned(), user.to_owned(), name]);
        }
        "PRESENCE_UPDATE" => {
            let (Some(user), Some(status)) = (data["user"]["id"].as_str(), data["status"].as_str())
            else {
                return;
            };
            store().presences.insert(user.to_owned(), status.to_owned());
            shared.publish("presence", &[user.to_owned(), status.to_owned()]);
        }
        "VOICE_STATE_UPDATE" => {
            let (guild, focus) = {
                let mut store = store();
                (store.voice_update(data), store.focus.0.clone())
            };
            if let Some(guild) = guild {
                if guild == focus {
                    publish_voice(shared, &guild);
                }
            }
        }
        "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "CHANNEL_DELETE" => {
            let deleted = kind == "CHANNEL_DELETE";
            let guild = data["guild_id"].as_str().map(str::to_owned);
            let lines = {
                let mut store = store();
                match &guild {
                    Some(guild_id) => {
                        let Some(channel) = discord_store::channel_from(data) else {
                            return;
                        };
                        if let Some(known) = store.guilds.iter_mut().find(|g| &g.id == guild_id) {
                            known.channels.retain(|c| c.id != channel.id);
                            if !deleted {
                                known.channels.push(channel);
                            }
                        }
                        if store.focus.0 == *guild_id {
                            store.channel_lines(guild_id)
                        } else {
                            None
                        }
                    }
                    None => {
                        for user in data["recipients"].as_array().into_iter().flatten() {
                            store.learn_user(user);
                        }
                        let Some(private) = discord_store::private_from(data) else {
                            return;
                        };
                        store.private.retain(|p| p.id != private.id);
                        if !deleted {
                            store.private.push(private);
                        }
                        Some(store.dm_lines())
                    }
                }
            };
            if let Some(lines) = lines {
                publish_lines(shared, lines);
            }
        }
        "GUILD_CREATE" | "GUILD_DELETE" => {
            let lines = {
                let mut store = store();
                let Some(id) = data["id"].as_str() else {
                    return;
                };
                let id = id.to_owned();
                if kind == "GUILD_DELETE" {
                    if data["unavailable"].as_bool().unwrap_or(false) {
                        return;
                    }
                    store.guilds.retain(|g| g.id != id);
                } else if let Some(guild) = discord_store::guild_from(data) {
                    match store.guilds.iter_mut().find(|g| g.id == id) {
                        Some(known) => {
                            let roles = std::mem::take(&mut known.my_roles);
                            *known = guild;
                            known.my_roles = roles;
                        }
                        None => store.guilds.push(guild),
                    }
                }
                store.guild_lines()
            };
            publish_lines(shared, lines);
        }
        "GUILD_MEMBER_UPDATE" => {
            let mut store = store();
            if data["user"]["id"].as_str() != Some(store.me_id()) {
                return;
            }
            let Some(guild) = data["guild_id"].as_str().map(str::to_owned) else {
                return;
            };
            let roles: Vec<String> = data["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r.as_str().map(str::to_owned))
                .collect();
            if let Some(known) = store.guilds.iter_mut().find(|g| g.id == guild) {
                known.my_roles = roles;
            }
        }
        "MESSAGE_ACK" => {
            let (Some(channel), id) = (data["channel_id"].as_str(), snowflake(&data["message_id"])) else {
                return;
            };
            store().ack(channel, id);
            publish_unread(shared, channel);
        }
        "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" | "RELATIONSHIP_REMOVE" => {
            let lines = {
                let mut store = store();
                if kind == "RELATIONSHIP_REMOVE" {
                    if let Some(id) = data["id"].as_str() {
                        store.remove_relationship(id);
                    }
                } else {
                    store.relationship(data);
                }
                store.friend_lines()
            };
            publish_lines(shared, lines);
            if kind == "RELATIONSHIP_ADD" && data["type"].as_i64() == Some(3) {
                let name = data["user"]["global_name"]
                    .as_str()
                    .or_else(|| data["user"]["username"].as_str())
                    .unwrap_or("Someone")
                    .to_owned();
                if crate::ipc::app_connected() {
                    shared.publish("notify", &["Friend request".into(), format!("{name} sent you a friend request"), String::new()]);
                } else {
                    crate::notify("Friend request", &format!("{name} sent you a friend request"));
                }
            }
        }
        "USER_GUILD_SETTINGS_UPDATE" => {
            store().guild_settings(data);
        }
        "SESSIONS_REPLACE" => {
            let me = {
                let mut store = store();
                if let Some(status) = data
                    .as_array()
                    .and_then(|sessions| sessions.iter().find(|s| s["session_id"] == "all").or(sessions.first()))
                    .and_then(|session| session["status"].as_str())
                {
                    store.status = status.to_owned();
                }
                me_line(&store)
            };
            if let Some(me) = me {
                shared.publish("me", &me);
            }
        }
        "USER_UPDATE" => {
            let me = {
                let mut store = store();
                if let Some(user) = discord_store::User::from_value(data) {
                    if user.id == store.me_id() {
                        store.users.insert(user.id.clone(), user.clone());
                        store.me = Some(user);
                    }
                }
                me_line(&store)
            };
            if let Some(me) = me {
                shared.publish("me", &me);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

    #[test]
    fn counts_reactions() {
        let mut message = json!({"id": "1", "reactions": []});
        let thumbs = json!({"user_id": "7", "emoji": {"id": null, "name": "+1"}});
        apply_reaction(&mut message, &thumbs, "7", true);
        apply_reaction(&mut message, &json!({"user_id": "8", "emoji": {"id": null, "name": "+1"}}), "7", true);
        assert_eq!(message["reactions"][0]["count"], 2);
        assert_eq!(message["reactions"][0]["me"], true);
        apply_reaction(&mut message, &thumbs, "7", false);
        assert_eq!(message["reactions"][0]["count"], 1);
        assert_eq!(message["reactions"][0]["me"], false);
        apply_reaction(&mut message, &json!({"user_id": "8", "emoji": {"id": null, "name": "+1"}}), "7", false);
        assert!(message["reactions"].as_array().unwrap().is_empty());
    }

    #[test]
    fn inflates_a_zlib_stream() {
        use std::io::Write;
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(br#"{"op":10,"d":{"heartbeat_interval":41250}}"#).unwrap();
        encoder.flush().unwrap();
        let first = encoder.get_ref().clone();
        let mut inflater = Inflater::default();
        let value = inflater.push(&first).unwrap().unwrap();
        assert_eq!(value["op"], 10);
        let start = first.len();
        encoder.write_all(br#"{"op":11}"#).unwrap();
        encoder.flush().unwrap();
        let second = encoder.get_ref()[start..].to_vec();
        let (a, b) = second.split_at(second.len() / 2);
        assert!(inflater.push(a).unwrap().is_none());
        assert_eq!(inflater.push(b).unwrap().unwrap()["op"], 11);
    }

    #[test]
    fn close_codes_are_numbers() {
        assert_eq!(u16::from(CloseCode::from(4004)), 4004);
    }
}
