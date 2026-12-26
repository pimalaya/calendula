//! # Unified API
//!
//! The cross-protocol surface: calendula's own types, what a unified
//! command runs on the session's client ([`run`]), and the command
//! families built on them.
//!
//! The surface is the union of what the backends serve, each command
//! requiring the capabilities it reaches before anything connects; an
//! operation a backend serves with another result stays in its protocol
//! module.

pub mod arg;
pub mod build;
pub mod calendar;
pub mod composer;
pub mod event;
pub mod ical;
pub mod item;
#[cfg(any(feature = "gcal", feature = "msgraph"))]
pub mod raw_json;
pub mod receipt;
#[cfg(any(feature = "caldav", feature = "gcal", feature = "msgraph"))]
pub mod refusal;
pub mod run;
pub mod uuid;
