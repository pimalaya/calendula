//! # Backend selector
//!
//! The value of the global `--backend` flag, naming which backend the
//! unified commands run against.
//!
//! `Auto` takes the first backend the account configures, in calendula's
//! priority order; a named value pins that one and bails when the account
//! declares no matching block. Protocol-specific commands ignore the flag,
//! since their backend is their name.
//!
//! A backend the build leaves out still names its configuration block,
//! which loads unread so one file serves every build: a command reaching
//! it fails coded `backend-not-built`, naming the cargo feature.

use std::{fmt, iter, str::FromStr};

use anyhow::{Error, Result, anyhow, bail};
use clap::{
    Parser,
    builder::{PossibleValue, PossibleValuesParser, TypedValueParser},
};
use pimalaya_cli::error::CodedError;

use crate::{config::AccountConfig, error::code::ErrorCode};

/// Every backend an account may configure, in the order `auto` tries
/// them. Each one's cargo feature is its name.
pub const NAMES: [&str; 6] = ["vdir", "pimdir", "caldav", "jmap", "gcal", "msgraph"];

/// What each backend of [`NAMES`] speaks, as the help names it.
const PROTOCOLS: [&str; 6] = [
    "vdir",
    "pimdir",
    "CalDAV",
    "JMAP",
    "Google Calendar",
    "Microsoft Graph",
];

/// The parser of `--backend`: `auto` then every backend calendula knows,
/// built or not, each with its help, so the help lists them and a value
/// none is spelled is refused listing them, as Himalaya's is; one the
/// build leaves out then fails naming its feature.
pub fn parser() -> impl TypedValueParser<Value = Backend> {
    let auto = PossibleValue::new("auto")
        .help("Take the first backend the account configures, in this order");
    let pinned = NAMES.into_iter().zip(PROTOCOLS).map(|(name, protocol)| {
        let help = format!("Pin the command to the account's {protocol} backend");
        PossibleValue::new(name).help(help)
    });

    let values = iter::once(auto).chain(pinned);
    PossibleValuesParser::new(values).try_map(|name| name.parse::<Backend>())
}

/// The failure of a command reaching the backend `name`, which this build
/// leaves out.
pub fn not_built(name: &str) -> Error {
    let message =
        format!("This build leaves out the `{name}` backend, rebuild with `--features {name}`");
    CodedError::new(ErrorCode::BackendNotBuilt, message).into()
}

/// The failure of a command `auto` leads to the backend `name`, which this
/// build leaves out: under `backend-not-built`, naming the cargo feature
/// and the first of the `built` backends of the account.
pub fn unbuilt(name: &str, built: &[&str]) -> Error {
    let mut message = not_built(name).to_string();

    if let Some(other) = built.first() {
        message.push_str(&format!(
            "; this account's {other} backend is built (`--backend {other}`)"
        ));
    }

    CodedError::new(ErrorCode::BackendNotBuilt, message).into()
}

/// The failure of a command over an account configuring no backend
/// `backend` allows.
pub fn unmatched(backend: Backend) -> Error {
    anyhow!("No backend matching `{backend}` is configured for this account")
}

/// The backend a unified command targets.
///
/// [`Auto`](Self::Auto) takes the first configured backend of calendula's
/// priority order (vdir, pimdir, CalDAV, JMAP, gcal, msgraph): a local store
/// before a network round-trip, a standard protocol before a vendor API,
/// whatever capability the command needs, one this build leaves out
/// refused. A named variant pins that one instead.
#[derive(Clone, Copy, Debug, Default, Parser, PartialEq, Eq)]
pub enum Backend {
    /// The first configured backend, in calendula's priority order.
    #[default]
    Auto,
    /// CalDAV, over io-webdav.
    #[cfg(feature = "caldav")]
    Caldav,
    /// The Google Calendar API, over io-gcal.
    #[cfg(feature = "gcal")]
    Gcal,
    /// JMAP for Calendars, over io-jmap.
    #[cfg(feature = "jmap")]
    Jmap,
    /// The Microsoft Graph API, over io-msgraph.
    #[cfg(feature = "msgraph")]
    Msgraph,
    /// A local pimdir store, over io-pimdir.
    #[cfg(feature = "pimdir")]
    Pimdir,
    /// A local vdir home, over io-vdir.
    #[cfg(feature = "vdir")]
    Vdir,
}

