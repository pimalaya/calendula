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

mod common;

use std::path::{Path, PathBuf};

use crate::common::*;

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

    use crate::{common::*, write_caldav_account, write_gcal_account};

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

    use io_free_hosts::net::view::NetView;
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

    use crate::{common::*, write_caldav_account, write_gcal_account};

    io_free::app! {
        net: io_free_hosts::net::std;
        env: io_free_hosts::env::std;
        time: io_free_hosts::time::std;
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
        assert_check(&json(&out, 0), "gcal");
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
        assert_check(&json(&out, 0), "caldav");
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
