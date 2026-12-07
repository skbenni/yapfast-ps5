use std::time::Duration;

use futures_util::{stream::FuturesUnordered, StreamExt};
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use crate::{auth_trace as trace, discord_text::uuid};

const WAIT: Duration = Duration::from_secs(10 * 60);
const REQUEST_WAIT: Duration = Duration::from_secs(10);
const MAX_CONNECTIONS: usize = 16;
const MOST: usize = 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Captcha {
    pub sitekey: String,
    pub rqdata: Option<String>,
    pub rqtoken: Option<String>,
    pub session_id: Option<String>,
}

impl Captcha {
    pub fn from_body(body: &Value) -> Option<Self> {
        if !body["captcha_key"].is_array() || body["captcha_service"] != "hcaptcha" {
            return None;
        }
        let text = |key: &str| body[key].as_str().map(str::to_owned);
        Some(Self {
            sitekey: text("captcha_sitekey")?,
            rqdata: text("captcha_rqdata"),
            rqtoken: text("captcha_rqtoken"),
            session_id: text("captcha_session_id"),
        })
    }

    pub fn headers<'a>(&'a self, solution: &'a str) -> Vec<(&'static str, &'a str)> {
        let mut headers = vec![("X-Captcha-Key", solution)];
        if let Some(rqtoken) = &self.rqtoken {
            headers.push(("X-Captcha-Rqtoken", rqtoken));
        }
        if let Some(session) = &self.session_id {
            headers.push(("X-Captcha-Session-Id", session));
        }
        headers
    }
}

pub struct Page {
    pub url: String,
    path: String,
    html: String,
    listener: TcpListener,
}

impl Page {
    pub async fn serve(captcha: &Captcha) -> Result<Self, String> {
        let on_console = std::path::Path::new("/data").is_dir();
        let host = if on_console { "0.0.0.0" } else { "127.0.0.1" };
        let listener = TcpListener::bind((host, 0)).await.map_err(|error| {
            trace::log(&format!("captcha page bind on {host} FAILED: {error}"));
            "Could not show the captcha".to_owned()
        })?;
        let port = listener
            .local_addr()
            .map_err(|_| "Could not show the captcha".to_owned())?
            .port();
        let path = format!("/captcha/{}", uuid(0).replace('-', ""));
        let address = if on_console {
            local_ip()
        } else {
            "127.0.0.1".to_owned()
        };
        let url = format!("http://{address}:{port}{path}");
        trace::log(&format!(
            "captcha page listening on {host}:{port} (phone opens {address}); sitekey {}",
            captcha.sitekey
        ));
        Ok(Self {
            html: page(captcha),
            url,
            path,
            listener,
        })
    }

    pub async fn solution(&self) -> Result<String, String> {
        tokio::time::timeout(WAIT, async {
            let mut requests = FuturesUnordered::new();
            loop {
                tokio::select! {
                    connection = self.listener.accept(), if requests.len() < MAX_CONNECTIONS => {
                        let (stream, peer) = connection
                            .map_err(|_| "The captcha page stopped listening".to_owned())?;
                        trace::log(&format!("captcha page: connection from {peer}"));
                        requests.push(self.answer(stream));
                    }
                    Some(answer) = requests.next() => match answer {
                        Ok(Some(solution)) => return Ok(solution),
                        Ok(None) => {}
                        Err(error) => trace::log(&format!("page request failed: {error}")),
                    },
                }
            }
        })
        .await
        .map_err(|_| "Nobody solved the captcha in time. Try again.".to_owned())?
    }

    async fn answer(&self, mut stream: TcpStream) -> Result<Option<String>, String> {
        let (head, body) = tokio::time::timeout(REQUEST_WAIT, read(&mut stream))
            .await
            .map_err(|_| "no request came".to_owned())??;
        let mut words = head.split(' ');
        let (method, path) = (words.next(), words.next());
        trace::log(&format!(
            "captcha page: {} {} ({} body bytes) agent {}",
            method.unwrap_or("?"),
            path.map(|p| if p.starts_with(self.path.as_str()) { p.replacen(self.path.as_str(), "/captcha/<id>", 1) } else { p.to_owned() }).unwrap_or_default(),
            body.len(),
            trace::short(header_value(&head, "user-agent").unwrap_or("?"), 120)
        ));
        let report = format!("{}/log", self.path);
        if method == Some("POST") && path == Some(report.as_str()) {
            let text = String::from_utf8_lossy(&body[..body.len().min(4096)]).into_owned();
            trace::log(&format!("PHONE says: {}", trace::short(&text, 700)));
            respond(&mut stream, "204 No Content", "text/plain", b"").await?;
            return Ok(None);
        }
        if path != Some(self.path.as_str()) {
            respond(&mut stream, "404 Not Found", "text/plain", b"").await?;
            return Ok(None);
        }
        let body = String::from_utf8_lossy(&body);
        match method {
            Some("GET") => {
                respond(
                    &mut stream,
                    "200 OK",
                    "text/html; charset=utf-8",
                    self.html.as_bytes(),
                )
                .await?;
                Ok(None)
            }
            Some("POST") if !body.trim().is_empty() => {
                respond(&mut stream, "204 No Content", "text/plain", b"").await?;
                Ok(Some(body.trim().to_owned()))
            }
            _ => {
                respond(&mut stream, "400 Bad Request", "text/plain", b"").await?;
                Ok(None)
            }
        }
    }
}

