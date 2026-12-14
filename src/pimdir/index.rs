//! # Pimdir index
//!
//! The read-only query client of the store's search index (pimdir
//! SEARCH), behind `pimdir search` and `pimdir count`.

use std::fmt;

use anyhow::{Context, Result, bail};
use ariadne::{Config, Label, Report, ReportKind, Source};
use io_pimdir::{
    client::{
        reader::PimdirItem,
        search::{
            PimdirIndex, PimdirSearchClock, PimdirSearchHit, PimdirSearchMatched,
            PimdirSearchOptions,
        },
    },
    search::{
        coverage::{PimdirSearchCoverage, PimdirSearchTemporal, PimdirSearchUnread},
        plan::PimdirSearchCursor,
        query::{PimdirQuery, PimdirQueryError, PimdirQueryErrorCode, PimdirQueryKind},
    },
    summary::{PimdirSummary, calendar::PimdirTime},
};
use jiff::tz::TimeZone;
use log::warn;
use pimalaya_cli::{error::CodedError, listing::Listing, sanitize};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    error::{ErrorCode, ItemError, unreadable},
    pimdir::client::{PimdirClient, store_error},
    shared::{
        event::{Event, EventPerson},
        item::CalendarItem,
    },
};

impl PimdirClient {
    /// One page of the events `query` matches in the account.
    pub fn search_items(
        &self,
        query: PimdirQuery,
        calendar: Option<&str>,
        options: &PimdirSearchOptions,
    ) -> Result<PimdirCalendarPage> {
        let index = self.index()?;
        let answer = index
            .search(&self.scope(query, calendar), options)
            .map_err(|err| store_error(err, "Search the pimdir index"))?;

        let mut hits = Vec::new();
        let mut errors = Vec::new();

        for hit in answer.hits {
            let id = hit.seq.to_string();

            match self.calendar_hit(&index, hit, calendar) {
                Ok(hit) => hits.push(hit),
                Err(err) => errors.push(unreadable(Some(&id), err)),
            }
        }

        Ok(PimdirCalendarPage {
            hits,
            next: answer.next,
            errors,
            coverage: PimdirCalendarCoverage::from(&answer.coverage),
            zones: PimdirCalendarZones::of(&index, &options.clock, &answer.coverage)?,
        })
    }

    /// A hit as calendula lists it: the event the store holds under it,
    /// in the calendar `calendar` names when it holds one, else the first
    /// placement's; an error when the store cannot read it.
    fn calendar_hit(
        &self,
        index: &PimdirIndex,
        hit: PimdirSearchHit,
        calendar: Option<&str>,
    ) -> Result<PimdirCalendarHit> {
        let placement = hit
            .placements
            .iter()
            .find(|placement| Some(placement.collection.as_str()) == calendar)
            .or(hit.placements.first());
        let Some(calendar_id) = placement.map(|placement| placement.collection.clone()) else {
            bail!("Item `{}` has no calendar in the search index", hit.seq);
        };

        let read = || format!("Read item `{}`", hit.seq);
        let stored = index
            .reader()
            .get_item(&calendar_id, hit.seq)
            .map_err(|err| store_error(err, "Read the pimdir store"))
            .with_context(read)?;
        let object = stored.as_ref().and_then(|stored| stored.object.as_ref());
        let contents = match object {
            Some(hash) => self.blobs.get(hash).with_context(read)?.unwrap_or_default(),
            None => Vec::new(),
        };
        let item = CalendarItem {
            id: hit.seq.to_string(),
            calendar_id: calendar_id.clone(),
            etag: object.map(|hash| hash.0.clone()),
            contents,
            stand_in: None,
            windowed: None,
        };

        // NOTE: an item dropped since the refresh has no row, only a title.
        Ok(PimdirCalendarHit {
            event: event_hit(&item, stored.as_ref(), hit.title),
            matched: hit.matched.map(PimdirCalendarMatched::from),
            snippet: hit.snippet,
        })
    }

    /// How many events `query` matches in the account, its dates read
    /// against `clock`.
    pub fn count_items(
        &self,
        query: PimdirQuery,
        calendar: Option<&str>,
        clock: &PimdirSearchClock,
    ) -> Result<PimdirCalendarCount> {
        let index = self.index()?;
        let answer = index
            .count(&self.scope(query, calendar), clock)
            .map_err(|err| store_error(err, "Count in the pimdir index"))?;

        Ok(PimdirCalendarCount {
            count: answer.count,
            coverage: PimdirCalendarCoverage::from(&answer.coverage),
            zones: PimdirCalendarZones::of(&index, clock, &answer.coverage)?,
        })
    }

    /// Opens the store's search index read-only.
    fn index(&self) -> Result<PimdirIndex> {
        PimdirIndex::open_query(&self.root).map_err(|err| {
            store_error(
                err,
                format_args!("Open the pimdir search index of `{}`", self.root.display()),
            )
        })
    }

    /// `query` scoped to the account's events, of `calendar` when named.
    fn scope(&self, query: PimdirQuery, calendar: Option<&str>) -> PimdirQuery {
        query.scoped(
            Some(PimdirQueryKind::Event),
            self.account.as_deref(),
            calendar,
        )
    }
}

/// The clock of a search: now, in the zone the tables read times in
/// (`TZ`, then the system's), UTC when that zone has no IANA name.
pub fn search_clock() -> PimdirSearchClock {
    let zone = TimeZone::try_system()
        .ok()
        .and_then(|zone| zone.iana_name().map(ToOwned::to_owned));

    if zone.is_none() {
        warn!("cannot name the local time zone, reading search days in UTC; set TZ");
    }

    PimdirSearchClock { now: None, zone }
}

/// Parses the words of a query, joined by spaces (pimdir SEARCH §8.3),
/// a refusal coded `query-refused`.
pub fn parse_query(words: &[String], json: bool) -> Result<PimdirQuery> {
    let query = words.join(" ");

    PimdirQuery::parse(&query).map_err(|err| {
        let message = match json {
            true => refusal_line(&err),
            false => refusal_report(&query, &err),
        };
        CodedError::new(ErrorCode::QueryRefused, message).into()
    })
}

/// A refusal as one line, for JSON.
fn refusal_line(err: &PimdirQueryError) -> String {
    let mut line = format!(
        "Query refused, {} at {}..{}: {}",
        err.code.as_str(),
        err.start,
        err.end,
        err.message
    );

    if !err.expected.is_empty() {
        line.push_str(&format!("; expected {}", err.expected.join(", ")));
    }

    line
}

