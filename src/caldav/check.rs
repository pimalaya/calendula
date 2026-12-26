//! # CalDAV id checks
//!
//! The ids no CalDAV resource can have, refused before anything connects,
//! by the unified commands (`crate::shared::run`) as by the `caldav` ones:
//! io-webdav's checks, under calendula's codes.

use anyhow::Result;
use io_webdav::pim::caldav::{
    caldav_calendar_id_check, caldav_calendar_new_id_check, caldav_event_id_check,
};

use crate::error::pim::report;

/// Refuses a calendar id no collection can have (empty, or holding an
/// empty, `.` or `..` segment): `calendar-not-found`, as vdir refuses an id
/// that is not one directory name.
pub fn check_calendar_id(id: &str) -> Result<()> {
    caldav_calendar_id_check(id).map_err(report)
}

/// Refuses a calendar id no collection can have, then an item id no
/// resource of one can have: `event-not-found`.
pub fn check_item_id(calendar_id: &str, id: &str) -> Result<()> {
    caldav_event_id_check(calendar_id, id).map_err(report)
}

/// Refuses the id of a calendar to create that no collection can have:
/// uncoded, as vdir refuses a new id that is not one directory name.
pub fn check_new_calendar_id(id: &str) -> Result<()> {
    caldav_calendar_new_id_check(id).map_err(report)
}
