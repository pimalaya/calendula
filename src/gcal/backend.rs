//! # Google Calendar backend
//!
//! The Google Calendar adapter for the shared cross-protocol client,
//! projecting [`io_gcal`]'s API v3 resources onto calendula's shared types.
//! A calendar is a calendar list entry and an item an event of it, keeping
//! the event id the API returned, verbatim.
//!
//! Google splits a calendar across two resources: the calendar carries the
//! title and the description, the per-user calendar list entry the colour,
//! so an update touches whichever of the two the patch names.
//!
//! Because the server owns the query, a [`CalendarTimeRange`] is pushed down
//! as the `timeMin` and `timeMax` parameters of `events.list` rather than
//! applied locally, and the listing walks `nextPageToken` only as far as the
//! requested window reaches.
//!
//! A series is written as its master, its EXDATEs among its recurrence
//! lines, then each override through the instance Google lists for it,
//! merged onto it and updated. What Google cannot hold (an override with a
//! RANGE, lines past what it stores) is left out with a warning naming it.
//!
//! [`CalendarTimeRange`]: crate::shared::item::CalendarTimeRange

use anyhow::{Context, Error, Result, anyhow, bail};
use ical::component::IcalComponentKind;
use io_free::{io::Io, run::Run};
use io_gcal::v3::{
    client::{GcalRun, GcalSession},
    rest::{
        calendar_list::{
            GcalCalendarListEntry, list::GcalCalendarListEntryListParams,
            patch::gcal_calendar_list_entry_patch,
        },
        calendars::{GcalCalendar, insert::gcal_calendar_insert},
        events::{
            GcalEvent, GcalEventStatus, GcalSendUpdates,
            delete::gcal_event_delete,
            ical::GcalEventSeries,
            import::{GcalEventImportParams, gcal_event_import},
            insert::{GcalEventInsertParams, gcal_event_insert},
            instances::{GcalEventInstanceListParams, gcal_event_instance_list},
            list::{GcalEventListParams, gcal_event_list},
            update::{GcalEventUpdateParams, gcal_event_update},
        },
    },
};
use io_http::coroutine::Http;
use log::warn;
use pimalaya_cli::error::CodedError;
use pimalaya_config::secret::SecretResolver;
use secrecy::SecretString;

use crate::{
    app::remote::App,
    config::GcalConfig,
    error::{ErrorCode, event_not_found, read_failed},
    gcal::{
        client::{connect, invalid_event, item_refusal},
        render::rfc3339,
    },
    shared::{
        arg::SendUpdates,
        calendar::{Calendar, CalendarDiff},
        client::window,
        item::{CalendarItem, CalendarItemList, CalendarItemQuery},
    },
};

/// How many events to ask for per page, Google's own listing default.
const PAGE_SIZE: u32 = 250;

/// The shared-API glue over a connected Google Calendar client.
pub struct GcalBackend {
    app: App<'static>,
    session: GcalSession,
}

impl GcalBackend {
    /// Connects to the Calendar API with the configured bearer token.
    ///
    /// The token is resolved through `resolver`, so an account naming
    /// one credential command from several of its backends spawns it once.
    pub fn new(config: GcalConfig, resolver: &mut SecretResolver) -> Result<Self> {
        let (app, session) = connect(&config, resolver)?;
        Ok(Self { app, session })
    }

    /// Lists every calendar of the user's calendar list.
    ///
    /// Walks the pagination to the end: a calendar list is small and the
    /// unified API returns it whole.
    pub fn list_calendars(&mut self) -> Result<Vec<Calendar>> {
        let mut calendars = Vec::new();
        let mut page_token: Option<String> = None;

        loop {
            let params = GcalCalendarListEntryListParams {
                page_token: page_token.as_deref(),
                ..Default::default()
            };
            let page = self
                .app
                .gcal_calendar_list_entry_list(&mut self.session, &params)?;

            calendars.extend(page.items.into_iter().map(calendar_from));

            match page.next_page_token {
                Some(next) => page_token = Some(next),
                None => break,
            }
        }

        Ok(calendars)
    }

    /// Creates a secondary calendar, then paints it when asked for a colour.
    ///
    /// Google keeps the colour on the per-user calendar list entry, and
    /// mints the id of a calendar it creates, so the requested `id` cannot
    /// be honoured: the assigned one is returned instead.
    pub fn create_calendar(
        &mut self,
        id: Option<&str>,
        name: &str,
        description: Option<&str>,
        color: Option<&str>,
    ) -> Result<String> {
        let calendar = GcalCalendar {
            summary: Some(name.to_owned()),
            description: description.map(str::to_owned),
            ..Default::default()
        };

        let Self { app, session } = self;
        app.run(|io| {
            session.run(io, async |http, auth| {
                gcal_calendar_create(http, auth, id, &calendar, color).await
            })
        })
    }

    /// Applies a partial update: title and description patch the calendar,
    /// colour patches the calendar list entry.
    ///
    /// A field a PATCH leaves out stays as it is, so a cleared description
    /// is sent empty, which Google stores as none.
    pub fn update_calendar(&mut self, id: &str, patch: CalendarDiff) -> Result<()> {
        if let Some(err) = gcal_patch_refusal(&patch) {
            return Err(err);
        }

        let color = patch.color.clone().flatten();

        if let Some(calendar) = calendar_patch(patch) {
            self.app
                .gcal_calendar_patch(&mut self.session, id, &calendar)?;
        }

        if let Some(color) = color {
            self.paint(id, &color)?;
        }

        Ok(())
    }

    /// Deletes a secondary calendar and every event it holds.
    ///
    /// Google refuses this on a primary calendar, which surfaces as its own
    /// error.
    pub fn delete_calendar(&mut self, id: &str) -> Result<()> {
        self.app.gcal_calendar_delete(&mut self.session, id)?;
        Ok(())
    }

