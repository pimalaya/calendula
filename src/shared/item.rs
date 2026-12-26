//! # Item
//!
//! The iCalendar object resource shared by every backend, which the
//! `event` family projects and the protocol commands print raw.
//!
//! [`CalendarItem`] is the raw view: an id, an optional entity tag, and the
//! bytes verbatim. calendula never rewrites those bytes, so what a backend
//! stored is what a read returns, as its text when the bytes are valid
//! UTF-8 and as base64 otherwise ([`ItemContents`]).
//!
//! [`CalendarTimeRange`] narrows a listing to a day window, asked of the
//! backend, whose items the commands expand and compare.

use std::str;

use anyhow::{Context, Result, bail};
use base64_codec::codec::Base64Codec;
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Utc};
use io_pim::calendar::{PimComponentKind, PimEventWindow};
use jiff::{civil::Date, tz::TimeZone};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    error::item::ItemError,
    shared::event::{Event, list::local_zone},
};

/// A calendar object resource: one iCalendar file.
///
/// The contents may mix component kinds (VEVENT, VTODO, VJOURNAL): the
/// `event` family keeps the VEVENT alone. A read prints it as an
/// [`ItemReadRow`], its bytes never decoded lossily.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CalendarItem {
    /// Backend-specific identifier the other commands address it by.
    pub id: String,
    /// The calendar the item lives in.
    pub calendar_id: String,
    /// Entity tag, for the backends offering optimistic concurrency.
    pub etag: Option<String>,
    /// Raw iCalendar bytes, exactly as the backend stored them.
    pub contents: Vec<u8>,
    /// The event a listing shows for an item whose body is not local, read
    /// from what the backend keeps beside it (a pimdir summary), never
    /// written back.
    pub stand_in: Option<Box<Event>>,
}

/// An item as `event read` reads it: its id, calendar and version beside
/// its bytes, always there, the read of an item carrying none failing
/// (`body-pending`).
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ItemReadRow {
    /// Backend-specific identifier the other commands address it by.
    pub id: String,
    /// The calendar the item lives in.
    pub calendar_id: String,
    /// The entity tag of the version read, which a write can be gated on
    /// (`--if-match`), `null` when the backend versions no item.
    pub etag: Option<String>,
    /// The iCalendar, as text or as base64.
    #[serde(flatten)]
    pub contents: ItemContents,
}

impl From<&CalendarItem> for ItemReadRow {
    fn from(item: &CalendarItem) -> Self {
        Self {
            id: item.id.clone(),
            calendar_id: item.calendar_id.clone(),
            etag: item.etag.clone(),
            contents: ItemContents::of(&item.contents),
        }
    }
}

/// iCalendar bytes as JSON carries them, never decoded lossily: the text
/// when they are valid UTF-8, their base64 otherwise, as cardamum carries
/// a vCard.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ItemContents {
    /// The iCalendar text, or its base64 when `encoding` is `base64`.
    pub contents: String,
    /// How `contents` spells the bytes: `utf-8` for the text itself,
    /// `base64` for bytes that are not valid UTF-8.
    pub encoding: ItemEncoding,
}

impl ItemContents {
    /// The contents of `bytes`, no bytes the empty text.
    pub fn of(bytes: &[u8]) -> Self {
        let (contents, encoding) = match str::from_utf8(bytes) {
            Ok(text) => (text.to_owned(), ItemEncoding::Utf8),
            Err(_) => (base64(bytes), ItemEncoding::Base64),
        };

        Self { contents, encoding }
    }
}

/// How an item's `contents` spells its bytes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, JsonSchema)]
pub enum ItemEncoding {
    /// The text itself, the bytes being valid UTF-8.
    #[default]
    #[serde(rename = "utf-8")]
    Utf8,
    /// The standard base64 alphabet, padded (RFC 4648 §4), the bytes not
    /// being valid UTF-8.
    #[serde(rename = "base64")]
    Base64,
}

/// The standard base64 alphabet of `bytes`, padded.
fn base64(bytes: &[u8]) -> String {
    let mut encoded = Vec::new();
    Base64Codec::default().encode_vec(bytes, &mut encoded);

    // NOTE: the base64 alphabet is ASCII, so this never falls back.
    String::from_utf8(encoded).unwrap_or_default()
}

/// Defuses an iCalendar for a terminal, keeping its tabs and line breaks,
/// bytes that are not valid UTF-8 read as U+FFFD.
pub fn printable(contents: &[u8]) -> String {
    let contents = String::from_utf8_lossy(contents).replace("\r\n", "\n");

    contents
        .chars()
        .map(|c| match c {
            '\t' | '\n' => c,
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => char::REPLACEMENT_CHARACTER,
            c if c.is_control() => char::REPLACEMENT_CHARACTER,
            c => c,
        })
        .collect()
}

