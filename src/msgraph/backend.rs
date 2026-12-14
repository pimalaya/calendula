//! # Microsoft Graph backend
//!
//! The Microsoft Graph adapter for the shared cross-protocol client,
//! projecting [`io_msgraph`]'s calendars and events onto calendula's shared
//! types. A calendar is a Graph calendar and an item a lone event or a
//! series master, keeping the event id Graph returned, verbatim; the
//! `changeKey` serves as the etag.
//!
//! Graph narrows a listing by time only through the calendar view, which
//! expands every series into its occurrences, so a listing reads the
//! calendar's events whole and a [`CalendarTimeRange`] filters them
//! locally, as on vdir.
//!
//! A series is one item: its master read by id, the only read Graph
//! returns its cancelled occurrences on, and its exceptions read from its
//! instances within the range listed, or [`HORIZON_YEARS`] either side of
//! today when none is, in the windows Graph accepts. A series is written as
//! its master, then each occurrence the document cancels (an EXDATE) or
//! overrides (a RECURRENCE-ID) through the instance Graph lists for it:
//! deleted, or patched. What Graph cannot hold (an RDATE, an EXRULE, a
//! RANGE) is left out with a warning naming it.

use std::collections::BTreeMap;

use anyhow::{Context, Error, Result, anyhow, bail};
use ical::component::IcalComponentKind;
use io_free::{io::Io, run::Run};
use io_http::coroutine::Http;
use io_msgraph::v1::{
    client::MsgraphRun,
    field::MsgraphField,
    rest::users::{
        calendars::{MsgraphCalendar, list::MsgraphCalendarListParams},
        events::{
            MsgraphEvent, MsgraphEventType,
            create::msgraph_event_create as graph_event_create,
            delete::msgraph_event_delete as graph_event_delete,
            get::msgraph_event_get as graph_event_get,
            ical::{
                MSGRAPH_EVENT_ICAL_SELECT, MSGRAPH_EVENT_STASH_EXPAND, MsgraphEventInstanceAction,
                MsgraphEventInstanceChange, MsgraphEventSeries,
            },
            instances::msgraph_event_instance_list as graph_event_instance_list,
            list::{
                MsgraphEventListParams, msgraph_event_list_from_link as graph_event_list_from_link,
            },
            update::msgraph_event_update as graph_event_update,
        },
    },
    send::{MSGRAPH_API_BASE, MsgraphRequest, MsgraphSendError, msgraph_send},
};
use jiff::{Timestamp, ToSpan, civil::Date, tz::TimeZone};
use log::warn;
use pimalaya_cli::error::{CodedError, code_of};
use pimalaya_config::secret::SecretResolver;
use secrecy::SecretString;
use serde_json::Value;
use url::Url;

use crate::{
    config::MsgraphConfig,
    error::{self, ErrorCode, ItemError},
    msgraph::client::{MsgraphClient, connect, event_refusal},
    shared::{
        calendar::{Calendar, CalendarDiff},
        client::window,
        item::{CalendarItem, CalendarItemList, CalendarItemQuery, CalendarTimeRange},
        refusal::Refusal,
    },
};

/// How many events to ask for per page.
const PAGE_SIZE: u32 = 500;

/// How far either side of today a series is read for exceptions when no
/// range is listed.
const HORIZON_YEARS: i16 = 5;

/// The shared-API glue over a connected Microsoft Graph client.
pub struct MsgraphBackend {
    client: MsgraphClient,
}

impl MsgraphBackend {
    /// Connects to Microsoft Graph with the configured bearer token.
    ///
    /// The token is resolved through `resolver`, so an account naming one
    /// credential command from several of its backends spawns it once.
    pub fn new(config: MsgraphConfig, resolver: &mut SecretResolver) -> Result<Self> {
        Ok(Self {
            client: connect(&config, resolver)?,
        })
    }

    /// Lists every calendar of the user.
    pub fn list_calendars(&mut self) -> Result<Vec<Calendar>> {
        let params = MsgraphCalendarListParams {
            top: Some(100),
            ..Default::default()
        };
        let mut page = self
            .client
            .app
            .msgraph_calendar_list(&mut self.client.session, &params)?
            .response;

        let mut calendars = Vec::new();
        loop {
            calendars.extend(page.value.into_iter().map(calendar_from));

            let Some(next) = page.next_link else {
                break;
            };
            page = self.client.page_get(&next, None)?.response;
        }

        Ok(calendars)
    }

    /// Creates a calendar, Graph minting its id, so the requested one cannot
    /// be honoured and the assigned one is returned instead.
    ///
    /// Graph keeps no description, and names its colours from a palette
    /// rather than taking any RGB, so neither is accepted.
    pub fn create_calendar(
        &mut self,
        id: Option<&str>,
        name: &str,
        description: Option<&str>,
        color: Option<&str>,
    ) -> Result<String> {
        if description.is_some() || color.is_some() {
            bail!("Microsoft Graph calendars carry neither a description nor an RGB colour");
        }

        let calendar = MsgraphCalendar {
            name: MsgraphField::Set(name.to_owned()),
            ..Default::default()
        };
        let created = match self
            .client
            .app
            .msgraph_calendar_create(&mut self.client.session, &calendar)
        {
            Ok(created) => created.response,
            Err(err) if refusal_code(&err) == Some(ErrorCode::CalendarDuplicate) => {
                return Err(error::existing_calendar(name, err));
            }
            Err(err) => return Err(err.into()),
        };

        if let Some(id) = id.filter(|id| *id != created.id) {
            warn!(
                "graph assigned the calendar id `{}`, not `{id}`",
                created.id
            );
        }

        Ok(created.id)
    }

    /// Renames a calendar, the only field of a patch Graph can hold.
    pub fn update_calendar(&mut self, id: &str, patch: CalendarDiff) -> Result<()> {
        if patch.description.is_some() || patch.color.is_some() {
            bail!("Microsoft Graph calendars carry neither a description nor an RGB colour");
        }

        if let Some(name) = patch.name {
            let calendar = MsgraphCalendar {
                name: MsgraphField::Set(name),
                ..Default::default()
            };
            self.client
                .app
                .msgraph_calendar_update(&mut self.client.session, id, &calendar)?;
        }

        Ok(())
    }

    /// Deletes a calendar and every event it holds; Graph refuses the
    /// default calendar.
    pub fn delete_calendar(&mut self, id: &str) -> Result<()> {
        self.client
            .app
            .msgraph_calendar_delete(&mut self.client.session, id)?;
        Ok(())
    }

