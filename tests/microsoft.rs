//! # Microsoft live suite
//!
//! The binary against Microsoft Graph. `anonymous` runs the Microsoft
//! Graph section of config.sample.toml with a made-up token, touching no
//! account. `credentialed` reads the test tenant's calendars with an
//! app-only token the suite mints through the client credentials grant
//! of a confidential registration, read from
//! `CALENDULA_MICROSOFT_TENANT_ID`, `CALENDULA_MICROSOFT_CLIENT_ID` and
//! `CALENDULA_MICROSOFT_CLIENT_SECRET`; `CALENDULA_MICROSOFT_USER` names
//! the user. It only reads.
//!
//! Run with `cargo test --test microsoft -- --ignored`. A failure never
//! shows a token: the binary reads it from its environment only.

#![cfg(feature = "msgraph")]

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{SystemTime, UNIX_EPOCH},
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

/// Fails unless `report` is the `account check` output of one backend,
/// `backend`, that answered.
fn assert_check(report: &Value, backend: &str) {
    let backends = report["accounts"][0]["backends"].as_array().unwrap();
    assert_eq!(backends.len(), 1, "{report}");
    assert_eq!(backends[0]["backend"], backend, "{report}");
    assert_eq!(backends[0]["ok"], true, "{report}");
    assert!(backends[0]["code"].is_null(), "{report}");
    assert!(backends[0]["error"].is_null(), "{report}");
}

/// Fails unless `list` is a `calendar list` output whose calendars are
/// each of the shape the binary prints, and returns their ids. A failure
/// names the faulty member, never its value: a calendar is personal data.
fn assert_calendars(list: &Value) -> Vec<String> {
    let calendars = list["calendars"].as_array().unwrap();
    assert!(!calendars.is_empty(), "no calendar");

    for (i, calendar) in calendars.iter().enumerate() {
        assert!(calendar["id"].is_string(), "calendar {i}: no string id");
        assert!(calendar["name"].is_string(), "calendar {i}: no string name");
        assert!(calendar["default"].is_boolean(), "calendar {i}: no default");

        for key in ["description", "color"] {
            let value = &calendar[key];
            let valid = value.is_string() || value.is_null();
            assert!(valid, "calendar {i}: {key} neither a string nor null");
        }
    }

    let ids = calendars.iter().filter_map(|c| c["id"].as_str());
    ids.map(str::to_owned).collect()
}

/// Fails unless `list` is an `event list` output of at most `size`
/// events, each of the shape the binary prints. A failure names the
/// faulty member, never its value: an event is personal data.
fn assert_events(list: &Value, size: usize) {
    let events = list["events"].as_array().unwrap();
    let count = events.len();
    let next = &list["nextPage"];

    assert!(count <= size, "{count} events");
    assert!(next.is_string() || next.is_null(), "nextPage: {next}");

    for (i, event) in events.iter().enumerate() {
        let strings = ["id"];

        for key in strings {
            assert!(event[key].is_string(), "event {i}: {key} not a string");
        }

        for key in ["allDay", "zoneAssumed", "recurring"] {
            assert!(event[key].is_boolean(), "event {i}: {key} not a bool");
        }

        assert!(event["sequence"].is_u64(), "event {i}: sequence");

        let optional = [
            "etag",
            "description",
            "location",
            "recurrenceId",
            "uid",
            "summary",
            "start",
            "end",
            "timeZone",
            "status",
            "transparency",
            "busyStatus",
            "onlineMeetingUrl",
        ];

        for key in optional {
            let value = &event[key];
            let valid = value.is_string() || value.is_null();
            assert!(valid, "event {i}: {key} neither a string nor null");
        }

        let organizer = &event["organizer"];
        let valid = organizer.is_null() || organizer["email"].is_string();
        assert!(valid, "event {i}: organizer without an email");

        let attendees = event["attendees"].as_array();
        let attendees = attendees.unwrap_or_else(|| panic!("event {i}: attendees"));

        for (j, attendee) in attendees.iter().enumerate() {
            let email = attendee["email"].is_string();
            assert!(email, "event {i}: attendee {j} without an email");
        }

        assert!(event["alarms"].is_array(), "event {i}: alarms");
    }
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

/// The environment variable `name`, an empty value counting as unset,
/// since a workflow maps a missing secret to an empty one.
fn env_var(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

/// [`env_var`] of each of `names`, failing the test with every one of
/// them unset.
fn require_env<const N: usize>(names: [&str; N]) -> [String; N] {
    let values = names.map(env_var);
    let unset: Vec<_> = names
        .iter()
        .zip(&values)
        .filter(|(_, value)| value.is_none())
        .map(|(name, _)| *name)
        .collect();

    assert!(
        unset.is_empty(),
        "set {} to run this test",
        unset.join(", ")
    );
    values.map(Option::unwrap)
}

/// A calendar a live test created, deleted when the test ends, failed or
/// not, so a run writes only in what it made.
struct ScratchCalendar<'a> {
    config: &'a Path,
    token: &'a str,
    id: String,
}

impl<'a> ScratchCalendar<'a> {
    /// Creates a calendar named `name` and the time in the account `config`
    /// names, so two runs never meet a name the other deleted.
    fn create(config: &'a Path, token: &'a str, name: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let name = format!("{name}-{stamp}");
        let out = calendula(config, token, &["--json", "calendar", "create", &name]);
        let created = json(&out, 0);
        let id = created["id"].as_str().unwrap().to_owned();
        Self { config, token, id }
    }
}

impl Drop for ScratchCalendar<'_> {
    fn drop(&mut self) {
        let args = ["--json", "calendar", "delete", &self.id];
        let out = calendula(self.config, self.token, &args);
        if !out.status.success() {
            eprintln!("left calendar {} behind: {}", self.id, failure(&out));
        }
    }
}