/// A refusal drawn over the query with ariadne, without colour.
fn refusal_report(query: &str, err: &PimdirQueryError) -> String {
    let name = "query";
    let config = Config::default().with_color(false);
    // NOTE: an empty span past the end is drawn on the last character.
    let end = err.end.max(err.start + 1);

    let mut report = Report::build(ReportKind::Error, (name, err.start..end))
        .with_config(config)
        .with_code(err.code.as_str())
        .with_message("Query refused")
        .with_label(Label::new((name, err.start..end)).with_message(&err.message));
    if !err.expected.is_empty() {
        report = report.with_note(format!("expected {}", err.expected.join(", ")));
    }
    if err.code == PimdirQueryErrorCode::UnknownField {
        report = report.with_help(format!("fields: {}", err.fields.join(", ")));
    }

    let mut buf = Vec::new();
    let _ = report.finish().write((name, Source::from(query)), &mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// One page of hits.
pub struct PimdirCalendarPage {
    /// The hits, in the order asked.
    pub hits: Vec<PimdirCalendarHit>,
    /// Where the next page starts, `None` on the last one.
    pub next: Option<PimdirSearchCursor>,
    /// The error of each hit the store could not read, in the order met.
    pub errors: Vec<ItemError>,
    /// What the answer could not see.
    pub coverage: PimdirCalendarCoverage,
    /// The zones, when a date term is read in another than the index's.
    pub zones: Option<PimdirCalendarZones>,
}

/// A count of hits.
pub struct PimdirCalendarCount {
    /// How many items the query matches.
    pub count: u64,
    /// What the count could not see.
    pub coverage: PimdirCalendarCoverage,
    /// The zones, when a date term is read in another than the index's.
    pub zones: Option<PimdirCalendarZones>,
}

/// The zones of an index reading floating times and dates in another zone
/// than the search reads the days of a date term in (pimdir SEARCH §7,
/// §8.1, §8.2).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PimdirCalendarZones {
    /// The zone the index reads floating times and dates in.
    pub index: String,
    /// The zone the search reads days in.
    pub search: String,
}

impl PimdirCalendarZones {
    /// The zones of `index` and `clock`, `None` unless `coverage` says
    /// they differ where a date term can reach a calendar item.
    fn of(
        index: &PimdirIndex,
        clock: &PimdirSearchClock,
        coverage: &PimdirSearchCoverage,
    ) -> Result<Option<Self>> {
        if !coverage.zone_differs {
            return Ok(None);
        }

        let index = index
            .floating_zone()
            .map_err(|err| store_error(err, "Read the zone of the pimdir index"))?;
        let search = clock.zone.clone().unwrap_or_else(|| String::from("UTC"));

        Ok(Some(Self { index, search }))
    }
}

/// The line under a count.
impl fmt::Display for PimdirCalendarZones {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "The index reads floating times and dates in {}, this search reads days in {}",
            sanitize::text(&self.index),
            sanitize::text(&self.search)
        )
    }
}

impl PimdirCalendarZones {
    /// Adds the `Zones:` field above the items of `listing`, which the
    /// listing sanitizes.
    pub fn note(&self, listing: &mut Listing) {
        let note = format!(
            "the index reads floating times and dates in {}, this search reads days in {}",
            self.index, self.search
        );
        listing.head("Zones", &note);
    }
}

/// An event the index matched.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PimdirCalendarHit {
    /// The event, projected as `event read` projects it.
    #[serde(flatten)]
    pub event: Event,
    /// What a text term matched, `null` when only field terms did.
    pub matched: Option<PimdirCalendarMatched>,
    /// A passage naming a query word, `null` without an indexed body.
    pub snippet: Option<String>,
}

/// What a text term matched (pimdir SEARCH §8.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PimdirCalendarMatched {
    /// The local body.
    Body,
    /// The summary of an item whose body is not local.
    Summary,
}

impl From<PimdirSearchMatched> for PimdirCalendarMatched {
    fn from(matched: PimdirSearchMatched) -> Self {
        match matched {
            PimdirSearchMatched::Body => Self::Body,
            PimdirSearchMatched::Summary => Self::Summary,
        }
    }
}

impl fmt::Display for PimdirCalendarMatched {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Body => "body",
            Self::Summary => "summary",
        })
    }
}

/// What an answer could not see (pimdir SEARCH §8.2).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PimdirCalendarCoverage {
    /// Whether every other field is at rest.
    pub complete: bool,
    /// Items in scope whose body is not local, matched on their summary
    /// alone, counted whatever the query reads.
    pub bodiless: u64,
    /// Items in scope whose body the indexer could not read, indexed from
    /// their summary, counted whatever the query reads.
    pub missing: u64,
    /// Items in scope whose body no parser accepted, indexed from their
    /// summary, counted whatever the query reads.
    pub unparseable: u64,
    /// Items in scope whose last change the index has not folded in.
    pub unindexed: u64,
    /// Changes the store drew since the index was refreshed, store-wide.
    pub behind: u64,
    /// The instant below which the store may lack items of the range.
    pub since: Option<String>,
    /// The instant from which it may lack them.
    pub until: Option<String>,
    /// Whether a first sync is still listing a calendar in scope.
    pub filling: bool,
    /// Whether the date range leaves the index's horizon.
    pub horizon_left: bool,
    /// Series in scope whose occurrences stop before the range's end.
    pub cut: u64,
    /// Whether a date term reads its days in another zone than the index
    /// read floating times and dates in, which leaves the answer complete.
    pub zone_differs: bool,
    /// The counts io-pimdir holds against the answer, those of a body a
    /// term of the query reads, which leave it incomplete.
    #[serde(skip)]
    pub counted: PimdirSearchUnread,
}

impl From<&PimdirSearchCoverage> for PimdirCalendarCoverage {
    fn from(coverage: &PimdirSearchCoverage) -> Self {
        let (since, until, filling) = match &coverage.temporal {
            PimdirSearchTemporal::Full => (None, None, false),
            PimdirSearchTemporal::Bounded {
                since,
                until,
                filling,
            } => (since.clone(), until.clone(), *filling),
        };

        // NOTE: scoped by `kind:event`, so the kinds are the calendar's.
        let unread = |count: fn(&PimdirSearchUnread) -> u64| -> u64 {
            coverage.local.kinds.values().map(count).sum()
        };

        Self {
            complete: coverage.is_complete(),
            bodiless: unread(|unread| unread.bodiless),
            missing: unread(|unread| unread.missing),
            unparseable: unread(|unread| unread.unparseable),
            unindexed: coverage.local.unindexed,
            behind: coverage.local.behind,
            since,
            until,
            filling,
            horizon_left: coverage.horizon_left,
            cut: coverage.cut,
            zone_differs: coverage.zone_differs,
            counted: coverage.unread_counted(),
        }
    }
}

