//! # Build script
//!
//! Bakes the enabled features, the target triple and the git revision
//! into the binary, for `calendula --version` to report them.
//!
//! Sets the `bindings` cfg when any backend is enabled: only then does an
//! account hold endpoints.
//!
//! Sets the `raw` cfg when any backend with raw commands is enabled, every
//! one but JMAP: only then does a session keep a client for them.
//!
//! Sets the `network` cfg when any backend opening a connection is enabled
//! (CalDAV, JMAP, Google Calendar, Microsoft Graph): only then does the
//! build carry the network host. Every build reads the `tls` and `proxy`
//! tables.

use std::env;

use pimalaya_cli::build::{features_env, git_envs, target_envs};

/// The backends, each bound to io-pim by its library.
const BINDINGS: &[&str] = &["VDIR", "PIMDIR", "CALDAV", "JMAP", "GCAL", "MSGRAPH"];

/// The backends with raw commands of their own.
const RAW: &[&str] = &["VDIR", "PIMDIR", "CALDAV", "GCAL", "MSGRAPH"];

/// The backends opening a connection.
const NETWORK: &[&str] = &["CALDAV", "JMAP", "GCAL", "MSGRAPH"];

fn main() {
    features_env(include_str!("./Cargo.toml"));
    target_envs();
    git_envs();

    println!("cargo::rustc-check-cfg=cfg(bindings)");
    println!("cargo::rustc-check-cfg=cfg(raw)");
    println!("cargo::rustc-check-cfg=cfg(network)");

    let enabled = |feature: &&str| env::var_os(format!("CARGO_FEATURE_{feature}")).is_some();

    if BINDINGS.iter().any(enabled) {
        println!("cargo::rustc-cfg=bindings");
    }

    if RAW.iter().any(enabled) {
        println!("cargo::rustc-cfg=raw");
    }

    if NETWORK.iter().any(enabled) {
        println!("cargo::rustc-cfg=network");
    }
}