    /// Lists the events of a calendar, projected onto iCalendar documents.
    ///
    /// A range narrows the query server-side, and the pagination stops as
    /// soon as the requested window is covered, counted in the resources
    /// the events fold into, so a page the caller never reaches is never
    /// fetched. A listing taking every item narrows to the `UID` asked
    /// for through the `iCalUID` filter, which keeps a series with its
    /// exceptions.
    pub fn list_items(
        &mut self,
        calendar_id: &str,
        query: CalendarItemQuery<'_>,
    ) -> Result<CalendarItemList> {
        // NOTE: Google models a VEVENT and nothing else, so any other
        // kind is answered without a round-trip rather than by filtering
        // a listing that could never hold one.
        if query
            .kind
            .is_some_and(|kind| kind != IcalComponentKind::VEvent)
        {
            return Ok(CalendarItemList::default());
        }

        let range = query.range;
        let time_min = range.and_then(|range| range.start.as_deref()).map(rfc3339);
        let time_max = range.and_then(|range| range.end.as_deref()).map(rfc3339);
        let wanted = query.take.map(|take| query.skip.saturating_add(take));
        let bounds = (time_min.as_deref(), time_max.as_deref());

        let mut events = Vec::new();
        let mut page_token: Option<String> = None;

        loop {
            let params = list_params(&query, bounds, page_token.as_deref());
            let current = self
                .app
                .gcal_event_list(&mut self.session, calendar_id, &params)?;

            events.extend(current.items);

            if wanted.is_some_and(|wanted| item_count(&events) >= wanted) {
                break;
            }

            match current.next_page_token {
                Some(next) => page_token = Some(next),
                None => break,
            }
        }

        let items = resources(calendar_id, &events);
        Ok(CalendarItemList {
            items: window(items, query.skip, query.take),
            errors: Vec::new(),
            places: None,
        })
    }

    /// Reads one event, with the exceptions of a series folded into it.
    pub fn get_item(&mut self, calendar_id: &str, item_id: &str) -> Result<CalendarItem> {
        let event = self
            .event(calendar_id, item_id)
            .map_err(|err| read_failed(err, item_id, calendar_id))?;

        let exceptions = self.exceptions(calendar_id, &event)?;

        Ok(item_from(
            calendar_id,
            &event,
            &exceptions.iter().collect::<Vec<_>>(),
        ))
    }

    /// The event `item_id` of `calendar_id`, `event-not-found` when Google
    /// holds none or a cancelled one: a deleted event stays as a cancelled
    /// stub its reads return and its listings leave out.
    fn event(&mut self, calendar_id: &str, item_id: &str) -> Result<GcalEvent> {
        let event = self
            .app
            .gcal_event_get(&mut self.session, calendar_id, item_id, None, None)
            .map_err(item_refusal)?;

        live_event(event, item_id)
    }

    /// The exceptions of a series: the events Google returns beside a
    /// recurring event to say one of its instances was modified.
    ///
    /// One listing filtered on the series' iCalUID returns master and
    /// exceptions, since the API offers no "children of this event" query
    /// and expanding the instances would return the occurrences the RRULE
    /// generates rather than the modifications alone.
    fn exceptions(&mut self, calendar_id: &str, event: &GcalEvent) -> Result<Vec<GcalEvent>> {
        if event.recurrence.is_empty() {
            return Ok(Vec::new());
        }

        let Some(uid) = event.ical_uid.as_deref() else {
            return Ok(Vec::new());
        };

        let mut exceptions = Vec::new();
        let mut page_token: Option<String> = None;

        loop {
            let params = GcalEventListParams {
                max_results: Some(PAGE_SIZE),
                page_token: page_token.as_deref(),
                ical_uid: Some(uid),
                ..Default::default()
            };
            let current = self
                .app
                .gcal_event_list(&mut self.session, calendar_id, &params)?;

            exceptions.extend(
                current
                    .items
                    .into_iter()
                    .filter(|listed| listed.recurring_event_id.as_deref() == event.id.as_deref()),
            );

            match current.next_page_token {
                Some(next) => page_token = Some(next),
                None => break,
            }
        }

        Ok(exceptions)
    }

    /// Creates an event from an iCalendar document.
    ///
    /// An event the account organizes and invites people to is inserted
    /// with `sendUpdates=all`, its UID sent as the `iCalUID` so it survives,
    /// for Google to mail the attendees. Any other document carrying a UID
    /// is imported, so the UID survives as the event's `iCalUID` and the
    /// resource keeps the identity it already had; one carrying none is
    /// inserted, and Google mints both ids itself.
    ///
    /// A `send_updates` given replaces the `all` of an inserted event. An
    /// import mails nobody and takes no `sendUpdates`, so asking it to
    /// mail the attendees is refused, naming the organizer.
    ///
    /// A UID the calendar already holds is refused `item-duplicate`
    /// before anything is written: an import matches on it and would
    /// overwrite that event.
    ///
    /// A series' overrides follow the master, written as its write mails;
    /// one that fails deletes the series again, so a failed create leaves
    /// nothing half written.
    pub fn create_item(
        &mut self,
        calendar_id: &str,
        contents: Vec<u8>,
        send_updates: Option<SendUpdates>,
    ) -> Result<String> {
        let series = project(&contents)?;
        let path = create_path(&series.master, calendar_id, send_updates)?;

        let Self { app, session } = self;
        app.run(|io| {
            session.run(io, async |http, auth| {
                gcal_event_create(http, auth, calendar_id, &series, path).await
            })
        })
    }

    /// Replaces an event from an iCalendar document, optionally gated on
    /// an `if_match` etag.
    ///
    /// The current server event is read first and serves as the base the
    /// projection merges onto, so the fields no iCalendar property models
    /// survive a write that would otherwise clear them.
    pub fn update_item(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        contents: Vec<u8>,
        if_match: Option<&str>,
        send_updates: Option<SendUpdates>,
    ) -> Result<()> {
        let series = project(&contents)?;
        let current = self.event(calendar_id, item_id)?;

        let event = series.master.merge(&current);
        let send_updates = send_updates.map(gcal_send_updates);
        let params = GcalEventUpdateParams {
            send_updates,
            ..Default::default()
        };

        self.app
            .gcal_event_update(
                &mut self.session,
                calendar_id,
                item_id,
                &event,
                &params,
                if_match,
            )
            .map_err(|err| invalid_event(err).unwrap_or_else(item_refusal))?;

        let Self { app, session } = self;
        let overrides = &series.instances;
        let changed = app.run(|io| {
            session.run(io, async |http, auth| {
                gcal_instances_change(http, auth, calendar_id, item_id, overrides, send_updates)
                    .await
            })
        });

        changed.context("The series is updated, but not all of its occurrences")
    }

