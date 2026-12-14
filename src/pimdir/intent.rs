//! # Pimdir intents
//!
//! The `pimdir reply` and `pimdir cancel` commands, queueing what a
//! store cannot do by itself: a scheduling message sent by the source
//! the account syncs (pimdir STORAGE Annex B.2).
//!
//! Neither touches the item: the performer sends the message, and the
//! change it makes on the server (the account's new `PARTSTAT`, the
//! removal of a cancelled event) comes back with the next sync.

use std::fmt;

use anyhow::Result;
use clap::{Parser, ValueEnum};
use pimalaya_cli::{printer::Printer, sanitize};
use schemars::JsonSchema;
use serde::Serialize;

use crate::pimdir::backend::{PimdirBackend, PimdirQueued};

/// The answer to an invitation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum PimdirPartstat {
    /// Attend (`ACCEPTED`).
    Accept,
    /// Maybe attend (`TENTATIVE`).
    Tentative,
    /// Do not attend (`DECLINED`).
    Decline,
}

impl PimdirPartstat {
    /// The `PARTSTAT` the intent carries.
    pub fn as_partstat(self) -> &'static str {
        match self {
            Self::Accept => "ACCEPTED",
            Self::Tentative => "TENTATIVE",
            Self::Decline => "DECLINED",
        }
    }
}

/// Reply to an invitation, sent by the next sync.
///
/// Queues a `calendar-reply` intent for the event: the source the
/// account syncs sends the reply to the organizer, with the comment, and
/// the account's new participation status comes back with the sync after.
/// The event itself is left untouched until then.
///
/// When several sources of the account can send it, pass `--source`.
///
/// JSON output: `{"row", "handle", "id", "calendarId", "recurrenceId",
/// "partstat", "comment", "source"}`, `row` being the queue row, `handle`
/// the row under the store's identity, and `id` the event.
#[derive(Debug, Parser)]
pub struct PimdirReplyCommand {
    /// Calendar holding the event; falls back to `calendar.default`.
    #[arg(short = 'k', long = "calendar", value_name = "CALENDAR-ID")]
    pub calendar: Option<String>,

    /// Identifier of the event, as `event list` shows it.
    #[arg(value_name = "EVENT-ID")]
    pub event_id: String,

    /// Limit it to one occurrence of a series, by the `recurrenceId` an
    /// expanded `event list` shows (`YYYYMMDD`, `YYYYMMDDTHHMMSS` or with
    /// a `Z`, as the series' `DTSTART` is written).
    #[arg(long, short = 'r', value_name = "RECURRENCE-ID")]
    pub recurrence_id: Option<String>,

    /// The answer.
    #[arg(value_name = "ANSWER", value_enum)]
    pub answer: PimdirPartstat,

    /// A note for the organizer, sent with the reply.
    #[arg(long, short = 'm', value_name = "TEXT")]
    pub comment: Option<String>,

    /// The source to send it, among several able to.
    #[arg(long, value_name = "SOURCE")]
    pub source: Option<String>,
}

impl PimdirReplyCommand {
    pub fn execute(self, printer: &mut impl Printer, mut backend: PimdirBackend) -> Result<()> {
        let calendar_id = backend.calendar_id(self.calendar)?;
        let partstat = self.answer.as_partstat();

        let queued = backend.reply(
            &calendar_id,
            &self.event_id,
            partstat,
            self.recurrence_id.as_deref(),
            self.comment.as_deref(),
            self.source.as_deref(),
        )?;

        printer.out(PimdirIntentOutput::new(
            queued,
            calendar_id,
            self.event_id,
            self.recurrence_id,
            Some(partstat),
            self.comment,
        ))
    }
}

/// Cancel an event you organise, notifying its attendees on the next sync.
///
/// Queues a `calendar-cancel` intent for the event: the source the
/// account syncs cancels it and notifies the attendees, with the comment,
/// and the removal comes back with the sync after. An event inviting
/// nobody has nobody to notify, so `event delete` removes it instead.
///
/// When several sources of the account can send it, pass `--source`.
///
/// JSON output: `{"row", "handle", "id", "calendarId", "recurrenceId",
/// "partstat", "comment", "source"}`, `partstat` being `null`.
#[derive(Debug, Parser)]
pub struct PimdirCancelCommand {
    /// Calendar holding the event; falls back to `calendar.default`.
    #[arg(short = 'k', long = "calendar", value_name = "CALENDAR-ID")]
    pub calendar: Option<String>,

    /// Identifier of the event, as `event list` shows it.
    #[arg(value_name = "EVENT-ID")]
    pub event_id: String,

