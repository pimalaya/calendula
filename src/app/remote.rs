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
use io_free::{buffer::ReadBuffers, net::connect::NetProfile, run::Run};
use io_free_hosts::net::{
    proxy::NetProxy,
    view::{NetProfileView, NetView},
};
use io_http::rfc9112::read_headers::HTTP_DEFAULT_MAX_HEADERS_LEN;
use pimalaya_config::{
    net::{ProxyConfig, TlsConfig, profile_view},
    secret::SecretResolver,
};

use crate::app::local;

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

io_free::app! {
    net: crate::app::net;
    env: io_free_hosts::env::std;
}

/// The configuration a remote catalogue is built from: the view its net
/// module shares.
struct RemoteConfig(Arc<NetView>);

impl AsRef<Arc<NetView>> for RemoteConfig {
    fn as_ref(&self) -> &Arc<NetView> {
        &self.0
    }
}

impl App<'static> {
    /// The catalogue of a backend connecting with `profile`, each socket
    /// operation waiting [`NET_TIMEOUT`] at most. Nothing is opened yet.
    pub fn remote(profile: NetProfileView) -> Self {
        let view = NetView {
            profiles: BTreeMap::from([(NetProfile::default(), profile)]),
            connect_timeout: Some(NET_TIMEOUT),
            read_timeout: Some(NET_TIMEOUT),
            write_timeout: Some(NET_TIMEOUT),
            tls_accept: None,
        };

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

    /// A catalogue whose network is `script`.
    #[cfg(test)]
    pub fn scripted(script: crate::http_script::Script) -> Self {
        let mut app = Self::remote(NetProfileView::default());
        app.modules.net = crate::app::net::NetModule::Script(script);
        app
    }

    /// The requests the script of a scripted catalogue received, each as
    /// written; none for one over the network.
    #[cfg(all(test, any(feature = "gcal", feature = "msgraph")))]
    pub fn sent(&self) -> crate::http_script::Requests {
        match &self.modules.net {
            crate::app::net::NetModule::Script(script) => script.requests(),
            crate::app::net::NetModule::Std(_) => Default::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use pimalaya_config::{
        command::CommandConfig,
        net::{ProxyConfig, TlsConfig},
        secret::{Secret, SecretResolver},
    };

    use crate::app::remote::App;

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