pub struct TokenPage {
    pub url: String,
    path: String,
    listener: TcpListener,
}

impl TokenPage {
    pub async fn serve() -> Result<Self, String> {
        let on_console = std::path::Path::new("/data").is_dir();
        let host = if on_console { "0.0.0.0" } else { "127.0.0.1" };
        let listener = TcpListener::bind((host, 0))
            .await
            .map_err(|_| "Could not open the token page".to_owned())?;
        let port = listener
            .local_addr()
            .map_err(|_| "Could not open the token page".to_owned())?
            .port();
        let path = format!("/login/token/{}", uuid(0).replace('-', ""));
        let address = if on_console {
            local_ip()
        } else {
            "127.0.0.1".to_owned()
        };
        let url = format!("http://{address}:{port}{path}");
        Ok(Self {
            url,
            path,
            listener,
        })
    }

    pub async fn token(&self) -> Result<String, String> {
        tokio::time::timeout(WAIT, async {
            let mut requests = FuturesUnordered::new();
            loop {
                tokio::select! {
                    connection = self.listener.accept(), if requests.len() < MAX_CONNECTIONS => {
                        let (stream, peer) = connection
                            .map_err(|_| "The token page stopped listening".to_owned())?;
                        trace::log(&format!("token page: connection from {peer}"));
                        requests.push(self.answer(stream));
                    }
                    Some(answer) = requests.next() => match answer {
                        Ok(Some(token)) => return Ok(token),
                        Ok(None) => {}
                        Err(error) => trace::log(&format!("page request failed: {error}")),
                    },
                }
            }
        })
        .await
        .map_err(|_| "The token page timed out. Try again.".to_owned())?
    }

    async fn answer(&self, mut stream: TcpStream) -> Result<Option<String>, String> {
        let (head, body) = tokio::time::timeout(REQUEST_WAIT, read(&mut stream))
            .await
            .map_err(|_| "no request came".to_owned())??;
        let mut words = head.split(' ');
        let (method, path) = (words.next(), words.next());
        trace::log(&format!(
            "token page: {} {} ({} body bytes) agent {}",
            method.unwrap_or("?"),
            if path == Some(self.path.as_str()) { "/token/<id>" } else { path.unwrap_or("") },
            body.len(),
            trace::short(header_value(&head, "user-agent").unwrap_or("?"), 120)
        ));
        if path != Some(self.path.as_str()) {
            respond(&mut stream, "404 Not Found", "text/plain", b"").await?;
            return Ok(None);
        }
        match method {
            Some("GET") => {
                respond(
                    &mut stream,
                    "200 OK",
                    "text/html; charset=utf-8",
                    token_form().as_bytes(),
                )
                .await?;
                Ok(None)
            }
            Some("POST") if !body.is_empty() && body.len() <= 12 * 1024 => {
                let token = url::form_urlencoded::parse(&body)
                    .find(|(name, _)| name == "token")
                    .map(|(_, value)| value.into_owned())
                    .filter(|token| {
                        !token.trim().is_empty()
                            && token.len() <= 4096
                            && !token.chars().any(char::is_whitespace)
                    });
                let Some(token) = token else {
                    respond(
                        &mut stream,
                        "400 Bad Request",
                        "text/html; charset=utf-8",
                        token_error().as_bytes(),
                    )
                    .await?;
                    return Ok(None);
                };
                respond(
                    &mut stream,
                    "200 OK",
                    "text/html; charset=utf-8",
                    token_received().as_bytes(),
                )
                .await?;
                Ok(Some(token))
            }
            _ => {
                respond(&mut stream, "400 Bad Request", "text/plain", b"").await?;
                Ok(None)
            }
        }
    }
}

