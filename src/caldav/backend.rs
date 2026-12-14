//! # CalDAV backend
//!
//! The shared-API adapter over calendula's CalDAV client ([`CaldavClient`]),
//! whose calendar home-set is already resolved. It projects RFC 4791
//! calendars and calendar object resources onto the shared types.
//!
//! Calendar and item ids are the segments the server returned, decoded
//! where io-webdav reads them back into the same segment, so an id a
//! listing showed addresses the same resource on every verb. The server
//! owns the query, so a [`CalendarTimeRange`] is pushed down as an RFC
//! 4791 `time-range` filter rather than applied locally.
//!
//! [`CalendarTimeRange`]: crate::shared::item::CalendarTimeRange

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Error, Result};
use ical::{
    component::{vevent::VEVENT, vjournal::VJOURNAL, vtodo::VTODO},
    prop::uid::UID,
    tree::cst::IcalCst,
};
use io_free::{io::Io, run::Run};
use io_http::coroutine::Http;
use io_webdav::{
    client::{WebdavRun, error::WebdavClientError},
    rfc4791::{
        calendar::{
            CaldavCalendar, CaldavCalendarPatch,
            create::caldav_calendar_create as caldav_mkcalendar,
            list::caldav_calendar_list as caldav_calendar_propfind,
        },
        item::{
            CaldavItemEntry, CaldavItemRef, read::caldav_item_read as caldav_item_get,
            update::caldav_item_update as caldav_item_put,
        },
    },
    rfc4918::{
        check_collection_id, check_resource_id, collection_path, encode_id, send::WebdavSendError,
        typed::WebdavUnreadableEntry,
    },
};
use log::warn;
use pimalaya_config::secret::SecretResolver;
use secrecy::SecretString;
use url::Url;

use crate::{
    caldav::client::{CaldavClient, connect, item_refusal, refused, rejects_item, row_code},
    config::CaldavConfig,
    error::{ErrorCode, ItemError, calendar_not_found, existing_calendar, read_failed, recoded},
    shared::{
        calendar::{Calendar, CalendarDiff},
        client::window,
        item::{CalendarItem, CalendarItemList, CalendarItemQuery},
        uuid::uuid_v4,
    },
};

/// The shared-API glue over a connected CalDAV client.
pub struct CaldavBackend {
    client: CaldavClient,
}

impl CaldavBackend {
    /// Connects and walks the discovery chain, caching the home-set.
    ///
    /// The credential is resolved through `resolver`, so an account
    /// naming one credential command from several of its backends, or
    /// reopening this one, spawns it once.
    pub fn new(config: CaldavConfig, resolver: &mut SecretResolver) -> Result<Self> {
        Ok(Self {
            client: connect(&config, resolver)?,
        })
    }

    /// Lists every calendar collection under the calendar home-set.
    pub fn list_calendars(&mut self) -> Result<Vec<Calendar>> {
        let calendars = self
            .client
            .app
            .caldav_calendar_list(&mut self.client.session)?;
        Ok(calendars.into_iter().map(calendar_from).collect())
    }

    /// Creates a calendar collection through MKCALENDAR, its URL segment
    /// `id`, else a fresh UUID: a display name may hold what a path cannot.
    pub fn create_calendar(
        &mut self,
        id: Option<&str>,
        name: &str,
        description: Option<&str>,
        color: Option<&str>,
    ) -> Result<String> {
        let id = match id {
            Some(id) => id.to_owned(),
            None => uuid_v4()?,
        };

        let calendar = CaldavCalendar {
            id: id.clone(),
            display_name: Some(name.to_owned()),
            description: description.map(str::to_owned),
            color: color.map(str::to_owned),
            ..Default::default()
        };

        let CaldavClient { app, session } = &mut self.client;
        let home = session.calendar_home_set.clone();
        let mut reports = BTreeMap::new();

        let created = app.run(|io| {
            session.run(io, async |http, base, auth, ua| {
                let home = home.as_ref().map(Url::path);
                let listing = CaldavListing {
                    base,
                    auth,
                    ua,
                    reports: &mut reports,
                };
                caldav_calendar_create(http, listing, home, &calendar).await
            })
        });

        session.calendar_reports.extend(reports);
        created?;
        Ok(id)
    }

    /// Sets and clears a calendar's properties through PROPPATCH, those
    /// the patch names alone.
    ///
    /// The colour is written first, on its own: a server may keep the
    /// rest of a PROPPATCH while it ignores a colour, so a refused colour
    /// leaves the calendar as it was.
    pub fn update_calendar(&mut self, id: &str, patch: CalendarDiff) -> Result<()> {
        if self.listed(id)?.is_none() {
            return Err(calendar_not_found(format!("Calendar `{id}` not found")));
        }

        let (colour, rest) = calendar_patches(id, patch);

        if let Some(colour) = colour {
            self.client
                .app
                .caldav_calendar_update(&mut self.client.session, &colour)
                .with_context(|| {
                    format!("Write the colour of calendar `{id}`, nothing else written")
                })?;
        }

        if let Some(rest) = rest {
            self.client
                .app
                .caldav_calendar_update(&mut self.client.session, &rest)?;
        }

        Ok(())
    }

    /// The listed calendar `id` addresses, if any ([`find_listed`]).
    fn listed(&mut self, id: &str) -> Result<Option<CaldavCalendar>, WebdavClientError> {
        let listed = self
            .client
            .app
            .caldav_calendar_list(&mut self.client.session)?;
        let home = self.client.session.calendar_home_set.as_ref();
        let home = home.ok_or(WebdavClientError::MissingCalendarHomeSet)?;

        Ok(find_listed(home.path(), id, listed))
    }

    /// Deletes a calendar collection and everything inside it.
    pub fn delete_calendar(&mut self, id: &str) -> Result<()> {
        self.client
            .app
            .caldav_calendar_delete(&mut self.client.session, id)?;
        Ok(())
    }

    /// Lists items through a `calendar-query` REPORT.
    ///
    /// A range narrows the query server-side rather than locally. Each row
    /// the server answered without the item's data is an entry, as is a
    /// listing the server truncated, on the first window alone.
    ///
    /// A window enumerates the references, cuts its places over them and
    /// fetches their bodies alone through a `calendar-multiget`, a place
    /// whose body the server refused kept beside its entry; a listing
    /// taking every item reads every body in the one REPORT.
    pub fn list_items(
        &mut self,
        calendar_id: &str,
        query: CalendarItemQuery<'_>,
    ) -> Result<CalendarItemList> {
        if let Some(take) = query.take {
            return self.list_places(calendar_id, &query, take);
        }

        let listed = self.client.app.caldav_item_list(
            &mut self.client.session,
            calendar_id,
            &comp_filter(&query),
        )?;

        let items = listed
            .items
            .into_iter()
            .map(|entry| item_from(calendar_id, entry))
            .collect();

        let errors = match query.skip {
            0 => {
                let mut errors: Vec<ItemError> =
                    listed.unreadable.into_iter().map(unreadable_row).collect();
                if listed.truncated {
                    errors.push(truncated());
                }
                errors
            }
            _ => Vec::new(),
        };

        Ok(CalendarItemList {
            items: window(items, query.skip, query.take),
            errors,
            places: None,
        })
    }