    /// Lists the lone events and series masters of a calendar, projected
    /// onto iCalendar documents, a range filtering them locally.
    ///
    /// A window without a range is cut over the listed events before a
    /// series master is read again, so a page reads its own masters alone,
    /// an event it could not read keeping its place beside its entry.
    pub fn list_items(
        &mut self,
        calendar_id: &str,
        query: CalendarItemQuery<'_>,
    ) -> Result<CalendarItemList> {
        // NOTE: Graph models a VEVENT and nothing else, so any other kind
        // is answered without a round-trip.
        if query
            .kind
            .is_some_and(|kind| kind != IcalComponentKind::VEvent)
        {
            return Ok(CalendarItemList::default());
        }

        let params = MsgraphEventListParams {
            top: Some(PAGE_SIZE),
            select: Some(MSGRAPH_EVENT_ICAL_SELECT),
            expand: Some(MSGRAPH_EVENT_STASH_EXPAND),
            ..Default::default()
        };
        let mut page = self
            .client
            .app
            .msgraph_event_list(&mut self.client.session, Some(calendar_id), &params)?
            .response;

        let mut events = Vec::new();
        loop {
            events.extend(page.value);

            let Some(next) = page.next_link else {
                break;
            };
            page = self
                .client
                .app
                .msgraph_event_list_from_link(&mut self.client.session, &next)?
                .response;
        }

        let (events, places) = listed_places(unique(events)?, &query);

        let days = range_days(query.range)?;
        let within = read_within(query.range, today())?;
        let mut items = Vec::new();
        let mut errors = Vec::new();
        for event in events {
            // NOTE: a series out of the range lists nothing, so it is not
            // read again: a calendar keeps every series it ever had.
            if !reaches(&event, days) {
                continue;
            }

            let id = event.id.clone();
            let (event, exceptions) = match reread_outcome(&id, self.reread(event, within)) {
                Reread::Item(event, exceptions) => (*event, exceptions),
                Reread::Gone => continue,
                Reread::Entry(entry) => {
                    errors.push(entry);
                    continue;
                }
            };
            let item = item_from(calendar_id, &event, &exceptions);
            if item.starts_within(query.range) {
                items.push(item);
            }
        }

        Ok(listing(items, errors, places, &query))
    }

    /// Reads one event, with the exceptions of a series folded into it.
    pub fn get_item(&mut self, calendar_id: &str, item_id: &str) -> Result<CalendarItem> {
        let MsgraphClient { app, session } = &mut self.client;
        let today = today();
        app.run(|io| {
            session.run(io, async |http, auth, user| {
                let caller = MsgraphCaller { auth, user };
                msgraph_event_read(http, caller, calendar_id, item_id, today).await
            })
        })
    }

    /// Creates an event from an iCalendar document, its UID riding the
    /// projection's stash, then the occurrences of a series it cancels or
    /// overrides.
    ///
    /// A series whose occurrence fails to change is deleted again, so a
    /// failed create leaves nothing half written.
    pub fn create_item(&mut self, calendar_id: &str, contents: Vec<u8>) -> Result<String> {
        let series = MsgraphEventSeries::create_from_ical(&contents)?;
        left_out(&series.left_out);

        let MsgraphClient { app, session } = &mut self.client;
        app.run(|io| {
            session.run(io, async |http, auth, user| {
                let caller = MsgraphCaller { auth, user };
                msgraph_event_create(http, caller, calendar_id, &series).await
            })
        })
    }

    /// Replaces a series master from an iCalendar document, sending only
    /// what changed against the server copy, refused when its `changeKey`
    /// moved since `if_match`.
    ///
    /// `read` is the body `if_match` was read with, when calendula's own
    /// read gave it rather than the caller: Exchange moves a `changeKey`
    /// by itself about a second after a create, restamping `DTSTAMP` and
    /// `LAST-MODIFIED` alone, so a moved key whose body differs from
    /// `read` in those two only is no conflict and the write proceeds.
    pub fn update_item(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        contents: Vec<u8>,
        if_match: Option<&str>,
        read: Option<&[u8]>,
    ) -> Result<()> {
        let MsgraphClient { app, session } = &mut self.client;
        let guard = MsgraphGuard { if_match, read };
        let today = today();
        app.run(|io| {
            session.run(io, async |http, auth, user| {
                let caller = MsgraphCaller { auth, user };
                let item = MsgraphItemPlace {
                    calendar_id,
                    item_id,
                };
                msgraph_event_update(http, caller, item, &contents, guard, today).await
            })
        })
    }

    /// Deletes an event, the whole series for a master.
    ///
    /// An `if_match` is checked against the event's `changeKey`, read
    /// first, as an update checks it.
    pub fn delete_item(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        if_match: Option<&str>,
    ) -> Result<()> {
        let MsgraphClient { app, session } = &mut self.client;
        app.run(|io| {
            session.run(io, async |http, auth, user| {
                let caller = MsgraphCaller { auth, user };
                let item = MsgraphItemPlace {
                    calendar_id,
                    item_id,
                };
                msgraph_event_delete(http, caller, item, if_match).await
            })
        })
    }

    /// A listed event with its exceptions within `within`, a series master
    /// read again by its id.
    fn reread(
        &mut self,
        event: MsgraphEvent,
        within: (Date, Date),
    ) -> Result<(MsgraphEvent, Vec<MsgraphEvent>)> {
        let MsgraphClient { app, session } = &mut self.client;
        app.run(|io| {
            session.run(io, async |http, auth, user| {
                let caller = MsgraphCaller { auth, user };
                msgraph_event_reread(http, caller, event, within).await
            })
        })
    }
}

/// The credential and the calendars owner (`me` or a user id) a Graph
/// coroutine sends its requests with.
#[derive(Clone, Copy)]
pub(crate) struct MsgraphCaller<'a> {
    /// The `Authorization` header value.
    pub auth: &'a SecretString,
    /// The owner of the calendars, `me` or a user id.
    pub user: &'a str,
}

/// The event `item_id` of the calendar `calendar_id`.
#[derive(Clone, Copy)]
pub(crate) struct MsgraphItemPlace<'a> {
    /// The calendar holding the event.
    pub calendar_id: &'a str,
    /// The id of the event.
    pub item_id: &'a str,
}

/// The guard of an update: the `changeKey` the caller read, and the body
/// it read it with when calendula's own read gave it.
#[derive(Clone, Copy)]
pub(crate) struct MsgraphGuard<'a> {
    /// The `changeKey` the write is gated on.
    pub if_match: Option<&'a str>,
    /// The body `if_match` was read with.
    pub read: Option<&'a [u8]>,
}

/// Reads the event `item_id` of `calendar_id` with the exceptions of a
/// series folded into it, read over the days [`read_within`] gives from
/// `today`.
///
/// The calendar is asked first whether it holds the event
/// ([`msgraph_event_held`]): Graph addresses an event by its id alone.
pub(crate) async fn msgraph_event_read(
    http: Io<Http>,
    caller: MsgraphCaller<'_>,
    calendar_id: &str,
    item_id: &str,
    today: Date,
) -> Result<CalendarItem> {
    let read = async {
        msgraph_event_held(http, caller, calendar_id, item_id).await?;
        msgraph_event_fetch(http, caller, item_id).await
    };
    let event = read
        .await
        .map_err(|err| error::read_failed(err, item_id, calendar_id))?;
    let within = read_within(None, today)?;
    let exceptions = msgraph_series_exceptions(http, caller, &event, within).await?;

    Ok(item_from(calendar_id, &event, &exceptions))
}

