//! # JMAP client
//!
//! calendula's JMAP client, built from a [`JmapConfig`]: the remote
//! catalogue and io-jmap's [`JmapClientState`], holding the credential and
//! the session, read when the client opens and refused when it serves no
//! calendars.

#[cfg(test)]
use std::sync::Arc;

use anyhow::{Result, bail};
use base64_codec::codec::Base64Codec;
use io_free::run::Run;
use io_jmap::{
    calendars::JMAP_CALENDARS_CAPABILITY,
    client::{JmapClientState, JmapRun},
    rfc8620::session::JmapSession,
};
use pimalaya_config::secret::SecretResolver;
use secrecy::{ExposeSecret, SecretString};
use url::Url;

use crate::{
    app::{local, remote::App},
    config::{JmapAuthConfig, JmapConfig, parse_server, parse_url},
};

/// A JMAP client: the catalogue its requests run on, and the state
/// io-jmap's commands are lent.
pub struct JmapClient {
    /// The catalogue the requests run on.
    pub app: App<'static>,
    /// The credential, the session and the connections.
    pub state: JmapClientState,
}

#[cfg(test)]
impl JmapClient {
    /// A client over `script` addressing `session` with `http_auth`, its
    /// idle connections reused unchecked so that each read takes the next
    /// canned response.
    pub fn from_parts(
        script: crate::http_script::Script,
        http_auth: SecretString,
        session: JmapSession,
    ) -> Self {
        let mut state = JmapClientState::new(http_auth);
        state.session = Some(Arc::new(session));
        state.http.probe = false;

        Self {
            app: App::scripted(script),
            state,
        }
    }
}

/// Opens a JMAP client and reads its session, a bare server name
/// discovered through `/.well-known/jmap`.
///
/// The credential and the proxy password go through `resolver`, so an
/// account naming one credential command from several of its backends
/// spawns it once.
pub fn connect(config: JmapConfig, resolver: &mut SecretResolver) -> Result<JmapClient> {
    let http_auth = http_auth(config.auth, resolver)?;
    let url = parse_jmap_server(&config.server)?;
    let app = App::from_tables(&config.tls, config.proxy.as_ref(), resolver)?;

    let mut state = JmapClientState::new(http_auth);
    state.http.alpn = config.alpn;

    let mut client = JmapClient { app, state };
    let session = client.app.jmap_session_get(&mut client.state, &url)?;
    check_session(&session)?;

    Ok(client)
}

/// The URL of the `jmap.server` key: a bare authority over `https`, the
/// `jmap` and `jmaps` schemes standing for `http` and `https`.
pub fn parse_jmap_server(server: &str) -> Result<Url> {
    let url = parse_server(server, "https", &["http", "https", "jmap", "jmaps"])?;

    let scheme = match url.scheme() {
        "jmap" => "http",
        "jmaps" => "https",
        _ => return Ok(url),
    };

    if url.host_str().is_none_or(str::is_empty) {
        bail!("Invalid JMAP server `{server}`: it names no host");
    }

    let rest = &url.as_str()[url.scheme().len()..];
    parse_url(&format!("{scheme}{rest}"))
}

/// Refuses a session that does not advertise JMAP for Calendars, or names
/// no account for it, rather than let every call fail later.
pub fn check_session(session: &JmapSession) -> Result<()> {
    let advertised = session.capabilities.contains_key(JMAP_CALENDARS_CAPABILITY);

    if !advertised || session.account_for(JMAP_CALENDARS_CAPABILITY).is_err() {
        bail!(
            "The JMAP session does not advertise `{JMAP_CALENDARS_CAPABILITY}` with an account \
             for it: this server or account serves no calendars"
        );
    }

    Ok(())
}

