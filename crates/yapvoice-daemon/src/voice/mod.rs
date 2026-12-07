use std::{env, path::Path, sync::mpsc::Sender};

use crate::{state::CallState, state::Participant};

#[cfg(feature = "discord-text")]
mod audio_io;
#[cfg(feature = "discord-text")]
mod dave;
#[cfg(feature = "discord-text")]
pub mod discord;
pub mod mock;
#[cfg(feature = "discord-text")]
mod rtp;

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

/// The real engine when this build has it, unless YAPVOICE_BACKEND=mock.
pub fn engine() -> &'static str {
    if cfg!(feature = "discord-text") && env::var("YAPVOICE_BACKEND").as_deref() != Ok("mock") {
        "discord"
    } else {
        "mock"
    }
}

pub fn from_env(dir: &Path) -> Box<dyn VoiceBackend> {
    #[cfg(feature = "discord-text")]
    if engine() == "discord" {
        return Box::new(discord::DiscordBackend::new(dir.to_path_buf()));
    }
    let _ = dir;
    Box::new(mock::MockBackend::new())
}
