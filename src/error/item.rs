//! # Item errors
//!
//! The failure of one item: the entry of one a listing could not read,
//! coded as a command's is and printed in its `errors`, and the sentence
//! of a command naming an event its calendar does not hold.

use anyhow::{Error, Result};
use pimalaya_cli::error::{PartialOutcome, with_code};

use crate::error::{code::ErrorCode, report::code};

/// The error of one item a command could not list or act on.
pub type ItemError = pimalaya_cli::error::ItemError<ErrorCode>;

/// The `errors` entry of the item `id` a listing could not read: coded by
/// the refusal `err` carries, else `event-unreadable`.
pub fn unreadable(id: Option<&str>, err: Error) -> ItemError {
    let mut entry = ItemError::new(id, &with_code(err, code));
    entry.code.get_or_insert(ErrorCode::EventUnreadable);
    entry
}

/// The end of a command that printed its result with `errors`: a partial
/// outcome, exit 3, when one is listed.
pub fn partial_when(errors: &[ItemError]) -> Result<()> {
    match errors.is_empty() {
        true => Ok(()),
        false => Err(PartialOutcome::default().into()),
    }
}

/// How the refusal of an id no item can have starts, as cardamum words it.
const INVALID_ITEM_ID: &str = "Invalid item id";

/// `err` read as the event `event_id` missing from `calendar_id`, when
/// coded `event-not-found`: ``Event `<id>` not found in calendar
/// `<calendar>` ``, then how an event is named, a UID being no id; the
/// backend's own words under it as its sources. A miss worded so already,
/// and any other failure, is returned as it is.
pub fn event_missing(err: Error, event_id: &str, calendar_id: &str) -> Error {
    if code(&err) != Some(ErrorCode::EventNotFound) {
        return err;
    }

    let missing = format!("Event `{event_id}` not found in calendar `{calendar_id}`");
    let sentence = format!("{missing}{EVENT_NAMED}");

    let worded = err.to_string();
    match worded == sentence || worded.starts_with(INVALID_ITEM_ID) {
        true => err,
        false => err.context(sentence),
    }
}

/// How an event is named, after the sentence of one not found.
pub const EVENT_NAMED: &str = "; an event is named by the id `event list` shows, `event read \
     --uid <UID>` reading it by its iCalendar UID";
