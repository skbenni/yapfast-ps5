use std::{
    io::Write,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
};

use cookie_store::{CookieStore, RawCookie};
use reqwest::header::HeaderValue;
use url::Url;

#[derive(Default)]
pub struct Jar {
    store: Mutex<CookieStore>,
    file: Mutex<Option<PathBuf>>,
}

static JAR: LazyLock<Arc<Jar>> = LazyLock::new(Arc::default);

pub fn jar() -> Arc<Jar> {
    JAR.clone()
}

pub fn keep_in(file: PathBuf, skip_persistence: bool) {
    if skip_persistence {
        return;
    }
    match std::fs::File::open(&file) {
        Ok(saved) => {
            if let Ok(store) = cookie_store::serde::json::load(std::io::BufReader::new(saved)) {
                *JAR.store.lock().unwrap() = store;
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {}
    }
    *JAR.file.lock().unwrap() = Some(file);
}

impl Jar {
    fn save(&self, store: &CookieStore) {
        let Some(file) = self.file.lock().unwrap().clone() else {
            return;
        };
        let _ = write(&file, store);
    }
}

fn write(file: &std::path::Path, store: &CookieStore) -> std::io::Result<()> {
    let partial = file.with_extension("partial");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut writer = std::io::BufWriter::new(options.open(&partial)?);
    cookie_store::serde::json::save(store, &mut writer).map_err(std::io::Error::other)?;
    writer.flush()?;
    drop(writer);
    std::fs::rename(partial, file)
}

impl reqwest::cookie::CookieStore for Jar {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let cookies: Vec<RawCookie<'static>> = headers
            .filter_map(|header| header.to_str().ok())
            .filter_map(|header| RawCookie::parse(header.to_owned()).ok())
            .collect();
        if cookies.is_empty() {
            return;
        }
        let mut store = self.store.lock().unwrap();
        store.store_response_cookies(cookies.into_iter(), url);
        self.save(&store);
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        let store = self.store.lock().unwrap();
        let cookies = store
            .get_request_values(url)
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        if cookies.is_empty() {
            return None;
        }
        HeaderValue::from_str(&cookies).ok()
    }
}

#[cfg(test)]
mod tests {
    use reqwest::cookie::CookieStore as _;

    use super::*;

    #[test]
    fn sends_only_cookies_for_their_domain_and_scheme() {
        let jar = Jar::default();
        let api = Url::parse("https://discord.com/api/v9/users/@me").unwrap();
        jar.set_cookies(
            &mut [
                HeaderValue::from_static(
                    "__dcfduid=device; Max-Age=31536000; Path=/; Secure; HttpOnly",
                ),
                HeaderValue::from_static("__cf_bm=bot; Path=/; Domain=discord.com; Secure"),
            ]
            .iter(),
            &api,
        );
        let sent = jar.cookies(&api).unwrap().to_str().unwrap().to_owned();
        assert!(sent.contains("__dcfduid=device"));
        assert!(sent.contains("__cf_bm=bot"));
        assert!(jar
            .cookies(&Url::parse("https://example.com/").unwrap())
            .is_none());
        assert!(jar
            .cookies(&Url::parse("http://discord.com/api/v9").unwrap())
            .is_none());
    }

    #[test]
    fn saves_persistent_cookies_for_the_next_daemon_start() {
        let file =
            std::env::temp_dir().join(format!("yapvoice-cookies-{}.json", std::process::id()));
        let jar = Jar::default();
        *jar.file.lock().unwrap() = Some(file.clone());
        let api = Url::parse("https://discord.com/api/v9/users/@me").unwrap();
        jar.set_cookies(
            &mut [
                HeaderValue::from_static("__dcfduid=device; Max-Age=31536000; Path=/; Secure"),
                HeaderValue::from_static("session=gone; Path=/; Secure"),
            ]
            .iter(),
            &api,
        );
        let saved = std::fs::read_to_string(&file).unwrap();
        let store =
            cookie_store::serde::json::load(std::io::BufReader::new(saved.as_bytes())).unwrap();
        std::fs::remove_file(&file).unwrap();
        let names: Vec<_> = store
            .get_request_values(&api)
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names, ["__dcfduid"]);
    }
}