fn token_form() -> String {
    r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta name="referrer" content="no-referrer"><title>Yapfast Discord token login</title><style>body{margin:0;min-height:100vh;display:grid;place-items:center;background:#1e1f22;color:#dbdee1;font:16px system-ui,sans-serif}.card{width:min(520px,calc(100vw - 40px));padding:32px;border-radius:18px;background:#2b2d31;box-sizing:border-box}h1{font-size:22px;margin:0 0 10px}p{color:#b5bac1;line-height:1.5}input{box-sizing:border-box;width:100%;padding:14px;border:1px solid #4e5058;border-radius:8px;background:#1e1f22;color:#f2f3f5;font:15px monospace}button{margin-top:16px;padding:12px 20px;border:0;border-radius:8px;background:#5865f2;color:white;font-weight:700;font-size:15px}#note{min-height:24px;margin-top:16px}</style><main class="card"><h1>Link Discord to Yapfast</h1><p>Paste your Discord token. It is sent only to the Yapfast daemon on your local network and is checked before it is saved.</p><form method="post"><input type="password" name="token" autocomplete="off" autocapitalize="off" spellcheck="false" maxlength="4096" placeholder="Discord token" required><button type="submit">Check and link</button></form></main></html>"#.to_owned()
}

fn token_error() -> String {
    "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>Yapfast</title><p>That token format is invalid. Return to the token page and try again.</p></html>".to_owned()
}

fn token_received() -> String {
    "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><meta name=\"referrer\" content=\"no-referrer\"><title>Yapfast</title><p>Token received. Return to Yapfast while Discord checks it.</p></html>".to_owned()
}

fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn local_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("8.8.8.8:80")?;
            Ok(socket.local_addr()?.ip().to_string())
        })
        .unwrap_or_else(|_| "127.0.0.1".to_owned())
}

async fn read(stream: &mut TcpStream) -> Result<(String, Vec<u8>), String> {
    let mut request = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|_| "the request ended early".to_owned())?;
        if read == 0 {
            return Err("the request ended early".to_owned());
        }
        request.extend_from_slice(&chunk[..read]);
        if request.len() > MOST {
            return Err("the request is too large".to_owned());
        }
        if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&request[..end]).into_owned();
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if request.len() - end - 4 >= length {
                let body = request.split_off(end + 4);
                return Ok((head, body));
            }
        }
    }
}

async fn respond(
    stream: &mut TcpStream,
    status: &str,
    kind: &str,
    body: &[u8],
) -> Result<(), String> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|_| "could not answer the captcha page".to_owned())?;
    stream
        .write_all(body)
        .await
        .map_err(|_| "could not answer the captcha page".to_owned())?;
    stream
        .shutdown()
        .await
        .map_err(|_| "could not answer the captcha page".to_owned())?;
    Ok(())
}

