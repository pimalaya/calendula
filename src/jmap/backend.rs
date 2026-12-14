//! # JMAP backend
//!
//! The JMAP for Calendars adapter (draft-ietf-jmap-calendars) of the
//! shared cross-protocol client. A calendar is a JMAP Calendar, its name,
//! description and colour mapped both ways, and an item one CalendarEvent,
//! keyed by its id verbatim, converted through [`project`].
//!
//! A recurring event carries its overrides in itself, so a series is one
//! item with nothing to fold. A range reaches the server as the `after`
//! and `before` of `CalendarEvent/query`, recurrences unexpanded, and a
//! page as its `position` and `limit`.
//!
//! JMAP keeps no per-event entity tag, so `--if-match` is compared with
//! the hash of the event read just before the write. Each read checks the
//! event's `calendarIds`, so a read, an update or a delete acts only on an
//! event the named calendar holds.
//!
//! A create or an update the server refuses for ical-rs's `iCalendar`
//! member alone goes again once without it, with a warning naming what
//! the member kept.

use std::collections::BTreeMap;

use anyhow::{Error, Result, anyhow};
use ical::component::IcalComponentKind;
use io_jmap::{
    calendars::{
        JMAP_CALENDARS_CAPABILITY,
        calendar::{
            JmapCalendar,
            get::JmapCalendarGetOptions,
            set::{JmapCalendarCreate, JmapCalendarSetArgs, JmapCalendarUpdate},
        },
        calendar_event::{
            JmapCalendarEvent,
            get::JmapCalendarEventGetOptions,
            query::{
                JmapCalendarEventFilter, JmapCalendarEventQueryOptions,
                JmapCalendarEventSortComparator, JmapCalendarEventSortProperty,
            },
            set::{
                JmapCalendarEventSetArgs, JmapCalendarEventSetItemError, JmapCalendarEventSetOutput,
            },
        },
    },
    client::JmapRun,
    rfc8620::session::JmapSession,
};
use jiff::civil::DateTime;
use log::warn;
use pimalaya_cli::error::{CodedError, with_code};
use pimalaya_config::secret::SecretResolver;

use crate::{
    config::JmapConfig,
    error::{self, ErrorCode},
    jmap::{
        client::{JmapClient, connect},
        error::{JmapSetError, set_error},
        project,
    },
    shared::{
        calendar::{Calendar, CalendarDiff},
        item::{CalendarItem, CalendarItemList, CalendarItemQuery, CalendarTimeRange},
    },
};

/// The client id a create names its one event by.
const CREATE_ID: &str = "c0";

/// The shared-API glue over a JMAP client with an open session.
pub struct JmapBackend {
    client: JmapClient,
}

impl JmapBackend {
    /// Connects and opens the session, refused when it serves no
    /// calendars.
    pub fn new(config: JmapConfig, resolver: &mut SecretResolver) -> Result<Self> {
        Ok(Self {
            client: connect(config, resolver)?,
        })
    }

    /// Lists the account's calendars.
    pub fn list_calendars(&mut self) -> Result<Vec<Calendar>> {
        let out = self
            .client
            .app
            .jmap_calendar_get(&mut self.client.state, Default::default())?;
        Ok(out.calendars.into_iter().map(calendar_from).collect())
    }

    /// Creates a calendar, the server minting its id, which is returned;
    /// refused before any request when the account may not create one.
    pub fn create_calendar(
        &mut self,
        id: Option<&str>,
        name: &str,
        description: Option<&str>,
        color: Option<&str>,
    ) -> Result<String> {
        let session = self.client.state.session.as_deref();

        if session.and_then(may_create_calendar) == Some(false) {
            let message = "The JMAP account may not create calendars (`mayCreateCalendar`)";
            return Err(CodedError::new(ErrorCode::PermissionDenied, message).into());
        }

        let args = calendar_create_args(name, description, color);
        let mut out = self
            .client
            .app
            .jmap_calendar_set(&mut self.client.state, args)?;

        if let Some(err) = out.not_created.remove(CREATE_ID) {
            return Err(set_error("JMAP Calendar create rejected", &err));
        }

        let created = out
            .created
            .remove(CREATE_ID)
            .and_then(|created| created.id)
            .ok_or_else(|| anyhow!("JMAP Calendar/set answered no id for the calendar created"))?;

        if let Some(id) = id.filter(|id| *id != created) {
            warn!("the JMAP server assigned the calendar id `{created}`, not `{id}`");
        }

        Ok(created)
    }

