//! # Session
//!
//! What the commands of one run share: the account the global flags name,
//! loaded the first time a command needs it ([`AccountSource`]), the
//! secrets resolved by command ([`PimMemo`]) and two clients on the
//! account ([`Client`]), one for the unified commands, the other for the
//! raw ones.
//!
//! A one-shot run uses a fresh [`Session`]; the [`crate::repl`] and the
//! [`crate::mcp`] server keep theirs, so the account loads once and each
//! backend connects once per client.
//!
//! A failed command makes the session forget the account and the secrets,
//! either of which may be why it failed, and drops the raw client whole,
//! so the next command reads the configuration again. The unified client
//! is dropped when the failure is its own, its connection being possibly
//! dead or left mid-exchange; a partial outcome (a listing with `errors`)
//! printed its result over a client that answered, so nothing is dropped.
//!
//! The memo lives on the session alone: it is lent to a client for the
//! time of a command, so a command naming one secret, an account's or a
//! proxy's, runs once.

use std::path::PathBuf;

use anyhow::Result;
use io_pim::endpoint::PimMemo;
use pimalaya_cli::error::partial_outcome_of;

use crate::{
    account::context::Account,
    backend::Backend,
    cli::resolve_account,
    client::Client,
    config::{AccountConfig, Config},
};

/// The clients of one run and the account they are opened for.
pub struct Session<'a> {
    /// The account the global flags name, loaded on first use.
    pub source: AccountSource<'a>,
    /// The backend `--backend` allows for the unified commands.
    pub backend: Backend,
    /// The secrets resolved by command, account and proxy ones alike,
    /// lent to the client a command runs on.
    pub memo: PimMemo,
    /// The client of the unified commands, kept until one fails.
    pub unified: Option<Client>,
    /// The client of the raw commands, on every backend of the account,
    /// kept until a command fails.
    pub raw: Option<Client>,
}

impl<'a> Session<'a> {
    /// A session for the account `name` of the configuration at
    /// `config_paths`, the default one when `None`, nothing loaded yet.
    ///
    /// The unified commands run under `backend`.
    pub fn new(config_paths: &'a [PathBuf], name: Option<&'a str>, backend: Backend) -> Self {
        Self {
            source: AccountSource::new(config_paths, name),
            backend,
            memo: PimMemo::new(),
            unified: None,
            raw: None,
        }
    }

    /// Runs the unified `command` over the kept client, built when the
    /// session holds none, and dropped when the command fails short of a
    /// partial outcome.
    pub fn run_unified(&mut self, command: impl FnOnce(&mut Client) -> Result<()>) -> Result<()> {
        let result = self.on_unified(command);

        if let Err(err) = &result
            && partial_outcome_of(err).is_none()
        {
            close(&mut self.unified);
            self.forget();
        }

        result
    }

    /// Runs the unified `command` over the kept client, built first when
    /// the session holds none.
    fn on_unified(&mut self, command: impl FnOnce(&mut Client) -> Result<()>) -> Result<()> {
        let client = match self.unified.take() {
            Some(kept) => kept,
            None => Client::unified(self.source.load()?, self.backend)?,
        };
        let client = self.unified.insert(client);
        client.lent(&mut self.memo, command)
    }

    /// Runs the raw `command` over `backend`, its session opened first
    /// unless a command before it did. `checked` is what the command
    /// refuses of its own arguments, raised once the account is loaded and
    /// before anything connects.
    #[cfg(raw)]
    pub fn run_raw(
        &mut self,
        backend: Backend,
        checked: Result<()>,
        command: impl FnOnce(&mut Client) -> Result<()>,
    ) -> Result<()> {
        let result = self.on_raw(backend, checked, command);

        if result.is_err() {
            self.forget();
        }

        result
    }

    /// Runs the raw `command` over `backend` as [`Self::run_raw`] does, an
    /// error when the account has no block for it, a failure left to the
    /// caller.
    #[cfg(raw)]
    fn on_raw(
        &mut self,
        backend: Backend,
        checked: Result<()>,
        command: impl FnOnce(&mut Client) -> Result<()>,
    ) -> Result<()> {
        let loaded = self.source.load()?;
        let client = self.raw.get_or_insert_with(|| Client::raw(loaded));

        if client.backends.pim.get(backend.name()).is_none() {
            return Err(crate::client::missing(&client.name, backend));
        }

        checked?;

        client.lent(&mut self.memo, |client| {
            client.open(backend)?;
            command(client)
        })
    }

    /// Forgets the account, the secrets and the raw client, after a
    /// command failed.
    fn forget(&mut self) {
        close(&mut self.raw);
        self.source.loaded = None;
        self.memo.clear();
    }

    /// Closes the sessions the clients keep, a failure logged.
    pub fn close(&mut self) {
        close(&mut self.unified);
        close(&mut self.raw);
    }
}

/// Drops `client`, its sessions closed.
fn close(client: &mut Option<Client>) {
    if let Some(mut client) = client.take() {
        client.close();
    }
}

/// The account a session runs against, as the global flags name it,
/// loaded the first time a command needs it and kept until one fails.
pub struct AccountSource<'a> {
    /// The configuration paths, `-c` or the canonical ones.
    pub config_paths: &'a [PathBuf],
    /// The account `-a` names, the default one when `None`.
    pub name: Option<&'a str>,
    /// The account once loaded.
    loaded: Option<LoadedAccount>,
}

impl<'a> AccountSource<'a> {
    /// The account `name` of the configuration at `config_paths`, not
    /// loaded yet.
    pub fn new(config_paths: &'a [PathBuf], name: Option<&'a str>) -> Self {
        Self {
            config_paths,
            name,
            loaded: None,
        }
    }

