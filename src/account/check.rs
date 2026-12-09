//! # Account check
//!
//! The `account check` command, testing each backend of an account, as
//! pimalaya-cli's shared [`AccountCheckOutput`] prints it.

use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Parser;
#[cfg(any(
    feature = "caldav",
    feature = "jmap",
    feature = "gcal",
    feature = "msgraph"
))]
use pimalaya_cli::account::BackendCheckTls;
#[cfg(any(
    feature = "vdir",
    feature = "caldav",
    feature = "jmap",
    feature = "pimdir",
    feature = "gcal",
    feature = "msgraph"
))]
use pimalaya_cli::error::with_code;
use pimalaya_cli::{
    account::{AccountCheck, AccountCheckOutput},
    error::PartialOutcome,
    printer::Printer,
};
#[cfg(any(
    feature = "caldav",
    feature = "jmap",
    feature = "gcal",
    feature = "msgraph"
))]
use pimalaya_config::secret::SecretResolver;

use crate::{backend::Backend, cli::resolve_account, config::AccountConfig, error::ErrorCode};

/// One backend's verdict, coded by calendula's vocabulary.
pub type BackendCheck = pimalaya_cli::account::BackendCheck<ErrorCode>;

/// Validate the account configuration.
///
/// Loads the configuration, picks the active account, then exercises
/// every backend the `--backend` flag allows: a local backend is
/// checked against the filesystem, CalDAV by resolving the calendar
/// home-set or, on a pinned `home`, by a PROPFIND on it, so a refused
/// credential fails either way, JMAP by opening its session, refused
/// when it advertises no calendars, and listing the calendars, gcal by
/// listing the calendars. Under
/// `auto`, a block of a backend this build leaves out fails its row with
/// `backend-not-built`, naming the cargo feature bringing it back.
///
/// The report is printed whole, each backend with its outcome and, when
/// it failed, why, its stable code under `--json`. A failed backend exits
/// the command with status 3, the report being the output rather than a
/// failure object.
///
/// JSON output: `{"accounts": [{"account", "backends": [{"backend", "ok",
/// "code", "error", "tls"}]}]}`, `tls` `null` for a local backend or a
/// cleartext connection.
#[derive(Debug, Parser)]
pub struct AccountCheckCommand;

impl AccountCheckCommand {
    pub fn execute(
        self,
        printer: &mut impl Printer,
        config_paths: &[PathBuf],
        account_name: Option<&str>,
        backend: Backend,
    ) -> Result<()> {
        let (_, name, account_config) = resolve_account(config_paths, account_name)?;

        let backends = check_account(&account_config, backend);

        if backends.is_empty() {
            bail!("No backend matching `{backend}` is configured for this account");
        }

        let output = AccountCheckOutput {
            accounts: vec![AccountCheck {
                account: name,
                backends,
            }],
        };
        let failed = !output.ok();

        printer.out(output)?;

        if failed {
            return Err(PartialOutcome::default().into());
        }

        Ok(())
    }
}

/// Exercises every backend of `account_config` that `backend` allows,
/// one report row each.
///
/// The credentials go through one resolver for the whole account, so an
/// account whose CalDAV and gcal blocks name the same command unlocks a
/// `pass` or `gpg` entry once rather than once per backend. It is
/// dropped with the check, holding plaintext while it lives.
fn check_account(account_config: &AccountConfig, backend: Backend) -> Vec<BackendCheck> {
    let mut checks = Vec::new();

    #[cfg(any(
        feature = "caldav",
        feature = "jmap",
        feature = "gcal",
        feature = "msgraph"
    ))]
    let mut resolver = SecretResolver::new();

    #[cfg(feature = "vdir")]
    if backend.allows_vdir()
        && let Some(config) = account_config.vdir.clone()
    {
        checks.push(checked("vdir", check_vdir(config)));
    }

    #[cfg(feature = "pimdir")]
    if backend.allows_pimdir()
        && let Some(config) = account_config.pimdir.clone()
    {
        checks.push(checked("pimdir", check_pimdir(config)));
    }

    #[cfg(feature = "caldav")]
    if backend.allows_caldav()
        && let Some(config) = account_config.caldav.clone()
    {
        let tls = caldav_tls(&config);
        let mut check = checked("caldav", check_caldav(config, &mut resolver));
        check.tls = tls;
        checks.push(check);
    }

    #[cfg(feature = "jmap")]
    if backend.allows_jmap()
        && let Some(config) = account_config.jmap.clone()
    {
        let tls = (!is_cleartext(&config.server)).then(|| trust(&config.tls));
        let mut check = checked("jmap", check_jmap(config, &mut resolver));
        check.tls = tls;
        checks.push(check);
    }

    #[cfg(feature = "msgraph")]
    if backend.allows_msgraph()
        && let Some(config) = account_config.msgraph.clone()
    {
        let tls = Some(trust(&config.tls));
        let mut check = checked("msgraph", check_msgraph(config, &mut resolver));
        check.tls = tls;
        checks.push(check);
    }

    #[cfg(feature = "gcal")]
    if backend.allows_gcal()
        && let Some(config) = account_config.gcal.clone()
    {
        let tls = Some(trust(&config.tls));
        let mut check = checked("gcal", check_gcal(config, &mut resolver));
        check.tls = tls;
        checks.push(check);
    }

    // NOTE: `auto` reports a backend this build leaves out rather than
    // skips it, as it does for a unified command.
    if backend == Backend::Auto {
        let not_built = account_config.not_built().into_iter();
        checks.extend(not_built.map(left_out));
    }

    checks
}

