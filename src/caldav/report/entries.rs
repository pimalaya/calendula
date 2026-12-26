//! # Item entries
//!
//! The item list the `query` and `multiget` REPORT commands print.

use std::fmt;

use ical::{
    component::{vevent::VEVENT, vjournal::VJOURNAL, vtodo::VTODO},
    prop::summary::SUMMARY,
    tree::cst::IcalCst,
};
use io_webdav::{
    rfc4791::item::{CaldavItemEntry, list::CaldavItemListOk, multiget::CaldavItemMultigetOk},
    rfc4918::typed::WebdavUnreadableEntry,
};
use pimalaya_cli::{columns::Columns, error::ItemErrors, sanitize};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    caldav::error::unreadable_row,
    error::{code::ErrorCode, item::ItemError},
    shared::item::ItemContents,
};

/// Items returned by a `query` or `multiget` REPORT.
///
/// The text lists ids, ETags and summaries, then the errors; the raw
/// iCalendar body rides in `contents` for `--json`.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaldavItemEntriesOutput {
    /// The items the REPORT returned.
    #[serde(rename = "items")]
    pub rows: Vec<EntryRow>,
    /// Whether the server truncated the result, more items matching than
    /// it returned.
    pub truncated: bool,
    /// The error of each item the server answered without its data, in
    /// the order met.
    pub errors: Vec<ItemError>,
}

/// One returned item: its id, ETag and raw iCalendar body.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EntryRow {
    /// Item resource id, its href last path segment.
    pub id: String,
    /// The server ETag, when it sent one.
    pub etag: Option<String>,
    /// The raw iCalendar, as text or as base64.
    #[serde(flatten)]
    pub contents: ItemContents,
    /// The first `SUMMARY` of the item, for the text output only.
    #[serde(skip)]
    pub summary: Option<String>,
}

impl CaldavItemEntriesOutput {
    /// What a `calendar-query` prints of what it listed: each row the
    /// server answered without the item's data an entry
    /// ([`unreadable_row`]).
    pub fn listed(ok: CaldavItemListOk) -> Self {
        Self {
            rows: ok.items.into_iter().map(EntryRow::from).collect(),
            truncated: ok.truncated,
            errors: ok.unreadable.into_iter().map(unreadable_row).collect(),
        }
    }

    /// What a `calendar-multiget` prints of what it fetched: each item
    /// answered without its data an entry ([`multiget_row`]).
    pub fn fetched(ok: CaldavItemMultigetOk) -> Self {
        Self {
            rows: ok.items.into_iter().map(EntryRow::from).collect(),
            truncated: false,
            errors: ok.unreadable.into_iter().map(multiget_row).collect(),
        }
    }
}

/// The entry of an item a multiget named and the server answered without
/// its data: a row answered 404 or 410 is `event-not-found`, as an item
/// request is, any other reads as a listing row.
fn multiget_row(row: WebdavUnreadableEntry) -> ItemError {
    match row.status {
        Some(status @ (404 | 410)) => ItemError {
            id: Some(row.id),
            code: Some(ErrorCode::EventNotFound),
            error: format!("The server holds no such item, status {status}"),
            sources: row.failures.iter().map(ToString::to_string).collect(),
        },
        _ => unreadable_row(row),
    }
}

impl From<CaldavItemEntry> for EntryRow {
    fn from(entry: CaldavItemEntry) -> Self {
        Self {
            summary: summary(&entry.data),
            contents: ItemContents::of(&entry.data),
            id: entry.id,
            etag: entry.etag,
        }
    }
}

impl fmt::Display for CaldavItemEntriesOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.rows.is_empty() {
            let mut columns = Columns::new(["ID", "ETAG", "SUMMARY"]);

            for entry in &self.rows {
                let text = |value: &Option<String>| match value {
                    Some(value) => sanitize::text(value).into_owned(),
                    None => String::new(),
                };

                columns.push([
                    sanitize::text(&entry.id).into_owned(),
                    text(&entry.etag),
                    text(&entry.summary),
                ]);
            }

            write!(f, "{columns}")?;
        }

        if self.truncated {
            if !self.rows.is_empty() {
                writeln!(f)?;
            }

            writeln!(f, "The server truncated the result: more items match.")?;
        }

        let mut errors = ItemErrors::default();

        for error in &self.errors {
            errors.push(error);
        }

        // NOTE: the blank line parts the errors from what printed above,
        // so none leads an output holding the errors alone.
        match self.rows.is_empty() && !self.truncated {
            true => write!(f, "{errors}"),
            false => errors.write_after(f),
        }
    }
}

