//! # Item move command
//!
//! Moves an item file from one collection into another.

use anyhow::Result;
use clap::Parser;
use io_vdir::client::VdirRun;
use pimalaya_cli::printer::Printer;

use crate::{
    shared::receipt::IdReceipt,
    vdir::client::{VdirClient, error},
};

/// Move an item from one collection into another.
///
/// JSON output: `{"id"}`.
#[derive(Debug, Parser)]
pub struct VdirItemMoveCommand {
    /// Source collection the item lives in.
    #[arg(value_name = "SOURCE")]
    pub source: String,
    /// Target collection to move the item into.
    #[arg(value_name = "TARGET")]
    pub target: String,
    /// Item id (file stem, without extension).
    #[arg(value_name = "ID")]
    pub id: String,
}

impl VdirItemMoveCommand {
    pub fn execute(self, printer: &mut impl Printer, mut client: VdirClient) -> Result<()> {
        let source = client.collection_path(&self.source)?;
        let target = client.collection_path(&self.target)?;
        client.check_item_absent(&target, &self.target, &self.id, "move")?;
        client
            .app
            .vdir_item_move(&source, &target, &self.id)
            .map_err(error)?;

        printer.out(IdReceipt {
            id: self.id,
            done: "Item moved",
        })
    }
}
