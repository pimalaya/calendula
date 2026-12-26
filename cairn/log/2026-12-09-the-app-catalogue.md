---
cairn: log
change: the-app-catalogue
landed: 2026-12-09
---

# The app catalogue

Phase 6 of io-free's change the-app-catalogue (io-free cairn/changes/the-app-catalogue) for calendula: every coroutine runs on io-free catalogues declared with `app!` from io-free-hosts' modules, the libraries' extension traits called on them. pimalaya-stream and io-proxy are gone.

## What landed

- src/app.rs: the local catalogue (src/app/local.rs: `fs`, `env`, `process` lending the terminal, `random`) loads the configuration through `pimalaya_config::toml::load`, runs the secret commands through `SecretResolver::resolve` and serves vdir; the remote catalogue (src/app/remote.rs: calendula's net module and `env`) serves each network backend client, built by `App::from_tables` from the backend's `tls` and `proxy` tables through pimalaya-config's `profile_view`, one profile, the one-minute deadlines and the read buffers calendula had, its view leaked so that it lives as long as the client keeping its connections. src/app/net.rs wraps io-free-hosts' blocking net module, or the scripted network of the tests (src/http_script.rs).
- The clients hold their `App` beside their library's session: `CaldavClient` (`WebdavSession`), `JmapClient` (`JmapClientState`), `GcalClient` (`GcalSession`, the account's name and defaults), `MsgraphClient` (`MsgraphSession`, with `raw` and `page_get` run through the session inside `app.run`), `VdirClient` (the root). The `.well-known/caldav` probe, `caldav report raw` and the check's PROPFIND run through `WebdavSession::run`. Each backend's `alpn` sets its session layer's.
- Removed: src/http.rs (293 lines, two hand-written pump loops), src/net.rs, src/vdir/host.rs (78 lines, one pump loop), calendula's `TlsConfig`, `ProxyConfig` and their projection in src/config.rs (pimalaya-config's taken instead, the same keys). The composer runs from `CommandConfig::argv`.
- The live suites mint their tokens through `Oauth20Run` on a catalogue of their own (net, env, time).
- Manifest: io-free and io-free-hosts in, `[patch.crates-io]` pins on io-free, io-free-hosts and io-socks (master), the io-* crates and pimalaya-config (coroutine-v2). Cargo.lock holds the path entries of the local build; it is relocked once the pins are pushed.

User-visible differences, from the libraries: the proxy environment is read in io-free-hosts' order (`https_proxy` before `all_proxy` for an HTTPS target, `all_proxy` alone for a plain one); a CalDAV Basic username holding a colon is refused before connecting.

Tests, `--all-features`: 585 passed and 20 ignored before (466 unit), 581 and 20 after (462 unit): the three tests of src/http.rs went with it (the redirect rules are io-http's and io-webdav's now), the proxy credential test of src/config.rs is pimalaya-config's, the two TLS path tests are one through the loader, and `the_caldav_alpn_reaches_the_tls_endpoint` is added. The 12 sets of the `features` job pass clippy `-D warnings` and their tests.

Capabilities moved: packaging (calendula runs on io-free catalogues, features, TLS providers), config (proxy environment order, paths expanded by the loader, a Basic username with a colon), backends (CalDAV requests through `WebdavRun`, no redirect followed behind a coroutine).