    /// Deletes an event, optionally gated on an `if_match` etag, mailing
    /// whom `send_updates` names, Google deciding when it names nobody.
    pub fn delete_item(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        if_match: Option<&str>,
        send_updates: Option<SendUpdates>,
    ) -> Result<()> {
        let send_updates = send_updates.map(gcal_send_updates);
        self.app
            .gcal_event_delete(
                &mut self.session,
                calendar_id,
                item_id,
                send_updates,
                if_match,
            )
            .map_err(item_refusal)?;
        Ok(())
    }

    /// Sets the background colour of a calendar through its calendar list
    /// entry, the only resource carrying one.
    fn paint(&mut self, id: &str, color: &str) -> Result<()> {
        let entry = painted(color);

        self.app
            .gcal_calendar_list_entry_patch(&mut self.session, id, &entry, Some(true))?;

        Ok(())
    }
}

/// The calendar list entry setting the background colour `color`, the
/// only resource carrying one.
fn painted(color: &str) -> GcalCalendarListEntry {
    GcalCalendarListEntry {
        background_color: Some(color.to_owned()),
        ..Default::default()
    }
}

/// The refusal of a calendar update knowable before any request: a
/// cleared colour, Google calendars always carrying one.
fn gcal_patch_refusal(diff: &CalendarDiff) -> Option<Error> {
    match diff.color {
        Some(None) => Some(anyhow!(
            "Google calendars always carry a colour; set one instead"
        )),
        _ => None,
    }
}

/// The PATCH of the calendar a `diff` naming a title or a description
/// sends, none otherwise.
///
/// A field a PATCH leaves out stays as it is, so a cleared description is
/// sent empty, which Google stores as none.
fn calendar_patch(diff: CalendarDiff) -> Option<GcalCalendar> {
    if diff.name.is_none() && diff.description.is_none() {
        return None;
    }

    Some(GcalCalendar {
        summary: diff.name,
        description: diff.description.map(Option::unwrap_or_default),
        ..Default::default()
    })
}

/// The parameters of a page of a listing answering `query`, within the
/// `window` of its RFC 3339 bounds, from `page_token`.
///
/// A listing taking every item narrows to the `UID` asked for through the
/// `iCalUID` filter, which keeps a series with its exceptions; a window
/// counts every event, so it asks for no filter.
fn list_params<'a>(
    query: &CalendarItemQuery<'a>,
    window: (Option<&'a str>, Option<&'a str>),
    page_token: Option<&'a str>,
) -> GcalEventListParams<'a> {
    let (time_min, time_max) = window;

    GcalEventListParams {
        max_results: Some(PAGE_SIZE),
        page_token,
        time_min,
        time_max,
        ical_uid: query.uid.filter(|_| query.take.is_none()),
        ..Default::default()
    }
}

/// The event `item_id` as read, `event-not-found` when Google holds it as
/// a cancelled stub, what a deleted event stays as: its reads return it
/// and its listings leave it out.
fn live_event(event: GcalEvent, item_id: &str) -> Result<GcalEvent> {
    if event.status == Some(GcalEventStatus::Cancelled) {
        return Err(event_not_found(format!(
            "Google holds event `{item_id}` as cancelled, a deleted event"
        )));
    }

    Ok(event)
}

/// Creates a secondary calendar, then paints it when asked for a colour.
///
/// Google keeps the colour on the per-user calendar list entry, and mints
/// the id of a calendar it creates, so the requested `id` cannot be
/// honoured: the assigned one is returned instead. A paint that fails
/// names the calendar created, so a retry updates it rather than creating
/// a second one.
pub(crate) async fn gcal_calendar_create(
    http: Io<Http>,
    auth: &SecretString,
    id: Option<&str>,
    calendar: &GcalCalendar,
    color: Option<&str>,
) -> Result<String> {
    let created = gcal_calendar_insert(http, auth, calendar).await?;
    let created_id = created.id.unwrap_or_default();

    if let Some(id) = id.filter(|id| *id != created_id) {
        warn!("google assigned the calendar id `{created_id}`, not `{id}`");
    }

    if let Some(color) = color {
        let entry = painted(color);
        let painted = gcal_calendar_list_entry_patch(http, auth, &created_id, &entry, Some(true));
        painted.await.with_context(|| {
            format!(
                "Calendar `{created_id}` was created without its colour; set it with \
                 `calendar update {created_id} -C <COLOR>` rather than creating it again"
            )
        })?;
    }

    Ok(created_id)
}

/// Creates the event series `series` in `calendar_id` the way `path`
/// names, its overrides written after its master.
///
/// A UID the calendar already holds is refused `item-duplicate` before
/// anything is written ([`gcal_event_holding`]): an import matches on it
/// and would overwrite that event. An override that fails deletes the
/// series again, mailing as its write mails, so a failed create leaves
/// nothing half written.
pub(crate) async fn gcal_event_create(
    http: Io<Http>,
    auth: &SecretString,
    calendar_id: &str,
    series: &GcalEventSeries,
    path: CreatePath,
) -> Result<String> {
    let event = &series.master;

    if let Some(uid) = event.ical_uid.as_deref().filter(|uid| !uid.is_empty())
        && let Some(id) = gcal_event_holding(http, auth, calendar_id, uid).await?
    {
        let message = format!(
            "Calendar `{calendar_id}` already holds `{uid}` as event `{id}`; update that \
             event instead"
        );
        return Err(CodedError::new(ErrorCode::ItemDuplicate, message).into());
    }

    let (created, mails) = match path {
        CreatePath::Insert(send_updates) => {
            let params = GcalEventInsertParams {
                send_updates,
                ..Default::default()
            };
            let created = gcal_event_insert(http, auth, calendar_id, event, &params).await;
            let created = created.map_err(|err| invalid_event(err).unwrap_or_else(Into::into))?;
            (created, send_updates)
        }
        CreatePath::Import => {
            let params = GcalEventImportParams::default();
            let created = gcal_event_import(http, auth, calendar_id, event, &params).await;
            let created = created.map_err(|err| invalid_event(err).unwrap_or_else(Into::into))?;
            (created, Some(GcalSendUpdates::None))
        }
    };

    let id = created.id.unwrap_or_default();
    let changed = gcal_instances_change(http, auth, calendar_id, &id, &series.instances, mails);

    if let Err(err) = changed.await {
        let undo = gcal_event_delete(http, auth, calendar_id, &id, mails, None).await;
        if let Err(undo) = undo {
            warn!("cannot delete the series `{id}` again: {undo}");
        }
        return Err(err.context("Cannot create the occurrences of the series"));
    }

    Ok(id)
}