impl Backend {
    /// The backends this build carries, in the order of [`NAMES`].
    pub const COMPILED: &[Self] = &[
        #[cfg(feature = "vdir")]
        Self::Vdir,
        #[cfg(feature = "pimdir")]
        Self::Pimdir,
        #[cfg(feature = "caldav")]
        Self::Caldav,
        #[cfg(feature = "jmap")]
        Self::Jmap,
        #[cfg(feature = "gcal")]
        Self::Gcal,
        #[cfg(feature = "msgraph")]
        Self::Msgraph,
    ];

    /// The name of the backend, its value of `--backend` and its cargo
    /// feature.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            #[cfg(feature = "caldav")]
            Self::Caldav => "caldav",
            #[cfg(feature = "gcal")]
            Self::Gcal => "gcal",
            #[cfg(feature = "jmap")]
            Self::Jmap => "jmap",
            #[cfg(feature = "msgraph")]
            Self::Msgraph => "msgraph",
            #[cfg(feature = "pimdir")]
            Self::Pimdir => "pimdir",
            #[cfg(feature = "vdir")]
            Self::Vdir => "vdir",
        }
    }

    /// Whether the flag lets a command reach `backend`.
    pub fn allows(self, backend: Self) -> bool {
        self == Self::Auto || self == backend
    }

    /// The backend the unified commands run on: the first one `config`
    /// declares that the flag allows, `None` without any.
    ///
    /// Fails coded `backend-not-built` when, under `auto`, that first one
    /// is left out of the build: a configuration reaches the same backend
    /// in every build, or fails saying why.
    pub fn resolve(self, config: &AccountConfig) -> Result<Option<Self>> {
        for (name, _) in config.blocks() {
            match name.parse::<Self>() {
                Ok(found) if self.allows(found) => return Ok(Some(found)),
                Err(_) if self == Self::Auto => return Err(unbuilt(name, &config.backends())),
                _ => continue,
            }
        }

        Ok(None)
    }
}

impl FromStr for Backend {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        if name == Self::Auto.name() {
            return Ok(Self::Auto);
        }

        let mut compiled = Self::COMPILED.iter().copied();
        match compiled.find(|backend| backend.name() == name) {
            Some(backend) => Ok(backend),
            None if NAMES.contains(&name) => Err(not_built(name)),
            None => bail!("Invalid backend `{name}`"),
        }
    }
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use crate::backend::*;

    #[test]
    fn every_named_backend_round_trips_through_its_wire_spelling() {
        for backend in [&[Backend::Auto], Backend::COMPILED].concat() {
            let spelling = backend.to_string();
            assert_eq!(Backend::from_str(&spelling).unwrap(), backend);
        }
    }

    #[test]
    fn auto_allows_every_backend_and_a_named_one_its_own_alone() {
        for (i, backend) in Backend::COMPILED.iter().enumerate() {
            assert!(Backend::Auto.allows(*backend));

            for (j, other) in Backend::COMPILED.iter().enumerate() {
                assert_eq!(backend.allows(*other), i == j, "{backend} {other}");
            }
        }

        assert!(Backend::from_str("nonsense").is_err());
    }

    /// A backend left out of the build is named with the feature bringing
    /// it back, whichever it is.
    #[test]
    fn a_backend_left_out_names_its_feature() {
        for backend in NAMES {
            match Backend::from_str(backend) {
                Ok(parsed) => assert_eq!(parsed.to_string(), backend),
                Err(err) => assert_eq!(err.to_string(), not_built(backend).to_string()),
            }
        }

        assert_eq!(
            not_built("gcal").to_string(),
            "This build leaves out the `gcal` backend, rebuild with `--features gcal`"
        );
    }
}
