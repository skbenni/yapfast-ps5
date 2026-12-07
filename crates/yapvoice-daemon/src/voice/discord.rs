//! The Discord voice engine: joins a voice channel or DM call through the
//! main gateway, connects to the voice server (gateway v8, UDP, rtpsize
//! AES-GCM, DAVE end-to-end encryption), plays everyone through the console
//! and sends the microphone. After Yapfast's `voice_connection.rs` and
//! `call_connection.rs`, audio only.

use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use serenity_voice_model::Event;
use tokio::{
    net::UdpSocket,
    sync::{mpsc, watch},
    time::{Instant, timeout, timeout_at},
};
use tokio_tungstenite::tungstenite::Message;

use crate::{
    discord_gateway::{self as gateway, Socket},
    log_msg,
    state::{CallState, Participant},
    voice::{
        VoiceBackend, VoiceEvent,
        audio_io::{self, Mixer},
        dave::{Dave, Out},
        rtp,
    },
};

const HANDSHAKE: Duration = Duration::from_secs(15);
/// 20 ms of Opus silence, which clients send five of when they stop talking.
const SILENCE: [u8; 3] = [0xf8, 0xff, 0xfe];
/// Op 5's flag for a microphone.
const MICROPHONE: u64 = 1;
/// A frame this loud (RMS) counts as talking, and talking lasts this many
/// frames after the last loud one.
const TALK_RMS: f64 = 350.0;
const HANGOVER: u32 = 20;

struct Controls {
    muted: AtomicBool,
    deafened: AtomicBool,
}

struct Running {
    stop: watch::Sender<bool>,
    guild: u64,
}

pub struct DiscordBackend {
    dir: PathBuf,
    controls: Arc<Controls>,
    mixer: Arc<Mixer>,
    call: Option<Running>,
}

impl DiscordBackend {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            controls: Arc::new(Controls { muted: AtomicBool::new(false), deafened: AtomicBool::new(false) }),
            mixer: Arc::new(Mixer::default()),
            call: None,
        }
    }

    fn voice_state(&self, guild: u64, channel: Option<u64>) -> Value {
        voice_state(&self.controls, guild, channel)
    }

    fn stop(&mut self) {
        if let Some(call) = self.call.take() {
            let _ = call.stop.send(true);
            gateway::send(4, self.voice_state(call.guild, None));
        }
    }
}

fn voice_state(controls: &Controls, guild: u64, channel: Option<u64>) -> Value {
    json!({
        "guild_id": (guild != 0).then(|| guild.to_string()),
        "channel_id": channel.map(|channel| channel.to_string()),
        "self_mute": controls.muted.load(Ordering::SeqCst),
        "self_deaf": controls.deafened.load(Ordering::SeqCst),
        "self_video": false,
    })
}

impl VoiceBackend for DiscordBackend {
    fn join(&mut self, guild: u64, channel: u64, events: Sender<VoiceEvent>) -> Result<(), String> {
        if !gateway::ready() {
            return Err("Discord isn't connected yet".into());
        }
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| "no runtime for the call".to_owned())?;
        self.stop();
        let (stop, stopped) = watch::channel(false);
        let call = Call {
            guild,
            channel,
            dir: self.dir.clone(),
            controls: self.controls.clone(),
            mixer: self.mixer.clone(),
            events,
        };
        runtime.spawn(call.run(stopped));
        self.call = Some(Running { stop, guild });
        Ok(())
    }

    fn leave(&mut self) -> Result<(), String> {
        self.stop();
        Ok(())
    }

    fn set_muted(&mut self, muted: bool) -> Result<(), String> {
        self.controls.muted.store(muted, Ordering::SeqCst);
        self.republish();
        Ok(())
    }

    fn set_deafened(&mut self, deafened: bool) -> Result<(), String> {
        self.controls.deafened.store(deafened, Ordering::SeqCst);
        if deafened {
            self.mixer.clear();
        }
        self.republish();
        Ok(())
    }

    fn set_volume(&mut self, user_id: u64, volume: u8) -> Result<(), String> {
        self.mixer.set_volume(user_id, volume);
        Ok(())
    }
}