/// The id of the event of `calendar_id` carrying `uid`, the series master
/// when it holds one, `None` when it holds none.
///
/// A listing filtered on the `iCalUID` leaves the deleted events out, and
/// may answer an empty page before the one holding a match.
async fn gcal_event_holding(
    http: Io<Http>,
    auth: &SecretString,
    calendar_id: &str,
    uid: &str,
) -> Result<Option<String>> {
    let mut page_token: Option<String> = None;

    loop {
        let params = GcalEventListParams {
            max_results: Some(PAGE_SIZE),
            page_token: page_token.as_deref(),
            ical_uid: Some(uid),
            ..Default::default()
        };
        let current = gcal_event_list(http, auth, calendar_id, &params).await?;

        let master = current
            .items
            .iter()
            .find(|event| event.recurring_event_id.is_none())
            .or(current.items.first());

        if let Some(event) = master {
            return Ok(Some(event.id.clone().unwrap_or_default()));
        }

        match current.next_page_token {
            Some(next) => page_token = Some(next),
            None => return Ok(None),
        }
    }
}

/// Writes each override of `overrides` onto the instance of the series
/// `master_id` Google lists for it, merged onto it and gated on its etag,
/// mailing whom `send_updates` names.
///
/// An override no listing holds is cancelled already when it says so, and
/// names an occurrence the series does not have otherwise.
async fn gcal_instances_change(
    http: Io<Http>,
    auth: &SecretString,
    calendar_id: &str,
    master_id: &str,
    overrides: &[GcalEvent],
    send_updates: Option<GcalSendUpdates>,
) -> Result<()> {
    let params = GcalEventUpdateParams {
        send_updates,
        ..Default::default()
    };

    for instance in overrides {
        let original = instance
            .original_start_time
            .as_ref()
            .and_then(|start| start.date_time.as_deref().or(start.date.as_deref()))
            .unwrap_or_default();
        let Some(window) = instance.instance_window() else {
            bail!("An override of series `{master_id}` names no readable occurrence");
        };

        let listed = gcal_instance_find(http, auth, calendar_id, master_id, &window, instance);
        let Some(listed) = listed.await? else {
            if instance.status == Some(GcalEventStatus::Cancelled) {
                continue;
            }
            bail!("Series `{master_id}` has no occurrence starting at {original}");
        };

        let id = listed.id.clone().unwrap_or_default();
        let merged = instance.clone().merge(&listed);
        let etag = listed.etag.as_deref();
        let updated = gcal_event_update(http, auth, calendar_id, &id, &merged, &params, etag);
        updated
            .await
            .map_err(|err| invalid_event(err).unwrap_or_else(item_refusal))?;
    }

    Ok(())
}

/// The instance of the series `master_id` that `instance` replaces, listed
/// within `window`.
async fn gcal_instance_find(
    http: Io<Http>,
    auth: &SecretString,
    calendar_id: &str,
    master_id: &str,
    window: &(String, String),
    instance: &GcalEvent,
) -> Result<Option<GcalEvent>> {
    let mut page_token: Option<String> = None;

    loop {
        let params = GcalEventInstanceListParams {
            time_min: Some(&window.0),
            time_max: Some(&window.1),
            page_token: page_token.as_deref(),
            ..Default::default()
        };
        let page = gcal_event_instance_list(http, auth, calendar_id, master_id, &params).await;
        let page = page.map_err(item_refusal)?;

        let listed = page
            .items
            .into_iter()
            .find(|listed| instance.replaces(listed));
        if listed.is_some() {
            return Ok(listed);
        }

        match page.next_page_token {
            Some(next) => page_token = Some(next),
            None => return Ok(None),
        }
    }
}

/// Projects an iCalendar document onto the series a write sends: its
/// master and its overrides.
///
/// What Google cannot hold (lines past what it stores beside an event, an
/// override with a RANGE) is left out with a warning naming it, the write
/// going on.
fn project(contents: &[u8]) -> Result<GcalEventSeries> {
    let series = GcalEventSeries::from_ical(contents)?;

    for unit in &series.left_out {
        warn!(
            "writing the event without some of its lines, which Google cannot hold: {}",
            unit.join(" ")
        );
    }

    Ok(series)
}

/// How a create reaches Google.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum CreatePath {
    /// `events.insert`, with this `sendUpdates`.
    Insert(Option<GcalSendUpdates>),
    /// `events.import`, which mails nobody.
    Import,
}

/// How `event` is created in `calendar_id`, `send_updates` being what
/// the command was given.
///
/// An event the account invites people to is inserted mailing them, or
/// mailing whom `send_updates` names; one carrying a UID otherwise is
/// imported, and one carrying none is inserted. An import mails nobody,
/// so `all` or `external-only` asked of one with attendees is refused,
/// naming its organizer, rather than ignored.
fn create_path(
    event: &GcalEvent,
    calendar_id: &str,
    send_updates: Option<SendUpdates>,
) -> Result<CreatePath> {
    let has_uid = event.ical_uid.as_deref().is_some_and(|uid| !uid.is_empty());

    if invites(event, calendar_id) {
        let send_updates = send_updates.map_or(GcalSendUpdates::All, gcal_send_updates);
        return Ok(CreatePath::Insert(Some(send_updates)));
    }

    if !has_uid {
        return Ok(CreatePath::Insert(send_updates.map(gcal_send_updates)));
    }

    let mails = matches!(
        send_updates,
        Some(SendUpdates::All | SendUpdates::ExternalOnly)
    );

    if mails && !event.attendees.is_empty() {
        let organizer = event
            .organizer
            .as_ref()
            .and_then(|organizer| organizer.email.as_deref())
            .unwrap_or_default();

        bail!(
            "Cannot mail the attendees of an event organized by {organizer}: Google imports it \
             and mails nobody; give --send-updates none or leave it out"
        );
    }

    Ok(CreatePath::Import)
}

/// The io-gcal spelling of whom a write mails.
fn gcal_send_updates(send_updates: SendUpdates) -> GcalSendUpdates {
    match send_updates {
        SendUpdates::All => GcalSendUpdates::All,
        SendUpdates::ExternalOnly => GcalSendUpdates::ExternalOnly,
        SendUpdates::None => GcalSendUpdates::None,
    }
}