/// The line under a count, empty when complete.
impl fmt::Display for PimdirCalendarCoverage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.summary() {
            Some(summary) => writeln!(f, "Incomplete: {summary}"),
            None => Ok(()),
        }
    }
}

impl PimdirCalendarCoverage {
    /// Adds the `Incomplete:` field above the items of `listing`, when the
    /// answer is not whole.
    pub fn note(&self, listing: &mut Listing) {
        if let Some(summary) = self.summary() {
            listing.header.push(("Incomplete", summary));
        }
    }

    /// What the answer could not see, `None` when it is complete.
    fn summary(&self) -> Option<String> {
        let day = |instant: &str| sanitize::text(instant.get(..10).unwrap_or(instant)).into_owned();
        let mut parts = Vec::new();

        // NOTE: a count no term of the query reads leaves it complete.
        if self.counted.bodiless > 0 {
            parts.push(format!(
                "{} item(s) have no local body and matched on their summary alone",
                self.counted.bodiless
            ));
        }
        if self.counted.missing > 0 {
            parts.push(format!(
                "{} item(s) have a body the index could not read and matched on their \
                 summary alone",
                self.counted.missing
            ));
        }
        if self.counted.unparseable > 0 {
            parts.push(format!(
                "{} item(s) have a body the index could not parse and matched on their \
                 summary alone",
                self.counted.unparseable
            ));
        }
        if let Some(since) = &self.since {
            parts.push(format!("items before {} are not synced", day(since)));
        }
        if let Some(until) = &self.until {
            parts.push(format!("items from {} on are not synced", day(until)));
        }
        if self.filling {
            parts.push(String::from("a first sync is still listing a calendar"));
        }
        if self.horizon_left {
            parts.push(String::from(
                "the dates reach outside the occurrences the index holds",
            ));
        }
        if self.cut > 0 {
            parts.push(format!(
                "{} series stop their occurrences before the range ends",
                self.cut
            ));
        }
        if self.unindexed > 0 {
            parts.push(format!(
                "{} item(s) changed since the index was refreshed",
                self.unindexed
            ));
        }
        if self.behind > 0 {
            parts.push(format!(
                "the index is {} change(s) behind the store, which the sync engine refreshes",
                self.behind
            ));
        }

        (!parts.is_empty()).then(|| parts.join("; "))
    }
}

/// The event a hit renders as: from its body, its summary or its title.
pub(crate) fn event_hit(item: &CalendarItem, stored: Option<&PimdirItem>, title: String) -> Event {
    let events = Event::project(item);
    let master = events
        .iter()
        .find(|event| event.recurrence_id.is_none())
        .or(events.first());
    if let Some(event) = master {
        return event.clone();
    }

    let Some(PimdirSummary::Event(summary)) = stored.and_then(|stored| stored.summary.as_ref())
    else {
        return Event {
            id: item.id.clone(),
            summary: (!title.is_empty()).then_some(title),
            ..Default::default()
        };
    };

    // NOTE: projected as a body, so the times resolve as a listing's do.
    let mut contents = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Pimalaya//calendula//EN\r\n\
         BEGIN:VEVENT\r\n",
    );
    if let Some(start) = &summary.dtstart {
        contents.push_str(&time_line("DTSTART", start, &start.value));
        if let Some(end) = &summary.dtend {
            contents.push_str(&time_line("DTEND", start, end));
        }
    }
    contents.push_str("END:VEVENT\r\nEND:VCALENDAR\r\n");

    let times = CalendarItem {
        contents: contents.into_bytes(),
        ..item.clone()
    };
    let event = Event::project(&times)
        .into_iter()
        .next()
        .unwrap_or_default();

    Event {
        id: item.id.clone(),
        etag: None,
        uid: summary.uid.clone(),
        summary: Some(summary.summary.clone()).filter(|summary| !summary.is_empty()),
        location: summary.location.clone(),
        recurring: summary.recurring.unwrap_or_default(),
        organizer: summary.organizer.as_ref().map(|organizer| EventPerson {
            email: organizer.address.clone(),
            name: organizer.name.clone(),
        }),
        ..event
    }
}