impl DiscordBackend {
    /// Wakes the call so it tells Discord about a changed mute or deafen.
    fn republish(&self) {
        if let Some(call) = &self.call {
            call.stop.send_modify(|_| {});
        }
    }
}

struct Call {
    guild: u64,
    channel: u64,
    dir: PathBuf,
    controls: Arc<Controls>,
    mixer: Arc<Mixer>,
    events: Sender<VoiceEvent>,
}

/// Where the voice server is and who this account is to it.
struct Server {
    me: u64,
    session_id: String,
    token: String,
    endpoint: String,
}

impl Call {
    async fn run(self, mut stopped: watch::Receiver<bool>) {
        let _ = self.events.send(VoiceEvent::State(CallState::Connecting));
        let result = self.connect_and_talk(&mut stopped).await;
        gateway::tap_voice(None);
        if *stopped.borrow() {
            log_msg("voice: left the call");
            return;
        }
        let reason = match result {
            Ok(()) => "the call ended".to_owned(),
            Err(error) => error,
        };
        log_msg(&format!("voice: {reason}"));
        gateway::send(4, voice_state(&self.controls, self.guild, None));
        let _ = self.events.send(VoiceEvent::Error(format!("Call ended: {reason}")));
        let _ = self.events.send(VoiceEvent::State(CallState::Idle));
    }

    async fn connect_and_talk(&self, stopped: &mut watch::Receiver<bool>) -> Result<(), String> {
        let server = match self.ask_for_server(stopped).await? {
            Some(server) => server,
            None => return Ok(()),
        };
        let mut connection = Connection::open(&server, self.guild, self.channel).await?;
        let _ = self.events.send(VoiceEvent::State(CallState::Connected));
        if self.guild == 0 {
            let (dir, channel) = (self.dir.clone(), self.channel.to_string());
            tokio::spawn(async move {
                if let Err(error) = crate::discord_text::ring(&dir, &channel).await {
                    log_msg(&format!("voice: could not ring the DM: {error}"));
                }
            });
        }
        self.talk(&mut connection, server.me, stopped).await
    }

    /// Joins through the main gateway and waits for Discord to name the
    /// session and the voice server. None when the call was left meanwhile.
    async fn ask_for_server(&self, stopped: &mut watch::Receiver<bool>) -> Result<Option<Server>, String> {
        let me = gateway::my_id().ok_or("Discord hasn't said who this account is yet")?;
        let (tap, mut heard) = mpsc::unbounded_channel();
        gateway::tap_voice(Some(tap));
        if !gateway::send(4, voice_state(&self.controls, self.guild, Some(self.channel))) {
            return Err("Discord isn't connected".into());
        }
        log_msg(&format!("voice: joining {}/{}", self.guild, self.channel));
        let channel = self.channel.to_string();
        let deadline = Instant::now() + Duration::from_secs(12);
        let (mut session_id, mut voice) = (None, None);
        while session_id.is_none() || voice.is_none() {
            tokio::select! {
                _ = stopped.changed() => if *stopped.borrow() { return Ok(None) },
                message = timeout_at(deadline, heard.recv()) => {
                    let (kind, data) = message
                        .map_err(|_| "Discord didn't answer the join".to_owned())?
                        .ok_or("the Discord session ended")?;
                    if kind == "VOICE_STATE_UPDATE" && data["user_id"].as_str() == Some(me.as_str()) {
                        if data["channel_id"].as_str() == Some(channel.as_str()) {
                            session_id = data["session_id"].as_str().map(str::to_owned);
                        }
                    } else if kind == "VOICE_SERVER_UPDATE" {
                        if let (Some(token), Some(endpoint)) = (data["token"].as_str(), data["endpoint"].as_str()) {
                            voice = Some((token.to_owned(), endpoint.to_owned()));
                        }
                    }
                }
            }
        }
        let (token, endpoint) = voice.unwrap_or_default();
        log_msg(&format!("voice: Discord assigned {endpoint}"));
        Ok(Some(Server {
            me: me.parse().map_err(|_| "bad account id".to_owned())?,
            session_id: session_id.unwrap_or_default(),
            token,
            endpoint,
        }))
    }

