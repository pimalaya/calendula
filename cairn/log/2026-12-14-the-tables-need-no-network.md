---
cairn: log
change: the-tables-need-no-network
landed: 2026-12-14
---

# The tables need no network

The owner's ruling of 2026-12-14: a build that talks to no network compiles no network host, and every build parses the same configuration. A build of the local backends alone (`vdir`, `pimdir`) compiled no network host already, but loaded the account's `tls` and `proxy` tables unread (serde's `IgnoredAny`), pimalaya-config modelling them only beside their projection onto io-net-std: a malformed table was accepted there and refused by a network build. pimalaya-config now models the tables in its `net` feature, with no network crate, and the projection in `net-std` (pimalaya-config cairn/log/2026-12-14-the-tables-need-no-network.md).

## What landed

- Cargo.toml: pimalaya-config takes `net` beside `toml` on its dependency line, so every build reads the tables; the four network features turn on `pimalaya-config/net-std` where they turned on `net`. The lock records pimalaya-config by path while the config change is local (an untracked .cargo/config.toml).
- src/config.rs: the account's `proxy` and `tls` are pimalaya-config's `ProxyConfig` and `TlsConfig` in every build, their `IgnoredAny` stand-ins gone; dead code is allowed on the two fields in a build with no network backend, which reads them and uses neither. Handing them to the backends stays with the network features. `the_tls_paths_expand_at_load` runs in every build with a backend, and `a_malformed_tls_or_proxy_table_is_refused_by_every_build` checks a certificate without its key, a misspelt `rustls` key and an unknown `proxy` key are refused in every build.
- src/app/remote.rs: `profile_view` comes from `pimalaya_config::net::view`.
- .github/workflows/tests.yml: the `features` job fails when the `rustls-ring,vdir`, `rustls-ring,pimdir` or `rustls-ring,vdir,pimdir` build has io-net-std, io-http, io-socks, rustls or native-tls among its normal dependencies (`cargo tree -e normal --prefix none`).
- cairn/spec/config.md (the account's `tls` and `proxy` read by every build, the `proxy` exception gone), cairn/spec/packaging.md (a network backend's feature turning on `net-std`, `net` in every build, the CI check), CHANGELOG.md.

A network build reads, refuses and connects as before. A local build now refuses a malformed `tls` or `proxy` table as a network build does.

## Checks

- Tests, before (the pushed tree, `--locked`) and after, on the twelve sets of the `features` job, every difference in the binary's unit tests: 585 passed where 584 did by default and with all features, 20 ignored; one more with no backend (`rustls-ring` alone, 197) and on each network set (`native-tls,caldav`, `rustls-aws,caldav` and `rustls-ring,caldav` 274, `jmap` 223, `gcal` 236, `msgraph` 240), the new test; two more on each local set (`vdir` 277, `pimdir` 322, `vdir,pimdir` 404), the new test and `the_tls_paths_expand_at_load`. Every other binary the same.
- Clippy with `-D warnings` and `--all-targets` clean on the twelve sets, and with no TLS provider on `vdir`, `pimdir`, `vdir,pimdir` and no feature at all. Rustdoc with `-D warnings` and all features, `cargo fmt --check`, `cargo deny check` and cairn/verify.sh clean.
- The new CI step, run locally with the same commands: the three local builds list none of the five crates. With pimalaya-config's dependency line turned to `net-std` by hand (reverted), the `rustls-ring,vdir` build lists io-net-std, io-http and io-socks and the step fails.
- Nothing ran against a real account or the user's configuration.

Capabilities moved: config, packaging.