/// The vdir home has to be a directory that exists: everything else is
/// a per-collection concern a command reports on its own.
///
/// The path arrives shell-expanded, the loader expanding
/// `VdirConfig::root`.
#[cfg(feature = "vdir")]
fn check_vdir(config: crate::config::VdirConfig) -> Result<()> {
    if !config.root.is_dir() {
        bail!(
            "Vdir home `{}` does not exist or is not a directory",
            config.root.display()
        );
    }

    Ok(())
}

/// Opens the store as a reader, which creates nothing, so a path holding
/// no store, or one this build cannot read, fails it; then probes a
/// producer, which takes and releases the staging lock and the database's
/// write lock without writing anything, so a store a write cannot reach
/// fails here rather than on the first write.
#[cfg(feature = "pimdir")]
fn check_pimdir(config: crate::config::PimdirConfig) -> Result<()> {
    use crate::pimdir::client::{PimdirClient, store_error};

    let root = config.root.clone();
    PimdirClient::new(config)?
        .producer()?
        .probe()
        .map_err(|err| {
            store_error(
                err,
                format_args!("Probe pimdir store `{}` as a producer", root.display()),
            )
        })
}

/// Connecting and resolving the calendar home-set exercises DNS,
/// TLS, authentication and the discovery chain in one go. A pinned `home`
/// skips discovery, so a PROPFIND Depth 0 on it exercises the credential,
/// through the client. It is the check's first request: lost with the
/// connection it opened, it fails, never sent again.
/// A 401 to a block with no `auth` says the block configures none.
#[cfg(feature = "caldav")]
fn check_caldav(config: crate::config::CaldavConfig, resolver: &mut SecretResolver) -> Result<()> {
    let client = crate::caldav::client::open(&config, resolver)?;
    check_caldav_client(client, &config)
}

/// The check of `client`, opened on the route `config` names: discovery,
/// then a PROPFIND Depth 0 on a pinned `home`.
#[cfg(feature = "caldav")]
fn check_caldav_client(
    mut client: crate::caldav::client::CaldavClient,
    config: &crate::config::CaldavConfig,
) -> Result<()> {
    use io_free::run::Run;
    use io_webdav::{
        client::error::WebdavClientError,
        rfc4918::{RESOURCETYPE, WebdavMultistatus, propfind::webdav_propfind},
    };

    use crate::caldav::client::{CaldavClient, discover, unauthenticated};

    let mut check = || -> Result<()> {
        discover(&mut client, config)?;

        let Some(home) = &config.home else {
            return Ok(());
        };

        let CaldavClient { app, session } = &mut client;
        let propfind = app.run(|io| {
            session.run(io, async |http, base_url, http_auth, user_agent| {
                let props = &[RESOURCETYPE];
                webdav_propfind::<WebdavMultistatus, _>(
                    http,
                    base_url,
                    http_auth,
                    user_agent,
                    home.path(),
                    0,
                    props,
                )
                .await
            })
        });
        propfind.map_err(WebdavClientError::from)?;

        Ok(())
    };

    check().map_err(|err| unauthenticated(err, &config.auth))
}