/// One page of an item listing, and whether an item follows it.
#[derive(Clone, Debug, Default)]
pub struct CalendarItemPage {
    /// The items of the page, in the order the backend lists them.
    pub items: Vec<CalendarItem>,
    /// Whether the listing holds an item past the page.
    pub more: bool,
    /// The error of each item of the page the backend could not read.
    pub errors: Vec<ItemError>,
}

/// What narrows an item listing.
///
/// The kind is applied before a page is cut, so a page of `event list` is
/// a page of events: filtering after paginating would make it show the
/// VEVENTs among the first 25 items of any kind, which is nothing at all
/// on a calendar of to-dos.
#[derive(Clone, Copy, Debug, Default)]
pub struct CalendarItemQuery<'a> {
    /// Day window the item's own dates are read against, asked of a
    /// listing taking every item alone. A backend may list items outside
    /// of it, the caller expanding and comparing the events.
    pub range: Option<&'a CalendarTimeRange>,
    /// Component kind to keep, `None` keeping every kind: the `event`
    /// commands keep VEVENT.
    pub kind: Option<PimComponentKind>,
    /// A `UID` the caller filters the projected events by, a hint only:
    /// a backend MAY leave out an item it can tell carries another one
    /// without reading it, and the caller still compares every event it
    /// gets. Leaving items out would shift a page, so it is asked of a
    /// listing taking every item alone.
    pub uid: Option<&'a str>,
}

/// An inclusive day window narrowing a listing.
///
/// Both bounds are optional, so a range may be open on either side. The
/// stored values are iCalendar UTC date-times (RFC 5545 3.3.5), the form the
/// CalDAV `time-range` filter takes (RFC 4791 9.9).
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CalendarTimeRange {
    /// Inclusive lower bound, as `YYYYMMDDTHHMMSSZ`.
    #[serde(default)]
    pub start: Option<String>,
    /// Exclusive upper bound, as `YYYYMMDDTHHMMSSZ`.
    #[serde(default)]
    pub end: Option<String>,
}

impl CalendarTimeRange {
    /// Builds a range from the inclusive `--from` and `--to` days, local
    /// ones (`TZ`, then the system's zone).
    ///
    /// Two absent bounds give `None`, and crossed ones bail.
    pub fn from_days(from: Option<NaiveDate>, to: Option<NaiveDate>) -> Result<Option<Self>> {
        Self::from_days_in(from, to, &local_zone())
    }

    /// Builds a range from the inclusive `from` and `to` days of `zone`.
    ///
    /// Each bound is the UTC instant of a midnight in `zone`: `from`'s, and
    /// for `to` the next day's, the exclusive upper bound the wire format
    /// wants.
    pub fn from_days_in(
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
        zone: &TimeZone,
    ) -> Result<Option<Self>> {
        if let (Some(from), Some(to)) = (from, to)
            && to < from
        {
            bail!("Invalid time range: `--to` {to} is before `--from` {from}");
        }

        if from.is_none() && to.is_none() {
            return Ok(None);
        }

        let end = match to.and_then(|day| day.succ_opt()) {
            Some(day) => Some(midnight(day, zone)?),
            None => None,
        };
        let start = match from {
            Some(day) => Some(midnight(day, zone)?),
            None => None,
        };

        Ok(Some(Self { start, end }))
    }

    /// The window of a listing asking for this range.
    ///
    /// It names no zone: an item without a body, which a backend compares
    /// by day, reads the days of the bounds in UTC, as calendula 1.0.0
    /// does.
    pub fn window(&self) -> Result<PimEventWindow<'static>> {
        Ok(PimEventWindow {
            start: self.start.as_deref().map(instant).transpose()?,
            end: self.end.as_deref().map(instant).transpose()?,
            zone: None,
        })
    }

    /// The CalDAV `time-range` element (RFC 4791 9.9) for this range, which
    /// the caller nests inside a component filter.
    #[cfg(feature = "caldav")]
    pub fn to_caldav_filter(&self) -> String {
        let mut filter = String::from("<C:time-range");

        if let Some(start) = &self.start {
            filter.push_str(&format!(" start=\"{start}\""));
        }

        if let Some(end) = &self.end {
            filter.push_str(&format!(" end=\"{end}\""));
        }

        filter.push_str(" />");
        filter
    }
}

