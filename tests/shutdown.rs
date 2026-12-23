//! The real program must end when it is told to stop, also while the console (stdin) stays open as in Pterodactyl.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    addr: String,
    _dir: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start() -> Server {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rusttogether"))
        .arg("serve")
        .current_dir(dir.path())
        .env("RT_BIND", "127.0.0.1:0")
        .env("RT_DATA_DIR", dir.path().join("data"))
        .env("RT_CACHE_DIR", dir.path().join("cache"))
        .env("RT_AUTO_UPDATE", "false")
        .env("NO_COLOR", "1")
        .env_remove("RUST_LOG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let addr = lines
        .by_ref()
        .map_while(Result::ok)
        .find_map(|l| l.split("listening on ").nth(1).map(|a| a.trim().to_string()))
        .expect("server starts");
    // keep reading, so that the program never blocks on a full pipe
    std::thread::spawn(move || lines.map_while(Result::ok).for_each(drop));
    Server { child, addr, _dir: dir }
}

fn stop(s: &mut Server, signal: &str) -> Option<(bool, Duration)> {
    let from = Instant::now();
    assert!(Command::new("kill").args([signal, &s.child.id().to_string()]).status().unwrap().success());
    while from.elapsed() < Duration::from_secs(12) {
        if let Some(status) = s.child.try_wait().unwrap() {
            return Some((status.success(), from.elapsed()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

#[test]
fn stops_while_the_console_stays_open() {
    for signal in ["-INT", "-TERM"] {
        let mut s = start();
        s.child.stdin.as_mut().unwrap().write_all(b"help\n").unwrap();
        let (ok, took) = stop(&mut s, signal).unwrap_or_else(|| panic!("{signal}: still running"));
        assert!(ok && took < Duration::from_secs(3), "{signal}: {ok} after {took:?}");
    }
}

#[test]
fn an_unfinished_request_does_not_hold_up_the_stop() {
    let mut s = start();
    let mut c = TcpStream::connect(&s.addr).unwrap();
    c.write_all(b"POST /auth/logout HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{").unwrap();
    let mut d = TcpStream::connect(&s.addr).unwrap();
    d.write_all(b"PATCH /api/setup HTTP/1.1\r\nHost: loc").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let (ok, took) = stop(&mut s, "-TERM").expect("still running");
    assert!(ok && took < Duration::from_secs(8), "{ok} after {took:?}");
}