/// The first `SUMMARY` of an item's event, to-do or journal entry.
fn summary(data: &[u8]) -> Option<String> {
    let cst = IcalCst::parse(data).ok()?;
    let mut components = cst
        .components::<VEVENT>()
        .chain(cst.components::<VTODO>())
        .chain(cst.components::<VJOURNAL>());

    components.find_map(|component| {
        let summary = component.prop::<SUMMARY>()?;
        Some(summary.0.into_owned())
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use anyhow::anyhow;
    use io_webdav::{
        rfc4791::item::{CaldavItemEntry, list::CaldavItemListOk, multiget::CaldavItemMultigetOk},
        rfc4918::typed::WebdavUnreadableEntry,
    };
    use pimalaya_cli::error::partial_outcome_of;
    use serde_json::{Value, json, to_value};

    use crate::{
        caldav::report::entries::{CaldavItemEntriesOutput, EntryRow, summary},
        error::item::{ItemError, partial_when},
        shared::item::ItemContents,
    };

    #[test]
    fn reads_the_first_summary() {
        let item = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:e1\r\n\
                     SUMMARY:Stand\\, up\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert_eq!(summary(item).as_deref(), Some("Stand, up"));
        assert_eq!(summary(b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"), None);
    }

    /// The JSON `output` prints and the exit status it ends with: 0, or
    /// the status of its partial outcome.
    fn run(output: CaldavItemEntriesOutput) -> (Value, i32) {
        let status = match partial_when(&output.errors) {
            Ok(()) => 0,
            Err(err) => partial_outcome_of(&err)
                .expect("a partial outcome")
                .status(),
        };
        (to_value(output).unwrap(), status)
    }

    /// The `(id, code, error, sources)` of each entry of `json`'s errors.
    fn entries(json: &Value) -> Vec<Value> {
        let errors = json["errors"].as_array().unwrap();
        let fields = |entry: &Value| {
            let keys = ["id", "code", "error", "sources"];
            Value::Array(keys.iter().map(|key| entry[key].clone()).collect())
        };
        errors.iter().map(fields).collect()
    }

    /// The item `e1.ics` as io-webdav reads it.
    fn e1() -> CaldavItemEntry {
        CaldavItemEntry {
            id: String::from("e1.ics"),
            href: String::from("/dav/cal/e1.ics"),
            etag: Some(String::from("e1")),
            data: b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:e1\r\n\
                    SUMMARY:Standup\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
                .to_vec(),
        }
    }

    /// A row the server answered with `status` alone.
    fn refused(id: &str, status: u16) -> WebdavUnreadableEntry {
        WebdavUnreadableEntry {
            id: id.to_owned(),
            href: format!("/dav/cal/{id}"),
            status: Some(status),
            failures: Vec::new(),
        }
    }

    /// Each row a query answered without the item's data is an entry, as
    /// `event list` codes it, the item read printing as an item row does.
    #[test]
    fn a_query_names_the_rows_it_could_not_read() {
        let ok = CaldavItemListOk {
            items: BTreeSet::from([e1()]),
            truncated: false,
            unreadable: vec![refused("e2.ics", 403)],
        };
        let (json, status) = run(CaldavItemEntriesOutput::listed(ok));

        assert_eq!(json["items"][0]["id"], "e1.ics");
        assert_eq!(json["items"][0]["etag"], "e1");
        assert_eq!(json["items"][0]["encoding"], "utf-8");
        assert!(
            json["items"][0]["contents"]
                .as_str()
                .unwrap()
                .ends_with("END:VCALENDAR\r\n")
        );
        assert_eq!(json["items"].as_array().unwrap().len(), 1);
        assert_eq!(json["truncated"], false);
        assert_eq!(
            entries(&json),
            [json!([
                "e2.ics",
                "permission-denied",
                "The server refused the item with status 403",
                []
            ])]
        );
        assert_eq!(status, 3);
    }

    /// An id the server does not hold is `event-not-found`.
    #[test]
    fn a_multiget_names_the_items_it_could_not_read() {
        let ok = CaldavItemMultigetOk {
            items: vec![e1()],
            unreadable: vec![refused("e9.ics", 404)],
        };
        let (json, status) = run(CaldavItemEntriesOutput::fetched(ok));

        assert_eq!(json["items"][0]["id"], "e1.ics");
        assert_eq!(json["truncated"], false);
        assert_eq!(
            entries(&json),
            [json!([
                "e9.ics",
                "event-not-found",
                "The server holds no such item, status 404",
                []
            ])]
        );
        assert_eq!(status, 3);

        let ok = CaldavItemMultigetOk {
            items: vec![e1()],
            unreadable: Vec::new(),
        };
        let (json, status) = run(CaldavItemEntriesOutput::fetched(ok));
        assert_eq!(json["errors"], json!([]));
        assert_eq!(status, 0);
    }

    /// The errors print last, after the table, the truncation and one
    /// blank line.
    #[test]
    fn the_errors_print_last_after_one_blank_line() {
        let output = CaldavItemEntriesOutput {
            rows: vec![EntryRow {
                id: String::from("e1.ics"),
                etag: Some(String::from("e1")),
                contents: ItemContents::default(),
                summary: Some(String::from("Standup")),
            }],
            truncated: true,
            errors: vec![ItemError::new(Some("e2.ics"), &anyhow!("Refused"))],
        };

        let expected = "\
ID      ETAG  SUMMARY
e1.ics  e1    Standup

The server truncated the result: more items match.

Error:  e2.ics  -  Refused
";
        assert_eq!(output.to_string(), expected);
    }
}
