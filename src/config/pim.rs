//! # PIM configuration
//!
//! An account's blocks translated by hand into the backends a client runs
//! on ([`AccountBackends`]): one per block the build compiles and the
//! caller allows, under the name of its backend (`caldav`), holding the
//! binding's configuration and the source of its secret.
//!
//! A block that cannot be translated still becomes a backend, its error
//! raised only when a command reaches it, so an account whose CalDAV
//! block is wrong still reads its vdir.
//!
//! The `tls` and `proxy` tables stay calendula's, each network backend
//! numbered a profile of its own, which the client registers in the net
//! module when a command first reaches it.

#[cfg(bindings)]
use anyhow::Error;
#[cfg(feature = "gcal")]
use io_gcal::pim::GcalPimConfig;
#[cfg(feature = "jmap")]
use io_jmap::pim::{JmapPimAuth, JmapPimConfig};
#[cfg(feature = "msgraph")]
use io_msgraph::pim::MsgraphPimConfig;
#[cfg(network)]
use io_net::connect::NetProfile;
use io_pim::backends::PimBackends;
use io_pim::endpoint::PimEndpoint;
#[cfg(not(bindings))]
use io_pim::endpoint::PimNone;
#[cfg(feature = "pimdir")]
use io_pimdir::client::pim::PimdirPimConfig;
#[cfg(feature = "vdir")]
use io_vdir::{path::VdirPath, pim::VdirPimConfig};
#[cfg(feature = "caldav")]
use io_webdav::pim::{WebdavPimAuth, WebdavPimRoot, caldav::CaldavPimConfig};
#[cfg(network)]
use pimalaya_config::net::{ProxyConfig, TlsConfig};
#[cfg(bindings)]
use pimalaya_config::secret::Secret;
#[cfg(feature = "jmap")]
use url::Url;

#[cfg(feature = "gcal")]
use crate::config::default_gcal_alpn;
#[cfg(feature = "msgraph")]
use crate::config::default_msgraph_alpn;
#[cfg(feature = "caldav")]
use crate::config::{CaldavAuthConfig, CaldavConfig, default_caldav_alpn};
#[cfg(feature = "jmap")]
use crate::config::{JmapAuthConfig, JmapConfig, parse_jmap_server};
use crate::{backend::Backend, config::AccountConfig};

/// The process name each staged action records (pimdir STORAGE §15.1).
///
/// Diagnostic only: it says who asked, never who applies.
#[cfg(feature = "pimdir")]
const PRODUCER: &str = "calendula";

/// A backend of an account: a variant per binding the build compiles.
#[cfg(bindings)]
pub type AccountBackend = io_pim_backends::Backend;

/// A backend of an account: one serving nothing, never built, the build
/// compiling no binding.
#[cfg(not(bindings))]
pub type AccountBackend = PimEndpoint<PimNone>;

/// The network tables of a backend: its `tls` and its `proxy`, the
/// account's inherited, and the profile it connects with.
#[cfg(network)]
pub struct PimNetTables {
    /// The profile the backend connects with.
    pub profile: NetProfile,
    /// The `tls` table.
    pub tls: TlsConfig,
    /// The `proxy` table, `None` reading the environment's.
    pub proxy: Option<ProxyConfig>,
}

#[cfg(network)]
impl PimNetTables {
    /// The tables `tls` and `proxy` of `backend`, under the profile its
    /// place among the kinds numbers.
    fn new(backend: Backend, tls: &TlsConfig, proxy: Option<&ProxyConfig>) -> Self {
        Self {
            profile: NetProfile(backend as u32),
            tls: tls.clone(),
            proxy: proxy.cloned(),
        }
    }
}

/// What a backend waits for before it opens, taken in order.
#[cfg(bindings)]
#[derive(Default)]
pub struct PimPending {
    /// The secret to resolve.
    pub secret: Option<Secret>,
    /// The network tables to register, once.
    #[cfg(network)]
    pub net: Option<PimNetTables>,
    /// The error of a block that could not be translated, raised each time
    /// a command reaches it.
    pub broken: Option<Error>,
}

/// An account's blocks as the backends a client runs on.
pub struct AccountBackends {
    /// The backends, in the order `auto` tries them.
    pub pim: PimBackends<AccountBackend>,
    /// What each backend not reached yet waits for.
    #[cfg(bindings)]
    pub pending: Vec<(Backend, PimPending)>,
}

impl AccountBackends {
    /// Translates the blocks this build compiles and `filter` allows.
    pub fn of(config: &AccountConfig, filter: Backend) -> Self {
        let mut account = Self {
            pim: PimBackends::new(),
            #[cfg(bindings)]
            pending: Vec::new(),
        };

        for backend in Backend::COMPILED {
            if filter.allows(*backend) {
                account.push(config, *backend);
            }
        }

        account
    }

