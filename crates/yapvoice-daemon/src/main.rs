mod config;
#[cfg(feature = "discord-text")]
mod auth_trace;
#[cfg(feature = "discord-text")]
mod discord_cookies;
#[cfg(feature = "discord-text")]
mod discord_captcha;
#[cfg(feature = "discord-text")]
mod discord_gateway;
#[cfg(feature = "discord-text")]
mod discord_store;
#[cfg(feature = "discord-text")]
mod discord_text;
mod ipc;
mod state;
mod voice;

use std::{
    fs::{File, OpenOptions},
    io::Write,
    sync::{Mutex, OnceLock, mpsc},
    time::{SystemTime, UNIX_EPOCH},
};

use config::Config;
use state::Shared;
use voice::VoiceEvent;

static LOG: OnceLock<Mutex<Option<File>>> = OnceLock::new();

fn main() {
    #[cfg(feature = "ps5")]
    use ps5_std_rt as _;

    install_panic_hook();
    notify("Yapfast voice", "daemon starting");
    let config = std::sync::Arc::new(Config::load());
    init_log(&config.log_path());
    #[cfg(feature = "discord-text")]
    discord_text::init_cookies(&config.dir);
    log_msg(&format!(
        "yapvoice-daemon {} starting, data {}",
        env!("CARGO_PKG_VERSION"),
        config.dir.display()
    ));
    notify("Yapfast voice", &format!("daemon on port {}", config.port));

    if std::env::var("YAPVOICE_BACKEND").as_deref() != Ok("discord") {
        log_msg("no Discord backend selected; running the mock voice backend");
    }

    let (events, receiver) = mpsc::channel::<VoiceEvent>();
    let shared = std::sync::Arc::new(Shared::new());
    #[cfg(feature = "discord-text")]
    auth_trace::init(shared.clone());
    {
        let shared = shared.clone();
        std::thread::spawn(move || pump(receiver, shared));
    }

    let server = ipc::Server::new(shared.clone(), config.clone(), events);
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            log_msg(&format!("tokio runtime failed: {error}"));
            notify("Yapfast voice", "runtime failed");
            return;
        }
    };

    runtime.block_on(async {
        #[cfg(feature = "discord-text")]
        discord_text::start_session(shared.clone(), &config.dir);
        let listener = match tokio::net::TcpListener::bind(("127.0.0.1", config.port)).await {
            Ok(listener) => listener,
            Err(error) => {
                log_msg(&format!("bind 127.0.0.1:{} failed: {error}", config.port));
                notify("Yapfast voice", "port busy");
                return;
            }
        };
        log_msg(&format!("listening on 127.0.0.1:{}", config.port));
        server.serve(listener).await;
    });
}

fn pump(receiver: mpsc::Receiver<VoiceEvent>, shared: std::sync::Arc<Shared>) {
    let mut last_state = state::CallState::Idle;
    while let Ok(event) = receiver.recv() {
        match event {
            VoiceEvent::State(call) => {
                if call != last_state {
                    let message = match call {
                        state::CallState::Idle => "Call ended",
                        state::CallState::Connecting => "Connecting to call",
                        state::CallState::Connected => "Call connected",
                    };
                    notify("Yapfast voice", message);
                    last_state = call;
                }
                shared.set(call);
            }
            VoiceEvent::Participants(participants) => shared.set_participants(participants),
            VoiceEvent::Speaking(levels) => shared.set_speaking(&levels),
            VoiceEvent::Error(error) => {
                log_msg(&format!("voice error: {error}"));
                notify("Yapfast voice", &error);
            }
        }
    }
}

fn init_log(path: &std::path::Path) {
    let file = OpenOptions::new().create(true).append(true).open(path).ok();
    let _ = LOG.set(Mutex::new(file));
}

pub fn log_msg(message: &str) {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let line = format!("[{stamp}] {message}");
    let _ = writeln!(std::io::stderr(), "{line}");
    if let Some(log) = LOG.get() {
        if let Ok(mut guard) = log.lock() {
            if let Some(file) = guard.as_mut() {
                let _ = writeln!(file, "{line}");
                let _ = file.flush();
            }
        }
    }
}

#[cfg(feature = "ps5")]
pub(crate) fn notify(title: &str, body: &str) {
    let _ = ps5::Toast::new(title).sub(body).send();
}

#[cfg(not(feature = "ps5"))]
pub(crate) fn notify(_title: &str, _body: &str) {}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let at = info
            .location()
            .map(|location| format!("{}:{}", location.file(), location.line()))
            .unwrap_or_default();
        log_msg(&format!("panic: {message} at {at}"));
        notify("Yapfast voice crashed", &message);
    }));
}
