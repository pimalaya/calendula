//! # Catalogues
//!
//! The io-free catalogues calendula runs every coroutine on, declared with
//! io-free's `app!` from the std host of each domain.
//!
//! [`local`] serves what runs on this machine: the configuration loading,
//! the secret commands and the vdir store. [`remote`] serves the network
//! backends, one `App` per backend client, through calendula's own net
//! module ([`net`]).

pub mod local;
#[cfg(any(
    feature = "caldav",
    feature = "jmap",
    feature = "gcal",
    feature = "msgraph"
))]
pub mod net;
#[cfg(any(
    feature = "caldav",
    feature = "jmap",
    feature = "gcal",
    feature = "msgraph"
))]
pub mod remote;
