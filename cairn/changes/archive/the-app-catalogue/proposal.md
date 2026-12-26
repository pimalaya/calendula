---
cairn: change
id: the-app-catalogue
status: landed
created: 2026-12-09
---

# The app catalogue

## Why

Phase 6 of io-free's change the-app-catalogue (io-free cairn/changes/the-app-catalogue): every application is rewritten once onto io-free's app catalogue. The libraries calendula runs lost their client traits (`WebdavClient`, `JmapClient`, `GcalClient`, `MsgraphClient`, `VdirClient`) for extension traits over io-free's `Run`, pimalaya-stream and io-proxy are retired for io-free-hosts' modules, and pimalaya-config became I/O-free: its loader and its secret commands are coroutines, and it owns the family's `tls` and `proxy` tables.

calendula ran every coroutine on hosts of its own: src/http.rs (`HttpHost<C>`, io-http's layer over pimalaya-stream's `NetHost`, two hand-written pump loops), src/vdir/host.rs (`VdirHost` over `FsHost`, one more), src/net.rs (the deadline), and copies of the TLS and proxy tables with their projection in src/config.rs.

## What

- Two catalogues in src/app.rs: the local one (`fs`, `env`, `process`, `random`) loads the configuration, runs the secret commands (lending the terminal) and serves vdir; the remote one (calendula's net module over io-free-hosts' blocking one, and `env` for the proxy decision) serves each network backend client.
- `App::from_tables` projects a backend's `tls` and `proxy` tables onto a one-profile `NetView` through pimalaya-config's `profile_view`, after resolving the proxy password; the deadlines (one minute each) and the read buffers (16 KiB to 16 times io-http's head limit) are the ones calendula had. The view is leaked: it lives as long as the process, as the `App` borrowing it does in a REPL or MCP session.
- Each backend client holds its `App` beside its library's session (`CaldavClient { app, session: WebdavSession }`, `JmapClient { app, state: JmapClientState }`, `GcalClient`, `MsgraphClient`, `VdirClient { app, root }`) and calls the extension traits on it; the coroutines no command wraps (`.well-known/caldav`, `report raw`, the check's PROPFIND, Google's and Graph's passthroughs and pages) run through the session's `run` inside `app.run`. The ALPN of each backend is its session layer's.
- The configuration loads through `pimalaya_config::toml::load` on the local catalogue, a missing one still the typed `ConfigMissingError` the welcome reads; the secrets resolve through `SecretResolver::resolve` on it, once per backend before its session is built; the composer runs from `CommandConfig::argv`.
- calendula's `TlsConfig` and `ProxyConfig` copies go for pimalaya-config's, the same keys.
- Manifest: pimalaya-stream and io-proxy dropped, io-free and io-free-hosts (`std`, `env`, `fs`, `process`, `random`, and `net` with a network backend) taken, `[patch.crates-io]` git pins on io-free, io-free-hosts and io-socks (master), the libraries and pimalaya-config (coroutine-v2).

User-visible differences, forced by the libraries: the proxy environment variables are read in io-free-hosts' order (`https_proxy` before `all_proxy` for an HTTPS target, `all_proxy` alone for a plain one); a CalDAV Basic username holding a colon is refused before connecting (io-http's `HttpAuthBasic::new`). Commands, output, exit codes and configuration keys are otherwise unchanged.