    /// Applies `patch` to the calendar `id`, a cleared field sent as
    /// `null`.
    pub fn update_calendar(&mut self, id: &str, patch: CalendarDiff) -> Result<()> {
        let Some(args) = calendar_update_args(id, patch) else {
            return Ok(());
        };

        let mut out = self
            .client
            .app
            .jmap_calendar_set(&mut self.client.state, args)?;

        match out.not_updated.remove(id) {
            Some(err) => Err(set_error("JMAP Calendar update rejected", &err)),
            None => Ok(()),
        }
    }

    /// Deletes the calendar `id` with every event it holds
    /// (`onDestroyRemoveEvents`).
    pub fn delete_calendar(&mut self, id: &str) -> Result<()> {
        let args = calendar_destroy_args(id);
        let mut out = self
            .client
            .app
            .jmap_calendar_set(&mut self.client.state, args)?;

        match out.not_destroyed.remove(id) {
            Some(err) => Err(set_error("JMAP Calendar destroy rejected", &err)),
            None => Ok(()),
        }
    }

    /// Lists the window `query` names of the events of `calendar_id`, one
    /// item per event, a series with its overrides.
    ///
    /// A to-do or a journal listing is answered empty without a round
    /// trip. A query that fails or finds nothing is checked against the
    /// calendars, so an unknown calendar fails `calendar-not-found`
    /// rather than reads as empty.
    pub fn list_items(
        &mut self,
        calendar_id: &str,
        query: CalendarItemQuery<'_>,
    ) -> Result<CalendarItemList> {
        if !lists_kind(query.kind) {
            return Ok(CalendarItemList::default());
        }

        let filter = filter(calendar_id, query.range)?;

        let events = match self.query(filter, query.skip, query.take) {
            Ok(events) if !events.is_empty() => events,
            queried => empty_listing(self.holds_calendar(calendar_id)?, queried, calendar_id)?,
        };

        let mut items = Vec::new();
        let mut errors = Vec::new();

        for event in events {
            match project::to_item(calendar_id, &event) {
                Ok(item) => items.push(item),
                Err(err) => {
                    let err = err.context("Cannot convert the JMAP event to iCalendar");
                    errors.push(error::unreadable(event.id.as_deref(), err));
                }
            }
        }

        Ok(CalendarItemList {
            items,
            errors,
            places: None,
        })
    }

    /// The events `filter` matches, the `take` after the first `skip`, in
    /// start order, pages followed while the server answers fewer than
    /// asked.
    fn query(
        &mut self,
        filter: JmapCalendarEventFilter,
        skip: usize,
        take: Option<usize>,
    ) -> Result<Vec<JmapCalendarEvent>> {
        let mut events = Vec::new();

        loop {
            let limit = take.map(|take| take.saturating_sub(events.len()));
            if limit == Some(0) {
                break;
            }

            let position = skip.saturating_add(events.len());
            let opts = query_options(&filter, position, limit);
            let out = self
                .client
                .app
                .jmap_calendar_event_query(&mut self.client.state, opts)?;
            let answered = out.events.len() + out.not_found.len();
            events.extend(out.events);

            if !query_more(position, answered, out.total) {
                break;
            }
        }

        Ok(events)
    }

    /// Whether the account holds the calendar `id`.
    fn holds_calendar(&mut self, id: &str) -> Result<bool> {
        let opts = JmapCalendarGetOptions {
            ids: Some(vec![id.to_owned()]),
            ..Default::default()
        };
        let out = self
            .client
            .app
            .jmap_calendar_get(&mut self.client.state, opts)?;

        Ok(out
            .calendars
            .iter()
            .any(|calendar| calendar.id.as_deref() == Some(id)))
    }

    /// Reads the event `item_id` of `calendar_id`.
    pub fn get_item(&mut self, calendar_id: &str, item_id: &str) -> Result<CalendarItem> {
        let event = self
            .held(calendar_id, item_id, None)
            .map_err(|err| error::read_failed(err, item_id, calendar_id))?;

        project::to_item(calendar_id, &event)
            .map_err(|err| error::read_failed(err, item_id, calendar_id))
    }

    /// The event `item_id`, its `properties` alone when given, failing
    /// `event-not-found` unless the calendar `calendar_id` holds it per its
    /// `calendarIds`.
    fn held(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        properties: Option<Vec<String>>,
    ) -> Result<JmapCalendarEvent> {
        let opts = JmapCalendarEventGetOptions {
            ids: Some(vec![item_id.to_owned()]),
            properties,
            ..Default::default()
        };
        let out = self
            .client
            .app
            .jmap_calendar_event_get(&mut self.client.state, opts)?;

        held_in(out.events, calendar_id, item_id)
    }

