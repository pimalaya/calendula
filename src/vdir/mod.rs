//! # Vdir
//!
//! The vdir protocol: the client the commands are lent, over io-vdir's
//! session, and the `vdir` commands over the collections of the home and
//! their raw items. The unified commands run on io-vdir's binding
//! (`crate::shared::run`).

pub mod cli;
pub mod client;
pub mod create;
pub mod delete;
pub mod item;
pub mod list;
pub mod rename;
