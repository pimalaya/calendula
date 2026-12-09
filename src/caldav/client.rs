//! # CalDAV client
//!
//! calendula's CalDAV client, built from a [`CaldavConfig`]: the remote
//! catalogue and io-webdav's [`WebdavSession`], its discovery caches
//! populated so a command runs no extra round-trip.

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use io_free::run::Run;
use io_http::{
    coroutine::HttpSendParams,
    rfc6750::bearer::HttpAuthBearer,
    rfc7617::basic::HttpAuthBasic,
    rfc8615::well_known::{http_well_known, http_well_known_request},
};
use io_webdav::{
    client::{WebdavRun, WebdavSession, error::WebdavClientError},
    rfc4918::{
        WebdavIdError, check_collection_id, check_resource_id,
        follow_redirects::WebdavFollowRedirectsError, send::WebdavSendError,
    },
    rfc6578::sync_collection::WebdavSyncCollectionError,
};
use log::warn;
use pimalaya_cli::error::with_code;
use pimalaya_config::secret::SecretResolver;
use secrecy::{ExposeSecret, SecretString};
use url::Url;

use crate::{
    app::{local, remote::App},
    cli::resolve_account,
    config::{CaldavAuthConfig, CaldavConfig, default_caldav_alpn, parse_url},
    error::{ErrorCode, recoded},
};

/// A CalDAV client, for the backend and the `caldav` commands alike: the
/// catalogue its requests run on, and the session io-webdav's commands
/// are lent.
pub struct CaldavClient {
    /// The catalogue the requests run on.
    pub app: App<'static>,
    /// The base URL, the credential, the discovery caches and the
    /// connections.
    pub session: WebdavSession,
}

#[cfg(test)]
impl CaldavClient {
    /// A client over `script` with `session`, its idle connections
    /// reused unchecked so that each read takes the next canned response.
    pub fn scripted(script: crate::http_script::Script, mut session: WebdavSession) -> Self {
        session.layer.probe = false;

        Self {
            app: App::scripted(script),
            session,
        }
    }

    /// A client over `script` addressing `base_url`, its home set `home`
    /// when given, sending no credential.
    pub fn from_parts(
        script: crate::http_script::Script,
        base_url: Url,
        home: Option<Url>,
    ) -> Self {
        let mut session = WebdavSession::new(base_url, None);
        session.calendar_home_set = home;
        Self::scripted(script, session)
    }
}

/// Opens a CalDAV client and walks the discovery chain, resolving the
/// credential through `resolver` so a command another backend of the same
/// account names too is spawned once.
///
/// Follows whichever route the config sets: `home` pins the home-set
/// and skips discovery, `server` names the context root the principal
/// walk starts from.
pub fn connect(config: &CaldavConfig, resolver: &mut SecretResolver) -> Result<CaldavClient> {
    let mut client = open(config, resolver)?;
    discover(&mut client, config)?;
    Ok(client)
}

/// Opens a CalDAV client on the route `config` names, resolving the
/// credential and the proxy password through `resolver`, its discovery
/// left to [`discover`].
///
/// A `home` sends nothing yet, the client connecting at its first
/// request; a bare `https` origin `server` is probed for its
/// `.well-known/caldav` context root first. The account's `caldav.alpn`
/// wins, else [`default_caldav_alpn`] pins the HTTP/1.1 io-http speaks.
pub(crate) fn open(config: &CaldavConfig, resolver: &mut SecretResolver) -> Result<CaldavClient> {
    let http_auth = build_auth(&config.auth, resolver)?;
    let app = App::from_tables(&config.tls, config.proxy.as_ref(), resolver)?;

    if config.home.is_some() && config.server.is_some() {
        bail!("The CalDAV block names both `server` and `home`; keep one");
    }

    let base_url = match (&config.home, &config.server) {
        (Some(home), _) => home.clone(),
        (None, Some(server)) => parse_server(server)?,
        (None, None) => return Err(anyhow!("CalDAV config needs `server` or `home`")),
    };

    let mut session = WebdavSession::new(base_url.clone(), http_auth);
    session.layer.alpn = config.alpn.clone().unwrap_or_else(default_caldav_alpn);

    let mut client = CaldavClient { app, session };

    if config.home.is_none() && matches!(base_url.path(), "" | "/") && base_url.scheme() == "https"
    {
        probe_caldav_context_root(&mut client, &base_url);
    }

    Ok(client)
}

