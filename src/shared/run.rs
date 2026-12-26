//! # Run
//!
//! What a unified command runs on the session's client ([`Client`]): one
//! method per capability, run through io-pim's [`PimRun`] on the one
//! backend the client holds.
//!
//! An id the backend can address nothing by is refused before anything
//! connects, as is a capability it does not serve ([`Client::require`]).
//! Inside an MCP server without `--allow-send`, a write reaching an item
//! that names an attendee is refused here, before it reaches the backend.

use anyhow::Result;
#[cfg(feature = "pimdir")]
use anyhow::bail;
use io_pim::{
    backends::PimBackends,
    calendar::{
        PimEventAddParams, PimEventDeleteParams, PimEventListParams, PimEventScope,
        PimEventUpdateParams,
    },
    capability::PimCapability,
    collection::{
        PimCollectionCreateParams, PimCollectionDeleteParams, PimCollectionListParams,
        PimCollectionUpdateParams, PimItemAddParams, PimItemDeleteParams, PimItemGetParams,
        PimItemUpdateParams, PimNote,
    },
    error::{self as pim, PimError},
    run::PimRun,
};
#[cfg(feature = "pimdir")]
use io_pim::{calendar::PimEventSearchParams, collection::PimItemSearchParams};
#[cfg(feature = "pimdir")]
use io_pimdir::client::pim::{PimdirItemDomain, PimdirPimError};
use log::warn;
use pimalaya_cli::error::CodedError;

use crate::{
    app::App,
    capability,
    client::Client,
    config::pim::AccountBackend,
    error::{
        code::ErrorCode,
        note,
        pim::{report, worded},
    },
    mcp::sending_closed,
    shared::{
        arg::SendUpdates,
        calendar::{Calendar, CalendarDiff},
        ical::invites,
        item::{CalendarItem, CalendarItemPage, CalendarItemQuery},
    },
};
#[cfg(feature = "caldav")]
use crate::{backend::Backend, caldav};
#[cfg(feature = "pimdir")]
use crate::{
    client::{endpoint, opened},
    error::pim::item_errors,
    pimdir::{
        error::{UNWRITABLE_CALENDAR, failure},
        index::search_clock,
        search::page_limit,
    },
    shared::event::{
        page::event_of,
        search::{EventSearch, EventSearchPage},
    },
};

impl Client {
    /// Fails with `capability-missing` when the backend does not serve one
    /// of `capabilities`, before anything connects.
    pub fn require(&self, capabilities: &[PimCapability]) -> Result<()> {
        capability::require(self.backend, &self.configured, capabilities)
    }

    /// The name of the backend the client holds, as `--backend` takes it.
    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    /// Whether the backend queues a write for a sync to push rather than
    /// make it on the server (pimdir), so a write is confirmed as queued.
    pub fn queues_writes(&self) -> bool {
        self.backend_name() == "pimdir"
    }