    /// The window of `take` places past `query.skip`, read through an
    /// enumeration and one `calendar-multiget` of its bodies.
    fn list_places(
        &mut self,
        calendar_id: &str,
        query: &CalendarItemQuery<'_>,
        take: usize,
    ) -> Result<CalendarItemList> {
        let listed = self.client.app.caldav_item_enum(
            &mut self.client.session,
            calendar_id,
            &comp_filter(query),
        )?;
        let places = page_places(listed.refs, query.skip, take);

        let mut errors = Vec::new();
        if listed.truncated && query.skip == 0 {
            errors.push(truncated());
        }

        if places.is_empty() {
            return Ok(CalendarItemList {
                items: Vec::new(),
                errors,
                places: Some(places),
            });
        }

        let ids: Vec<&str> = places.iter().map(String::as_str).collect();
        let fetched =
            self.client
                .app
                .caldav_item_multiget(&mut self.client.session, calendar_id, &ids)?;

        let (items, refused) = placed(calendar_id, &places, fetched.items, fetched.unreadable);
        errors.extend(refused);

        Ok(CalendarItemList {
            items,
            errors,
            places: Some(places),
        })
    }

    /// Reads one item's raw iCalendar bytes plus its entity tag.
    ///
    /// A 400 is a miss as a 404 is: a GET sends no body to refuse, and
    /// iCloud answers one to a name it does not take (`<uid>` without
    /// `.ics`), which names no item of it.
    pub fn get_item(&mut self, calendar_id: &str, item_id: &str) -> Result<CalendarItem> {
        let body = self
            .client
            .app
            .caldav_item_read(&mut self.client.session, calendar_id, item_id)
            .map_err(read_refusal)
            .map_err(|err| read_failed(err, item_id, calendar_id))?;

        Ok(CalendarItem {
            id: item_id.to_owned(),
            calendar_id: calendar_id.to_owned(),
            etag: body.etag,
            contents: body.data,
            stand_in: None,
            windowed: None,
        })
    }

    /// PUTs a new resource.
    ///
    /// A server may name the resource itself, in which case the id it
    /// reported wins over the one asked for. The PUT carries
    /// `If-None-Match: *`, so a 412 answers a name the calendar holds,
    /// derived from the same UID: `item-duplicate`.
    pub fn create_item(&mut self, calendar_id: &str, contents: Vec<u8>) -> Result<String> {
        let id = format!("{}.ics", new_resource_name(&contents));

        let created = self.client.app.caldav_item_create(
            &mut self.client.session,
            calendar_id,
            &id,
            contents,
        );

        created
            .map(|created| created.id)
            .map_err(|err| create_refusal(err, calendar_id, &id))
    }

    /// PUTs over an existing resource, gated on `if_match`, else on
    /// `If-Match: *`, so an id the calendar does not hold is refused as
    /// `event-not-found` rather than created.
    pub fn update_item(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        contents: Vec<u8>,
        if_match: Option<&str>,
    ) -> Result<()> {
        let Some(if_match) = if_match else {
            return self.update_existing(calendar_id, item_id, contents);
        };

        self.client
            .app
            .caldav_item_update(
                &mut self.client.session,
                calendar_id,
                item_id,
                contents,
                Some(if_match),
            )
            .map_err(update_error)?;
        Ok(())
    }

    /// PUTs over an existing resource given no version: `If-Match: *`,
    /// then, on a 412 to it (iCloud answers one whatever the resource),
    /// gated on the ETag a read of the resource serves. An id the calendar
    /// does not hold is refused as `event-not-found`, never created.
    fn update_existing(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        contents: Vec<u8>,
    ) -> Result<()> {
        let CaldavClient { app, session } = &mut self.client;
        let path = item_calendar_path(session.calendar_home_set.as_ref(), calendar_id, item_id)
            .map_err(update_error)?;
        let item = CaldavItemPlace {
            calendar_path: &path,
            calendar_id,
            item_id,
        };

        app.run(|io| {
            session.run(io, async |http, base, auth, ua| {
                caldav_item_update(http, base, auth, ua, item, contents).await
            })
        })
    }

    /// DELETEs a resource, gated on `if_match` when given.
    pub fn delete_item(
        &mut self,
        calendar_id: &str,
        item_id: &str,
        if_match: Option<&str>,
    ) -> Result<()> {
        self.client
            .app
            .caldav_item_delete(&mut self.client.session, calendar_id, item_id, if_match)
            .map_err(item_refusal)?;
        Ok(())
    }
}

/// What a listing run inside a coroutine needs: the session's base URL,
/// credential and user agent, and the reports each listed calendar
/// advertises, kept for the session's cache.
pub(crate) struct CaldavListing<'a> {
    /// The base URL requests are resolved against.
    pub base: &'a Url,
    /// The `Authorization` header value, none for `auth = "none"`.
    pub auth: Option<&'a SecretString>,
    /// The `User-Agent` header value.
    pub ua: &'a str,
    /// The reports each listed calendar advertises, by calendar id.
    pub reports: &'a mut BTreeMap<String, BTreeSet<String>>,
}

/// Creates `calendar` under the home set at `home` with MKCALENDAR, then,
/// when a colour was asked, reads it back from the listing of the home.
///
/// A refused MKCALENDAR is a duplicate as [`mkcalendar_duplicate`] decides,
/// the home listed to tell a 405 or a 412 apart. A server may answer a
/// MKCALENDAR as made yet drop a property it does not keep, the colour above
/// all: the calendar is made by then, so a colour missing from the listing,
/// or a listing that fails, is a warning and the create still succeeds.
pub(crate) async fn caldav_calendar_create(
    http: Io<Http>,
    listing: CaldavListing<'_>,
    home: Option<&str>,
    calendar: &CaldavCalendar,
) -> Result<()> {
    let CaldavListing {
        base,
        auth,
        ua,
        reports,
    } = listing;
    let id = calendar.id.as_str();
    let home = home.ok_or(WebdavClientError::MissingCalendarHomeSet)?;
    check_collection_id(id).map_err(WebdavClientError::from)?;

    let mkcalendar = caldav_mkcalendar(http, base, auth, ua, home, calendar).await;

    if let Err(err) = mkcalendar {
        let err = WebdavClientError::Send(err);

        let duplicate = match mkcalendar_duplicate(refused(&err)) {
            MkcalendarDuplicate::Named => true,
            MkcalendarDuplicate::IfListed => {
                let listed = caldav_calendar_propfind(http, base, auth, ua, home).await;
                matches!(remember(listed, home, id, reports), Ok(Some(_)))
            }
            MkcalendarDuplicate::No => false,
        };

        return Err(mkcalendar_refusal(duplicate, id, err));
    }

    let Some(color) = &calendar.color else {
        return Ok(());
    };

    let listed = caldav_calendar_propfind(http, base, auth, ua, home).await;

    match remember(listed, home, id, reports) {
        Ok(created) => {
            if created.and_then(|calendar| calendar.color).is_none() {
                warn!("the server did not keep the colour {color} of calendar `{id}`");
            }
        }
        Err(err) => warn!("cannot read calendar `{id}` back for its colour: {err}"),
    }

    Ok(())
}

