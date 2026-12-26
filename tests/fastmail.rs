//! # Fastmail live suite
//!
//! The binary against Fastmail's CalDAV server, on the CalDAV section of
//! config.sample.toml pointed at Fastmail's root with a made-up Basic
//! password, Fastmail's CalDAV server taking Basic only. Only a browser
//! consent issues a Fastmail token, so the suite is `anonymous` only and
//! touches no account: its user is on a reserved domain, no Fastmail
//! account.
//!
//! Run with `cargo test --test fastmail -- --ignored`.

#![cfg(feature = "caldav")]

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use serde_json::Value;

/// The variable the binary reads its access token from.
const TOKEN_VAR: &str = "CALENDULA_TEST_TOKEN";

/// The token command of every account the suites write: the token
/// reaches the binary through its environment, never its arguments nor
/// its configuration.
const TOKEN_COMMAND: &str = r#"["printenv", "CALENDULA_TEST_TOKEN"]"#;

/// A token no provider ever issued.
const MADE_UP: &str = "made-up";

/// What calendula says of a request a provider refuses, whichever the
/// backend.
const REFUSED: &str = "HTTP 401";

/// Writes a configuration in `dir` holding `name` as the default
/// account, made of `lines`, and returns its path.
fn write_config(dir: &Path, name: &str, lines: &str) -> PathBuf {
    let config = dir.join("config.toml");
    let account = format!("[accounts.{name}]\ndefault = true\n{lines}\n");
    fs::write(&config, account).unwrap();
    config
}

/// Runs the built binary against `config`, `token` in its environment,
/// the configuration's directory as its home and its stdin closed.
fn calendula(config: &Path, token: &str, args: &[&str]) -> Output {
    let home = config.parent().unwrap();

    Command::new(env!("CARGO_BIN_EXE_calendula"))
        .arg("-c")
        .arg(config)
        .args(args)
        .env(TOKEN_VAR, token)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env_remove("XDG_CONFIG_DIRS")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// What a run shows when an assertion fails: its exit code, its stdout,
/// where failures are printed, and its stderr. The token is in neither,
/// the binary reading it from its environment only.
fn failure(out: &Output) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let code = out.status.code();
    format!("exit {code:?}, stdout: {stdout}, stderr: {stderr}")
}

/// The JSON a `--json` run printed, failing unless it exited with
/// `code`.
fn json(out: &Output, code: i32) -> Value {
    assert_eq!(out.status.code(), Some(code), "{}", failure(out));
    serde_json::from_slice(&out.stdout).unwrap_or_else(|err| panic!("{err}: {}", failure(out)))
}

/// The failure object a `--json` run printed, failing unless it exited
/// with 1 and its message holds `refusal`.
fn json_failure(out: &Output, refusal: &str) -> Value {
    let error = json(out, 1);
    let message = error["error"].as_str().unwrap_or_default();
    assert!(message.contains(refusal), "{error}");
    assert!(error["sources"].is_array(), "{error}");
    error
}

/// The report of a `--json` `account check` run, failing unless it exited
/// with `code` after one `backend-checked` event a backend.
fn check_report(out: &Output, code: i32) -> Value {
    assert_eq!(out.status.code(), Some(code), "{}", failure(out));
    let lines = serde_json::Deserializer::from_slice(&out.stdout).into_iter();
    let mut lines: Vec<Value> = lines.map(Result::unwrap).collect();
    let report = lines.pop().unwrap();

    let backends = report["accounts"][0]["backends"].as_array().unwrap();
    assert_eq!(lines.len(), backends.len(), "{lines:?}");
    for (event, backend) in lines.iter().zip(backends) {
        assert_eq!(event["event"], "backend-checked", "{event}");
        assert_eq!(event["backend"], backend["backend"], "{event}");
        assert_eq!(event["code"], backend["code"], "{event}");
    }
    report
}

/// The report a `--json` `account check` run printed, failing unless it
/// exited with 3, the partial outcome, and names `backend` alone, failed
/// for `refusal`.
fn json_check_failure(out: &Output, backend: &str, refusal: &str) -> Value {
    let report = check_report(out, 3);
    let backends = report["accounts"][0]["backends"].as_array().unwrap();
    assert_eq!(backends.len(), 1, "{report}");

    let check = &backends[0];
    let message = check["error"].as_str().unwrap_or_default();
    assert_eq!(check["backend"], backend, "{report}");
    assert_eq!(check["ok"], false, "{report}");
    assert!(message.contains(refusal), "{report}");
    report
}

/// The section `name` of config.sample.toml, the paragraph its `# name`
/// heading opens, uncommented: the first line setting each field, a
/// later alternative of it left out (a secret's `raw` after its
/// `command`), each key of `overrides` set to its value instead.
fn sample_section(name: &str, overrides: &[(&str, &str)]) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("config.sample.toml");
    let sample = fs::read_to_string(path).unwrap();
    let heading = format!("# {name}");

    let lines = sample.lines().skip_while(|line| *line != heading).skip(1);
    let mut fields = Vec::new();
    let mut section = String::new();

    for line in lines.take_while(|line| !line.is_empty()) {
        let code = line.split('\t').next().unwrap_or_default();
        let code = code.strip_prefix('#').unwrap_or(code);

        let Some((key, _)) = code.split_once(" = ") else {
            continue;
        };

        let secret = key.strip_suffix(".raw").or(key.strip_suffix(".command"));
        let field = secret.unwrap_or(key);

        if fields.contains(&field) {
            continue;
        }

        fields.push(field);

        match overrides.iter().find(|(k, _)| *k == key) {
            Some((key, value)) => section.push_str(&format!("{key} = {value}\n")),
            None => section.push_str(&format!("{code}\n")),
        }
    }

    assert!(
        !section.is_empty(),
        "no {name} section in config.sample.toml"
    );
    section
}

mod anonymous {
    use std::path::{Path, PathBuf};

    use tempfile::TempDir;

    use crate::{
        MADE_UP, REFUSED, TOKEN_COMMAND, calendula, json_check_failure, json_failure,
        sample_section, write_config,
    };

    /// A user no Fastmail account bears, example.org being reserved
    /// (RFC 2606), as a TOML string.
    const USER: &str = r#""alice@example.org""#;

    /// Fastmail's CalDAV root, as a TOML string.
    const SERVER: &str = r#""https://caldav.fastmail.com/dav/""#;

    /// Writes the sample's CalDAV account on Fastmail's root and [`USER`],
    /// its password read through [`TOKEN_COMMAND`].
    fn write_account(dir: &Path) -> PathBuf {
        let section = sample_section("CalDAV", &[("caldav.server", SERVER)]);
        let auth = format!(
            "caldav.auth.basic.username = {USER}\n\
             caldav.auth.basic.password.command = {TOKEN_COMMAND}\n"
        );
        write_config(dir, "fastmail", &format!("{section}{auth}"))
    }

    #[test]
    #[ignore = "requires network and --ignored"]
    fn caldav_account_check_refused() {
        let dir = TempDir::new().unwrap();
        let config = write_account(dir.path());

        let out = calendula(&config, MADE_UP, &["--json", "account", "check"]);
        json_check_failure(&out, "caldav", REFUSED);
    }

    #[test]
    #[ignore = "requires network and --ignored"]
    fn caldav_calendar_list_refused() {
        let dir = TempDir::new().unwrap();
        let config = write_account(dir.path());

        let args = ["--json", "calendar", "list"];
        json_failure(&calendula(&config, MADE_UP, &args), REFUSED);
    }
}
