use std::{
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use tokio::sync::broadcast;
use yapvoice_proto::{Line, escape, flag};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    Idle,
    Connecting,
    Connected,
}

impl CallState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Participant {
    pub user_id: u64,
    pub name: String,
    pub muted: bool,
    pub deafened: bool,
    pub speaking: bool,
    pub volume: u8,
}

#[derive(Default)]
struct Inner {
    state: Option<CallState>,
    guild: u64,
    channel: u64,
    channel_name: String,
    muted: bool,
    deafened: bool,
    since: Option<u64>,
    participants: Vec<Participant>,
}

pub struct Shared {
    inner: Mutex<Inner>,
    events: broadcast::Sender<String>,
}

impl Shared {
    pub fn new() -> Self {
        let (events, _) = broadcast::channel(16384);
        Self {
            inner: Mutex::new(Inner { state: Some(CallState::Idle), ..Inner::default() }),
            events,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.events.subscribe()
    }

    pub fn snapshot(&self) -> Vec<String> {
        let inner = self.lock();
        let mut lines = vec![state_line(&inner)];
        push_participant_lines(&inner, &mut lines);
        // Which voice engine runs: the app says so while it is only the mock.
        let engine = if std::env::var("YAPVOICE_BACKEND").as_deref() == Ok("discord") {
            "discord"
        } else {
            "mock"
        };
        lines.push(Line::event("voice_engine", &[engine.to_owned()]));
        lines
    }

    pub fn set(self: &Self, state: CallState) {
        let mut inner = self.lock();
        if inner.state == Some(state) {
            return;
        }
        inner.state = Some(state);
        if state == CallState::Connected && inner.since.is_none() {
            inner.since = Some(now());
        }
        if state == CallState::Idle {
            inner.since = None;
            inner.channel_name.clear();
            inner.participants.clear();
        }
        let line = state_line(&inner);
        drop(inner);
        self.emit(line);
        if state == CallState::Idle {
            self.emit(Line::event("part_end", &["0".to_owned()]));
        }
    }

    pub fn set_call(&self, guild: u64, channel: u64, name: &str) {
        let mut inner = self.lock();
        inner.guild = guild;
        inner.channel = channel;
        inner.channel_name = name.to_owned();
        inner.state = Some(CallState::Connecting);
        inner.since = None;
        let line = state_line(&inner);
        drop(inner);
        self.emit(line);
    }

    pub fn set_participants(&self, participants: Vec<Participant>) {
        let mut inner = self.lock();
        inner.participants = participants;
        let mut lines = Vec::new();
        push_participant_lines(&inner, &mut lines);
        drop(inner);
        for line in lines {
            self.emit(line);
        }
    }

    pub fn set_speaking(&self, levels: &[(u64, u8)]) {
        {
            let mut inner = self.lock();
            for participant in &mut inner.participants {
                if let Some((_, level)) = levels.iter().find(|(id, _)| *id == participant.user_id) {
                    participant.speaking = *level > 0;
                } else {
                    participant.speaking = false;
                }
            }
        }
        let mut args = vec![levels.len().to_string()];
        args.extend(levels.iter().map(|(id, level)| format!("{id}:{level}")));
        self.emit(Line::event("speaking", &args));
    }

    pub fn set_muted(&self, muted: bool) {
        self.lock().muted = muted;
        self.emit_self_state();
    }

    pub fn set_deafened(&self, deafened: bool) {
        self.lock().deafened = deafened;
        self.emit_self_state();
    }

    pub fn set_volume(&self, user_id: u64, volume: u8) {
        let mut inner = self.lock();
        if let Some(participant) = inner.participants.iter_mut().find(|p| p.user_id == user_id) {
            participant.volume = volume;
        }
        let line = state_line(&inner);
        drop(inner);
        self.emit(line);
    }

    fn emit_self_state(&self) {
        let inner = self.lock();
        let line = state_line(&inner);
        drop(inner);
        self.emit(line);
    }

    fn emit(&self, line: String) {
        let _ = self.events.send(line);
    }

    #[allow(dead_code)]
    pub fn publish(&self, verb: &str, args: &[String]) {
        let encoded = args.iter().map(|value| escape(value)).collect::<Vec<_>>();
        self.emit(Line::event(verb, &encoded));
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poison| poison.into_inner())
    }
}

fn state_line(inner: &Inner) -> String {
    let state = inner.state.unwrap_or(CallState::Idle);
    Line::event(
        "state",
        &[
            state.as_str().to_owned(),
            inner.guild.to_string(),
            inner.channel.to_string(),
            escape(&inner.channel_name),
            flag(inner.muted).to_owned(),
            flag(inner.deafened).to_owned(),
            inner.since.unwrap_or(0).to_string(),
        ],
    )
}

fn push_participant_lines(inner: &Inner, lines: &mut Vec<String>) {
    for participant in &inner.participants {
        lines.push(Line::event(
            "part",
            &[
                participant.user_id.to_string(),
                escape(&participant.name),
                flag(participant.muted).to_owned(),
                flag(participant.deafened).to_owned(),
                flag(participant.speaking).to_owned(),
                participant.volume.to_string(),
            ],
        ));
    }
    lines.push(Line::event("part_end", &[inner.participants.len().to_string()]));
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}