/// Whether creating `event` in `calendar_id` invites its attendees: it
/// names at least one, and either no organizer, which Google then makes
/// the account, or the calendar itself, the address of a primary calendar.
///
/// An event organized by anyone else is a copy of their invitation, or a
/// migration, and inserting it would make the account mail its guests on
/// the organizer's behalf.
fn invites(event: &GcalEvent, calendar_id: &str) -> bool {
    if event.attendees.is_empty() {
        return false;
    }

    match &event.organizer {
        None => true,
        Some(organizer) => organizer
            .email
            .as_deref()
            .is_some_and(|email| email.eq_ignore_ascii_case(calendar_id)),
    }
}

/// Projects a calendar list entry onto the shared [`Calendar`], preferring
/// the title this user gave the calendar over its own.
///
/// The user's primary calendar is the default one, and an empty
/// description, what a clear stores, is none.
fn calendar_from(entry: GcalCalendarListEntry) -> Calendar {
    let id = entry.id.unwrap_or_default();

    Calendar {
        name: entry
            .summary_override
            .or(entry.summary)
            .unwrap_or_else(|| id.clone()),
        id,
        description: entry.description.filter(|text| !text.is_empty()),
        color: entry.background_color,
        default: entry.primary.unwrap_or_default(),
    }
}

/// Folds a batch of Google events into calendar object resources.
///
/// An exception is not an item of its own: RFC 4791 4.1 keeps components
/// sharing a UID in one resource. One whose master this batch did not
/// return still files alone, since dropping it would lose a listed item.
fn resources(calendar_id: &str, events: &[GcalEvent]) -> Vec<CalendarItem> {
    let masters = masters(events);

    events
        .iter()
        .filter(|event| !folds(event, &masters))
        .map(|event| {
            let exceptions: Vec<&GcalEvent> = events
                .iter()
                .filter(|listed| {
                    event.id.is_some()
                        && listed.recurring_event_id.as_deref() == event.id.as_deref()
                })
                .collect();

            item_from(calendar_id, event, &exceptions)
        })
        .collect()
}

/// How many resources a batch of Google events folds into, counted
/// without projecting them as [`resources`] does.
fn item_count(events: &[GcalEvent]) -> usize {
    let masters = masters(events);
    let items = events.iter().filter(|event| !folds(event, &masters));
    items.count()
}

/// The ids of the series masters a batch of Google events holds.
fn masters(events: &[GcalEvent]) -> Vec<&str> {
    events
        .iter()
        .filter(|event| event.recurring_event_id.is_none())
        .filter_map(|event| event.id.as_deref())
        .collect()
}

/// Whether `event` is an exception of one of `masters`, folded into that
/// series' resource rather than filed alone.
fn folds(event: &GcalEvent, masters: &[&str]) -> bool {
    event
        .recurring_event_id
        .as_deref()
        .is_some_and(|master| masters.contains(&master))
}

/// Projects an event and the exceptions of its series onto the shared
/// [`CalendarItem`], its contents synthesized by the projection.
fn item_from(calendar_id: &str, event: &GcalEvent, exceptions: &[&GcalEvent]) -> CalendarItem {
    CalendarItem {
        id: event.id.clone().unwrap_or_default(),
        calendar_id: calendar_id.to_owned(),
        etag: event.etag.clone(),
        contents: event.to_ical_series(exceptions).into_bytes(),
        stand_in: None,
        windowed: None,
    }
}

#[cfg(test)]
mod tests {
    use std::{future::Future, pin::pin};

    use anyhow::Error;
    use io_free::{
        buffer::ReadBufferNone,
        io::Io,
        pump::{Pump, PumpState},
    };
    use io_gcal::v3::{
        rest::{
            calendar_list::GcalCalendarListEntry,
            calendars::GcalCalendar,
            events::{
                GcalEvent, GcalEventAttendee, GcalEventDateTime, GcalEventPerson, GcalSendUpdates,
            },
        },
        send::{GcalApiError, GcalSendError},
    };
    use io_http::{
        coroutine::{Http, HttpOutput, HttpYield},
        rfc9110::{request::HttpRequest, response::HttpResponse, status::HttpStatusCode},
    };
    use secrecy::SecretString;

