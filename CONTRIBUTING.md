# Contributing guide

Thank you for investing your time in contributing to Calendula.

Whether you are a human or an AI agent, read these in order before touching the code:

1. the [Pimalaya README](https://github.com/pimalaya) for what the project is and how its repositories stack;
2. the [Pimalaya CONTRIBUTING](https://github.com/pimalaya/.github/blob/master/CONTRIBUTING.md) guide, which chains to the shared architecture and guidelines;
3. the inline header documentation, starting with src/main.rs: it is the architecture document of this crate;
4. the cairn/ folder, which follows [Cairn](https://github.com/pimalaya/cairn): spec/ is current truth, changes/ holds in-flight proposals (landed ones move to changes/archive/), and log/ is the dated history; `sh cairn/verify.sh` checks the structure.

Everything below documents only what differs from the Pimalaya standards.

## Where changes belong

Calendula owns no protocol code. It aggregates the backends, renders the results and reads the configuration, and everything on the wire or on disk belongs to the crate that speaks that protocol: [io-webdav](https://github.com/pimalaya/io-webdav) for CalDAV, [io-jmap](https://github.com/pimalaya/io-jmap), [io-gcal](https://github.com/pimalaya/io-gcal), [io-msgraph](https://github.com/pimalaya/io-msgraph), [io-vdir](https://github.com/pimalaya/io-vdir) and [io-pimdir](https://github.com/pimalaya/io-pimdir), with [ical-rs](https://github.com/pimalaya/ical) for iCalendar itself.

The cross-backend layer is owned here rather than by an aggregator crate: the shared types live in src/shared, and src/shared/run.rs runs each unified verb on [io-pim](https://github.com/pimalaya/io-pim)'s contract, which every protocol crate binds itself to (its `pim` feature), src/config/pim.rs translating an account's blocks. A verb some backends serve with the same result joins the unified API, each binding declaring its level (`full`, `partial`, `server` or `none`), src/capability.rs wording the ones it leaves out; a concept only one protocol has, or one whose result differs, belongs to that protocol's command family.

## Feature matrix

Each backend sits behind its own cargo feature, and a network backend needs one of the TLS providers `rustls-ring`, `rustls-aws` or `native-tls`. Several may be built in, a backend block's `tls.provider` choosing among them. The default set is every backend, `rustls-ring` and `vendored`.

| Feature       | What it pulls in                                                                  |
|---------------|-----------------------------------------------------------------------------------|
| `caldav`      | io-webdav (`client`, `pim`) on the app catalogue: the CalDAV backend              |
| `jmap`        | io-jmap (`client`, `pim`, `ical`) on the app catalogue: the JMAP backend          |
| `gcal`        | io-gcal (`client`, `pim`, `ical`) on the app catalogue: the Google Calendar API   |
| `msgraph`     | io-msgraph (`client`, `pim`, `ical`) on the app catalogue: the Graph API          |
| `vdir`        | io-vdir (`client`, `pim`, `ical`) on the app catalogue: the local vdir home       |
| `pimdir`      | io-pimdir (`client`, `pim`, `search`): the pimdir store, its own blocking client  |
| `rustls-ring` | the default TLS provider, on io-net-std alone                                     |
| `rustls-aws`  | Rustls with the aws-lc crypto provider, on io-net-std alone                       |
| `native-tls`  | the platform TLS stack, on io-net-std alone                                       |
| `vendored`    | SQLite, and OpenSSL under `native-tls`, built from source rather than linked      |

A unified command runs on the backend's io-pim binding, a raw one on its library's own commands (`app.caldav_item_list(session, ..)`), both on an io-free catalogue declared with `app!` over the std host crate of each domain ([pimalaya/io-net-std](https://github.com/pimalaya/io-net-std) and its siblings io-env-std, io-fs-std, io-process-std, io-random-std and io-time-std): src/app.rs declares the one catalogue, on which the backends, the configuration loading and the secret commands run, its net module, which decides each connection's proxy and TLS, coming with a network feature, its random module with `caldav` and `vdir` and its time module with `msgraph`. A client (src/client.rs) runs every backend of its account on one `App`, each network one connecting with a profile of its own (src/config/pim.rs, src/config/net.rs). The protocol crates take their `client` and `pim` features.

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