/// Renders a [`JmapAuthConfig`] as the `Authorization` header value.
pub fn http_auth(config: JmapAuthConfig, resolver: &mut SecretResolver) -> Result<SecretString> {
    match config {
        JmapAuthConfig::Header(header) => {
            Ok(local::App::local().run(|io| resolver.resolve(io, &header))?)
        }
        JmapAuthConfig::Bearer { token } => {
            let token = local::App::local().run(|io| resolver.resolve(io, &token))?;
            Ok(format!("Bearer {}", token.expose_secret()).into())
        }
        JmapAuthConfig::Basic { username, password } => {
            let password = local::App::local().run(|io| resolver.resolve(io, &password))?;
            let creds = format!("{}:{}", username, password.expose_secret());
            let mut encoded = Vec::new();
            Base64Codec::default().encode_vec(creds.as_bytes(), &mut encoded);
            let encoded = String::from_utf8(encoded).unwrap_or_default();
            Ok(format!("Basic {encoded}").into())
        }
    }
}

#[cfg(test)]
mod tests {
    use pimalaya_config::secret::Secret;
    use serde_json::json;

    use super::*;

    /// A session without the calendars capability, or naming no account
    /// for it, is refused naming the capability.
    #[test]
    fn a_session_without_calendars_is_refused_naming_the_capability() {
        let session = |capabilities: serde_json::Value, primary: serde_json::Value| {
            serde_json::from_value::<JmapSession>(json!({
                "username": "", "accounts": {}, "capabilities": capabilities,
                "primaryAccounts": primary, "apiUrl": "https://jmap.example.org/api/",
                "downloadUrl": "", "uploadUrl": "", "eventSourceUrl": "", "state": "",
            }))
            .unwrap()
        };
        let calendars = JMAP_CALENDARS_CAPABILITY;

        let contacts = session(
            json!({"urn:ietf:params:jmap:core": {}, "urn:ietf:params:jmap:contacts": {}}),
            json!({"urn:ietf:params:jmap:contacts": "a1"}),
        );
        let unaccounted = session(json!({ calendars: {} }), json!({}));

        for session in [contacts, unaccounted] {
            let err = check_session(&session).unwrap_err().to_string();
            assert!(err.contains(&format!("`{calendars}`")), "{err}");
        }

        let served = session(json!({ calendars: {} }), json!({ calendars: "a1" }));
        check_session(&served).unwrap();
    }

    #[test]
    fn basic_auth_is_standard_padded_base64() {
        let auth = JmapAuthConfig::Basic {
            username: String::from("user"),
            password: Secret::Raw(SecretString::from("pa\u{e9}ss")),
        };
        let header = http_auth(auth, &mut SecretResolver::new()).unwrap();
        assert_eq!(header.expose_secret(), "Basic dXNlcjpwYcOpc3M=");
    }

    /// The `jmap` and `jmaps` schemes stand for `http` and `https`, port,
    /// path and query kept, a host required and refused in Unicode as
    /// `https` refuses it; the others pass as they are.
    #[test]
    fn the_jmap_schemes_map_onto_http() {
        let cases = [
            ("jmap://127.0.0.1:8080", "http://127.0.0.1:8080/"),
            ("jmaps://jmap.example.org", "https://jmap.example.org/"),
            (
                "jmaps://jmap.example.org:8443/jmap/session?x=1",
                "https://jmap.example.org:8443/jmap/session?x=1",
            ),
            ("jmap.example.org", "https://jmap.example.org/"),
            ("http://jmap.example.org/", "http://jmap.example.org/"),
        ];

        for (server, url) in cases {
            assert_eq!(parse_jmap_server(server).unwrap().as_str(), url, "{server}");
        }

        for server in ["jmap:///jmap/session", "jmaps:///"] {
            let err = parse_jmap_server(server).unwrap_err();
            assert!(err.to_string().contains("names no host"), "{server}: {err}");
        }

        let err = parse_jmap_server("jmaps://exämple.org").unwrap_err();
        assert!(err.to_string().contains("Punycode"), "{err}");
    }
}