    async fn talk(
        &self,
        connection: &mut Connection,
        me: u64,
        stopped: &mut watch::Receiver<bool>,
    ) -> Result<(), String> {
        let audio_stop = Arc::new(AtomicBool::new(false));
        let _stop_audio = StopOnDrop(audio_stop.clone());
        audio_io::start_output(self.mixer.clone(), audio_stop.clone());
        let (mic_frames, mut microphone) = mpsc::channel::<Vec<i16>>(8);
        let have_mic = match audio_io::start_microphone(mic_frames, audio_stop.clone()) {
            Ok(()) => true,
            Err(error) => {
                log_msg(&format!("voice: listening only: {error}"));
                false
            }
        };

        let mut encoder = opus_ps5::Encoder::new(1, 64_000)?;
        let mut decoders: HashMap<u32, (opus_ps5::Decoder, u16)> = HashMap::new();
        let mut users: HashMap<u32, u64> = HashMap::new();
        let mut present: HashSet<u64> = connection.dave.users().clone();
        present.insert(me);
        self.publish_participants(&present);

        let mut heartbeat = tokio::time::interval(connection.interval);
        heartbeat.tick().await;
        let mut levels = tokio::time::interval(Duration::from_millis(150));
        let mut keepalive = tokio::time::interval(Duration::from_secs(5));
        let udp = connection.udp.clone();
        let mut datagram = vec![0u8; 2048];
        let mut pcm = vec![0i16; opus_ps5::MAX_FRAME * 2];
        let mut packet = vec![0u8; 1500];
        let mut out = Vec::with_capacity(1500);
        let (mut sequence, mut timestamp) = (rand::random::<u16>(), rand::random::<u32>());
        let mut speaking = false;
        let mut hangover = 0u32;
        let mut silent = 0u8;
        let mut my_level = 0u8;
        let mut last_sent = Instant::now();
        let (mut heard, mut undecided) = (0u64, 0u64);
        let mut dave_status = String::new();
        let mut last_flags = (
            self.controls.muted.load(Ordering::SeqCst),
            self.controls.deafened.load(Ordering::SeqCst),
        );

        loop {
            tokio::select! {
                changed = stopped.changed() => {
                    if changed.is_err() || *stopped.borrow() {
                        return Ok(());
                    }
                    // A mute or deafen changed: tell Discord.
                    let flags = (self.controls.muted.load(Ordering::SeqCst), self.controls.deafened.load(Ordering::SeqCst));
                    if flags != last_flags {
                        last_flags = flags;
                        gateway::send(4, voice_state(&self.controls, self.guild, Some(self.channel)));
                    }
                }
                _ = heartbeat.tick() => connection.heartbeat().await?,
                message = connection.receive() => {
                    match message? {
                        Incoming::Dave(event) => {
                            let joined = match &event {
                                Event::ClientsConnect(event) => event.user_ids.iter().map(|user| user.0).collect(),
                                _ => vec![],
                            };
                            let left = match &event { Event::ClientDisconnect(event) => Some(event.user_id.0), _ => None };
                            let out = connection.dave.handle(event);
                            connection.send_out(out).await?;
                            if !joined.is_empty() || left.is_some() {
                                present.extend(joined);
                                if let Some(user) = left {
                                    present.remove(&user);
                                }
                                self.publish_participants(&present);
                            }
                        }
                        Incoming::Json(5 | 12, data) => {
                            let ssrc = data["ssrc"].as_u64().or_else(|| data["audio_ssrc"].as_u64()).unwrap_or(0);
                            if let Some(user) = data["user_id"].as_str().and_then(|id| id.parse::<u64>().ok()) {
                                if ssrc != 0 {
                                    users.insert(ssrc as u32, user);
                                }
                                connection.dave.recognise(user);
                                if present.insert(user) {
                                    self.publish_participants(&present);
                                }
                            }
                        }
                        Incoming::Json(_, _) => {}
                    }
                }
                received = udp.recv(&mut datagram) => {
                    let length = received.map_err(|error| format!("voice UDP failed: {error}"))?;
                    let datagram = &mut datagram[..length];
                    if rtp::is_rtcp(datagram) {
                        continue;
                    }
                    let Some(clear) = rtp::rtp_clear_len(datagram) else { continue };
                    let Some(plain) = connection.transport.open(datagram, clear) else { continue };
                    let Some(rtp_packet) = rtp::parse(plain) else { continue };
                    if rtp_packet.payload_type != rtp::OPUS {
                        continue;
                    }
                    let Some(&user) = users.get(&rtp_packet.ssrc) else {
                        undecided += 1;
                        continue;
                    };
                    let Some(opus) = connection.dave.decrypt_opus(user, rtp_packet.payload) else { continue };
                    if self.controls.deafened.load(Ordering::SeqCst) {
                        continue;
                    }
                    let (decoder, last) = match decoders.entry(rtp_packet.ssrc) {
                        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert((opus_ps5::Decoder::new()?, rtp_packet.sequence.wrapping_sub(1)))
                        }
                    };
                    // Late or repeated packets would play out of order.
                    let ahead = rtp_packet.sequence.wrapping_sub(*last);
                    if ahead == 0 || ahead > 0x8000 {
                        continue;
                    }
                    // A lost packet or two: let Opus fill the gap.
                    for _ in 1..ahead.min(3) {
                        if let Ok(samples) = decoder.decode(&[], &mut pcm) {
                            self.mixer.push(user, &pcm[..samples * 2]);
                        }
                    }
                    *last = rtp_packet.sequence;
                    if let Ok(samples) = decoder.decode(&opus, &mut pcm) {
                        self.mixer.push(user, &pcm[..samples * 2]);
                        heard += 1;
                        if heard == 1 {
                            log_msg(&format!("voice: hearing {user}"));
                        }
                    }
                }
                frame = microphone.recv(), if have_mic => {
                    let Some(frame) = frame else { continue };
                    timestamp = timestamp.wrapping_add(opus_ps5::FRAME as u32);
                    let rms = (frame.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / frame.len() as f64).sqrt();
                    let muted = self.controls.muted.load(Ordering::SeqCst);
                    if !muted && rms > TALK_RMS {
                        hangover = HANGOVER;
                    } else {
                        hangover = hangover.saturating_sub(1);
                    }
                    let talking = !muted && hangover > 0;
                    my_level = if talking { ((rms / 40.0) as u8).clamp(1, 100) } else { 0 };
                    if talking {
                        let marker = !speaking;
                        if !speaking {
                            connection.send_json(5, json!({"speaking": MICROPHONE, "delay": 0, "ssrc": connection.ssrc})).await?;
                            speaking = true;
                        }
                        let length = encoder.encode(&frame, &mut packet)?;
                        sequence = sequence.wrapping_add(1);
                        connection.send_opus(&mut out, sequence, timestamp, marker, &packet[..length]).await?;
                        silent = 5;
                        last_sent = Instant::now();
                    } else if silent > 0 {
                        silent -= 1;
                        sequence = sequence.wrapping_add(1);
                        connection.send_opus(&mut out, sequence, timestamp, false, &SILENCE).await?;
                        last_sent = Instant::now();
                        if silent == 0 && speaking {
                            speaking = false;
                            connection.send_json(5, json!({"speaking": 0, "delay": 0, "ssrc": connection.ssrc})).await?;
                        }
                    }
                }
                _ = keepalive.tick() => {
                    // Keeps the router's UDP mapping open while nobody here talks.
                    if last_sent.elapsed() >= Duration::from_secs(5) {
                        sequence = sequence.wrapping_add(1);
                        timestamp = timestamp.wrapping_add(opus_ps5::FRAME as u32);
                        connection.send_opus(&mut out, sequence, timestamp, false, &SILENCE).await?;
                        last_sent = Instant::now();
                    }
                    let status = format!("encrypting {}, {}", connection.dave.encrypting(), connection.dave.status());
                    if status != dave_status {
                        log_msg(&format!("voice: DAVE {status}"));
                        dave_status = status;
                    }
                    if undecided > 0 {
                        log_msg(&format!("voice: {undecided} packets from unknown speakers so far"));
                        undecided = 0;
                    }
                }
                _ = levels.tick() => {
                    let mut heard_levels = self.mixer.take_levels();
                    heard_levels.retain(|(_, level)| *level > 2);
                    if my_level > 0 {
                        heard_levels.push((me, my_level));
                    }
                    let _ = self.events.send(VoiceEvent::Speaking(heard_levels));
                }
            }
        }
    }

    fn publish_participants(&self, present: &HashSet<u64>) {
        let mut participants: Vec<Participant> = present
            .iter()
            .map(|&user| Participant {
                user_id: user,
                name: gateway::user_name(&user.to_string()).unwrap_or_else(|| user.to_string()),
                muted: false,
                deafened: false,
                speaking: false,
                volume: 100,
            })
            .collect();
        participants.sort_by_key(|participant| participant.user_id);
        let _ = self.events.send(VoiceEvent::Participants(participants));
    }
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