/// Opening the session is the check: it resolves the credential, fetches
/// the session over TLS, which exercises the authorization, and fails when
/// the session advertises no JMAP for Calendars; listing the calendars then
/// exercises the calendar account.
#[cfg(feature = "jmap")]
fn check_jmap(config: crate::config::JmapConfig, resolver: &mut SecretResolver) -> Result<()> {
    crate::jmap::backend::JmapBackend::new(config, resolver)?.list_calendars()?;
    Ok(())
}

/// Listing the calendars is the check: it resolves the token secret,
/// opens the TLS connection and exercises the authorization in one go,
/// which a bare connect would not.
#[cfg(feature = "msgraph")]
fn check_msgraph(
    config: crate::config::MsgraphConfig,
    resolver: &mut SecretResolver,
) -> Result<()> {
    crate::msgraph::backend::MsgraphBackend::new(config, resolver)?.list_calendars()?;
    Ok(())
}

#[cfg(feature = "gcal")]
fn check_gcal(config: crate::config::GcalConfig, resolver: &mut SecretResolver) -> Result<()> {
    crate::gcal::backend::GcalBackend::new(config, resolver)?.list_calendars()?;
    Ok(())
}

/// The TLS of a CalDAV block, `None` when its home or server names a
/// cleartext `http` URL.
#[cfg(feature = "caldav")]
fn caldav_tls(config: &crate::config::CaldavConfig) -> Option<BackendCheckTls> {
    let cleartext = match (&config.home, &config.server) {
        (Some(home), _) => home.scheme() == "http",
        (None, Some(server)) => is_cleartext(server),
        (None, None) => false,
    };

    (!cleartext).then(|| trust(&config.tls))
}

/// Whether `server` names a cleartext scheme, `http` or JMAP's `jmap`.
#[cfg(any(feature = "caldav", feature = "jmap"))]
fn is_cleartext(server: &str) -> bool {
    let scheme = server.split_once("://").map(|(scheme, _)| scheme);
    scheme.is_some_and(|s| s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("jmap"))
}

/// The check row's TLS, as `tls` configures it: `None` where the build's
/// default answers.
#[cfg(any(
    feature = "caldav",
    feature = "jmap",
    feature = "gcal",
    feature = "msgraph"
))]
fn trust(tls: &pimalaya_config::net::TlsConfig) -> BackendCheckTls {
    use pimalaya_config::net::{RustlsCryptoConfig, TlsProviderConfig};

    let provider = tls.provider.as_ref().map(|provider| match provider {
        TlsProviderConfig::Rustls => "rustls",
        TlsProviderConfig::NativeTls => "native-tls",
    });
    let crypto = tls.rustls.crypto.as_ref().map(|crypto| match crypto {
        RustlsCryptoConfig::Aws => "aws",
        RustlsCryptoConfig::Ring => "ring",
    });
    let client = tls.client.as_ref();

    BackendCheckTls {
        provider: provider.map(String::from),
        crypto: crypto.map(String::from),
        cert: tls.cert.as_ref().map(|cert| cert.display().to_string()),
        client_cert: client.map(|client| client.cert.display().to_string()),
    }
}

/// The row of `backend`, a backend this build leaves out.
fn left_out(backend: &'static str) -> BackendCheck {
    BackendCheck {
        backend,
        ok: false,
        code: Some(ErrorCode::BackendNotBuilt),
        error: Some(crate::backend::not_built(backend)),
        tls: None,
    }
}

/// The row of `backend` that `result` checked, coded by calendula's chain
/// walk, which reads a server refusal off its typed error.
#[cfg(any(
    feature = "vdir",
    feature = "caldav",
    feature = "jmap",
    feature = "pimdir",
    feature = "gcal",
    feature = "msgraph"
))]
fn checked(backend: &'static str, result: Result<()>) -> BackendCheck {
    let result = result.map_err(|err| with_code(err, crate::error::code));
    BackendCheck::new(backend, result)
}

#[cfg(all(test, feature = "vdir"))]
mod tests {
    use core::fmt;

    use anyhow::Result;
    use pimalaya_cli::{error::PartialOutcome, printer::Printer};
    use serde::Serialize;

    use crate::{account::check::AccountCheckCommand, backend::Backend};

