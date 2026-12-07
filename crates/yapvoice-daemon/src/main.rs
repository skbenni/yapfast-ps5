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
#[cfg(feature = "ps5")]
mod ps5_audio;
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

    log_msg(&format!("voice engine: {}", voice::engine()));
    #[cfg(feature = "discord-text")]
    init_tracing();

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
        let Some(listener) = bind_or_take_over(&config).await else {
            notify("Yapfast voice", "port busy: restart the console to update the daemon");
            return;
        };
        log_msg(&format!("listening on 127.0.0.1:{}", config.port));
        #[cfg(feature = "ps5")]
        ps5_audio::probe_if_asked(&config.dir);
        #[cfg(feature = "discord-text")]
        discord_text::start_session(shared.clone(), &config.dir);
        server.serve(listener).await;
    });
}

/// Binds the IPC port. When an older daemon holds it, asks that one to
/// quit (daemons from this version on understand `quit`) and tries again,
/// so loading a new ELF updates a running daemon.
async fn bind_or_take_over(config: &Config) -> Option<tokio::net::TcpListener> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    for attempt in 0..6 {
        match tokio::net::TcpListener::bind(("127.0.0.1", config.port)).await {
            Ok(listener) => return Some(listener),
            Err(error) => log_msg(&format!(
                "bind 127.0.0.1:{} failed (attempt {}): {error}",
                config.port,
                attempt + 1
            )),
        }
        if attempt == 0 {
            match tokio::net::TcpStream::connect(("127.0.0.1", config.port)).await {
                Ok(stream) => {
                    let (reader, mut writer) = stream.into_split();
                    let hello = format!(
                        "C 1 hello {} {} updater
C 2 quit
",
                        yapvoice_proto::PROTOCOL_VERSION,
                        config.token
                    );
                    let _ = writer.write_all(hello.as_bytes()).await;
                    let mut lines = tokio::io::BufReader::new(reader).lines();
                    let answer = tokio::time::timeout(std::time::Duration::from_secs(3), async {
                        let mut seen = Vec::new();
                        while let Ok(Some(line)) = lines.next_line().await {
                            let done = line.starts_with("S 2 ") || line.starts_with("S 1 err");
                            seen.push(line);
                            if done {
                                break;
                            }
                        }
                        seen
                    })
                    .await
                    .unwrap_or_default();
                    let verdict = answer
                        .iter()
                        .find(|line| line.starts_with("S 2 ") || line.starts_with("S 1 err"))
                        .cloned()
                        .unwrap_or_else(|| "no answer".into());
                    log_msg(&format!("asked the running daemon to quit: {verdict}"));
                }
                Err(error) => log_msg(&format!("could not reach the running daemon: {error}")),
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    }
    None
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

/// Sends the voice libraries' own messages (DAVE, MLS) to the log.
#[cfg(feature = "discord-text")]
fn init_tracing() {
    struct LogWriter;
    impl std::io::Write for LogWriter {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            let text = String::from_utf8_lossy(buffer);
            let text = text.trim_end();
            if !text.is_empty() {
                log_msg(text);
            }
            Ok(buffer.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let _ = tracing_subscriber::fmt()
        .with_writer(|| LogWriter)
        .with_ansi(false)
        .without_time()
        .with_max_level(tracing::Level::INFO)
        .try_init();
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