    /// Limit it to one occurrence of a series, by the `recurrenceId` an
    /// expanded `event list` shows (`YYYYMMDD`, `YYYYMMDDTHHMMSS` or with
    /// a `Z`, as the series' `DTSTART` is written).
    #[arg(long, short = 'r', value_name = "RECURRENCE-ID")]
    pub recurrence_id: Option<String>,

    /// A note for the attendees, sent with the cancellation.
    #[arg(long, short = 'm', value_name = "TEXT")]
    pub comment: Option<String>,

    /// The source to send it, among several able to.
    #[arg(long, value_name = "SOURCE")]
    pub source: Option<String>,
}

impl PimdirCancelCommand {
    pub fn execute(self, printer: &mut impl Printer, mut backend: PimdirBackend) -> Result<()> {
        let calendar_id = backend.calendar_id(self.calendar)?;

        let queued = backend.cancel(
            &calendar_id,
            &self.event_id,
            self.recurrence_id.as_deref(),
            self.comment.as_deref(),
            self.source.as_deref(),
        )?;

        printer.out(PimdirIntentOutput::new(
            queued,
            calendar_id,
            self.event_id,
            self.recurrence_id,
            None,
            self.comment,
        ))
    }
}

/// An intent queued, as `pimdir reply` and `pimdir cancel` report it.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PimdirIntentOutput {
    /// The queue row the intent was appended as, as `pimdir queue list`
    /// prints it.
    pub row: i64,
    /// The row's handle, its id under the store's identity (pimdir STORAGE
    /// §4.5): `pimdir queue show` and `pimdir queue cancel` take it, and
    /// refuse it once the store is a restored copy.
    pub handle: String,
    /// The event the intent addresses, as `event list` prints it.
    pub id: String,
    /// The calendar holding the event.
    pub calendar_id: String,
    /// The occurrence it is limited to, `null` for the whole series.
    pub recurrence_id: Option<String>,
    /// The `PARTSTAT` a reply carries, `null` for a cancellation.
    pub partstat: Option<String>,
    /// The comment sent with it.
    pub comment: Option<String>,
    /// The source named to perform it.
    pub source: String,
}

impl PimdirIntentOutput {
    fn new(
        queued: PimdirQueued,
        calendar_id: String,
        event_id: String,
        recurrence_id: Option<String>,
        partstat: Option<&str>,
        comment: Option<String>,
    ) -> Self {
        Self {
            row: queued.handle.id,
            handle: queued.handle.to_string(),
            id: event_id,
            calendar_id,
            recurrence_id,
            partstat: partstat.map(ToOwned::to_owned),
            comment,
            source: queued.source,
        }
    }
}

impl fmt::Display for PimdirIntentOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let id = sanitize::text(&self.id);

        match &self.partstat {
            Some(partstat) => write!(f, "Reply {partstat} to event `{id}`")?,
            None => write!(f, "Cancellation of event `{id}`")?,
        }
        writeln!(
            f,
            " queued as row {} (handle {}); the next sync sends it",
            self.row, self.handle
        )
    }
}

#[cfg(test)]
mod tests {
    use io_pimdir::codec::{PimdirActionHandle, PimdirStoreIdentity};
    use serde_json::json;

    use crate::pimdir::intent::*;

    const STORE_ID: &str = "e2646df031cd876334410c4df14ebd86";

    /// The queue row prints as `row` beside its `handle`, the event as
    /// `id` beside its `calendarId`, as every other queue and event output
    /// names them.
    #[test]
    fn a_queued_reply_prints_its_row_and_the_event_id() {
        let queued = PimdirQueued {
            handle: PimdirActionHandle {
                id: 12,
                store: Some(PimdirStoreIdentity {
                    store_id: STORE_ID.into(),
                    incarnation: 1,
                }),
            },
            seq: 7,
            source: "caldav".into(),
        };
        let output = PimdirIntentOutput::new(
            queued,
            "personal".into(),
            "7".into(),
            None,
            Some("ACCEPTED"),
            None,
        );

        assert_eq!(
            serde_json::to_value(&output).unwrap(),
            json!({
                "row": 12,
                "handle": format!("{STORE_ID}.1.12"),
                "id": "7",
                "calendarId": "personal",
                "recurrenceId": null,
                "partstat": "ACCEPTED",
                "comment": null,
                "source": "caldav",
            })
        );
        assert_eq!(
            output.to_string(),
            format!(
                "Reply ACCEPTED to event `7` queued as row 12 (handle {STORE_ID}.1.12); the \
                 next sync sends it\n"
            )
        );
    }
}