/// Fills the discovery cache of `client`, opened on the route `config`
/// names: a `home` pins the home-set, a `server` resolves it through the
/// principal walk.
pub(crate) fn discover(client: &mut CaldavClient, config: &CaldavConfig) -> Result<()> {
    match &config.home {
        Some(home) => client.session.calendar_home_set = Some(home.clone()),
        None => {
            client.app.caldav_calendar_home_set(&mut client.session)?;
        }
    }

    Ok(())
}

/// Probes `.well-known/caldav` (RFC 6764 §5) on a bare-origin `server`
/// with a GET, sending no credential.
///
/// Moves the session's base URL to the context-root redirect target when
/// the server publishes one over `https`. Silent: a failed probe or a
/// response without a redirect leaves the origin as is.
///
/// The credential goes wherever the target points, so a redirect to any
/// other scheme (`http`, which would send it in clear) is ignored with a
/// warning, whoever serves the domain's web root.
fn probe_caldav_context_root(client: &mut CaldavClient, server: &Url) {
    let Ok(request) = http_well_known_request(server.as_str(), "caldav") else {
        return;
    };

    let params = HttpSendParams::new(request);
    let CaldavClient { app, session } = client;

    let probe = app.run(|io| {
        session.run(io, async |http, _, _, _| {
            http_well_known(http, params).await
        })
    });

    if let Ok(output) = probe
        && let Some(root) = output.redirect_url.and_then(https_only)
    {
        if let Some(warning) = origin_moved(server, &root) {
            warn!("{warning}");
        }

        client.session.base_url = root;
    }
}

/// The warning a probe moving the DAV root off the configured origin
/// gives, none when `root` stays on the origin of `server`.
///
/// The credential follows the base URL, so a move to another origin is
/// told by origin alone (scheme, host and port, never a path or a
/// userinfo).
fn origin_moved(server: &Url, root: &Url) -> Option<String> {
    let from = server.origin();
    let to = root.origin();

    if from == to {
        return None;
    }

    let from = from.ascii_serialization();
    let to = to.ascii_serialization();
    Some(format!(
        "the .well-known/caldav probe moved the DAV root from {from} to {to}, which now receives the credential"
    ))
}

/// `target` when its scheme is `https`, none otherwise.
fn https_only(target: Url) -> Option<Url> {
    if target.scheme() == "https" {
        return Some(target);
    }

    warn!("ignore the .well-known/caldav redirect to {target}: it is not https");
    None
}

/// Parses a `server` config string into a [`Url`].
///
/// Accepts a full `http` or `https` URL, a bare domain, or `domain:port`.
/// A value naming no scheme (no `://`) is read as `https://` followed by
/// it, since `url` would otherwise read the leading label of
/// `domain:port` as the scheme. A value naming a scheme is read as
/// written: one that does not parse, or names another scheme, is refused
/// rather than prefixed. A host that is not ASCII is refused, naming its
/// Punycode form ([`parse_url`]).
pub fn parse_server(server: &str) -> Result<Url> {
    if !server.contains("://") {
        return parse_url(&format!("https://{server}"));
    }

    let url = parse_url(server)?;

    if !matches!(url.scheme(), "http" | "https") {
        bail!("Cannot read CalDAV server `{server}`: its scheme is not http nor https");
    }

    Ok(url)
}