    /// Adds the backend of the `backend` block, under its name; nothing
    /// without a block.
    #[cfg_attr(not(bindings), allow(unused_variables))]
    fn push(&mut self, config: &AccountConfig, backend: Backend) {
        match backend {
            Backend::Auto => {}
            #[cfg(feature = "vdir")]
            Backend::Vdir => {
                let Some(vdir) = &config.vdir else {
                    return;
                };
                let binding = VdirPimConfig {
                    root: VdirPath::new(vdir.root.to_string_lossy().into_owned()),
                };
                let endpoint = PimEndpoint::new(binding, None);
                self.bind(
                    backend,
                    AccountBackend::Vdir(endpoint),
                    PimPending::default(),
                );
            }
            #[cfg(feature = "caldav")]
            Backend::Caldav => {
                let Some(caldav) = &config.caldav else {
                    return;
                };
                let net = PimNetTables::new(backend, &caldav.tls, caldav.proxy.as_ref());
                let (binding, secret, broken) = caldav_config(caldav, net.profile);
                let endpoint = PimEndpoint::new(binding, secret.clone());
                let pending = PimPending {
                    secret,
                    net: Some(net),
                    broken,
                };
                self.bind(backend, AccountBackend::Caldav(endpoint), pending);
            }
            #[cfg(feature = "pimdir")]
            Backend::Pimdir => {
                let Some(pimdir) = &config.pimdir else {
                    return;
                };
                let binding = PimdirPimConfig {
                    root: pimdir.root.clone(),
                    account: pimdir.account.clone(),
                    producer: String::from(PRODUCER),
                    outbox: None,
                    copy: false,
                };
                let endpoint = PimEndpoint::new(binding, None);
                let pending = PimPending::default();
                self.bind(backend, AccountBackend::Pimdir(endpoint), pending);
            }
            #[cfg(feature = "jmap")]
            Backend::Jmap => {
                let Some(jmap) = &config.jmap else {
                    return;
                };
                let net = PimNetTables::new(backend, &jmap.tls, jmap.proxy.as_ref());
                let (binding, secret, broken) = jmap_config(jmap, net.profile);
                let endpoint = PimEndpoint::new(binding, Some(secret.clone()));
                let pending = PimPending {
                    secret: Some(secret),
                    net: Some(net),
                    broken,
                };
                self.bind(backend, AccountBackend::Jmap(endpoint), pending);
            }
            #[cfg(feature = "msgraph")]
            Backend::Msgraph => {
                let Some(msgraph) = &config.msgraph else {
                    return;
                };
                let net = PimNetTables::new(backend, &msgraph.tls, msgraph.proxy.as_ref());
                let binding = MsgraphPimConfig {
                    user_id: msgraph.user_id.clone(),
                    alpn: msgraph.alpn.clone().unwrap_or_else(default_msgraph_alpn),
                    profile: net.profile,
                };
                let secret = Some(msgraph.auth.token.clone());
                let endpoint = PimEndpoint::new(binding, secret.clone());
                let pending = PimPending {
                    secret,
                    net: Some(net),
                    broken: None,
                };
                self.bind(backend, AccountBackend::Msgraph(endpoint), pending);
            }
            #[cfg(feature = "gcal")]
            Backend::Gcal => {
                let Some(gcal) = &config.gcal else {
                    return;
                };
                let net = PimNetTables::new(backend, &gcal.tls, gcal.proxy.as_ref());
                let binding = GcalPimConfig {
                    alpn: gcal.alpn.clone().unwrap_or_else(default_gcal_alpn),
                    profile: net.profile,
                };
                let secret = Some(gcal.auth.token.clone());
                let endpoint = PimEndpoint::new(binding, secret.clone());
                let pending = PimPending {
                    secret,
                    net: Some(net),
                    broken: None,
                };
                self.bind(backend, AccountBackend::Gcal(endpoint), pending);
            }
        }
    }

    /// Adds `binding` as `backend`, waiting for `pending`.
    #[cfg(bindings)]
    fn bind(&mut self, backend: Backend, binding: AccountBackend, pending: PimPending) {
        self.pim.push(backend.name(), binding);
        self.pending.push((backend, pending));
    }
}

