use std::sync::mpsc::Sender;

use crate::voice::{VoiceBackend, VoiceEvent};

/// Placeholder for the real Discord voice engine.
///
/// Yapfast's Discord voice path is portable: `crates/yapfast-discord/src/`
/// holds `call_connection.rs` (signalling over the voice gateway, UDP,
/// encryption), `dave.rs` (DAVE E2EE), `rtp/` (packets) and `opus.rs`.
/// It is linked into this daemon in the next milestone; see the README's
/// "Voice engine port" section for the exact file-by-file mapping.
pub struct DiscordBackend;

impl DiscordBackend {
    pub fn new() -> Self {
        Self
    }

    fn unsupported<T>(&self) -> Result<T, String> {
        Err("Discord voice backend is not linked in this build".into())
    }
}

impl VoiceBackend for DiscordBackend {
    fn join(&mut self, _guild: u64, _channel: u64, _events: Sender<VoiceEvent>) -> Result<(), String> {
        self.unsupported()
    }

    fn leave(&mut self) -> Result<(), String> {
        self.unsupported()
    }

    fn set_muted(&mut self, _muted: bool) -> Result<(), String> {
        self.unsupported()
    }

    fn set_deafened(&mut self, _deafened: bool) -> Result<(), String> {
        self.unsupported()
    }

    fn set_volume(&mut self, _user_id: u64, _volume: u8) -> Result<(), String> {
        self.unsupported()
    }
}
