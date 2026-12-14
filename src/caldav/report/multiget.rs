//! # Multiget report command
//!
//! Runs the RFC 4791 `calendar-multiget` REPORT and renders the fetched
//! items.

use anyhow::Result;
use clap::Parser;
use io_webdav::client::WebdavRun;
use pimalaya_cli::printer::Printer;

use crate::{
    caldav::{client::CaldavClient, report::entries::CaldavItemEntriesOutput},
    error::partial_when,
};

/// Fetch the named items in one round-trip (RFC 4791 §7.9).
///
/// The `calendar-multiget` REPORT: one request brings back the body and
/// ETag of every id given.
///
/// JSON output: `{"items": [{"id", "etag", "contents", "encoding"}],
/// "truncated", "errors": [{"id", "code", "error", "sources"}]}`: the error
/// of each item the server answered without its data, `event-not-found`
/// for an id it does not hold, `[]` when none, the command then exiting 3.
#[derive(Debug, Parser)]
pub struct CaldavReportMultigetCommand {
    /// Identifier of the calendar to query.
    #[arg(value_name = "CALENDAR")]
    pub calendar_id: String,
    /// Item resource ids to fetch.
    #[arg(value_name = "ITEM-ID", required = true)]
    pub item_ids: Vec<String>,
}

impl CaldavReportMultigetCommand {
    pub fn execute(self, printer: &mut impl Printer, mut client: CaldavClient) -> Result<()> {
        let ids: Vec<&str> = self.item_ids.iter().map(String::as_str).collect();
        let ok = client
            .app
            .caldav_item_multiget(&mut client.session, &self.calendar_id, &ids)?;

        let output = CaldavItemEntriesOutput::fetched(ok);
        printer.out(&output)?;
        partial_when(&output.errors)
    }
}