    use crate::{
        error::{ErrorCode, code},
        gcal::{
            backend::{
                CreatePath, calendar_from, calendar_patch, create_path, gcal_calendar_create,
                gcal_event_create, gcal_patch_refusal, invites, item_count, item_from, list_params,
                live_event, project, resources,
            },
            client::{invalid_event, item_refusal, refusal_code},
        },
        shared::{
            arg::SendUpdates,
            calendar::CalendarDiff,
            event::{Event, expand::occurrences},
            item::CalendarItemQuery,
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

    /// The value of the header `name` of `request`.
    fn header<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
        let mut headers = request.headers.iter();
        let (_, value) = headers.find(|(key, _)| key.eq_ignore_ascii_case(name))?;
        Some(value.as_str())
    }

    /// The bearer every coroutine test sends.
    fn auth() -> SecretString {
        SecretString::from("Bearer made-up")
    }

    /// A Calendar error envelope of `status`, naming `reason`.
    fn envelope(status: u16, reason: &str, message: &str) -> String {
        format!(
            r#"{{"error":{{"code":{status},"message":"{message}","errors":[{{"reason":"{reason}","message":"{message}"}}]}}}}"#
        )
    }

    /// The refusal Google answers with `status`, naming `reason`, as
    /// io-gcal reads it.
    fn refusal(status: u16, reason: &str, message: &str) -> GcalSendError {
        let body = envelope(status, reason, message);
        GcalSendError::Api(Box::new(GcalApiError::parse(status, body.as_bytes())))
    }

    /// CAL-11: a refusal knowable before any request sends none.
    #[test]
    fn a_cleared_colour_is_refused_before_the_rename() {
        let patch = CalendarDiff {
            name: Some("New".into()),
            color: Some(None),
            ..Default::default()
        };

        let err = gcal_patch_refusal(&patch).unwrap();
        assert!(err.to_string().contains("colour"), "{err:#}");

        let patch = CalendarDiff {
            name: Some("New".into()),
            color: Some(Some(String::from("#123456"))),
            ..Default::default()
        };
        assert!(gcal_patch_refusal(&patch).is_none());
    }

    /// CAL-11: a calendar created then left unpainted is named, so a
    /// retry updates it rather than creating a second one: the insert,
    /// then the paint of the id Google minted.
    #[test]
    fn a_failed_paint_names_the_calendar_created() {
        let calendar = GcalCalendar {
            summary: Some(String::from("N")),
            ..Default::default()
        };
        let auth = auth();
        let replies = vec![
            answer(
                200,
                r#"{"id":"new@group.calendar.google.com","summary":"N"}"#,
            ),
            answer(400, &envelope(400, "invalid", "Invalid colour")),
        ];
        let create = gcal_calendar_create(Io::new(), &auth, None, &calendar, Some("nope"));
        let (created, sent) = drive(create, replies);

        let err = created.unwrap_err();
        assert!(
            err.to_string()
                .contains("Calendar `new@group.calendar.google.com` was created"),
            "{err:#}"
        );
        assert_eq!(
            lines(&sent),
            [
                "POST /calendar/v3/calendars",
                "PATCH /calendar/v3/users/me/calendarList/new@group.calendar.google.com",
            ]
        );

        let replies = vec![answer(200, r#"{"id":"new@group.calendar.google.com"}"#)];
        let create = gcal_calendar_create(Io::new(), &auth, None, &calendar, None);
        let (created, sent) = drive(create, replies);
        assert_eq!(created.unwrap(), "new@group.calendar.google.com");
        assert_eq!(sent.len(), 1);
    }

    #[test]
    fn a_stash_over_what_google_stores_is_written_without_the_lines_left_out() {
        let lines: Vec<String> = (0..40)
            .map(|index| format!("X-LINE-{index}:{}\r\n", "a".repeat(1000)))
            .collect();
        let calendar = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//y//EN\r\nBEGIN:VEVENT\r\n\
             UID:1@example.org\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:20260814T090000Z\r\n\
             DTEND:20260814T100000Z\r\n{}END:VEVENT\r\nEND:VCALENDAR\r\n",
            lines.concat(),
        );

        let series = project(calendar.as_bytes()).unwrap();
        let left_out = series.left_out.concat().join(" ");
        assert!(left_out.contains("X-LINE-39"), "{left_out}");

        let written = serde_json::to_string(&series.master).unwrap();
        assert!(written.contains("X-LINE-0:"), "{written}");
        assert!(!written.contains("X-LINE-39:"), "{written}");
    }

    /// An event carrying a UID the calendar holds is refused before
    /// anything is written: `events.import` would overwrite it. The
    /// `iCalUID` listing is paged past an empty page to the match.
    #[test]
    fn a_create_naming_a_held_uid_is_refused_and_imports_nothing() {
        let calendar = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//y//EN\r\nBEGIN:VEVENT\r\n\
                        UID:e1@example.org\r\nDTSTAMP:20260101T000000Z\r\n\
                        DTSTART:20260814T090000Z\r\nDTEND:20260814T100000Z\r\n\
                        SUMMARY:Another\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let held = r#"{"items":[{"id":"held1","iCalUID":"e1@example.org"}]}"#;
        let series = project(calendar.as_bytes()).unwrap();
        let auth = auth();

        let replies = vec![
            answer(200, r#"{"items":[],"nextPageToken":"2"}"#),
            answer(200, held),
        ];
        let create = gcal_event_create(Io::new(), &auth, "primary", &series, CreatePath::Import);
        let (created, sent) = drive(create, replies);

        let err = created.unwrap_err();
        assert_eq!(code(&err), Some(ErrorCode::ItemDuplicate), "{err:#}");
        assert!(err.to_string().contains("as event `held1`"), "{err}");

        assert_eq!(sent.len(), 2);
        for request in &sent {
            assert_eq!(request.method, "GET");
            let query = request.url.query().unwrap_or_default();
            assert!(query.contains("iCalUID=e1%40example.org"), "{query}");
        }
        assert!(
            sent[1]
                .url
                .query()
                .unwrap_or_default()
                .contains("pageToken=2")
        );
    }

    /// CAL-9: a search for one `UID` asks Google for it alone, where a
    /// page holds a window and so no filter.
    #[test]
    fn a_uid_search_lists_through_the_ical_uid_filter() {
        let searched = CalendarItemQuery {
            uid: Some("e1@example.org"),
            ..Default::default()
        };
        let params = list_params(&searched, (None, None), None);
        assert_eq!(params.ical_uid, Some("e1@example.org"));

        let paged = CalendarItemQuery {
            take: Some(1),
            uid: Some("e1@example.org"),
            ..Default::default()
        };
        let params = list_params(&paged, (Some("a"), Some("b")), Some("2"));
        assert_eq!(params.ical_uid, None);
        assert_eq!(params.time_min, Some("a"));
        assert_eq!(params.time_max, Some("b"));
        assert_eq!(params.page_token, Some("2"));
    }

    /// An event write answered 400 refuses the event sent, every parameter
    /// being calendula's: `event-invalid`; a calendar the write names that
    /// Google does not hold keeps no code, and a listing answered 400
    /// neither.
    #[test]
    fn an_event_write_answered_400_is_invalid() {
        let refused = || refusal(400, "timeRangeEmpty", "The specified time range is empty.");

        let err = invalid_event(refused()).unwrap();
        assert_eq!(code(&err), Some(ErrorCode::EventInvalid), "{err:#}");
        assert!(err.to_string().contains("time range is empty"), "{err}");

        let missing = invalid_event(refusal(404, "notFound", "Not Found")).unwrap_err();
        assert_eq!(code(&Error::new(missing)), None);

        assert_eq!(refusal_code(&refused()), None);
    }

    #[test]
    fn an_exception_files_with_its_master_rather_than_beside_it() {
        let event = |id: &str, master: Option<&str>| GcalEvent {
            id: Some(id.to_owned()),
            ical_uid: Some(format!("{id}@example.org")),
            recurring_event_id: master.map(str::to_owned),
            ..Default::default()
        };

        let events = vec![
            event("standup", None),
            event("standup_20260811T090000Z", Some("standup")),
            event("lunch", None),
            event("orphan_20260811T090000Z", Some("elsewhere")),
        ];

        let items = resources("personal", &events);
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();

        assert_eq!(ids, ["standup", "lunch", "orphan_20260811T090000Z"]);

        let series = String::from_utf8(items[0].contents.clone()).unwrap();
        assert_eq!(series.matches("BEGIN:VEVENT").count(), 2);
    }

    #[test]
    fn the_synthesized_document_feeds_the_shared_event_projection() {
        let at = |stamp: &str| GcalEventDateTime {
            date_time: Some(stamp.to_owned()),
            ..Default::default()
        };
        let event = GcalEvent {
            id: Some(String::from("event-1")),
            summary: Some(String::from("Stand-up")),
            start: Some(at("2026-08-14T09:00:00Z")),
            end: Some(at("2026-08-14T10:00:00Z")),
            ..Default::default()
        };

        let events = Event::project(&item_from("primary", &event, &[]));

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].summary.as_deref(), Some("Stand-up"));
        assert_eq!(events[0].start.as_deref(), Some("2026-08-14T09:00:00Z"));
        assert_eq!(events[0].end.as_deref(), Some("2026-08-14T10:00:00Z"));
    }

    /// An exception whose master the batch holds folds into it, one whose
    /// master it lacks counts alone.
    #[test]
    fn exceptions_count_with_their_master() {
        let event = |id: &str, master: Option<&str>| GcalEvent {
            id: Some(id.to_owned()),
            recurring_event_id: master.map(str::to_owned),
            ..Default::default()
        };
        let events = [
            event("a", None),
            event("a_1", Some("a")),
            event("a_2", Some("a")),
            event("b_1", Some("b")),
        ];

        assert_eq!(item_count(&events), 2);
        assert_eq!(resources("cal", &events).len(), 2);
    }

    /// An event organized by `organizer`, inviting `attendees`, carrying
    /// a UID.
    fn invitation(organizer: Option<&str>, attendees: &[&str]) -> GcalEvent {
        GcalEvent {
            ical_uid: Some(String::from("1@example.org")),
            organizer: organizer.map(|email| GcalEventPerson {
                email: Some(email.to_owned()),
                ..Default::default()
            }),
            attendees: attendees
                .iter()
                .map(|email| GcalEventAttendee {
                    email: Some((*email).to_owned()),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn send_updates_replaces_the_all_of_an_invitation() {
        let event = invitation(None, &["ann@example.org"]);
        let path = |send_updates| create_path(&event, "me@example.org", send_updates).unwrap();

        assert_eq!(path(None), CreatePath::Insert(Some(GcalSendUpdates::All)));
        assert_eq!(
            path(Some(SendUpdates::All)),
            CreatePath::Insert(Some(GcalSendUpdates::All))
        );
        assert_eq!(
            path(Some(SendUpdates::ExternalOnly)),
            CreatePath::Insert(Some(GcalSendUpdates::ExternalOnly))
        );
        assert_eq!(
            path(Some(SendUpdates::None)),
            CreatePath::Insert(Some(GcalSendUpdates::None))
        );
    }

    #[test]
    fn an_imported_invitation_mails_nobody_and_refuses_to_mail() {
        let event = invitation(Some("bob@example.org"), &["ann@example.org"]);
        let path = |send_updates| create_path(&event, "me@example.org", send_updates);

        assert_eq!(path(None).unwrap(), CreatePath::Import);
        assert_eq!(path(Some(SendUpdates::None)).unwrap(), CreatePath::Import);

        for send_updates in [SendUpdates::All, SendUpdates::ExternalOnly] {
            let err = path(Some(send_updates)).unwrap_err().to_string();
            assert!(err.contains("organized by bob@example.org"), "{err}");
        }
    }

    #[test]
    fn an_event_inviting_nobody_takes_any_send_updates() {
        let event = invitation(Some("bob@example.org"), &[]);

        for send_updates in [None, Some(SendUpdates::All), Some(SendUpdates::None)] {
            let path = create_path(&event, "me@example.org", send_updates).unwrap();
            assert_eq!(path, CreatePath::Import);
        }

        let bare = GcalEvent::default();
        assert_eq!(
            create_path(&bare, "me@example.org", None).unwrap(),
            CreatePath::Insert(None)
        );
        assert_eq!(
            create_path(&bare, "me@example.org", Some(SendUpdates::None)).unwrap(),
            CreatePath::Insert(Some(GcalSendUpdates::None))
        );
    }

    #[test]
    fn only_an_event_the_account_organizes_invites_its_attendees() {
        let event = |organizer: Option<&str>, attendees: &[&str]| GcalEvent {
            organizer: organizer.map(|email| GcalEventPerson {
                email: Some(email.to_owned()),
                ..Default::default()
            }),
            attendees: attendees
                .iter()
                .map(|email| GcalEventAttendee {
                    email: Some((*email).to_owned()),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let calendar = "me@example.org";

        assert!(invites(&event(None, &["ann@example.org"]), calendar));
        assert!(invites(
            &event(Some("me@example.org"), &["ann@example.org"]),
            calendar
        ));
        assert!(invites(
            &event(Some("Me@Example.org"), &["ann@example.org"]),
            calendar
        ));

        assert!(!invites(&event(None, &[]), calendar));
        assert!(!invites(&event(Some("me@example.org"), &[]), calendar));
        assert!(!invites(
            &event(Some("bob@example.org"), &["ann@example.org"]),
            calendar
        ));
    }

    #[test]
    fn a_refusal_carries_its_code() {
        let cases = [
            (
                403,
                "insufficientPermissions",
                "Insufficient Permission",
                Some(ErrorCode::PermissionDenied),
            ),
            (
                403,
                "rateLimitExceeded",
                "Rate Limit Exceeded",
                Some(ErrorCode::RateLimited),
            ),
            (
                403,
                "quotaExceeded",
                "Calendar usage limits exceeded.",
                Some(ErrorCode::RateLimited),
            ),
            (
                403,
                "dailyLimitExceeded",
                "Daily Limit Exceeded",
                Some(ErrorCode::RateLimited),
            ),
            (
                403,
                "dailyLimitExceededUnreg",
                "Daily Limit for Unauthenticated Use Exceeded.",
                Some(ErrorCode::PermissionDenied),
            ),
            (
                429,
                "rateLimitExceeded",
                "Too Many Requests",
                Some(ErrorCode::RateLimited),
            ),
            (
                412,
                "conditionNotMet",
                "Precondition Failed",
                Some(ErrorCode::PreconditionFailed),
            ),
            (500, "backendError", "Backend Error", None),
        ];

        for (status, reason, message, expected) in cases {
            let err = Error::new(refusal(status, reason, message));
            assert_eq!(code(&err), expected, "{status} {reason}: {err:#}");
        }
    }

    #[test]
    fn a_stale_if_match_and_a_missing_event_carry_their_code() {
        let stale = refusal(412, "conditionNotMet", "Precondition Failed");
        let err = item_refusal(stale);
        assert_eq!(code(&err), Some(ErrorCode::PreconditionFailed), "{err:#}");

        for status in [404, 410] {
            let err = item_refusal(refusal(status, "notFound", "Not Found"));
            assert_eq!(code(&err), Some(ErrorCode::EventNotFound), "{err:#}");
        }

        let err = Error::new(refusal(404, "notFound", "Not Found"));
        assert_eq!(code(&err), None, "a calendar request: {err:#}");
    }

    /// A deleted event, which Google keeps as a cancelled stub its read
    /// returns, is not found, as on every other backend.
    #[test]
    fn a_cancelled_event_is_not_found() {
        let stub = r#"{"id":"e1","status":"cancelled","iCalUID":"e1@example.org"}"#;
        let stub: GcalEvent = serde_json::from_str(stub).unwrap();

        let err = live_event(stub, "e1").unwrap_err();
        assert_eq!(code(&err), Some(ErrorCode::EventNotFound), "{err:#}");
        assert!(!format!("{err:#}").contains("Read item"), "{err:#}");

        let live: GcalEvent = serde_json::from_str(r#"{"id":"e1"}"#).unwrap();
        assert!(live_event(live, "e1").is_ok());
    }

    /// A cleared description is sent empty, a field the PATCH leaves out
    /// staying as it was, and an empty one reads as none.
    #[test]
    fn a_cleared_description_is_sent_empty() {
        let patch = CalendarDiff {
            description: Some(None),
            ..Default::default()
        };
        let calendar = calendar_patch(patch).unwrap();
        let sent = serde_json::to_string(&calendar).unwrap();
        assert!(sent.contains(r#""description":"""#), "{sent}");
        assert!(!sent.contains("summary"), "{sent}");

        let patch = CalendarDiff {
            color: Some(Some(String::from("#123456"))),
            ..Default::default()
        };
        assert!(calendar_patch(patch).is_none());

        let entry = GcalCalendarListEntry {
            id: Some(String::from("cal")),
            description: Some(String::new()),
            ..Default::default()
        };
        assert_eq!(calendar_from(entry).description, None);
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

    /// The instances page of the series `M` listing its third occurrence.
    const INSTANCES: &str = r#"{"items":[{"id":"M_20261116T090000Z","etag":"\"e3\"",
        "recurringEventId":"M","originalStartTime":{"dateTime":"2026-11-16T09:00:00Z"},
        "start":{"dateTime":"2026-11-16T09:00:00Z"},"end":{"dateTime":"2026-11-16T09:30:00Z"}}]}"#;

    /// A series is imported with its EXDATE, then its override written onto
    /// the instance Google lists for it, gated on that instance's etag; an
    /// override refused deletes the series again.
    #[test]
    fn a_series_creates_its_exceptions() {
        let series = project(SERIES.as_bytes()).unwrap();
        let auth = auth();
        let create = || gcal_event_create(Io::new(), &auth, "primary", &series, CreatePath::Import);

        let replies = vec![
            answer(200, r#"{"items":[]}"#),
            answer(200, r#"{"id":"M"}"#),
            answer(200, INSTANCES),
            answer(200, r#"{"id":"M_20261116T090000Z"}"#),
        ];
        let (created, sent) = drive(create(), replies);

        assert_eq!(created.unwrap(), "M");
        assert_eq!(
            lines(&sent),
            [
                "GET /calendar/v3/calendars/primary/events",
                "POST /calendar/v3/calendars/primary/events/import",
                "GET /calendar/v3/calendars/primary/events/M/instances",
                "PUT /calendar/v3/calendars/primary/events/M_20261116T090000Z",
            ]
        );
        let import = String::from_utf8_lossy(&sent[1].body);
        assert!(import.contains("EXDATE"), "{import}");
        let update = String::from_utf8_lossy(&sent[3].body);
        assert!(update.contains("Standup moved"), "{update}");
        assert_eq!(header(&sent[3], "If-Match"), Some("\"e3\""));

        let replies = vec![
            answer(200, r#"{"items":[]}"#),
            answer(200, r#"{"id":"M"}"#),
            answer(200, INSTANCES),
            answer(403, &envelope(403, "forbidden", "Forbidden")),
            answer(204, ""),
        ];
        let (created, sent) = drive(create(), replies);

        let err = created.unwrap_err();
        assert!(
            err.to_string()
                .contains("Cannot create the occurrences of the series"),
            "{err:#}"
        );
        assert_eq!(
            lines(&sent).last().map(String::as_str),
            Some("DELETE /calendar/v3/calendars/primary/events/M")
        );
    }

    /// A weekly series at 09:00 in Paris read from a calendar in UTC keeps
    /// 09:00 across the daylight-saving change, as Google expands it, where
    /// the projection wrote its first instant in UTC and the occurrences
    /// after the change fell at 10:00 (io-gcal 0.5.1).
    #[test]
    fn a_zoned_series_keeps_its_wall_time_across_dst() {
        let event = r#"{"id":"w","status":"confirmed","iCalUID":"w@example.org",
            "start":{"dateTime":"2027-03-15T08:00:00Z","timeZone":"Europe/Paris"},
            "end":{"dateTime":"2027-03-15T08:30:00Z","timeZone":"Europe/Paris"},
            "recurrence":["RRULE:FREQ=WEEKLY;COUNT=3"]}"#;
        let event: GcalEvent = serde_json::from_str(event).unwrap();

        let item = item_from("primary", &event, &[]);
        let contents = String::from_utf8_lossy(&item.contents).into_owned();
        assert!(
            contents.contains("DTSTART;TZID=Europe/Paris:20270315T090000"),
            "{contents}"
        );

        let starts: Vec<String> = occurrences(&item, None)
            .unwrap()
            .into_iter()
            .filter_map(|event| event.start)
            .collect();
        assert_eq!(
            starts,
            [
                "2027-03-15T09:00:00+01:00",
                "2027-03-22T09:00:00+01:00",
                "2027-03-29T09:00:00+02:00",
            ]
        );
    }

    /// The user's primary calendar is the default one, as `gcal
    /// calendars` marks it.
    #[test]
    fn the_primary_calendar_is_the_default() {
        let entry = |id: &str, primary: Option<bool>| GcalCalendarListEntry {
            id: Some(id.to_owned()),
            summary: Some(id.to_owned()),
            primary,
            ..Default::default()
        };

        assert!(calendar_from(entry("me@example.org", Some(true))).default);
        assert!(!calendar_from(entry("other", None)).default);
    }
}