    /// Creates an event in `calendar_id` from an iCalendar document,
    /// returning the id the server minted.
    pub fn create_item(&mut self, calendar_id: &str, contents: Vec<u8>) -> Result<String> {
        let mut event = project::to_event(&contents)?;
        let mut retried = false;

        loop {
            let args = create_args(calendar_id, event.clone());
            let mut out = self
                .client
                .app
                .jmap_calendar_event_set(&mut self.client.state, args)?;

            let Some(err) = out.not_created.remove(CREATE_ID) else {
                return created_id(out);
            };

            match hatch_retry(&err, retried) {
                HatchStep::Again => warn_hatch(&project::strip_hatches(&mut event.event)),
                HatchStep::Fail => {
                    return Err(set_error("JMAP CalendarEvent create rejected", &err));
                }
            }

            retried = true;
        }
    }

    /// Updates the event `item_id` from an iCalendar document, sending a
    /// patch against the copy read now, refused when `if_match` is given
    /// and differs from that copy's version.
    pub fn update_item(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        contents: Vec<u8>,
        if_match: Option<&str>,
    ) -> Result<()> {
        let staged = project::to_event(&contents)?;
        let base = self.held(calendar_id, item_id, None)?;

        if stale(if_match, &base) {
            return Err(changed(item_id));
        }

        let mut patch = project::to_patch(&staged, &base);
        let mut retried = false;

        loop {
            if patch.0.is_empty() {
                return Ok(());
            }

            let args = JmapCalendarEventSetArgs {
                update: Some(BTreeMap::from([(item_id.to_owned(), patch.clone())])),
                ..Default::default()
            };
            let mut out = self
                .client
                .app
                .jmap_calendar_event_set(&mut self.client.state, args)?;

            let Some(err) = out.not_updated.remove(item_id) else {
                return Ok(());
            };

            match hatch_retry(&err, retried) {
                HatchStep::Again => warn_hatch(&project::strip_patch_hatches(&mut patch)),
                HatchStep::Fail => return Err(item_refusal("update", calendar_id, item_id, &err)),
            }

            retried = true;
        }
    }

    /// Destroys the event `item_id`, a whole series for a recurring one.
    ///
    /// The event is read first, its `calendarIds` alone without an
    /// `if_match`, whole with one, compared with its version as an update
    /// compares it.
    pub fn delete_item(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        if_match: Option<&str>,
    ) -> Result<()> {
        match if_match {
            Some(_) => {
                let current = self.held(calendar_id, item_id, None)?;

                if stale(if_match, &current) {
                    return Err(changed(item_id));
                }
            }
            None => {
                let properties = vec![String::from("calendarIds")];
                self.held(calendar_id, item_id, Some(properties))?;
            }
        }

        let args = JmapCalendarEventSetArgs {
            destroy: Some(vec![item_id.to_owned()]),
            ..Default::default()
        };
        let mut out = self
            .client
            .app
            .jmap_calendar_event_set(&mut self.client.state, args)?;

        if let Some(err) = out.not_destroyed.remove(item_id) {
            return Err(item_refusal("destroy", calendar_id, item_id, &err));
        }

        Ok(())
    }
}

/// The `CalendarEvent/query` filter of the events of `calendar_id` within
/// `range`, its bounds as the date-times the query reads.
///
/// io-jmap documents `after` and `before` as local date-times, read in the
/// query's `timeZone`, which calendula leaves to the server's default,
/// `Etc/UTC`: the UTC bounds of the range go as they are, without their
/// `Z`.
fn filter(calendar_id: &str, range: Option<&CalendarTimeRange>) -> Result<JmapCalendarEventFilter> {
    let bound = |stamp: Option<&String>| stamp.map(|stamp| date_time(stamp)).transpose();

    Ok(JmapCalendarEventFilter {
        in_calendar: Some(calendar_id.to_owned()),
        after: bound(range.and_then(|range| range.start.as_ref()))?,
        before: bound(range.and_then(|range| range.end.as_ref()))?,
        ..Default::default()
    })
}

/// The `YYYY-MM-DDTHH:MM:SS` date-time of an iCalendar UTC stamp.
fn date_time(stamp: &str) -> Result<String> {
    let civil = stamp
        .strip_suffix('Z')
        .ok_or_else(|| anyhow!("Cannot read the range bound `{stamp}`: it is not in UTC"))?;
    let date_time = DateTime::strptime("%Y%m%dT%H%M%S", civil)
        .map_err(|err| anyhow!("Cannot read the range bound `{stamp}`: {err}"))?;

    Ok(date_time.strftime("%Y-%m-%dT%H:%M:%S").to_string())
}