/// Creates the series `series` in `calendar_id`: its master, then the
/// occurrences it cancels or overrides ([`msgraph_instances_change`]).
///
/// A series whose occurrence fails to change is deleted again, so a
/// failed create leaves nothing half written.
pub(crate) async fn msgraph_event_create(
    http: Io<Http>,
    caller: MsgraphCaller<'_>,
    calendar_id: &str,
    series: &MsgraphEventSeries,
) -> Result<String> {
    let MsgraphCaller { auth, user } = caller;
    let created = graph_event_create(http, auth, user, Some(calendar_id), &series.master);
    let created = created.await?.response;

    let changed = msgraph_instances_change(http, caller, &created.id, &series.instances);
    if let Err(err) = changed.await {
        let undo = graph_event_delete(http, auth, user, &created.id).await;
        if let Err(undo) = undo {
            warn!("cannot delete the series `{}` again: {undo}", created.id);
        }
        return Err(err.context("Cannot create the occurrences of the series"));
    }

    Ok(created.id)
}

/// Replaces the series master `item` from the iCalendar `contents`,
/// sending only what changed against the server copy, refused when
/// `guard` [`conflicts`] with it.
///
/// The base is read over the range a read reads from `today`, so an
/// exception outside it is in neither and the delta leaves it be.
pub(crate) async fn msgraph_event_update(
    http: Io<Http>,
    caller: MsgraphCaller<'_>,
    item: MsgraphItemPlace<'_>,
    contents: &[u8],
    guard: MsgraphGuard<'_>,
    today: Date,
) -> Result<()> {
    let MsgraphItemPlace {
        calendar_id,
        item_id,
    } = item;
    let MsgraphCaller { auth, user } = caller;

    msgraph_event_held(http, caller, calendar_id, item_id).await?;
    let current = msgraph_event_fetch(http, caller, item_id).await?;

    let within = read_within(None, today)?;
    let exceptions = msgraph_series_exceptions(http, caller, &current, within).await?;
    let exceptions: Vec<&MsgraphEvent> = exceptions.iter().collect();
    let base = current.to_ical_series(&exceptions);

    let key = current.change_key.as_deref();
    if conflicts(guard.if_match, key, guard.read, base.as_bytes()) {
        return Err(changed(item_id));
    }

    let series = MsgraphEventSeries::update_from_ical(contents, base.as_bytes())?;
    left_out(&series.left_out);

    let updated = graph_event_update(http, auth, user, item_id, &series.master);
    updated.await.map_err(event_refusal)?;

    msgraph_instances_change(http, caller, item_id, &series.instances)
        .await
        .context("The series is updated, but not all of its occurrences")
}

/// Deletes the event `item`, the whole series for a master, refused when
/// `if_match` names a `changeKey` the event no longer has, read first.
pub(crate) async fn msgraph_event_delete(
    http: Io<Http>,
    caller: MsgraphCaller<'_>,
    item: MsgraphItemPlace<'_>,
    if_match: Option<&str>,
) -> Result<()> {
    let MsgraphItemPlace {
        calendar_id,
        item_id,
    } = item;
    let MsgraphCaller { auth, user } = caller;

    msgraph_event_held(http, caller, calendar_id, item_id).await?;

    if if_match.is_some() {
        let current = msgraph_event_fetch(http, caller, item_id).await?;
        if conflicts(if_match, current.change_key.as_deref(), None, &[]) {
            return Err(changed(item_id));
        }
    }

    let deleted = graph_event_delete(http, auth, user, item_id);
    deleted.await.map_err(event_refusal)?;
    Ok(())
}

/// A listed event with its exceptions within `within`, a series master
/// read again by its id: a listing leaves out cancelledOccurrences, which
/// Graph returns only on such a read.
async fn msgraph_event_reread(
    http: Io<Http>,
    caller: MsgraphCaller<'_>,
    event: MsgraphEvent,
    within: (Date, Date),
) -> Result<(MsgraphEvent, Vec<MsgraphEvent>)> {
    let event = match event.event_type {
        Some(MsgraphEventType::SeriesMaster) => {
            msgraph_event_fetch(http, caller, &event.id).await?
        }
        _ => event,
    };
    let exceptions = msgraph_series_exceptions(http, caller, &event, within).await?;
    Ok((event, exceptions))
}

/// Makes each change of `changes` on the instance of the series
/// `master_id` Graph lists for it: a cancelled occurrence deleted, an
/// overridden one patched.
///
/// A delete whose instance Graph does not list is done already; a patch
/// naming an occurrence the series does not have is refused.
async fn msgraph_instances_change(
    http: Io<Http>,
    caller: MsgraphCaller<'_>,
    master_id: &str,
    changes: &[MsgraphEventInstanceChange],
) -> Result<()> {
    let MsgraphCaller { auth, user } = caller;
    let params = MsgraphEventListParams {
        top: Some(PAGE_SIZE),
        select: Some(MSGRAPH_EVENT_ICAL_SELECT),
        ..Default::default()
    };

    for change in changes {
        let (start, end) = &change.window;
        let listed = graph_event_instance_list(http, auth, user, master_id, start, end, &params);
        let mut page = listed.await.map_err(event_refusal)?.response;

        let instance = loop {
            if let Some(at) = page.value.iter().position(|i| change.is_instance(i)) {
                break Some(page.value.swap_remove(at));
            }

            let Some(next) = page.next_link else {
                break None;
            };
            page = graph_event_list_from_link(http, auth, &next, None)
                .await?
                .response;
        };

        match (instance, &change.action) {
            (None, MsgraphEventInstanceAction::Delete) => {}
            (None, MsgraphEventInstanceAction::Update(_)) => bail!(
                "Series `{master_id}` has no occurrence starting at {}",
                change.original_start
            ),
            (Some(instance), MsgraphEventInstanceAction::Delete) => {
                let deleted = graph_event_delete(http, auth, user, &instance.id);
                deleted.await.map_err(event_refusal)?;
            }
            (Some(instance), MsgraphEventInstanceAction::Update(patch)) => {
                let updated = graph_event_update(http, auth, user, &instance.id, patch);
                updated.await.map_err(event_refusal)?;
            }
        }
    }

    Ok(())
}

/// Refuses an event the calendar `calendar_id` does not hold, coded
/// `event-not-found`: Graph addresses an event by its id alone, so a read,
/// an update or a delete would reach it in any calendar.
async fn msgraph_event_held(
    http: Io<Http>,
    caller: MsgraphCaller<'_>,
    calendar_id: &str,
    item_id: &str,
) -> Result<()> {
    let request = held_request(caller, calendar_id, item_id)?;

    let Err(err) = msgraph_send::<_, Value>(http, request).await else {
        return Ok(());
    };

    let err = event_refusal(err);
    match code_of::<ErrorCode>(&err) {
        Some(ErrorCode::EventNotFound) => Err(err.context(format!(
            "Item `{item_id}` not found in calendar `{calendar_id}`"
        ))),
        _ => Err(err),
    }
}

/// The `GET` of the event `item_id` through the calendar `calendar_id`,
/// its id alone selected, which Graph answers only when the calendar
/// holds the event.
fn held_request(
    caller: MsgraphCaller<'_>,
    calendar_id: &str,
    item_id: &str,
) -> Result<MsgraphRequest> {
    let mut url = Url::parse(MSGRAPH_API_BASE)?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| anyhow!("Cannot build the Graph URL of `{item_id}`"))?;
        segments.pop_if_empty();
        match caller.user {
            "me" => segments.push("me"),
            user => segments.push("users").push(user),
        };
        segments.extend(["calendars", calendar_id, "events", item_id]);
    }
    url.set_query(Some("$select=id"));

    Ok(MsgraphRequest::get(caller.auth, url))
}

