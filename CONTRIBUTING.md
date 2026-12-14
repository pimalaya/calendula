# Contributing guide

Thank you for investing your time in contributing to Calendula.

Whether you are a human or an AI agent, read these in order before touching the code:

1. the [Pimalaya README](https://github.com/pimalaya) for what the project is and how its repositories stack;
2. the [Pimalaya CONTRIBUTING](https://github.com/pimalaya/.github/blob/master/CONTRIBUTING.md) guide, which chains to the shared architecture and guidelines;
3. the inline header documentation, starting with src/main.rs: it is the architecture document of this crate;
4. the cairn/ folder, which follows [Cairn](https://github.com/pimalaya/cairn): spec/ is current truth, changes/ holds in-flight proposals (landed ones move to changes/archive/), and log/ is the dated history; `sh cairn/verify.sh` checks the structure.

Everything below documents only what differs from the Pimalaya standards.

## Where changes belong

Calendula owns no protocol code. It aggregates the backends, renders the results and reads the configuration, and everything on the wire or on disk belongs to the crate that speaks that protocol: [io-webdav](https://github.com/pimalaya/io-webdav) for CalDAV, [io-gcal](https://github.com/pimalaya/io-gcal), [io-msgraph](https://github.com/pimalaya/io-msgraph), [io-vdir](https://github.com/pimalaya/io-vdir) and [io-pimdir](https://github.com/pimalaya/io-pimdir), with [ical-rs](https://github.com/pimalaya/ical) for iCalendar itself.

The cross-backend layer is owned here rather than by an aggregator crate: the shared types live in src/shared, and each backend maps them onto its protocol crate through its own backend.rs. A verb some backends serve with the same result joins the unified API, each backend declaring its level in src/capability.rs (`full`, `partial`, `server` or `none`); a concept only one protocol has, or one whose result differs, belongs to that protocol's command family.

## Feature matrix

Each backend sits behind its own cargo feature, and a network backend needs one of the TLS providers `rustls-ring`, `rustls-aws` or `native-tls`. Several may be built in, a backend block's `tls.provider` choosing among them. The default set is every backend, `rustls-ring` and `vendored`.

| Feature       | What it pulls in                                                          |
|---------------|---------------------------------------------------------------------------|
| `caldav`      | io-webdav (`client`) on the remote catalogue: the CalDAV backend          |
| `jmap`        | io-jmap (`client`) on the remote catalogue and ical-rs's JSCalendar conversion: the JMAP for Calendars backend |
| `gcal`        | io-gcal (`client`) on the remote catalogue: the Google Calendar API v3 backend and its iCalendar projection |
| `msgraph`     | io-msgraph (`client`) on the remote catalogue: the Microsoft Graph calendar backend and its iCalendar projection |
| `vdir`        | io-vdir (`client`) on the local catalogue: the local vdir home            |
| `pimdir`      | io-pimdir with its search index: the local pimdir store, its own blocking client |
| `rustls-ring` | Rustls with the ring crypto provider, the default TLS provider, on io-net-std alone |
| `rustls-aws`  | Rustls with the aws-lc crypto provider, on io-net-std alone               |
| `native-tls`  | the platform TLS stack, on io-net-std alone                               |
| `vendored`    | SQLite, and OpenSSL under `native-tls`, built from source rather than linked |

Every coroutine runs on an io-free catalogue of the std host crate of each domain (src/app.rs): the local one (files, environment, processes, random bytes, on io-fs-std, io-env-std, io-process-std and io-random-std) loads the configuration, runs the secret commands and serves vdir; the remote one, one per network backend client, runs io-http's layer and the protocol coroutines over calendula's net module wrapping [pimalaya/io-net-std](https://github.com/pimalaya/io-net-std)'s one, which decides each connection's proxy and TLS from the backend's `tls` and `proxy` tables. The protocol crates take their `client` feature and ship no client: calendula calls their extension traits (`WebdavRun`, `JmapRun`, `GcalRun`, `MsgraphRun`, `VdirRun`) on its `App`.

A build with no backend compiles too: it serves `account list`, `completion`, `manual` and `json-schema`, the commands needing a backend failing.

The unified client is cfg-gated per backend, so the default build hides what a single-backend build breaks. Before a change lands, run clippy and the tests over the twelve sets the `features` job of .github/workflows/tests.yml checks:

```sh
for set in "" "--all-features" \
  "--no-default-features --features rustls-ring" \
  "--no-default-features --features rustls-ring,caldav" \
  "--no-default-features --features rustls-ring,jmap" \
  "--no-default-features --features rustls-ring,gcal" \
  "--no-default-features --features rustls-ring,msgraph" \
  "--no-default-features --features rustls-ring,vdir" \
  "--no-default-features --features rustls-ring,pimdir" \
  "--no-default-features --features rustls-ring,vdir,pimdir" \
  "--no-default-features --features native-tls,caldav" \
  "--no-default-features --features rustls-aws,caldav"
do
  nix develop --command cargo clippy --locked --all-targets $set -- -D warnings
  nix develop --command cargo test --locked $set
done
```

The tests build an index through a dev-dependency on io-pimdir's `indexer`, which turns its `calendar` domain on in every test build. The same job therefore checks that the binary itself carries `calendar`, `client` and `search`, and not `indexer` (without `calendar` a calendar hit carries no snippet):

```sh
nix develop --command cargo tree --locked -e normal,features -i io-pimdir \
  --no-default-features --features rustls-ring,pimdir
```

## Testing against a real provider

tests/google.rs, tests/microsoft.rs and tests/fastmail.rs run the built binary against Google (Calendar API and CalDAV), Microsoft Graph and Fastmail CalDAV, each account taken from a backend section of config.sample.toml with the provider's server and auth set over it. Every test is ignored unless `--ignored` is given. CI never runs them on push: the `live` job of .github/workflows/tests.yml runs weekly (Mondays, 04:00 UTC) and by hand (`gh workflow run tests.yml`), and a release runs it by hand on the commit to tag.

The `anonymous` tests use a made-up credential and touch no account:

```sh
nix develop --command cargo test --test google -- --ignored anonymous::
```

The `credentialed` tests only read the Pimalaya test accounts (`account check`, `calendar list`, `event list`). They mint their own token from `CALENDULA_GOOGLE_SERVICE_ACCOUNT_KEY` (or `CALENDULA_GOOGLE_SERVICE_ACCOUNT_KEY_FILE`) for Google, and from `CALENDULA_MICROSOFT_TENANT_ID`, `CALENDULA_MICROSOFT_CLIENT_ID` and `CALENDULA_MICROSOFT_CLIENT_SECRET` for Microsoft.

Google's CalDAV tests mint a token of the full `https://www.googleapis.com/auth/calendar` scope alone, its server refusing the narrower ones; Fastmail has no credentialed suite. Load a secret into the variable from your secret store, and keep `RUST_LOG` at `debug` at most, trace logs carrying tokens.
