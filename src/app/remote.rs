//! # Remote catalogue
//!
//! The catalogue a network backend runs io-http's layer and its library's
//! coroutines on: calendula's [`net`](crate::app::net) module, and the
//! environment its proxy decision reads.
//!
//! Each backend client holds one `App`, built from the [`NetView`] its
//! TLS and proxy tables project onto, profile 0 alone. The `App` shares
//! the view and borrows nothing, so a session keeps its client, and its
//! connections, from command to command.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use anyhow::Result;
use io_free::{app, buffer::ReadBuffers, run::Run};
use io_http::rfc9112::read_headers::HTTP_DEFAULT_MAX_HEADERS_LEN;
use io_net::connect::NetProfile;
use io_net_std::{
    proxy::NetProxy,
    view::{NetProfileView, NetView},
};
use pimalaya_config::{
    net::{ProxyConfig, TlsConfig, view::profile_view},
    secret::SecretResolver,
};

use crate::app::{local, net};

/// How long a connect, a TLS handshake, a read or a write waits for the
/// server: one minute, each socket operation its own budget.
pub const NET_TIMEOUT: Duration = Duration::from_secs(60);

/// The size the read buffers start at, in octets.
const READ_BUFFER_SIZE: usize = 16 * 1024;

/// The size a read buffer may grow to, in octets: past the largest head.
///
/// A head too long fails in its coroutine before the buffer is full; a
/// body moves out as it is read and never needs it.
const READ_BUFFER_LIMIT: usize = 16 * HTTP_DEFAULT_MAX_HEADERS_LEN;

app! {
    net: net;
    env: io_env_std;
}

/// The configuration a remote catalogue is built from: the view its net
/// module shares.
struct RemoteConfig(Arc<NetView>);

impl AsRef<Arc<NetView>> for RemoteConfig {
    fn as_ref(&self) -> &Arc<NetView> {
        &self.0
    }
}

/// The view of a backend connecting with `profile`, as its default
/// profile, each socket operation waiting [`NET_TIMEOUT`] at most.
pub fn remote_view(profile: NetProfileView) -> NetView {
    NetView {
        profiles: BTreeMap::from([(NetProfile::default(), profile)]),
        connect_timeout: Some(NET_TIMEOUT),
        read_timeout: Some(NET_TIMEOUT),
        write_timeout: Some(NET_TIMEOUT),
        tls_accept: None,
    }
}

impl App<'static> {
    /// The catalogue of a backend connecting with `profile`, each socket
    /// operation waiting [`NET_TIMEOUT`] at most ([`remote_view`]).
    /// Nothing is opened yet.
    pub fn remote(profile: NetProfileView) -> Self {
        let view = remote_view(profile);
        let mut app = Self::new(&RemoteConfig(Arc::new(view)));
        app.buffers = ReadBuffers::new(READ_BUFFER_SIZE, READ_BUFFER_LIMIT);
        app
    }

    /// The catalogue of a backend from its `tls` and `proxy` tables, on the
    /// local catalogue. An absent `proxy` reads the environment's proxy at
    /// each connection.
    ///
    /// The proxy URL is checked first, a refused one failing with its
    /// reason as the error itself, then the proxy password is resolved
    /// through `secrets`, beside a username alone, so no command runs for
    /// a table refused anyway.
    pub fn from_tables(
        tls: &TlsConfig,
        proxy: Option<&ProxyConfig>,
        secrets: &mut SecretResolver,
    ) -> Result<Self> {
        if let Some(proxy) = proxy {
            NetProxy::from_url(&proxy.url)?;

            if proxy.username.is_some()
                && let Some(password) = &proxy.password
            {
                local::App::local().run(|io| secrets.resolve(io, password))?;
            }
        }

        let profile = profile_view(tls, proxy, secrets)?;
        Ok(Self::remote(profile))
    }
}

#[cfg(test)]
mod tests {
    use pimalaya_config::{
        command::CommandConfig,
        net::{ProxyConfig, TlsConfig},
        secret::{Secret, SecretResolver},
    };

    use io_net::connect::NetProfile;
    use io_net_std::view::NetProfileView;

    use crate::app::remote::{App, NET_TIMEOUT, remote_view};

    /// A backend's profile is the view's default one, and a server gone
    /// silent fails a connect, a TLS handshake, a read or a write at the
    /// one-minute deadline rather than never.
    #[test]
    fn a_silent_server_fails_at_the_network_deadline() {
        let view = remote_view(NetProfileView::default());

        assert_eq!(NET_TIMEOUT.as_secs(), 60);
        assert_eq!(view.connect_timeout, Some(NET_TIMEOUT));
        assert_eq!(view.read_timeout, Some(NET_TIMEOUT));
        assert_eq!(view.write_timeout, Some(NET_TIMEOUT));
        assert!(view.tls_accept.is_none());
        assert_eq!(view.profiles.len(), 1);
        assert!(view.profiles.contains_key(&NetProfile::default()));
    }

    /// A proxy table whose password is a command failing if it runs.
    fn proxy(url: &str, username: Option<&str>) -> ProxyConfig {
        let command = CommandConfig::Argv {
            program: String::from("false"),
            args: Vec::new(),
        };

        ProxyConfig {
            url: url.to_owned(),
            username: username.map(str::to_owned),
            password: Some(Secret::Command(command)),
        }
    }

    /// A refused proxy URL fails with its reason as the error itself, its
    /// password command never run.
    #[test]
    fn a_refused_proxy_url_is_the_error_itself() {
        let proxy = proxy("ftp://proxy.example.org:21", Some("alice"));
        let tables = App::from_tables(
            &TlsConfig::default(),
            Some(&proxy),
            &mut SecretResolver::new(),
        );

        let Err(err) = tables else {
            panic!("an ftp proxy is taken");
        };

        assert_eq!(err.chain().count(), 1, "{err:#}");
        assert!(err.to_string().contains("`ftp`"), "{err}");
    }

    /// A proxy password without a username is refused before its command
    /// runs.
    #[test]
    fn a_proxy_password_without_username_runs_no_command() {
        let proxy = proxy("socks5h://proxy.example.org:1080", None);
        let tables = App::from_tables(
            &TlsConfig::default(),
            Some(&proxy),
            &mut SecretResolver::new(),
        );

        let Err(err) = tables else {
            panic!("a password without a username is taken");
        };

        assert_eq!(err.to_string(), "Proxy password requires a username");
    }
}