/// The binding of a `caldav` block connecting with `profile`, the secret
/// of its credential, and why it is refused, when it names no address or
/// two, the binding then standing for it.
#[cfg(feature = "caldav")]
fn caldav_config(
    config: &CaldavConfig,
    profile: NetProfile,
) -> (CaldavPimConfig, Option<Secret>, Option<Error>) {
    let (auth, secret) = match &config.auth {
        CaldavAuthConfig::None => (WebdavPimAuth::None, None),
        CaldavAuthConfig::Basic { username, password } => {
            let username = username.clone();
            (WebdavPimAuth::Basic { username }, Some(password.clone()))
        }
        CaldavAuthConfig::Bearer { token } => (WebdavPimAuth::Bearer, Some(token.clone())),
    };

    let broken = match (&config.home, &config.server) {
        (Some(_), Some(_)) => Some("The CalDAV block names both `server` and `home`; keep one"),
        (None, None) => Some("CalDAV config needs `server` or `home`"),
        _ => None,
    };

    let root = match &config.home {
        Some(home) => WebdavPimRoot::Home(home.clone()),
        None => WebdavPimRoot::Server(config.server.clone().unwrap_or_default()),
    };

    let binding = CaldavPimConfig {
        root,
        alpn: config.alpn.clone().unwrap_or_else(default_caldav_alpn),
        auth,
        profile,
        warn: |warning| log::warn!("{warning}"),
    };
    (binding, secret, broken.map(Error::msg))
}

/// The binding of a `jmap` block connecting with `profile`, the secret of
/// its credential, and why it is refused, when its `server` is no address,
/// a loopback one then standing for it.
#[cfg(feature = "jmap")]
fn jmap_config(config: &JmapConfig, profile: NetProfile) -> (JmapPimConfig, Secret, Option<Error>) {
    let (auth, secret) = match config.auth.clone() {
        JmapAuthConfig::Header(header) => (JmapPimAuth::Header, header),
        JmapAuthConfig::Bearer { token } => (JmapPimAuth::Bearer, token),
        JmapAuthConfig::Basic { username, password } => (JmapPimAuth::Basic { username }, password),
    };

    let (server, broken) = match parse_jmap_server(&config.server) {
        Ok(server) => (server, None),
        Err(err) => {
            let server = Url::parse("https://localhost/").expect("a valid URL");
            (server, Some(err))
        }
    };

    let binding = JmapPimConfig {
        server,
        alpn: config.alpn.clone(),
        auth,
        identity_id: None,
        drafts_mailbox_id: None,
        sent_mailbox_id: None,
        profile,
    };
    (binding, secret, broken)
}

#[cfg(all(test, feature = "caldav"))]
mod caldav_tests {
    use pimalaya_config::toml::TomlConfig;

    use crate::config::{Config, pim::*};

    /// The CalDAV binding of the `caldav` table `lines`, and why its block
    /// is refused.
    fn binding(lines: &str) -> (CaldavPimConfig, Option<String>) {
        let toml = format!("[accounts.a.caldav]\n{lines}\n");
        let mut config: Config = toml::from_str(&toml).unwrap();
        let (_, account) = config.take_account(Some("a")).unwrap();

        let account = AccountBackends::of(&account, Backend::Auto);
        let broken = account.pending[0].1.broken.as_ref();
        let broken = broken.map(ToString::to_string);
        let Some(AccountBackend::Caldav(endpoint)) = account.pim.get("caldav") else {
            panic!("no CalDAV backend");
        };
        (endpoint.config.clone(), broken)
    }

    /// CAL-18: `server` and `home` are two routes, so a block naming both,
    /// or neither, is refused, once a command reaches it alone.
    #[test]
    fn a_caldav_block_names_one_address() {
        let (config, broken) = binding("server = \"dav.example.org\"");
        let server = WebdavPimRoot::Server("dav.example.org".into());
        assert_eq!((config.root, broken), (server, None));

        let (config, broken) = binding("home = \"https://dav.example.org/a/\"");
        assert!(matches!(config.root, WebdavPimRoot::Home(_)));
        assert_eq!(broken, None);

        let (_, broken) =
            binding("server = \"https://a.example/\"\nhome = \"https://b.example/h/\"");
        let expected = "The CalDAV block names both `server` and `home`; keep one";
        assert_eq!(broken.as_deref(), Some(expected));

        let (_, broken) = binding("auth = \"none\"");
        let expected = "CalDAV config needs `server` or `home`";
        assert_eq!(broken.as_deref(), Some(expected));
    }

    /// The `alpn` of a CalDAV block is the one its session connects with:
    /// `http/1.1` unset, the list given, none for an empty one.
    #[test]
    fn the_caldav_alpn_reaches_the_binding() {
        let alpn_of = |line: &str| {
            let lines = format!("home = \"https://dav.example.org/h/\"\n{line}");
            binding(&lines).0.alpn
        };

        assert_eq!(alpn_of(""), ["http/1.1"]);
        assert_eq!(alpn_of("alpn = [\"h2\"]"), ["h2"]);
        assert!(alpn_of("alpn = []").is_empty());
    }
}