/// The UTC instant of midnight starting `day` in `zone`, as an iCalendar
/// UTC date-time.
fn midnight(day: NaiveDate, zone: &TimeZone) -> Result<String> {
    let date = Date::new(day.year() as i16, day.month() as i8, day.day() as i8)
        .with_context(|| format!("Cannot read the day {day}"))?;
    let instant = date
        .to_zoned_datetime(zone.clone())
        .with_context(|| format!("Cannot tell the midnight of {day}"))?
        .timestamp();
    Ok(instant.strftime("%Y%m%dT%H%M%SZ").to_string())
}

/// The instant a range bound names, its year whatever stands before the
/// month: the day opening year 0 starts in year -1 east of UTC.
fn instant(bound: &str) -> Result<DateTime<Utc>> {
    let unread = || format!("Cannot read the bound {bound}");
    let year = bound.len().checked_sub("MMDDTHHMMSSZ".len());
    let parts = year.and_then(|year| bound.split_at_checked(year));
    let (year, rest) = parts.with_context(unread)?;
    let year: i32 = year.parse().with_context(unread)?;
    let instant = NaiveDateTime::parse_from_str(&format!("{year:+} {rest}"), "%Y %m%dT%H%M%SZ")
        .with_context(unread)?;
    Ok(instant.and_utc())
}

#[cfg(test)]
mod tests {
    use crate::shared::item::*;

    #[test]
    fn a_day_range_maps_to_an_exclusive_upper_bound() {
        let from = NaiveDate::from_ymd_opt(2026, 8, 1).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 8, 31).unwrap();

        let range = CalendarTimeRange::from_days_in(Some(from), Some(to), &TimeZone::UTC)
            .unwrap()
            .unwrap();

        assert_eq!(range.start.as_deref(), Some("20260801T000000Z"));
        assert_eq!(range.end.as_deref(), Some("20260901T000000Z"));
    }

    /// CAL-1 and CAL-7: a day is a local one, so an evening west of UTC
    /// stays on its own day.
    #[test]
    fn a_day_range_spans_the_local_days() {
        let zone = TimeZone::get("America/New_York").unwrap();
        let day = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();

        let range = CalendarTimeRange::from_days_in(Some(day), Some(day), &zone)
            .unwrap()
            .unwrap();

        assert_eq!(range.start.as_deref(), Some("20261130T050000Z"));
        assert_eq!(range.end.as_deref(), Some("20261201T050000Z"));
    }

    #[test]
    fn an_absent_range_stays_absent_and_a_crossed_one_is_rejected() {
        assert!(CalendarTimeRange::from_days(None, None).unwrap().is_none());

        let from = NaiveDate::from_ymd_opt(2026, 8, 31).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 8, 1).unwrap();
        assert!(CalendarTimeRange::from_days(Some(from), Some(to)).is_err());
    }

    #[test]
    fn a_range_is_the_window_of_its_instants() {
        let range = CalendarTimeRange {
            start: Some("20261130T050000Z".into()),
            end: None,
        };

        let window = range.window().unwrap();
        let start = window.start.map(|start| start.to_rfc3339());
        assert_eq!(start.as_deref(), Some("2026-11-30T05:00:00+00:00"));
        assert!(window.end.is_none());
        assert_eq!(window.zone, None);

        let zone = TimeZone::get("Europe/Paris").unwrap();
        let first = NaiveDate::from_ymd_opt(0, 1, 1);
        let range = CalendarTimeRange::from_days_in(first, None, &zone);
        let start = range.unwrap().unwrap().window().unwrap().start;
        let start = start.map(|start| start.naive_utc().date());
        assert_eq!(start, NaiveDate::from_ymd_opt(-1, 12, 31));

        let unread = CalendarTimeRange {
            start: Some("tomorrow".into()),
            end: None,
        };
        assert!(unread.window().is_err());
    }

    #[cfg(feature = "caldav")]
    #[test]
    fn the_caldav_filter_omits_the_bounds_it_does_not_carry() {
        let both = CalendarTimeRange {
            start: Some("20260801T000000Z".into()),
            end: Some("20260901T000000Z".into()),
        };
        assert_eq!(
            both.to_caldav_filter(),
            "<C:time-range start=\"20260801T000000Z\" end=\"20260901T000000Z\" />"
        );

        let open = CalendarTimeRange {
            start: Some("20260801T000000Z".into()),
            end: None,
        };
        assert_eq!(
            open.to_caldav_filter(),
            "<C:time-range start=\"20260801T000000Z\" />"
        );
    }
}
