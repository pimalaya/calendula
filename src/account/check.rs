//! # Account check
//!
//! The `account check` command, reaching each backend of an account and
//! reporting, one by one, whether it answered, as pimalaya-cli's shared
//! [`AccountCheckOutput`] prints it.
//!
//! The backends of one account run on one raw client, so a secret command
//! two of them name is spawned once.

use std::path::PathBuf;

use anyhow::Result;
#[cfg(feature = "vdir")]
use anyhow::bail;
use clap::Parser;
#[cfg(network)]
use pimalaya_cli::account::BackendCheckTls;
use pimalaya_cli::{
    account::{self, AccountCheck, AccountCheckEvent, AccountCheckOutput},
    error::{PartialOutcome, with_code},
    printer::Printer,
};
#[cfg(network)]
use pimalaya_config::net::{RustlsCryptoConfig, TlsConfig, TlsProviderConfig};

#[cfg(any(feature = "caldav", feature = "pimdir"))]
use crate::client::{endpoint, opened};
#[cfg(feature = "vdir")]
use crate::config::VdirConfig;
#[cfg(any(
    feature = "caldav",
    feature = "jmap",
    feature = "msgraph",
    feature = "gcal"
))]
use crate::error::pim::report;
#[cfg(feature = "pimdir")]
use crate::pimdir::client::PimdirClient;
use crate::{
    backend::{Backend, not_built, unmatched},
    error::{code::ErrorCode, report::code},
    session::LoadedAccount,
};
#[cfg(feature = "caldav")]
use crate::{caldav::client::CaldavClient, config::CaldavConfig};
#[cfg(bindings)]
use crate::{client::Client, config::AccountConfig};
#[cfg(any(feature = "jmap", feature = "msgraph", feature = "gcal"))]
use io_pim::{capability::PimCapability, collection::PimCollectionListParams, run::PimRun};

/// One backend's verdict, coded by calendula's vocabulary.
pub type BackendCheck = account::BackendCheck<ErrorCode>;

/// Validate the account configuration.
///
/// Loads the configuration, picks the active account, then exercises
/// every backend the `--backend` flag allows, in the order `auto` tries
/// them: a local backend is checked against the filesystem, CalDAV by
/// resolving the calendar home-set or, on a pinned `home`, by a PROPFIND
/// on it, so a refused credential fails either way, JMAP by opening its
/// session, refused when it advertises no calendars, and listing the
/// calendars, gcal and msgraph by listing the calendars. Under `auto`, a
/// block of a backend this build leaves out fails its row with
/// `backend-not-built`, naming the cargo feature bringing it back.
///
/// Each backend prints an event as soon as it is checked, a sentence such
/// as `Checking caldav… OK, TLS` or `… FAIL (<why>)` on a terminal (none
/// when stdout is redirected), then a blank line and the report: how many
/// backends answered, then each failed one and why. A failed backend
/// exits the command with status 3, the report being the output rather
/// than a failure object.
///
/// JSON output: one `{"event": "backend-checked", "account", "backend",
/// "ok", "code", "error", "tls"}` line per backend as it is checked, then
/// `{"accounts": [{"account", "backends": [{"backend", "ok", "code",
/// "error", "tls"}]}]}`, `tls` `null` for a local backend or a cleartext
/// connection.
#[derive(Debug, Parser)]
pub struct AccountCheckCommand;

