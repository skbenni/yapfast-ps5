//! Wire protocol between the native PS5 app and the Yapfast voice daemon.
//!
//! One UTF-8 line per message, space separated:
//!
//! ```text
//! C <seq> <verb> [args...]     app    -> daemon
//! S <seq> <ok|err> [args...]   daemon -> app (reply to <seq>)
//! S 0 <verb> [args...]         daemon -> app (unsolicited event)
//! ```
//!
//! Arguments never contain a space: [`escape`] percent-encodes everything
//! outside `[A-Za-z0-9._-]`. Argument lists are explicit (`part_end <n>`,
//! `speaking <n> ...`) so the C++ side needs no JSON parser.

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_LINE: usize = 16 * 1024;
pub const DEFAULT_PORT: u16 = 17777;
pub const ELFLD_PORT: u16 = 9021;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub seq: u32,
    pub verb: String,
    pub args: Vec<String>,
}

impl Line {
    pub fn client(seq: u32, verb: &str, args: &[&str]) -> String {
        let mut out = String::with_capacity(32);
        out.push_str("C ");
        out.push_str(&seq.to_string());
        out.push(' ');
        out.push_str(verb);
        for arg in args {
            out.push(' ');
            out.push_str(arg);
        }
        out
    }

    pub fn reply(seq: u32, ok: bool) -> String {
        format!("S {seq} {}", if ok { "ok" } else { "err" })
    }

    pub fn error(seq: u32, code: &str, message: &str) -> String {
        format!("S {seq} err {code} {}", escape(message))
    }

    pub fn event(verb: &str, args: &[String]) -> String {
        let mut out = String::with_capacity(48);
        out.push_str("S 0 ");
        out.push_str(verb);
        for arg in args {
            out.push(' ');
            out.push_str(arg);
        }
        out
    }
}

pub fn parse(line: &str) -> Option<Line> {
    let mut tokens = line.trim_end_matches(['\r', '\n']).split(' ');
    if tokens.next()? != "C" {
        return None;
    }
    let seq = tokens.next()?.parse().ok()?;
    let verb = tokens.next()?.to_owned();
    let args = tokens.map(str::to_owned).collect();
    Some(Line { seq, verb, args })
}

pub fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-' => {
                out.push(char::from(byte));
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn unescape(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = &value[index + 1..index + 3];
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn flag(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

pub fn parse_flag(value: &str) -> bool {
    matches!(value, "1" | "true" | "on" | "yes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_a_line() {
        let line = Line::client(7, "join", &["42", "99"]);
        assert_eq!(line, "C 7 join 42 99");
        assert_eq!(
            parse(&line).unwrap(),
            Line { seq: 7, verb: "join".into(), args: vec!["42".into(), "99".into()] }
        );
    }

    #[test]
    fn rejects_foreign_lines() {
        assert!(parse("S 1 ok").is_none());
        assert!(parse("C nope status").is_none());
        assert!(parse("").is_none());
    }

    #[test]
    fn escapes_channel_names() {
        let name = "General / Voice #1 (nächtlich)";
        let escaped = escape(name);
        assert!(!escaped.contains(' '));
        assert!(!escaped.contains('/'));
        assert_eq!(unescape(&escaped), name);
        assert_eq!(escaped, "General%20%2F%20Voice%20%231%20%28n%C3%A4chtlich%29");
    }

    #[test]
    fn keeps_bad_percent_sequences() {
        assert_eq!(unescape("100%"), "100%");
        assert_eq!(unescape("%zz"), "%zz");
    }

    #[test]
    fn builds_events() {
        let line = Line::event("part", &["1".into(), "Mara".into()]);
        assert_eq!(line, "S 0 part 1 Mara");
    }
}
