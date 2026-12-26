//! # PIM notes
//!
//! What a backend did beside a success or before a failure, as io-pim
//! gives it ([`PimNote`]), logged as calendula tells it.

use io_pim::collection::PimNote;
use log::{debug, warn};

use crate::backend::Backend;

/// Logs `notes`, what `backend` did in a call on `id` when it is known: a
/// warning for each one a user has to know, the rest at debug.
pub fn log(backend: Backend, id: Option<&str>, notes: &[PimNote]) {
    for note in notes {
        match warning(backend, id, note) {
            Some(warning) => warn!("{warning}"),
            None => debug!("backend note: {note:?}"),
        }
    }
}

/// The warning `note` gives, none for one that is not for the user.
fn warning(backend: Backend, id: Option<&str>, note: &PimNote) -> Option<String> {
    let id = id.unwrap_or_default();

    let warning = match note {
        PimNote::LeftOut(line) if backend.name() == "gcal" => {
            format!("writing the event without some of its lines, which Google cannot hold: {line}")
        }
        PimNote::LeftOut(line) => {
            format!("writing the series without a line Microsoft Graph cannot hold: {line}")
        }
        PimNote::MemberRefused { member, lost } => {
            let lost = match lost.is_empty() {
                true => String::from("what JSCalendar does not hold"),
                false => lost.join(", "),
            };
            format!(
                "the JMAP server refused the `{member}` member, writing the event without it: \
                 {lost} will not be kept"
            )
        }
        PimNote::ColorUnread(err) => {
            format!("cannot read calendar `{id}` back for its colour: {err}")
        }
        PimNote::ExceptionsSkipped(series) => {
            format!("series `{series}` has no readable range, its exceptions are skipped")
        }
        PimNote::SeriesLeft { id, error } => {
            format!("cannot delete the series `{id}` again: {error}")
        }
        PimNote::QueueUnread(err) => {
            format!("Read every body of calendar `{id}`, its queue undecoded: {err}")
        }
        PimNote::Partial(partial) => partial.clone(),
        _ => return None,
    };

    Some(warning)
}

/// The warning of a server that assigned a calendar the id `created`, not
/// the one asked.
pub fn renamed(backend: Backend, asked: Option<&str>, created: &str) -> Option<String> {
    let asked = asked.filter(|id| *id != created)?;

    let warning = match backend.name() {
        "jmap" => format!("the JMAP server assigned the calendar id `{created}`, not `{asked}`"),
        "msgraph" => format!("graph assigned the calendar id `{created}`, not `{asked}`"),
        _ => return None,
    };

    Some(warning)
}

#[cfg(test)]
mod tests {
    use crate::error::note::*;

    /// Each note a user has to know reads as v1.0.0 warned of it.
    #[test]
    fn a_note_reads_as_a_warning() {
        let warning = |note| warning(Backend::Auto, Some("cal"), &note);
        let refused = |lost: &[&str]| PimNote::MemberRefused {
            member: String::from("iCalendar"),
            lost: Vec::from_iter(lost.iter().map(ToString::to_string)),
        };

        let cases = [
            (
                refused(&["`X-FOO`", "`X-BAR`"]),
                "the JMAP server refused the `iCalendar` member, writing the event without it: \
                 `X-FOO`, `X-BAR` will not be kept",
            ),
            (
                refused(&[]),
                "the JMAP server refused the `iCalendar` member, writing the event without it: \
                 what JSCalendar does not hold will not be kept",
            ),
            (
                PimNote::LeftOut("RDATE:20261001T090000Z".into()),
                "writing the series without a line Microsoft Graph cannot hold: \
                 RDATE:20261001T090000Z",
            ),
            (
                PimNote::ExceptionsSkipped("s1".into()),
                "series `s1` has no readable range, its exceptions are skipped",
            ),
            (
                PimNote::SeriesLeft {
                    id: "s1".into(),
                    error: "HTTP 500".into(),
                },
                "cannot delete the series `s1` again: HTTP 500",
            ),
            (
                PimNote::ColorUnread("HTTP 500".into()),
                "cannot read calendar `cal` back for its colour: HTTP 500",
            ),
        ];

        for (note, expected) in cases {
            assert_eq!(warning(note).as_deref(), Some(expected));
        }
        assert_eq!(warning(PimNote::Kept("COLOR".into())), None);
    }
}
