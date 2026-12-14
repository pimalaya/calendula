---
cairn: log
change: the-rest-of-the-family-follows
landed: 2026-12-14
---

# On the split core

calendula's part of io-free's change the-rest-of-the-family-follows (io-free cairn/changes/the-rest-of-the-family-follows), after Himalaya's on the-core-knows-no-request: io-free names no request any more, the requests live in one crate per domain (io-net, io-fs, io-env, io-process, io-random, io-time) and the hosts in one crate per domain and runtime (io-net-std, io-fs-std, io-env-std, io-process-std, io-random-std, io-time-std). io-free-hosts leaves the manifest. Nothing a user sees changes.

## What landed

- Cargo.toml: io-free-hosts out; io-env, io-fs, io-net and the std hosts of the local catalogue (io-env-std, io-fs-std, io-process-std, io-random-std) in, io-net-std optional and turned on by each network backend's feature where io-free-hosts' `net` was, io-net-std and io-time-std as dev-dependencies for the live suites. The `rustls-ring`, `rustls-aws` and `native-tls` features forward to io-net-std where they forwarded to io-free-hosts, `vendored` weakly (`io-net-std?/vendored`), so a build without a TLS provider or a network backend still leaves the net module out. Every family crate of the graph is pinned by git in `[patch.crates-io]`: io-free, the domains (io-env, io-fs, io-net, io-notify, io-process, io-random, io-time), the std hosts and io-socks on master, io-http, io-webdav, io-jmap, io-gcal, io-msgraph, io-vdir, io-oauth and pimalaya-config on coroutine-v2.
- src/app/local.rs: the local catalogue names `io_fs_std`, `io_env_std`, `io_process_std` and `io_random_std`; src/app/remote.rs and the live suites (tests/google.rs, tests/microsoft.rs) name `io_env_std`, and the latter `io_net_std` and `io_time_std`.
- src/app/net.rs: the net module wraps `io_net_std::NetHostStd`, its slot is `io_net::NetSlot`, `EnvGet` comes from io-env.
- Imports: `io_free::net::*` became `io_net::*`, `Handle` comes from `io_free::buffer`, `io_free::fs::FsError` and `fs::path::FsPath` became `io_fs::FsError` and `io_fs::path::FsPath`, `io_free_hosts::net::view` and `proxy` became `io_net_std::view` and `proxy`, `fs_path_from_std` comes from io-fs-std.
- src/http_script.rs: the test script fills its read buffer through `io_net::NetAnswer`, and no longer forgets a closed stream's buffer by hand: io-free's pump does it as it hands the close out.
- Docs naming io-free-hosts (src/main.rs, src/app.rs, src/app/net.rs, CONTRIBUTING.md, cairn/spec/packaging.md, the CHANGELOG's catalogue, error and TLS feature entries) name the new crates.

## Checks

- Tests against the reference tree (16714f4, built on the pre-split sources of io-free 6888fc1, io-free-hosts, io-http 8cb932f, io-oauth 1579703, io-socks 2b07101, io-jmap 1332337, io-msgraph e20068a, pimalaya-config d8a1701, and io-webdav, io-gcal and io-vdir at their committed heads): the 12 feature sets of the CI `features` job, default and all features among them, count the same tests per binary with the same names and outcomes on both sides, 584 passed and 20 ignored by default and with all features. Clippy with `-D warnings` clean on the 12 sets, rustdoc with `-D warnings`, cargo-deny and the pimdir feature check of the CI clean.
- Outputs against the reference binary (both built in debug with the default features): 476 offline runs, every `--help`, `-h` and `help` of the 93 commands of the tree, the missing, broken, refused and backend-less configurations, usage errors, `account list`, `check` and `capability`, the refused proxy tables and a Basic username holding a colon, CalDAV and JMAP accounts against closed loopback ports, a failing secret command, a REPL and an MCP session, the completion, manual and JSON Schema generators, and the reads, writes and refusals of a local vdir home and of a pimdir store seeded through io-pimdir, in text and `--json`. Every stdout, stderr and exit code is identical once the values generated per run are masked (the random vdir file names and the order they sort in, `DTSTAMP`, the queue timestamps and the entity tags of events rewritten during the run), but for the build's git line in `--version` and the manual pages (the reference was built from an archive). Two runs of the reference differ in those same values.
- Nothing ran against a real account, a provider or the user's configuration.
