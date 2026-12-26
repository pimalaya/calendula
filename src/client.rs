//! # Client
//!
//! An account opened for commands ([`Client`]): its settings, its backends
//! ([`AccountBackends`]) and the App they run on.
//!
//! A session keeps two of them (`crate::session`): one for the unified
//! commands, holding the one backend `auto` or `--backend` picks
//! ([`Client::unified`]), one for the raw ones, holding every backend of
//! the account ([`Client::raw`]).
//!
//! A backend connects the first time a command reaches it: its secret is
//! resolved, its network profile registered and the error of its block
//! raised then ([`Client::ready`]).
//!
//! The unified commands run through `crate::shared::run`; a raw command
//! names its backend, whose session [`Client::open`] opens and
//! [`endpoint!`] gives.

use anyhow::Result;
#[cfg(bindings)]
use anyhow::{anyhow, bail};
#[cfg(bindings)]
use io_free::run::Run;
#[cfg(bindings)]
use io_pim::endpoint::{PimEndpointSessionLocal, pim_secret_resolve};
#[cfg(raw)]
use io_pim::{endpoint::PimEndpoint, session::PimBackend};
use io_pim::{endpoint::PimMemo, run::PimRun};
use log::debug;

#[cfg(bindings)]
use crate::error::pim::report;
use crate::{
    account::context::Account,
    app::App,
    backend::{Backend, unmatched},
    config::pim::AccountBackends,
    session::LoadedAccount,
};

/// The endpoint of the `$kind` backend of the client `$client`, an error
/// when the account has no such block.
#[cfg(raw)]
macro_rules! endpoint {
    ($client:expr, $kind:ident) => {{
        let backend = $crate::backend::Backend::$kind;
        match $client.backends.pim.get_mut(backend.name()) {
            Some(::io_pim_backends::Backend::$kind(endpoint)) => Ok(endpoint),
            _ => Err($crate::client::missing(&$client.name, backend)),
        }
    }};
}
#[cfg(raw)]
pub(crate) use endpoint;

/// The error of an account `name` with no block for `backend`.
#[cfg(bindings)]
pub fn missing(name: &str, backend: Backend) -> anyhow::Error {
    let label = match backend {
        Backend::Auto => "Backend",
        #[cfg(feature = "caldav")]
        Backend::Caldav => "CalDAV",
        #[cfg(feature = "gcal")]
        Backend::Gcal => "Google Calendar",
        #[cfg(feature = "jmap")]
        Backend::Jmap => "JMAP",
        #[cfg(feature = "msgraph")]
        Backend::Msgraph => "Microsoft Graph",
        #[cfg(feature = "pimdir")]
        Backend::Pimdir => "pimdir",
        #[cfg(feature = "vdir")]
        Backend::Vdir => "vdir",
    };
    anyhow!("{label} configuration is missing for account `{name}`")
}

/// The session `endpoint` keeps, once [`Client::open`] opened it.
#[cfg(raw)]
pub fn opened<C: PimBackend>(endpoint: &mut PimEndpoint<C>) -> Result<&mut C::Session> {
    let session = endpoint.session_mut();
    session.ok_or_else(|| anyhow!("The session is not open"))
}

/// An account opened for commands: its settings, and its backends with
/// the App they run on.
pub struct Client {
    /// The name of the account.
    pub name: String,
    /// The merged settings the commands read their defaults from.
    pub account: Account,
    /// The one backend held, which the unified commands run on; `auto` for
    /// every backend of the account.
    pub backend: Backend,
    /// The backends the account configures and the build carries, which a
    /// refusal names.
    pub configured: Vec<Backend>,
    /// The App the backends run on.
    pub app: App<'static>,
    /// The backends.
    pub backends: AccountBackends,
}

