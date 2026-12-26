//! # Item add command
//!
//! Stores a new item file in a collection, inferring its kind when the
//! command does not give one.

use core::fmt;

use anyhow::Result;
use clap::Parser;
use io_vdir::{
    client::VdirRun,
    item::store::{VdirItemStoreMode, VdirItemStoreOutput},
};
use pimalaya_cli::printer::Printer;
use schemars::JsonSchema;
use serde::Serialize;

use crate::vdir::{
    client::{VdirClient, error},
    item::input::{ItemInputArg, ItemKindArg, sniff_kind},
};

/// Store a new item in the given collection.
///
/// The kind, which is the file extension, defaults to sniffing the input:
/// a `BEGIN:VCARD` head is vCard, everything else iCalendar. Override it
/// with `--kind`. JSON output: `{"id"}`, the file stem the item landed
/// under.
#[derive(Debug, Parser)]
pub struct VdirItemAddCommand {
    /// Collection to store the item in.
    #[arg(value_name = "COLLECTION")]
    pub collection: String,
    /// Item kind; inferred from the input when omitted.
    #[arg(long, value_name = "KIND")]
    pub kind: Option<ItemKindArg>,
    #[command(flatten)]
    pub input: ItemInputArg,
}

impl VdirItemAddCommand {
    pub fn execute(self, printer: &mut impl Printer, mut client: VdirClient) -> Result<()> {
        let path = client.collection_path(&self.collection)?;
        let contents = self.input.read()?;
        let kind = match self.kind {
            Some(kind) => kind.into(),
            None => sniff_kind(&contents),
        };

        let mode = VdirItemStoreMode::Replace;
        let VdirItemStoreOutput { id, .. } = client
            .app
            .vdir_item_store(&path, None, kind, contents, mode)
            .map_err(error)?;

        printer.out(VdirItemAddOutput { id })
    }
}

/// The item the collection now holds.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VdirItemAddOutput {
    /// Item id, the file stem it was stored under.
    pub id: String,
}

impl fmt::Display for VdirItemAddOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Item `{}` successfully created", self.id)
    }
}
