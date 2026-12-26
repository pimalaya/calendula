//! # Pimdir
//!
//! calendula over a local [pimdir] store: an offline cache, a SQLite
//! index plus content-addressed blobs, that a sync engine fills rather
//! than a live server.
//!
//! Here are the `pimdir` commands, over the session of the account's
//! pimdir backend; the unified ones run on io-pimdir's PIM backend. Reads
//! take no lock: an item whose body is not local lists from its summary
//! and reads as "body not fetched", the cue to sync. They also overlay the
//! queue (pimdir STORAGE §15.4), so a staged change shows.
//!
//! Writes are staged as queue actions for the store's owner to apply
//! and push. A staged creation shows in no listing, having no public id
//! until the owner applies it, which is what `pimdir status` counts and
//! `pimdir queue list` lists. `pimdir queue cancel` alone opens the store
//! as its owner, for the one row it drops.
//!
//! Searches read the store's search index, never refreshing it.
//!
//! Calendars come from the sync, so the collection verbs (create,
//! update, delete) are not served here: a cache does not invent
//! collections its source does not have.
//!
//! [pimdir]: https://github.com/pimalaya/pimdir

pub mod cli;
pub mod client;
pub mod count;
pub mod error;
pub mod index;
pub mod intent;
pub mod queue;
pub mod search;
pub mod status;