/// The calendar `id` of a home listing, its advertised reports kept in
/// `reports` as the session's listing keeps them.
fn remember(
    listed: Result<BTreeSet<CaldavCalendar>, WebdavSendError>,
    home: &str,
    id: &str,
    reports: &mut BTreeMap<String, BTreeSet<String>>,
) -> Result<Option<CaldavCalendar>, WebdavClientError> {
    let listed = listed.map_err(WebdavClientError::Send)?;
    let advertised = listed
        .iter()
        .map(|calendar| (calendar.id.clone(), calendar.supported_reports.clone()));
    reports.extend(advertised);
    Ok(find_listed(home, id, listed))
}

/// Whether a refused MKCALENDAR names a calendar already there.
#[derive(Debug, Eq, PartialEq)]
enum MkcalendarDuplicate {
    /// The refusal says so itself.
    Named,
    /// It is, if the home listing holds the calendar.
    IfListed,
    /// It is not.
    No,
}

/// Whether the MKCALENDAR refused with `refusal` (a status and a body) is
/// a duplicate: when the server names its `DAV:resource-must-be-null`
/// precondition (RFC 4791 §5.3.1.1), or, if the listing holds the
/// calendar, when it answers 405 (RFC 4918 §9.3.1, a mapped URL) or 412: a
/// 405 alone could also be a server that makes no calendar at all, which
/// the listing tells apart.
fn mkcalendar_duplicate(refusal: Option<(u16, &str)>) -> MkcalendarDuplicate {
    match refusal {
        Some((_, body)) if body.contains("resource-must-be-null") => MkcalendarDuplicate::Named,
        Some((405 | 412, _)) => MkcalendarDuplicate::IfListed,
        _ => MkcalendarDuplicate::No,
    }
}

/// The failure of a MKCALENDAR of `id`: `calendar-duplicate` when
/// `duplicate`, the server's answer under it; the answer as it is
/// otherwise.
fn mkcalendar_refusal(duplicate: bool, id: &str, err: WebdavClientError) -> Error {
    if !duplicate {
        return err.into();
    }

    existing_calendar(id, err)
}

/// The calendar of `listed` that `id` addresses under the home set at
/// `home`, if any.
///
/// Ids compare by the path each addresses under the home set: a listed id
/// is decoded where it encodes back to the served segment, so the listed
/// `My Cal` and the served `My%20Cal` name one calendar, and a segment kept
/// as served (`a%2Fb`) is never found as `a/b`.
fn find_listed(
    home: &str,
    id: &str,
    listed: impl IntoIterator<Item = CaldavCalendar>,
) -> Option<CaldavCalendar> {
    let path = collection_path(home, id);

    listed
        .into_iter()
        .find(|calendar| collection_path(home, &calendar.id) == path)
}

/// The PROPPATCHes of `diff` on calendar `id`: the colour alone first, a
/// server ignoring it while it keeps the rest of a PROPPATCH, then the
/// name and the description, each none when the diff leaves it alone.
fn calendar_patches(
    id: &str,
    diff: CalendarDiff,
) -> (Option<CaldavCalendarPatch>, Option<CaldavCalendarPatch>) {
    let colour = diff.color.map(|color| CaldavCalendarPatch {
        id: id.to_owned(),
        color: Some(color),
        ..Default::default()
    });

    let rest = CaldavCalendarPatch {
        id: id.to_owned(),
        display_name: diff.name.map(Some),
        description: diff.description,
        ..Default::default()
    };

    let rest = (rest.display_name.is_some() || rest.description.is_some()).then_some(rest);
    (colour, rest)
}

/// The places of a window of `take` past `skip` over the references of
/// an enumeration, in its order.
fn page_places(refs: BTreeSet<CaldavItemRef>, skip: usize, take: usize) -> Vec<String> {
    let refs = refs.into_iter().skip(skip).take(take);
    refs.map(|reference| reference.id).collect()
}

/// The items and the entries of a `calendar-multiget` of `places`, both in
/// the order of the places: a body fetched for no place is left out, a
/// place answered without its data is an entry ([`unreadable_row`]), and a
/// place answered nothing an entry too ([`unanswered`]).
fn placed(
    calendar_id: &str,
    places: &[String],
    fetched: Vec<CaldavItemEntry>,
    unreadable: Vec<WebdavUnreadableEntry>,
) -> (Vec<CalendarItem>, Vec<ItemError>) {
    let mut items: Vec<CalendarItem> = fetched
        .into_iter()
        .filter(|entry| places.contains(&entry.id))
        .map(|entry| item_from(calendar_id, entry))
        .collect();
    items.sort_by_key(|item| places.iter().position(|id| *id == item.id));

    let mut refused: Vec<ItemError> = unreadable.into_iter().map(unreadable_row).collect();
    for id in places {
        let read = items.iter().any(|item| item.id == *id);
        let named = refused.iter().any(|error| error.id.as_ref() == Some(id));
        if !read && !named {
            refused.push(unanswered(id));
        }
    }
    refused.sort_by_key(|error| {
        let id = error.id.as_ref();
        places.iter().position(|place| Some(place) == id)
    });

    (items, refused)
}

/// The failure of a read: a 400 is a miss as a 404 is, a GET sending no
/// body to refuse (iCloud answers one to a name it does not take, `<uid>`
/// without `.ics`); any other is [`item_refusal`]'s.
fn read_refusal(err: WebdavClientError) -> Error {
    match err {
        WebdavClientError::Send(WebdavSendError::HttpStatus { status: 400, .. }) => {
            recoded(ErrorCode::EventNotFound, err)
        }
        err => item_refusal(err),
    }
}

/// The failure of a create of item `id` in calendar `calendar_id`: a 412
/// to its `If-None-Match: *` names a name the calendar holds, derived from
/// the same UID, so `item-duplicate`; any other is [`create_error`]'s.
fn create_refusal(err: WebdavClientError, calendar_id: &str, id: &str) -> Error {
    match err {
        WebdavClientError::Send(WebdavSendError::HttpStatus { status: 412, .. }) => {
            recoded(ErrorCode::ItemDuplicate, err).context(format!(
                "Calendar `{calendar_id}` already holds `{id}`; update that item instead"
            ))
        }
        err => create_error(err),
    }
}

/// Where an item an update addresses lives.
#[derive(Clone, Copy)]
pub(crate) struct CaldavItemPlace<'a> {
    /// The path of its calendar, with its trailing slash.
    pub calendar_path: &'a str,
    /// The id of its calendar, as the user named it.
    pub calendar_id: &'a str,
    /// Its id.
    pub item_id: &'a str,
}

