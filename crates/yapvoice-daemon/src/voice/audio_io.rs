//! A call's sound on the console: everyone's voice mixed into the system's
//! main audio port, and the microphone read in 20 ms frames.
//! Off the PS5 the output only keeps time and there is no microphone.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use opus_ps5::FRAME;

/// Samples a channel the output takes at once.
const GRAIN: usize = 256;
/// A speaker starts playing with this much queued (stereo samples), 60 ms,
/// which rides over network jitter.
const START: usize = FRAME * 2 * 3;
/// More than this queued (300 ms) drops the oldest, so delay can't build.
const MAX_QUEUE: usize = FRAME * 2 * 15;

struct Track {
    queue: VecDeque<i16>,
    playing: bool,
    /// The loudest sample played lately, for the speaking ring.
    peak: i32,
}

#[derive(Default)]
pub struct Mixer {
    tracks: Mutex<HashMap<u64, Track>>,
    volumes: Mutex<HashMap<u64, u8>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Mixer {
    /// Queues `pcm` (stereo, interleaved) from `user`.
    pub fn push(&self, user: u64, pcm: &[i16]) {
        let mut tracks = lock(&self.tracks);
        let track = tracks
            .entry(user)
            .or_insert_with(|| Track { queue: VecDeque::new(), playing: false, peak: 0 });
        track.queue.extend(pcm.iter().copied());
        while track.queue.len() > MAX_QUEUE {
            track.queue.pop_front();
        }
    }

    pub fn set_volume(&self, user: u64, volume: u8) {
        lock(&self.volumes).insert(user, volume);
    }

    pub fn clear(&self) {
        lock(&self.tracks).clear();
    }

    /// Mixes the next `out.len() / 2` stereo samples.
    pub fn mix(&self, out: &mut [i16]) {
        let mut sum = vec![0i32; out.len()];
        let volumes = lock(&self.volumes).clone();
        let mut tracks = lock(&self.tracks);
        for (user, track) in tracks.iter_mut() {
            if !track.playing {
                if track.queue.len() < START {
                    continue;
                }
                track.playing = true;
            }
            let gain = i32::from(*volumes.get(user).unwrap_or(&100));
            let mut peak = 0;
            for slot in sum.iter_mut() {
                let Some(sample) = track.queue.pop_front() else {
                    // Ran dry: wait for a cushion again.
                    track.playing = false;
                    break;
                };
                let sample = i32::from(sample) * gain / 100;
                peak = peak.max(sample.abs());
                *slot += sample;
            }
            track.peak = track.peak.max(peak);
        }
        for (slot, value) in out.iter_mut().zip(sum) {
            *slot = value.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        }
    }

    /// Who was heard since the last call, 0–100, and forgets it.
    pub fn take_levels(&self) -> Vec<(u64, u8)> {
        let mut tracks = lock(&self.tracks);
        tracks
            .iter_mut()
            .map(|(&user, track)| {
                let level = (track.peak * 100 / 6000).min(100) as u8;
                track.peak = 0;
                (user, level)
            })
            .collect()
    }
}

/// Plays the mixer until `stop` is set.
pub fn start_output(mixer: Arc<Mixer>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        #[cfg(feature = "ps5")]
        if let Err(error) = ps5::play(&mixer, &stop) {
            crate::log_msg(&format!("voice: no sound output: {error}"));
        }
        #[cfg(not(feature = "ps5"))]
        {
            let mut buffer = vec![0i16; GRAIN * 2];
            while !stop.load(Ordering::SeqCst) {
                mixer.mix(&mut buffer);
                std::thread::sleep(Duration::from_millis((GRAIN * 1000 / 48_000) as u64));
            }
        }
    });
}

/// Reads the microphone in 20 ms mono frames at 48 kHz into `frames` until
/// `stop` is set. Err when no microphone can be opened.
pub fn start_microphone(
    frames: tokio::sync::mpsc::Sender<Vec<i16>>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    #[cfg(feature = "ps5")]
    {
        let microphone = ps5::Microphone::open()?;
        std::thread::spawn(move || microphone.run(&frames, &stop));
        Ok(())
    }
    #[cfg(not(feature = "ps5"))]
    {
        let _ = (frames, stop);
        Err("no microphone off the console".into())
    }
}

#[cfg(feature = "ps5")]
mod ps5 {
    use super::*;
    use crate::ps5_audio::{
        FORMAT_S16_MONO, FORMAT_S16_STEREO, Library, PORT_MAIN, SYSTEM_USER, foreground_user,
    };

