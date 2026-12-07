//! Sound on the PS5: the system's audio output and microphone libraries,
//! loaded at run time with `dlopen`, since the payload SDK ships no stubs
//! for the microphone.
//!
//! `probe` finds out on the console what a payload may use: it plays a short
//! tone through each output port and records from each microphone type,
//! logging every result. It runs once when `/data/yapfast/audio-probe`
//! exists at start, and removes that file.

use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::Path,
    time::{Duration, Instant},
};

use crate::{log_msg, notify};

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn getpid() -> c_int;
    fn kernel_get_ucred_authid(pid: c_int) -> u64;
    fn kernel_set_ucred_authid(pid: c_int, authid: u64) -> i32;
    fn kernel_get_ucred_caps(pid: c_int, caps: *mut u8) -> i32;
    fn kernel_set_ucred_caps(pid: c_int, caps: *const u8) -> i32;
    fn kernel_get_ucred_attrs(pid: c_int, attrs: *mut u8) -> i32;
    fn kernel_set_ucred_attrs(pid: c_int, attrs: *const u8) -> i32;
}

/// Process identities a microphone may be opened as: this process's own,
/// then system ones. The PS5 refuses a payload's identity (0x809b0081).
const AUTHIDS: [(u64, &str); 5] = [
    (0, "own"),
    (0x4801_0000_0000_0013, "debug"),
    (0x4800_0000_0000_0007, "shellcore"),
    (0x4800_0000_0001_0003, "shellui"),
    (0x4800_0000_0000_0010, "system"),
];

/// Gives the process full capabilities and tries each identity until
/// `try_open` succeeds; keeps that identity. Returns its name.
pub fn with_mic_identity(mut try_open: impl FnMut() -> i32) -> Result<(&'static str, i32), i32> {
    let pid = unsafe { getpid() };
    let own = unsafe { kernel_get_ucred_authid(pid) };
    let mut caps = [0u8; 16];
    unsafe { kernel_get_ucred_caps(pid, caps.as_mut_ptr()) };
    log_msg(&format!("mic: pid {pid} authid 0x{own:016x} caps {caps:02x?}"));
    let full = [0xffu8; 16];
    let result = unsafe { kernel_set_ucred_caps(pid, full.as_ptr()) };
    log_msg(&format!("mic: full caps -> {result}"));
    // Some permission bits live in the credential's attributes; open them too.
    let mut attrs = [0u8; 32];
    unsafe { kernel_get_ucred_attrs(pid, attrs.as_mut_ptr()) };
    log_msg(&format!("mic: attrs {attrs:02x?}"));
    let full_attrs = [0xffu8; 32];
    let attrs_result = unsafe { kernel_set_ucred_attrs(pid, full_attrs.as_ptr()) };
    log_msg(&format!("mic: full attrs -> {attrs_result}"));
    let mut last = 0;
    for (authid, name) in AUTHIDS {
        let authid = if authid == 0 { own } else { authid };
        let set = unsafe { kernel_set_ucred_authid(pid, authid) };
        let handle = try_open();
        log_msg(&format!("mic: as {name} (0x{authid:016x}, set {set}) -> 0x{handle:08x}"));
        if handle >= 0 {
            return Ok((name, handle));
        }
        last = handle;
    }
    unsafe { kernel_set_ucred_authid(pid, own) };
    Err(last)
}

const RTLD_LAZY: c_int = 1;

/// The user every PS5 system port accepts.
pub const SYSTEM_USER: i32 = 0xff;

/// sceAudioOut's port types.
pub const PORT_MAIN: i32 = 0;
pub const PORT_BGM: i32 = 1;
pub const PORT_VOICE: i32 = 2;
pub const PORT_PERSONAL: i32 = 3;

/// sceAudioOut's sample formats.
pub const FORMAT_S16_MONO: u32 = 0;
pub const FORMAT_S16_STEREO: u32 = 1;

fn last_error() -> String {
    unsafe {
        let text = dlerror();
        if text.is_null() {
            "unknown".into()
        } else {
            CStr::from_ptr(text).to_string_lossy().into_owned()
        }
    }
}

/// A loaded system library.
pub struct Library(*mut c_void);

unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl Library {
    pub fn open(name: &str) -> Result<Self, String> {
        let path = CString::new(name).map_err(|_| "bad library name".to_owned())?;
        let handle = unsafe { dlopen(path.as_ptr(), RTLD_LAZY) };
        if handle.is_null() {
            Err(format!("dlopen {name}: {}", last_error()))
        } else {
            Ok(Self(handle))
        }
    }

    /// The address of `symbol`, as a function pointer of type `T`.
    ///
    /// # Safety
    /// `T` must be the symbol's real signature.
    pub unsafe fn get<T: Copy>(&self, symbol: &str) -> Result<T, String> {
        let name = CString::new(symbol).map_err(|_| "bad symbol name".to_owned())?;
        let address = unsafe { dlsym(self.0, name.as_ptr()) };
        if address.is_null() {
            return Err(format!("dlsym {symbol}: {}", last_error()));
        }
        assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&address) })
    }
}

type OutInit = unsafe extern "C" fn() -> c_int;
type OutOpen = unsafe extern "C" fn(i32, i32, i32, u32, u32, u32) -> c_int;
type OutOutput = unsafe extern "C" fn(i32, *const c_void) -> c_int;
type OutClose = unsafe extern "C" fn(i32) -> c_int;
type InOpen = unsafe extern "C" fn(i32, u32, u32, u32, u32, u32) -> c_int;
type InInput = unsafe extern "C" fn(i32, *mut c_void) -> c_int;
type InClose = unsafe extern "C" fn(i32) -> c_int;
type UserInit = unsafe extern "C" fn(*const c_void) -> c_int;
type UserGet = unsafe extern "C" fn(*mut i32) -> c_int;
// sceUserServiceGetLoginUserIdList fills a struct of 4 user ids.
type UserList = unsafe extern "C" fn(*mut [i32; 4]) -> c_int;

/// Every user the console lists as logged in, for ports that want a real one.
pub fn login_users() -> Vec<i32> {
    let Ok(library) = Library::open("libSceUserService.sprx") else {
        return Vec::new();
    };
    unsafe {
        if let Ok(init) = library.get::<UserInit>("sceUserServiceInitialize") {
            let _ = init(std::ptr::null());
        }
        for name in ["sceUserServiceGetLoginUserIdList", "sceUserServiceGetRegisteredUserIdList"] {
            if let Ok(list) = library.get::<UserList>(name) {
                let mut ids = [-1i32; 4];
                let result = list(&mut ids);
                log_msg(&format!("audio probe: {name} -> 0x{result:08x}, ids {ids:08x?}"));
                if result == 0 {
                    let found: Vec<i32> = ids.into_iter().filter(|&id| id > 0).collect();
                    if !found.is_empty() {
                        return found;
                    }
                }
            }
        }
    }
    Vec::new()
}

/// The signed-in user in front of the console, for ports that belong to one.
pub fn foreground_user() -> Result<i32, String> {
    let library = Library::open("libSceUserService.sprx")?;
    unsafe {
        if let Ok(init) = library.get::<UserInit>("sceUserServiceInitialize") {
            let _ = init(std::ptr::null());
        }
        let mut user = -1;
        for name in ["sceUserServiceGetForegroundUser", "sceUserServiceGetInitialUser"] {
            if let Ok(get) = library.get::<UserGet>(name) {
                let result = get(&mut user);
                log_msg(&format!("audio probe: {name} -> 0x{result:08x}, user 0x{user:x}"));
                if result == 0 && user > 0 {
                    return Ok(user);
                }
            }
        }
    }
    Err("no signed-in user".into())
}

/// Runs the probe if its trigger file is there.
pub fn probe_if_asked(dir: &Path) {
    let trigger = dir.join("audio-probe");
    if !trigger.exists() {
        return;
    }
    let _ = std::fs::remove_file(&trigger);
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(3));
        probe();
    });
}

fn probe() {
    log_msg("audio probe: ===== start =====");
    let user = match foreground_user() {
        Ok(user) => user,
        Err(error) => {
            log_msg(&format!("audio probe: {error}; using the system user"));
            SYSTEM_USER
        }
    };
    probe_output(user);
    probe_input(user);
    log_msg("audio probe: ===== end =====");
    notify("Yapfast voice", "Audio test finished");
}