impl AccountCheckCommand {
    /// Checks every backend the account configures and `backend` allows,
    /// in the order `auto` resolves them, printing each as soon as it is
    /// checked, then the report.
    ///
    /// The report names every backend's outcome, so a failed one ends the
    /// command with the partial-outcome status.
    pub fn execute(
        self,
        printer: &mut impl Printer,
        config_paths: &[PathBuf],
        account_name: Option<&str>,
        backend: Backend,
    ) -> Result<()> {
        let loaded = LoadedAccount::load(config_paths, account_name)?;

        let mut names = loaded.config.backends();
        if backend == Backend::Auto {
            names.extend(loaded.config.not_built());
        } else {
            names.retain(|name| *name == backend.name());
        }

        if names.is_empty() {
            return Err(unmatched(backend));
        }

        #[cfg(bindings)]
        let mut client = Client::raw(&loaded);
        let mut backends = Vec::new();

        for (i, name) in names.iter().enumerate() {
            let check = match name.parse() {
                #[cfg(bindings)]
                Ok(backend) => check_backend(&mut client, &loaded.config, backend),
                #[cfg(not(bindings))]
                Ok(Backend::Auto) => checked(name, Ok(())),
                Err(_) => checked(name, Err(not_built(name))),
            };

            printer.event(AccountCheckEvent::BackendChecked {
                account: loaded.name.clone(),
                check: check.clone(),
                last: i + 1 == names.len(),
            })?;
            backends.push(check);
        }

        #[cfg(bindings)]
        client.close();

        let output = AccountCheckOutput {
            accounts: vec![AccountCheck {
                account: loaded.name,
                backends,
            }],
        };
        let ok = output.ok();
        printer.out(output)?;

        match ok {
            true => Ok(()),
            false => Err(PartialOutcome::default().into()),
        }
    }
}

/// Checks `backend`, which `config` declares, on `client`.
#[cfg(bindings)]
#[cfg_attr(not(feature = "caldav"), allow(unused_variables))]
fn check_backend(client: &mut Client, config: &AccountConfig, backend: Backend) -> BackendCheck {
    let name = backend.name();
    match backend {
        Backend::Auto => checked(name, Err(unmatched(backend))),
        #[cfg(feature = "vdir")]
        Backend::Vdir => checked(name, config.vdir.as_ref().map_or(Ok(()), check_vdir)),
        #[cfg(feature = "pimdir")]
        Backend::Pimdir => checked(name, check_pimdir(client)),
        #[cfg(feature = "caldav")]
        Backend::Caldav => {
            let mut check = checked(name, check_caldav(client));
            check.tls = config.caldav.as_ref().and_then(caldav_tls);
            check
        }
        #[cfg(feature = "jmap")]
        Backend::Jmap => {
            let mut check = checked(name, check_calendars(client, backend));
            let jmap = config.jmap.as_ref();
            let jmap = jmap.filter(|jmap| !is_cleartext(&jmap.server));
            check.tls = jmap.map(|jmap| trust(&jmap.tls));
            check
        }
        #[cfg(feature = "msgraph")]
        Backend::Msgraph => {
            let mut check = checked(name, check_calendars(client, backend));
            check.tls = config.msgraph.as_ref().map(|msgraph| trust(&msgraph.tls));
            check
        }
        #[cfg(feature = "gcal")]
        Backend::Gcal => {
            let mut check = checked(name, check_calendars(client, backend));
            check.tls = config.gcal.as_ref().map(|gcal| trust(&gcal.tls));
            check
        }
    }
}

