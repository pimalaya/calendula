//! # Vdir collection rename
//!
//! The `calendula vdir rename` command, renaming one collection
//! directory in place.

use anyhow::Result;
use clap::Parser;
use io_vdir::client::VdirRun;
use pimalaya_cli::printer::Printer;

use crate::{
    shared::receipt::IdReceipt,
    vdir::client::{VdirClient, error},
};

/// Rename a vdir collection directory.
///
/// The id is the directory name, so this renames the directory itself
/// and leaves the item files inside it untouched. A new id the root holds
/// already is refused, coded `calendar-duplicate`.
///
/// JSON output: `{"id"}`.
#[derive(Debug, Parser)]
pub struct VdirCollectionRenameCommand {
    /// Current collection identifier (directory name).
    #[arg(value_name = "OLD-ID")]
    pub id: String,

    /// New collection identifier (directory name).
    #[arg(value_name = "NEW-ID")]
    pub new_id: String,
}

impl VdirCollectionRenameCommand {
    pub fn execute(self, printer: &mut impl Printer, mut client: VdirClient) -> Result<()> {
        let path = client.collection_path(&self.id)?;
        client.check_rename_target_absent(&self.id, &self.new_id)?;
        let new_id = self.new_id.clone();
        client
            .app
            .vdir_collection_rename(&path, &self.new_id)
            .map_err(error)?;

        printer.out(IdReceipt {
            id: new_id,
            done: "Collection renamed",
        })
    }
}
