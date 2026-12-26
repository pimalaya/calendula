//! # Account capability
//!
//! The `account capability` command, listing what the backend an account
//! resolves to serves of the unified API, from the capability tables,
//! without connecting.

use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use io_pim::capability::PimSupport;
use pimalaya_cli::{
    capability::{AccountCapability, AccountCapabilityOutput},
    printer::Printer,
};

use crate::{
    backend::Backend,
    capability::{self, ALL, level},
    cli::resolve_account,
};

/// What a capability reads when no backend of the account is allowed.
const NO_BACKEND: PimSupport =
    PimSupport::None("the account configures no backend `--backend` allows");

/// List what the account serves of the unified API.
///
/// Resolves the backend the unified commands run against (the first
/// configured one `--backend` allows, in the order `auto` tries them) and
/// prints, for each capability, that backend, its level (`full`,
/// `partial`, `server` when the server decides, `none`) and what the
/// level leaves out. Pass `--backend <name>` to read another backend of
/// the account. Nothing is reached: this reads the configuration only.
/// A backend this build leaves out fails it with `backend-not-built`, as
/// it fails the unified commands.
///
/// JSON output: `{"account", "capabilities": [{"name", "backends",
/// "level", "detail"}]}`, `backends` naming the one backend resolved,
/// empty when the account configures none that `--backend` allows.
#[derive(Debug, Parser)]
pub struct AccountCapabilityCommand;

impl AccountCapabilityCommand {
    pub fn execute(
        self,
        printer: &mut impl Printer,
        config_paths: &[PathBuf],
        account_name: Option<&str>,
        backend: Backend,
    ) -> Result<()> {
        let (_, name, account_config) = resolve_account(config_paths, account_name)?;
        let backend = backend.resolve(&account_config)?;

        let capabilities = ALL.into_iter().map(|capability| {
            let support = match backend {
                Some(backend) => capability::support(backend, capability),
                None => NO_BACKEND,
            };

            AccountCapability {
                name: capability.to_string(),
                backends: Vec::from_iter(backend.map(|backend| backend.to_string())),
                level: level(support),
                detail: support.note().map(ToOwned::to_owned),
            }
        });

        printer.out(AccountCapabilityOutput {
            account: name,
            capabilities: capabilities.collect(),
        })
    }
}