    type OutInit = unsafe extern "C" fn() -> i32;
    type OutOpen = unsafe extern "C" fn(i32, i32, i32, u32, u32, u32) -> i32;
    type OutOutput = unsafe extern "C" fn(i32, *const std::ffi::c_void) -> i32;
    type OutClose = unsafe extern "C" fn(i32) -> i32;
    type InOpen = unsafe extern "C" fn(i32, u32, u32, u32, u32, u32) -> i32;
    type InInput = unsafe extern "C" fn(i32, *mut std::ffi::c_void) -> i32;
    type InClose = unsafe extern "C" fn(i32) -> i32;

    pub fn play(mixer: &Mixer, stop: &AtomicBool) -> Result<(), String> {
        let library = Library::open("libSceAudioOut.sprx")?;
        let (init, open, output, close) = unsafe {
            (
                library.get::<OutInit>("sceAudioOutInit")?,
                library.get::<OutOpen>("sceAudioOutOpen")?,
                library.get::<OutOutput>("sceAudioOutOutput")?,
                library.get::<OutClose>("sceAudioOutClose")?,
            )
        };
        unsafe { init() };
        let handle = unsafe { open(SYSTEM_USER, PORT_MAIN, 0, GRAIN as u32, 48_000, FORMAT_S16_STEREO) };
        if handle < 0 {
            return Err(format!("sceAudioOutOpen 0x{handle:08x}"));
        }
        crate::log_msg("voice: sound output open");
        let mut buffer = vec![0i16; GRAIN * 2];
        while !stop.load(Ordering::SeqCst) {
            mixer.mix(&mut buffer);
            // Blocks until the port takes the grain: this paces the loop.
            if unsafe { output(handle, buffer.as_ptr().cast()) } < 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        unsafe {
            output(handle, std::ptr::null());
            close(handle);
        }
        crate::log_msg("voice: sound output closed");
        Ok(())
    }

    pub struct Microphone {
        _library: Library,
        handle: i32,
        rate: u32,
        input: InInput,
        close: InClose,
    }

    impl Microphone {
        pub fn open() -> Result<Self, String> {
            let library = Library::open("libSceAudioIn.sprx")?;
            let (open, input, close) = unsafe {
                (
                    library.get::<InOpen>("sceAudioInOpen")?,
                    library.get::<InInput>("sceAudioInInput")?,
                    library.get::<InClose>("sceAudioInClose")?,
                )
            };
            let user = foreground_user().unwrap_or(SYSTEM_USER);
            let mut last = 0;
            for (kind, rate) in [(0u32, 48_000u32), (0, 16_000), (2, 16_000), (1, 48_000)] {
                let handle = unsafe { open(user, kind, 0, GRAIN as u32, rate, FORMAT_S16_MONO) };
                if handle >= 0 {
                    crate::log_msg(&format!("voice: microphone open (type {kind}, {rate} Hz)"));
                    return Ok(Self { _library: library, handle, rate, input, close });
                }
                last = handle;
            }
            Err(format!("the console refused the microphone (0x{last:08x})"))
        }

        pub fn run(self, frames: &tokio::sync::mpsc::Sender<Vec<i16>>, stop: &AtomicBool) {
            let mut grain = vec![0i16; GRAIN];
            let mut frame = Vec::with_capacity(FRAME);
            let step = (48_000 / self.rate) as usize;
            while !stop.load(Ordering::SeqCst) {
                if unsafe { (self.input)(self.handle, grain.as_mut_ptr().cast()) } < 0 {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                for (index, &sample) in grain.iter().enumerate() {
                    if step == 1 {
                        frame.push(sample);
                    } else {
                        // 16 kHz to 48 kHz, in straight lines between samples.
                        let next = grain.get(index + 1).copied().unwrap_or(sample);
                        for part in 0..step {
                            let mixed = i32::from(sample)
                                + (i32::from(next) - i32::from(sample)) * part as i32 / step as i32;
                            frame.push(mixed as i16);
                        }
                    }
                    if frame.len() == FRAME {
                        // A full queue drops the frame rather than delaying the next.
                        let _ = frames.try_send(std::mem::replace(&mut frame, Vec::with_capacity(FRAME)));
                    }
                }
            }
            unsafe { (self.close)(self.handle) };
            crate::log_msg("voice: microphone closed");
        }
    }
}
