//! # Event delete
//!
//! The `calendula event delete` command, removing one VEVENT from the
//! selected calendar.

use anyhow::Result;
use clap::Parser;
use pimalaya_cli::printer::Printer;

use crate::{
    client::Client,
    error::{code::ErrorCode, item::event_missing, report::code},
    shared::{
        arg::{CalendarIdArg, SendUpdatesArg},
        event::ensure_event,
        item::CalendarItem,
        receipt::{Write, WriteReceipt},
    },
};
use io_pim::capability::PimCapability;

/// Delete a single event.
///
/// Immediate and unconditional: the event is removed with no
/// confirmation prompt and no copy kept. A series goes whole, with
/// every override it carries.
///
/// The event is named by the id `event list` shows, never by its
/// iCalendar `UID`, which `event read --uid` reads it by.
///
/// JSON output: `{"id", "queued"}`.
#[derive(Debug, Parser)]
pub struct EventDeleteCommand {
    #[command(flatten)]
    pub calendar: CalendarIdArg,

    /// Event to delete: its id, as `event list` reports it.
    #[arg(value_name = "EVENT-ID")]
    pub event_id: String,

    /// Gate the delete on this ETag, as `event list` or `event read`
    /// reports it.
    ///
    /// The delete only lands if the backend still holds that version
    /// (RFC 9110 `If-Match`), which is how a concurrent write is caught.
    #[arg(long, value_name = "ETAG")]
    pub if_match: Option<String>,

    /// Whom a gcal delete mails.
    #[command(flatten)]
    pub send_updates: SendUpdatesArg,
}

impl EventDeleteCommand {
    pub fn execute(self, printer: &mut impl Printer, client: &mut Client) -> Result<()> {
        let mut capabilities = vec![PimCapability::EventDelete];
        if self.if_match.is_some() {
            capabilities.push(PimCapability::EventDeleteIfMatch);
        }
        if self.send_updates.send_updates.is_some() {
            capabilities.push(PimCapability::EventUpdateSendUpdates);
        }
        client.require(&capabilities)?;

        let calendar_id = client.account.calendar_id(self.calendar.id)?;
        check(client, &calendar_id, &self.event_id)?;
        client
            .delete_item(
                &calendar_id,
                &self.event_id,
                self.if_match.as_deref(),
                self.send_updates.send_updates,
            )
            .map_err(|err| event_missing(err, &self.event_id, &calendar_id))?;
        printer.out(WriteReceipt {
            id: self.event_id,
            queued: client.queues_writes(),
            what: "Event",
            write: Write::Delete,
        })
    }
}

/// Fails unless `event_id` names an item of `calendar_id` holding a VEVENT.
///
/// A read by id settles it in one call: an item whose body is not local is
/// there all the same, its kind left to the summary it was listed by. A
/// read answering `event-not-found` is a miss, never looked for as a `UID`,
/// which `event read --uid` reads by; any other failure of the read (a
/// refusal, a dropped connection) fails the command with its code.
pub fn check(client: &mut Client, calendar_id: &str, event_id: &str) -> Result<()> {
    checked(
        client.get_item(calendar_id, event_id),
        calendar_id,
        event_id,
    )
}

/// What the lookup `read` of `event_id` in `calendar_id` makes of the
/// command, as [`check`] reads it: a miss is `event-not-found`, never
/// looked for as a `UID`, a body not local passes, any other failure
/// fails the command with its code.
fn checked(read: Result<CalendarItem>, calendar_id: &str, event_id: &str) -> Result<()> {
    let err = match read {
        Ok(item) => return ensure_event(&item.contents, event_id, calendar_id),
        Err(err) => err,
    };

    match code(&err) {
        Some(ErrorCode::BodyPending) => Ok(()),
        Some(ErrorCode::EventNotFound) => Err(event_missing(err, event_id, calendar_id)),
        _ => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Error;
    use io_pim::error::{PimError, PimErrorCode};
    use pimalaya_cli::error::{ErrorReport, with_code};

    use crate::{
        error::{code::ErrorCode, pim, report::code},
        shared::event::delete::checked,
    };

    /// The failure of the read of `E1` in `cal`, refused with `source` and
    /// coded `code`, as a binding gives it.
    fn lookup(code: PimErrorCode, source: &str) -> Error {
        let mut err = PimError::new(code, "Read item `E1` from calendar `cal`");
        err.sources.push(String::from(source));
        pim::report(err)
    }

    /// A lookup the server refuses fails the command with the refusal's
    /// code, in its failure object too: a 403 is no missing id.
    #[test]
    fn a_refused_lookup_fails_coded_and_lists_nothing() {
        let err = checked(
            Err(lookup(PimErrorCode::PermissionDenied, "HTTP 403")),
            "cal",
            "E1",
        )
        .unwrap_err();

        let report = ErrorReport::<ErrorCode>::from(with_code(err, code));
        let json = serde_json::to_value(report).unwrap();
        assert_eq!(json["code"], "permission-denied", "{json}");
        assert_eq!(
            json["error"], "Read item `E1` from calendar `cal`",
            "{json}"
        );
    }

    /// A lookup answered 404 is `event-not-found`, pointing at `event
    /// search`: a UID is no id.
    #[test]
    fn a_missing_id_is_not_found_and_lists_nothing() {
        let read = Err(lookup(PimErrorCode::EventNotFound, "HTTP 404"));
        let err = checked(read, "cal", "abc@example.org").unwrap_err();

        assert_eq!(code(&err), Some(ErrorCode::EventNotFound), "{err:#}");
        assert!(
            err.to_string().contains("`event read --uid <UID>`"),
            "{err}"
        );
    }
}