    /// Runs `run` on the App and the backend once it is ready
    /// ([`Client::ready`]), its failure reported in calendula's words, what
    /// the backend did before it logged as of the calendar or the item
    /// `id`.
    fn run<T>(
        &mut self,
        id: Option<&str>,
        run: impl FnOnce(&mut App<'static>, &mut PimBackends<AccountBackend>) -> pim::Result<T>,
    ) -> Result<T> {
        #[cfg(bindings)]
        self.ready(self.backend)?;

        let backend = self.backend;
        let failed = |err: PimError| {
            note::log(backend, id, err.notes());
            report(worded(backend, err))
        };
        run(&mut self.app, &mut self.backends.pim).map_err(failed)
    }

    /// Refuses, before anything connects, a calendar id the backend cannot
    /// address and, when the call names one, an item id: on CalDAV one out
    /// of the home set, coded as a calendar or an item the server does not
    /// hold.
    #[cfg_attr(not(feature = "caldav"), allow(unused_variables))]
    fn check_ids(&self, calendar_id: &str, item_id: Option<&str>) -> Result<()> {
        match self.backend {
            #[cfg(feature = "caldav")]
            Backend::Caldav => match item_id {
                Some(id) => caldav::check::check_item_id(calendar_id, id),
                None => caldav::check::check_calendar_id(calendar_id),
            },
            _ => Ok(()),
        }
    }

    /// Refuses, before anything connects, the id of a calendar to create
    /// the backend cannot address: on CalDAV, where the id is the
    /// collection's URL segment, one out of the home set.
    #[cfg_attr(not(feature = "caldav"), allow(unused_variables))]
    fn check_new_id(&self, id: Option<&str>) -> Result<()> {
        match (self.backend, id) {
            #[cfg(feature = "caldav")]
            (Backend::Caldav, Some(id)) => caldav::check::check_new_calendar_id(id),
            _ => Ok(()),
        }
    }

    /// Refuses, inside an MCP server without `--allow-send`, to `verb` an
    /// item whose `contents` or stored copy `item_id` names an attendee,
    /// whom the server or a sync may notify.
    ///
    /// The contents are checked first, so a refused document costs no
    /// read; the stored copy costs one.
    fn refuse_invitations(
        &mut self,
        verb: &str,
        calendar_id: &str,
        item_id: Option<&str>,
        contents: Option<&[u8]>,
    ) -> Result<()> {
        if !sending_closed() {
            return Ok(());
        }

        let mut invited = contents.is_some_and(invites);

        if !invited && let Some(item_id) = item_id {
            invited = invites(&self.get_item(calendar_id, item_id)?.contents);
        }

        if invited {
            let message = format!(
                "Cannot {verb} an item naming an attendee (ATTENDEE) without --allow-send: the \
                 server or a sync may notify them"
            );
            return Err(CodedError::new(ErrorCode::SendingClosed, message).into());
        }

        Ok(())
    }

    /// Refuses, inside an MCP server without `--allow-send`, to delete the
    /// calendar `calendar_id` while one of its items names an attendee, or
    /// cannot be read to tell: deleting the calendar deletes the item.
    fn refuse_held_invitations(&mut self, calendar_id: &str) -> Result<()> {
        if !sending_closed() {
            return Ok(());
        }

        let listed = self.list_items(calendar_id, None, None, Default::default())?;
        let unread = !listed.errors.is_empty();

        if unread || listed.items.iter().any(|item| invites(&item.contents)) {
            let message = format!(
                "Cannot delete calendar `{calendar_id}` holding an item that names an attendee \
                 (ATTENDEE), or one that cannot be read to tell, without --allow-send: the \
                 server or a sync may notify them"
            );
            return Err(CodedError::new(ErrorCode::SendingClosed, message).into());
        }

        Ok(())
    }

    /// Lists every calendar available to the active account.
    pub fn list_calendars(&mut self) -> Result<Vec<Calendar>> {
        let params = PimCollectionListParams;
        let listed = self.run(None, |app, backends| app.calendar_list(backends, &params))?;
        let calendars = listed.collections.into_iter().map(Calendar::from);
        Ok(calendars.collect())
    }

    /// Refuses, on pimdir, the one backend queuing its writes, a create
    /// naming the calendar `id` the store holds already, coded
    /// `calendar-duplicate` before the capability check refuses the create
    /// itself; every other backend answers on the create, and a store it
    /// cannot open leaves the refusal to that check.
    #[cfg(feature = "pimdir")]
    pub fn check_new_calendar(&mut self, id: &str) -> Result<()> {
        if !self.queues_writes() {
            return Ok(());
        }

        if self.open(self.backend).is_ok()
            && let Ok(session) = endpoint!(self, Pimdir).and_then(opened)
        {
            let checked = session.check_new_collection(PimdirItemDomain::Calendar, id);
            return match checked {
                Err(PimdirPimError::AccountAmbiguous { .. }) => Ok(()),
                checked => checked.map_err(failure),
            };
        }

        Ok(())
    }

    /// Creates a calendar under `id`, with a name and optional decorations.
    ///
    /// Returns the identifier the backend actually assigned: `id` wherever
    /// it lets the caller name a collection, one it derives when `id` is
    /// `None`, a server-minted one elsewhere, which a warning tells.
    pub fn create_calendar(
        &mut self,
        id: Option<&str>,
        name: &str,
        description: Option<&str>,
        color: Option<&str>,
    ) -> Result<String> {
        self.check_new_id(id)?;

        let params = PimCollectionCreateParams {
            id,
            name,
            description,
            color,
        };
        let created = self.run(None, |app, backends| app.calendar_create(backends, &params))?;

        if created.notes.contains(&PimNote::ColorDropped) {
            let color = color.unwrap_or_default();
            let id = &created.id;
            warn!("the server did not keep the colour {color} of calendar `{id}`");
        }
        if let Some(renamed) = note::renamed(self.backend, id, &created.id) {
            warn!("{renamed}");
        }
        note::log(self.backend, Some(&created.id), &created.notes);

        Ok(created.id)
    }

    /// Applies a partial update to the calendar `id`, preserving the fields
    /// left as `None` in `patch`.
    ///
    /// The capability check lets an update of nothing through, which pimdir
    /// refuses once its store is open.
    pub fn update_calendar(&mut self, id: &str, patch: CalendarDiff) -> Result<()> {
        self.check_ids(id, None)?;

        #[cfg(feature = "pimdir")]
        if self.queues_writes() {
            self.open(self.backend)?;
            bail!(UNWRITABLE_CALENDAR);
        }

        let params = PimCollectionUpdateParams {
            id,
            name: patch.name.as_deref(),
            description: patch.description.as_ref().map(Option::as_deref),
            color: patch.color.as_ref().map(Option::as_deref),
        };
        self.run(Some(id), |app, backends| {
            app.calendar_update(backends, &params)
        })?;
        Ok(())
    }

    /// Deletes the calendar `id` and every item it contains.
    pub fn delete_calendar(&mut self, id: &str) -> Result<()> {
        self.check_ids(id, None)?;
        self.refuse_held_invitations(id)?;

        let params = PimCollectionDeleteParams { id };
        self.run(Some(id), |app, backends| {
            app.calendar_delete(backends, &params)
        })?;
        Ok(())
    }

    /// Lists one page of the items of `calendar_id` narrowed by `query`,
    /// saying whether an item follows it.
    ///
    /// The page is the 1-indexed `page`, the first by default, of
    /// `page_size` items, every item when the size is `None` or zero. A
    /// window or a `UID` is asked of a listing taking every item alone.
    ///
    /// The backend may answer more than a window or a `UID` asks: the
    /// caller expands the series and compares.
    pub fn list_items(
        &mut self,
        calendar_id: &str,
        page: Option<u32>,
        page_size: Option<u32>,
        query: CalendarItemQuery<'_>,
    ) -> Result<CalendarItemPage> {
        self.check_ids(calendar_id, None)?;

        let take = page_size.filter(|size| *size > 0).map(|size| size as usize);
        let before = page.unwrap_or(1).max(1) as usize - 1;

        let scope = match (take, query.range, query.uid) {
            (None, Some(range), _) => PimEventScope::Window(range.window()?),
            (None, None, Some(uid)) => PimEventScope::Uid(uid),
            _ => PimEventScope::Page {
                skip: before.saturating_mul(take.unwrap_or_default()),
                take,
            },
        };

        let params = PimEventListParams {
            calendar: calendar_id,
            kind: query.kind,
            scope,
        };
        let listed = self.run(Some(calendar_id), |app, backends| {
            app.event_list(backends, &params)
        })?;
        note::log(self.backend, Some(calendar_id), &listed.notes);
        Ok(CalendarItemPage::from(listed))
    }

    /// Fetches the item `item_id` from `calendar_id`.
    pub fn get_item(&mut self, calendar_id: &str, item_id: &str) -> Result<CalendarItem> {
        self.check_ids(calendar_id, Some(item_id))?;

        let params = PimItemGetParams {
            collection: calendar_id,
            id: item_id,
        };
        let read = self.run(Some(item_id), |app, backends| {
            app.event_get(backends, &params)
        })?;
        note::log(self.backend, Some(item_id), &read.notes);
        Ok(CalendarItem::from(read.item))
    }

    /// Stores raw iCalendar bytes as a new item, returning the id assigned.
    ///
    /// `send_updates` says whom a gcal write mails; the command refuses it
    /// before reaching any other backend, which does not read it.
    pub fn create_item(
        &mut self,
        calendar_id: &str,
        contents: &[u8],
        send_updates: Option<SendUpdates>,
    ) -> Result<String> {
        self.check_ids(calendar_id, None)?;
        self.refuse_invitations("create", calendar_id, None, Some(contents))?;

        let name = self.new_resource_name(contents);
        let params = PimEventAddParams {
            item: PimItemAddParams {
                collection: calendar_id,
                contents,
            },
            name: name.as_deref(),
            send_updates: send_updates.map(Into::into),
        };
        let added = self.run(None, |app, backends| app.event_add(backends, &params))?;
        note::log(self.backend, Some(&added.id), &added.notes);
        Ok(added.id)
    }

    /// The name proposed for the resource of a new item holding `contents`,
    /// on CalDAV, the one backend taking one.
    #[cfg_attr(not(feature = "caldav"), allow(unused_variables))]
    fn new_resource_name(&self, contents: &[u8]) -> Option<String> {
        match self.backend {
            #[cfg(feature = "caldav")]
            Backend::Caldav => Some(format!("{}.ics", caldav::name::new_resource_name(contents))),
            _ => None,
        }
    }

    /// Replaces the contents of `item_id` inside `calendar_id`.
    ///
    /// `if_match` is the entity tag to gate the write on, `None` overwriting
    /// unconditionally. `send_updates` is read by gcal alone, as on
    /// [`create_item`](Self::create_item). `read` is the body `if_match`
    /// was read with when calendula's own read gave it, `None` for the
    /// caller's `--if-match`, read by msgraph alone.
    pub fn update_item(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        contents: &[u8],
        if_match: Option<&str>,
        read: Option<&[u8]>,
        send_updates: Option<SendUpdates>,
    ) -> Result<()> {
        self.check_ids(calendar_id, Some(item_id))?;
        self.refuse_invitations("update", calendar_id, Some(item_id), Some(contents))?;

        let params = PimEventUpdateParams {
            item: PimItemUpdateParams {
                collection: calendar_id,
                id: item_id,
                contents,
                if_match,
                read,
            },
            send_updates: send_updates.map(Into::into),
        };
        let updated = self.run(Some(item_id), |app, backends| {
            app.event_update(backends, &params)
        })?;
        note::log(self.backend, Some(item_id), &updated.notes);
        Ok(())
    }

    /// Deletes `item_id` from `calendar_id`.
    ///
    /// `if_match` gates the delete as it gates
    /// [`update_item`](Self::update_item); a backend with no such guard
    /// refuses it rather than pretending the check happened. `send_updates`
    /// is read by gcal alone, as on [`create_item`](Self::create_item).
    pub fn delete_item(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        if_match: Option<&str>,
        send_updates: Option<SendUpdates>,
    ) -> Result<()> {
        self.check_ids(calendar_id, Some(item_id))?;
        self.refuse_invitations("delete", calendar_id, Some(item_id), None)?;

        let params = PimEventDeleteParams {
            item: PimItemDeleteParams {
                collection: calendar_id,
                id: item_id,
                if_match,
            },
            send_updates: send_updates.map(Into::into),
        };
        let deleted = self.run(Some(item_id), |app, backends| {
            app.event_delete(backends, &params)
        })?;
        note::log(self.backend, Some(item_id), &deleted.notes);
        Ok(())
    }

    /// Searches the account's events for `search`, the page asked.
    ///
    /// Its days are read in the local time zone.
    #[cfg(feature = "pimdir")]
    pub fn search_events(&mut self, search: &EventSearch) -> Result<EventSearchPage> {
        let size = page_limit(&self.account, search.page_size);
        let zone = search_clock().zone;

        let params = PimEventSearchParams {
            search: PimItemSearchParams {
                query: &search.query,
                collection: search.calendar.as_deref(),
                size: Some(size as usize),
                page: search.page.unwrap_or(1) as usize,
                token: search.token.as_deref(),
            },
            sort: search.sort.into(),
            zone: zone.as_deref(),
        };
        let found = self.run(None, |app, backends| app.event_search(backends, &params))?;

        Ok(EventSearchPage {
            events: found.items.into_iter().map(event_of).collect(),
            page: found.page.map(|page| page as u32),
            size,
            next_page: found.next,
            complete: found.complete,
            errors: item_errors(found.errors),
        })
    }
}
