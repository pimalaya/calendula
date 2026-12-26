//! # App
//!
//! Calendula's catalogue: the std host of each domain every backend runs
//! its coroutines on. The net module comes with a network backend, the
//! random one with CalDAV and vdir, which name the items they create, the
//! time one with Microsoft Graph, which reads its series around today.
//!
//! A client opens one [`App`] over the deadlines of `crate::config::net`,
//! each network backend adding its profile when it connects, and keeps it,
//! so that its connections outlive one command.
//!
//! What reaches no network (the configuration loader, vdir) runs on
//! [`App::local`]. io-pimdir's blocking client does its own I/O.

#[cfg(network)]
use std::sync::Arc;

use io_free::app;
#[cfg(network)]
use io_free::buffer::ReadBuffers;
#[cfg(network)]
use io_http::rfc9112::read_headers::HTTP_DEFAULT_MAX_HEADERS_LEN;
#[cfg(network)]
use io_net_std::view::NetView;

app! {
    #[cfg(network)]
    net: io_net_std;
    env: io_env_std;
    fs: io_fs_std;
    process: io_process_std;
    #[cfg(any(feature = "caldav", feature = "vdir"))]
    random: io_random_std;
    #[cfg(feature = "msgraph")]
    time: io_time_std;
}

/// The size the read buffers start at, in octets.
#[cfg(network)]
const READ_BUFFER_SIZE: usize = 16 * 1024;

/// The size a read buffer may grow to, in octets: past the largest head.
///
/// A head too long fails in its coroutine before the buffer is full; a
/// body moves out as it is read and never needs it.
#[cfg(network)]
const READ_BUFFER_LIMIT: usize = 16 * HTTP_DEFAULT_MAX_HEADERS_LEN;

/// The configuration an [`App`] is built from: the network settings, the
/// only view a module takes.
#[cfg(network)]
#[derive(Default)]
struct AppConfig(Arc<NetView>);

/// The configuration an [`App`] is built from: none, no module taking a
/// view.
#[cfg(not(network))]
type AppConfig = ();

#[cfg(network)]
impl AsRef<Arc<NetView>> for AppConfig {
    fn as_ref(&self) -> &Arc<NetView> {
        &self.0
    }
}

impl App<'static> {
    /// The catalogue over `view`, lending the terminal to a secret command
    /// so that it can prompt. Nothing connects yet.
    #[cfg(network)]
    pub fn open(view: NetView) -> Self {
        let mut app = Self::build(&AppConfig(Arc::new(view)));
        app.buffers = ReadBuffers::new(READ_BUFFER_SIZE, READ_BUFFER_LIMIT);
        app
    }

    /// The catalogue of what reaches no network.
    pub fn local() -> Self {
        Self::build(&AppConfig::default())
    }

    /// The catalogue over `config`, the terminal lent.
    fn build(config: &AppConfig) -> Self {
        let mut app = Self::new(config);
        app.modules.process.terminal = true;
        app
    }
}
