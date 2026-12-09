//! # Remote catalogue
//!
//! The catalogue a network backend runs io-http's layer and its library's
//! coroutines on: calendula's [`net`](crate::app::net) module, and the
//! environment its proxy decision reads.
//!
//! Each backend client holds one `App`, built from the [`NetView`] its
//! TLS and proxy tables project onto, profile 0 alone. The view is built
//! once per client and lives as long as the process: the `App` borrows
//! it, and a session keeps its client, so its connections, from command to
//! command.

use std::{collections::BTreeMap, time::Duration};

use anyhow::Result;
use io_free::{buffer::ReadBuffers, net::connect::NetProfile, run::Run};
use io_free_hosts::net::view::{NetProfileView, NetView};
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

        let mut app = Self::new(Box::leak(Box::new(view)));
        app.buffers = ReadBuffers::new(READ_BUFFER_SIZE, READ_BUFFER_LIMIT);
        app
    }

    /// The catalogue of a backend from its `tls` and `proxy` tables, its
    /// proxy password resolved through `secrets` first, on the local
    /// catalogue. An absent `proxy` reads the environment's proxy at each
    /// connection.
    pub fn from_tables(
        tls: &TlsConfig,
        proxy: Option<&ProxyConfig>,
        secrets: &mut SecretResolver,
    ) -> Result<Self> {
        if let Some(password) = proxy.and_then(|proxy| proxy.password.as_ref()) {
            local::App::local().run(|io| secrets.resolve(io, password))?;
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
