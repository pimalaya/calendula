//! # Event get command
//!
//! Reads a single event by id.

use anyhow::Result;
use clap::Parser;
use io_msgraph::v1::rest::users::events::MsgraphEvent;
use pimalaya_cli::printer::Printer;
use serde_json::Value;

use crate::{
    msgraph::{
        client::{MsgraphClient, coded, event_refusal},
        events::render::MsgraphEventOutput,
    },
    shared::raw_json::RawRead,
};

/// GET an event by id.
///
/// JSON output: the Graph event object as Graph sent it.
#[derive(Debug, Parser)]
pub struct MsgraphEventGetCommand {
    /// Event id.
    #[arg(value_name = "EVENT-ID")]
    pub event_id: String,
}

impl MsgraphEventGetCommand {
    pub fn execute(self, printer: &mut impl Printer, mut client: MsgraphClient) -> Result<()> {
        let value = client
            .raw_get(&["events", &self.event_id])
            .map_err(|err| coded(err, event_refusal))?;

        printer.out(event_read(value))
    }
}

/// The read of the event Graph sent as `value`: printed whole, a property
/// io-msgraph does not model kept, its text form read through the model.
pub(crate) fn event_read(value: Value) -> RawRead {
    let text = serde_json::from_value::<MsgraphEvent>(value.clone())
        .map(|event| MsgraphEventOutput(event).to_string())
        .unwrap_or_default();

    RawRead { value, text }
}
