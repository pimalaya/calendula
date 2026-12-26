//! # Sync report command
//!
//! Runs the RFC 6578 `sync-collection` REPORT and renders the changed
//! and vanished hrefs.

use std::fmt;

use anyhow::Result;
use clap::Parser;
use io_webdav::{
    client::WebdavRun,
    rfc6578::sync_collection::{WebdavSyncChange, WebdavSyncCollectionOptions, WebdavSyncDelta},
};
use pimalaya_cli::{columns::Columns, error::ItemErrors, printer::Printer, sanitize};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    caldav::{client::CaldavClient, error::unreadable_row},
    error::item::{ItemError, partial_when},
};

/// Report the changes since a sync token (RFC 6578).
///
/// Omit `--sync-token` for an initial sync, then feed the returned
/// token back to the next call. Only ETags are fetched, so pair with
/// `report multiget` to pull the changed items.
///
/// A member the server answered with an error is neither changed nor
/// vanished: it is an `errors` entry, and the command exits 3.
///
/// JSON output: `{"changed": [{"href", "etag"}], "vanished": [...],
/// "syncToken", "truncated", "errors"}`.
#[derive(Debug, Parser)]
pub struct CaldavReportSyncCommand {
    /// Identifier of the calendar to sync.
    #[arg(value_name = "CALENDAR")]
    pub calendar_id: String,
    /// Sync token from a previous sync; omit for an initial sync.
    #[arg(long, value_name = "TOKEN")]
    pub sync_token: Option<String>,
    /// Enumerate with a Depth 1 PROPFIND instead of the REPORT.
    ///
    /// For a server implementing no `sync-collection`: it lists every
    /// member and returns no token, so the result is a full snapshot to
    /// diff.
    #[arg(long)]
    pub fallback: bool,
}

impl CaldavReportSyncCommand {
    pub fn execute(self, printer: &mut impl Printer, client: CaldavClient) -> Result<()> {
        let opts = WebdavSyncCollectionOptions {
            fallback: self.fallback,
        };
        let delta = client.app.caldav_item_sync(
            client.session,
            &self.calendar_id,
            self.sync_token.as_deref(),
            opts,
        )?;
        let output = CaldavReportSyncOutput::new(delta);

        printer.out(&output)?;
        partial_when(&output.errors)
    }
}

/// Changes a `sync-collection` REPORT reported for one calendar.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaldavReportSyncOutput {
    /// The resources created or updated since the given token.
    pub changed: Vec<ChangeRow>,
    /// The hrefs of the resources that vanished since it.
    pub vanished: Vec<String>,
    /// The token to feed to the next sync, when the server sent one.
    pub sync_token: Option<String>,
    /// Whether the server cut the listing short (RFC 6578 section 3.6).
    pub truncated: bool,
    /// The error of each member the server answered with an error status,
    /// its state unknown, in the order met.
    pub errors: Vec<ItemError>,
}

/// One created or updated resource: its href and ETag.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRow {
    /// The changed resource's href.
    pub href: String,
    /// Its ETag, when the server sent one.
    pub etag: Option<String>,
}

impl From<WebdavSyncChange> for ChangeRow {
    fn from(change: WebdavSyncChange) -> Self {
        Self {
            href: change.href,
            etag: change.etag,
        }
    }
}

impl CaldavReportSyncOutput {
    fn new(delta: WebdavSyncDelta) -> Self {
        Self {
            changed: delta.changed.into_iter().map(ChangeRow::from).collect(),
            vanished: delta.vanished,
            sync_token: delta.sync_token,
            truncated: delta.truncated,
            errors: delta.unreadable.into_iter().map(unreadable_row).collect(),
        }
    }
}

impl fmt::Display for CaldavReportSyncOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.changed.is_empty() || !self.vanished.is_empty() {
            let mut columns = Columns::new(["STATUS", "ETAG", "HREF"]);

            for change in &self.changed {
                let etag = change.etag.as_deref().map(sanitize::text);

                columns.push([
                    String::from("changed"),
                    etag.map(|etag| etag.into_owned()).unwrap_or_default(),
                    sanitize::text(&change.href).into_owned(),
                ]);
            }

            for href in &self.vanished {
                columns.push([
                    String::from("vanished"),
                    String::new(),
                    sanitize::text(href).into_owned(),
                ]);
            }

            writeln!(f, "{columns}")?;
        }

        let token = self.sync_token.as_deref().map(sanitize::text);
        let token = token.unwrap_or("(none)".into());
        writeln!(f, "sync-token: {token}")?;
        if self.truncated {
            writeln!(
                f,
                "truncated: run sync again from this token to drain the rest"
            )?;
        }

        let mut errors = ItemErrors::default();

        for error in &self.errors {
            errors.push(error);
        }

        errors.write_after(f)
    }
}

#[cfg(test)]
mod tests {
    use io_webdav::{
        rfc4918::typed::WebdavUnreadableEntry,
        rfc6578::sync_collection::{WebdavSyncChange, WebdavSyncDelta},
    };
    use pimalaya_cli::error::PartialOutcome;
    use serde_json::{json, to_value};

    use crate::{caldav::report::sync::CaldavReportSyncOutput, error::item::partial_when};

    /// A member the server answered with an error is neither changed nor
    /// vanished: it is an `errors` entry coded from its status, and the
    /// command exits 3, so a diff of the listing infers no removal.
    #[test]
    fn a_member_the_server_refused_is_an_error_and_exits_3() {
        let delta = WebdavSyncDelta {
            changed: vec![WebdavSyncChange {
                href: String::from("/calendars/me/cal/e1.ics"),
                etag: Some(String::from("1")),
            }],
            vanished: vec![String::from("/calendars/me/cal/e3.ics")],
            sync_token: Some(String::from("https://dav.example.org/sync/2")),
            truncated: false,
            unreadable: vec![WebdavUnreadableEntry {
                id: String::from("e2.ics"),
                href: String::from("/calendars/me/cal/e2.ics"),
                status: Some(403),
                failures: Vec::new(),
            }],
        };

        let output = CaldavReportSyncOutput::new(delta);
        let err = partial_when(&output.errors).unwrap_err();
        assert!(err.downcast_ref::<PartialOutcome>().is_some(), "{err:#}");

        let output = to_value(output).unwrap();
        assert_eq!(output["changed"][0]["href"], "/calendars/me/cal/e1.ics");
        assert_eq!(output["vanished"], json!(["/calendars/me/cal/e3.ics"]));
        assert_eq!(output["syncToken"], "https://dav.example.org/sync/2");
        assert_eq!(
            output["errors"],
            json!([{
                "id": "e2.ics",
                "code": "permission-denied",
                "error": "The server refused the item with status 403",
                "sources": [],
            }]),
            "{output}"
        );
    }
}