enum Incoming {
    Json(u64, Value),
    Dave(Event),
}

/// A voice server connection after its handshake.
struct Connection {
    ws: Socket,
    udp: Arc<UdpSocket>,
    transport: rtp::Transport,
    dave: Dave,
    ssrc: u32,
    interval: Duration,
    seq: Option<u64>,
}

impl Connection {
    async fn open(server: &Server, guild: u64, channel: u64) -> Result<Self, String> {
        let url = format!("wss://{}/?v=8", server.endpoint.trim_start_matches("wss://"));
        let ws = timeout(HANDSHAKE, gateway::open(&url))
            .await
            .map_err(|_| "the voice server didn't answer".to_owned())??;
        let server_id = if guild != 0 { guild } else { channel };
        let mut connection = Self {
            ws,
            udp: Arc::new(UdpSocket::bind("0.0.0.0:0").await.map_err(|error| format!("UDP: {error}"))?),
            transport: rtp::Transport::new(&[0; 32])?,
            dave: Dave::new(server.me, channel),
            ssrc: 0,
            interval: Duration::from_secs(41),
            seq: None,
        };
        connection
            .send_json(
                0,
                json!({
                    "server_id": server_id.to_string(),
                    "user_id": server.me.to_string(),
                    "session_id": server.session_id,
                    "token": server.token,
                    "video": false,
                    "streams": [],
                    "max_dave_protocol_version": davey::DAVE_PROTOCOL_VERSION,
                }),
            )
            .await?;
        timeout(HANDSHAKE, connection.handshake())
            .await
            .map_err(|_| "the voice server took too long to connect".to_owned())??;
        Ok(connection)
    }