/// The vdir home has to be a directory that exists: everything else is
/// a per-collection concern a command reports on its own.
///
/// The path arrives shell-expanded, the loader expanding
/// `VdirConfig::root`.
#[cfg(feature = "vdir")]
fn check_vdir(config: &VdirConfig) -> Result<()> {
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
fn check_pimdir(client: &mut Client) -> Result<()> {
    client.open(Backend::Pimdir)?;

    let session = opened(endpoint!(client, Pimdir)?)?;
    let pimdir = PimdirClient {
        session,
        name: &client.name,
        account: &client.account,
    };
    pimdir.probe()
}

/// Resolves the calendar home-set, exercising DNS, TLS, authentication
/// and the discovery chain in one go.
///
/// A pinned `home` skips discovery, so the check sends it one `PROPFIND`
/// of depth 0 instead, which a refused credential fails. It is the
/// check's first request: lost with the connection it opened, it fails,
/// never sent again. A 401 to a block with no `auth` says the block
/// configures none.
#[cfg(feature = "caldav")]
fn check_caldav(client: &mut Client) -> Result<()> {
    use io_webdav::pim::WebdavPimRoot;

    client.open(Backend::Caldav)?;

    let endpoint = endpoint!(client, Caldav)?;
    if let WebdavPimRoot::Server(_) = endpoint.config.root {
        return Ok(());
    }

    let config = endpoint.config.clone();
    let mut caldav = CaldavClient {
        app: &mut client.app,
        session: opened(endpoint)?,
    };
    let answered = caldav.propfind_home();
    answered.map_err(|err| report(config.error(err)))
}

/// Opens `backend` and lists its calendars: that resolves the credential,
/// opens the TLS connection and exercises the authorization in one go,
/// which a bare connect would not. The JMAP session is refused when it
/// advertises no calendars.
#[cfg(any(feature = "jmap", feature = "msgraph", feature = "gcal"))]
fn check_calendars(client: &mut Client, backend: Backend) -> Result<()> {
    client.open(backend)?;

    let backends = &mut client.backends.pim;
    backends.set_override(PimCapability::CalendarList, backend.name());

    let listed = client.app.calendar_list(backends, &PimCollectionListParams);
    listed.map(drop).map_err(report)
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
#[cfg(network)]
fn trust(tls: &TlsConfig) -> BackendCheckTls {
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

/// The row of `backend` that `result` checked, coded by calendula's chain
/// walk, which reads a server refusal off its typed error.
fn checked(backend: &'static str, result: Result<()>) -> BackendCheck {
    let result = result.map_err(|err| with_code(err, code));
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
        assert_eq!(out, "1/1 backends of test answered\n");

        let (result, out) = check(&dir.path().join("missing"));
        let err = result.unwrap_err();
        let partial = err.downcast_ref::<PartialOutcome>();
        assert_eq!(partial.map(PartialOutcome::status), Some(3), "{err:#}");
        assert!(
            out.starts_with("0/1 backends of test answered, failed:\n"),
            "{out}"
        );
        let vdir = out.lines().find(|line| line.starts_with("vdir:"));
        let vdir = vdir.unwrap_or_default();
        assert!(
            vdir.contains("FAIL (") && vdir.contains("does not exist"),
            "{out}"
        );
    }
}

#[cfg(all(test, feature = "pimdir"))]
mod pimdir_tests {
    use std::fs::{self, OpenOptions};

    use io_pimdir::client::PimdirStore;
    use pimalaya_cli::error::code_of;
    use tempfile::tempdir;

    use crate::{
        account::check::check_pimdir,
        client::Client,
        config::{AccountConfig, Config, PimdirConfig},
        error::code::ErrorCode,
        session::LoadedAccount,
    };

    /// A collector holding the staging lock fails the check at once with
    /// `store-busy`, a store the reader opens being one a write may still
    /// not reach, and the check stages nothing into the blob tree.
    #[test]
    fn a_held_staging_lock_fails_the_check_as_busy() {
        let dir = tempdir().unwrap();
        let store = PimdirStore::open(dir.path()).unwrap();
        store.ensure_collection("cal", "text/calendar").unwrap();
        let collector = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.path().join("objects.lock"))
            .unwrap();
        collector.try_lock().unwrap();

        let account = AccountConfig {
            pimdir: Some(PimdirConfig {
                root: dir.path().to_path_buf(),
                account: None,
            }),
            ..Default::default()
        };
        let loaded = LoadedAccount::new(Config::default(), String::from("a"), account);
        let err = check_pimdir(&mut Client::raw(&loaded)).unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::StoreBusy), "{err:#}");

        drop(collector);
        check_pimdir(&mut Client::raw(&loaded)).unwrap();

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

    use crate::{account::check::checked, error::code::ErrorCode};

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
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    use serde_json::{Value, json};

    use crate::{
        account::check::{BackendCheck, caldav_tls, check_backend, checked},
        backend::Backend,
        client::Client,
        config::{AccountConfig, CaldavConfig, Config},
        session::LoadedAccount,
    };

    /// The multistatus of a home answering its PROPFIND.
    const HOME: &str = "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\">\
        <d:response><d:href>/calendars/alice/</d:href><d:propstat><d:prop>\
        <d:resourcetype><d:collection/></d:resourcetype></d:prop>\
        <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>\
        </d:multistatus>";

    /// The row of a check of the `route` (`home` or `server`) of a server
    /// on loopback answering one request `status` and `body`, and the head
    /// of that request; the block presents a made-up password, or
    /// configures no `auth`.
    fn row(route: &str, credentialed: bool, status: &str, body: &str) -> (BackendCheck, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let answer = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/xml\r\ncontent-length: {}\r\n\
             connection: close\r\n\r\n{body}",
            body.len()
        );
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 4096];
            while !String::from_utf8_lossy(&request).contains("</propfind>")
                && !String::from_utf8_lossy(&request).contains(":propfind>")
            {
                let read = stream.read(&mut chunk).unwrap();
                assert_ne!(read, 0, "no PROPFIND");
                request.extend_from_slice(&chunk[..read]);
            }
            stream.write_all(answer.as_bytes()).unwrap();
            let request = String::from_utf8_lossy(&request).into_owned();
            request.split("\r\n\r\n").next().unwrap().to_owned()
        });

        let auth = match credentialed {
            true => "auth.basic.username = \"alice\"\nauth.basic.password.raw = \"made-up\"",
            false => "",
        };
        let document = format!("{route} = \"http://{address}/calendars/alice/\"\n{auth}");
        let account = AccountConfig {
            caldav: Some(toml::from_str(&document).unwrap()),
            ..Default::default()
        };
        let loaded = LoadedAccount::new(Config::default(), String::from("a"), account);
        let mut client = Client::raw(&loaded);
        let row = check_backend(&mut client, &loaded.config, Backend::Caldav);
        (row, server.join().unwrap())
    }

    /// The value of the header `name` of the request `head`.
    fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
        let mut headers = head.lines().filter_map(|line| line.split_once(": "));
        let (_, value) = headers.find(|(key, _)| key.eq_ignore_ascii_case(name))?;
        Some(value)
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
        let refused = "401 Unauthorized";
        let (server, _) = row("server", true, refused, "Unauthorized");
        assert!(!server.ok, "{server:?}");

        let (home, request) = row("home", true, refused, "Unauthorized");
        assert!(!home.ok, "{home:?}");
        assert_eq!(home.code, server.code, "{home:?}");
        assert_eq!(home.error, server.error, "{home:?}");
        assert!(home.error.unwrap().contains("HTTP 401"));

        assert!(request.starts_with("PROPFIND /calendars/alice/ "));
        assert_eq!(header(&request, "Depth"), Some("0"));
        let authorization = header(&request, "Authorization").unwrap_or_default();
        assert!(authorization.starts_with("Basic "), "{authorization}");
    }

    /// A 401 to a block with no `auth` says the account configures none,
    /// still uncoded, on the `home` route as on the `server` one; a
    /// credential refused says nothing of the kind.
    #[test]
    fn a_401_without_auth_names_the_missing_auth() {
        let refused = "401 Unauthorized";

        for route in ["home", "server"] {
            let (row, request) = row(route, false, refused, "Unauthorized");
            assert_eq!(header(&request, "Authorization"), None);
            assert!(!row.ok, "{row:?}");
            assert_eq!(row.code, None, "{row:?}");
            let error = row.error.unwrap_or_default();
            assert!(
                error.contains("answered 401: it asks for credentials")
                    && error.contains("the account configures no `auth`"),
                "{error}"
            );
        }

        let (row, _) = row("server", true, refused, "Unauthorized");
        assert!(!row.error.unwrap().contains("no `auth`"));
    }

    /// A home answering its PROPFIND passes the check, on that one request.
    #[test]
    fn a_home_answering_its_propfind_passes() {
        let (home, request) = row("home", true, "207 Multi-Status", HOME);
        assert!(home.ok, "{home:?}");
        assert!(request.starts_with("PROPFIND /calendars/alice/ "));
    }
}