fn probe_output(user: i32) {
    let library = match Library::open("libSceAudioOut.sprx") {
        Ok(library) => library,
        Err(error) => return log_msg(&format!("audio probe: {error}")),
    };
    let calls = unsafe {
        (
            library.get::<OutInit>("sceAudioOutInit"),
            library.get::<OutOpen>("sceAudioOutOpen"),
            library.get::<OutOutput>("sceAudioOutOutput"),
            library.get::<OutClose>("sceAudioOutClose"),
        )
    };
    let (Ok(init), Ok(open), Ok(output), Ok(close)) = calls else {
        return log_msg("audio probe: sceAudioOut functions missing");
    };
    let result = unsafe { init() };
    log_msg(&format!("audio probe: sceAudioOutInit -> 0x{result:08x}"));
    const GRAIN: usize = 256;
    let mut tone = vec![0i16; GRAIN * 2];
    for (port, port_user, name, pitch) in [
        (PORT_VOICE, user, "voice", 440.0f32),
        (PORT_PERSONAL, user, "personal", 550.0),
        (PORT_MAIN, SYSTEM_USER, "main", 660.0),
        (PORT_BGM, SYSTEM_USER, "bgm", 880.0),
    ] {
        notify("Yapfast voice", &format!("Audio test: {name} port"));
        let handle = unsafe { open(port_user, port, 0, GRAIN as u32, 48_000, FORMAT_S16_STEREO) };
        log_msg(&format!(
            "audio probe: open {name} port (user 0x{port_user:x}) -> 0x{handle:08x}"
        ));
        if handle < 0 {
            continue;
        }
        // 0.8 s of the tone, then a little silence.
        let mut phase = 0.0f32;
        let started = Instant::now();
        let mut failures = 0;
        let frames = 48_000 * 8 / 10 / GRAIN;
        for frame in 0..frames + 10 {
            for sample in 0..GRAIN {
                let value = if frame < frames {
                    (phase * std::f32::consts::TAU).sin() * 9_000.0
                } else {
                    0.0
                };
                phase = (phase + pitch / 48_000.0).fract();
                tone[sample * 2] = value as i16;
                tone[sample * 2 + 1] = value as i16;
            }
            if unsafe { output(handle, tone.as_ptr().cast()) } < 0 {
                failures += 1;
            }
        }
        unsafe {
            output(handle, std::ptr::null());
            close(handle);
        }
        log_msg(&format!(
            "audio probe: {name} port played {} ms ({failures} failed writes)",
            started.elapsed().as_millis()
        ));
        std::thread::sleep(Duration::from_millis(400));
    }
}