/// Reads one event with everything the projection reads.
async fn msgraph_event_fetch(
    http: Io<Http>,
    caller: MsgraphCaller<'_>,
    id: &str,
) -> Result<MsgraphEvent> {
    let MsgraphCaller { auth, user } = caller;
    let select = Some(MSGRAPH_EVENT_ICAL_SELECT);
    let expand = Some(MSGRAPH_EVENT_STASH_EXPAND);
    let read = graph_event_get(http, auth, user, id, select, expand);
    Ok(read.await.map_err(event_refusal)?.response)
}

/// The exceptions of a series, read from its instances within the days
/// `within`, the second excluded, a window Graph accepts at a time; none
/// for a lone event.
async fn msgraph_series_exceptions(
    http: Io<Http>,
    caller: MsgraphCaller<'_>,
    event: &MsgraphEvent,
    within: (Date, Date),
) -> Result<Vec<MsgraphEvent>> {
    if event.event_type != Some(MsgraphEventType::SeriesMaster) {
        return Ok(Vec::new());
    }

    let MsgraphCaller { auth, user } = caller;
    let windows = event
        .recurrence
        .as_option()
        .and_then(|recurrence| recurrence.instance_windows(within));
    let Some(windows) = windows else {
        warn!(
            "series `{}` has no readable range, its exceptions are skipped",
            event.id
        );
        return Ok(Vec::new());
    };

    let params = MsgraphEventListParams {
        top: Some(PAGE_SIZE),
        select: Some(MSGRAPH_EVENT_ICAL_SELECT),
        ..Default::default()
    };

    let mut exceptions = Vec::new();
    for (start, end) in windows {
        let listed = graph_event_instance_list(http, auth, user, &event.id, &start, &end, &params);
        let mut page = listed.await.map_err(event_refusal)?.response;

        loop {
            exceptions.extend(
                page.value
                    .into_iter()
                    .filter(|instance| instance.event_type == Some(MsgraphEventType::Exception)),
            );

            let Some(next) = page.next_link else {
                break;
            };
            page = graph_event_list_from_link(http, auth, &next, None)
                .await?
                .response;
        }
    }

    unique(exceptions)
}

/// What a listed event read again ([`MsgraphBackend::reread`]) becomes in
/// a listing.
pub(crate) enum Reread {
    /// The event, with the exceptions of its series.
    Item(Box<MsgraphEvent>, Vec<MsgraphEvent>),
    /// Gone since the listing, left out.
    Gone,
    /// Unreadable, an entry beside the items.
    Entry(ItemError),
}

/// What the listed event `id` read again as `read` becomes: an event gone
/// since the listing is left out, any other failure an entry coded by it.
fn reread_outcome(id: &str, read: Result<(MsgraphEvent, Vec<MsgraphEvent>)>) -> Reread {
    match read {
        Ok((event, exceptions)) => Reread::Item(Box::new(event), exceptions),
        Err(err) if code_of(&err) == Some(ErrorCode::EventNotFound) => Reread::Gone,
        Err(err) => {
            let err = err.context(format!("Cannot read event `{id}` again"));
            Reread::Entry(error::unreadable(Some(id), err))
        }
    }
}

/// The listed events a `query` reads again, and the places of its window:
/// a window without a range is cut over the listed events before a series
/// master is read again, so a page reads its own masters alone, each
/// keeping its place.
fn listed_places(
    events: Vec<MsgraphEvent>,
    query: &CalendarItemQuery<'_>,
) -> (Vec<MsgraphEvent>, Option<Vec<String>>) {
    match (query.range, query.take) {
        (None, Some(take)) => {
            let events = window(events, query.skip, Some(take));
            let places = events.iter().map(|event| event.id.clone()).collect();
            (events, Some(places))
        }
        _ => (events, None),
    }
}

/// The listing of `query` from the `items` and the `errors` of the events
/// read again: a window cut over the listed events keeps its `places`, any
/// other is cut now, its errors named on the first window alone, since the
/// whole calendar is read for each.
fn listing(
    items: Vec<CalendarItem>,
    mut errors: Vec<ItemError>,
    places: Option<Vec<String>>,
    query: &CalendarItemQuery<'_>,
) -> CalendarItemList {
    if places.is_some() {
        return CalendarItemList {
            items,
            errors,
            places,
        };
    }

    if query.skip > 0 {
        errors.clear();
    }

    CalendarItemList {
        items: window(items, query.skip, query.take),
        errors,
        places: None,
    }
}

/// Whether a write gated on `if_match` conflicts with the event whose
/// `changeKey` is `current_key`: a moved key, unless the body `read` it
/// was read with differs from `base`, the body now, in its stamps alone
/// ([`restamped_only`]).
fn conflicts(
    if_match: Option<&str>,
    current_key: Option<&str>,
    read: Option<&[u8]>,
    base: &[u8],
) -> bool {
    let Some(expected) = if_match else {
        return false;
    };

    current_key != Some(expected) && !read.is_some_and(|read| restamped_only(read, base))
}

/// Warns of each line of a series Graph cannot hold, the write going on.
fn left_out(lines: &[String]) {
    for line in lines {
        warn!("writing the series without a line Microsoft Graph cannot hold: {line}");
    }
}

/// Projects a Graph calendar onto the shared [`Calendar`].
///
/// Graph spells an unset colour as an empty `hexColor`, which reads as
/// none, and names the account's default calendar itself.
fn calendar_from(calendar: MsgraphCalendar) -> Calendar {
    Calendar {
        name: calendar
            .name
            .as_option()
            .cloned()
            .unwrap_or_else(|| calendar.id.clone()),
        id: calendar.id,
        description: None,
        color: calendar.hex_color.filter(|color| !color.is_empty()),
        default: calendar.is_default_calendar.unwrap_or_default(),
    }
}

/// Projects an event and the exceptions of its series onto the shared
/// [`CalendarItem`], its contents synthesized by the projection.
fn item_from(calendar_id: &str, event: &MsgraphEvent, exceptions: &[MsgraphEvent]) -> CalendarItem {
    let exceptions: Vec<&MsgraphEvent> = exceptions.iter().collect();
    CalendarItem {
        id: event.id.clone(),
        calendar_id: calendar_id.to_owned(),
        etag: event.change_key.clone(),
        contents: event.to_ical_series(&exceptions).into_bytes(),
        stand_in: None,
        windowed: None,
    }
}

/// Drops the events a page boundary repeated, Graph overlapping
/// consecutive `nextLink` pages; one id read at two revisions is an error.
fn unique(events: Vec<MsgraphEvent>) -> Result<Vec<MsgraphEvent>> {
    let mut seen = BTreeMap::new();
    let mut unique = Vec::with_capacity(events.len());

    for event in events {
        match seen.get(&event.id) {
            None => {
                seen.insert(event.id.clone(), event.change_key.clone());
                unique.push(event);
            }
            Some(change_key) if *change_key == event.change_key => {}
            Some(_) => bail!(
                "Event `{}` was listed twice at different revisions by Microsoft Graph",
                event.id
            ),
        }
    }

    Ok(unique)
}

