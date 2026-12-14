//! # Account check
//!
//! The `account check` command, testing each backend of an account, as
//! pimalaya-cli's shared [`AccountCheckOutput`] prints it.

use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Parser;
use pimalaya_cli::{
    account::{self, AccountCheck, AccountCheckOutput},
    error::PartialOutcome,
    printer::Printer,
};

use crate::{
    backend::{self, Backend},
    cli::resolve_account,
    config::AccountConfig,
    error::ErrorCode,
};

#[cfg(any(
    feature = "caldav",
    feature = "jmap",
    feature = "gcal",
    feature = "msgraph"
))]
use pimalaya_cli::account::BackendCheckTls;
#[cfg(any(
    feature = "caldav",
    feature = "jmap",
    feature = "gcal",
    feature = "msgraph"
))]
use pimalaya_config::{net::TlsConfig, secret::SecretResolver};

#[cfg(any(
    feature = "vdir",
    feature = "caldav",
    feature = "jmap",
    feature = "pimdir",
    feature = "gcal",
    feature = "msgraph"
))]
use crate::error;
#[cfg(any(
    feature = "vdir",
    feature = "caldav",
    feature = "jmap",
    feature = "pimdir",
    feature = "gcal",
    feature = "msgraph"
))]
use pimalaya_cli::error::with_code;

#[cfg(feature = "caldav")]
use crate::{
    caldav::client::{self, CaldavClient, discover, unauthenticated},
    config::CaldavConfig,
};
#[cfg(feature = "caldav")]
use io_free::{io::Io, run::Run};
#[cfg(feature = "caldav")]
use io_http::coroutine::Http;
#[cfg(feature = "caldav")]
use io_webdav::{
    client::error::WebdavClientError,
    rfc4918::{RESOURCETYPE, WebdavMultistatus, propfind::webdav_propfind},
};
#[cfg(feature = "caldav")]
use secrecy::SecretString;
#[cfg(feature = "caldav")]
use url::Url;

#[cfg(feature = "vdir")]
use crate::config::VdirConfig;

#[cfg(feature = "pimdir")]
use crate::config::PimdirConfig;

#[cfg(feature = "jmap")]
use crate::{config::JmapConfig, jmap::backend::JmapBackend};

#[cfg(feature = "msgraph")]
use crate::{config::MsgraphConfig, msgraph::backend::MsgraphBackend};

#[cfg(feature = "gcal")]
use crate::{config::GcalConfig, gcal::backend::GcalBackend};