/// Whether a listing of `kind` may hold anything: a JMAP calendar holds
/// events alone, so a to-do or a journal listing is answered empty
/// without a round trip.
fn lists_kind(kind: Option<IcalComponentKind>) -> bool {
    kind.is_none_or(|kind| kind == IcalComponentKind::VEvent)
}

/// The events of a query that failed or found nothing in `calendar_id`,
/// told apart by whether the account `holds` it: an empty listing of a
/// calendar it holds, `calendar-not-found` otherwise, the query's failure
/// kept under it.
fn empty_listing(
    holds: bool,
    queried: Result<Vec<JmapCalendarEvent>>,
    calendar_id: &str,
) -> Result<Vec<JmapCalendarEvent>> {
    let message = format!("Calendar `{calendar_id}` not found");

    match (holds, queried) {
        (true, queried) => queried,
        (false, Ok(_)) => Err(error::calendar_not_found(message)),
        (false, Err(err)) => {
            let err = with_code(err, |_| Some(ErrorCode::CalendarNotFound));
            Err(err.context(message))
        }
    }
}

/// The `CalendarEvent/query` of the events `filter` matches, `limit` of
/// them from `position`, in start order then by UID, recurrences
/// unexpanded.
fn query_options(
    filter: &JmapCalendarEventFilter,
    position: usize,
    limit: Option<usize>,
) -> JmapCalendarEventQueryOptions {
    JmapCalendarEventQueryOptions {
        filter: Some(filter.clone()),
        sort: Some(vec![
            sort(JmapCalendarEventSortProperty::Start),
            sort(JmapCalendarEventSortProperty::Uid),
        ]),
        position: Some(position as u64),
        limit: limit.map(|limit| limit as u64),
        ..Default::default()
    }
}

/// Whether a query goes on past a page asked from `position` that
/// `answered` that many events of `total`: a page short of the end is
/// followed, an empty one ends it, as does a server telling no total.
fn query_more(position: usize, answered: usize, total: Option<u64>) -> bool {
    let ended = total.is_none_or(|total| (position + answered) as u64 >= total);
    answered > 0 && !ended
}

/// The event of `events`, a `CalendarEvent/get` of `item_id`, failing
/// `event-not-found` unless the calendar `calendar_id` holds it per its
/// `calendarIds`.
fn held_in(
    events: Vec<JmapCalendarEvent>,
    calendar_id: &str,
    item_id: &str,
) -> Result<JmapCalendarEvent> {
    let missing = || {
        error::event_not_found(format!(
            "Item `{item_id}` not found in calendar `{calendar_id}`"
        ))
    };

    let event = events.into_iter().next().ok_or_else(missing)?;

    if event.calendar_ids.get(calendar_id) != Some(&true) {
        return Err(missing());
    }

    Ok(event)
}

/// Whether `if_match` names a version other than the one `base`, the
/// event read just before the write, has: JMAP keeps no per-event entity
/// tag, so the version is [`project::etag`]'s hash.
fn stale(if_match: Option<&str>, base: &JmapCalendarEvent) -> bool {
    if_match.is_some_and(|expected| project::etag(base) != expected)
}

/// The `CalendarEvent/set` creating `event` in `calendar_id` alone, under
/// the client id [`CREATE_ID`].
fn create_args(calendar_id: &str, mut event: JmapCalendarEvent) -> JmapCalendarEventSetArgs {
    event.calendar_ids = BTreeMap::from([(calendar_id.to_owned(), true)]);

    JmapCalendarEventSetArgs {
        create: Some(BTreeMap::from([(CREATE_ID.to_owned(), event)])),
        ..Default::default()
    }
}

/// The id the server minted for the event a create sent.
fn created_id(mut out: JmapCalendarEventSetOutput) -> Result<String> {
    out.created
        .remove(CREATE_ID)
        .and_then(|created| created.id)
        .ok_or_else(|| anyhow!("JMAP CalendarEvent/set answered no id for the event created"))
}

/// What a write refused by the server does next.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum HatchStep {
    /// Goes again, the `iCalendar` member stripped.
    Again,
    /// Fails with the refusal.
    Fail,
}

/// What a write refused with `err` does next: a refusal naming the
/// `iCalendar` member alone goes again without it, once, so a second
/// refusal, or one naming another member, fails.
fn hatch_retry<E: JmapSetError>(err: &E, retried: bool) -> HatchStep {
    if !retried && project::names_hatches_only(err.properties()) {
        HatchStep::Again
    } else {
        HatchStep::Fail
    }
}

