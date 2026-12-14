---
cairn: spec
capability: packaging
status: current
---

# Packaging

### Requirement: calendula is an application, not a library
The crate SHALL ship a binary only, with no library target. Its architecture document is the src/main.rs header, not a separate file, and the manifest carries no `documentation` field and no docs.rs metadata.

### Requirement: One cargo feature per backend
Each backend SHALL sit behind its own cargo feature (`caldav`, `jmap`, `gcal`, `msgraph`, `vdir`, `pimdir`), pulling its io-* crates through `dep:`. A network backend's feature SHALL turn on io-net-std and pimalaya-config's `net-std`, so a build pays for the net module only when a backend needs it; the local catalogue's modules (io-fs-std, io-env-std, io-process-std, io-random-std) are in every build, the configuration loading on them. A build with none SHALL compile: it serves `account list`, `completion`, `manual` and `json-schema`, and `account check` and the unified commands fail: with `backend-not-built` on an account carrying the block of a backend it leaves out, else no backend matching being configured.

`gcal` SHALL additionally pull the time zone database its projection mints definitions from, so a build without that backend pays neither the dependency nor its embedded data.

### Requirement: TLS providers are orthogonal
`rustls-ring` (the default), `rustls-aws` and `native-tls` SHALL each select an io-net-std provider and forward to io-net-std alone, weakly, the protocol crates declaring no TLS feature: a provider SHALL build no network host in a build without a network backend. `vendored` SHALL forward, weakly, to io-net-std and io-pimdir. pimalaya-config SHALL come with its `net` feature, the `tls` and `proxy` tables, in every build, and with `net-std`, their projection onto io-net-std, only from the network backend features. The `features` job of .github/workflows/tests.yml SHALL fail when a build of the local backends with a TLS provider (`rustls-ring,vdir`, `rustls-ring,pimdir`, `rustls-ring,vdir,pimdir`) has io-net-std, io-http, io-socks, rustls or native-tls among its normal dependencies.

### Requirement: Released dependencies, patched only while unreleased
Dependencies SHALL name released versions. A `[patch.crates-io]` entry is allowed only while a needed change rides unreleased upstream, the cairn change adding it SHALL say what it waits on (Cargo.toml carrying no comment in its dependency or patch sections), and it SHALL be dropped as that crate publishes.

### Requirement: No aggregator dependency
calendula SHALL depend on the protocol crates directly and own the abstraction over them. The retired per-domain aggregators (io-calendar and its siblings) SHALL NOT be reintroduced.

### Requirement: The sample ships beside the binary
The Nix package SHALL install config.sample.toml as share/doc/calendula/config.sample.toml, the release archives SHALL carry it with the share/ of the build they come from, and install.sh SHALL copy it to the same path under its prefix when the downloaded archive holds it, so the first-run welcome copies it rather than downloading it.

### Requirement: Dependencies name their features
Every dependency, build and dev ones included, SHALL be declared with `default-features = false` and the features calendula uses, each checked against the item it gates, so a default turned on upstream never reaches the binary. A feature only one backend needs SHALL be turned on by that backend's cargo feature. url takes no `serde`, `caldav.home` being read as a string and parsed by calendula. A dependency nothing uses SHALL be removed, and a crate the tests alone use SHALL be a dev-dependency.

### Requirement: Hosts are ASCII
calendula SHALL build url's IDNA without a Unicode back end, `idna_adapter` being pinned to 1.0.0 in Cargo.toml. A host SHALL be written in ASCII, an internationalised one in its Punycode form (`xn--…`), and a CalDAV `server` or `home` with a non-ASCII host SHALL be refused when parsed, naming the host and the way out, "Host `bücher.example` is not ASCII: write it in its Punycode form (xn--...)": `home` when the configuration loads, `server` when the account connects. The Google Calendar and Microsoft Graph hosts are fixed ASCII names.

#### Scenario: An internationalised CalDAV server
- GIVEN `caldav.server = "https://bücher.example/dav/"`
- WHEN the account connects
- THEN the server is refused before any connection, the message naming `bücher.example` and its Punycode form, and the same account connects with `caldav.server = "https://xn--bcher-kva.example/dav/"`

