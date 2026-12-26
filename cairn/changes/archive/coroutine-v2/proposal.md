---
cairn: change
id: coroutine-v2
status: landed
created: 2026-12-07
---

# calendula as an io-free host

## Why

The owner ruled on 2026-12-05 that an application is an io-free host and uses no std client of a family crate. calendula 1.0.0 (2026-11-26) runs four network backends and vdir on five std clients of the model before io-free, and pumps one io-http coroutine by hand. Every library it drives but io-pimdir is ported on its `coroutine-v2` branch, so calendula can move in one round, as wave 4 of io-free cairn/changes/family-migration. This is the plan: a read-only survey of 2026-12-07, no build, no test run, no git write, nothing migrated.

Counting: prod is src/**/*.rs outside the top-level items gated on `test` (a column-0 `#[cfg(..)]` naming `test` and the item after it), docs and blanks included. [M] is measured or read on 2026-12-07, [E] estimated. Test counts are static counts of `#[test]`, not runs.

## 1. Where it stands

**Family crates** [M], Cargo.toml lines 14 to 73, master b5aeb15 (v1.0.0 is f0a8859, three commits behind, none changing behaviour).

| Crate | Version and features in 1.0.0 | Driven in | How |
|---|---|---|---|
| io-webdav | 0.14.0, `std`, TLS features forwarded | src/caldav (12 files), src/account/check.rs:228-264 | std client: `WebdavClientStd::connect` (src/caldav/client.rs:101, 118), its methods, `run` for `WebdavReport` (src/caldav/report/raw.rs:76) and `WebdavPropfind` (src/account/check.rs:259) |
| io-http | 0.9, no feature | src/caldav/client.rs:164-194 | the one hand pump: `Http11WellKnown::resume` over a `Stream::connect_tls` of its own, for the `.well-known/caldav` probe |
| io-jmap | 0.11.1, `std`, `ical` | src/jmap (4 files), src/config.rs:529 | std client: `JmapClientStd::connect` (src/jmap/client.rs:31), `session_get`, `session` and five calendar methods |
| io-gcal | 0.6.0, `std`, `ical` | src/gcal (15 files) | std client built on a stream calendula opens itself to pass its proxy: `Stream::connect_tls` then `GcalClientStd::new(stream, token)` (src/gcal/client.rs:167-170), methods and `run(GcalSend)` |
| io-msgraph | 0.11.1; `std` and `ical` come from the `msgraph` feature (Cargo.toml:22), not from the dependency line | src/msgraph (15 files) | std client: `MsgraphClientStd::connect` (src/msgraph/client.rs:106), methods and `run(MsgraphSend)` |
| io-vdir | 0.3, `client` | src/vdir (7 files) | 0.3's blocking `VdirClient` (src/vdir/backend.rs:52, src/vdir/client.rs:43) |
| io-pimdir | 1.0.0, `client`, `search`, `calendar` | src/pimdir (13 files), src/shared/event/search.rs | its rusqlite client only: `PimdirReader::open` (src/pimdir/client.rs:67), `PimdirProducer::open` (:90), `PimdirIndex::open_query` (src/pimdir/index.rs:142), `PimdirStore::open_current` for one cancel (src/pimdir/queue.rs:364). No coroutine is pumped (the one `PimdirYield` in src is in a test) |
| io-oauth | 0.8, dev-dependency, `std`, `jwt-bearer`, `rustls-ring` | tests/google.rs, tests/microsoft.rs | `Oauth20ClientStd` mints the live suites' tokens. src names no io-oauth: calendula runs no OAuth flow |
| pimalaya-stream | 0.4.1, `std` | src/config.rs, src/caldav/client.rs, src/gcal/client.rs | `Stream`, `Tls`, `Proxy` |
| pimalaya-config | 0.6.0, `toml`, `secret` | 18 files | `TomlConfig`, `SecretResolver` |
| pimalaya-cli | 0.8.1 | 118 files | printer, clap, REPL, MCP |

No client trait is implemented anywhere in 1.0.0.

**Lines** [M], 41,006 in src, 26,325 prod and 14,681 in test-gated items (src/script.rs, 79 lines, is test-only but counted prod by the method).

| Connector | Prod | Inline tests | Unit tests |
|---|---|---|---|
| src/caldav | 2,567 | 1,651 | 48 |
| src/gcal | 2,469 | 1,043 | 35 |
| src/jmap | 1,082 | 764 | 20 |
| src/msgraph | 2,080 | 1,062 | 26 |
| src/vdir | 1,330 | 175 | 5 |
| src/pimdir | 4,215 | 4,467 | 102 |
| src/shared | 8,403 | 4,006 | 171 |
| src/account | 656 | 371 | 9 |
| top-level files | 3,523 | 1,142 | 38 |

