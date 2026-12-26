//! # Google Calendar
//!
//! The `gcal` command family ([`cli`]), over the session of the account's
//! Google backend ([`client`]). The unified commands run on io-gcal's
//! binding, which synthesizes an iCalendar document from the JSON event on
//! read and projects it back on write.
//!
//! The family covers what the unified surface cannot: sharing rules,
//! availability, recurrence expansion, server-side parsing, the colour
//! palettes and the account settings, and a raw request for the rest.

pub mod acl;
pub mod calendars;
pub mod cli;
pub mod client;
pub mod colors;
pub mod events;
pub mod free_busy;
pub mod render;
pub mod request;
pub mod settings;
