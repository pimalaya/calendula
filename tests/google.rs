//! # Google live suite
//!
//! The binary against the Google Calendar API and Google's CalDAV server.
//! `anonymous` runs a made-up token, touching no account. `credentialed`
//! reads the test Workspace's calendars with a token the suite mints for a
//! service account acting as `CALENDULA_GOOGLE_SERVICE_ACCOUNT_SUBJECT`
//! (RFC 7523 section 2.1), its key read from
//! `CALENDULA_GOOGLE_SERVICE_ACCOUNT_KEY` or the file
//! `CALENDULA_GOOGLE_SERVICE_ACCOUNT_KEY_FILE` names. It only reads. The
//! Calendar API takes a token of the narrow scopes the delegation grants;
//! Google's CalDAV server refuses those (HTTP 403, insufficient
//! permission), so the CalDAV tests mint their own token of the full
//! `calendar` scope alone.
//!
//! Both accounts are sections of config.sample.toml: Google Calendar, and
//! CalDAV pointed at Google's principal with a bearer token.
//!
//! Run with `cargo test --test google -- --ignored`. A failure never shows
//! a token: the binary reads it from its environment only.

#![cfg(all(feature = "gcal", feature = "caldav"))]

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

/// The content of the file the `{name}_FILE` variable names, or else of
/// the variable `name`.
fn env_content(name: &str) -> Option<String> {
    match env_var(&format!("{name}_FILE")) {
        Some(path) => Some(fs::read_to_string(path).unwrap()),
        None => env_var(name),
    }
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

/// Writes the sample's Google Calendar account, its token read through
/// [`TOKEN_COMMAND`].
fn write_gcal_account(dir: &Path) -> PathBuf {
    let token = [("gcal.auth.token.command", TOKEN_COMMAND)];
    write_config(dir, "google", &sample_section("Google Calendar", &token))
}

/// Writes the sample's CalDAV account on Google's principal, no
/// .well-known leading there, its bearer token read through
/// [`TOKEN_COMMAND`].
fn write_caldav_account(dir: &Path) -> PathBuf {
    let server = r#""https://apidata.googleusercontent.com/caldav/v2/""#;
    let section = sample_section("CalDAV", &[("caldav.server", server)]);
    let token = format!("caldav.auth.bearer.token.command = {TOKEN_COMMAND}\n");
    write_config(dir, "google", &format!("{section}{token}"))
}

mod anonymous {
    use tempfile::TempDir;

    use crate::{
        MADE_UP, REFUSED, calendula, json_check_failure, json_failure, write_caldav_account,
        write_gcal_account,
    };

    #[test]
    #[ignore = "requires network and --ignored"]
    fn gcal_account_check_refused() {
        let dir = TempDir::new().unwrap();
        let config = write_gcal_account(dir.path());

        let out = calendula(&config, MADE_UP, &["--json", "account", "check"]);
        json_check_failure(&out, "gcal", REFUSED);
    }

    #[test]
    #[ignore = "requires network and --ignored"]
    fn gcal_calendar_list_refused() {
        let dir = TempDir::new().unwrap();
        let config = write_gcal_account(dir.path());

        let args = ["--json", "calendar", "list"];
        json_failure(&calendula(&config, MADE_UP, &args), REFUSED);
    }

    #[test]
    #[ignore = "requires network and --ignored"]
    fn caldav_account_check_refused() {
        let dir = TempDir::new().unwrap();
        let config = write_caldav_account(dir.path());

        let out = calendula(&config, MADE_UP, &["--json", "account", "check"]);
        json_check_failure(&out, "caldav", REFUSED);
    }

    #[test]
    #[ignore = "requires network and --ignored"]
    fn caldav_calendar_list_refused() {
        let dir = TempDir::new().unwrap();
        let config = write_caldav_account(dir.path());

        let args = ["--json", "calendar", "list"];
        json_failure(&calendula(&config, MADE_UP, &args), REFUSED);
    }
}

mod credentialed {
    use std::{
        collections::BTreeSet,
        sync::{Arc, OnceLock},
        time::Duration,
    };

    use io_free::app;
    use io_net_std::view::NetView;
    use io_oauth::{
        client::{Oauth20Run, Oauth20Session},
        rfc7523::{
            assertion::{Oauth20JwtBearerClaims, Oauth20JwtBearerKey},
            auth_grant::Oauth20JwtBearerGrantRequestParams,
        },
    };
    use secrecy::ExposeSecret;
    use serde_json::Value;
    use tempfile::TempDir;

    use crate::{
        ScratchCalendar, alarm_round_trip, assert_calendars, assert_check, assert_events,
        calendula, check_report, env_content, env_var, json, write_caldav_account,
        write_gcal_account,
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

    /// The user acted as when `CALENDULA_GOOGLE_SERVICE_ACCOUNT_SUBJECT`
    /// is unset.
    const SUBJECT: &str = "google@pimalaya.org";

    /// The scopes a read of the Google Calendar API needs, the narrowest
    /// the delegation grants: events, and the calendar list read-only.
    /// One scope it does not grant fails the whole request.
    const SCOPES: [&str; 2] = [
        "https://www.googleapis.com/auth/calendar.events",
        "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
    ];

    /// The scope Google's CalDAV server takes, the full `calendar` one: it
    /// refuses a token of the narrower [`SCOPES`].
    const CALDAV_SCOPES: [&str; 1] = ["https://www.googleapis.com/auth/calendar"];

    /// The variable holding the service account key.
    const KEY_VAR: &str = "CALENDULA_GOOGLE_SERVICE_ACCOUNT_KEY";

    /// The user the service account acts as, whose primary calendar
    /// bears its address as id.
    fn subject() -> String {
        env_var("CALENDULA_GOOGLE_SERVICE_ACCOUNT_SUBJECT").unwrap_or_else(|| SUBJECT.to_owned())
    }

    /// A Calendar API token of the service account acting as [`subject`],
    /// minted once per run.
    fn token() -> &'static str {
        static TOKEN: OnceLock<String> = OnceLock::new();
        TOKEN.get_or_init(|| mint(&SCOPES))
    }

    /// A CalDAV token of the service account acting as [`subject`], minted
    /// once per run.
    fn caldav_token() -> &'static str {
        static TOKEN: OnceLock<String> = OnceLock::new();
        TOKEN.get_or_init(|| mint(&CALDAV_SCOPES))
    }

    /// A token of the service account acting as [`subject`] for `scopes`.
    /// A failure never shows the key, nor what it signed.
    fn mint(scopes: &[&str]) -> String {
        let Some(key) = env_content(KEY_VAR) else {
            panic!("set {KEY_VAR} or {KEY_VAR}_FILE to run this test");
        };
        let key: Value = serde_json::from_str(&key)
            .unwrap_or_else(|_| panic!("{KEY_VAR} is not a service account key"));
        let (Some(email), Some(pem), Some(endpoint)) = (
            key["client_email"].as_str(),
            key["private_key"].as_str(),
            key["token_uri"].as_str(),
        ) else {
            panic!("{KEY_VAR} is not a service account key");
        };
        let signer = Oauth20JwtBearerKey::from_pkcs8_pem(pem)
            .unwrap_or_else(|_| panic!("{KEY_VAR} holds no PKCS#8 key"));

        let mut app = App::new(&config());
        let mut session = Oauth20Session::new(endpoint.parse().unwrap(), email);

        let subject = subject();
        let claims = Oauth20JwtBearerClaims {
            iss: email.into(),
            sub: Some(subject.as_str().into()),
            scope: scopes.iter().map(|&scope| scope.into()).collect(),
            ..Default::default()
        };
        let validity = Duration::from_secs(600);
        let assertion = session
            .jwt_bearer_assertion_sign(&signer, claims, None, validity)
            .unwrap_or_else(|_| panic!("cannot sign the assertion"));

        let params = Oauth20JwtBearerGrantRequestParams {
            assertion,
            scope: BTreeSet::new(),
        };

        match app.oauth20_jwt_bearer_grant_request(&mut session, params) {
            Ok(Ok(success)) => success.access_token.expose_secret().to_owned(),
            Ok(Err(err)) => panic!(
                "token refused: {:?}: {:?}",
                err.error, err.error_description
            ),
            Err(err) => panic!("token request failed: {err}"),
        }
    }

    /// The CalDAV id of the primary calendar: the one collection directly
    /// under the home set Google gives [`subject`], named by its last
    /// segment, every other calendar by its path.
    const CALDAV_PRIMARY: &str = "events";

    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn gcal_account_check() {
        let dir = TempDir::new().unwrap();
        let config = write_gcal_account(dir.path());

        let out = calendula(&config, token(), &["--json", "account", "check"]);
        assert_check(&check_report(&out, 0), "gcal");
    }

    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn gcal_calendar_list() {
        let dir = TempDir::new().unwrap();
        let config = write_gcal_account(dir.path());

        let out = calendula(&config, token(), &["--json", "calendar", "list"]);
        let ids = assert_calendars(&json(&out, 0));

        let primary = subject();
        assert!(ids.contains(&primary), "no primary calendar among {ids:?}");
    }

    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn gcal_event_list() {
        let dir = TempDir::new().unwrap();
        let config = write_gcal_account(dir.path());

        let primary = subject();
        let args = ["--json", "event", "list", "-s", "5", "-k", &primary];
        let out = calendula(&config, token(), &args);
        assert_events(&json(&out, 0), 5);
    }

    /// `event delete` reads the id first and takes no UID, so a UID-shaped
    /// id Google never issued must end as a clear miss: a 400 to the read
    /// would fail the command coded otherwise. Nothing is deleted.
    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn gcal_event_delete_of_an_unknown_uid_is_not_found() {
        let dir = TempDir::new().unwrap();
        let config = write_gcal_account(dir.path());

        let primary = subject();
        let uid = "calendula-live-missing@example.org";
        let args = ["--json", "event", "delete", "-k", &primary, uid];
        let out = calendula(&config, token(), &args);
        let error = json(&out, 1);
        assert_eq!(error["code"], "event-not-found", "{error}");
    }

    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn caldav_account_check() {
        let dir = TempDir::new().unwrap();
        let config = write_caldav_account(dir.path());

        let out = calendula(&config, caldav_token(), &["--json", "account", "check"]);
        assert_check(&check_report(&out, 0), "caldav");
    }

    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn caldav_calendar_list() {
        let dir = TempDir::new().unwrap();
        let config = write_caldav_account(dir.path());

        let out = calendula(&config, caldav_token(), &["--json", "calendar", "list"]);
        let ids = assert_calendars(&json(&out, 0));

        let primary = ids.iter().any(|id| id == CALDAV_PRIMARY);
        assert!(primary, "no primary calendar among {} calendars", ids.len());
    }

    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn caldav_event_list() {
        let dir = TempDir::new().unwrap();
        let config = write_caldav_account(dir.path());

        let args = ["--json", "event", "list", "-s", "5", "-k", CALDAV_PRIMARY];
        let out = calendula(&config, caldav_token(), &args);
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

    /// G5: a series is written as its master, then its override through
    /// the instance Google lists for it, gated on that instance's etag:
    /// the read gives the moved occurrence back.
    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn gcal_series_creates_its_exceptions() {
        let dir = TempDir::new().unwrap();
        let config = write_gcal_account(dir.path());
        let calendar = ScratchCalendar::create(&config, caldav_token(), "calendula-live-series");

        let id = create(&calendar, SERIES);
        let read = read(&calendar, &id).to_string();
        assert!(read.contains("Standup moved"), "{read}");
    }

    /// G5: a create naming a UID the calendar holds is refused
    /// `item-duplicate`, an import overwriting it otherwise.
    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn gcal_create_of_a_held_uid_is_a_duplicate() {
        let dir = TempDir::new().unwrap();
        let config = write_gcal_account(dir.path());
        let calendar = ScratchCalendar::create(&config, caldav_token(), "calendula-live-uid");

        create(&calendar, SERIES);
        let args = ["--json", "event", "create", "-k", &calendar.id, SERIES];
        let error = json(&calendula(&config, caldav_token(), &args), 1);
        assert_eq!(error["code"], "item-duplicate", "{error}");
    }

    /// G5: a calendar update clears the description, which Google stores
    /// as empty and calendula reads as none, and sets the colour.
    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn gcal_calendar_update_clears_the_description_and_paints() {
        let dir = TempDir::new().unwrap();
        let config = write_gcal_account(dir.path());
        let token = caldav_token();
        let calendar = ScratchCalendar::create(&config, token, "calendula-live-update");

        let args = [
            "--json",
            "calendar",
            "update",
            &calendar.id,
            "-d",
            "Scratch",
        ];
        json(&calendula(&config, token, &args), 0);
        let args = [
            "--json",
            "calendar",
            "update",
            &calendar.id,
            "-d",
            "",
            "-C",
            "#7bd148",
        ];
        json(&calendula(&config, token, &args), 0);

        let list = json(
            &calendula(&config, token, &["--json", "calendar", "list"]),
            0,
        );
        let calendars = list["calendars"].as_array().unwrap();
        let updated = calendars.iter().find(|c| c["id"] == calendar.id.as_str());
        let updated = updated.unwrap_or_else(|| panic!("no calendar {}", calendar.id));
        assert!(updated["description"].is_null(), "{updated}");
        let color = updated["color"].as_str().unwrap_or_default();
        assert!(color.eq_ignore_ascii_case("#7bd148"), "{updated}");
    }

    /// G5: a delete gated on a version the event does not have is refused
    /// `precondition-failed`, the event kept.
    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn gcal_delete_on_a_stale_if_match_is_refused() {
        let dir = TempDir::new().unwrap();
        let config = write_gcal_account(dir.path());
        let calendar = ScratchCalendar::create(&config, caldav_token(), "calendula-live-stale");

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
        let error = json(&calendula(&config, caldav_token(), &args), 1);
        assert_eq!(error["code"], "precondition-failed", "{error}");
        read(&calendar, &id);
    }

    /// `--alarm` writes one reminder override Google holds back, and
    /// `--no-alarm` leaves the calendar's defaults, in a calendar made
    /// for the run. Its token is the full `calendar` scope, which a
    /// calendar create needs.
    #[test]
    #[ignore = "requires Google credentials and --ignored"]
    fn gcal_event_alarm_round_trip() {
        let dir = TempDir::new().unwrap();
        let config = write_gcal_account(dir.path());

        let triggers = alarm_round_trip(&config, caldav_token(), "calendula-live-alarm");
        assert_eq!(triggers[..3], ["-PT15M", "-PT60M", "|"], "{triggers:?}");
        assert!(
            !triggers[3..].contains(&"-PT60M".to_owned()),
            "{triggers:?}"
        );
    }
}
