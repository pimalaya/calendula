//! # CalDAV
//!
//! The CalDAV protocol: a `caldav` command per WebDAV method (RFC 4918,
//! 4791, 6578) over io-webdav's session, and what of its binding only
//! calendula words. The unified commands run on the binding itself
//! (`crate::shared::run`).

pub mod check;
pub mod cli;
pub mod client;
pub mod delete;
pub mod discover;
pub mod error;
pub mod get;
pub mod mkcalendar;
pub mod name;
pub mod propfind;
pub mod proppatch;
pub mod put;
pub mod report;
pub mod rmcol;