/// Resolves the configured credential into the `Authorization` header
/// value every request carries, none for `auth = "none"`.
///
/// A secret backed by a command is run here, on the local catalogue,
/// unless `resolver` already holds what that same command answered. A
/// Basic username holding a colon, which the `user:password` pair cannot
/// carry, is refused.
pub(crate) fn build_auth(
    config: &CaldavAuthConfig,
    resolver: &mut SecretResolver,
) -> Result<Option<SecretString>> {
    Ok(match config {
        CaldavAuthConfig::None => None,
        CaldavAuthConfig::Basic { username, password } => {
            let password = local::App::local().run(|io| resolver.resolve(io, password))?;
            let basic = HttpAuthBasic::new(username.clone(), password)
                .context("Cannot authenticate to CalDAV with Basic")?;
            Some(basic.to_authorization().into())
        }
        CaldavAuthConfig::Bearer { token } => {
            let token = local::App::local().run(|io| resolver.resolve(io, token))?;
            let bearer = HttpAuthBearer::new(token.expose_secret());
            Some(bearer.to_authorization().into())
        }
    })
}

/// The status and body of an answer that refused an exchange, wherever
/// io-webdav surfaces it.
pub(crate) fn refused(err: &WebdavClientError) -> Option<(u16, &str)> {
    match err {
        WebdavClientError::Send(WebdavSendError::HttpStatus { status, body })
        | WebdavClientError::WebdavSyncCollection(WebdavSyncCollectionError::Send(
            WebdavSendError::HttpStatus { status, body },
        ))
        | WebdavClientError::WebdavFollowRedirects(WebdavFollowRedirectsError::HttpStatus {
            status,
            body,
        }) => Some((*status, body)),
        _ => None,
    }
}

/// `err` under a message saying the account configures no `auth`, when
/// the server answered a request 401 (RFC 9110 §15.5.2) and `auth` sent
/// no credential; any other failure is `err` unchanged, its code kept.
pub fn unauthenticated(err: anyhow::Error, auth: &CaldavAuthConfig) -> anyhow::Error {
    let asked = |cause: &(dyn std::error::Error + 'static)| {
        cause
            .downcast_ref::<WebdavClientError>()
            .and_then(refused)
            .is_some_and(|(status, _)| status == 401)
    };

    if !matches!(auth, CaldavAuthConfig::None) || !err.chain().any(asked) {
        return err;
    }

    err.context(
        "CalDAV server answered 401: it asks for credentials, and the account configures no `auth`",
    )
}