/// The path of calendar `calendar_id` under the home set `home`, its id
/// and the item id `item_id` checked, as io-webdav's commands check them.
fn item_calendar_path(
    home: Option<&Url>,
    calendar_id: &str,
    item_id: &str,
) -> Result<String, WebdavClientError> {
    let home = home.ok_or(WebdavClientError::MissingCalendarHomeSet)?;
    check_collection_id(calendar_id)?;
    let path = collection_path(home.path(), calendar_id);
    check_resource_id(item_id)?;
    Ok(path)
}

/// What a 412 to an update gated on `If-Match: *` leads to, from the read
/// of the item that follows it.
#[derive(Debug)]
pub(crate) enum UpdateRetry {
    /// The item is there with this ETag: the update goes again gated on
    /// it.
    Gated(String),
    /// The item is there with no ETag to gate on: the 412 stands.
    Unversioned,
    /// The item is not there (400, 404, 410): `event-not-found`, nothing
    /// created.
    NotFound,
    /// The read failed otherwise.
    Failed(WebdavClientError),
}

/// What a 412 to `If-Match: *` leads to, from the read of the item: its
/// ETag gates the update again (iCloud answers a 412 to `If-Match: *`
/// whatever the resource), a 400, 404 or 410 names an item the calendar
/// does not hold.
pub(crate) fn after_any_refused(read: Result<Option<String>, WebdavClientError>) -> UpdateRetry {
    match read {
        Ok(Some(etag)) => UpdateRetry::Gated(etag),
        Ok(None) => UpdateRetry::Unversioned,
        Err(WebdavClientError::Send(WebdavSendError::HttpStatus {
            status: 400 | 404 | 410,
            ..
        })) => UpdateRetry::NotFound,
        Err(err) => UpdateRetry::Failed(err),
    }
}

/// PUTs `contents` over an existing item, given no version: gated on
/// `If-Match: *`, then, on a 412 to it, gated on the ETag a read of the
/// item serves ([`after_any_refused`]). An id the calendar does not hold is
/// refused as `event-not-found`, never created.
pub(crate) async fn caldav_item_update(
    http: Io<Http>,
    base: &Url,
    auth: Option<&SecretString>,
    ua: &str,
    item: CaldavItemPlace<'_>,
    contents: Vec<u8>,
) -> Result<()> {
    let CaldavItemPlace {
        calendar_path: path,
        calendar_id,
        item_id,
    } = item;

    let any = caldav_item_put(
        http,
        base,
        auth,
        ua,
        path,
        item_id,
        contents.clone(),
        Some("*"),
    );
    let refused = match any.await.map_err(WebdavClientError::Send) {
        Ok(_) => return Ok(()),
        Err(err @ WebdavClientError::Send(WebdavSendError::HttpStatus { status: 412, .. })) => err,
        Err(err) => return Err(update_error(err)),
    };

    let read = caldav_item_get(http, base, auth, ua, path, item_id).await;
    let read = read.map(|body| body.etag).map_err(WebdavClientError::Send);

    let etag = match after_any_refused(read) {
        UpdateRetry::Gated(etag) => etag,
        UpdateRetry::Unversioned => return Err(update_error(refused)),
        UpdateRetry::NotFound => {
            return Err(recoded(ErrorCode::EventNotFound, refused)
                .context(format!("Item `{item_id}` not found in `{calendar_id}`")));
        }
        UpdateRetry::Failed(err) => return Err(item_refusal(err)),
    };

    let gated = caldav_item_put(http, base, auth, ua, path, item_id, contents, Some(&etag));
    gated
        .await
        .map_err(|err| update_error(WebdavClientError::Send(err)))?;
    Ok(())
}

/// The failure of a create: [`invalid_item`]'s hint, else the server's
/// answer.
fn create_error(err: WebdavClientError) -> Error {
    invalid_item(err).unwrap_or_else(Into::into)
}

/// The failure of an update: [`invalid_item`]'s hint, else
/// [`item_refusal`]'s.
fn update_error(err: WebdavClientError) -> Error {
    invalid_item(err).unwrap_or_else(item_refusal)
}

/// A hint over the server's answer when it refuses the iCalendar written
/// ([`rejects_item`]), coded `event-invalid` by the same predicate, so the
/// two never disagree; the answer handed back otherwise.
///
/// The server's answer stays the cause, its typed error kept for the
/// readers of [`crate::error::code`].
fn invalid_item(err: WebdavClientError) -> Result<Error, WebdavClientError> {
    let WebdavClientError::Send(WebdavSendError::HttpStatus { status, body }) = &err else {
        return Err(err);
    };

    if !rejects_item(*status, body) {
        return Err(err);
    }

    Ok(Error::new(err).context(
        "The server rejected the iCalendar as invalid: calendula sends the item unchanged, \
         so the server's answer says what to fix",
    ))
}

/// The VCALENDAR child filter a listing sends.
///
/// A range narrows to VEVENT alone: RFC 4791 9.9 defines the overlap
/// test against a component's own start and end, so a VTODO or
/// VJOURNAL without them would be dropped for the wrong reason.
fn comp_filter(query: &CalendarItemQuery<'_>) -> String {
    let Some(kind) = query.kind else {
        return String::new();
    };

    // NOTE: RFC 4791 9.7.1 nests a time-range inside the component it
    // narrows, so the window travels with the kind.
    let range = query
        .range
        .map(|range| range.to_caldav_filter())
        .unwrap_or_default();

    format!("<C:comp-filter name=\"{}\">{range}</C:comp-filter>", &*kind)
}

/// Projects a CalDAV calendar onto the shared [`Calendar`].
///
/// The collection id stands in when the server sets no display name.
fn calendar_from(calendar: CaldavCalendar) -> Calendar {
    Calendar {
        name: calendar
            .display_name
            .clone()
            .unwrap_or_else(|| calendar.id.clone()),
        id: calendar.id,
        description: calendar.description,
        color: calendar.color,
        default: false,
    }
}

/// Projects a CalDAV multistatus entry onto the shared [`CalendarItem`].
fn item_from(calendar_id: &str, entry: CaldavItemEntry) -> CalendarItem {
    CalendarItem {
        id: entry.id,
        calendar_id: calendar_id.to_owned(),
        etag: entry.etag,
        contents: entry.data,
        stand_in: None,
        windowed: None,
    }
}

/// The entry of a listed item the server answered without its data: coded
/// from the row's status or the status refusing its properties, a 403
/// `permission-denied`, else `event-unreadable`; each refused property in its
/// sources.
pub(crate) fn unreadable_row(row: WebdavUnreadableEntry) -> ItemError {
    let code = row
        .status
        .into_iter()
        .chain(row.failures.iter().map(|failure| failure.status))
        .find_map(row_code)
        .unwrap_or(ErrorCode::EventUnreadable);

    let error = match row.status {
        Some(status) => format!("The server refused the item with status {status}"),
        None if !row.failures.is_empty() => String::from("The server refused the item data"),
        None => String::from("The server sent the item without its data"),
    };

    ItemError {
        id: Some(row.id),
        code: Some(code),
        error,
        sources: row.failures.iter().map(ToString::to_string).collect(),
    }
}

