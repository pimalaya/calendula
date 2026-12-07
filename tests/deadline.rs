//! # Network deadlines
//!
//! The built binary checking a CalDAV account whose server accepts the
//! connection and never answers, in plain text and over TLS: the check
//! fails its row about one minute later instead of waiting for ever.
//! Moved out of the unit tests, which bind no socket.

#![cfg(feature = "caldav")]

mod common;

use std::{
    io::Read,
    net::TcpListener,
    path::Path,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use tempfile::TempDir;

use crate::common::{MADE_UP, TOKEN_VAR, failure, json, write_config};

/// The shortest a failed check may take: the one-minute deadline, less
/// what a slow start costs.
const AT_LEAST: Duration = Duration::from_secs(55);

/// The longest the test waits for the binary before killing it.
const AT_MOST: Duration = Duration::from_secs(150);

/// A server accepting every connection, reading what comes and never
/// writing, and the port it listens on.
fn silent_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };

            thread::spawn(move || {
                let mut buf = [0; 1024];
                while stream.read(&mut buf).is_ok_and(|n| n > 0) {}
            });
        }
    });

    port
}

/// Runs `calendula --json account check` against `config`, killing it
/// once [`AT_MOST`] passed, and returns its output and how long it ran.
fn check(config: &Path) -> (Output, Duration) {
    let home = config.parent().unwrap();
    let start = Instant::now();

    let mut child = Command::new(env!("CARGO_BIN_EXE_calendula"))
        .arg("-c")
        .arg(config)
        .args(["--json", "account", "check"])
        .env(TOKEN_VAR, MADE_UP)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env_remove("XDG_CONFIG_DIRS")
        .env_remove("all_proxy")
        .env_remove("ALL_PROXY")
        .env_remove("https_proxy")
        .env_remove("HTTPS_PROXY")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > AT_MOST {
            child.kill().unwrap();
            let out = child.wait_with_output().unwrap();
            panic!("still running after {AT_MOST:?}: {}", failure(&out));
        }

        thread::sleep(Duration::from_millis(100));
    }

    let out = child.wait_with_output().unwrap();
    (out, start.elapsed())
}

/// Fails unless the check of `home` failed its `caldav` row, uncoded,
/// after the one-minute deadline and before [`AT_MOST`].
fn assert_deadline(home: &str) {
    let dir = TempDir::new().unwrap();
    let lines = format!("caldav.home = \"{home}\"\ncaldav.auth = \"none\"");
    let config = write_config(dir.path(), "a", &lines);

    let (out, elapsed) = check(&config);
    let report = json(&out, 3);
    let row = &report["accounts"][0]["backends"][0];

    assert_eq!(row["backend"], "caldav", "{report}");
    assert_eq!(row["ok"], false, "{report}");
    assert!(row["code"].is_null(), "{report}");
    assert!(elapsed >= AT_LEAST, "failed after {elapsed:?}: {report}");
}

/// A server that reads the PROPFIND and never answers fails the check
/// at the read deadline.
#[test]
fn a_silent_server_fails_the_check_at_the_read_deadline() {
    let port = silent_server();
    assert_deadline(&format!("http://127.0.0.1:{port}/alice/"));
}

/// A server that never answers the ClientHello fails the check at the
/// handshake deadline.
#[test]
fn a_silent_tls_server_fails_the_check_at_the_handshake_deadline() {
    let port = silent_server();
    assert_deadline(&format!("https://127.0.0.1:{port}/alice/"));
}