fn page(captcha: &Captcha) -> String {
    let script = |value: &str| {
        serde_json::to_string(value)
            .unwrap_or_default()
            .replace("</", "<\\/")
    };
    let rqdata = captcha.rqdata.as_deref().map_or("null".to_owned(), script);
    let api = "render=explicit&onload=ready&recaptchacompat=off&host=discord.com";
    format!(
        r#"<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<title>Discord Captcha - Yapfast</title>
<style>
  body {{ margin: 0; min-height: 100vh; display: flex; flex-direction: column;
    align-items: center; justify-content: center; gap: 16px;
    background: #1e1f22; color: #dbdee1; font: 15px system-ui, sans-serif; }}
  h1 {{ font-size: 20px; margin: 0; }}
  p {{ margin: 0; color: #b5bac1; }}
</style>
<h1>Discord Captcha</h1>
<p id="note">Discord wants to check you're a person before continuing.</p>
<div id="captcha"></div>
<script>
  const sitekey = {sitekey};
  const rqdata = {rqdata};
  const note = document.getElementById("note");
  function report(text) {{
    try {{ fetch(location.pathname + "/log", {{ method: "POST", body: String(text).slice(0, 3000) }}); }} catch (e) {{}}
  }}
  report("page opened: host=" + location.host + " secure=" + window.isSecureContext +
         " agent=" + navigator.userAgent + " lang=" + navigator.language);
  window.addEventListener("error", (event) => report("page error: " + event.message + " at " +
         (event.filename || "") + ":" + (event.lineno || "")));
  window.addEventListener("unhandledrejection", (event) => report("page rejection: " + event.reason));
  setTimeout(() => {{ if (!window.hcaptcha) report("hcaptcha script NOT loaded after 15 s (blocked or offline?)"); }}, 15000);
  function failed(code) {{
    report("hcaptcha error: " + code);
    note.textContent = "hCaptcha error: " + code;
  }}
  function ready() {{
    report("hcaptcha script loaded; rendering (rqdata " + (rqdata ? "yes" : "no") + ")");
    try {{
      const id = hcaptcha.render("captcha", {{
        sitekey, theme: "dark", callback: solved,
        "error-callback": failed,
        "expired-callback": () => report("hcaptcha: answer expired before it was sent"),
        "chalexpired-callback": () => report("hcaptcha: challenge expired"),
        "open-callback": () => report("hcaptcha: challenge opened"),
        "close-callback": () => report("hcaptcha: challenge closed without an answer"),
      }});
      if (rqdata) hcaptcha.setData(id, {{ rqdata }});
      report("hcaptcha rendered (widget " + id + ")");
    }} catch (error) {{
      report("hcaptcha render threw: " + error);
    }}
  }}
  async function solved(solution) {{
    report("hcaptcha solved: answer " + solution.length + " chars");
    note.textContent = "Sending it to Yapfast...";
    try {{
      const answer = await fetch(location.pathname, {{ method: "POST", body: solution }});
      note.textContent = answer.ok
        ? "Done. You can close this page and go back to Yapfast."
        : "Yapfast didn't take it. Try again in Yapfast.";
    }} catch {{
      note.textContent = "Yapfast stopped waiting. Try again in Yapfast.";
    }}
  }}
</script>
<script src="https://js.hcaptcha.com/1/api.js?{api}" async defer></script>
</html>
"#,
        sitekey = script(&captcha.sitekey),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn captcha() -> Captcha {
        Captcha::from_body(&json!({
            "captcha_key": ["captcha-required"],
            "captcha_service": "hcaptcha",
            "captcha_sitekey": "a9b5fb07-92ff-493f-86fe-352a2803b3df",
            "captcha_rqdata": "data</script>",
            "captcha_rqtoken": "token",
            "captcha_session_id": "session",
        }))
        .unwrap()
    }

    #[test]
    fn reads_discords_captcha() {
        let captcha = captcha();
        assert_eq!(captcha.rqdata.as_deref(), Some("data</script>"));
        assert_eq!(
            captcha.headers("solved"),
            [
                ("X-Captcha-Key", "solved"),
                ("X-Captcha-Rqtoken", "token"),
                ("X-Captcha-Session-Id", "session"),
            ]
        );
        assert!(Captcha::from_body(&json!({"captcha_key": ["x"]})).is_none());
    }

    #[tokio::test]
    async fn serves_the_page_and_takes_the_solution() {
        let page = Page::serve(&captcha()).await.unwrap();
        let path = page.path.clone();
        let address = std::net::SocketAddr::from((
            [127, 0, 0, 1],
            page.listener.local_addr().unwrap().port(),
        ));
        let solution = tokio::spawn(async move { page.solution().await });

        let mut stream = TcpStream::connect(address).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: test\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.unwrap();
        let html = String::from_utf8_lossy(&answer);
        assert!(html.contains("host=discord.com"), "{html}");
        assert!(html.contains(r#""data<\/script>""#), "{html}");

        let mut stream = TcpStream::connect(address).await.unwrap();
        let request =
            format!("POST {path} HTTP/1.1\r\nHost: test\r\nContent-Length: 6\r\n\r\nsolved");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.unwrap();
        assert!(answer.starts_with(b"HTTP/1.1 204 No Content\r\n"));
        assert_eq!(solution.await.unwrap().unwrap(), "solved");
    }

    #[allow(deprecated)]
    #[tokio::test]
    async fn serves_a_token_form_and_returns_its_value_without_echoing_it() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let page = TokenPage::serve().await.unwrap();
        let url = page.url.clone();
        let token = tokio::spawn(async move { page.token().await });
        let client = reqwest::Client::new();
        let html = client.get(&url).send().await.unwrap().text().await.unwrap();
        assert!(html.contains("name=\"token\""));
        assert!(html.contains("type=\"password\""));

        let submitted = "abc.def_123-Token";
        let response = client
            .post(&url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(format!("token={submitted}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let confirmation = response.text().await.unwrap();
        assert!(confirmation.contains("Token received"));
        assert!(!confirmation.contains(submitted));
        assert_eq!(token.await.unwrap().unwrap(), submitted);
    }
}