/// The entry of a place a `calendar-multiget` answered no row for.
fn unanswered(id: &str) -> ItemError {
    ItemError {
        id: Some(id.to_owned()),
        code: Some(ErrorCode::EventUnreadable),
        error: String::from("The server sent nothing for the item"),
        sources: Vec::new(),
    }
}

/// The entry of a listing the server truncated (a 507 row, RFC 6578
/// §3.6): no item to name and no code, the listing incomplete.
fn truncated() -> ItemError {
    ItemError {
        id: None,
        code: None,
        error: String::from("The server truncated the listing: more items exist than it returned"),
        sources: Vec::new(),
    }
}

/// Derives the resource name a create PUTs to from the item's `UID`.
///
/// The `UID` is minted through [`encode_id`], so `@` goes as `%40`: the
/// spelling servers answer in listings, and the id the create returns is
/// the one a listing gives. A content digest stands in when the bytes
/// carry none. Only a proposal: a server naming the resource itself
/// reports its choice in `Location`, which io-webdav returns instead.
fn new_resource_name(contents: &[u8]) -> String {
    let uid = IcalCst::parse(contents).ok().and_then(|cst| {
        let components = cst.components::<VEVENT>();
        let mut components = components
            .chain(cst.components::<VTODO>())
            .chain(cst.components::<VJOURNAL>());

        components
            .find_map(|component| component.prop::<UID>())
            .map(|uid| uid.0.into_owned())
    });

    match uid {
        Some(uid) if is_safe_segment(&uid) => encode_id(&uid),
        _ => format!("{:016x}", fnv1a(contents)),
    }
}

/// Whether a `UID` can name a resource: no empty value, no separator, no
/// character but `@` needing percent-encoding.
fn is_safe_segment(uid: &str) -> bool {
    !uid.is_empty()
        && uid.len() <= 128
        && uid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'))
}