    async fn handshake(&mut self) -> Result<(), String> {
        let mut dave_early = vec![];
        let (mut interval, mut ready) = (None, None);
        while interval.is_none() || ready.is_none() {
            match self.receive().await? {
                Incoming::Json(8, hello) => interval = hello["heartbeat_interval"].as_f64(),
                Incoming::Json(2, data) => ready = Some(data),
                Incoming::Json(op, data) => self.learn_early(op, &data),
                Incoming::Dave(event) => dave_early.push(event),
            }
        }
        let interval = interval.unwrap_or(41_250.0).clamp(1_000.0, 300_000.0);
        self.interval = Duration::from_millis(interval as u64);
        let ready = ready.unwrap_or_default();
        self.ssrc = ready["ssrc"].as_u64().ok_or("the voice server sent no SSRC")? as u32;
        let ip: IpAddr = ready["ip"]
            .as_str()
            .ok_or("the voice server sent no address")?
            .parse()
            .map_err(|_| "the voice server sent a bad address".to_owned())?;
        let port = ready["port"].as_u64().ok_or("the voice server sent no port")? as u16;
        let modes: Vec<&str> = ready["modes"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !modes.contains(&rtp::MODE) {
            return Err(format!("the voice server offers no encryption this engine knows: {modes:?}"));
        }
        self.udp.connect((ip, port)).await.map_err(|error| format!("UDP connect: {error}"))?;
        let (address, external_port) = discover(&self.udp, self.ssrc).await?;
        log_msg(&format!("voice: server {ip}:{port}, ssrc {}, seen from outside as port {external_port}", self.ssrc));
        self.send_json(
            1,
            json!({
                "protocol": "udp",
                "codecs": [{"name": "opus", "type": "audio", "priority": 1000, "payload_type": rtp::OPUS}],
                "data": {"address": address.to_string(), "port": external_port, "mode": rtp::MODE},
            }),
        )
        .await?;
        let session = loop {
            match self.receive().await? {
                Incoming::Json(4, session) => break session,
                Incoming::Json(op, data) => self.learn_early(op, &data),
                Incoming::Dave(event) => dave_early.push(event),
            }
        };
        let key: Vec<u8> = session["secret_key"]
            .as_array()
            .ok_or("the voice server sent no key")?
            .iter()
            .filter_map(|byte| byte.as_u64().map(|byte| byte as u8))
            .collect();
        self.transport = rtp::Transport::new(&key)?;
        let version = session["dave_protocol_version"].as_u64().unwrap_or(0) as u16;
        log_msg(&format!("voice: connected, mode {}, DAVE version {version}", session["mode"]));
        let out = self.dave.start(version);
        self.send_out(out).await?;
        for event in dave_early {
            let out = self.dave.handle(event);
            self.send_out(out).await?;
        }
        Ok(())
    }

    /// Someone the voice server named while connecting.
    fn learn_early(&mut self, op: u64, data: &Value) {
        if op == 11 {
            for user in data["user_ids"].as_array().into_iter().flatten() {
                if let Some(user) = user.as_str().and_then(|id| id.parse().ok()) {
                    self.dave.recognise(user);
                }
            }
        } else if let Some(user) = data["user_id"].as_str().and_then(|id| id.parse().ok()) {
            self.dave.recognise(user);
        }
    }

    async fn send_json(&mut self, op: u64, data: Value) -> Result<(), String> {
        self.ws
            .send(Message::text(json!({"op": op, "d": data}).to_string()))
            .await
            .map_err(|error| format!("voice gateway send failed: {error}"))
    }

    async fn send_out(&mut self, out: Vec<Out>) -> Result<(), String> {
        for out in out {
            let message = match out {
                Out::Json(event) => Message::text(serde_json::to_string(&event).map_err(|error| error.to_string())?),
                Out::Binary(event) => Message::binary(
                    serenity_voice_model::serialize_binary_event(&event).map_err(|error| error.to_string())?,
                ),
            };
            self.ws.send(message).await.map_err(|error| format!("voice gateway send failed: {error}"))?;
        }
        Ok(())
    }

    async fn heartbeat(&mut self) -> Result<(), String> {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        let seq = self.seq.map_or(-1, |seq| seq as i64);
        self.send_json(3, json!({"t": nonce, "seq_ack": seq})).await
    }

    async fn send_opus(
        &mut self,
        out: &mut Vec<u8>,
        sequence: u16,
        timestamp: u32,
        marker: bool,
        opus: &[u8],
    ) -> Result<(), String> {
        let Some(payload) = self.dave.encrypt_opus(opus) else {
            return Ok(());
        };
        rtp::opus_packet(out, self.ssrc, sequence, timestamp, marker, &payload);
        self.transport.seal(out, rtp::HEADER)?;
        self.udp.send(out).await.map_err(|error| format!("voice UDP send failed: {error}"))?;
        Ok(())
    }

    /// The next message, noting its sequence number for heartbeats: v8
    /// numbers JSON in `seq`, binary messages in their first two bytes.
    async fn receive(&mut self) -> Result<Incoming, String> {
        loop {
            let message = self
                .ws
                .next()
                .await
                .ok_or("the voice server closed the connection")?
                .map_err(|error| format!("voice gateway: {error}"))?;
            match message {
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
                    if let Some(number) = value["seq"].as_u64() {
                        self.seq = Some(number);
                    }
                    let op = value["op"].as_u64().unwrap_or(u64::MAX);
                    if let Some(event) = dave_json(op, &value["d"]) {
                        return Ok(Incoming::Dave(event));
                    }
                    return Ok(Incoming::Json(op, value["d"].clone()));
                }
                Message::Binary(bytes) => {
                    let Some((number, message)) = bytes.split_first_chunk::<2>() else { continue };
                    match serenity_voice_model::deserialize_binary_event(message) {
                        Ok(event) => {
                            self.seq = Some(u64::from(u16::from_be_bytes(*number)));
                            return Ok(Incoming::Dave(event));
                        }
                        Err(error) => log_msg(&format!("voice: unknown binary message: {error}")),
                    }
                }
                Message::Close(frame) => {
                    return Err(match frame {
                        Some(frame) => format!("the voice server closed ({} {})", u16::from(frame.code), frame.reason),
                        None => "the voice server closed the connection".into(),
                    });
                }
                _ => {}
            }
        }
    }
}