    /// A printer keeping what it is handed, as text.
    #[derive(Default)]
    struct Capture(String);

    impl Printer for Capture {
        fn out<T: fmt::Display + Serialize>(&mut self, data: T) -> Result<()> {
            self.0.push_str(&data.to_string());
            Ok(())
        }

        fn event<T: std::fmt::Display + serde::Serialize>(&mut self, _event: T) -> Result<()> {
            Ok(())
        }

        fn out_bytes(&mut self, _bytes: pimalaya_cli::output::Bytes) -> Result<()> {
            Ok(())
        }

        fn is_json(&self) -> bool {
            false
        }
    }

    /// A failed backend still prints the report, naming it and why, and
    /// ends the command with the partial-outcome status.
    #[test]
    fn a_failed_backend_prints_the_report_and_fails_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        let check = |home: &std::path::Path| {
            std::fs::write(
                &config,
                format!(
                    "[accounts.test]\ndefault = true\nvdir.root = {:?}\n",
                    home.display().to_string(),
                ),
            )
            .unwrap();
            let mut printer = Capture::default();
            let result = AccountCheckCommand.execute(
                &mut printer,
                core::slice::from_ref(&config),
                None,
                Backend::Auto,
            );
            (result, printer.0)
        };

        let (result, out) = check(dir.path());
        result.unwrap();
        assert_eq!(out, "Account:  test\nvdir:     OK\n");

        let (result, out) = check(&dir.path().join("missing"));
        let err = result.unwrap_err();
        let partial = err.downcast_ref::<PartialOutcome>();
        assert_eq!(partial.map(PartialOutcome::status), Some(3), "{err:#}");
        assert!(out.starts_with("Account:  test\nvdir:     FAIL ("), "{out}");
        assert!(out.contains("does not exist"), "{out}");
    }
}

#[cfg(all(test, feature = "pimdir"))]
mod pimdir_tests {
    use std::fs::{self, OpenOptions};

    use io_pimdir::client::PimdirStore;
    use pimalaya_cli::error::code_of;

    use crate::{account::check::check_pimdir, config::PimdirConfig, error::ErrorCode};

    /// A collector holding the staging lock fails the check at once with
    /// `store-busy`, a store the reader opens being one a write may still
    /// not reach, and the check stages nothing into the blob tree.
    #[test]
    fn a_held_staging_lock_fails_the_check_as_busy() {
        let dir = crate::pimdir::client::store_dir();
        PimdirStore::open(dir.path())
            .unwrap()
            .ensure_collection("cal", "text/calendar")
            .unwrap();
        let collector = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.path().join("objects.lock"))
            .unwrap();
        collector.try_lock().unwrap();

        let config = PimdirConfig {
            root: dir.path().to_path_buf(),
            account: None,
        };
        let err = check_pimdir(config.clone()).unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::StoreBusy), "{err:#}");

        drop(collector);
        check_pimdir(config).unwrap();

        let objects = dir.path().join("objects");
        let left: Vec<_> = match fs::read_dir(&objects) {
            Ok(entries) => entries.map(|entry| entry.unwrap().path()).collect(),
            Err(_) => Vec::new(),
        };
        assert!(left.is_empty(), "{left:?}");
    }
}

#[cfg(all(test, feature = "msgraph"))]
mod msgraph_tests {
    use crate::{
        account::check::checked,
        error::ErrorCode,
        msgraph::backend::scripted::{answering, refusal},
    };

    /// A backend the server refuses fails its row with the refusal's code.
    #[test]
    fn a_refused_backend_row_carries_the_refusal_code() {
        let denied = refusal("ErrorAccessDenied");
        let result = answering(&[(403, &denied)]).list_calendars().map(|_| ());
        let check = checked("msgraph", result);

        assert!(!check.ok);
        assert_eq!(check.code, Some(ErrorCode::PermissionDenied));
    }
}

#[cfg(all(test, feature = "caldav"))]
mod caldav_tests {
    use io_free::run::Run;
    use io_webdav::{
        client::WebdavSession,
        rfc4918::{RESOURCETYPE, WebdavMultistatus, propfind::webdav_propfind},
    };
    use pimalaya_config::secret::SecretResolver;