/// A 64-bit FNV-1a digest, the fallback name for a `UID`-less body.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;

    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }

    hash
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        future::Future,
        pin::pin,
    };

    use ical::component::IcalComponentKind;
    use io_free::{
        buffer::ReadBufferNone,
        io::Io,
        pump::{Pump, PumpState},
    };
    use io_http::{
        coroutine::{Http, HttpOutput, HttpYield},
        rfc9110::{request::HttpRequest, response::HttpResponse, status::HttpStatusCode},
    };
    use io_webdav::{
        client::error::WebdavClientError,
        rfc4791::{
            calendar::CaldavCalendar,
            item::{CaldavItemEntry, CaldavItemRef},
        },
        rfc4918::{WebdavPropFailure, send::WebdavSendError, typed::WebdavUnreadableEntry},
    };
    use pimalaya_cli::error::{code_of, with_code};
    use url::Url;

    use crate::{
        caldav::{
            backend::{
                CaldavItemPlace, CaldavListing, MkcalendarDuplicate, UpdateRetry,
                after_any_refused, caldav_calendar_create, caldav_item_update, calendar_patches,
                comp_filter, create_error, create_refusal, find_listed, mkcalendar_duplicate,
                mkcalendar_refusal, new_resource_name, page_places, placed, read_refusal,
                truncated, unreadable_row, update_error,
            },
            client::item_refusal,
        },
        error::{ErrorCode, code, read_failed},
        shared::{
            calendar::CalendarDiff,
            item::{CalendarItemList, CalendarItemQuery, CalendarTimeRange},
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

    /// A response of `status` with `headers` and `body`.
    fn response(status: u16, headers: &[(&str, &str)], body: &str) -> HttpResponse {
        HttpResponse {
            status: HttpStatusCode(status),
            version: String::from("HTTP/1.1"),
            headers: headers
                .iter()
                .map(|(name, value)| (name.to_ascii_lowercase(), String::from(*value)))
                .collect(),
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

    /// A refusal of `status` carrying `body`, as io-webdav surfaces it.
    fn refusal(status: u16, body: &str) -> WebdavClientError {
        let body = body.to_owned();
        WebdavClientError::Send(WebdavSendError::HttpStatus { status, body })
    }

    /// The base URL every coroutine test runs on.
    fn base() -> Url {
        Url::parse("https://dav.example.org/").unwrap()
    }

    /// The calendar listing of a home holding `cal`, coloured `color`.
    fn calendars(color: Option<&str>) -> String {
        let color = color
            .map(|color| format!("<a:calendar-color>{color}</a:calendar-color>"))
            .unwrap_or_default();

        format!(
            r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="http://apple.com/ns/ical/">
  <d:response>
    <d:href>/calendars/me/cal/</d:href>
    <d:propstat>
      <d:prop>
        <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
        <d:displayname>Cal</d:displayname>
        {color}
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
</d:multistatus>"#
        )
    }

    /// Runs [`caldav_calendar_create`] on the calendar `cal` coloured
    /// `color`, each request answered with the next of `replies`.
    fn create(
        color: Option<&str>,
        replies: Vec<HttpResponse>,
    ) -> (anyhow::Result<()>, Vec<HttpRequest>) {
        let calendar = CaldavCalendar {
            id: String::from("cal"),
            display_name: Some(String::from("Cal")),
            color: color.map(str::to_owned),
            ..Default::default()
        };
        let base = base();
        let mut reports = BTreeMap::new();
        let listing = CaldavListing {
            base: &base,
            auth: None,
            ua: "calendula",
            reports: &mut reports,
        };
        let home = Some("/calendars/me/");

        drive(
            caldav_calendar_create(Io::new(), listing, home, &calendar),
            replies,
        )
    }

    /// A cleared description is removed, `Some(None)` in the patch that
    /// carries the new name beside it; no colour patch is written.
    #[test]
    fn a_cleared_description_is_removed() {
        let diff = CalendarDiff {
            name: Some(String::from("New")),
            description: Some(None),
            color: None,
        };

        let (colour, rest) = calendar_patches("cal", diff);
        let rest = rest.unwrap();

        assert!(colour.is_none());
        assert_eq!(rest.id, "cal");
        assert_eq!(rest.description, Some(None));
        assert_eq!(rest.display_name, Some(Some(String::from("New"))));
        assert_eq!(rest.color, None);
    }

    /// The colour goes first and alone, the name and the description in a
    /// patch of their own, so a server ignoring the colour fails the update
    /// before they are written; a colour alone writes one patch.
    #[test]
    fn an_ignored_colour_writes_nothing_else() {
        let diff = CalendarDiff {
            name: Some(String::from("New")),
            description: Some(Some(String::from("Text"))),
            color: Some(Some(String::from("#123456"))),
        };

        let (colour, rest) = calendar_patches("cal", diff);
        let colour = colour.unwrap();
        let rest = rest.unwrap();

        assert_eq!(colour.color, Some(Some(String::from("#123456"))));
        assert_eq!(colour.display_name, None);
        assert_eq!(colour.description, None);
        assert_eq!(rest.color, None);
        assert_eq!(rest.description, Some(Some(String::from("Text"))));

        let diff = CalendarDiff {
            color: Some(None),
            ..Default::default()
        };
        let (colour, rest) = calendar_patches("cal", diff);
        assert_eq!(colour.unwrap().color, Some(None));
        assert!(rest.is_none());
    }

    /// A colour the server drops on create is read back from the home
    /// listing and said, the calendar made: a MKCALENDAR then one PROPFIND;
    /// no colour asked, no listing.
    #[test]
    fn a_colour_dropped_on_create_is_read_back() {
        let replies = vec![response(201, &[], ""), response(207, &[], &calendars(None))];
        let (created, sent) = create(Some("#00ff00"), replies);

        created.unwrap();
        assert_eq!(
            lines(&sent),
            ["MKCALENDAR /calendars/me/cal/", "PROPFIND /calendars/me/"]
        );

        let (created, sent) = create(None, vec![response(201, &[], "")]);
        created.unwrap();
        assert_eq!(lines(&sent), ["MKCALENDAR /calendars/me/cal/"]);

        let replies = vec![response(201, &[], ""), response(500, &[], "")];
        let (created, _) = create(Some("#00ff00"), replies);
        created.unwrap();
    }

    /// A MKCALENDAR naming a calendar the server holds fails
    /// `calendar-duplicate`, the server's answer in `sources`: a body
    /// naming `resource-must-be-null` says so alone, a 405 or a 412 once
    /// the listing confirms it.
    #[test]
    fn a_calendar_created_twice_is_a_duplicate() {
        let precondition = r#"<?xml version="1.0"?>
<d:error xmlns:d="DAV:"><d:resource-must-be-null/></d:error>"#;

        assert_eq!(
            mkcalendar_duplicate(Some((403, precondition))),
            MkcalendarDuplicate::Named
        );
        assert_eq!(
            mkcalendar_duplicate(Some((405, ""))),
            MkcalendarDuplicate::IfListed
        );
        assert_eq!(
            mkcalendar_duplicate(Some((412, ""))),
            MkcalendarDuplicate::IfListed
        );
        assert_eq!(
            mkcalendar_duplicate(Some((403, ""))),
            MkcalendarDuplicate::No
        );
        assert_eq!(mkcalendar_duplicate(None), MkcalendarDuplicate::No);

        let err = with_code(mkcalendar_refusal(true, "cal", refusal(405, "")), code);
        assert_eq!(code_of(&err), Some(ErrorCode::CalendarDuplicate), "{err:#}");
        assert_eq!(
            err.to_string(),
            "Cannot create calendar `cal`: it exists already"
        );
        assert!(err.chain().count() > 1, "{err:#}");

        let replies = vec![response(405, &[], ""), response(207, &[], &calendars(None))];
        let (created, sent) = create(None, replies);
        let err = with_code(created.unwrap_err(), code);
        assert_eq!(code_of(&err), Some(ErrorCode::CalendarDuplicate), "{err:#}");
        assert_eq!(
            lines(&sent),
            ["MKCALENDAR /calendars/me/cal/", "PROPFIND /calendars/me/"]
        );

        let (created, sent) = create(None, vec![response(403, &[], precondition)]);
        let err = with_code(created.unwrap_err(), code);
        assert_eq!(code_of(&err), Some(ErrorCode::CalendarDuplicate), "{err:#}");
        assert_eq!(lines(&sent), ["MKCALENDAR /calendars/me/cal/"]);
    }

    /// A 405 the listing does not confirm is no duplicate: a server that
    /// makes no calendar answers it too.
    #[test]
    fn a_refused_mkcalendar_of_a_new_calendar_is_no_duplicate() {
        let listing = calendars(None).replace("/me/cal/", "/me/other/");
        let replies = vec![response(405, &[], ""), response(207, &[], &listing)];
        let (created, _) = create(None, replies);
        let err = with_code(created.unwrap_err(), code);

        assert_ne!(code_of(&err), Some(ErrorCode::CalendarDuplicate), "{err:#}");

        let err = with_code(mkcalendar_refusal(false, "cal", refusal(405, "")), code);
        assert_ne!(code_of(&err), Some(ErrorCode::CalendarDuplicate), "{err:#}");
    }

    /// A calendar is found by its listed id and by the segment the server
    /// serves alike; a decoded `/` would address another path, so it is not.
    #[test]
    fn a_calendar_is_found_by_either_spelling() {
        let listed = |id: &str| CaldavCalendar {
            id: id.to_owned(),
            ..Default::default()
        };
        let home = "/calendars/me/";

        for id in ["My Cal", "My%20Cal"] {
            let found = find_listed(home, id, [listed("other"), listed("My Cal")]);
            assert_eq!(
                found.map(|calendar| calendar.id).as_deref(),
                Some("My Cal"),
                "{id}"
            );
        }

        assert!(find_listed(home, "a/b", [listed("a%2Fb")]).is_none());
    }

    /// A `DAV:error` body naming the precondition `name` of `namespace`.
    fn precondition(namespace: &str, name: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?><D:error xmlns:D=\"DAV:\" xmlns:C=\"{namespace}\">\
             <C:{name}/></D:error>"
        )
    }

    const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";

    const EVENT: &[u8] = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//y//EN\r\n\
        BEGIN:VEVENT\r\nUID:e1\r\nDTSTAMP:20260101T000000Z\r\n\
        DTSTART:20260814T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn a_refused_write_carries_its_code() {
        let need_privileges = precondition("DAV:", "need-privileges");
        let quota = precondition("DAV:", "quota-not-exceeded");
        let data = precondition(CALDAV, "valid-calendar-data");

        let cases = [
            (403, "", Some(ErrorCode::PermissionDenied)),
            (
                403,
                need_privileges.as_str(),
                Some(ErrorCode::PermissionDenied),
            ),
            (403, data.as_str(), Some(ErrorCode::EventInvalid)),
            (507, "", Some(ErrorCode::QuotaExceeded)),
            (403, quota.as_str(), Some(ErrorCode::QuotaExceeded)),
            (429, "", Some(ErrorCode::RateLimited)),
            (404, "", None),
            (500, "", None),
        ];

        for (status, body, expected) in cases {
            let err = create_refusal(refusal(status, body), "cal", "e1.ics");
            assert_eq!(code(&err), expected, "{status} {body}: {err:#}");
        }
    }

    /// An iCalendar the server refuses is a matter of the item, not of
    /// rights: coded `event-invalid` under a hint, the server's answer its
    /// cause, whether the body names a precondition on the data (RFC
    /// 4791 §5.3.2.1) or the iCalendar in plain text, on a create as on an
    /// update. Another precondition carries no code.
    #[test]
    fn a_refused_icalendar_is_invalid_and_keeps_the_answer_as_its_cause() {
        let mut refusals: Vec<(u16, String)> = [
            "supported-calendar-data",
            "valid-calendar-data",
            "valid-calendar-object-resource",
            "supported-calendar-component",
        ]
        .iter()
        .map(|name| (403, precondition(CALDAV, name)))
        .collect();
        refusals.push((400, precondition(CALDAV, "valid-calendar-data")));
        refusals.push((403, String::from("Invalid iCalendar: missing DTSTART")));
        refusals.push((400, String::from("Cannot parse VCALENDAR")));

        for (status, body) in &refusals {
            for update in [false, true] {
                let err = match update {
                    false => create_error(refusal(*status, body)),
                    true => update_error(refusal(*status, body)),
                };

                assert_eq!(code(&err), Some(ErrorCode::EventInvalid), "{body}: {err:#}");
                assert!(
                    err.to_string()
                        .starts_with("The server rejected the iCalendar")
                );
                let cause = err.chain().nth(1).unwrap().to_string();
                assert!(cause.contains(&status.to_string()), "{cause}");
                let coded = code_of(&with_code(err, code));
                assert_eq!(coded, Some(ErrorCode::EventInvalid));
            }
        }

        let other = precondition(CALDAV, "max-resource-size");
        let err = create_error(refusal(403, &other));
        assert_eq!(code(&err), None, "{err:#}");
    }

    #[test]
    fn a_duplicate_uid_and_a_stale_version_carry_their_code() {
        let body = precondition(CALDAV, "no-uid-conflict");
        let conflict = WebdavClientError::Send(WebdavSendError::DuplicateUid { status: 409, body });
        let err = create_refusal(conflict, "cal", "e1.ics");
        assert_eq!(code(&err), Some(ErrorCode::ItemDuplicate), "{err:#}");

        let err = create_refusal(refusal(412, ""), "cal", "e1.ics");
        assert_eq!(code(&err), Some(ErrorCode::ItemDuplicate), "{err:#}");
        assert_eq!(
            err.to_string(),
            "Calendar `cal` already holds `e1.ics`; update that item instead"
        );
        assert!(format!("{err:#}").contains("HTTP 412"), "{err:#}");

        let err = update_error(refusal(412, ""));
        assert_eq!(code(&err), Some(ErrorCode::PreconditionFailed), "{err:#}");
    }

    /// Runs [`caldav_item_update`] on `e1.ics` of `cal`, each request
    /// answered with the next of `replies`.
    fn update(replies: Vec<HttpResponse>) -> (anyhow::Result<()>, Vec<HttpRequest>) {
        let base = base();
        let item = CaldavItemPlace {
            calendar_path: "/calendars/me/cal/",
            calendar_id: "cal",
            item_id: "e1.ics",
        };
        let coroutine =
            caldav_item_update(Io::new(), &base, None, "calendula", item, EVENT.to_vec());
        drive(coroutine, replies)
    }

    /// CAL-2: what a 412 to `If-Match: *` leads to, from the read that
    /// follows it: its ETag gates the update again, a 400, 404 or 410
    /// names an item the calendar does not hold, no ETag leaves the 412,
    /// and another failure stays the read's.
    #[test]
    fn an_update_of_a_missing_item_creates_nothing() {
        let etag = Ok(Some(String::from("e2")));
        assert!(matches!(after_any_refused(etag), UpdateRetry::Gated(etag) if etag == "e2"));
        assert!(matches!(
            after_any_refused(Ok(None)),
            UpdateRetry::Unversioned
        ));

        for status in [400, 404, 410] {
            let read = Err(refusal(status, ""));
            assert!(
                matches!(after_any_refused(read), UpdateRetry::NotFound),
                "{status}"
            );
        }

        let read = Err(refusal(500, ""));
        assert!(matches!(after_any_refused(read), UpdateRetry::Failed(_)));

        for read in [404, 410, 400] {
            let (updated, sent) = update(vec![response(412, &[], ""), response(read, &[], "")]);
            let err = updated.unwrap_err();

            assert_eq!(code(&err), Some(ErrorCode::EventNotFound), "{err:#}");
            assert!(format!("{err:#}").contains("HTTP 412"), "{err:#}");
            assert_eq!(
                lines(&sent),
                [
                    "PUT /calendars/me/cal/e1.ics",
                    "GET /calendars/me/cal/e1.ics"
                ]
            );
            assert_eq!(header(&sent[0], "If-Match"), Some("*"));
        }
    }

    /// iCloud answers 412 to `If-Match: *` over a resource it holds: the
    /// update is sent again gated on the ETag a read of it serves.
    #[test]
    fn an_update_refused_on_any_version_is_sent_again_on_the_read_one() {
        let replies = vec![
            response(412, &[], ""),
            response(200, &[("ETag", "\"e2\"")], ""),
            response(204, &[], ""),
        ];
        let (updated, sent) = update(replies);

        updated.unwrap();
        assert_eq!(
            lines(&sent),
            [
                "PUT /calendars/me/cal/e1.ics",
                "GET /calendars/me/cal/e1.ics",
                "PUT /calendars/me/cal/e1.ics",
            ]
        );
        assert_eq!(header(&sent[0], "If-Match"), Some("*"));
        assert_eq!(header(&sent[2], "If-Match"), Some("\"e2\""));

        let (updated, sent) = update(vec![response(204, &[], "")]);
        updated.unwrap();
        assert_eq!(lines(&sent), ["PUT /calendars/me/cal/e1.ics"]);
    }

    #[test]
    fn an_item_the_server_does_not_hold_is_not_found() {
        for status in [404, 410] {
            let err = read_refusal(refusal(status, ""));
            assert_eq!(code(&err), Some(ErrorCode::EventNotFound), "{err:#}");
            assert!(format!("{err:#}").contains("HTTP"), "{err:#}");
        }

        let err = item_refusal(refusal(404, ""));
        assert_eq!(code(&err), Some(ErrorCode::EventNotFound), "{err:#}");
    }

    /// iCloud answers 400, not 404, to a GET of a name without `.ics`:
    /// a read names no item then. A write answered 400 naming nothing keeps
    /// no code.
    #[test]
    fn a_read_answered_400_is_not_found_and_a_write_is_not() {
        let err = read_failed(read_refusal(refusal(400, "")), "nope", "cal");
        assert_eq!(code(&err), Some(ErrorCode::EventNotFound), "{err:#}");
        assert!(!format!("{err:#}").contains("Read item"), "{err:#}");
        assert!(format!("{err:#}").contains("HTTP 400"), "{err:#}");

        let err = update_error(refusal(400, ""));
        assert_eq!(code(&err), None, "{err:#}");
    }

    /// A row io-webdav could not read, refused whole with `status` or
    /// refusing the properties `failures`.
    fn unreadable(
        id: &str,
        status: Option<u16>,
        failures: &[(&str, u16)],
    ) -> WebdavUnreadableEntry {
        let failure = |(property, status): &(&str, u16)| WebdavPropFailure {
            status: *status,
            property: String::from(*property),
        };

        WebdavUnreadableEntry {
            id: id.to_owned(),
            href: format!("/calendars/me/cal/{id}"),
            status,
            failures: failures.iter().map(failure).collect(),
        }
    }

    /// Each row the server refused is an entry naming its item, a 403
    /// `permission-denied`, its refused properties in its sources; the
    /// truncation an entry naming no item and carrying no code.
    #[test]
    fn a_caldav_listing_names_the_rows_it_could_not_read() {
        let rows = [
            unreadable("e2.ics", Some(403), &[]),
            unreadable("e3.ics", None, &[("calendar-data", 403)]),
            unreadable("e4.ics", None, &[]),
        ];

        let entries: Vec<_> = rows
            .into_iter()
            .map(unreadable_row)
            .chain([truncated()])
            .map(|entry| (entry.id, entry.code, entry.error, entry.sources))
            .collect();

        let some = |id: &str| Some(String::from(id));
        assert_eq!(
            entries,
            [
                (
                    some("e2.ics"),
                    Some(ErrorCode::PermissionDenied),
                    String::from("The server refused the item with status 403"),
                    vec![],
                ),
                (
                    some("e3.ics"),
                    Some(ErrorCode::PermissionDenied),
                    String::from("The server refused the item data"),
                    vec![String::from("calendar-data (403)")],
                ),
                (
                    some("e4.ics"),
                    Some(ErrorCode::EventUnreadable),
                    String::from("The server sent the item without its data"),
                    vec![],
                ),
                (
                    None,
                    None,
                    String::from(
                        "The server truncated the listing: more items exist than it returned"
                    ),
                    vec![],
                ),
            ]
        );
    }

    /// The references `e1.ics` to `e4.ics` of an enumeration.
    fn references() -> BTreeSet<CaldavItemRef> {
        let reference = |n: u8| CaldavItemRef {
            id: format!("e{n}.ics"),
            href: format!("/calendars/me/cal/e{n}.ics"),
            etag: Some(n.to_string()),
        };

        (1..=4).map(reference).collect()
    }

    /// A body a `calendar-multiget` fetched for `id`.
    fn body(id: &str) -> CaldavItemEntry {
        CaldavItemEntry {
            id: id.to_owned(),
            href: format!("/calendars/me/cal/{id}"),
            etag: Some(String::from("1")),
            data: b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n".to_vec(),
        }
    }

    /// CAL-9: a window cuts its places over the references, and keeps the
    /// bodies of its own places alone, in their order.
    #[test]
    fn a_caldav_page_reads_its_own_bodies() {
        let places = page_places(references(), 1, 2);
        assert_eq!(places, ["e2.ics", "e3.ics"]);

        let fetched = vec![body("e3.ics"), body("e1.ics"), body("e2.ics")];
        let (items, errors) = placed("cal", &places, fetched, Vec::new());

        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["e2.ics", "e3.ics"]);
        assert!(items.iter().all(|item| item.calendar_id == "cal"));
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// A body the server refuses keeps its place, its entry on its own
    /// page, so the pages of 2 items show each item once and in order; a
    /// place the server answered nothing for is an entry too.
    #[test]
    fn an_unreadable_row_keeps_its_place_and_no_item_shifts() {
        let page = |skip, fetched: &[&str], refused: Option<&str>| {
            let places = page_places(references(), skip, 3);
            let fetched = fetched.iter().map(|id| body(id)).collect();
            let unreadable = refused
                .map(|id| unreadable(id, Some(403), &[]))
                .into_iter()
                .collect();
            let (items, errors) = placed("cal", &places, fetched, unreadable);

            let listed = CalendarItemList {
                items,
                errors,
                places: Some(places),
            };
            listed.into_page(Some(2))
        };

        let first = page(0, &["e1.ics", "e3.ics"], Some("e2.ics"));
        let ids: Vec<&str> = first.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["e1.ics"]);
        assert!(first.more);
        assert_eq!(first.errors.len(), 1, "{:?}", first.errors);
        assert_eq!(first.errors[0].id.as_deref(), Some("e2.ics"));
        assert_eq!(first.errors[0].code, Some(ErrorCode::PermissionDenied));

        let second = page(2, &["e3.ics", "e4.ics"], None);
        let ids: Vec<&str> = second.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["e3.ics", "e4.ics"]);
        assert!(!second.more);
        assert!(second.errors.is_empty(), "{:?}", second.errors);

        let places = page_places(references(), 0, 2);
        let (_, errors) = placed("cal", &places, vec![body("e1.ics")], Vec::new());
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].id.as_deref(), Some("e2.ics"));
        assert_eq!(errors[0].code, Some(ErrorCode::EventUnreadable));
    }

    #[test]
    fn naming_no_kind_asks_for_every_component_kind() {
        assert_eq!(comp_filter(&CalendarItemQuery::default()), "");
    }

    #[test]
    fn a_kind_narrows_the_query_and_the_window_nests_inside_it() {
        let query = |kind, range| CalendarItemQuery {
            kind: Some(kind),
            range,
            ..Default::default()
        };

        assert_eq!(
            comp_filter(&query(IcalComponentKind::VTodo, None)),
            "<C:comp-filter name=\"VTODO\"></C:comp-filter>"
        );

        let range = CalendarTimeRange {
            start: Some("20260801T000000Z".into()),
            end: Some("20260901T000000Z".into()),
        };

        assert_eq!(
            comp_filter(&query(IcalComponentKind::VEvent, Some(&range))),
            "<C:comp-filter name=\"VEVENT\">\
             <C:time-range start=\"20260801T000000Z\" end=\"20260901T000000Z\" />\
             </C:comp-filter>"
        );
    }

    #[test]
    fn a_resource_name_comes_from_the_uid_when_it_is_url_safe() {
        let calendar = concat!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//y//EN\r\n",
            "BEGIN:VEVENT\r\nUID:event-1@example.org\r\nDTSTAMP:20260101T000000Z\r\n",
            "DTSTART:20260814T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        );

        assert_eq!(
            new_resource_name(calendar.as_bytes()),
            "event-1%40example.org"
        );
    }

    /// A to-do and a journal entry are named after their UID as an event
    /// is, never by a digest.
    #[test]
    fn a_todo_or_a_journal_is_named_after_its_uid() {
        for kind in ["VTODO", "VJOURNAL"] {
            let calendar = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//y//EN\r\nBEGIN:{kind}\r\n\
                 UID:todo-1\r\nDTSTAMP:20260101T000000Z\r\nEND:{kind}\r\nEND:VCALENDAR\r\n"
            );

            assert_eq!(new_resource_name(calendar.as_bytes()), "todo-1", "{kind}");
        }
    }

    #[test]
    fn an_unsafe_or_missing_uid_falls_back_to_a_digest() {
        let slashed = concat!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//y//EN\r\n",
            "BEGIN:VEVENT\r\nUID:a/b\r\nDTSTAMP:20260101T000000Z\r\n",
            "DTSTART:20260814T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        );

        let name = new_resource_name(slashed.as_bytes());
        assert_eq!(name.len(), 16);
        assert!(name.chars().all(|c| c.is_ascii_hexdigit()));

        assert_eq!(name, new_resource_name(slashed.as_bytes()));
        assert_ne!(name, new_resource_name(b"other bytes entirely"));
    }
}
