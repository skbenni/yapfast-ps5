use std::{
    env,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use yapvoice_proto::DEFAULT_PORT;

pub struct Config {
    pub dir: PathBuf,
    pub port: u16,
    pub token: String,
    pub keep_call_without_app: bool,
    pub last_guild: u64,
    pub last_channel: u64,
}

impl Config {
    pub fn load() -> Self {
        let dir = base_dir();
        let _ = fs::create_dir_all(&dir);
        let token = load_or_create_token(&dir);
        let values = read_map(&dir.join("config.txt"));
        Self {
            port: env::var("YAPVOICE_PORT")
                .ok()
                .and_then(|value| value.parse().ok())
                .or_else(|| values.get("port").and_then(|value| value.parse().ok()))
                .unwrap_or(DEFAULT_PORT),
            token,
            keep_call_without_app: values
                .get("keep_call_without_app")
                .map(|value| value != "0")
                .unwrap_or(true),
            last_guild: values.get("last_guild").and_then(|v| v.parse().ok()).unwrap_or(0),
            last_channel: values.get("last_channel").and_then(|v| v.parse().ok()).unwrap_or(0),
            dir,
        }
    }

    pub fn save_last_channel(&self, guild: u64, channel: u64) {
        let path = self.dir.join("config.txt");
        let text = format!(
            "port={}\nkeep_call_without_app={}\nlast_guild={guild}\nlast_channel={channel}\n",
            self.port,
            u8::from(self.keep_call_without_app)
        );
        let _ = fs::write(path, text);
    }

    pub fn log_path(&self) -> PathBuf {
        self.dir.join("yapvoice.log")
    }

    pub fn last_channel_public(&self) -> (u64, u64) {
        (self.last_guild, self.last_channel)
    }
}

pub fn base_dir() -> PathBuf {
    if let Ok(dir) = env::var("YAPVOICE_DIR") {
        return PathBuf::from(dir);
    }
    if Path::new("/data").exists() {
        return PathBuf::from("/data/yapfast");
    }
    env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join("yapfast-data")
}

fn read_map(path: &Path) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            if let Some((key, value)) = line.split_once('=') {
                map.insert(key.trim().to_owned(), value.trim().to_owned());
            }
        }
    }
    map
}

fn load_or_create_token(dir: &Path) -> String {
    let path = dir.join("token");
    if let Ok(token) = fs::read_to_string(&path) {
        let token = token.trim().to_owned();
        if token.len() >= 32 {
            return token;
        }
    }
    let token = random_hex();
    let _ = fs::write(&path, format!("{token}\n"));
    token
}

fn random_hex() -> String {
    let mut bytes = [0u8; 32];
    if let Ok(mut file) = File::open("/dev/urandom") {
        if file.read_exact(&mut bytes).is_ok() {
            return hex(&bytes);
        }
    }
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default()
        ^ u128::from(std::process::id()) << 64;
    let mut state = seed;
    for byte in &mut bytes {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *byte = (state >> 33) as u8;
    }
    hex(&bytes)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
