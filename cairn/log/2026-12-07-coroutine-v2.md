---
cairn: log
change: coroutine-v2
landed: 2026-12-07
---

# Coroutine v2

calendula is an io-free host: every coroutine of io-http, io-webdav, io-jmap, io-gcal, io-msgraph and io-vdir runs on a host of its own over pimalaya-stream's `NetHost` and `FsHost` (src/http.rs `HttpHost<C>`, src/vdir/host.rs `VdirHost`, one deadline in src/net.rs), each implementing its library's client trait, so the adapters kept their calls. No std client of a family crate is left in src/; io-oauth's stays in the live suites. The family crates are taken from their `coroutine-v2` branches by `[patch.crates-io]` git pins, io-proxy among them, each waiting on its library's 1.0.0 release; pimalaya-config stays on crates.io 0.6.0. io-pimdir 1.x is apart and unchanged: its blocking client does its own I/O, and no line of src/pimdir moved. The shapes are cardamum's, its twin.

## What landed

- Pins on io-free 840cad1, pimalaya-stream 89f7870, io-proxy 1bd85bb, io-http d720c51, io-webdav dd0e795, io-jmap ab3114b, io-gcal 9cce0c7, io-msgraph 679362f, io-vdir e2bfa30 and io-oauth 1f3d5a0; the libraries with `client` alone, `gcal` turning on `io-http/serde` for its query; the TLS features forwarding to pimalaya-stream alone; MSRV 1.92.
- The HTTP host (Himalaya's shape): io-http's layer over `NetHost`, one connection per origin, the ALPN of the backend's TLS, redirects decided as each coroutine proposes, the connect, handshake, read and write bounded at one minute; the scripted network of the tests in src/http_script.rs, src/script.rs removed.
- CalDAV on `CaldavHost`: the `.well-known/caldav` probe through the host, sending no credential and following an `https` target alone; `webdav_propfind` and `webdav_report` through `run`.
- JMAP on `JmapHost`, the `jmap` and `jmaps` schemes mapped in calendula's glue, a host required before the mapping.
- Google Calendar on `GcalHost` and Microsoft Graph on `MsgraphHost`, the raw sends on the libraries' request builders; Google's connection now opens through the account's proxy at the first request, where calendula opened its stream by hand.
- vdir on `VdirHost`, its random bytes drawn with getrandom and every sync flushed.
- The live suites mint their tokens through `Oauth20ClientStd::new` over a `NetHost` bounded at one minute; tests/deadline.rs runs the binary against a silent loopback server, in plain text and over TLS.
- The oracle of the change (its oracle/ folder): 276 cases over nine legs, run by sh and jq against a loopback Stalwart, Radicale and a TLS-terminating `CONNECT` responder for Google and Graph.
- The findings of two fresh reviews, fixed: the `io-http/serde` feature, the host's ALPN pinned by a test, the `account check` doc and a test of a pinned home whose only connection closes, a Graph twin of the lost write.

Verified on 2026-12-07: the 12 clippy sets of the CI clean and their tests green, default and `--all-features` 584 passed, 20 ignored (the live suites, compiled, not run), every test of master kept under its name but `a_clear_is_sent_again_on_a_fresh_connection`, renamed `a_clear_lost_with_its_connection_is_not_sent_again` for the write no longer sent again; `strace` sees no socket call in the unit tests. The full oracle against 1.0.0 differs only as the inherited differences say: five proxy cases (an `https` proxy and an invalid first variable refused, three of them exit 0 becoming 1, SOCKS5 credentials refused at parse), and texts with the same exit and `code` (two silent servers, a refused CalDAV redirect, five unreadable vdir files); the Google and Graph legs and their requests are identical. `cargo deny` fails on RUSTSEC-2026-0649 and RUSTSEC-2026-0650 (serde_json 1.0.154), which master's lock shares.

## Capabilities moved

- [packaging](../spec/packaging.md): *One cargo feature per backend* (`jmap` listed, `net` and `fs` per backend), *TLS providers are orthogonal* (pimalaya-stream alone); added *calendula is an io-free host*, *Minimum Rust version*.
- [backends](../spec/backends.md): the introduction (a host implementing each crate's client trait); *CalDAV backend* (`update_calendar` sends nothing again itself); *A CalDAV request survives a closed connection* (the client trait on the HTTP host, a safe request sent again only when lost with a reused connection, a write written once, a pinned home's first PROPFIND never sent again); *JMAP backend* (`JmapClient::calendar_set`); added *Network deadlines*, *The HTTP host follows no redirect itself*, *A credential stays on its server's origins*.
- [config](../spec/config.md): *A proxy is set per account and per backend* (the first variable alone, an invalid one failing, `https` refused, credentials decoded and checked); *A backend names the ALPN it offers* (under both providers).

## Left open

- C3b: io-gcal's move onto io-google, once io-google has a remote, with its re-lock and oracle run.
- The commit, the push of a `coroutine-v2` branch and the live CI job, waiting on the owner's git grant; then the integration on master once the libraries are released.
- The owner's questions of the proposal, 1 to 8, the defaults of 2026-12-07 standing meanwhile; question 7 is the `.well-known/caldav` redirect to another `https` origin, which receives the credential as on master; question 8 the two minutes a bare `https` check waits on a silent server.
- RUSTSEC-2026-0649 and RUSTSEC-2026-0650: serde_json 1.0.154 in this lock and in master's, not bumped here.
- The write deadline has no test: no unit test may open a socket, and calendula writes no body large enough to fill one.
- One owner NOTE gone with the code it explained (src/gcal/client.rs:155-156 on master), listed in tasks.md.
