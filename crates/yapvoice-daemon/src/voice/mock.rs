use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use crate::{
    state::{CallState, Participant},
    voice::{VoiceBackend, VoiceEvent},
};

pub struct MockBackend {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    muted: bool,
    volumes: Arc<Mutex<Vec<(u64, u8)>>>,
}

impl MockBackend {
    pub fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
            muted: true,
            volumes: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.stop = Arc::new(AtomicBool::new(false));
    }
}

impl VoiceBackend for MockBackend {
    fn join(&mut self, guild: u64, channel: u64, events: Sender<VoiceEvent>) -> Result<(), String> {
        self.halt();
        let stop = self.stop.clone();
        let volumes = self.volumes.clone();
        let muted = self.muted;
        let _ = guild; // 0 for a call in a direct message
        if channel == 0 {
            return Err("mock backend needs a channel".into());
        }
        self.worker = Some(thread::spawn(move || {
            thread::sleep(Duration::from_millis(350));
            if stop.load(Ordering::SeqCst) {
                return;
            }
            let participants = vec![
                Participant {
                    user_id: 1001,
                    name: "Mara".into(),
                    muted: false,
                    deafened: false,
                    speaking: false,
                    volume: 100,
                },
                Participant {
                    user_id: 1002,
                    name: "Jonas (PS5)".into(),
                    muted,
                    deafened: false,
                    speaking: false,
                    volume: 100,
                },
                Participant {
                    user_id: 1003,
                    name: "Kai".into(),
                    muted: false,
                    deafened: false,
                    speaking: false,
                    volume: 100,
                },
            ];
            let _ = events.send(VoiceEvent::Participants(participants));
            let _ = events.send(VoiceEvent::State(CallState::Connected));

            let mut tick = 0u64;
            while !stop.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(700));
                let speaking_user = [1001, 1003, 1002][(tick % 3) as usize];
                let level = 40 + (tick * 17 % 60) as u8;
                let _ = events.send(VoiceEvent::Speaking(vec![(speaking_user, level)]));
                if tick % 8 == 0 {
                    let volumes = volumes.lock().map(|v| v.clone()).unwrap_or_default();
                    let parts = vec![
                        Participant {
                            user_id: 1001,
                            name: "Mara".into(),
                            muted: false,
                            deafened: false,
                            speaking: speaking_user == 1001,
                            volume: volume_of(&volumes, 1001),
                        },
                        Participant {
                            user_id: 1002,
                            name: "Jonas (PS5)".into(),
                            muted,
                            deafened: false,
                            speaking: speaking_user == 1002,
                            volume: volume_of(&volumes, 1002),
                        },
                        Participant {
                            user_id: 1003,
                            name: "Kai".into(),
                            muted: false,
                            deafened: false,
                            speaking: speaking_user == 1003,
                            volume: volume_of(&volumes, 1003),
                        },
                    ];
                    let _ = events.send(VoiceEvent::Participants(parts));
                }
                tick += 1;
            }
        }));
        Ok(())
    }

    fn leave(&mut self) -> Result<(), String> {
        self.halt();
        Ok(())
    }

    fn set_muted(&mut self, muted: bool) -> Result<(), String> {
        self.muted = muted;
        Ok(())
    }

    fn set_deafened(&mut self, deafened: bool) -> Result<(), String> {
        let _ = deafened;
        Ok(())
    }

    fn set_volume(&mut self, user_id: u64, volume: u8) -> Result<(), String> {
        if let Ok(mut volumes) = self.volumes.lock() {
            if let Some(entry) = volumes.iter_mut().find(|(id, _)| *id == user_id) {
                entry.1 = volume;
            } else {
                volumes.push((user_id, volume));
            }
        }
        Ok(())
    }
}

fn volume_of(volumes: &[(u64, u8)], user_id: u64) -> u8 {
    volumes.iter().find(|(id, _)| *id == user_id).map(|(_, v)| *v).unwrap_or(100)
}

