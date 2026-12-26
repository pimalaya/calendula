//! # Microsoft Graph
//!
//! The Graph-specific command tree ([`cli`]), nested by Graph resource as
//! cardamum's is, over the session of the account's Graph backend
//! ([`client`]). The unified commands run on io-msgraph's binding, which
//! projects a user's Outlook events onto iCalendar.

pub mod calendars;
pub mod cli;
pub mod client;
pub mod events;
pub mod profile;
pub mod request;