/// The triggers of the alarms of the event `id` of `calendar`, as
/// `event read` prints them.
fn alarm_triggers(calendar: &ScratchCalendar, id: &str) -> Vec<String> {
    let args = ["--json", "event", "read", "-k", &calendar.id, id];
    let out = calendula(calendar.config, calendar.token, &args);
    let read = json(&out, 0);
    let events = match read["events"].as_array() {
        Some(events) => events.clone(),
        None => vec![read["event"].clone()],
    };
    events[0]["alarms"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|alarm| alarm["trigger"].as_str().map(str::to_owned))
        .collect()
}

/// `event add --alarm 15m`, then `event update --alarm 1h`, then
/// `--no-alarm`, in a calendar created for the run: what `--alarm`
/// writes is the one alarm the account holds back (event-alarm-flag).
fn alarm_round_trip(config: &Path, token: &str, name: &str) -> Vec<String> {
    let calendar = ScratchCalendar::create(config, token, name);

    let args = [
        "--json",
        "event",
        "add",
        "-k",
        &calendar.id,
        "--summary",
        "Alarm",
        "--start",
        "2026-12-01T09:00Z",
        "--end",
        "2026-12-01T10:00Z",
        "--alarm",
        "15m",
    ];
    let added = json(&calendula(config, token, &args), 0);
    let id = added["id"].as_str().unwrap().to_owned();
    let first = alarm_triggers(&calendar, &id);

    let args = [
        "--json",
        "event",
        "update",
        "-k",
        &calendar.id,
        &id,
        "--alarm",
        "1h",
    ];
    json(&calendula(config, token, &args), 0);
    let second = alarm_triggers(&calendar, &id);

    let args = [
        "--json",
        "event",
        "update",
        "-k",
        &calendar.id,
        &id,
        "--no-alarm",
    ];
    json(&calendula(config, token, &args), 0);
    let third = alarm_triggers(&calendar, &id);

    [first, second, vec![String::from("|")], third].concat()
}

mod anonymous {
    use std::path::{Path, PathBuf};

    use tempfile::TempDir;

    use crate::{
        MADE_UP, REFUSED, TOKEN_COMMAND, calendula, json_check_failure, json_failure,
        sample_section, write_config,
    };

    /// Writes the sample's Graph account, its token read through
    /// [`TOKEN_COMMAND`].
    fn write_account(dir: &Path) -> PathBuf {
        let token = [("msgraph.auth.token.command", TOKEN_COMMAND)];
        let section = sample_section("Microsoft Graph", &token);
        write_config(dir, "microsoft", &section)
    }

    #[test]
    #[ignore = "requires network and --ignored"]
    fn graph_account_check_refused() {
        let dir = TempDir::new().unwrap();
        let config = write_account(dir.path());

        let out = calendula(&config, MADE_UP, &["--json", "account", "check"]);
        json_check_failure(&out, "msgraph", REFUSED);
    }

    #[test]
    #[ignore = "requires network and --ignored"]
    fn graph_calendar_list_refused() {
        let dir = TempDir::new().unwrap();
        let config = write_account(dir.path());

        let args = ["--json", "calendar", "list"];
        json_failure(&calendula(&config, MADE_UP, &args), REFUSED);
    }
}

mod credentialed {
    use std::{
        path::{Path, PathBuf},
        sync::{Arc, OnceLock},
        time::Duration,
    };

    use io_free::app;
    use io_net_std::view::NetView;
    use io_oauth::{
        client::{Oauth20Run, Oauth20Session},
        rfc6749::client_credentials::Oauth20ClientCredentialsRequestParams,
    };
    use secrecy::{ExposeSecret, SecretString};
    use serde_json::Value;
    use tempfile::TempDir;