/// Whether the account `session` addresses for calendars may create
/// some, as its calendars capability states, `None` when it states
/// nothing.
fn may_create_calendar(session: &JmapSession) -> Option<bool> {
    let account = session.account_for(JMAP_CALENDARS_CAPABILITY).ok()?;
    let capabilities = &session.accounts.get(account)?.account_capabilities;
    let calendars = capabilities.get(JMAP_CALENDARS_CAPABILITY)?;
    calendars.get("mayCreateCalendar")?.as_bool()
}

/// The `Calendar/set` creating a calendar named `name`, under the client
/// id [`CREATE_ID`].
fn calendar_create_args(
    name: &str,
    description: Option<&str>,
    color: Option<&str>,
) -> JmapCalendarSetArgs {
    let calendar = JmapCalendarCreate {
        name: Some(name.to_owned()),
        description: description.map(ToOwned::to_owned),
        color: color.map(ToOwned::to_owned),
        ..Default::default()
    };

    JmapCalendarSetArgs {
        create: Some(BTreeMap::from([(CREATE_ID.to_owned(), calendar)])),
        ..Default::default()
    }
}

/// The `Calendar/set` applying `patch` to the calendar `id`, a cleared
/// field sent as `null`, `None` when it changes nothing.
fn calendar_update_args(id: &str, patch: CalendarDiff) -> Option<JmapCalendarSetArgs> {
    if patch.name.is_none() && patch.description.is_none() && patch.color.is_none() {
        return None;
    }

    let update = JmapCalendarUpdate {
        name: patch.name,
        description: patch.description,
        color: patch.color,
        ..Default::default()
    };

    Some(JmapCalendarSetArgs {
        update: Some(BTreeMap::from([(id.to_owned(), update)])),
        ..Default::default()
    })
}

/// The `Calendar/set` destroying the calendar `id` with every event it
/// holds (`onDestroyRemoveEvents`).
fn calendar_destroy_args(id: &str) -> JmapCalendarSetArgs {
    JmapCalendarSetArgs {
        destroy: Some(vec![id.to_owned()]),
        on_destroy_remove_events: Some(true),
        ..Default::default()
    }
}

/// An ascending sort on `property`.
fn sort(property: JmapCalendarEventSortProperty) -> JmapCalendarEventSortComparator {
    JmapCalendarEventSortComparator {
        property,
        is_ascending: Some(true),
    }
}

/// Projects a JMAP Calendar onto the shared [`Calendar`], its id standing
/// for a missing name.
fn calendar_from(calendar: JmapCalendar) -> Calendar {
    let id = calendar.id.unwrap_or_default();
    let name = calendar.name.filter(|name| !name.is_empty());

    Calendar {
        name: name.unwrap_or_else(|| id.clone()),
        id,
        description: calendar.description.filter(|text| !text.is_empty()),
        color: calendar.color.filter(|color| !color.is_empty()),
        default: calendar.is_default,
    }
}

/// The refusal of a write `verb` on the event `item_id`: a `notFound` is
/// the item missing from the calendar, the server's answer kept under it.
fn item_refusal(
    verb: &str,
    calendar_id: &str,
    item_id: &str,
    err: &JmapCalendarEventSetItemError,
) -> Error {
    let refusal = set_error(&format!("JMAP CalendarEvent {verb} rejected"), err);

    match err.code() {
        Some(ErrorCode::EventNotFound) => refusal.context(format!(
            "Item `{item_id}` not found in calendar `{calendar_id}`"
        )),
        _ => refusal,
    }
}

/// Warns that the server refused the hatch and the write goes without it,
/// naming what the hatch kept.
fn warn_hatch(lost: &[String]) {
    let lost = match lost {
        [] => String::from("what JSCalendar does not hold"),
        lost => lost.join(", "),
    };

    warn!(
        "the JMAP server refused the `{}` member, writing the event without it: {lost} will \
         not be kept",
        project::HATCH
    );
}