fn probe_input(user: i32) {
    let library = match Library::open("libSceAudioIn.sprx") {
        Ok(library) => library,
        Err(error) => return log_msg(&format!("audio probe: {error}")),
    };
    let calls = unsafe {
        (
            library.get::<InOpen>("sceAudioInOpen"),
            library.get::<InInput>("sceAudioInInput"),
            library.get::<InClose>("sceAudioInClose"),
        )
    };
    let (Ok(open), Ok(input), Ok(close)) = calls else {
        return log_msg("audio probe: sceAudioIn functions missing");
    };
    for symbol in [
        "sceAudioInInit", "sceAudioInHqOpen", "sceAudioInExtOpen", "sceAudioInOpenEx",
        "sceAudioInGetHandleStatusInfo", "sceAudioInSetUserMute", "sceAudioInGetSilentState",
    ] {
        let found = unsafe { library.get::<OutInit>(symbol) }.is_ok();
        log_msg(&format!("audio probe: {symbol}: {}", if found { "present" } else { "missing" }));
    }
    if let Ok(init) = unsafe { library.get::<OutInit>("sceAudioInInit") } {
        let result = unsafe { init() };
        log_msg(&format!("audio probe: sceAudioInInit -> 0x{result:08x}"));
    }
    notify("Yapfast voice", "Audio test: talk into your microphone now");
    // The valid HqOpen parameters (grain 128, 48 kHz, format 2), tried under
    // each kernel identity with full capabilities and attributes.
    if let Ok(hq_open) = unsafe { library.get::<InOpen>("sceAudioInHqOpen") } {
        let opened = with_mic_identity(|| unsafe { hq_open(user, 0, 0, 128, 48_000, 2) });
        match opened {
            Ok((name, handle)) => {
                log_msg(&format!("audio probe: microphone OPENED as {name}!"));
                notify("Yapfast voice", "Microphone open! Say something.");
                let mut buffer = vec![0i16; 128];
                let (mut peak, mut count) = (0i32, 0usize);
                let started = Instant::now();
                while started.elapsed() < Duration::from_secs(3) {
                    if unsafe { input(handle, buffer.as_mut_ptr().cast()) } >= 0 {
                        for &sample in &buffer {
                            peak = peak.max(i32::from(sample).abs());
                            count += 1;
                        }
                    } else {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                unsafe { close(handle) };
                log_msg(&format!("audio probe: captured {count} samples, peak {peak}"));
            }
            Err(code) => log_msg(&format!("audio probe: no identity opened the microphone (last 0x{code:08x})")),
        }
    }

    // The logged-in users the console reports, which may differ from the
    // initial/foreground one a background process sees.
    let logins = login_users();
    log_msg(&format!("audio probe: login users {logins:08x?}"));

    // sceAudioInHqOpen reaches the microphone from a background process where
    // the plain open is refused (0x809b0081). It demands a 128-sample grain at
    // 48 kHz; its format is the plain open's. Reverse-engineered by the
    // AnyPS5 / SharpProspero / KytyPS5 projects.
    if let Ok(hq_open) = unsafe { library.get::<InOpen>("sceAudioInHqOpen") } {
        for &owner in logins.iter().chain(&[user, SYSTEM_USER]) {
            for format in [FORMAT_S16_MONO, 2] {
                let handle = unsafe { hq_open(owner, 0, 0, 128, 48_000, format) };
                log_msg(&format!(
                    "audio probe: sceAudioInHqOpen user 0x{owner:x} grain 128 48000 Hz format {format} -> 0x{handle:08x}"
                ));
                if handle < 0 {
                    continue;
                }
                log_msg("audio probe: sceAudioInHqOpen OPENED the microphone!");
                notify("Yapfast voice", "Microphone open! Say something.");
                let mut buffer = vec![0i16; 128];
                let (mut peak, mut rms_sum, mut count, mut failures) = (0i32, 0f64, 0usize, 0);
                let started = Instant::now();
                while started.elapsed() < Duration::from_secs(3) {
                    if unsafe { input(handle, buffer.as_mut_ptr().cast()) } < 0 {
                        failures += 1;
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    for &sample in &buffer {
                        peak = peak.max(i32::from(sample).abs());
                        rms_sum += f64::from(sample) * f64::from(sample);
                        count += 1;
                    }
                }
                unsafe { close(handle) };
                let rms = if count > 0 { (rms_sum / count as f64).sqrt() } else { 0.0 };
                log_msg(&format!(
                    "audio probe: sceAudioInHqOpen captured {count} samples, peak {peak}, rms {rms:.0}, {failures} failed reads"
                ));
            }
        }
    }

    let mut tries = Vec::new();
    for owner in logins.iter().copied().chain([user, SYSTEM_USER, 0]) {
        for kind in [0u32, 1, 2, 3, 4] {
            for (rate, grain) in [(16_000u32, 256u32), (48_000, 256), (48_000, 960)] {
                tries.push((owner, kind, rate, grain));
            }
        }
    }
    let mut seen = 0;
    for (owner, kind, rate, grain) in tries {
        let handle = unsafe { open(owner, kind, 0, grain, rate, FORMAT_S16_MONO) };
        if handle < 0 {
            if seen < 60 {
                log_msg(&format!(
                    "audio probe: microphone user 0x{owner:x} type {kind} {rate} Hz grain {grain} -> 0x{handle:08x}"
                ));
            }
            seen += 1;
            continue;
        }
        let name = format!("user 0x{owner:x} type {kind} {rate} Hz grain {grain}");
        log_msg(&format!("audio probe: microphone {name} OPENED -> 0x{handle:08x}"));
        let mut buffer = vec![0i16; grain as usize * 2];
        let mut peak = 0i32;
        let mut sum = 0f64;
        let mut count = 0usize;
        let mut failures = 0;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(3) {
            let read = unsafe { input(handle, buffer.as_mut_ptr().cast()) };
            if read < 0 {
                failures += 1;
                if failures > 20 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            for &sample in &buffer[..grain as usize] {
                peak = peak.max(i32::from(sample).abs());
                sum += f64::from(sample) * f64::from(sample);
                count += 1;
            }
        }
        unsafe { close(handle) };
        let rms = if count > 0 { (sum / count as f64).sqrt() } else { 0.0 };
        log_msg(&format!(
            "audio probe: microphone {name}: {count} samples in {} ms, peak {peak}, rms {rms:.0}, {failures} failed reads",
            started.elapsed().as_millis()
        ));
        break;
    }
}