    use crate::{
        ScratchCalendar, TOKEN_COMMAND, alarm_round_trip, assert_calendars, assert_check,
        assert_events, calendula, check_report, env_var, json, require_env, sample_section,
        write_config,
    };

    app! {
        net: io_net_std;
        env: io_env_std;
        time: io_time_std;
    }

    /// The configuration of the catalogue: the view its net module shares.
    struct Config(Arc<NetView>);

    impl AsRef<Arc<NetView>> for Config {
        fn as_ref(&self) -> &Arc<NetView> {
            &self.0
        }
    }

    /// The network settings a token is minted with: the default profile,
    /// each socket operation waiting a minute at most.
    fn config() -> Config {
        let timeout = Some(Duration::from_secs(60));

        Config(Arc::new(NetView {
            connect_timeout: timeout,
            read_timeout: timeout,
            write_timeout: timeout,
            ..NetView::default()
        }))
    }

    /// The user read when `CALENDULA_MICROSOFT_USER` is unset: an app-only
    /// token has no `/me`.
    const USER: &str = "microsoft@pimalaya.onmicrosoft.com";

    /// The scope of an app-only Graph token.
    const SCOPE: &str = "https://graph.microsoft.com/.default";

    /// The name Exchange gives the default calendar of an English
    /// mailbox, `calendar list` reading `default: false` on Graph.
    const DEFAULT_CALENDAR: &str = "Calendar";

    /// A Graph token of the test registration, through the client
    /// credentials grant, minted once per run.
    fn token() -> &'static str {
        static TOKEN: OnceLock<String> = OnceLock::new();