/// DAVE's JSON ops, and who's connected, as the voice model knows them.
fn dave_json(op: u64, data: &Value) -> Option<Event> {
    use serenity_voice_model::payload::{
        ClientDisconnect, ClientsConnect, DaveExecuteTransition, DavePrepareEpoch, DavePrepareTransition,
    };
    let event = match op {
        11 => ClientsConnect::deserialize(data).map(Event::from),
        13 => ClientDisconnect::deserialize(data).map(Event::from),
        21 => DavePrepareTransition::deserialize(data).map(Event::from),
        22 => DaveExecuteTransition::deserialize(data).map(Event::from),
        24 => DavePrepareEpoch::deserialize(data).map(Event::from),
        _ => return None,
    };
    event.inspect_err(|error| log_msg(&format!("voice: unreadable op {op}: {error}"))).ok()
}

/// Discord's address discovery: the voice server says which address and
/// port it sees this client's UDP from.
async fn discover(udp: &UdpSocket, ssrc: u32) -> Result<(IpAddr, u16), String> {
    let mut request = [0u8; 74];
    request[..2].copy_from_slice(&1u16.to_be_bytes());
    request[2..4].copy_from_slice(&70u16.to_be_bytes());
    request[4..8].copy_from_slice(&ssrc.to_be_bytes());
    let mut answer = [0u8; 1500];
    for _ in 0..5 {
        udp.send(&request).await.map_err(|error| format!("address discovery: {error}"))?;
        let deadline = Instant::now() + Duration::from_secs(1);
        while let Ok(received) = timeout_at(deadline, udp.recv(&mut answer)).await {
            let Ok(length) = received else { continue };
            let Some(answer) = answer[..length].first_chunk::<74>() else { continue };
            if u16::from_be_bytes([answer[0], answer[1]]) != 2 {
                continue;
            }
            let address = &answer[8..72];
            let end = address.iter().position(|&byte| byte == 0).unwrap_or(address.len());
            let Some(ip) = std::str::from_utf8(&address[..end]).ok().and_then(|text| text.parse().ok()) else {
                continue;
            };
            return Ok((ip, u16::from_be_bytes([answer[72], answer[73]])));
        }
    }
    Err("the voice server didn't answer address discovery".into())
}