The glue this change touches is the first five rows: 9,528 prod lines. The unified layer is src/shared/client.rs (942 prod), one enum holding one backend, over six backend.rs files (4,393 prod, pimdir's 1,439 among them); the spec names nine unified operations (backends.md, "Unified operation set") plus `search_events`. The 3,035 lines of the older survey are not reproduced by any sum; the nearest is the five backend.rs files without pimdir, 2,954.

**Tests** [M]. 454 unit tests, 142 test functions in 21 suites under tests/, 20 of them ignored (live: google 12, microsoft 6, fastmail 2). The unit tests of the four network connectors run the std clients over src/script.rs, a `Read + Write` stream: 18 constructors (`XClientStd::new(script, ..)`, `from_parts`) and three tests on `set_reconnect` (src/caldav/backend.rs:913, src/caldav/report/raw.rs:297, src/account/check.rs:700). Since 2026-11-26 the unit tests bind and connect no socket (log 2026-11-26-the-unit-tests-need-no-network: nixpkgs runs `cargo test --bins` in a sandbox). The only loopback server is the refusing HTTP proxy of tests/proxy.rs. Scratch stores: vdir temporary directories (nine suites gated on `vdir`), pimdir stores built with io-pimdir's `client` and `indexer` (tests/pimdir_queue.rs, tests/pimdir_search.rs). There is no oracle asset: what an offline oracle misses is a loopback server for DAV and for JMAP, one ending TLS for Google and Graph, whose origins are fixed, and the runner comparing two binaries. The libraries hold container scripts for a real Radicale and a real Stalwart (io-webdav tests/radicale.sh, io-jmap tests/stalwart.sh), usable by hand, not offline.

**CI** [M], .github/workflows/tests.yml: `tests` (`cargo test --all-features`, no MSRV check), `features` (clippy and tests over 12 sets: default, `--all-features`, no backend, each of the six backends alone, `native-tls,caldav`, `rustls-aws,caldav`, `vdir,pimdir`; plus a check of io-pimdir's features in the normal graph), `live` (google, microsoft, fastmail; by hand and Mondays 04:00 UTC, never on push). deny.toml already allows git sources of the pimalaya organisation.

**Active changes.** the-live-night-findings is open for C2 alone, a question to send to Fastmail: no code left, no collision; leave it open. window-from-the-index is a draft over src/pimdir waiting on an owner ruling and on ical-rs: no file collides (this change leaves src/pimdir untouched), but it would move the pimdir lines of the oracle; park it until this change is merged.

## 2. What the libraries offer now

Read in the `coroutine-v2` working trees [M]. The audit lane still lands commits: pimalaya-stream 89f7870, io-msgraph 679362f and io-gcal 9cce0c7 are of 2026-12-07, 08:38 to 08:44, during this survey.

| Crate (head) | Client trait pair | The std client now | Names calendula uses that moved | Behaviour that changed |
|---|---|---|---|---|
| io-webdav (dd0e795) | `WebdavClient` / `WebdavClientAsync`: `run`, `context`, `context_mut`, state in `WebdavContext` | `WebdavClientStd::new(base_url, http_auth, opts)` over io-http's `HttpClientStd`, no stream | `WebdavClientStdError` is `WebdavClientError`; `WebdavAuth` is gone (the credential is the whole header value, `Option<SecretString>`); `WebdavReport::new` and `WebdavPropfind::new` are `webdav_report` and `webdav_propfind`; `connect`, `set_reconnect`, `WebdavStream` are gone; the client's fields are in `context()`; methods read target then verb (`list_calendars` is `calendar_list`, `create_item` is `item_create`) | a write lost with a reused connection is not sent again; a discovery redirect is decided by the host, the coroutine proposing to stop; a 300, 304 or 305 is no redirect; request bodies are not logged |
| io-http (08724f7) | `HttpClient` / `HttpClientAsync`; `HttpLayer` answers the `Http` vocabulary over the network requests | `HttpClientStd::new(NetHost)` | `Http11WellKnown` is `rfc8615::well_known::http_well_known`, asking `HttpSend` and `HttpRedirectDecide`; `HttpCoroutine`, `HttpCoroutineState` and the `WantsRead`, `WantsWrite` yields are gone | one connection per origin, checked before reuse; only GET, HEAD, OPTIONS, TRACE, PROPFIND and REPORT are sent again, once |
| io-jmap (50b2005) | `JmapClient` / `JmapClientAsync`: `run`, `session`, `set_session`, `http_auth` | `JmapClientStd::connect(url, http_auth, opts)`, no stream | `JmapClientStdError` is `JmapClientError`; `from_parts` takes no stream; the session is an `Arc<JmapSession>`; the five calendar methods and `session_get` keep their names | requests follow the session's `apiUrl` origin, one connection each; a session over https naming another scheme is refused (`InsecureUrl`); method errors read one level per message |
| io-gcal (9cce0c7) | `GcalClient` / `GcalClientAsync`: `run`, `http_auth` | `GcalClientStd::new(http_auth, opts)` | `GcalClientStdError` is `GcalClientError`; `GcalSend` and `GcalSendOutput` are gone (`gcal_request`, `gcal_request_json`, `gcal_send`, `raw`); `events_list` is `event_list`, `calendar_list_list` is `calendar_list_entry_list`; five parameter types take the singular (`GcalEventsListParams` is `GcalEventListParams`, and so on); `v3::query::append_query_pairs` (src/gcal/client.rs:20 and 87) is io-http's `rfc3986::query::http_query_append` since 9cce0c7 | a GET lost with a reused connection is sent again once, where 0.6.0 sent nothing again |
| io-msgraph (679362f) | `MsgraphClient` / `MsgraphClientAsync`: `run`, `http_auth`, `user_id` | `MsgraphClientStd::new(http_auth, opts)` | `MsgraphClientStdError` is `MsgraphClientError`; `MsgraphSend` is `MsgraphRequest` plus `msgraph_send`; `calendars_list` is `calendar_list`, `events_list_from_link` is `event_list_from_link`, `events_delta_from_link` is `event_delta_from_link`; `MsgraphCalendarsListParams` and `MsgraphEventsListParams` take the singular | a paging or delta link off Graph's origin is refused unsent (src/v1/page.rs, `link_url`) |
| io-vdir (6b2d17a) | `VdirClient` / `VdirClientAsync`: `run`, `root`, `random` | `VdirClientStd` (`std` feature) over `FsHost` | the name `VdirClient` is now the trait; methods read target then verb (`list_collections` is `collection_list`, `store_item` is `item_store`); `VdirClientError` variants lose their prefix (`VdirItemLocate` is `ItemLocate`), `FileRead` and `Io` are gone (a failed read is `ItemGet(VdirItemGetError::Fs(_))`); the readable listing returns `VdirItemReadOutput` holding `FsError`s where it returned `io::Error`s | each written file and its collection are flushed before the write is reported; a temporary file is named after random bytes and never replaced; a path that is no directory fails `NotDir` |
| io-oauth (8c407f4), tests only | `Oauth20Client` / `Oauth20ClientAsync` | `Oauth20ClientStd::new(NetHost, token_endpoint, client_id)` | `connect` is gone, the `rustls-ring` feature too; `jwt_bearer_assertion_sign`, `jwt_bearer_grant_request`, `client_credentials_request` | none calendula sees |
| pimalaya-stream (89f7870) | hosts, no trait: `NetHost`, `FsHost`, `TimeHost`, `ProcessHost`, `RandomHost` behind `net`, `fs`, `time`, `process`, `random` | `Stream` stays, unused after this change | `Tls`, `Proxy`, `ProxyAuth` keep their shape | an `https://` proxy is refused; an invalid first proxy variable fails the connection; proxy URL credentials are percent-decoded, ones that could never authenticate refused; `http://proxy:80` reaches port 80; ALPN is offered under native-tls too |

Every feature list lost `rustls-ring`, `rustls-aws`, `native-tls` and `vendored`: the provider is picked on pimalaya-stream alone. In each HTTP library `client` builds the trait pair with no std, and `std` gates nothing but `extern crate std` and the std client. MSRV is 1.92 everywhere (calendula declares 1.89).

Flags:

- No method calendula calls on a std client lacks a twin in the trait [M, each read]. Two helpers sit behind `std`: `JmapClientStd::default_alpn` (the serde default of src/config.rs:529) and `VdirRandom::draw`.
- **One gap in io-jmap's port**: calendula accepts `jmap://` and `jmaps://` servers (src/jmap/client.rs:25; config.md, "The jmap block", "the last two mapping to the first two"), and the mapping was done by 0.11.1's `JmapClientStd::connect` (io-jmap master src/client.rs:389 and 398). Nothing in io-jmap's `coroutine-v2` src names those schemes, and io-http's layer refuses any scheme but `http` and `https` (`UrlUnsupportedScheme`). Himalaya never met it: it accepts `http` and `https` alone. calendula's glue maps the two schemes itself before reading the session, three lines and a test, no behaviour change.
- io-pimdir is not on `coroutine-v2`: frozen at 1.x by ruling (section 3 says what follows).
- pimalaya-cli is on master only, released 0.8.1, and depends on no pimalaya-config, no pimalaya-stream, no io-* crate (cli Cargo.toml; base64-codec is its only family crate). It stays on crates.io.
- pimalaya-config's `coroutine-v2` is master plus one additive commit (14803a0: `CommandConfig::argv`, `SecretResolver::get` and `insert`), its version still 0.6.0, and no family crate depends on it. calendula needs none of the three additions. A released pimalaya-cli and the branch's pimalaya-config share no type, so one binary holds either source of pimalaya-config beside pimalaya-cli 0.8.1.
- Pending in the audit lane: io-gcal onto io-google (a local repository with no remote), where `GcalSendError` and `GcalApiError` would become `GoogleSendError` and `GoogleApiError`, same fields (io-google src/send.rs); pimalaya-tests, the shared scripted hosts, local with no remote.

## 3. The target

calendula is a blocking program: a one-shot CLI whose REPL and MCP server are synchronous loops over stdin (pimalaya-cli), no runtime in Cargo.toml. It implements the blocking half of each trait pair.

| File | What it holds | Answers with | Implements |
|---|---|---|---|
| src/net.rs, new, about 10 lines | `NET_TIMEOUT`, one minute | | |
| src/http.rs, new, about 170 prod lines [E] (Himalaya's is 167 [M]) | `HttpHost<C>`: an `HttpLayer`, a `NetHost`, read buffers and the context `C` its backend reads | a pump over `Http` answered by `HttpLayer::answer`, itself pumped over the network requests answered by `NetHost::answer` | |
| src/caldav/client.rs | `CaldavHost`, an `HttpHost<WebdavContext>` | | `WebdavClient` |
| src/jmap/client.rs | `JmapHost`, an `HttpHost<JmapContext>` (credential, session) | | `JmapClient` |
| src/gcal/client.rs | `GcalHost`, an `HttpHost<GcalContext>` (credential) | | `GcalClient` |
| src/msgraph/client.rs | `MsgraphHost`, an `HttpHost<MsgraphContext>` (credential, user id) | | `MsgraphClient` |
| src/vdir/host.rs, new, about 70 lines [E] (Himalaya's Maildir host is 89 [M]) | `VdirHost`: the root and an `FsHost` | a pump over `Fs` answered by `FsHost::answer` | `VdirClient` |
| src/script.rs, rewritten, test-only | a scripted network answering io-free's network requests, as Himalaya's src/http_script.rs (112 lines [M]) | | |

One HTTP host type serves the four libraries, and io-oauth if calendula ever ran a flow: the `client::IO` token of each is `Io<Http>` (io-webdav src/client.rs:140, io-jmap src/client.rs:102, io-gcal src/v3/client.rs:124, io-msgraph src/v1/client.rs:198, io-oauth src/client.rs:92), each `run` takes any future, and the layer answers `HttpSend`, the streaming requests and `HttpRedirectDecide` alike. himalaya/src/http.rs already serves three traits this way.

Where each thing is answered:

- **TLS**: the `NetHost` of each backend's host, built from that block's `tls` through `TlsConfig::into_tls(alpn)`, unchanged. The unified client holds exactly one backend and `account check` builds them in turn, so one host per backend and profile 0 alone. `HttpLayer::alpn` takes `tls.rustls.alpn`: unset offers `http/1.1`, an empty list none, as config.md asks.
- **Proxy**: `ProxyConfig::resolve` unchanged, handed to `NetHost::new`; io-proxy runs inside `NetHost::connect`.
- **Deadlines**: `NET_TIMEOUT` given once per host to `set_read_timeout`, `set_connect_timeout` and `set_write_timeout`. A read already waits one minute in 1.0.0: pimalaya-stream 0.4.1's default retry budget (stream master cairn/spec/retry.md), which the 30 s of src/gcal/client.rs:42 and io-jmap's 5 s only wake sooner. The connect is unbounded in 1.0.0 (`TcpStream::connect`, stream master src/proxy.rs:148).
- **OAuth token refresh**: none to answer. The credential is a secret of the configuration (a raw value or a command, often a token broker), resolved once when the backend is built and kept for its life, as in 1.0.0. io-oauth's std client stays in the live suites, as in Himalaya.
- **Secrets**: pimalaya-config's `SecretResolver`, which spawns a command itself. No `ProcessHost`, and no io-pim: its catalogue holds three mail capabilities (io-pim src/capability.rs), so it would delete no line here.
- **Clock and randomness**: no coroutine calendula runs asks `TimeNow`, `TimeSleep` or `RandomBytes` [M, grep over the five libraries]. io-vdir takes a `VdirRandom` as a parameter, drawn in `VdirHost::random` with getrandom 0.4, already a dependency (src/shared/uuid.rs:11).
- **Redirects**: the host follows none and lets the layer reply each `HttpRedirectDecide` with the coroutine's proposal: a CalDAV discovery stops, as 1.0.0 did, and a JMAP session follows on its own origin. The `.well-known/caldav` probe runs `http_well_known` on the CalDAV host and keeps its https-only rule (src/caldav/client.rs:154).
- **vdir and `FsHost`**: eleven requests of io-free's filesystem group (io-vdir src/coroutine.rs, `VdirIo`), a plain `FsHost::new()`, no held file, no lock, every sync flushed. The two probes calendula makes itself (src/vdir/client.rs:59 and 69) stay std::fs calls: they are no coroutine requests.

**io-pimdir.** It stays 1.0.0 from crates.io. It depends on no io-* crate, and on pimalaya-cli only under its own `cli` feature, which calendula leaves off (io-pimdir Cargo.toml), so it brings no family crate into the graph and cannot hold a second version of one. Its coroutine model is compiled inside the crate, but calendula resumes none of it: the four rusqlite entry points of section 1 are all it calls. Two models are in the binary, one pump only. The seam is src/pimdir: this change edits nothing under it.

**Cargo.toml.** `rust-version` 1.92. The TLS features forward to pimalaya-stream alone; `caldav`, `jmap`, `gcal` and `msgraph` add `dep:io-free`, `dep:io-http` and `pimalaya-stream/net`; `gcal` also `io-http/serde`, for `http_query_append`; `vdir` adds `dep:io-free` and `pimalaya-stream/fs`; the libraries are taken with `client` (and `ical`), without `std`, so a `*ClientStd` name no longer compiles. `[patch.crates-io]`: io-free, io-http, io-proxy, io-webdav, io-jmap, io-gcal, io-msgraph, io-vdir, io-oauth and pimalaya-stream on `coroutine-v2`, each entry waiting on that crate's v1.0.0 (packaging.md, "Released dependencies, patched only while unreleased"); io-google joins when io-gcal depends on it. pimalaya-config, pimalaya-cli and io-pimdir stay on crates.io.

**Deleted**: the hand pump and its stream (src/caldav/client.rs:164-194), calendula's own connect for Google and its `READ_TIMEOUT` (src/gcal/client.rs:42, 151-171), every `*ClientStd` name (5 connects, 18 test constructors), the `set_reconnect` scaffolding of three tests, the TLS and `vendored` forwarding to four libraries.

**Differences inherited from the libraries.** Each must show in the oracle as listed, and nowhere else.

| Difference | From | What a user sees | CHANGELOG |
|---|---|---|---|
| An `https://` proxy URL is refused (`proxy.url` and the environment) | pimalaya-stream | the backend fails where 1.0.0 tunnelled in clear | **BREAKING** in the library |
| A first proxy variable that is no proxy URL fails the connection | pimalaya-stream | a failure where 1.0.0 went direct | **BREAKING** in the library |
| Proxy URL credentials are percent-decoded; ones that could never authenticate are refused | pimalaya-stream | a fix, and a refusal for a SOCKS5 user without a password | Fixed |
| `http://proxy:80` reaches port 80, not 8080 | pimalaya-stream | a fix | Fixed |
| A write (PUT, DELETE, PROPPATCH, MKCALENDAR, POST, PATCH) lost with a reused connection fails with its network error, written once | io-http, owner ruling of 2026-12-06 | exit 1 where 1.0.0 sent it again (and could read a 412 or a 404 from its own first attempt) | Changed; the requirement moves (delta.md) |
| A request lost on the fresh connection it opened is not sent again, a safe one included | io-http | `account check` on a pinned `home` whose server closes the check's only connection unanswered exits 3 (row `ok: false`, uncoded) where 1.0.0 sent the PROPFIND again and passed | Changed |
| JMAP requests follow the session's origins; a session over https naming another scheme is refused | io-jmap, io-http | a server announcing an unreachable `apiUrl` host worked and now fails | Changed |
| Connect, TLS handshake and write wait one minute at most | the host, on pimalaya-stream | a blackholed server fails after one minute per address | Changed |
| ALPN is offered under native-tls | pimalaya-stream | nothing printed; the doc of src/config.rs:527 becomes false | Changed |
| Each written vdir file and its collection are flushed; a leftover temporary file fails the store | io-vdir | slower bulk writes, durable ones | Changed |
| Error wording: one level per message, the causes in `sources`; filesystem failures read `Permission denied on path` | every library (family ruling 14), io-free | the `error` and `sources` strings of a network, JMAP or filesystem failure; codes and exit codes unchanged | none (accepted for Himalaya on 2026-12-06) |
| A client connects at its first request (Google, Graph, CalDAV on `home`) | the host | the same command fails, with the request's message | none |
| Request bodies are not traced, URLs are logged redacted | the HTTP libraries | stderr at trace level | Changed |
| MSRV 1.92 | every library | packagers | Changed |

On the version: two entries are BREAKING in pimalaya-stream. Read strictly, calendula's next release is 2.0.0. The owner ruled for Himalaya on 2026-12-06 that the same refusals ship as security fixes in 3.1.0 (io-free family-migration tasks.md); by that reading calendula's is 1.1.0 (question 1).

## 4. Steps

Each slice ends on its check; a fresh review follows before any commit.

| Step | What | Check | Parallel |
|---|---|---|---|
| A1 | Baseline on master b5aeb15: test names and counts for each of the 12 CI sets, clippy per set, `cargo deny check`, `cargo tree -d`, the line counts of section 1 | the snapshot is written in this folder, 454 unit tests in it | with A2 |
| A2 | The oracle: the harness and the fixed command list (about 200 lines [E]), recorded on the released binary (v1.0.0) twice | two runs of the released binary agree, so what varies by itself is known first | with A1 |
| B | Branch `coroutine-v2`. Cargo.toml (features, pins, 1.92), src/net.rs, src/http.rs, src/script.rs, a `default_jmap_alpn` of calendula's own | clippy and tests on `rustls-ring` alone and `rustls-ring,pimdir` (no migrated backend in them); `cargo tree -d` shows one version of each family crate | no: shared files |
| C1 | CalDAV: src/caldav, the CalDAV part of src/account/check.rs, the well-known probe on the host | clippy and tests on `rustls-ring,caldav`, `native-tls,caldav`, `rustls-aws,caldav`; test names against A1 | C1 to C5 together: disjoint directories, each agent its own target directory |
| C2 | JMAP: src/jmap, the `jmap` and `jmaps` schemes mapped by the glue | `rustls-ring,jmap`; a session read from a `jmap://` server | |
| C3 | Google: src/gcal | `rustls-ring,gcal` | |
| C4 | Graph: src/msgraph | `rustls-ring,msgraph` | |
| C5 | vdir: src/vdir, src/vdir/host.rs | `rustls-ring,vdir` and `rustls-ring,vdir,pimdir` | |
| D | The whole: src/main.rs header, CONTRIBUTING.md, tests/google.rs and tests/microsoft.rs on io-oauth's names, the deadline tests under tests/ | the 12 sets, `cargo deny check`, the pimdir feature check of CI, no socket call in the unit test binary (`strace -f -e trace=socket,connect,bind`), no `ClientStd` in src | no |
| E | The oracle: released binary against migrated binary | every difference is a row of the table above or stops the change | no |
| F | Fresh review, one agent per area (HTTP host and CalDAV; JMAP, Google and Graph; vdir and packaging), fixes each with a test failing before | the 12 sets again, the oracle again | areas together |
| G | Commit and push on the owner's grant; the `live` job by `workflow_dispatch` on the branch, on the owner's word; fold delta.md, log, CHANGELOG | CI green, live jobs included | no |
| H | After the libraries' v1.0.0: pins dropped, one squash commit on master | the 12 sets, `cargo deny check`, the Releases job | no |

A slice needing a change in a file of step B stops and reports to the controller.

## 5. Stop criteria

- **S1**: a test of master (454 unit, 142 under tests/) dropped or renamed without its reason in tasks.md. Known ahead: the three `set_reconnect` tests change their body, the PROPFIND and REPORT ones keeping what they prove.
- **S2**: the oracle shows a difference in an exit code, a `code` or a `--json` value that is no row of the table of section 3.
- **S3**: the glue of the five connectors and the new host files passes 10,957 prod lines, +15 % of 9,528 [M]; expected about +400 [E]. A slice adding more lines than it deletes outside the host files reports it.
- **S4**: a behaviour change missing from delta.md, or a fix without a test failing on the code before.
- **S5**: calendula has no tests/alloc.rs. In its place, three invariants: the unit tests bind and connect no socket; `cargo tree -d` shows one version of every family crate; src names no `ClientStd`.

## 6. Order and prerequisites

Before the first line:

1. The library heads stand still, or are recorded: the audit lane landed three commits on 2026-12-07 while this plan was written, and the move of io-gcal onto io-google is still to come.
2. The owner's answers to section 9, and a git grant for the branch.
3. window-from-the-index parked.
4. io-gcal: either its move onto io-google is landed and pushed first (io-google needs its GitHub repository), or calendula takes io-gcal as it is and follows the rename later, one file (src/gcal/client.rs). Google cannot stay behind: one binary holds one io-http.

Place among the applications: the family plan puts Himalaya first, then cardamum, calendula and unfog, then neverest, carillon, ortie and sirup, then Android. calendula belongs right after Himalaya with cardamum: no daemon, no runtime, no io-pimdir coroutine to drive (neverest and Android drive them), the smallest glue. It is the first consumer of io-gcal's trait pair and, with cardamum, of io-webdav's and io-vdir's, so those libraries meet an application on the cheapest one before neverest.

### Decided once for cardamum and calendula

The twins have the same six directories, the same manifest shape, the same hand pump (cardamum src/carddav/client.rs:201-219) and the same scripted stream (src/script.rs, 79 and 100 lines, 25 lines apart) [M]. cardamum's own plan was not read.

| Decision | Recommendation |
|---|---|
| Host file layout | src/net.rs, src/http.rs, src/script.rs, src/vdir/host.rs; each network host an alias in the client.rs of its own connector directory, as Himalaya |
| The HTTP host | Himalaya's `HttpHost<C>` copied into each twin: the glue is not shared, and the two copies stay line for line alike |
| OAuth refresh | none: neither twin runs a flow in src; io-oauth's std client stays in the live suites |
| The `std` features | off on every family library, `client` alone, so the ruling is held by the compiler |
| pimalaya-config | crates.io 0.6.0: neither twin needs the branch's additions |
| Scripted network for the unit tests | each twin's own src/script.rs now; pimalaya-tests once it has a remote |
| The oracle shape | one ignored suite, tests/oracle.rs, taking the released binary's path from the environment; scratch vdir and pimdir stores; a scripted plain-HTTP loopback server for DAV and JMAP that records what it receives; for Google and Graph a loopback CONNECT proxy, named by the block's `proxy.url`, ending TLS with a generated certificate the block trusts through `tls.cert`, which the released binary honours too (the recipe of stream tests/net.rs, rcgen and rustls as dev-dependencies) |
| The deadline | `NET_TIMEOUT`, one minute, on connect, read and write, as Himalaya |
| Proxy credentials that could never authenticate | refused when the backend is built, as Himalaya's src/proxy.rs, in a change of its own after the oracle passes |
| The version | the same reading of the proxy refusals in both (question 1) |
| Order | cardamum first (smaller, 31,859 lines against 41,006, and first in the family plan), calendula second copying the four shared files and the harness, then adding Google. Either order works; what does not is both at once, each inventing its own |

## 7. Risks

- **A credential leaving its origin.** One connection per origin makes any server-supplied absolute URL a new destination for the bearer token; Himalaya's HTTP host met it in its Graph paging. Here every Graph link goes through io-msgraph's `page_get`, `event_list_from_link` and `event_delta_from_link` (src/msgraph/backend.rs:99, 205, 396, 538; src/msgraph/calendars/list.rs:35; src/msgraph/events/list.rs:53; src/msgraph/events/delta.rs:84), which refuse another origin. Detected by: one test per backend sending a link off origin and seeing nothing written, and the review reading every `Url::parse` of server data.
- **The closed-connection requirement.** backends.md promises that any CalDAV request is sent again, and `a_clear_is_sent_again_on_a_fresh_connection` (src/caldav/backend.rs:905) proves it for a PROPPATCH. After the port a connection the server closed is replaced before the write, but a write lost in the race fails. Detected by: that test, and a new one pinning the lost write.
- **A code lost in a renamed error.** The refusal readers downcast concrete types and match nested variants (src/caldav/client.rs:251-263, src/gcal/client.rs:184-195, src/msgraph/backend.rs:640 and 731, src/jmap/error.rs, src/vdir/client.rs:145-160, src/vdir/backend.rs:287-297 on the vanished `FileRead`). A variant one level deeper reads as no code: the command still fails, uncoded. Detected by: the oracle's refusal lines (401, 403, 404, 412, 429, 507 per backend), and a review table mapping each old arm to its new path.
- **The vdir unreadable filter.** src/vdir/backend.rs:159-173 drops the `NotFound` entries of the listing by `io::ErrorKind`; on `FsError` an inverted filter lists removed files as errors or hides unreadable ones. Detected by: tests/event_list.rs, the five vdir unit tests, an oracle line on an unreadable file.
- **Sockets in the unit tests.** Himalaya's host tests bind loopback listeners in src/http.rs; copied here they break the rule of 2026-11-26. Detected by: the `strace` check of step D; the deadline tests go under tests/, beside tests/proxy.rs.
- **JMAP origins and schemes.** A server whose session names an unreachable host passes on 1.0.0 and fails after; a `jmap://` or `jmaps://` server fails `UrlUnsupportedScheme` unless the glue maps it (section 2). Detected by: the oracle's JMAP server announcing its real loopback origin, one line where it does not, and one account written `jmap://127.0.0.1`.
- **Sessions.** The REPL and the MCP server keep one client across lines (src/session.rs), and their suites run on vdir alone (tests/repl.rs, tests/mcp.rs). Detected by: one REPL session per network backend in the oracle, the server closing the connection between two lines.
- **Libraries moving under the port.** Detected by: the heads recorded at step B, a re-lock only between slices, `git diff Cargo.lock` touching `source` lines alone.

## 8. Cost

In units of the family plan (one unit is one io-imap-sized port), about 0.4 unit [E]: 0.15 for the code, 0.15 for the oracle harness, 0.1 for the baseline, the review and the fold. The reasoning: this is no rewrite of coroutines but adapters following names onto hosts already written once. Himalaya moved its three HTTP adapters (20,125 lines) with 820 lines added and 619 deleted over 87 files [M, `git diff master..coroutine-v2 --shortstat`], about 4 % of them; the five connectors here hold 14,223 lines, so 600 to 1,000 touched lines [E]. The harness is the new work: no loopback server exists for DAV, JMAP, Google or Graph.

In sessions: two nights and a morning [E]. Night 1: A1, A2, B. Night 2: C1 to C5 in parallel, D, E. Morning: F, G on the owner's grants. If cardamum goes first and its four shared files and harness are copied, about 0.25 unit, one night and a morning [E].

## 9. Open questions for the owner

1. **The version.** Do the two proxy refusals ship in calendula 1.1.0 as security fixes, as ruled for Himalaya 3.1.0? Recommended: yes. The other way is 2.0.0, with a migration guide and the packaging round of a major.
2. **The twins' order.** cardamum first, calendula second on its files? Recommended: yes. The other way costs nothing in code; whichever goes first pays the template, about 0.15 unit.
3. **Google and Graph in the oracle.** Their origins are fixed https names, so no loopback server reaches them without ending TLS in the harness. Recommended: the CONNECT proxy with a generated certificate, two dev-dependencies (rcgen, rustls). The other way is the scripted unit tests and the live CI jobs alone for these two backends: 0.1 unit cheaper, and no two-binary comparison for half of the network glue.
4. **Where the oracle lives.** Recommended: in the repository, an ignored suite, kept for the re-locks before 1.0.0 of the libraries and for wave 5. The other way is a lane outside the repository, as Himalaya's comparisons were: nothing to maintain, nothing left for the next round.
5. **One minute on the connect and the write.** calendula's spec states no deadline. Recommended: the requirement of delta.md, Himalaya's. The other way is to bound reads only, keeping 1.0.0's unbounded connect: one line less, and a blackholed server holds a command for as long as the system does.
6. **io-google before or after.** Recommended: migrate on io-gcal as it stands and follow the rename later. Waiting costs nothing in code but blocks the whole binary on the repository's creation.
7. **A `.well-known/caldav` redirect to another origin.** Raised by the fresh review of 2026-12-07, unchanged from 1.0.0: a probe answered by a redirect to any `https` origin makes that origin the `base_url`, and the credential goes there with every request after (src/caldav/client.rs:188-203; `HttpWellKnownOutput.same_origin` is not read). The probe itself carries no credential, and the spec allows it ("whoever serves the domain's web root"). Recommended, as cardamum's question 7: log a warning when `same_origin` is false, a change of its own after this one. The other way is to refuse another origin, which breaks a provider whose web root redirects its DAV to a host of its own.
8. **Two minutes for a silent bare-https server.** Raised by the same review: `account check` on a `server` with no path, an `https` URL, whose server accepts and never answers, waits the probe's minute, then discovery's minute, about two minutes, where backends.md's "Network deadlines" reads as one. 1.0.0 had no bound on the probe at all. Recommended: keep it and word the requirement per request (each request its own minute), as the delta's text already says of each socket operation. The other way is one budget for the whole check, a deadline the host does not hold today.

## Defaults taken, to confirm

The owner has not ruled on section 9; the port runs on these defaults, each to confirm:

1. The next version is 1.1.0, the proxy refusals shipped as security fixes, as Himalaya 3.1.0.
2. The twins' order: cardamum first, calendula on its files (oracle/ folder, src/http_script.rs, src/http.rs, src/net.rs, src/vdir/host.rs).
3. Google and Graph in the oracle through cardamum's CONNECT responder ending TLS, in oracle/tools, no dev-dependency added to calendula.
4. The oracle lives in this change folder, as cardamum's.
5. Connect, handshake, read and write wait one minute at most, a new requirement (delta.md).
6. io-gcal ported as it stands, last, io-google a follow-up slice; a DAV write lost on a reused connection is not sent again (io-http); pimalaya-config stays on crates.io 0.6.0.

One more inherited difference, found at C1: a request lost on a fresh connection is not sent again (io-http resends a safe request only on a reused connection), so `account check` on a `home` whose server closes the check's only connection unanswered fails its row and exits 3, where 1.0.0 resent the PROPFIND and passed.