        TOKEN.get_or_init(|| {
            let [tenant, client_id, secret] = require_env([
                "CALENDULA_MICROSOFT_TENANT_ID",
                "CALENDULA_MICROSOFT_CLIENT_ID",
                "CALENDULA_MICROSOFT_CLIENT_SECRET",
            ]);
            let endpoint = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token");

            let mut app = App::new(&config());
            let mut session = Oauth20Session::new(endpoint.parse().unwrap(), client_id);
            session.client_secret = Some(SecretString::from(secret));

            let params = Oauth20ClientCredentialsRequestParams {
                scope: [SCOPE.into()].into(),
            };

            match app.oauth20_client_credentials_request(&mut session, params) {
                Ok(Ok(success)) => success.access_token.expose_secret().to_owned(),
                Ok(Err(err)) => panic!(
                    "token refused: {:?}: {:?}",
                    err.error, err.error_description
                ),
                Err(err) => panic!("token request failed: {err}"),
            }
        })
    }

    /// The user the suite reads, as a TOML string.
    fn user() -> String {
        let user = env_var("CALENDULA_MICROSOFT_USER").unwrap_or_else(|| USER.to_owned());
        format!("\"{user}\"")
    }

    /// Writes the sample's Graph account on the test user, its token read
    /// through [`TOKEN_COMMAND`].
    fn write_account(dir: &Path) -> PathBuf {
        let user = user();
        let overrides = [
            ("msgraph.auth.token.command", TOKEN_COMMAND),
            ("msgraph.user-id", user.as_str()),
        ];

        let section = sample_section("Microsoft Graph", &overrides);
        write_config(dir, "microsoft", &section)
    }

    /// The `calendar list` of the account `config` names, checked.
    fn calendars(config: &Path) -> Value {
        let out = calendula(config, token(), &["--json", "calendar", "list"]);
        let list = json(&out, 0);
        assert_calendars(&list);
        list
    }

    #[test]
    #[ignore = "requires Microsoft credentials and --ignored"]
    fn graph_account_check() {
        let dir = TempDir::new().unwrap();
        let config = write_account(dir.path());

        let out = calendula(&config, token(), &["--json", "account", "check"]);
        assert_check(&check_report(&out, 0), "msgraph");
    }

    #[test]
    #[ignore = "requires Microsoft credentials and --ignored"]
    fn graph_calendar_list() {
        let dir = TempDir::new().unwrap();
        let config = write_account(dir.path());

        let list = calendars(&config);
        let calendars = list["calendars"].as_array().unwrap();
        let names: Vec<_> = calendars.iter().map(|c| &c["name"]).collect();
        let found = names.iter().any(|name| *name == DEFAULT_CALENDAR);
        assert!(found, "no calendar {DEFAULT_CALENDAR} among {names:?}");
    }

    #[test]
    #[ignore = "requires Microsoft credentials and --ignored"]
    fn graph_event_list() {
        let dir = TempDir::new().unwrap();
        let config = write_account(dir.path());

        let list = calendars(&config);
        let calendars = list["calendars"].as_array().unwrap();
        let default = calendars.iter().find(|c| c["name"] == DEFAULT_CALENDAR);
        let default = default.unwrap_or_else(|| panic!("no calendar {DEFAULT_CALENDAR}"));
        let id = default["id"].as_str().unwrap();

        let args = ["--json", "event", "list", "-s", "5", "-k", id];
        let out = calendula(&config, token(), &args);
        assert_events(&json(&out, 0), 5);
    }

    /// A weekly series cancelling its second occurrence (an EXDATE) and
    /// moving its third (an override).
    const SERIES: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//calendula//live//EN\r\n\
        BEGIN:VEVENT\r\nUID:calendula-live-series@example.org\r\n\
        DTSTAMP:20270101T000000Z\r\nDTSTART:20270104T090000Z\r\nDTEND:20270104T093000Z\r\n\
        RRULE:FREQ=WEEKLY;COUNT=4\r\nEXDATE:20270111T090000Z\r\nSUMMARY:Standup\r\n\
        END:VEVENT\r\nBEGIN:VEVENT\r\nUID:calendula-live-series@example.org\r\n\
        DTSTAMP:20270101T000000Z\r\nRECURRENCE-ID:20270118T090000Z\r\n\
        DTSTART:20270118T100000Z\r\nDTEND:20270118T103000Z\r\nSUMMARY:Standup moved\r\n\
        END:VEVENT\r\nEND:VCALENDAR\r\n";

    /// Creates `ical` in `calendar` and returns the id the binary printed.
    fn create(calendar: &ScratchCalendar, ical: &str) -> String {
        let args = ["--json", "event", "create", "-k", &calendar.id, ical];
        let created = json(&calendula(calendar.config, calendar.token, &args), 0);
        created["id"].as_str().unwrap().to_owned()
    }

    /// The `event read` of the event `id` of `calendar`, as printed.
    fn read(calendar: &ScratchCalendar, id: &str) -> Value {
        let args = ["--json", "event", "read", "-k", &calendar.id, id];
        json(&calendula(calendar.config, calendar.token, &args), 0)
    }

    /// G6: a series is written as its master, then its cancelled
    /// occurrence deleted and its moved one patched through the instances
    /// Graph lists: the read gives the moved occurrence back.
    #[test]
    #[ignore = "requires Microsoft credentials and --ignored"]
    fn graph_series_creates_its_exceptions() {
        let dir = TempDir::new().unwrap();
        let config = write_account(dir.path());
        let calendar = ScratchCalendar::create(&config, token(), "calendula-live-series");

        let id = create(&calendar, SERIES);
        let read = read(&calendar, &id).to_string();
        assert!(read.contains("Standup moved"), "{read}");
    }

    /// G6: an event read through a calendar not holding it is not found
    /// there, the probe through that calendar answering 404.
    #[test]
    #[ignore = "requires Microsoft credentials and --ignored"]
    fn graph_event_of_another_calendar_is_not_found() {
        let dir = TempDir::new().unwrap();
        let config = write_account(dir.path());
        let holding = ScratchCalendar::create(&config, token(), "calendula-live-held");
        let other = ScratchCalendar::create(&config, token(), "calendula-live-other");

        let id = create(&holding, SERIES);
        let args = ["--json", "event", "read", "-k", &other.id, &id];
        let error = json(&calendula(&config, token(), &args), 1);
        assert_eq!(error["code"], "event-not-found", "{error}");
    }

    /// G6: a delete gated on a change key the event does not have is
    /// refused `precondition-failed` before it is sent, the event kept.
    #[test]
    #[ignore = "requires Microsoft credentials and --ignored"]
    fn graph_delete_on_a_moved_change_key_is_refused() {
        let dir = TempDir::new().unwrap();
        let config = write_account(dir.path());
        let calendar = ScratchCalendar::create(&config, token(), "calendula-live-stale");

        let id = create(&calendar, SERIES);
        let args = [
            "--json",
            "event",
            "delete",
            "-k",
            &calendar.id,
            "--if-match",
            "\"stale\"",
            &id,
        ];
        let error = json(&calendula(&config, token(), &args), 1);
        assert_eq!(error["code"], "precondition-failed", "{error}");
        read(&calendar, &id);
    }

    /// `--alarm` writes the one reminder Graph holds, and `--no-alarm`
    /// turns it off, in a calendar made for the run.
    #[test]
    #[ignore = "requires Microsoft credentials and --ignored"]
    fn graph_event_alarm_round_trip() {
        let dir = TempDir::new().unwrap();
        let config = write_account(dir.path());

        let triggers = alarm_round_trip(&config, token(), "calendula-live-alarm");
        assert_eq!(triggers, ["-PT15M", "-PT60M", "|"], "{triggers:?}");
    }
}