    use crate::{
        account::check::{BackendCheck, caldav_tls, check_caldav_client, checked},
        caldav::client::{CaldavClient, build_auth, parse_server},
        config::CaldavConfig,
        http_script::{self, Requests, Script},
    };

    /// The origin of the scripted server.
    const ORIGIN: &str = "http://dav.example.org";

    /// The multistatus of a home answering its PROPFIND.
    const HOME: &str = "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\">\
        <d:response><d:href>/calendars/alice/</d:href><d:propstat><d:prop>\
        <d:resourcetype><d:collection/></d:resourcetype></d:prop>\
        <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>\
        </d:multistatus>";

    /// The `server` route to the scripted server.
    fn server() -> String {
        format!("server = \"{ORIGIN}/\"")
    }

    /// The `home` route to the scripted server.
    fn home() -> String {
        format!("home = \"{ORIGIN}/calendars/alice/\"")
    }

    /// A response of `status` carrying `body`.
    fn answer(status: u16, body: &str) -> Vec<u8> {
        http_script::response(status, "application/xml", body)
    }

    /// The block of `route` presenting a made-up password.
    fn credentialed(route: &str) -> CaldavConfig {
        let document = format!(
            "{route}\nauth.basic.username = \"alice\"\n\
             auth.basic.password.raw = \"made-up\""
        );
        toml::from_str(&document).unwrap()
    }

    /// The block of `route` configuring no `auth`.
    fn anonymous(route: &str) -> CaldavConfig {
        toml::from_str(route).unwrap()
    }

    /// The client the check opens on the route `config` names, over
    /// `script` rather than a connection.
    fn client(config: &CaldavConfig, script: Script) -> CaldavClient {
        let http_auth = build_auth(&config.auth, &mut SecretResolver::new()).unwrap();
        let base = match (&config.home, &config.server) {
            (Some(home), _) => home.clone(),
            (None, Some(server)) => parse_server(server).unwrap(),
            (None, None) => panic!("the block names no route"),
        };

        CaldavClient::scripted(script, WebdavSession::new(base, http_auth))
    }

    /// The row of a check of `config`, its server answering `responses`
    /// in turn, and the requests it received.
    fn check(config: &CaldavConfig, responses: Vec<Vec<u8>>) -> (BackendCheck, Requests) {
        let (script, requests) = Script::new(responses);
        let result = check_caldav_client(client(config, script), config);
        (checked("caldav", result), requests)
    }

    /// The head of each request of `requests`, its last line ended.
    fn heads(requests: &Requests) -> Vec<String> {
        let requests = requests.lock().unwrap();
        let head = |request: &Vec<u8>| {
            let request = String::from_utf8_lossy(request);
            let head = request.split("\r\n\r\n").next().unwrap_or_default();
            format!("{head}\r\n")
        };

        requests.iter().map(head).collect()
    }

    /// A row names the TLS its block configures over an `https` URL, and
    /// none over a cleartext `http` one.
    #[test]
    fn a_row_names_its_tls_unless_cleartext() {
        let row = |document: &str| {
            let config: CaldavConfig = toml::from_str(document).unwrap();
            let mut row = checked("caldav", Ok(()));
            row.tls = caldav_tls(&config);
            serde_json::to_value(row).unwrap()
        };

        let secure = row("server = \"https://example.org\"\n\
             tls.provider = \"native-tls\"\ntls.cert = \"/ca.pem\"");
        assert_eq!(
            secure.get("tls"),
            Some(&serde_json::json!({
                "provider": "native-tls",
                "crypto": null,
                "cert": "/ca.pem",
                "clientCert": null,
            })),
            "{secure}"
        );

        let cleartext = row("home = \"http://example.org/calendars/\"");
        assert_eq!(
            cleartext.get("tls"),
            Some(&serde_json::Value::Null),
            "{cleartext}"
        );
    }