/// One backend's verdict, coded by calendula's vocabulary.
pub type BackendCheck = account::BackendCheck<ErrorCode>;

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
fn check_vdir(config: VdirConfig) -> Result<()> {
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
fn check_pimdir(config: PimdirConfig) -> Result<()> {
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
fn check_caldav(config: CaldavConfig, resolver: &mut SecretResolver) -> Result<()> {
    let client = client::open(&config, resolver)?;
    check_caldav_client(client, &config)
}

/// The check of `client`, opened on the route `config` names: discovery,
/// io-webdav's, on a `server`, else [`caldav_check`] on a pinned `home`, a
/// failure of either read by [`unauthenticated`].
///
/// [`unauthenticated`]: crate::caldav::client::unauthenticated
#[cfg(feature = "caldav")]
fn check_caldav_client(mut client: CaldavClient, config: &CaldavConfig) -> Result<()> {
    let mut check = || -> Result<()> {
        discover(&mut client, config)?;

        let Some(home) = &config.home else {
            return Ok(());
        };

        let CaldavClient { app, session } = &mut client;
        app.run(|io| {
            session.run(io, async |http, base, auth, ua| {
                caldav_check(http, base, auth, ua, home).await
            })
        })?;

        Ok(())
    };

    check().map_err(|err| unauthenticated(err, &config.auth))
}

/// The check of a pinned calendar `home`: one PROPFIND Depth 0 on it
/// asking its resource type, which presents the credential as every
/// command does, so a refused one fails the home route as it fails
/// discovery on the server route.
#[cfg(feature = "caldav")]
pub(crate) async fn caldav_check(
    http: Io<Http>,
    base: &Url,
    auth: Option<&SecretString>,
    ua: &str,
    home: &Url,
) -> Result<(), WebdavClientError> {
    let props = &[RESOURCETYPE];
    let path = home.path();
    let propfind = webdav_propfind::<WebdavMultistatus, _>(http, base, auth, ua, path, 0, props);
    propfind.await.map_err(WebdavClientError::from)?;
    Ok(())
}

/// Opening the session is the check: it resolves the credential, fetches
/// the session over TLS, which exercises the authorization, and fails when
/// the session advertises no JMAP for Calendars; listing the calendars then
/// exercises the calendar account.
#[cfg(feature = "jmap")]
fn check_jmap(config: JmapConfig, resolver: &mut SecretResolver) -> Result<()> {
    JmapBackend::new(config, resolver)?.list_calendars()?;
    Ok(())
}

/// Listing the calendars is the check: it resolves the token secret,
/// opens the TLS connection and exercises the authorization in one go,
/// which a bare connect would not.
#[cfg(feature = "msgraph")]
fn check_msgraph(config: MsgraphConfig, resolver: &mut SecretResolver) -> Result<()> {
    MsgraphBackend::new(config, resolver)?.list_calendars()?;
    Ok(())
}

#[cfg(feature = "gcal")]
fn check_gcal(config: GcalConfig, resolver: &mut SecretResolver) -> Result<()> {
    GcalBackend::new(config, resolver)?.list_calendars()?;
    Ok(())
}

/// The TLS of a CalDAV block, `None` when its home or server names a
/// cleartext `http` URL.
#[cfg(feature = "caldav")]
fn caldav_tls(config: &CaldavConfig) -> Option<BackendCheckTls> {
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
fn trust(tls: &TlsConfig) -> BackendCheckTls {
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
        error: Some(backend::not_built(backend)),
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
    let result = result.map_err(|err| with_code(err, error::code));
    BackendCheck::new(backend, result)
}

#[cfg(all(test, feature = "vdir"))]
mod tests {
    use core::{fmt, slice};
    use std::{fs, path::Path};

    use anyhow::Result;
    use pimalaya_cli::{error::PartialOutcome, output::Bytes, printer::Printer};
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

        fn event<T: fmt::Display + Serialize>(&mut self, _event: T) -> Result<()> {
            Ok(())
        }

        fn out_bytes(&mut self, _bytes: Bytes) -> Result<()> {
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
        let check = |home: &Path| {
            fs::write(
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
                slice::from_ref(&config),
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
    use std::{
        fs::{self, OpenOptions},
        ops::Deref,
    };

    use io_pimdir::client::PimdirStore;
    use pimalaya_cli::error::code_of;
    use tempfile::{TempDir, tempdir};

    use crate::{account::check::check_pimdir, config::PimdirConfig, error::ErrorCode};

    /// A temporary directory holding a pimdir store this process owns for as
    /// long as the directory lives.
    ///
    /// A store opened again after its last handle dropped takes its owner lock
    /// anew, and a child another test spawns holds the dropped lock until it
    /// executes, so that open finds the store owned. The handle held here keeps
    /// the lock in this process: every later open shares it.
    struct StoreDir {
        _owner: PimdirStore,
        dir: TempDir,
    }

    impl Deref for StoreDir {
        type Target = TempDir;

        fn deref(&self) -> &TempDir {
            &self.dir
        }
    }

    /// A fresh [`StoreDir`], its store created.
    fn store_dir() -> StoreDir {
        let dir = tempdir().unwrap();
        let owner = PimdirStore::open(dir.path()).unwrap();

        StoreDir { _owner: owner, dir }
    }

    /// A collector holding the staging lock fails the check at once with
    /// `store-busy`, a store the reader opens being one a write may still
    /// not reach, and the check stages nothing into the blob tree.
    #[test]
    fn a_held_staging_lock_fails_the_check_as_busy() {
        let dir = store_dir();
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
    use anyhow::Error;
    use io_msgraph::v1::send::{MsgraphApiError, MsgraphSendError};

    use crate::{account::check::checked, error::ErrorCode};

    /// A backend the server refuses fails its row with the refusal's code.
    #[test]
    fn a_refused_backend_row_carries_the_refusal_code() {
        let denied = MsgraphApiError {
            status: 403,
            code: String::from("ErrorAccessDenied"),
            message: String::from("Access is denied"),
            method: String::from("GET"),
            retry_after: None,
            www_authenticate: None,
            request_id: None,
        };
        let refused = Error::new(MsgraphSendError::Api(Box::new(denied)));
        let check = checked("msgraph", Err(refused));

        assert!(!check.ok);
        assert_eq!(check.code, Some(ErrorCode::PermissionDenied));
    }
}

#[cfg(all(test, feature = "caldav"))]
mod caldav_tests {
    use std::{future::Future, pin::pin};

    use anyhow::Error;
    use io_free::{
        buffer::ReadBufferNone,
        io::Io,
        pump::{Pump, PumpState},
    };
    use io_http::{
        coroutine::{Http, HttpOutput, HttpYield},
        rfc9110::{request::HttpRequest, response::HttpResponse, status::HttpStatusCode},
    };
    use io_webdav::{
        client::error::WebdavClientError,
        rfc5397::current_user_principal::webdav_current_user_principal,
    };
    use pimalaya_config::secret::SecretResolver;
    use serde_json::{Value, json};
    use url::Url;

    use crate::{
        account::check::{BackendCheck, caldav_check, caldav_tls, checked},
        caldav::client::{build_auth, unauthenticated},
        config::CaldavConfig,
    };

    /// Drives `coroutine` by hand over io-http's `Http`, each request it
    /// sends answered with the next of `replies`, and returns its output
    /// with the requests it sent, in order.
    fn drive<F: Future>(coroutine: F, replies: Vec<HttpResponse>) -> (F::Output, Vec<HttpRequest>) {
        let coroutine = pin!(coroutine);
        let mut pump = Pump::<Http, _, _>::new(coroutine, ReadBufferNone::default());
        let mut replies = replies.into_iter();
        let mut sent = Vec::new();

        let output = loop {
            match pump.resume() {
                PumpState::Yielded {
                    request: HttpYield::Send(params),
                    answer,
                } => {
                    sent.push(params.request);
                    let reply = replies.next().expect("a reply for each request");
                    answer.reply(HttpOutput::Send(Ok(reply)));
                }
                PumpState::Yielded { .. } => panic!("a request other than a send"),
                PumpState::Complete(output) => break output,
            }
        };

        assert!(replies.next().is_none(), "a reply left unasked");
        (output, sent)
    }

    /// A response of `status` carrying `body`.
    fn answer(status: u16, body: &str) -> HttpResponse {
        HttpResponse {
            status: HttpStatusCode(status),
            version: String::from("HTTP/1.1"),
            headers: vec![(
                String::from("content-type"),
                String::from("application/xml"),
            )],
            body: body.as_bytes().to_vec(),
        }
    }

    /// The value of the header `name` of `request`.
    fn header<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
        let mut headers = request.headers.iter();
        let (_, value) = headers.find(|(key, _)| key.eq_ignore_ascii_case(name))?;
        Some(value.as_str())
    }

    /// The origin of the server.
    const ORIGIN: &str = "http://dav.example.org";

    /// The multistatus of a home answering its PROPFIND.
    const HOME: &str = "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\">\
        <d:response><d:href>/calendars/alice/</d:href><d:propstat><d:prop>\
        <d:resourcetype><d:collection/></d:resourcetype></d:prop>\
        <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>\
        </d:multistatus>";

    /// The block presenting a made-up password, or configuring no `auth`.
    fn config(credentialed: bool) -> CaldavConfig {
        let auth = match credentialed {
            true => "auth.basic.username = \"alice\"\nauth.basic.password.raw = \"made-up\"",
            false => "",
        };
        let document = format!("home = \"{ORIGIN}/calendars/alice/\"\n{auth}");
        toml::from_str(&document).unwrap()
    }

    /// The row of a check of a pinned home, the PROPFIND answered with
    /// `reply`, and the request it sent.
    fn home_row(config: &CaldavConfig, reply: HttpResponse) -> (BackendCheck, HttpRequest) {
        let auth = build_auth(&config.auth, &mut SecretResolver::new()).unwrap();
        let home = config.home.clone().unwrap();
        let base = home.clone();
        let check = caldav_check(Io::new(), &base, auth.as_ref(), "calendula", &home);
        let (checked_home, mut sent) = drive(check, vec![reply]);

        let result = checked_home.map_err(|err| unauthenticated(err.into(), &config.auth));
        (checked("caldav", result), sent.remove(0))
    }

    /// The row of discovery on a `server`, its first PROPFIND, the one
    /// asking the principal, answered with `reply`.
    fn server_row(config: &CaldavConfig, reply: HttpResponse) -> BackendCheck {
        let auth = build_auth(&config.auth, &mut SecretResolver::new()).unwrap();
        let base = Url::parse(&format!("{ORIGIN}/")).unwrap();
        let principal =
            webdav_current_user_principal(Io::<Http>::new(), &base, auth.as_ref(), "calendula");
        let (discovered, _) = drive(principal, vec![reply]);

        let result = discovered
            .map(|_| ())
            .map_err(|err| unauthenticated(Error::new(WebdavClientError::from(err)), &config.auth));
        checked("caldav", result)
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
            Some(&json!({
                "provider": "native-tls",
                "crypto": null,
                "cert": "/ca.pem",
                "clientCert": null,
            })),
            "{secure}"
        );

        let cleartext = row("home = \"http://example.org/calendars/\"");
        assert_eq!(cleartext.get("tls"), Some(&Value::Null), "{cleartext}");
    }

    /// A credential the server refuses fails a pinned `home` as it fails
    /// discovery, with the same code and error, on one PROPFIND Depth 0
    /// presenting it.
    #[test]
    fn a_refused_credential_fails_the_home_route_as_the_server_route() {
        let config = config(true);
        let server = server_row(&config, answer(401, "Unauthorized"));
        assert!(!server.ok, "{server:?}");

        let (home, request) = home_row(&config, answer(401, "Unauthorized"));
        assert!(!home.ok, "{home:?}");
        assert_eq!(home.code, server.code, "{home:?}");
        assert_eq!(home.error, server.error, "{home:?}");
        assert!(home.error.unwrap().contains("HTTP 401"));

        assert_eq!(request.method, "PROPFIND");
        assert_eq!(request.url.path(), "/calendars/alice/");
        assert_eq!(header(&request, "Depth"), Some("0"));
        let authorization = header(&request, "Authorization").unwrap_or_default();
        assert!(authorization.starts_with("Basic "), "{authorization}");
    }

    /// A 401 to a block with no `auth` says the account configures none,
    /// still uncoded, on the `home` route as on the `server` one; a
    /// credential refused says nothing of the kind.
    #[test]
    fn a_401_without_auth_names_the_missing_auth() {
        let anonymous = config(false);
        let (home, request) = home_row(&anonymous, answer(401, "Unauthorized"));
        let server = server_row(&anonymous, answer(401, "Unauthorized"));
        assert_eq!(header(&request, "Authorization"), None);

        for row in [home, server] {
            assert!(!row.ok, "{row:?}");
            assert_eq!(row.code, None, "{row:?}");
            let error = row.error.unwrap_or_default();
            assert!(
                error.contains("answered 401: it asks for credentials")
                    && error.contains("the account configures no `auth`"),
                "{error}"
            );
        }

        let refused = server_row(&config(true), answer(401, "Unauthorized"));
        assert!(!refused.error.unwrap().contains("no `auth`"));
    }

    /// A home answering its PROPFIND passes the check, on that one request.
    #[test]
    fn a_home_answering_its_propfind_passes() {
        let (home, request) = home_row(&config(true), answer(207, HOME));
        assert!(home.ok, "{home:?}");
        assert_eq!(request.method, "PROPFIND");
        assert_eq!(request.url.path(), "/calendars/alice/");
    }
}