/// Whether `a` and `b` hold one iCalendar but for their `DTSTAMP` and
/// `LAST-MODIFIED` lines, compared unfolded (RFC 5545 3.1).
fn restamped_only(a: &[u8], b: &[u8]) -> bool {
    fn lines(ical: &[u8]) -> Vec<String> {
        String::from_utf8_lossy(ical)
            .replace("\r\n ", "")
            .replace("\r\n\t", "")
            .lines()
            .filter(|line| {
                let name = line.split([':', ';']).next().unwrap_or_default();
                !name.eq_ignore_ascii_case("DTSTAMP") && !name.eq_ignore_ascii_case("LAST-MODIFIED")
            })
            .map(str::to_owned)
            .collect()
    }

    lines(a) == lines(b)
}

/// The refusal of a write whose `--if-match` names a `changeKey` the event
/// no longer has, read before the write: Graph takes no `If-Match`.
fn changed(item_id: &str) -> Error {
    let message = format!("Item `{item_id}` changed on Microsoft Graph since it was read");
    CodedError::new(ErrorCode::PreconditionFailed, message).into()
}

/// The code of a Graph refusal in an error chain: Graph's
/// `ErrorQuotaExceeded` or a 507 is `quota-exceeded`, a 429
/// `rate-limited`, a 403 `permission-denied`, a 412 `precondition-failed`,
/// and `ErrorFolderExists`, Exchange keeping one calendar per name,
/// `calendar-duplicate`.
pub(crate) fn refusal_code(cause: &(dyn std::error::Error + 'static)) -> Option<ErrorCode> {
    let err = cause.downcast_ref::<MsgraphSendError>()?.api()?;

    match (err.status, err.code.as_str()) {
        (_, "ErrorQuotaExceeded") | (507, _) => Some(ErrorCode::QuotaExceeded),
        (_, "ErrorFolderExists") => Some(ErrorCode::CalendarDuplicate),
        (429, _) => Some(ErrorCode::RateLimited),
        (403, _) => Some(ErrorCode::PermissionDenied),
        (412, _) => Some(ErrorCode::PreconditionFailed),
        _ => None,
    }
}

/// Today's date in UTC, the day [`HORIZON_YEARS`] counts from.
fn today() -> Date {
    Timestamp::now().to_zoned_datetime(TimeZone::UTC).date()
}

/// Whether a listed event may have an occurrence within `days`, as
/// [`range_days`] reads them: false only for a series whose recurrence
/// range ends before the first or starts on or after the second.
fn reaches(event: &MsgraphEvent, (from, to): (Option<Date>, Option<Date>)) -> bool {
    if event.event_type != Some(MsgraphEventType::SeriesMaster) {
        return true;
    }

    let bounds = event.recurrence.as_option().and_then(|r| r.bounds());
    let Some((start, end)) = bounds else {
        return true;
    };

    let ended = matches!((end, from), (Some(end), Some(from)) if end < from);
    let later = matches!(to, Some(to) if start >= to);
    !ended && !later
}

/// The days `range` lists, the second excluded, a day wider either side
/// for the zones, a side it leaves open `None`.
fn range_days(range: Option<&CalendarTimeRange>) -> Result<(Option<Date>, Option<Date>)> {
    let day = |stamp: Option<&String>| -> Result<Option<Date>> {
        let Some(stamp) = stamp else {
            return Ok(None);
        };
        let day = stamp
            .get(..8)
            .and_then(|day| Date::strptime("%Y%m%d", day).ok())
            .with_context(|| format!("Cannot read the day of `{stamp}`"))?;
        Ok(Some(day))
    };

    // NOTE: a range's days are UTC ones and an event's those of its own
    // zone, so an instance a day past either side may still list.
    let from = match day(range.and_then(|range| range.start.as_ref()))? {
        Some(from) => Some(from.checked_sub(1.day())?),
        None => None,
    };
    let to = match day(range.and_then(|range| range.end.as_ref()))? {
        Some(to) => Some(to.checked_add(1.day())?),
        None => None,
    };

    Ok((from, to))
}

/// The days a series is read for exceptions within, as `instance_windows`
/// takes them, the second excluded: those `range` lists, a day wider
/// either side for the zones, a side it leaves open, or no range at all,
/// reaching [`HORIZON_YEARS`] from today.
fn read_within(range: Option<&CalendarTimeRange>, today: Date) -> Result<(Date, Date)> {
    let (from, to) = range_days(range)?;

    let years = HORIZON_YEARS.years();
    let from = match from {
        Some(from) => from,
        None => to.unwrap_or(today).min(today).checked_sub(years)?,
    };
    let to = match to {
        Some(to) => to,
        None => from.max(today).checked_add(years)?,
    };

    Ok((from, to))
}

/// The refusal of a Graph error in a chain, for the `msgraph` commands:
/// the status, `error.code` and `error.message` of what Graph answered.
pub(crate) fn refusal(cause: &(dyn std::error::Error + 'static)) -> Option<Refusal> {
    let err = cause.downcast_ref::<MsgraphSendError>()?.api()?;

    Some(Refusal {
        status: Some(err.status),
        reason: Some(err.code.clone()).filter(|code| !code.is_empty()),
        message: err.message.clone(),
        code: None,
        retry_after: err.retry_after.map(|delay| delay.as_secs()),
    })
}

#[cfg(test)]
mod tests {
    use std::{future::Future, pin::pin};

    use chrono::NaiveDate;
    use io_free::{
        buffer::ReadBufferNone,
        io::Io,
        pump::{Pump, PumpState},
    };
    use io_http::{
        coroutine::{Http, HttpOutput, HttpYield},
        rfc9110::{request::HttpRequest, response::HttpResponse, status::HttpStatusCode},
    };
    use io_msgraph::v1::{
        rest::users::{
            calendars::MsgraphCalendar,
            events::{MsgraphEvent, ical::MsgraphEventSeries},
        },
        send::{MsgraphApiError, MsgraphSendError},
    };
    use jiff::{ToSpan, civil::Date, tz::TimeZone};
    use pimalaya_cli::error::{ErrorReport, code_of, with_code};
    use secrecy::SecretString;
    use serde_json::json;

    use crate::{
        error::{ErrorCode, code, existing_calendar},
        msgraph::{
            backend::{
                MsgraphCaller, MsgraphGuard, MsgraphItemPlace, Reread, calendar_from, changed,
                conflicts, item_from, listed_places, listing, msgraph_event_create,
                msgraph_event_delete, msgraph_event_read, msgraph_event_update, range_days,
                reaches, read_within, refusal_code, reread_outcome, restamped_only, unique,
            },
            client::event_refusal,
        },
        shared::{
            event::Event,
            item::{CalendarItemQuery, CalendarTimeRange},
        },
    };

    /// Drives `coroutine` by hand over io-http's `Http`, each request it
    /// sends answered with the next of `replies`, and returns its output
    /// with the requests it sent, in order.
    fn drive<F: Future>(coroutine: F, replies: Vec<HttpResponse>) -> (F::Output, Vec<HttpRequest>) {
        let coroutine = pin!(coroutine);
        let mut pump = Pump::<Http, _, _>::new(coroutine, ReadBufferNone::default());
        let mut replies = replies.into_iter();
        let mut sent = Vec::new();

        let output = loop {
            match pump.resume() {
                PumpState::Yielded {
                    request: HttpYield::Send(params),
                    answer,
                } => {
                    sent.push(params.request);
                    let reply = replies.next().expect("a reply for each request");
                    answer.reply(HttpOutput::Send(Ok(reply)));
                }
                PumpState::Yielded { .. } => panic!("a request other than a send"),
                PumpState::Complete(output) => break output,
            }
        };

        assert!(replies.next().is_none(), "a reply left unasked");
        (output, sent)
    }

    /// A JSON response of `status` carrying `body`.
    fn answer(status: u16, body: &str) -> HttpResponse {
        HttpResponse {
            status: HttpStatusCode(status),
            version: String::from("HTTP/1.1"),
            headers: vec![(
                String::from("content-type"),
                String::from("application/json"),
            )],
            body: body.as_bytes().to_vec(),
        }
    }

    /// The method and the path of each request.
    fn lines(sent: &[HttpRequest]) -> Vec<String> {
        let line = |request: &HttpRequest| format!("{} {}", request.method, request.url.path());
        sent.iter().map(line).collect()
    }

    /// A Graph error envelope.
    fn envelope(code: &str) -> String {
        format!(r#"{{"error":{{"code":"{code}","message":"Refused"}}}}"#)
    }

    /// The refusal Graph answers with `status`, naming `code`, as
    /// io-msgraph reads it.
    fn refusal(status: u16, code: &str) -> MsgraphSendError {
        let body = envelope(code);
        let err = MsgraphApiError::parse(status, [], body.as_bytes());
        MsgraphSendError::Api(Box::new(err))
    }

    /// The token and the owner every coroutine test sends.
    fn auth() -> SecretString {
        SecretString::from("Bearer made-up")
    }

    /// An event of `id` at the version `change_key`.
    fn event(id: &str, change_key: &str) -> MsgraphEvent {
        MsgraphEvent {
            id: id.into(),
            change_key: Some(change_key.into()),
            ..Default::default()
        }
    }

    /// An event parsed from what Graph answers.
    fn parsed(json: &str) -> MsgraphEvent {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn an_event_repeated_across_pages_lists_once() {
        let events = vec![event("A", "1"), event("B", "1"), event("B", "1")];
        let ids: Vec<String> = unique(events)
            .unwrap()
            .into_iter()
            .map(|event| event.id)
            .collect();

        assert_eq!(ids, ["A", "B"]);
    }

    #[test]
    fn an_event_repeated_at_another_revision_is_refused() {
        assert!(unique(vec![event("A", "1"), event("A", "2")]).is_err());
    }

    /// An unset colour, which Graph spells `""`, reads as none, and the
    /// calendar Graph names the default is the default.
    #[test]
    fn an_unset_colour_is_none_and_the_default_is_graphs() {
        let calendar =
            |json: &str| calendar_from(serde_json::from_str::<MsgraphCalendar>(json).unwrap());

        let default =
            calendar(r#"{"id":"A","name":"Calendar","hexColor":"","isDefaultCalendar":true}"#);
        assert_eq!(default.color, None);
        assert!(default.default);

        let other = calendar(r##"{"id":"B","name":"Other","hexColor":"#ff0000"}"##);
        assert_eq!(other.color.as_deref(), Some("#ff0000"));
        assert!(!other.default);
    }

    /// A weekly series cancelling its second occurrence (an EXDATE) and
    /// moving its third (an override).
    const SERIES: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\n\
        BEGIN:VEVENT\r\nUID:s@example.org\r\nDTSTAMP:20261101T000000Z\r\n\
        DTSTART:20261102T090000Z\r\nDTEND:20261102T093000Z\r\n\
        RRULE:FREQ=WEEKLY;COUNT=4\r\nEXDATE:20261109T090000Z\r\nSUMMARY:Standup\r\n\
        END:VEVENT\r\nBEGIN:VEVENT\r\nUID:s@example.org\r\nDTSTAMP:20261101T000000Z\r\n\
        RECURRENCE-ID:20261116T090000Z\r\nDTSTART:20261116T100000Z\r\n\
        DTEND:20261116T103000Z\r\nSUMMARY:Standup moved\r\nEND:VEVENT\r\n\
        END:VCALENDAR\r\n";

    /// A series is created as its master, then its cancelled occurrence
    /// deleted and its overridden one patched through the instances Graph
    /// lists, where the master alone was written.
    #[test]
    fn a_series_creates_its_exceptions() {
        let series = MsgraphEventSeries::create_from_ical(SERIES.as_bytes()).unwrap();
        let auth = auth();
        let caller = MsgraphCaller {
            auth: &auth,
            user: "me",
        };
        let second = r#"{"value":[{"id":"I2","originalStart":"2026-11-09T09:00:00Z"}]}"#;
        let third = r#"{"value":[{"id":"I3","originalStart":"2026-11-16T09:00:00Z"}]}"#;
        let replies = vec![
            answer(201, r#"{"id":"M"}"#),
            answer(200, second),
            answer(204, ""),
            answer(200, third),
            answer(200, r#"{"id":"I3"}"#),
        ];

        let create = msgraph_event_create(Io::new(), caller, "cal", &series);
        let (created, sent) = drive(create, replies);

        assert_eq!(created.unwrap(), "M");
        assert_eq!(
            lines(&sent),
            [
                "POST /v1.0/me/calendars/cal/events",
                "GET /v1.0/me/events/M/instances",
                "DELETE /v1.0/me/events/I2",
                "GET /v1.0/me/events/M/instances",
                "PATCH /v1.0/me/events/I3",
            ]
        );
    }

    /// An occurrence that fails to change deletes the series again, so a
    /// failed create leaves no master without its exceptions.
    #[test]
    fn a_series_whose_exception_fails_is_deleted_again() {
        let series = MsgraphEventSeries::create_from_ical(SERIES.as_bytes()).unwrap();
        let auth = auth();
        let caller = MsgraphCaller {
            auth: &auth,
            user: "me",
        };
        let second = r#"{"value":[{"id":"I2","originalStart":"2026-11-09T09:00:00Z"}]}"#;
        let replies = vec![
            answer(201, r#"{"id":"M"}"#),
            answer(200, second),
            answer(403, &envelope("ErrorAccessDenied")),
            answer(204, ""),
        ];

        let create = msgraph_event_create(Io::new(), caller, "cal", &series);
        let (created, sent) = drive(create, replies);

        let err = created.unwrap_err();
        assert_eq!(code(&err), Some(ErrorCode::PermissionDenied), "{err:#}");
        assert_eq!(
            lines(&sent).last().map(String::as_str),
            Some("DELETE /v1.0/me/events/M")
        );
    }

    #[test]
    fn a_refusal_carries_its_code() {
        let cases = [
            (403, "ErrorAccessDenied", ErrorCode::PermissionDenied),
            (507, "ErrorQuotaExceeded", ErrorCode::QuotaExceeded),
            (400, "ErrorQuotaExceeded", ErrorCode::QuotaExceeded),
            (429, "ApplicationThrottled", ErrorCode::RateLimited),
            (
                412,
                "ErrorIrresolvableConflict",
                ErrorCode::PreconditionFailed,
            ),
        ];

        for (status, reason, expected) in cases {
            let err = refusal(status, reason);
            assert_eq!(refusal_code(&err), Some(expected), "{status} {err}");
        }

        let err = refusal(500, "ErrorInternalServerError");
        assert_eq!(refusal_code(&err), None, "{err}");
    }

    /// A calendar created under a name the mailbox holds is a duplicate:
    /// Exchange keeps one calendar per name, answering `ErrorFolderExists`.
    #[test]
    fn a_calendar_named_twice_is_a_duplicate() {
        let err = refusal(409, "ErrorFolderExists");
        assert_eq!(refusal_code(&err), Some(ErrorCode::CalendarDuplicate));

        let err = existing_calendar("Work", err);
        assert_eq!(code(&err), Some(ErrorCode::CalendarDuplicate), "{err:#}");
        assert_eq!(
            err.to_string(),
            "Cannot create calendar `Work`: it exists already"
        );
        assert!(err.chain().count() > 1, "{err:#}");
    }

    #[test]
    fn an_event_graph_does_not_hold_is_not_found() {
        for (status, reason) in [(404, "ErrorItemNotFound"), (400, "ErrorInvalidIdMalformed")] {
            let err = event_refusal(refusal(status, reason));
            assert_eq!(code(&err), Some(ErrorCode::EventNotFound), "{err:#}");
        }

        let err = event_refusal(refusal(400, "ErrorInvalidRequest"));
        assert_eq!(code(&err), None, "{err:#}");
    }

    /// A series master the server refuses to read again is an entry coded
    /// by the refusal, and one gone since the listing (404) is left out
    /// with none; a later window names no entry.
    #[test]
    fn a_refused_reread_is_an_entry_and_a_gone_one_is_left_out() {
        let denied = Err(event_refusal(refusal(403, "ErrorAccessDenied")));
        let Reread::Entry(entry) = reread_outcome("S1", denied) else {
            panic!("an entry");
        };
        assert_eq!(entry.id.as_deref(), Some("S1"));
        assert_eq!(entry.code, Some(ErrorCode::PermissionDenied));
        assert_eq!(entry.error, "Cannot read event `S1` again");
        assert_eq!(
            entry.sources,
            ["Microsoft Graph API returned HTTP 403 (ErrorAccessDenied): Refused"]
        );

        let gone = Err(event_refusal(refusal(404, "ErrorItemNotFound")));
        assert!(matches!(reread_outcome("S2", gone), Reread::Gone));

        let read = Ok((event("L", "k1"), Vec::new()));
        assert!(matches!(reread_outcome("L", read), Reread::Item(..)));

        let later = CalendarItemQuery {
            skip: 1,
            ..Default::default()
        };
        let listed = listing(Vec::new(), vec![entry], None, &later);
        assert!(listed.errors.is_empty(), "{:?}", listed.errors);
    }

    /// A series whose recurrence range ends before the range listed, or
    /// starts after it, is neither read again nor its instances listed.
    #[test]
    fn a_series_out_of_the_range_is_not_read_again() {
        let master = |range: &str| {
            parsed(&format!(
                r#"{{"id":"S","changeKey":"k1","type":"seriesMaster",
                   "start":{{"dateTime":"2026-11-02T09:00:00","timeZone":"UTC"}},
                   "end":{{"dateTime":"2026-11-02T09:30:00","timeZone":"UTC"}},
                   "recurrence":{{"pattern":{{"type":"weekly","interval":1,
                   "daysOfWeek":["monday"]}},"range":{range}}}}}"#
            ))
        };
        let ended = master(r#"{"type":"endDate","startDate":"2024-01-01","endDate":"2024-12-30"}"#);
        let later = master(r#"{"type":"noEnd","startDate":"2030-01-07"}"#);
        let current = master(r#"{"type":"noEnd","startDate":"2026-11-02"}"#);

        let from = NaiveDate::from_ymd_opt(2026, 11, 16);
        let range = CalendarTimeRange::from_days_in(from, from, &TimeZone::UTC)
            .unwrap()
            .unwrap();
        let days = range_days(Some(&range)).unwrap();

        assert!(!reaches(&ended, days));
        assert!(!reaches(&later, days));
        assert!(reaches(&current, days));
        assert!(reaches(&event("L", "k1"), days));
    }

    /// A write the server refuses prints its code in the failure object,
    /// its text and its sources as before.
    #[test]
    fn a_refused_write_prints_its_code_in_the_failure_object() {
        let err = event_refusal(refusal(403, "ErrorAccessDenied")).context("Delete event `E1`");
        let text = format!("{err:#}");

        let err = with_code(err, code);
        assert_eq!(format!("{err:#}"), text);

        let json = serde_json::to_value(ErrorReport::<ErrorCode>::from(err)).unwrap();
        assert_eq!(json["code"], "permission-denied", "{json}");
        assert_eq!(json["error"], "Delete event `E1`", "{json}");
        assert_eq!(
            json["sources"],
            json!(["Microsoft Graph API returned HTTP 403 (ErrorAccessDenied): Refused"]),
            "{json}"
        );
    }

    /// CAL-9: an event of another calendar is not found in the one named:
    /// the probe through the calendar answers 404 and ends the read, the
    /// update and the delete, nothing else asked.
    #[test]
    fn an_event_of_another_calendar_is_not_found() {
        let auth = auth();
        let caller = MsgraphCaller {
            auth: &auth,
            user: "me",
        };
        let item = MsgraphItemPlace {
            calendar_id: "cal",
            item_id: "E1",
        };
        let guard = MsgraphGuard {
            if_match: None,
            read: None,
        };
        let today = Date::constant(2026, 11, 16);
        let missing = || vec![answer(404, &envelope("ErrorItemNotFound"))];
        let probe = ["GET /v1.0/me/calendars/cal/events/E1"];

        let read = msgraph_event_read(Io::new(), caller, "cal", "E1", today);
        let (read, sent) = drive(read, missing());
        let read = read.unwrap_err();
        assert_eq!(lines(&sent), probe);

        let update = msgraph_event_update(Io::new(), caller, item, SERIES.as_bytes(), guard, today);
        let (update, sent) = drive(update, missing());
        let update = update.unwrap_err();
        assert_eq!(lines(&sent), probe);

        let delete = msgraph_event_delete(Io::new(), caller, item, None);
        let (delete, sent) = drive(delete, missing());
        let delete = delete.unwrap_err();
        assert_eq!(lines(&sent), probe);
        assert_eq!(sent[0].url.query(), Some("$select=id"));

        for err in [read, update, delete] {
            assert_eq!(code_of(&err), Some(ErrorCode::EventNotFound), "{err:#}");
            assert!(
                format!("{err:#}").contains("not found in calendar `cal`"),
                "{err:#}"
            );
        }
    }

    /// Exchange moves a `changeKey` by itself after a create, restamping
    /// the event alone: against calendula's own read, a moved key whose
    /// body differs only in `DTSTAMP` and `LAST-MODIFIED` is no conflict,
    /// and one whose summary moved too, or any moved key against a
    /// `--if-match`, is one.
    #[test]
    fn a_restamped_event_is_no_conflict_against_its_own_read() {
        let at = |key: &str, subject: &str, stamp: &str| {
            let event = parsed(&format!(
                r#"{{"id":"E1","changeKey":"{key}","subject":"{subject}",
                "lastModifiedDateTime":"2026-11-18T19:55:{stamp}Z",
                "start":{{"dateTime":"2026-12-01T09:00:00","timeZone":"UTC"}},
                "end":{{"dateTime":"2026-12-01T10:00:00","timeZone":"UTC"}}}}"#
            ));
            item_from("cal", &event, &[]).contents
        };
        let read = at("k1", "Standup", "26");
        let restamped = at("k2", "Standup", "27");
        let renamed = at("k2", "Retro", "27");

        assert_ne!(read, restamped);
        assert!(restamped_only(&read, &restamped));
        assert!(!restamped_only(&read, &renamed));

        assert!(!conflicts(Some("k1"), Some("k2"), Some(&read), &restamped));
        assert!(conflicts(Some("k1"), Some("k2"), Some(&read), &renamed));
        assert!(conflicts(Some("k1"), Some("k2"), None, &restamped));
        assert!(!conflicts(Some("k1"), Some("k1"), None, &renamed));
        assert!(!conflicts(None, Some("k2"), None, &renamed));
    }

    /// A version that moved since `--if-match` read it refuses the write
    /// before it is sent, coded as a 412 would be.
    #[test]
    fn a_moved_change_key_refuses_the_delete_as_a_precondition() {
        assert!(conflicts(Some("k0"), Some("k1"), None, &[]));

        let err = changed("E1");
        assert_eq!(code_of(&err), Some(ErrorCode::PreconditionFailed));
    }

    /// A weekly series with no end, started six years ago, lists this
    /// week's occurrence moved from Monday to Tuesday on Tuesday: its
    /// instances are read over the week listed, not from its start.
    #[test]
    fn an_open_series_older_than_five_years_lists_this_week_moved_occurrence() {
        let monday = Date::constant(2026, 11, 16);
        let tuesday = monday.checked_add(1.day()).unwrap();
        let next_monday = monday.checked_add(1.week()).unwrap();
        let started = monday.checked_sub(320.weeks()).unwrap();

        let master = parsed(&format!(
            r#"{{"id":"S1","changeKey":"k1","subject":"Weekly","type":"seriesMaster",
            "start":{{"dateTime":"{started}T09:00:00.0000000","timeZone":"UTC"}},
            "end":{{"dateTime":"{started}T10:00:00.0000000","timeZone":"UTC"}},
            "recurrence":{{"pattern":{{"type":"weekly","interval":1,
            "daysOfWeek":["monday"]}},"range":{{"type":"noEnd","startDate":"{started}"}}}}}}"#
        ));
        let moved = parsed(&format!(
            r#"{{"id":"S1-x","changeKey":"k1","subject":"Weekly moved",
            "type":"exception","seriesMasterId":"S1",
            "originalStart":"{monday}T09:00:00Z",
            "start":{{"dateTime":"{tuesday}T09:00:00.0000000","timeZone":"UTC"}},
            "end":{{"dateTime":"{tuesday}T10:00:00.0000000","timeZone":"UTC"}}}}"#
        ));

        let stamp = |day: Date| format!("{}T000000Z", day.strftime("%Y%m%d"));
        let range = CalendarTimeRange {
            start: Some(stamp(monday)),
            end: Some(stamp(next_monday)),
        };

        let today = monday.checked_add(2.days()).unwrap();
        let (from, to) = read_within(Some(&range), today).unwrap();
        assert!(from <= monday && next_monday <= to, "{from} to {to}");
        assert!(from > started, "{from}");

        let item = item_from("cal", &master, &[moved]);
        let days: Vec<String> = Event::occurrences(&item, Some(&range))
            .into_iter()
            .map(|event| event.wire_start)
            .collect();
        let tuesday = tuesday.strftime("%Y%m%d").to_string();
        assert!(
            matches!(&days[..], [day] if day.starts_with(&tuesday)),
            "{days:?}"
        );
    }

    /// One window of a series the server refuses makes that series an
    /// entry coded by the refusal, the other events listed beside it.
    #[test]
    fn a_refused_window_lists_the_other_events_beside_the_error() {
        let refused = Err(event_refusal(refusal(403, "ErrorAccessDenied")));
        let Reread::Entry(entry) = reread_outcome("S1", refused) else {
            panic!("an entry");
        };
        assert_eq!(entry.id.as_deref(), Some("S1"));
        assert_eq!(entry.code, Some(ErrorCode::PermissionDenied));

        let lone = item_from("cal", &event("L", "k1"), &[]);
        let listed = listing(vec![lone], vec![entry], None, &CalendarItemQuery::default());
        let ids: Vec<&str> = listed.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["L"]);
        assert_eq!(listed.errors.len(), 1);
    }

    /// A window of `take` places past `skip`.
    fn window_of(skip: usize, take: usize) -> CalendarItemQuery<'static> {
        CalendarItemQuery {
            skip,
            take: Some(take),
            ..Default::default()
        }
    }

    /// CAL-9: a window without a range is cut before a series master is
    /// read again, so a master past the page is never requested.
    #[test]
    fn a_graph_page_reads_its_own_masters() {
        let events = vec![event("L1", "k1"), event("L2", "k1"), event("S1", "k1")];

        let (kept, places) = listed_places(events, &window_of(0, 2));
        let ids: Vec<&str> = kept.iter().map(|event| event.id.as_str()).collect();
        assert_eq!(ids, ["L1", "L2"]);
        assert_eq!(places, Some(vec![String::from("L1"), String::from("L2")]));
    }

    /// A master the server refuses to read again keeps its place, its entry
    /// on its own page, so the pages of 1 item show each event once.
    #[test]
    fn an_unreadable_master_keeps_its_place_and_no_event_shifts() {
        let listed = || vec![event("S1", "k1"), event("L1", "k1")];

        let (kept, places) = listed_places(listed(), &window_of(0, 2));
        assert_eq!(kept.len(), 2);
        let refused = Err(event_refusal(refusal(403, "ErrorAccessDenied")));
        let Reread::Entry(entry) = reread_outcome("S1", refused) else {
            panic!("an entry");
        };
        let lone = item_from("cal", &kept[1], &[]);
        let first = listing(vec![lone], vec![entry], places, &window_of(0, 2)).into_page(Some(1));
        assert!(first.items.is_empty(), "{:?}", first.items);
        assert!(first.more);
        let [entry] = &first.errors[..] else {
            panic!("{:?}", first.errors);
        };
        assert_eq!(entry.id.as_deref(), Some("S1"));
        assert_eq!(entry.code, Some(ErrorCode::PermissionDenied));

        let (kept, places) = listed_places(listed(), &window_of(1, 2));
        let lone = item_from("cal", &kept[0], &[]);
        let second = listing(vec![lone], Vec::new(), places, &window_of(1, 2)).into_page(Some(1));
        let ids: Vec<&str> = second.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["L1"]);
        assert!(!second.more);
        assert!(second.errors.is_empty(), "{:?}", second.errors);
    }
}