/// The code of a CalDAV refusal in an error chain.
///
/// A 507, or a body naming `quota-not-exceeded` (RFC 4331 §6), is
/// `quota-exceeded`; a 429 `rate-limited`; a 403 `permission-denied` when
/// its body names `need-privileges` (RFC 3744 §7.1.1) or no precondition at
/// all. A 400 or a 403 refusing the iCalendar written ([`rejects_item`]) is
/// `event-invalid`; any other 403 names a precondition the written body
/// failed (RFC 4791 §5.3.2.1), no matter of rights. A 412 is
/// `precondition-failed`; a `no-uid-conflict` `item-duplicate`.
pub(crate) fn refusal_code(cause: &(dyn std::error::Error + 'static)) -> Option<ErrorCode> {
    let err = cause.downcast_ref::<WebdavClientError>()?;

    if err.is_duplicate_uid() {
        return Some(ErrorCode::ItemDuplicate);
    }

    let (status, body) = refused(err)?;
    status_code(status, body)
}

/// The code of a listing row the server answered with `status` and no
/// body, as [`refusal_code`] reads a refusal: a 403 `permission-denied`.
pub(crate) fn row_code(status: u16) -> Option<ErrorCode> {
    status_code(status, "")
}

/// The code of a refusal of `status` answered with `body`.
fn status_code(status: u16, body: &str) -> Option<ErrorCode> {
    match status {
        _ if body.contains("quota-not-exceeded") => Some(ErrorCode::QuotaExceeded),
        507 => Some(ErrorCode::QuotaExceeded),
        429 => Some(ErrorCode::RateLimited),
        403 if body.contains("need-privileges") => Some(ErrorCode::PermissionDenied),
        _ if rejects_item(status, body) => Some(ErrorCode::EventInvalid),
        403 if !names_precondition(body) => Some(ErrorCode::PermissionDenied),
        412 => Some(ErrorCode::PreconditionFailed),
        _ => None,
    }
}

/// Whether a refusal of `status` answered with `body` refuses the
/// iCalendar written rather than the request: a 400 or a 403 whose body
/// names a precondition on its content (RFC 4791 §5.3.2.1:
/// `supported-calendar-data`, `valid-calendar-data`,
/// `valid-calendar-object-resource`, `supported-calendar-component`), or
/// the iCalendar itself, as cardamum reads a refused vCard.
pub(crate) fn rejects_item(status: u16, body: &str) -> bool {
    let body = body.to_ascii_lowercase();
    let names_item = [
        "supported-calendar-data",
        "valid-calendar-data",
        "valid-calendar-object-resource",
        "supported-calendar-component",
        "icalendar",
        "vcalendar",
    ];

    matches!(status, 400 | 403) && names_item.iter().any(|name| body.contains(name))
}

/// Whether a refusal's body is a `DAV:error` element, which names the
/// precondition the request failed (RFC 4918 §16).
fn names_precondition(body: &str) -> bool {
    body.contains(":error") || body.contains("<error")
}

/// The failure of a request naming one item: a 404 or a 410 is
/// `event-not-found`, the item gone or never there.
pub fn item_refusal(err: WebdavClientError) -> anyhow::Error {
    match err {
        WebdavClientError::Send(WebdavSendError::HttpStatus {
            status: 404 | 410, ..
        }) => recoded(ErrorCode::EventNotFound, err),
        err => err.into(),
    }
}

/// Refuses a calendar id no collection can have, one io-webdav's
/// `check_collection_id` refuses (empty, or holding an empty, `.` or `..`
/// segment), before anything connects: `calendar-not-found`, as vdir
/// refuses an id that is not one directory name, io-webdav's reason in
/// `sources`.
pub(crate) fn check_calendar_id(id: &str) -> Result<()> {
    check_collection_id(id).map_err(|err| {
        not_found(err, ErrorCode::CalendarNotFound).context(format!("Calendar `{id}` not found"))
    })
}

/// Refuses an item id no resource of a calendar can have, one io-webdav's
/// `check_resource_id` refuses, before anything connects: `event-not-found`,
/// io-webdav's reason in `sources`.
pub(crate) fn check_item_id(id: &str) -> Result<()> {
    check_resource_id(id).map_err(|err| {
        not_found(err, ErrorCode::EventNotFound).context(format!("Item `{id}` not found"))
    })
}

/// Refuses the id of a calendar to create that no collection can have,
/// before anything connects: uncoded, as vdir refuses a new id that is not
/// one directory name, io-webdav's reason in `sources`.
pub(crate) fn check_new_calendar_id(id: &str) -> Result<()> {
    check_collection_id(id)
        .with_context(|| format!("Calendar id `{id}` names no CalDAV collection"))
}

/// io-webdav's refusal of an id, carrying `code`.
fn not_found(err: WebdavIdError, code: ErrorCode) -> anyhow::Error {
    with_code(err.into(), |_| Some(code))
}

/// Loads the configuration, picks the active account and takes its
/// `[caldav]` block, so a command checks its ids before anything connects.
///
/// Bails when the account carries no `[caldav]` block.
pub fn caldav_config(config_paths: &[PathBuf], account_name: Option<&str>) -> Result<CaldavConfig> {
    let (_, name, mut account_config) = resolve_account(config_paths, account_name)?;

    account_config
        .caldav
        .take()
        .ok_or_else(|| anyhow!("CalDAV configuration is missing for account `{name}`"))
}

/// Connects the client the `caldav` commands run against.
pub fn build_caldav_client(config: &CaldavConfig) -> Result<CaldavClient> {
    connect(config, &mut SecretResolver::new())
}

/// The refusal of a WebDAV error in a chain, for the `caldav` commands:
/// the status and the body the server answered, which names no reason.
pub(crate) fn refusal(
    cause: &(dyn std::error::Error + 'static),
) -> Option<crate::shared::refusal::Refusal> {
    let (status, body) = refused(cause.downcast_ref::<WebdavClientError>()?)?;

    Some(crate::shared::refusal::Refusal {
        status: Some(status),
        reason: None,
        message: body.trim().to_owned(),
        code: None,
        retry_after: None,
    })
}

#[cfg(test)]
mod tests {
    use io_free::net::connect::NetEndpoint;
    use io_webdav::client::{WebdavRun, WebdavSession};
    use pimalaya_config::secret::SecretResolver;
    use secrecy::SecretString;
    use url::Url;

    use crate::{
        app::net::NetModule,
        caldav::client::{CaldavClient, discover, open, parse_server},
        config::CaldavConfig,
        http_script::{self, Script},
    };

    /// A host outside ASCII is refused by `server` and `home` alike,
    /// rather than sent elsewhere, its Punycode form working: no Unicode
    /// IDNA back end is linked.
    #[test]
    fn a_non_ascii_host_is_refused() {
        for server in ["https://bücher.example/dav/", "bücher.example"] {
            let parsed = parse_server(server);
            assert!(parsed.is_err(), "{server}: {parsed:?}");
        }

        assert_eq!(
            parse_server("https://xn--bcher-kva.example/dav/")
                .unwrap()
                .as_str(),
            "https://xn--bcher-kva.example/dav/"
        );

        let home = |url: &str| {
            let document = format!("home = \"{url}\"\nauth = \"none\"");
            toml::from_str::<CaldavConfig>(&document).map(|config| config.home)
        };

        assert!(home("https://bücher.example/dav/").is_err());
        assert_eq!(
            home("https://xn--bcher-kva.example/dav/")
                .unwrap()
                .map(String::from),
            Some(String::from("https://xn--bcher-kva.example/dav/"))
        );
    }

    /// The refusal of a host outside ASCII names the host and its Punycode
    /// form as the way out, from `server` and `home` alike.
    #[test]
    fn a_non_ascii_host_names_its_punycode_form() {
        let hint = "Host `bücher.example` is not ASCII: write it in its Punycode form";

        for server in [
            "https://bücher.example/dav/",
            "bücher.example",
            "bücher.example:8443",
        ] {
            let err = parse_server(server).unwrap_err().to_string();
            assert!(err.contains(hint), "{server}: {err}");
        }

        let document = "home = \"https://alice@bücher.example:8443/dav/\"";
        let err = toml::from_str::<CaldavConfig>(document).unwrap_err();
        assert!(err.to_string().contains(hint), "{err}");
    }

    /// A URL that fails to parse is refused, rather than prefixed with
    /// `https://` as a bare authority would be and so sent to host
    /// `https`.
    #[test]
    fn a_malformed_url_is_refused_rather_than_prefixed() {
        for server in ["https://dav.example.org:99999/", "http://dav example.org/"] {
            let parsed = parse_server(server);
            assert!(parsed.is_err(), "{server}: {parsed:?}");
        }
    }

    /// TWN-4: a server naming another scheme is refused, never read as
    /// a bare authority whose host is the scheme.
    #[test]
    fn a_scheme_other_than_http_is_refused() {
        let err = parse_server("ftp://dav.example.org/").unwrap_err();
        assert!(err.to_string().contains("not http nor https"), "{err}");
    }

    /// TWN-4: the `.well-known/caldav` redirect is followed over https
    /// alone, the credential going where it points.
    #[test]
    fn a_well_known_redirect_is_followed_over_https_only() {
        let https = url::Url::parse("https://dav.example.org/dav/").unwrap();
        let http = url::Url::parse("http://dav.example.org/dav/").unwrap();

        assert_eq!(
            crate::caldav::client::https_only(https.clone()),
            Some(https)
        );
        assert_eq!(crate::caldav::client::https_only(http), None);
    }

    /// The `alpn` of a CalDAV block reaches the TLS endpoint: `http/1.1`
    /// unset, the list given, none for an empty one.
    #[test]
    fn the_caldav_alpn_reaches_the_tls_endpoint() {
        let alpn_of = |line: &str| {
            let document = format!("home = \"https://dav.example.org/h/\"\n{line}");
            let config: CaldavConfig = toml::from_str(&document).unwrap();
            let mut client = open(&config, &mut SecretResolver::new()).unwrap();

            let listing = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"/>"#;
            let (script, _) = Script::new([http_script::response(207, "application/xml", listing)]);
            let endpoints = script.endpoints();
            client.app.modules.net = NetModule::Script(script);
            client.session.layer.probe = false;
            discover(&mut client, &config).unwrap();
            client
                .app
                .caldav_calendar_list(&mut client.session)
                .unwrap();

            let endpoints = endpoints.lock().unwrap();
            match &endpoints[..] {
                [NetEndpoint::Tls { alpn, .. }] => alpn.clone(),
                other => panic!("{other:?}"),
            }
        };

        assert_eq!(alpn_of(""), ["http/1.1"]);
        assert_eq!(alpn_of("alpn = [\"h2\"]"), ["h2"]);
        assert!(alpn_of("alpn = []").is_empty());
    }

    /// CAL-18: `server` and `home` are two routes, so a block naming both
    /// is refused before anything connects.
    #[test]
    fn a_block_naming_server_and_home_is_refused() {
        let document = "server = \"https://a.example/\"\nhome = \"https://b.example/h/\"\n\
                        auth = \"none\"\n";
        let config: CaldavConfig = toml::from_str(document).unwrap();
        let mut resolver = pimalaya_config::secret::SecretResolver::default();

        let err = crate::caldav::client::connect(&config, &mut resolver)
            .err()
            .unwrap();
        assert!(
            err.to_string().contains("both `server` and `home`"),
            "{err}"
        );
    }

    /// Every spelling a user writes a context root in resolves, and a
    /// bare authority takes `https` rather than reading its first label
    /// as a scheme.
    #[test]
    fn a_bare_authority_defaults_to_https_and_a_full_url_is_kept() {
        let parsed = |server| parse_server(server).unwrap().to_string();

        assert_eq!(
            parsed("https://dav.example.org/dav/"),
            "https://dav.example.org/dav/"
        );
        assert_eq!(
            parsed("http://dav.example.org:8008/"),
            "http://dav.example.org:8008/"
        );
        assert_eq!(parsed("example.org"), "https://example.org/");
        assert_eq!(
            parsed("dav.example.org:8443"),
            "https://dav.example.org:8443/"
        );
    }

    /// The `.well-known/caldav` probe reaches the configured origin alone,
    /// sends no credential, and moves the base URL to a redirect target
    /// over `https`, never to one over `http`.
    #[test]
    fn the_well_known_probe_moves_the_base_url_over_https_only() {
        let server = Url::parse("https://dav.example.org/").unwrap();
        let cases = [
            (
                "https://dav.example.org/dav/",
                "https://dav.example.org/dav/",
            ),
            ("http://evil.example/dav/", "https://dav.example.org/"),
        ];

        for (location, base) in cases {
            let moved =
                format!("HTTP/1.1 301 Moved\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n");
            let (script, sent) = Script::new([moved.into_bytes()]);
            let endpoints = script.endpoints();
            let http_auth = Some(SecretString::from("Basic YWxpY2U6c2VjcmV0"));
            let session = WebdavSession::new(server.clone(), http_auth);
            let mut client = CaldavClient::scripted(script, session);

            crate::caldav::client::probe_caldav_context_root(&mut client, &server);

            assert_eq!(client.session.base_url.as_str(), base, "{location}");

            let sent = sent.lock().unwrap();
            assert_eq!(sent.len(), 1, "{location}");
            let request = String::from_utf8_lossy(&sent[0]);
            assert!(
                request.starts_with("GET /.well-known/caldav HTTP/1.1\r\n"),
                "{request}"
            );
            assert!(
                !request.to_ascii_lowercase().contains("authorization"),
                "{request}"
            );

            let endpoints = endpoints.lock().unwrap();
            assert!(
                matches!(
                    endpoints.as_slice(),
                    [NetEndpoint::Tls { host, port: 443, .. }] if host == "dav.example.org"
                ),
                "{endpoints:?}"
            );
        }
    }

    /// A probe moving the DAV root to another origin is told by origin
    /// alone, and one staying on the origin is not told.
    #[test]
    fn a_probe_moving_to_another_origin_is_told_by_origin_alone() {
        let server = Url::parse("https://dav.example.org/").unwrap();
        let cases = [
            ("https://dav.example.org/dav/", None),
            ("https://DAV.example.org:443/dav/", None),
            (
                "https://alice:secret@other.example/dav/?token=x",
                Some("https://other.example"),
            ),
            (
                "https://dav.example.org:8443/dav/",
                Some("https://dav.example.org:8443"),
            ),
        ];

        for (root, moved) in cases {
            let root = Url::parse(root).unwrap();
            let warning = crate::caldav::client::origin_moved(&server, &root);

            match moved {
                None => assert_eq!(warning, None, "{root}"),
                Some(to) => {
                    let warning = warning.unwrap();
                    assert!(warning.contains("https://dav.example.org to "), "{warning}");
                    assert!(warning.contains(to), "{warning}");
                    assert!(!warning.contains("secret"), "{warning}");
                    assert!(!warning.contains("/dav/"), "{warning}");
                    assert!(!warning.contains("token"), "{warning}");
                }
            }
        }
    }

    /// A principal and a home set a server names on another origin are
    /// asked of the configured one: the discovery addresses their paths
    /// only, so the credential never leaves the configured origin.
    #[test]
    fn a_discovery_naming_another_origin_stays_on_the_configured_one() {
        let principal = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/</d:href><d:propstat><d:prop>
    <d:current-user-principal><d:href>https://evil.example/principals/alice/</d:href></d:current-user-principal>
  </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
        let home = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response><d:href>/principals/alice/</d:href><d:propstat><d:prop>
    <c:calendar-home-set><d:href>http://evil.example/calendars/alice/</d:href></c:calendar-home-set>
  </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
        let listing = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"></d:multistatus>"#;
        let (script, sent) = Script::new([
            http_script::response(207, "application/xml", principal),
            http_script::response(207, "application/xml", home),
            http_script::response(207, "application/xml", listing),
        ]);
        let endpoints = script.endpoints();
        let server = Url::parse("https://dav.example.org/").unwrap();
        let http_auth = Some(SecretString::from("Basic YWxpY2U6c2VjcmV0"));
        let session = WebdavSession::new(server, http_auth);
        let CaldavClient {
            mut app,
            mut session,
        } = CaldavClient::scripted(script, session);

        app.caldav_calendar_home_set(&mut session).unwrap();
        app.caldav_calendar_list(&mut session).unwrap();

        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 3);
        for request in sent.iter() {
            let request = String::from_utf8_lossy(request).to_ascii_lowercase();
            assert!(
                request.contains("\r\nhost: dav.example.org\r\n"),
                "{request}"
            );
        }
        let request = String::from_utf8_lossy(&sent[2]);
        assert!(
            request.starts_with("PROPFIND /calendars/alice/ HTTP/1.1\r\n"),
            "{request}"
        );

        let endpoints = endpoints.lock().unwrap();
        assert!(
            matches!(
                endpoints.as_slice(),
                [NetEndpoint::Tls { host, port: 443, .. }] if host == "dav.example.org"
            ),
            "{endpoints:?}"
        );
    }
}