/// A time property `name` holding `value`, in the form of `start`.
fn time_line(name: &str, start: &PimdirTime, value: &str) -> String {
    if start.date {
        return format!("{name};VALUE=DATE:{value}\r\n");
    }

    match &start.tzid {
        Some(tzid) if !value.ends_with(['Z', 'z']) => {
            format!("{name};TZID=\"{}\":{value}\r\n", tzid.replace('"', ""))
        }
        _ => format!("{name}:{value}\r\n"),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, ops::Deref, path::Path, slice};

    use io_pimdir::{
        change::PimdirWriteOp,
        client::{
            PimdirStore,
            search::{
                PimdirIndex, PimdirIndexRefreshOptions, PimdirSearchClock, PimdirSearchOptions,
            },
        },
        collection::{PimdirCheckpoint, PimdirCollectionId, PimdirScope},
        placement::{
            PimdirBase, PimdirFlags, PimdirHandle, PimdirLevel, PimdirLinkId, PimdirPlacement,
            PimdirStatus,
        },
        search::{
            coverage::{PimdirSearchCoverage, PimdirSearchUnread},
            query::PimdirQuery,
        },
        summary::{
            PimdirSummary,
            calendar::{PimdirEventSummary, PimdirTime},
        },
    };
    use pimalaya_cli::error::code_of;
    use rusqlite::Connection;
    use serde_json::json;
    use tempfile::{TempDir, tempdir};

    use crate::{
        config::PimdirConfig,
        error::ErrorCode,
        pimdir::{
            backend::PimdirBackend,
            client::PimdirClient,
            index::{
                PimdirCalendarCoverage, PimdirCalendarMatched, PimdirCalendarPage,
                PimdirCalendarZones, parse_query,
            },
        },
        shared::{
            event::Event,
            item::{CalendarItemQuery, CalendarTimeRange},
        },
    };

    /// A temporary directory holding a pimdir store this process owns for as
    /// long as the directory lives.
    ///
    /// A store opened again after its last handle dropped takes its owner lock
    /// anew, and a child another test spawns holds the dropped lock until it
    /// executes, so that open finds the store owned. The handle held here keeps
    /// the lock in this process: every later open shares it.
    struct StoreDir {
        _owner: PimdirStore,
        dir: TempDir,
    }

    impl Deref for StoreDir {
        type Target = TempDir;

        fn deref(&self) -> &TempDir {
            &self.dir
        }
    }

    /// A fresh [`StoreDir`], its store created.
    fn store_dir() -> StoreDir {
        let dir = tempdir().unwrap();
        let owner = PimdirStore::open(dir.path()).unwrap();

        StoreDir { _owner: owner, dir }
    }

    /// Records the `caldav` source as syncing `collection` of the store at
    /// `root`, under `account` when given, as a complete sync round does.
    fn sync_from(root: &Path, account: Option<&str>, collection: &str) {
        let mut store = PimdirStore::open(root).unwrap();
        if let Some(account) = account {
            store = store.for_account(account);
        }
        store
            .for_source("caldav")
            .unwrap()
            .write(vec![
                PimdirWriteOp::OpenRound {
                    collection: PimdirCollectionId(collection.into()),
                    scope: PimdirScope::unbounded(),
                    band: false,
                },
                PimdirWriteOp::CloseRound {
                    collection: PimdirCollectionId(collection.into()),
                    coverage: PimdirScope::unbounded(),
                    checkpoint: Some(PimdirCheckpoint(b"0".to_vec())),
                },
            ])
            .unwrap();
    }

    /// 2026-11-06T00:00:00Z, the instant the test index is refreshed at.
    const NOW: i64 = 1_793_923_200;

    /// One component of `kind` carrying `lines`, alone in a calendar.
    fn body(kind: &str, uid: &str, lines: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\nBEGIN:{kind}\r\n\
             UID:{uid}@example.org\r\nDTSTAMP:20261001T080000Z\r\n{lines}END:{kind}\r\n\
             END:VCALENDAR\r\n"
        )
    }

    /// A weekly meeting begun on Monday 2019-01-07.
    fn standup() -> String {
        body(
            "VEVENT",
            "standup",
            "DTSTART:20190107T090000Z\r\nDTEND:20190107T091500Z\r\n\
             RRULE:FREQ=WEEKLY\r\nSUMMARY:Stand-up\r\n",
        )
    }

    /// An event at 00:30 UTC on 2026-11-07, naming a place and a guest.
    fn offsite() -> String {
        body(
            "VEVENT",
            "offsite",
            "DTSTART:20261107T003000Z\r\nDTEND:20261107T013000Z\r\nSUMMARY:Offsite\r\n\
             DESCRIPTION:Budget review for the quarter\r\nLOCATION:Lisbon\r\n\
             ORGANIZER:mailto:alice@example.org\r\n\
             ATTENDEE;PARTSTAT=ACCEPTED:mailto:carol@example.org\r\n",
        )
    }

    /// An indexed store of two calendars, `cal` and `work`, one item of
    /// the latter bodiless.
    fn indexed_store() -> (StoreDir, PimdirBackend) {
        let dir = store_dir();
        let store = PimdirStore::open(dir.path()).unwrap();
        store.ensure_collection("cal", "text/calendar").unwrap();
        store.ensure_collection("work", "text/calendar").unwrap();
        drop(store);
        for collection in ["cal", "work"] {
            sync_from(dir.path(), None, collection);
        }

        let mut backend = backend(dir.path(), None);
        let items = [
            ("cal", standup()),
            ("cal", offsite()),
            (
                "cal",
                body(
                    "VTODO",
                    "report",
                    "DUE:20261110T170000Z\r\nSUMMARY:Write the budget report\r\n\
                     STATUS:IN-PROCESS\r\nPRIORITY:1\r\nPERCENT-COMPLETE:40\r\n",
                ),
            ),
            (
                "cal",
                body(
                    "VTODO",
                    "plants",
                    "SUMMARY:Water the plants\r\nSTATUS:NEEDS-ACTION\r\nPRIORITY:9\r\n",
                ),
            ),
            (
                "cal",
                body(
                    "VJOURNAL",
                    "retro",
                    "DTSTART;VALUE=DATE:20261105\r\nSUMMARY:Retro notes\r\n\
                     DESCRIPTION:The budget slipped\r\n",
                ),
            ),
            (
                "work",
                body(
                    "VEVENT",
                    "planning",
                    "DTSTART:20261112T100000Z\r\nSUMMARY:Planning\r\n\
                     DESCRIPTION:Budget planning\r\n",
                ),
            ),
        ];
        for (calendar, item) in items {
            backend.create_item(calendar, item.into_bytes()).unwrap();
        }

        let mut owner = PimdirStore::open(dir.path())
            .unwrap()
            .for_source("caldav")
            .unwrap();
        assert_eq!(owner.drain().unwrap().applied, 6);
        owner
            .write(vec![PimdirWriteOp::UpsertPlacement(bodiless("work"))])
            .unwrap();
        drop(owner);
        refresh(dir.path());

        (dir, backend)
    }

    /// An event of `calendar` listed with its summary alone.
    fn bodiless(calendar: &str) -> PimdirPlacement {
        PimdirPlacement {
            collection: PimdirCollectionId(calendar.into()),
            handle: PimdirHandle("invoice.ics".into()),
            link_id: Some(PimdirLinkId("invoice@example.org".into())),
            object: None,
            level: PimdirLevel::Meta,
            summary: Some(PimdirSummary::Event(PimdirEventSummary {
                uid: Some("invoice@example.org".into()),
                summary: "Invoice review".into(),
                dtstart: Some(PimdirTime {
                    value: "20261120T140000Z".into(),
                    ..Default::default()
                }),
                dtend: Some("20261120T150000Z".into()),
                ..Default::default()
            })),
            sort_key: "2026-11-20T14:00:00Z".into(),
            flags: PimdirFlags::default(),
            status: PimdirStatus::Clean,
            conflict_revision: None,
            conflict_object: None,
            base: Some(PimdirBase {
                flags: PimdirFlags::default(),
                revision: None,
                object: None,
            }),
            origin: None,
            server_object_id: None,
        }
    }

    fn backend(dir: &Path, account: Option<&str>) -> PimdirBackend {
        PimdirBackend::new(PimdirConfig {
            root: dir.to_path_buf(),
            account: account.map(Into::into),
        })
        .unwrap()
    }

    /// Refreshes the index at [`NOW`], as the store's owner does.
    fn refresh(dir: &Path) {
        PimdirIndex::open(dir)
            .unwrap()
            .refresh(&PimdirIndexRefreshOptions {
                now: Some(NOW),
                ..Default::default()
            })
            .unwrap();
    }

    fn query(text: &str) -> PimdirQuery {
        parse_query(&[text.to_string()], true).unwrap()
    }

    fn page(client: &PimdirClient, text: &str, calendar: Option<&str>) -> PimdirCalendarPage {
        let options = PimdirSearchOptions::default();
        client
            .search_items(query(text), calendar, &options)
            .unwrap()
    }

    /// The summaries of the hits of `text`, sorted.
    fn summaries(client: &PimdirClient, text: &str, calendar: Option<&str>) -> Vec<String> {
        let hits = page(client, text, calendar).hits;
        let mut summaries: Vec<String> = hits.into_iter().filter_map(|h| h.event.summary).collect();
        summaries.sort();
        summaries
    }

    fn events(client: &PimdirClient, text: &str) -> Vec<String> {
        summaries(client, text, None)
    }

    /// A clock at [`NOW`] reading days in `zone`.
    fn clock(zone: &str) -> PimdirSearchClock {
        PimdirSearchClock {
            now: Some(NOW),
            zone: Some(zone.into()),
        }
    }

    /// The summaries of the events `text` matches, its days read in `zone`.
    fn events_in(client: &PimdirClient, text: &str, zone: &str) -> Vec<String> {
        let options = PimdirSearchOptions {
            clock: clock(zone),
            ..Default::default()
        };
        let page = client.search_items(query(text), None, &options).unwrap();

        let mut summaries: Vec<String> = page
            .hits
            .into_iter()
            .filter_map(|hit| hit.event.summary)
            .collect();
        summaries.sort();
        summaries
    }

    /// A store of `items` in `cal`, indexed at [`NOW`] reading floating
    /// times and dates in `zone`.
    fn zoned_store(zone: &str, items: &[String]) -> (StoreDir, PimdirBackend) {
        let dir = store_dir();
        PimdirStore::open(dir.path())
            .unwrap()
            .ensure_collection("cal", "text/calendar")
            .unwrap();
        sync_from(dir.path(), None, "cal");

        let mut backend = backend(dir.path(), None);
        for item in items {
            backend
                .create_item("cal", item.clone().into_bytes())
                .unwrap();
        }

        let mut owner = PimdirStore::open(dir.path())
            .unwrap()
            .for_source("caldav")
            .unwrap();
        owner.drain().unwrap();
        drop(owner);
        PimdirIndex::open(dir.path())
            .unwrap()
            .refresh(&PimdirIndexRefreshOptions {
                now: Some(NOW),
                floating_zone: zone.into(),
                ..Default::default()
            })
            .unwrap();

        (dir, backend)
    }

    /// `pimdir status` counts every item a listing walks, and those of
    /// them with a local body, an event listed with its summary alone
    /// counted and not downloaded.
    #[test]
    fn status_counts_what_a_listing_walks() {
        let (_dir, mut backend) = indexed_store();
        let status = backend.status().unwrap();

        for calendar in &status.calendars {
            let items = backend
                .list_items(&calendar.id, Default::default())
                .unwrap()
                .items;
            let local = items.iter().filter(|item| !item.contents.is_empty());
            assert_eq!(calendar.total, items.len(), "{}", calendar.id);
            assert_eq!(calendar.hydrated, local.count(), "{}", calendar.id);
        }

        let counts: Vec<_> = status
            .calendars
            .iter()
            .map(|calendar| (calendar.id.as_str(), calendar.total, calendar.hydrated))
            .collect();
        assert_eq!(counts, [("cal", 5, 5), ("work", 2, 1)]);
    }

    /// A hit whose body the store cannot read is an item error coded
    /// `event-unreadable`, the other hits listed, where the whole search
    /// failed.
    #[test]
    fn a_hit_the_store_cannot_read_is_an_item_error() {
        let (dir, backend) = indexed_store();
        let found = page(&backend.client, "budget", None);
        let offsite = found
            .hits
            .iter()
            .find(|hit| hit.event.summary.as_deref() == Some("Offsite"));
        let offsite = offsite.unwrap().event.clone();

        // NOTE: a summary column of the wrong type, which the store's
        // CHECKs refuse unless told to ignore them, fails the item's read
        // alone, the index answering from its own tables.
        let conn = Connection::open(dir.path().join("pimdir.db")).unwrap();
        conn.execute_batch("PRAGMA ignore_check_constraints = ON")
            .unwrap();
        let seq: i64 = offsite.id.parse().unwrap();
        let sql = "UPDATE summary SET recurring = 'x' \
                   WHERE item = (SELECT id FROM items WHERE seq = ?1)";
        assert_eq!(conn.execute(sql, [seq]).unwrap(), 1);
        drop(conn);

        let found = page(&backend.client, "budget", None);
        let summaries: Vec<&str> = found
            .hits
            .iter()
            .filter_map(|hit| hit.event.summary.as_deref())
            .collect();
        assert_eq!(summaries, ["Planning"]);

        let [error] = found.errors.as_slice() else {
            panic!("{:?}", found.errors);
        };
        assert_eq!(error.id.as_deref(), Some(offsite.id.as_str()));
        assert_eq!(error.code, Some(ErrorCode::EventUnreadable));
        assert_eq!(error.error, format!("Read item `{}`", offsite.id));
    }

    #[test]
    fn a_word_of_a_description_is_found_with_its_snippet() {
        let (_dir, backend) = indexed_store();

        let hits = page(&backend.client, "quarter", None).hits;
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert_eq!(hit.event.summary.as_deref(), Some("Offsite"));
        assert_eq!(hit.event.location.as_deref(), Some("Lisbon"));
        assert_eq!(hit.event.calendar_id, "cal");
        assert_eq!(hit.matched, Some(PimdirCalendarMatched::Body));
        assert!(
            hit.snippet.as_deref().unwrap().contains("quarter"),
            "{hit:?}"
        );
        assert_eq!(hit.event.start.as_deref(), Some("2026-11-07T00:30:00Z"));
        let read = backend
            .client
            .reader
            .get_item("cal", hit.event.id.parse().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(read.link_id.0, "offsite@example.org");

        assert_eq!(events(&backend.client, "location:lisbon"), ["Offsite"]);
        assert_eq!(
            events(&backend.client, "attendee:carol@example.org"),
            ["Offsite"]
        );
        assert_eq!(
            events(&backend.client, "organizer:alice@example.org"),
            ["Offsite"]
        );
    }

    #[test]
    fn a_weekly_series_begun_years_ago_is_found_on_a_later_week() {
        let (_dir, backend) = indexed_store();

        assert_eq!(events(&backend.client, "date:2026-11-09"), ["Stand-up"]);
        assert_eq!(events(&backend.client, "date:2026-11-16"), ["Stand-up"]);
        assert!(events(&backend.client, "date:2026-11-10").is_empty());
    }

    #[test]
    fn a_day_is_the_local_day() {
        let late = body(
            "VEVENT",
            "late",
            "DTSTART;TZID=Europe/Paris:20261107T003000\r\n\
             DTEND;TZID=Europe/Paris:20261107T013000\r\nSUMMARY:Late call\r\n",
        );
        let (_dir, backend) = zoned_store("Europe/Paris", &[late]);
        let client = &backend.client;

        assert_eq!(
            events_in(client, "date:2026-11-07", "Europe/Paris"),
            ["Late call"]
        );
        assert!(events_in(client, "date:2026-11-06", "Europe/Paris").is_empty());

        let count = client
            .count_items(query("date:2026-11-07"), None, &clock("Europe/Paris"))
            .unwrap();
        assert_eq!(count.count, 1);
        assert_eq!(count.zones, None);
    }

    #[test]
    fn an_all_day_event_stays_on_its_day() {
        let holiday = body(
            "VEVENT",
            "holiday",
            "DTSTART;VALUE=DATE:20261107\r\nDTEND;VALUE=DATE:20261108\r\n\
             SUMMARY:Holiday\r\n",
        );

        for zone in ["Europe/Paris", "America/New_York"] {
            let (_dir, backend) = zoned_store(zone, slice::from_ref(&holiday));
            let client = &backend.client;

            assert_eq!(events_in(client, "date:2026-11-07", zone), ["Holiday"]);
            assert!(
                events_in(client, "date:2026-11-06", zone).is_empty(),
                "{zone}"
            );
            assert!(
                events_in(client, "date:2026-11-08", zone).is_empty(),
                "{zone}"
            );
        }
    }

    /// The zones are named where a date term reads days in another zone
    /// than the index's (pimdir SEARCH §8.2), which leaves the answer as
    /// complete as it was; a query of no date term reads no day.
    #[test]
    fn an_index_read_in_another_zone_is_named() {
        let (_dir, backend) = indexed_store();
        let client = &backend.client;
        let zones = |text: &str, clock: PimdirSearchClock| {
            let options = PimdirSearchOptions {
                clock: clock.clone(),
                ..Default::default()
            };
            let page = client.search_items(query(text), None, &options).unwrap();
            let count = client.count_items(query(text), None, &clock).unwrap();
            assert_eq!(page.zones, count.zones);
            assert_eq!(page.coverage.zone_differs, page.zones.is_some());
            assert_eq!(count.coverage.zone_differs, count.zones.is_some());
            page.zones
        };

        let dated = "budget date:2026-11";
        let paris = zones(dated, clock("Europe/Paris")).unwrap();
        assert_eq!(
            paris,
            PimdirCalendarZones {
                index: "UTC".into(),
                search: "Europe/Paris".into(),
            }
        );
        assert_eq!(
            paris.to_string(),
            "The index reads floating times and dates in UTC, this search reads days in \
             Europe/Paris\n"
        );

        assert_eq!(zones(dated, clock("UTC")), None);
        assert_eq!(zones(dated, PimdirSearchClock::default()), None);
        assert_eq!(zones("budget", clock("Europe/Paris")), None);
    }

    /// The store holds a to-do and a journal entry naming the budget too.
    #[test]
    fn a_search_reads_events_alone() {
        let (_dir, backend) = indexed_store();

        assert_eq!(events(&backend.client, "budget"), ["Offsite", "Planning"]);
        assert!(events(&backend.client, "status:in-process").is_empty());

        let count = backend
            .client
            .count_items(query("budget"), None, &PimdirSearchClock::default())
            .unwrap();
        assert_eq!(count.count, 2);
    }

    #[test]
    fn a_bodiless_event_matches_on_its_summary() {
        let (_dir, backend) = indexed_store();

        let invoice = page(&backend.client, "invoice", None);
        let hits = &invoice.hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].matched, Some(PimdirCalendarMatched::Summary));
        assert_eq!(hits[0].event.calendar_id, "work");
        assert_eq!(hits[0].event.summary.as_deref(), Some("Invoice review"));
        assert_eq!(hits[0].event.uid.as_deref(), Some("invoice@example.org"));
        assert_eq!(hits[0].event.start.as_deref(), Some("2026-11-20T14:00:00Z"));
        assert_eq!(hits[0].event.end.as_deref(), Some("2026-11-20T15:00:00Z"));
        assert_eq!(invoice.coverage.bodiless, 1);
        assert!(!invoice.coverage.complete);
        assert!(
            invoice
                .coverage
                .to_string()
                .contains("1 item(s) have no local body"),
            "{}",
            invoice.coverage
        );
    }

    /// CAL-15 (TRI-2): an event whose body is not local yet lists from
    /// its summary, as a search renders it, in a listing and a window.
    #[test]
    fn a_bodiless_event_lists_from_its_summary() {
        let (_dir, mut backend) = indexed_store();
        let range = CalendarTimeRange {
            start: Some("20261120T000000Z".into()),
            end: Some("20261121T000000Z".into()),
        };

        for range in [None, Some(&range)] {
            let query = CalendarItemQuery {
                range,
                ..Default::default()
            };
            let listed = backend.list_items("work", query).unwrap();
            let mut errors = Vec::new();
            let (events, _) = Event::read_all(&listed.items, &mut errors, |item| {
                Event::try_occurrences(item, range)
            });

            let invoice = events
                .iter()
                .find(|event| event.uid.as_deref() == Some("invoice@example.org"))
                .unwrap_or_else(|| panic!("{events:?}"));
            assert_eq!(invoice.summary.as_deref(), Some("Invoice review"));
            assert_eq!(invoice.start.as_deref(), Some("2026-11-20T14:00:00Z"));
            assert!(errors.is_empty(), "{errors:?}");
        }
    }

    #[test]
    fn a_calendar_narrows_the_hits_and_the_coverage() {
        let (_dir, backend) = indexed_store();
        let client = &backend.client;

        assert_eq!(summaries(client, "budget", Some("work")), ["Planning"]);
        assert_eq!(summaries(client, "budget", Some("cal")), ["Offsite"]);

        let all = page(client, "budget", None).coverage;
        let cal = page(client, "budget", Some("cal")).coverage;
        assert_eq!(all.bodiless, 1);
        assert_eq!(cal.bodiless, 0);
        assert!(cal.complete, "{cal:?}");
        assert_eq!(cal.to_string(), "");

        // NOTE: a group that is a conjunct is read through, under the
        // scope calendula adds (pimdir SEARCH §8.2).
        for grouped in ["(collection:cal) budget", "(collection:cal budget)"] {
            assert_eq!(summaries(client, grouped, None), ["Offsite"], "{grouped}");
            assert_eq!(page(client, grouped, None).coverage, cal, "{grouped}");
        }
    }

    /// The event listed without its body leaves an answer incomplete only
    /// while a term reads a calendar body, which a date term does and an
    /// address does not (pimdir SEARCH §8.2).
    #[test]
    fn a_bodiless_event_counts_against_a_term_reading_its_body_alone() {
        let (_dir, backend) = indexed_store();
        let client = &backend.client;

        for text in ["date:2026-11", "budget"] {
            let read = page(client, text, None).coverage;
            assert_eq!(read.bodiless, 1, "{text}");
            assert!(!read.complete, "{text}");
            assert!(
                read.to_string().contains("1 item(s) have no local body"),
                "{text}: {read}"
            );
        }

        let unread = page(client, "organizer:alice@example.org", None).coverage;
        assert_eq!(unread.bodiless, 1);
        assert!(unread.complete, "{unread:?}");
        assert_eq!(unread.to_string(), "");

        let count = client
            .count_items(
                query("organizer:alice@example.org"),
                None,
                &PimdirSearchClock::default(),
            )
            .unwrap();
        assert_eq!(count.coverage, unread);
    }

    #[test]
    fn a_range_outside_the_horizon_is_reported() {
        let (_dir, backend) = indexed_store();

        let past = page(&backend.client, "date:2030", None).coverage;
        assert!(past.horizon_left);
        assert!(!past.complete);
        assert!(
            past.to_string().contains("outside the occurrences"),
            "{past}"
        );

        let within = page(&backend.client, "date:2026-11-09", Some("cal")).coverage;
        assert!(!within.horizon_left);
    }

    #[test]
    fn a_queued_event_is_not_found_until_drained_and_refreshed() {
        let (dir, mut backend) = indexed_store();
        let zeppelin = body(
            "VEVENT",
            "zeppelin",
            "DTSTART:20261201T100000Z\r\nSUMMARY:Zeppelin ride\r\n",
        );
        backend.create_item("cal", zeppelin.into_bytes()).unwrap();

        let queued = page(&backend.client, "zeppelin", None);
        assert!(
            events(&backend.client, "zeppelin").is_empty(),
            "a queued add is listed"
        );
        assert_eq!(queued.coverage.behind, 0);

        let mut owner = PimdirStore::open(dir.path())
            .unwrap()
            .for_source("caldav")
            .unwrap();
        assert_eq!(owner.drain().unwrap().applied, 1);
        drop(owner);
        let drained = page(&backend.client, "zeppelin", None);
        assert!(
            events(&backend.client, "zeppelin").is_empty(),
            "an unindexed add is listed"
        );
        assert!(drained.coverage.behind > 0);
        assert!(!drained.coverage.complete);
        assert!(
            drained.coverage.to_string().contains("behind the store"),
            "{}",
            drained.coverage
        );

        refresh(dir.path());
        assert_eq!(events(&backend.client, "zeppelin"), ["Zeppelin ride"]);
    }

    #[test]
    fn a_search_reads_the_configured_account_alone() {
        let dir = store_dir();
        for account in ["work", "home"] {
            PimdirStore::open(dir.path())
                .unwrap()
                .for_account(account)
                .ensure_collection(format!("{account}/cal"), "text/calendar")
                .unwrap();
            sync_from(dir.path(), Some(account), &format!("{account}/cal"));
        }
        let (mut work, mut home) = (
            backend(dir.path(), Some("work")),
            backend(dir.path(), Some("home")),
        );
        let lunch = |uid| {
            body(
                "VEVENT",
                uid,
                "DTSTART:20261110T120000Z\r\nSUMMARY:Lunch\r\n",
            )
        };
        work.create_item("work/cal", lunch("w").into_bytes())
            .unwrap();
        home.create_item("home/cal", lunch("h").into_bytes())
            .unwrap();
        let mut owner = PimdirStore::open(dir.path())
            .unwrap()
            .for_source("caldav")
            .unwrap();
        assert_eq!(owner.drain().unwrap().applied, 2);
        drop(owner);
        refresh(dir.path());

        for (backend, calendar) in [(&work, "work/cal"), (&home, "home/cal")] {
            let hits = page(&backend.client, "lunch", None).hits;
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].event.calendar_id, calendar);
        }
    }

    #[test]
    fn a_refused_query_names_its_code_in_both_renderings() {
        let long = "a".repeat(1025);
        let cases = [
            ("()", "empty-query"),
            ("frm:alice", "unknown-field"),
            ("status:done", "invalid-value"),
            ("date:2026-13-45", "invalid-date"),
            ("\"hello", "unterminated-phrase"),
            ("(hello", "unbalanced-parenthesis"),
            ("hello and", "dangling-operator"),
            ("he*llo", "invalid-wildcard"),
            (long.as_str(), "limit-exceeded"),
        ];

        for (text, code) in cases {
            for json in [true, false] {
                let err = parse_query(&[text.to_string()], json).err().unwrap();
                assert_eq!(code_of(&err), Some(ErrorCode::QueryRefused), "{text}");
                let shown = err.to_string();
                assert!(shown.contains(code), "{text}: {shown}");
                assert_eq!(shown.lines().count() == 1, json, "{shown}");
            }
        }

        let err = parse_query(&[String::from("frm:alice")], true)
            .err()
            .unwrap();
        assert!(
            err.to_string()
                .starts_with("Query refused, unknown-field at 0..4"),
            "{err}"
        );
        let drawn = parse_query(&[String::from("frm:alice")], false)
            .err()
            .unwrap()
            .to_string();
        // NOTE: a terminal stdout (a Nix builder's pty) colours the drawing.
        let drawn = strip_ansi(&drawn);
        assert!(drawn.contains("frm:alice"), "{drawn}");
        assert!(drawn.contains("fields: "), "{drawn}");
    }

    /// `text` without its ANSI escape sequences.
    fn strip_ansi(text: &str) -> String {
        let mut plain = String::with_capacity(text.len());
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c != '\x1b' {
                plain.push(c);
                continue;
            }
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        }
        plain
    }

    #[test]
    fn a_missing_or_outdated_index_says_to_run_the_sync_engine() {
        let (dir, backend) = indexed_store();
        let assert_coded = |code| {
            let options = PimdirSearchOptions::default();
            let err = backend
                .client
                .search_items(query("budget"), None, &options)
                .err()
                .unwrap();
            assert_eq!(code_of(&err), Some(code), "{err:#}");
            let count = backend
                .client
                .count_items(query("budget"), None, &PimdirSearchClock::default())
                .err()
                .unwrap();
            assert_eq!(code_of(&count), Some(code), "{count:#}");
            let err = format!("{err:#}");
            assert!(err.contains("sync engine"), "{err}");
            assert!(!err.contains("delete"), "{err}");
            err
        };
        let index = dir.path().join("index.db");

        // NOTE: another store's index reads as outdated.
        let (other, _) = indexed_store();
        fs::copy(other.path().join("index.db"), &index).unwrap();
        assert_coded(ErrorCode::IndexOutdated);

        refresh(dir.path());
        let db = Connection::open(&index).unwrap();
        db.execute_batch(
            "PRAGMA ignore_check_constraints = ON;
             UPDATE index_meta SET format_version = 'search-draft-08';",
        )
        .unwrap();
        drop(db);
        let err = assert_coded(ErrorCode::IndexVersion);
        assert!(err.contains("search-draft-08"), "{err}");

        for name in ["index.db", "index.db-wal", "index.db-shm"] {
            let _ = fs::remove_file(dir.path().join(name));
        }
        assert_coded(ErrorCode::IndexMissing);
        assert!(!index.exists(), "the index was built");
    }

    #[test]
    fn a_complete_answer_prints_no_coverage_line() {
        let coverage = PimdirCalendarCoverage::from(&PimdirSearchCoverage::default());

        assert!(coverage.complete);
        assert_eq!(coverage.to_string(), "");
    }

    #[test]
    fn the_lines_under_a_table_defuse_what_the_store_holds() {
        let zones = PimdirCalendarZones {
            index: "UTC\x1b[2J".into(),
            search: "Europe/Paris".into(),
        };
        let line = zones.to_string();
        assert!(line.contains("in UTC\u{fffd}[2J, this"), "{line:?}");

        let coverage = PimdirCalendarCoverage {
            since: Some("\x1b]0;x\x07".into()),
            until: Some("2026\u{202e}".into()),
            ..Default::default()
        };
        let line = coverage.to_string();
        assert!(line.contains("before \u{fffd}]0;x\u{fffd} are"), "{line:?}");
        assert!(line.contains("from 2026\u{fffd} on"), "{line:?}");
    }

    #[test]
    fn coverage_renders_as_camel_case_json_and_one_line() {
        let coverage = PimdirCalendarCoverage {
            complete: false,
            bodiless: 2,
            missing: 5,
            unparseable: 6,
            unindexed: 1,
            behind: 3,
            since: Some("2026-05-15T00:00:00Z".into()),
            until: None,
            filling: true,
            horizon_left: true,
            cut: 4,
            zone_differs: true,
            counted: PimdirSearchUnread {
                bodiless: 2,
                missing: 5,
                unparseable: 6,
                encrypted: 0,
            },
        };

        assert_eq!(
            serde_json::to_value(&coverage).unwrap(),
            json!({
                "complete": false,
                "bodiless": 2,
                "missing": 5,
                "unparseable": 6,
                "unindexed": 1,
                "behind": 3,
                "since": "2026-05-15T00:00:00Z",
                "until": null,
                "filling": true,
                "horizonLeft": true,
                "cut": 4,
                "zoneDiffers": true,
            })
        );
        let line = coverage.to_string();
        assert_eq!(line.lines().count(), 1, "{line}");
        for part in [
            "2 item(s) have no local body",
            "5 item(s) have a body the index could not read",
            "6 item(s) have a body the index could not parse",
            "items before 2026-05-15 are not synced",
            "a first sync is still listing a calendar",
            "the dates reach outside the occurrences the index holds",
            "4 series stop their occurrences before the range ends",
            "1 item(s) changed since the index was refreshed",
            "the index is 3 change(s) behind the store",
        ] {
            assert!(line.contains(part), "{line}");
        }
    }

    /// A body the index could not read or parse is always counted, and
    /// leaves the answer incomplete, its line said, only while a term of
    /// the query reads a calendar body (pimdir SEARCH §8.2).
    #[test]
    fn an_unread_body_counts_against_a_query_reading_it_alone() {
        let kind = String::from("text/calendar");
        let mut answer = PimdirSearchCoverage::default();
        answer.local.kinds.insert(
            kind.clone(),
            PimdirSearchUnread {
                missing: 1,
                unparseable: 2,
                ..Default::default()
            },
        );

        let unread = PimdirCalendarCoverage::from(&answer);
        assert_eq!((unread.missing, unread.unparseable), (1, 2));
        assert!(unread.complete);
        assert_eq!(unread.to_string(), "");

        answer.local.reads.kinds.insert(kind);

        let read = PimdirCalendarCoverage::from(&answer);
        assert_eq!((read.missing, read.unparseable), (1, 2));
        assert!(!read.complete);
        let line = read.to_string();
        assert!(line.starts_with("Incomplete: "), "{line}");
        assert!(line.contains("1 item(s) have a body the index could not read"));
        assert!(line.contains("2 item(s) have a body the index could not parse"));
    }

    /// An item holding no body is always counted, and leaves the answer
    /// incomplete, its line said, only while io-pimdir counts it against
    /// the query: under a term reading its body or, a message, under
    /// `has:attachment` (pimdir SEARCH §8.2).
    #[test]
    fn a_body_not_held_counts_against_a_query_reading_it_alone() {
        let held = |kind: &str| {
            let mut answer = PimdirSearchCoverage::default();
            let unread = PimdirSearchUnread {
                bodiless: 1,
                ..Default::default()
            };
            answer.local.kinds.insert(kind.into(), unread);
            answer
        };
        let line = "Incomplete: 1 item(s) have no local body and matched on their summary alone\n";

        let mut answer = held("text/calendar");
        let unread = PimdirCalendarCoverage::from(&answer);
        assert_eq!(unread.bodiless, 1);
        assert!(unread.complete);
        assert_eq!(unread.to_string(), "");

        answer.local.reads.kinds.insert("text/calendar".into());
        let read = PimdirCalendarCoverage::from(&answer);
        assert_eq!(read.bodiless, 1);
        assert!(!read.complete);
        assert_eq!(read.to_string(), line);

        let mut answer = held("message/rfc822");
        answer.local.reads.mark = true;
        let marked = PimdirCalendarCoverage::from(&answer);
        assert!(!marked.complete);
        assert_eq!(marked.to_string(), line);
    }

    /// A zone that differs is reported and leaves the answer complete; an
    /// index behind the store does not (pimdir SEARCH §8.2).
    #[test]
    fn a_differing_zone_leaves_the_answer_complete_and_a_lag_does_not() {
        let mut answer = PimdirSearchCoverage {
            zone_differs: true,
            ..Default::default()
        };

        let zoned = PimdirCalendarCoverage::from(&answer);
        assert!(zoned.zone_differs);
        assert!(zoned.complete);
        assert_eq!(zoned.to_string(), "");

        answer.local.behind = 1;
        assert!(!PimdirCalendarCoverage::from(&answer).complete);
    }
}