    /// The account, loaded the first time it is asked; a failure to load
    /// it is given back each time, nothing kept.
    pub fn load(&mut self) -> Result<&LoadedAccount> {
        match self.loaded.take() {
            Some(loaded) => Ok(self.loaded.insert(loaded)),
            None => {
                let loaded = LoadedAccount::load(self.config_paths, self.name)?;
                Ok(self.loaded.insert(loaded))
            }
        }
    }
}

/// An account as loaded from the configuration.
pub struct LoadedAccount {
    /// The account's name.
    pub name: String,
    /// The account's block, its `tls` and `proxy` tables handed to its
    /// backends.
    pub config: AccountConfig,
    /// The merged settings, the global ones under the account's.
    pub account: Account,
}

impl LoadedAccount {
    /// Loads the account `name` of the configuration at `config_paths`,
    /// the default one when `None`.
    pub fn load(config_paths: &[PathBuf], name: Option<&str>) -> Result<Self> {
        let (config, name, account) = resolve_account(config_paths, name)?;
        Ok(Self::new(config, name, account))
    }

    /// The account `name` of `config`, its block `account`.
    pub fn new(config: Config, name: String, account: AccountConfig) -> Self {
        Self {
            name,
            account: Account::from(config).merge(Account::from(account.clone())),
            config: account,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use crate::session::*;

    /// The account loads once, and again once forgotten; a failed load
    /// keeps nothing.
    #[test]
    fn an_account_loads_once_until_forgotten() {
        let dir = TempDir::new().unwrap();
        let config_path = dir.path().join("config.toml");
        let config_paths = [config_path.clone()];
        let mut source = AccountSource::new(&config_paths, None);

        assert!(source.load().is_err());

        fs::write(&config_path, "[accounts.a]\ndefault = true\n").unwrap();
        assert_eq!(source.load().unwrap().name, "a");

        fs::write(&config_path, "[accounts.b]\ndefault = true\n").unwrap();
        assert_eq!(source.load().unwrap().name, "a");

        source.loaded = None;
        assert_eq!(source.load().unwrap().name, "b");
    }

    /// A partial outcome keeps the client, a failure drops it.
    #[cfg(feature = "caldav")]
    #[test]
    fn a_partial_outcome_keeps_the_client_a_failure_drops_it() {
        use anyhow::anyhow;
        use pimalaya_cli::error::PartialOutcome;

        let dir = TempDir::new().unwrap();
        let config_paths = [dir.path().join("config.toml")];
        let config = "[accounts.a]\ndefault = true\ncaldav.home = \"http://localhost/a/\"\n";
        fs::write(&config_paths[0], config).unwrap();
        let mut session = Session::new(&config_paths, None, Backend::Auto);

        let partial = session.run_unified(|_| Err(PartialOutcome::default().into()));
        assert!(partial.is_err());
        assert!(session.unified.is_some());

        let failed = session.run_unified(|_| Err(anyhow!("Gone")));
        assert!(failed.is_err());
        assert!(session.unified.is_none());
    }

    /// A configuration wrong then corrected is read again by the command
    /// after the one it failed, unified and raw alike, as a run of its own
    /// would; a raw failure keeps the unified client.
    #[cfg(feature = "caldav")]
    #[test]
    fn a_corrected_configuration_is_read_after_a_failure() {
        let dir = TempDir::new().unwrap();
        let config_paths = [dir.path().join("config.toml")];
        let write = |line: &str| {
            let config = format!("[accounts.a]\ndefault = true\n{line}\n");
            fs::write(&config_paths[0], config).unwrap();
        };
        let wrong = "caldav.auth = \"none\"";
        let right = "caldav.home = \"http://localhost/a/\"";
        let refused = "CalDAV config needs `server` or `home`";
        let mut session = Session::new(&config_paths, None, Backend::Auto);

        write(wrong);
        for _ in 0..2 {
            let failed = session.run_unified(|client| client.open(Backend::Caldav));
            assert_eq!(failed.unwrap_err().to_string(), refused);
        }
        write(right);
        let opened = session.run_unified(|client| client.open(Backend::Caldav));
        opened.unwrap();

        write(wrong);
        session.forget();
        for _ in 0..2 {
            let failed = session.run_raw(Backend::Caldav, Ok(()), |_| Ok(()));
            assert_eq!(failed.unwrap_err().to_string(), refused);
        }
        assert!(session.unified.is_some());
        write(right);
        let opened = session.run_raw(Backend::Caldav, Ok(()), |_| Ok(()));
        opened.unwrap();
    }

    /// A client opened twice, the first open failing past its credential (a
    /// block naming both routes, refused before anything connects), resolves
    /// that credential once: the session's memo keeps it.
    #[cfg(all(unix, feature = "caldav"))]
    #[test]
    fn a_reopened_backend_runs_its_secret_command_once() {
        let dir = TempDir::new().unwrap();
        let runs = dir.path().join("runs");
        let command = format!("echo run >> '{}'; echo secret", runs.display());
        let config = format!(
            "[accounts.a]\ndefault = true\n\
             caldav.home = \"http://dav.example.org/a/\"\n\
             caldav.server = \"http://dav.example.org/\"\n\
             caldav.auth.basic.username = \"a\"\n\
             caldav.auth.basic.password.command = {command:?}\n"
        );
        let config_paths = [dir.path().join("config.toml")];
        fs::write(&config_paths[0], config).unwrap();

        let mut session = Session::new(&config_paths, None, Backend::Auto);
        let opened = session.run_unified(|client| {
            assert!(client.list_calendars().is_err());
            assert!(client.list_calendars().is_err());
            Ok(())
        });
        opened.unwrap();
        assert_eq!(fs::read_to_string(&runs).unwrap(), "run\n");
    }
}