impl Client {
    /// The client of the unified commands over the account `loaded`: the
    /// first backend it configures that `backend` allows, alone
    /// ([`Backend::resolve`]). Nothing is opened yet.
    pub fn unified(loaded: &LoadedAccount, backend: Backend) -> Result<Self> {
        let resolved = backend.resolve(&loaded.config)?;
        let resolved = resolved.ok_or_else(|| unmatched(backend))?;
        Ok(Self::new(loaded, resolved))
    }

    /// The client of the raw commands over the account `loaded`, on every
    /// backend it configures. Nothing is opened yet.
    #[cfg(bindings)]
    pub fn raw(loaded: &LoadedAccount) -> Self {
        Self::new(loaded, Backend::Auto)
    }

    /// The client of the account `loaded`, its backends those `backend`
    /// allows.
    fn new(loaded: &LoadedAccount, backend: Backend) -> Self {
        #[cfg(network)]
        let app = App::open(crate::config::net::base());
        #[cfg(not(network))]
        let app = App::local();

        let configured = loaded.config.backends().into_iter();

        Self {
            name: loaded.name.clone(),
            account: loaded.account.clone(),
            backend,
            configured: configured.filter_map(|name| name.parse().ok()).collect(),
            app,
            backends: AccountBackends::of(&loaded.config, backend),
        }
    }

    /// Runs `run` on the client lent `memo`, the session's secrets, which
    /// it gives back after, the secrets it resolved kept there.
    pub fn lent<T>(&mut self, memo: &mut PimMemo, run: impl FnOnce(&mut Self) -> T) -> T {
        core::mem::swap(self.backends.pim.memo_mut(), memo);
        let ran = run(self);
        core::mem::swap(self.backends.pim.memo_mut(), memo);
        ran
    }

    /// Readies `backend`, in the order v1 did: its secret resolved, its
    /// network profile added to the App, the error of its block raised.
    ///
    /// A ready backend waits for nothing more; one that is not is readied
    /// again by the next command.
    #[cfg(bindings)]
    pub fn ready(&mut self, backend: Backend) -> Result<()> {
        let pending = &mut self.backends.pending;
        let Some(i) = pending.iter().position(|(known, _)| *known == backend) else {
            return Ok(());
        };
        let (_, pending) = &mut pending[i];
        let memo = self.backends.pim.memo_mut();

        if let Some(secret) = &pending.secret {
            let resolved = self.app.run(|io| pim_secret_resolve(io, memo, secret));
            resolved.map_err(report)?;
        }

        #[cfg(network)]
        if let Some(net) = &pending.net {
            let (tls, proxy) = (&net.tls, net.proxy.as_ref());
            crate::config::net::endpoint_add(&mut self.app, net.profile, tls, proxy, memo)?;
            pending.net = None;
        }

        if let Some(broken) = &pending.broken {
            bail!("{broken:#}");
        }

        self.backends.pending.swap_remove(i);
        Ok(())
    }

    /// Opens the session of `backend` unless it is, an error when the
    /// account has no such block.
    #[cfg(bindings)]
    pub fn open(&mut self, backend: Backend) -> Result<()> {
        if self.backends.pim.get(backend.name()).is_none() {
            return Err(missing(&self.name, backend));
        }

        self.ready(backend)?;

        let mut memo = core::mem::take(self.backends.pim.memo_mut());
        let endpoint = self.backends.pim.get_mut(backend.name());
        let opened = endpoint.map_or(Ok(()), |endpoint| {
            self.app
                .run(|io| PimEndpointSessionLocal::open(endpoint, io, &mut memo))
        });
        *self.backends.pim.memo_mut() = memo;

        opened.map_err(report)
    }

    /// Closes the sessions, a failure logged; the next command opens them
    /// again, the secrets kept.
    ///
    /// Called before a composer runs: an editor session lasts minutes, and
    /// a server that closed the idle connection meanwhile would fail the
    /// write that comes after it.
    pub fn close(&mut self) {
        if let Err(err) = self.app.close(&mut self.backends.pim) {
            debug!("cannot close a session of account `{}`: {err}", self.name);
        }
    }
}
