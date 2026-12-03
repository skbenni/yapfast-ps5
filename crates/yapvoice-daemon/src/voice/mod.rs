use std::{env, sync::mpsc::Sender};

use crate::{state::CallState, state::Participant};

pub mod discord;
pub mod mock;

#[derive(Debug, Clone)]
pub enum VoiceEvent {
    State(CallState),
    Participants(Vec<Participant>),
    Speaking(Vec<(u64, u8)>),
    #[allow(dead_code)]
    Error(String),
}

pub trait VoiceBackend: Send {
    fn join(&mut self, guild: u64, channel: u64, events: Sender<VoiceEvent>) -> Result<(), String>;
    fn leave(&mut self) -> Result<(), String>;
    fn set_muted(&mut self, muted: bool) -> Result<(), String>;
    fn set_deafened(&mut self, deafened: bool) -> Result<(), String>;
    fn set_volume(&mut self, user_id: u64, volume: u8) -> Result<(), String>;
}

pub fn from_env() -> Box<dyn VoiceBackend> {
    match env::var("YAPVOICE_BACKEND").as_deref() {
        Ok("discord") => Box::new(discord::DiscordBackend::new()),
        _ => Box::new(mock::MockBackend::new()),
    }
}
