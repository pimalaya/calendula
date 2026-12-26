---
cairn: log
change: two-level-tests
landed: 2026-12-14
---

# Two test levels

GUIDELINES tests-002 and the owner's rulings 1 to 9 of io-free cairn/changes/family-two-level-tests, carried out by cairn/changes/two-level-tests (still active: the owner rows listed below remain). Unit tests now drive coroutines by hand or assert pure decisions over built errors; the scripted network built into the binary under `cfg(test)` is gone; tests/ runs the binary on local files and the live provider suites only. Nothing a user sees changes, so no CHANGELOG entry.

## What landed

- Pure decisions (U and P rows) extracted and used by the paths they came from: src/caldav/backend.rs (`calendar_patches`, `mkcalendar_duplicate`, `find_listed`, `create_refusal`, `read_refusal`, `page_places`, `placed`, `after_any_refused`), src/caldav/client.rs (`probed_root`), src/gcal/backend.rs (`gcal_patch_refusal`, `calendar_patch`, `list_params`, `live_event`, `painted`), src/gcal/request.rs (`request`), src/jmap/backend.rs (`stale`, `held_in`, `create_args`, `created_id`, `query_options`, `query_more`, `empty_listing`, the `Calendar/set` argument builders, `hatch_retry`), src/msgraph/backend.rs (`reread_outcome`, `listed_places`, `listing`, `conflicts`), src/msgraph/events/get.rs (`event_read`), the Graph output builders as `From<MsgraphPage<_>>`, src/shared/event/delete.rs (`checked`), src/app/remote.rs (`remote_view`).
- App-owned io-free coroutines for the flows whose request order matters, each unit tested through a hand driver copied into its test module: `caldav_check`, `caldav_calendar_create`, `caldav_item_update`, `gcal_calendar_create`, `gcal_event_create`, `msgraph_event_create`, `msgraph_event_read`, `msgraph_event_update`, `msgraph_event_delete`; the backend methods run them on their `App`.
- Seams and fakes removed from production code: src/http_script.rs (153 lines) and its `mod` line, `NetModule::Script` (src/app/net.rs now `pub struct NetModule(NetHostStd)`), `App::scripted` and `App::sent`, `CaldavClient::scripted` and `from_parts`, `GcalClient::scripted` and `gcal::client::scripted`, `MsgraphClient::scripted`, `JmapClient::from_parts`, `CalendarClient::over_msgraph` and `into_msgraph`, the 665-line `msgraph::backend::scripted` test module, and the store fixture `StoreDir`, `store_dir`, `sync_from` of src/pimdir/client.rs, copied into the test modules using it. `SCAN_BATCH` is no longer a `cfg(test)` constant: `PimdirBackend` holds a `scan_batch` field, 500 from `new`, set to 7 by the test store helper. The pimdir oracle cuts its own window, so `window` loses its test `cfg`. `cfg(test)` gates the closing test modules alone.
- tests/: tests/common.rs split into tests/google.rs, tests/microsoft.rs and tests/fastmail.rs; tests/deadline.rs and tests/proxy.rs (hand-written loopback peers) deleted. New credentialed live tests, `#[ignore]`d, compiled but not run here: Google `gcal_series_creates_its_exceptions`, `gcal_create_of_a_held_uid_is_a_duplicate`, `gcal_calendar_update_clears_the_description_and_paints`, `gcal_delete_on_a_stale_if_match_is_refused`; Microsoft `graph_series_creates_its_exceptions`, `graph_event_of_another_calendar_is_not_found`, `graph_delete_on_a_moved_change_key_is_refused`, each in a calendar it creates and deletes.
- Every `super::` path became a `crate::` one, and inline-qualified item and macro paths became imports (GUIDELINES crate-004), feature-gated like the items using them. Left inline: crate-root functions (`serde_json::from_str`, `toml::from_str`, `tempfile::tempdir`, `blake3::hash`, `getrandom::fill`), paths in serde and schemars attribute strings, and 13 sites whose bare name would clash (`anyhow::Result` and `anyhow::Error` beside std's, `std::error::Error` and `pimalaya_cli::error::partial_outcome_of` beside a module named `error`, `std::fmt::Result`, `pimalaya_cli::account::BackendCheck` named by the local alias of the same name).
- cairn/spec/packaging.md: new requirement "Two test levels"; "Live provider suites" now has each suite carry its own helpers and its writing tests create and delete their calendar; the io-free requirement allows the unit tests' hand drivers.

## Tests that left

- 16 D rows of src/, each with the library test covering it in cairn/changes/two-level-tests/tasks.md ("D covers").
- tests/deadline.rs `a_silent_server_fails_the_check_at_the_read_deadline` and `a_silent_tls_server_fails_the_check_at_the_handshake_deadline`: src/app/remote.rs `a_silent_server_fails_at_the_network_deadline` asserts the view's three `NET_TIMEOUT` deadlines; the deadline firing is io-net-std's.
- tests/proxy.rs (4 tests over a fake proxy): the proxy tables stay unit-covered by src/config.rs `an_account_proxy_fills_every_backend_naming_none`; the container rewrite is gap G1.
- The 15 tests of `msgraph::backend::scripted` moved to `msgraph::backend::tests` under the same names.

Counts with `cargo test --all-features` (the default features give the same): src/ 466 before, 451 after; tests/ 139 tests in 24 binaries before (119 run, 20 ignored live), 140 in 21 after (113 run, 27 ignored live).

## Left for the owner

Q2 (coroutines beyond the ten O rows), Q3 (only the `hatch_retry` decision landed), Q5 to Q10 of the proposal; gaps G1 to G4 (no container suite exists), G7 (no Fastmail credentialed job), G8 (no real cover); a real TLS peer, which needs rustls as a dev-dependency and a test CA, both changing Cargo.lock; whether src/app/net.rs gives way to io-net-std's module named straight in `app!`.

Gate: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` over the twelve feature sets of the `features` job, `cargo test --all-features` and the default features, `cargo deny check`, cairn/verify.sh.