    /// A credential the server refuses fails a pinned `home` as it fails
    /// discovery, with the same code and error, on one PROPFIND Depth 0
    /// presenting it.
    #[test]
    fn a_refused_credential_fails_the_home_route_as_the_server_route() {
        let refusal = || vec![answer(401, "Unauthorized")];

        let (server, requests) = check(&credentialed(&server()), refusal());
        assert!(!server.ok, "{server:?}");
        let discovery = heads(&requests);
        assert!(discovery[0].starts_with("PROPFIND / "), "{discovery:?}");

        let (home, requests) = check(&credentialed(&home()), refusal());
        assert!(!home.ok, "{home:?}");
        assert_eq!(home.code, server.code, "{home:?}");
        assert_eq!(home.error, server.error, "{home:?}");
        assert!(home.error.unwrap().contains("HTTP 401"));

        let heads = heads(&requests);
        assert_eq!(heads.len(), 1, "{heads:?}");
        let head = &heads[0];
        let lower = head.to_ascii_lowercase();
        assert!(head.starts_with("PROPFIND /calendars/alice/ "), "{head}");
        assert!(lower.contains("\r\ndepth: 0\r\n"), "{head}");
        assert!(lower.contains("\r\nauthorization: basic "), "{head}");
    }

    /// A 401 to a block with no `auth` says the account configures none,
    /// still uncoded, on the `home` route as on the `server` one; a
    /// credential refused says nothing of the kind.
    #[test]
    fn a_401_without_auth_names_the_missing_auth() {
        let refusal = || vec![answer(401, "Unauthorized")];

        for route in [server(), home()] {
            let (row, _) = check(&anonymous(&route), refusal());
            assert!(!row.ok, "{row:?}");
            assert_eq!(row.code, None, "{row:?}");
            let error = row.error.unwrap_or_default();
            assert!(
                error.contains("answered 401: it asks for credentials")
                    && error.contains("the account configures no `auth`"),
                "{error}"
            );
        }

        let (refused, _) = check(&credentialed(&server()), refusal());
        assert!(!refused.error.unwrap().contains("no `auth`"));
    }

    /// A home answering its PROPFIND passes the check.
    #[test]
    fn a_home_answering_its_propfind_passes() {
        let (home, requests) = check(&credentialed(&home()), vec![answer(207, HOME)]);
        assert!(home.ok, "{home:?}");

        let heads = heads(&requests);
        assert_eq!(heads.len(), 1, "{heads:?}");
        assert!(
            heads[0].starts_with("PROPFIND /calendars/alice/ "),
            "{heads:?}"
        );
    }

    /// A server closing the connection the check reuses, before answering
    /// its PROPFIND, gets the PROPFIND again on a fresh one, the check
    /// running it as every io-webdav request runs, and the check passes.
    ///
    /// The connection is the one an earlier PROPFIND of the session kept: a
    /// request lost with a reused connection is sent again when its method
    /// is safe, as io-http's layer decides.
    #[test]
    fn a_home_propfind_is_sent_again_on_a_fresh_connection() {
        let config = credentialed(&home());
        let (script, requests) =
            Script::new(vec![answer(207, HOME), Vec::new(), answer(207, HOME)]);
        let endpoints = script.endpoints();
        let mut client = client(&config, script);

        let CaldavClient { app, session } = &mut client;
        let earlier = app.run(|io| {
            session.run(io, async |http, base_url, _, _| {
                let props = &[RESOURCETYPE];
                let path = "/calendars/alice/";
                webdav_propfind::<WebdavMultistatus, _>(
                    http,
                    base_url,
                    None,
                    "calendula",
                    path,
                    0,
                    props,
                )
                .await
            })
        });
        earlier.unwrap();

        let home = checked("caldav", check_caldav_client(client, &config));
        assert!(home.ok, "{home:?}");

        let heads = heads(&requests);
        assert_eq!(heads.len(), 3, "{heads:?}");
        for head in &heads {
            assert!(head.starts_with("PROPFIND /calendars/alice/ "), "{heads:?}");
        }
        assert_eq!(endpoints.lock().unwrap().len(), 2);
    }

    /// A server closing the check's only connection before answering its
    /// PROPFIND fails the row uncoded, the PROPFIND written once: no
    /// earlier request kept that connection, so the layer does not send it
    /// again.
    #[test]
    fn a_home_closing_the_only_connection_fails_the_row_unresent() {
        let (home, requests) = check(&credentialed(&home()), vec![Vec::new()]);
        assert!(!home.ok, "{home:?}");
        assert_eq!(home.code, None, "{home:?}");

        let heads = heads(&requests);
        assert_eq!(heads.len(), 1, "{heads:?}");
        assert!(
            heads[0].starts_with("PROPFIND /calendars/alice/ "),
            "{heads:?}"
        );
    }
}
