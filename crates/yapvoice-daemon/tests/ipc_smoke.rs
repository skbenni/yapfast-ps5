use std::{
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

fn connect_with_retry(port: u16, seconds: u64) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => return stream,
            Err(error) => {
                if Instant::now() >= deadline {
                    panic!("could not connect to daemon on port {port}: {error}");
                }
                sleep(Duration::from_millis(50));
            }
        }
    }
}

fn read_until(reader: &mut BufReader<TcpStream>, needle: &str, seconds: u64) -> String {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut seen = String::new();
    while Instant::now() < deadline {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        seen.push_str(&line);
        if line.contains(needle) {
            break;
        }
    }
    seen
}

#[test]
fn joins_and_leaves_a_call() {
    let dir = std::env::temp_dir().join(format!("yapvoice-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let port = 17991u16;

    let mut child = Command::new(env!("CARGO_BIN_EXE_yapvoice-daemon"))
        .env("YAPVOICE_DIR", &dir)
        .env("YAPVOICE_BACKEND", "mock")
        .env("YAPVOICE_PORT", port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn daemon");

    let token_path = dir.join("token");
    let mut token = String::new();
    for _ in 0..50 {
        if let Ok(value) = std::fs::read_to_string(&token_path) {
            token = value.trim().to_owned();
            if !token.is_empty() {
                break;
            }
        }
        sleep(Duration::from_millis(100));
    }
    assert!(!token.is_empty(), "daemon did not write a token");

    let stream = connect_with_retry(port, 5);
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);

    writeln!(writer, "C 1 hello 2 {token} test").unwrap();
    let welcome = read_until(&mut reader, "S 1 ok", 5);
    assert!(welcome.contains("S 1 ok"), "welcome missing: {welcome}");

    writeln!(writer, "C 2 join 42 99 Test%20Call").unwrap();
    let joined = read_until(&mut reader, "S 2 ok", 5);
    assert!(joined.contains("S 2 ok"), "join refused: {joined}");

    let events = read_until(&mut reader, "state connected", 5);
    assert!(events.contains("state connected"), "no connected state: {events}");

    writeln!(writer, "C 3 mute 0").unwrap();
    let muted = read_until(&mut reader, "S 3 ok", 5);
    assert!(muted.contains("S 3 ok"), "mute refused: {muted}");

    writeln!(writer, "C 4 leave").unwrap();
    let left = read_until(&mut reader, "S 4 ok", 5);
    assert!(left.contains("S 4 ok"), "leave refused: {left}");

    drop(writer);
    let _ = child.kill();
    let output = child.wait_with_output().expect("daemon output");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panic"), "daemon panicked: {stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn call_survives_app_disconnect() {
    let dir = std::env::temp_dir().join(format!("yapvoice-persist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let port = 17992u16;

    let mut child = Command::new(env!("CARGO_BIN_EXE_yapvoice-daemon"))
        .env("YAPVOICE_DIR", &dir)
        .env("YAPVOICE_BACKEND", "mock")
        .env("YAPVOICE_PORT", port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn daemon");

    let mut token = String::new();
    for _ in 0..50 {
        if let Ok(value) = std::fs::read_to_string(dir.join("token")) {
            token = value.trim().to_owned();
            if !token.is_empty() {
                break;
            }
        }
        sleep(Duration::from_millis(100));
    }
    assert!(!token.is_empty(), "daemon did not write a token");

    let stream = connect_with_retry(port, 5);
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    writeln!(writer, "C 1 hello 2 {token} app").unwrap();
    assert!(read_until(&mut reader, "S 1 ok", 5).contains("S 1 ok"));
    writeln!(writer, "C 2 join 42 99 Test%20Call").unwrap();
    assert!(read_until(&mut reader, "S 2 ok", 5).contains("S 2 ok"));
    assert!(read_until(&mut reader, "state connected", 5).contains("state connected"));

    drop(writer);
    drop(reader);
    sleep(Duration::from_millis(600));

    assert!(child.try_wait().expect("daemon status").is_none(), "daemon exited with the app");

    let stream = connect_with_retry(port, 5);
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    writeln!(writer, "C 10 hello 2 {token} app-again").unwrap();
    let backlog = read_until(&mut reader, "state connected", 5);
    assert!(backlog.contains("S 10 ok"), "welcome missing: {backlog}");
    assert!(
        backlog.contains("state connected 42 99"),
        "call did not survive the app closing: {backlog}"
    );

    writeln!(writer, "C 11 leave").unwrap();
    assert!(read_until(&mut reader, "S 11 ok", 5).contains("S 11 ok"));

    drop(writer);
    let _ = child.kill();
    let output = child.wait_with_output().expect("daemon output");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panic"), "daemon panicked: {stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn refuses_an_app_of_another_protocol_version() {
    let dir = std::env::temp_dir().join(format!("yapvoice-version-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let port = 17993u16;

    let mut child = Command::new(env!("CARGO_BIN_EXE_yapvoice-daemon"))
        .env("YAPVOICE_DIR", &dir)
        .env("YAPVOICE_BACKEND", "mock")
        .env("YAPVOICE_PORT", port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn daemon");

    let mut token = String::new();
    for _ in 0..50 {
        if let Ok(value) = std::fs::read_to_string(dir.join("token")) {
            token = value.trim().to_owned();
            if !token.is_empty() {
                break;
            }
        }
        sleep(Duration::from_millis(100));
    }
    assert!(!token.is_empty(), "daemon did not write a token");

    let stream = connect_with_retry(port, 5);
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    writeln!(writer, "C 1 hello 1 {token} old-app").unwrap();
    let answer = read_until(&mut reader, "S 1 err", 5);
    assert!(answer.contains("S 1 err version"), "old app not refused: {answer}");

    let stream = connect_with_retry(port, 5);
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    writeln!(writer, "C 1 hello 2 wrong-token app").unwrap();
    let answer = read_until(&mut reader, "S 1 err", 5);
    assert!(answer.contains("S 1 err auth"), "bad token not refused: {answer}");

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_new_daemon_takes_the_port_over() {
    let dir = std::env::temp_dir().join(format!("yapvoice-takeover-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let port = 17994u16;
    let spawn = || {
        Command::new(env!("CARGO_BIN_EXE_yapvoice-daemon"))
            .env("YAPVOICE_DIR", &dir)
            .env("YAPVOICE_BACKEND", "mock")
            .env("YAPVOICE_PORT", port.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn daemon")
    };
    let mut old = spawn();
    let _ = connect_with_retry(port, 5);
    sleep(Duration::from_millis(300));
    let mut new = spawn();
    let deadline = Instant::now() + Duration::from_secs(10);
    let exited = loop {
        if let Ok(Some(status)) = old.try_wait() {
            break Some(status);
        }
        if Instant::now() >= deadline {
            break None;
        }
        sleep(Duration::from_millis(100));
    };
    assert!(exited.is_some(), "old daemon did not quit");
    sleep(Duration::from_millis(1500));
    assert!(new.try_wait().unwrap().is_none(), "new daemon did not keep running");
    let token = std::fs::read_to_string(dir.join("token")).unwrap();
    let stream = connect_with_retry(port, 5);
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    writeln!(writer, "C 1 hello 2 {} app", token.trim()).unwrap();
    assert!(read_until(&mut reader, "S 1 ok", 5).contains("S 1 ok"));
    let _ = new.kill();
    let _ = new.wait();
    let _ = old.kill();
    let _ = std::fs::remove_dir_all(&dir);
}
