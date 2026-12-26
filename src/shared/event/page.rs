//! # Event page
//!
//! One page of an item listing, read off io-pim's, and the event standing
//! in for an item whose body is not there.

use io_pim::{
    calendar::{PimEventSummary, PimEventTime},
    collection::{PimItem, PimItemSummary, PimItems},
};

use crate::{
    error::pim::item_errors,
    shared::{
        event::{Event, EventPerson},
        item::{CalendarItem, CalendarItemPage},
    },
};

impl From<PimItems> for CalendarItemPage {
    fn from(listed: PimItems) -> Self {
        Self {
            items: listed.items.into_iter().map(CalendarItem::from).collect(),
            more: listed.more,
            errors: item_errors(listed.errors),
        }
    }
}

impl From<PimItem> for CalendarItem {
    /// The item, its event read from its summary when its body is not
    /// there, or is empty.
    fn from(item: PimItem) -> Self {
        let contents = item.contents.unwrap_or_default();
        let summary = item.summary.filter(|_| contents.is_empty());
        let stand_in = match summary {
            Some(PimItemSummary::Event(summary)) => Some(Box::new(stand_in(&item.id, &summary))),
            _ => None,
        };

        Self {
            id: item.id,
            calendar_id: item.collection,
            etag: item.etag,
            contents,
            stand_in,
        }
    }
}

/// The one event `item` renders as, its series whole: from its body, else
/// from its summary.
#[cfg(feature = "pimdir")]
pub fn event_of(item: PimItem) -> Event {
    let summary = match &item.summary {
        Some(PimItemSummary::Event(summary)) => Some(summary.clone()),
        _ => None,
    };

    let item = CalendarItem::from(item);
    let events = Event::project(&item);
    let master = events.iter().find(|event| event.recurrence_id.is_none());
    if let Some(event) = master.or(events.first()) {
        return event.clone();
    }

    let summary = summary.unwrap_or_default();
    Event {
        calendar_id: item.calendar_id,
        ..stand_in(&item.id, &summary)
    }
}

/// The event the item `id` renders as from its `summary`, its times
/// projected as those of a body, so that they resolve as a listing's do.
pub fn stand_in(id: &str, summary: &PimEventSummary) -> Event {
    let mut contents = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Pimalaya//calendula//EN\r\n\
         BEGIN:VEVENT\r\n",
    );
    if let Some(start) = &summary.start {
        contents.push_str(&time_line("DTSTART", start, &start.value));
        if let Some(end) = &summary.end {
            contents.push_str(&time_line("DTEND", start, end));
        }
    }
    contents.push_str("END:VEVENT\r\nEND:VCALENDAR\r\n");

    let times = CalendarItem {
        id: id.to_owned(),
        contents: contents.into_bytes(),
        ..Default::default()
    };
    let event = Event::project(&times).into_iter().next();

    Event {
        id: id.to_owned(),
        etag: None,
        uid: summary.uid.clone(),
        summary: Some(summary.summary.clone()).filter(|summary| !summary.is_empty()),
        location: summary.location.clone(),
        recurring: summary.recurring,
        organizer: summary.organizer.as_ref().map(|organizer| EventPerson {
            email: organizer.email.clone(),
            name: organizer.name.clone(),
        }),
        ..event.unwrap_or_default()
    }
}

/// A time property `name` holding `value`, in the form of `start`.
fn time_line(name: &str, start: &PimEventTime, value: &str) -> String {
    if start.date {
        return format!("{name};VALUE=DATE:{value}\r\n");
    }

    match &start.zone {
        Some(zone) if !value.ends_with(['Z', 'z']) => {
            format!("{name};TZID=\"{}\":{value}\r\n", zone.replace('"', ""))
        }
        _ => format!("{name}:{value}\r\n"),
    }
}

#[cfg(test)]
mod tests {
    use crate::shared::event::page::*;

    /// An item whose body is not there, or is empty, renders as its
    /// summary; one with a body as its body.
    #[test]
    fn an_item_without_a_body_stands_as_its_summary() {
        let summary = PimEventSummary {
            summary: "Standup".into(),
            ..Default::default()
        };
        let read = |contents: Option<&[u8]>| {
            let item = CalendarItem::from(PimItem {
                id: "1".into(),
                contents: contents.map(Vec::from),
                summary: Some(PimItemSummary::Event(Box::new(summary.clone()))),
                ..Default::default()
            });
            item.stand_in.and_then(|event| event.summary)
        };

        assert_eq!(read(None).as_deref(), Some("Standup"));
        assert_eq!(read(Some(b"")).as_deref(), Some("Standup"));
        assert_eq!(read(Some(b"BEGIN:VCALENDAR")), None);
    }
}
