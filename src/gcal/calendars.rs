//! # Calendar list
//!
//! The `calendula gcal calendars` command, listing the user's calendar list
//! with the properties only Google carries.

use std::fmt;

use anyhow::Result;
use clap::Parser;
use io_gcal::v3::rest::calendar_list::list::GcalCalendarListEntryListParams;
use pimalaya_cli::{
    fields::Fields,
    printer::Printer,
    records::{Record, Records},
    sanitize,
};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    gcal::{client::GcalClient, render::str_of},
    shared::calendar::list::body,
};

/// List the calendars of the user's calendar list.
///
/// Unlike the shared listing, this shows what only Google carries: the
/// access role the account has on each calendar, which one is the primary,
/// the time zone events expand in, and the default reminders a new event
/// inherits.
///
/// JSON output: `{"calendars": [<calendar list entry>...]}`, every entry
/// of every page as Google sent it (`id`, `summary`, `accessRole`,
/// `primary`, `defaultReminders` and the rest).
#[derive(Debug, Parser)]
pub struct GcalCalendarListCommand {
    /// Include the calendars hidden from the list.
    #[arg(long)]
    pub show_hidden: bool,
}

impl GcalCalendarListCommand {
    pub fn execute(self, printer: &mut impl Printer, mut client: GcalClient) -> Result<()> {
        let params = GcalCalendarListEntryListParams {
            show_hidden: self.show_hidden,
            ..Default::default()
        };
        let calendars = client.raw_items(&["users", "me", "calendarList"], &params)?;

        printer.out(GcalCalendarListOutput { calendars })
    }
}

/// The Google calendar listing.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GcalCalendarListOutput {
    /// The entries of the calendar list, each as Google sent it.
    #[schemars(with = "Vec<Map<String, Value>>")]
    pub calendars: Vec<Value>,
}

impl fmt::Display for GcalCalendarListOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut records = Records::default();

        for calendar in &self.calendars {
            let name = match str_of(calendar, "summaryOverride") {
                "" => str_of(calendar, "summary"),
                name => name,
            };

            let mut fields = Fields::default();
            fields.push("Name", sanitize::text(name));

            let optional = [
                ("Role", "accessRole"),
                ("Time zone", "timeZone"),
                ("Color", "backgroundColor"),
            ];

            for (label, key) in optional {
                if let Some(value) = calendar.get(key).and_then(Value::as_str) {
                    fields.push(label, sanitize::text(value));
                }
            }

            let reminders: Vec<String> = calendar
                .get("defaultReminders")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|reminder| reminder.get("minutes")?.as_i64())
                .map(|minutes| format!("{minutes}m"))
                .collect();

            if !reminders.is_empty() {
                fields.push("Reminders", reminders.join(", "));
            }

            let state = match calendar.get("primary").and_then(Value::as_bool) {
                Some(true) => vec![String::from("primary")],
                _ => Vec::new(),
            };

            records.push(Record {
                title: sanitize::text(str_of(calendar, "id")).into_owned(),
                state,
                fields,
                body: body(str_of(calendar, "description")),
            });
        }

        write!(f, "{records}")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::gcal::calendars::GcalCalendarListOutput;

    /// Every entry of every page prints as Google sent it, a key calendula
    /// never read (`conferenceProperties`) kept; the text reads the same
    /// entries.
    #[test]
    fn every_entry_prints_as_google_sent_it() {
        let work = json!({
            "kind": "calendar#calendarListEntry",
            "id": "work@example.org",
            "summary": "Work",
            "summaryOverride": "Job",
            "accessRole": "owner",
            "primary": true,
            "defaultReminders": [{"method": "popup", "minutes": 10}],
            "conferenceProperties": {"allowedConferenceSolutionTypes": ["hangoutsMeet"]},
        });
        let home = json!({"id": "home@example.org", "summary": "Home"});

        let output = GcalCalendarListOutput {
            calendars: vec![work.clone(), home.clone()],
        };

        let json = serde_json::to_value(&output).unwrap();
        assert_eq!(json, json!({"calendars": [work, home]}));

        let text = output.to_string();
        assert!(text.contains("Job"), "{text}");
        assert!(text.contains("10m"), "{text}");
        assert!(text.contains("primary"), "{text}");
        assert!(text.contains("home@example.org"), "{text}");
    }
}
