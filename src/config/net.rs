//! # Network
//!
//! The network settings of an [`App`]: the deadlines cairn/spec/backends.md
//! asks, and the profile each network backend connects with, projected
//! from its block's `tls` and `proxy` tables by pimalaya-config.
//!
//! An `App` starts from [`base`], holding no profile: each network backend
//! of an account gets a profile number of its own (`crate::config::pim`),
//! added when a command first reaches it ([`endpoint_add`]).
//!
//! A proxy password is resolved as the account secrets are, through
//! io-pim's [`pim_secret_resolve`] and the session's [`PimMemo`], so a
//! command an account secret and a proxy secret share runs once.

use std::time::Duration;

use anyhow::Result;
use io_free::run::Run;
use io_net::connect::NetProfile;
use io_net_std::{proxy::NetProxy, view::NetView};
use io_pim::endpoint::{PimMemo, pim_secret_resolve};
use pimalaya_config::{
    net::{ProxyConfig, TlsConfig, view::profile_view},
    secret::{Secret, SecretResolver},
};

use crate::{app::App, error::pim::report};

/// How long a connect, a TLS handshake, a read or a write waits for the
/// server: one minute, each socket operation its own budget.
pub const NET_TIMEOUT: Duration = Duration::from_secs(60);

/// The network settings of an `App` holding no profile yet, every socket
/// operation (a connect, a TLS handshake, a read, a write) waiting
/// [`NET_TIMEOUT`] at most.
pub fn base() -> NetView {
    let mut view = NetView {
        connect_timeout: Some(NET_TIMEOUT),
        read_timeout: Some(NET_TIMEOUT),
        write_timeout: Some(NET_TIMEOUT),
        ..NetView::default()
    };
    view.profiles.clear();
    view
}

/// Adds to `app` the `profile` of a backend connecting with `tls` and
/// `proxy`, a profile added before refused.
///
/// An absent proxy reads the environment's at each connection. Nothing
/// connects yet. The proxy URL is checked first, a refused one failing
/// with its reason as the error itself, then the proxy password is read
/// from `memo` or resolved on `app` and kept there, beside a username
/// alone, so no command runs for a table refused anyway.
pub fn endpoint_add(
    app: &mut App<'static>,
    profile: NetProfile,
    tls: &TlsConfig,
    proxy: Option<&ProxyConfig>,
    memo: &mut PimMemo,
) -> Result<()> {
    let mut proxy = proxy.cloned();

    if let Some(proxy) = &mut proxy {
        NetProxy::from_url(&proxy.url)?;

        if proxy.username.is_some()
            && let Some(password) = &mut proxy.password
        {
            let resolved = app.run(|io| pim_secret_resolve(io, memo, password));
            *password = Secret::Raw(resolved.map_err(report)?);
        }
    }

    let view = profile_view(tls, proxy.as_ref(), &SecretResolver::new())?;
    app.modules.net.profile_add(profile, view)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use anyhow::Result;
    use io_net::connect::NetProfile;
    use io_pim::endpoint::PimMemo;
    use pimalaya_config::{
        command::CommandConfig,
        net::{ProxyConfig, TlsConfig},
        secret::Secret,
    };

    use crate::{
        app::App,
        config::net::{NET_TIMEOUT, base, endpoint_add},
    };

    /// Every socket operation of a catalogue waits [`NET_TIMEOUT`] at
    /// most, a connect and a TLS handshake as a read or a write, and no
    /// profile is there before a backend adds its own.
    #[test]
    fn every_socket_operation_waits_the_network_timeout() {
        let view = base();

        assert_eq!(view.connect_timeout, Some(NET_TIMEOUT));
        assert_eq!(view.read_timeout, Some(NET_TIMEOUT));
        assert_eq!(view.write_timeout, Some(NET_TIMEOUT));
        assert!(view.tls_accept.is_none());
        assert!(view.profiles.is_empty());
    }

    /// Adds to a catalogue the profile of a proxy table whose password is
    /// a command failing if it runs.
    fn add(url: &str, username: Option<&str>) -> Result<()> {
        let command = CommandConfig::Argv {
            program: String::from("false"),
            args: Vec::new(),
        };

        let proxy = ProxyConfig {
            url: url.to_owned(),
            username: username.map(str::to_owned),
            password: Some(Secret::Command(command)),
        };

        endpoint_add(
            &mut App::open(base()),
            NetProfile::default(),
            &TlsConfig::default(),
            Some(&proxy),
            &mut PimMemo::new(),
        )
    }

    /// A refused proxy URL fails with its reason as the error itself, its
    /// password command never run.
    #[test]
    fn a_refused_proxy_url_is_the_error_itself() {
        let err = add("ftp://proxy.example.org:21", Some("alice")).unwrap_err();

        assert_eq!(err.chain().count(), 1, "{err:#}");
        assert!(err.to_string().contains("`ftp`"), "{err}");
    }

    /// A proxy password without a username is refused before its command
    /// runs.
    #[test]
    fn a_proxy_password_without_username_runs_no_command() {
        let err = add("socks5h://proxy.example.org:1080", None).unwrap_err();

        assert_eq!(err.to_string(), "Proxy password requires a username");
    }
}