### Requirement: Dependency checks pass clean
`cargo deny check` SHALL pass its advisories, bans, licences and sources checks over the targets deny.toml lists, which are the release targets and the ones people build from source, allowing only the licences the tree carries. A duplicate the tree cannot avoid stays a visible warning rather than a skip: today getrandom 0.2 (ring 0.17) and syn 2 (derive_more-impl under inquire's crossterm, windows-core under chrono on Windows).

### Requirement: Every backend builds alone
`cargo clippy --all-targets -- -D warnings` and `cargo test` SHALL pass with the default features; with `--all-features`; with `--no-default-features` and a TLS provider alone (`rustls-ring`), the build with no backend; with `rustls-ring` and each backend feature alone (`caldav`, `gcal`, `msgraph`, `vdir`, `pimdir`); with the other TLS providers beside CalDAV (`native-tls,caldav`, `rustls-aws,caldav`); and with the two local backends together (`rustls-ring,vdir,pimdir`), checked in CI by the `features` job of .github/workflows/tests.yml. The devshell SHALL carry OpenSSL, so `native-tls` builds without `vendored`. Code only some backends use SHALL be gated on the item with exactly those features, never allowed crate-wide; a lint only the build with no backend raises on an item every build keeps (an argument no arm reads, a stand-in variant never built) SHALL be allowed on that item, or once on the module, in that build alone. A backend's configuration block SHALL stay compiled with its backend alone, as "Unknown fields" (config) says, so a build loads the block of a backend it leaves out unread.

#### Scenario: The build with no backend
- GIVEN `--no-default-features --features rustls-ring`
- WHEN `cargo clippy --all-targets -- -D warnings` runs
- THEN it passes, where it reported the unified client's arguments unread and its stand-ins never built

#### Scenario: A block for a compiled-out backend
- GIVEN a vdir-only build and an account whose `caldav` block carries an unknown key
- WHEN `account list` reads the configuration
- THEN the account is listed with vdir, and caldav as not built, where a build with `caldav` refuses the key

### Requirement: Live provider suites
The binary SHALL carry one ignored integration suite per provider under tests/ (google.rs for the Google Calendar API and Google CalDAV, microsoft.rs for Microsoft Graph, fastmail.rs for Fastmail CalDAV), run with `--ignored`, each carrying its own copy of the helpers it uses. Each SHALL hold an `anonymous` module that runs every backend the provider offers on a made-up credential and touches no account, its accounts taken from the backend sections of config.sample.toml with the provider's server and auth set over them, so a backend section drifting from the schema fails it, and asserting the exit code of the output contract (3 with the `account check` report, 1 with the failure object) and a message naming the refusal in calendula's words (`HTTP 401`). It MAY hold a `credentialed` module that mints its own token from `CALENDULA_`-prefixed variables, reads (`account check`, `calendar list`, `event list`) and writes only in calendars it creates, failing naming the variables it misses, which CI runs in the upstream repository only and once its secrets exist; Google's SHALL mint, for the Google Calendar API, a token of `calendar.events` and `calendar.calendarlist.readonly` alone, and, for Google CalDAV, whose server refuses those, a token of the full `calendar` scope alone, its CalDAV tests reading the primary calendar (the CalDAV id `events`) and its writes taking the full scope too. A token or password SHALL reach the binary through a command reading its environment, never argv nor the configuration, and no assertion SHALL print a token, a secret or an event's value. CI SHALL run each suite in its own job at `RUST_LOG=debug` at most, by hand (`workflow_dispatch`) and weekly (Mondays, 04:00 UTC), never on push, a push storm burning the providers' quotas; a release runs them by hand on the commit to tag. A test that writes SHALL create its own calendar, named after its purpose and the time (`calendula-live-<purpose>-<millis>`), write only there, and delete it when it ends, failed or not.

### Requirement: Two test levels
The binary SHALL keep two test levels (GUIDELINES tests-002). Unit tests SHALL live in src/, in the closing test module of the file they test, and SHALL open no socket and run no stand-in network: a coroutine is driven by a hand driver (resume it, answer each yield with a built reply, collect the requests it sent) copied into each test module using it, the only `Pump` loop src/ holds; a failure policy is a pure decision tested over built library errors (`after_any_refused`, `hatch_retry`, `reread_outcome`); an orchestration whose request order matters is an app-owned io-free coroutine tested by hand (`caldav_check`, `caldav_calendar_create`, `caldav_item_update`, `gcal_calendar_create`, `gcal_event_create`, `msgraph_event_create`, `msgraph_event_read`, `msgraph_event_update`, `msgraph_event_delete`). Integration tests SHALL live in tests/ and run the built binary against real implementations only: local files, the OS and the live provider suites, never a hand-written peer. Production code SHALL hold no test code: no `cfg(test)` item outside the closing test modules, no scripted constructor and no test-only module in a catalogue. A helper several test modules or suites need SHALL be copied into each, never shared through a test module or a tests/common.rs.

#### Scenario: A scripted network in a unit test
- GIVEN a unit test answering a backend's requests through a module plugged into the remote catalogue
- WHEN the change lands
- THEN it is refused in review: the test drives the coroutine by hand or asserts a pure decision over a built error

### Requirement: calendula runs on io-free catalogues
calendula SHALL run every coroutine of io-http, io-webdav, io-jmap, io-gcal, io-msgraph, io-vdir and pimalaya-config on an io-free catalogue declared with `app!` from the std host of each domain (src/app.rs), and src/ SHALL hold no hand-written pump loop outside the unit tests' hand drivers and no proxy or TLS glue of its own, a host being built only by its module, from its view, when the catalogue is. The local catalogue (io-fs-std, io-env-std, io-process-std, io-random-std) SHALL load the configuration, run the secret commands, lending the terminal when there is one, and serve vdir. The remote catalogue (calendula's net module, wrapping io-net-std's blocking one, and io-env-std) SHALL serve the four network backends, one `App` per backend client built from a `NetView` of one profile, projected from the backend's `tls` and `proxy` tables by pimalaya-config's `profile_view`, the `App` sharing its view (`Arc<NetView>`) rather than borrowing it, so nothing is leaked; the client SHALL hold the `App` beside its library's session (`WebdavSession`, `JmapClientState`, `GcalSession`, `MsgraphSession`) and call the library's extension traits (`WebdavRun`, `JmapRun`, `GcalRun`, `MsgraphRun`, `VdirRun`) on it, or run a coroutine no command wraps through the session's own `run` inside `app.run`. Those libraries SHALL be taken with their `client` feature, which ships no client. pimdir is the exception: calendula uses io-pimdir's 1.x client as it is and pumps none of its coroutines. The live suites SHALL mint their tokens through io-oauth's `Oauth20Run` on a catalogue of their own.

#### Scenario: A host built by hand in src
- GIVEN a backend or a command building a `NetHostStd` or looping on `Pump::resume`
- WHEN the change lands
- THEN it is refused in review: the catalogue builds every module from its view, and `app.run` pumps

### Requirement: Minimum Rust version
`rust-version` SHALL be 1.92, the single MSRV of the family's libraries.