/// The refusal of a write whose `--if-match` names a version the event no
/// longer has, read before the write: JMAP takes no per-event `If-Match`.
fn changed(item_id: &str) -> Error {
    let message = format!("Item `{item_id}` changed on the JMAP server since it was read");
    CodedError::new(ErrorCode::PreconditionFailed, message).into()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use anyhow::{Error, anyhow};
    use ical::component::IcalComponentKind;
    use io_jmap::{
        calendars::{
            JMAP_CALENDARS_CAPABILITY,
            calendar::{get::JmapCalendarGetError, set::JmapCalendarSetItemError},
            calendar_event::{
                JmapCalendarEvent,
                set::{JmapCalendarEventSetItemError, JmapCalendarEventSetOutput},
            },
        },
        client::error::JmapClientError,
        rfc8620::{get::JmapGetError, send::JmapSendError, session::JmapSession},
    };
    use pimalaya_cli::error::code_of;
    use serde_json::{Value, json};

    use crate::{
        error::{ErrorCode, code},
        jmap::{
            backend::{
                HatchStep, calendar_create_args, calendar_destroy_args, calendar_update_args,
                create_args, created_id, empty_listing, filter, hatch_retry, held_in, lists_kind,
                may_create_calendar, query_more, query_options, stale,
            },
            error::set_error,
            project,
        },
        shared::{calendar::CalendarDiff, item::CalendarTimeRange},
    };

    /// `E1` in calendar `C1`, as a JSCalendar 2.0 server serves it,
    /// `version` included.
    fn event() -> JmapCalendarEvent {
        serde_json::from_value(json!({
            "id": "E1", "calendarIds": {"C1": true}, "@type": "Event",
            "version": "2.0", "uid": "u1", "title": "Standup", "start": "2026-10-01T09:00:00",
            "duration": "PT30M", "updated": "2026-10-01T00:00:00Z",
        }))
        .unwrap()
    }

    /// The session of account `a1`, its calendars capability `capability`.
    fn session(capability: Value) -> JmapSession {
        serde_json::from_value(json!({
            "username": "", "capabilities": {JMAP_CALENDARS_CAPABILITY: {}},
            "accounts": {"a1": {"name": "a", "isPersonal": true, "isReadOnly": false,
                "accountCapabilities": {JMAP_CALENDARS_CAPABILITY: capability}}},
            "primaryAccounts": {JMAP_CALENDARS_CAPABILITY: "a1"},
            "apiUrl": "https://jmap.example.org/api/", "downloadUrl": "",
            "uploadUrl": "", "eventSourceUrl": "", "state": "",
        }))
        .unwrap()
    }

    /// A SetError `invalidProperties` naming `properties`.
    fn invalid(properties: Value) -> JmapCalendarEventSetItemError {
        let refusal = json!({"type": "invalidProperties", "properties": properties});
        serde_json::from_value(refusal).unwrap()
    }

    const EVENT: &[u8] = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//EN\r\n\
        BEGIN:VEVENT\r\nUID:u1\r\nDTSTAMP:20261001T000000Z\r\n\
        DTSTART:20261001T090000\r\nDURATION:PT30M\r\nSUMMARY:Daily\r\n\
        END:VEVENT\r\nEND:VCALENDAR\r\n";

    const TODO: &[u8] = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//EN\r\n\
        BEGIN:VTODO\r\nUID:t1\r\nDTSTAMP:20261001T000000Z\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

    /// `--if-match` is compared with the hash of the event the write reads:
    /// a stale one refuses the write, the one a read reports lets it
    /// through as a patch of what changed.
    #[test]
    fn a_write_is_guarded_by_the_hash_of_the_event_it_reads() {
        let base = event();
        let etag = project::to_item("C1", &base).unwrap().etag.unwrap();
        assert_eq!(etag, project::etag(&base));

        assert!(stale(Some("0"), &base));
        assert!(!stale(Some(&etag), &base));
        assert!(!stale(None, &base));

        let staged = project::to_event(EVENT).unwrap();
        let patch = project::to_patch(&staged, &base);
        let patch = serde_json::to_value(&patch).unwrap();
        assert_eq!(patch, json!({"title": "Daily"}));
    }

    /// An event of another calendar is not found in the one named: no
    /// read prints it there, no write reaches it.
    #[test]
    fn an_event_of_another_calendar_is_not_found() {
        let missing = Some(ErrorCode::EventNotFound);

        let err = held_in(vec![event()], "C2", "E1").unwrap_err();
        assert_eq!(code_of(&err), missing, "{err:#}");
        assert_eq!(err.to_string(), "Item `E1` not found in calendar `C2`");

        let err = held_in(Vec::new(), "C1", "E1").unwrap_err();
        assert_eq!(code_of(&err), missing, "{err:#}");

        let held = held_in(vec![event()], "C1", "E1").unwrap();
        assert_eq!(held.id.as_deref(), Some("E1"));
    }

    /// A to-do or a journal listing costs no request, and a write carrying
    /// no VEVENT is refused by what it carries.
    #[test]
    fn a_to_do_is_neither_listed_nor_written() {
        assert!(!lists_kind(Some(IcalComponentKind::VTodo)));
        assert!(!lists_kind(Some(IcalComponentKind::VJournal)));
        assert!(lists_kind(Some(IcalComponentKind::VEvent)));
        assert!(lists_kind(None));

        let err = project::to_event(TODO).unwrap_err();
        assert!(
            err.to_string().contains("carry no VEVENT but VTODO"),
            "{err}"
        );
    }

    /// A create sends the event into the calendar named, envelope aside,
    /// and reports the id the server minted.
    #[test]
    fn a_create_reports_the_id_the_server_minted() {
        let event = project::to_event(EVENT).unwrap();
        let args = serde_json::to_value(create_args("C1", event)).unwrap();
        let event = &args["create"]["c0"];
        assert_eq!(event["calendarIds"], json!({"C1": true}));
        assert_eq!(event["uid"], "u1");
        assert_eq!(event["title"], "Daily");
        assert!(event.get("id").is_none(), "{event}");

        let minted = JmapCalendarEvent {
            id: Some(String::from("E9")),
            ..Default::default()
        };
        let out = JmapCalendarEventSetOutput {
            new_state: String::from("s2"),
            created: BTreeMap::from([(String::from("c0"), minted)]),
            updated: BTreeMap::new(),
            destroyed: Vec::new(),
            not_created: BTreeMap::new(),
            not_updated: BTreeMap::new(),
            not_destroyed: BTreeMap::new(),
        };
        assert_eq!(created_id(out).unwrap(), "E9");
    }

    /// A write the server refuses for the `iCalendar` member alone goes
    /// again once without it, nested hatches included; a refusal naming
    /// another member, or a second one, is the write's failure.
    #[test]
    fn a_write_refused_for_the_hatch_goes_again_without_it() {
        const SPELLED: &[u8] = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//EN\r\n\
            BEGIN:VEVENT\r\nUID:u1\r\nDTSTAMP:20261001T000000Z\r\n\
            DTSTART:20261001T090000\r\nDTEND:20261001T093000\r\nSUMMARY:Daily\r\n\
            X-FOO:bar\r\nATTENDEE;X-BAR=1:mailto:a@example.org\r\n\
            END:VEVENT\r\nEND:VCALENDAR\r\n";
        let holds_hatch = |value: &Value| value.to_string().contains("\"iCalendar\"");

        let hatch = invalid(json!(["iCalendar", "participants/1/iCalendar"]));
        assert_eq!(hatch_retry(&hatch, false), HatchStep::Again);
        assert_eq!(hatch_retry(&hatch, true), HatchStep::Fail);

        let other = invalid(json!(["iCalendar", "title"]));
        assert_eq!(hatch_retry(&other, false), HatchStep::Fail);
        let err = set_error("JMAP CalendarEvent create rejected", &other);
        assert_eq!(code(&err), Some(ErrorCode::EventInvalid), "{err:#}");

        let err = set_error("JMAP CalendarEvent create rejected", &hatch);
        assert!(err.to_string().contains("(`iCalendar`"), "{err}");

        let mut event = project::to_event(SPELLED).unwrap();
        let sent = serde_json::to_value(create_args("C1", event.clone())).unwrap();
        assert!(holds_hatch(&sent["create"]["c0"]), "{sent}");

        let lost = project::strip_hatches(&mut event.event);
        assert!(!lost.is_empty());
        let sent = serde_json::to_value(create_args("C1", event)).unwrap();
        let event = &sent["create"]["c0"];
        assert!(!holds_hatch(event), "{event}");
        assert_eq!(event["title"], "Daily");
        assert_eq!(event["duration"], "PT30M");
        assert_eq!(event["calendarIds"], json!({"C1": true}));

        let staged = project::to_event(SPELLED).unwrap();
        let mut patch = project::to_patch(&staged, &self::event());
        assert!(holds_hatch(&serde_json::to_value(&patch).unwrap()));
        project::strip_patch_hatches(&mut patch);
        let patch = serde_json::to_value(&patch).unwrap();
        assert!(!holds_hatch(&patch), "{patch}");
        assert_eq!(patch["title"], "Daily");
    }

    /// A zoned series' `until`, local to its zone on the server, reads as
    /// the UTC `UNTIL` its zone gives, and goes back as the same local time.
    #[test]
    fn a_zoned_series_until_round_trips() {
        let zoned: JmapCalendarEvent = serde_json::from_value(json!({
            "id": "E1", "calendarIds": {"C1": true}, "@type": "Event",
            "uid": "u1", "title": "Standup", "start": "2026-07-01T09:00:00",
            "timeZone": "Europe/Paris", "duration": "PT30M",
            "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "daily",
                "until": "2026-07-31T09:00:00"}],
        }))
        .unwrap();

        let read = project::to_item("C1", &zoned).unwrap();
        let text = String::from_utf8(read.contents).unwrap();
        assert!(text.contains("UNTIL=20260731T070000Z"), "{text}");

        let written = project::to_event(text.as_bytes()).unwrap();
        let written = serde_json::to_value(&written).unwrap();
        let rule = &written["recurrenceRule"];
        assert_eq!(rule["until"], "2026-07-31T09:00:00", "{rule}");
    }

    /// A range reaches the query as its `after` and `before`, recurrences
    /// unexpanded, a page as its `position` and `limit`, in start order;
    /// a page the server answers short is followed.
    #[test]
    fn a_window_is_pushed_down_to_the_query() {
        let range = CalendarTimeRange {
            start: Some("20261116T000000Z".into()),
            end: Some("20261123T000000Z".into()),
        };
        let filter = filter("C1", Some(&range)).unwrap();
        assert_eq!(
            serde_json::to_value(&filter).unwrap(),
            json!({"inCalendar": "C1", "after": "2026-11-16T00:00:00",
                "before": "2026-11-23T00:00:00"})
        );

        let options = query_options(&filter, 2, Some(2));
        assert!(!options.expand_recurrences);
        assert_eq!(options.position, Some(2));
        assert_eq!(options.limit, Some(2));
        let sort = serde_json::to_value(options.sort.unwrap()).unwrap();
        assert_eq!(sort[0]["property"], "start");

        assert!(query_more(2, 1, Some(9)));
        assert!(!query_more(2, 0, Some(9)));
        assert!(!query_more(8, 1, Some(9)));
        assert!(!query_more(2, 1, None));
    }

    /// A calendar the account does not hold fails `calendar-not-found`
    /// rather than lists empty, one it holds lists empty.
    #[test]
    fn an_unknown_calendar_is_not_found() {
        let err = empty_listing(false, Ok(Vec::new()), "nope").unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::CalendarNotFound), "{err:#}");

        let refused = Err(anyhow!("refused"));
        let err = empty_listing(false, refused, "nope").unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::CalendarNotFound), "{err:#}");

        let listed = empty_listing(true, Ok(Vec::new()), "C1").unwrap();
        assert!(listed.is_empty());
    }

    /// The calendar writes are `Calendar/set` calls: a create naming what
    /// it was given, an update nulling what it clears, a destroy removing
    /// the events with the calendar.
    #[test]
    fn the_calendar_writes_are_calendar_set_calls() {
        let create = calendar_create_args("Work", Some("Office"), Some("#ff0000"));
        assert_eq!(
            serde_json::to_value(create).unwrap()["create"]["c0"],
            json!({"name": "Work", "description": "Office", "color": "#ff0000"})
        );

        let patch = CalendarDiff {
            name: Some("Job".into()),
            description: Some(None),
            color: None,
        };
        let update = calendar_update_args("K1", patch).unwrap();
        assert_eq!(
            serde_json::to_value(update).unwrap()["update"]["K1"],
            json!({"name": "Job", "description": null})
        );
        assert!(calendar_update_args("K1", CalendarDiff::default()).is_none());

        let destroy = serde_json::to_value(calendar_destroy_args("K1")).unwrap();
        assert_eq!(destroy["destroy"], json!(["K1"]));
        assert_eq!(destroy["onDestroyRemoveEvents"], true);
    }

    /// A calendar the account may not create is refused before any
    /// request; one the server refuses is coded by its SetError.
    #[test]
    fn a_calendar_create_the_account_may_not_make_is_refused() {
        let refused = session(json!({"mayCreateCalendar": false}));
        assert_eq!(may_create_calendar(&refused), Some(false));
        let allowed = session(json!({"mayCreateCalendar": true}));
        assert_eq!(may_create_calendar(&allowed), Some(true));
        assert_eq!(may_create_calendar(&session(json!({}))), None);

        let forbidden: JmapCalendarSetItemError =
            serde_json::from_value(json!({"type": "forbidden"})).unwrap();
        let err = set_error("JMAP Calendar create rejected", &forbidden);
        assert_eq!(code(&err), Some(ErrorCode::PermissionDenied), "{err:#}");
        assert_eq!(err.to_string(), "JMAP Calendar create rejected: forbidden");
    }

    /// A JMAP API refusing a call with HTTP 403 or 429 is coded
    /// `permission-denied` or `rate-limited`, whichever method asked.
    #[test]
    fn an_api_refusal_is_coded_by_its_status() {
        let cases = [
            (403, Some(ErrorCode::PermissionDenied)),
            (429, Some(ErrorCode::RateLimited)),
            (500, None),
        ];

        for (status, expected) in cases {
            let send = JmapSendError::HttpStatus(status);
            let get = JmapCalendarGetError::Get(JmapGetError::Send(send));
            let err = Error::new(JmapClientError::from(get));
            assert_eq!(code(&err), expected, "{status}: {err:#}");
        }
    }
}
