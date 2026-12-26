---
cairn: tasks
change: two-level-tests
---

# Tasks

Ordered so no behaviour leaves silently: every rewrite lands before the seam it frees is removed, and each step records the test count per binary before and after (`cargo test --all-features`, the default features and the twelve sets of the `features` job, since most scripted tests are feature-gated), a test leaving only with its row of proposal.md.

## 0. Rulings

- [ ] Owner rulings on Q1 to Q10 of proposal.md; Q2 (the reach of the O coroutines) and Q4 (`SCAN_BATCH`) shape steps 2 and 4. Ruled by the run brief of 2026-12-14: Q1 (D rows go once their cover is named, below) and Q4 (see step 4); Q2, Q3 (the P row alone landed), Q5 to Q10 stay with the owner.
- [x] For each D row, the library test named still exists on the library's pinned branch, or its library names the test replacing it after its own two-level change (Q1). D covers, checked on the `coroutine-v2` branches on 2026-12-14 (four io-http names moved to unit tests of src/layer.rs):
  - `a_home_propfind_is_sent_again_on_a_fresh_connection`, `a_listing_lost_with_its_connection_is_sent_again`: io-http src/layer.rs `after_error_resends_a_safe_request_lost_with_a_reused_connection` (PROPFIND among `HTTP_SAFE_METHODS`), tests/layer.rs `reused_connection_lost_before_the_response_is_retried`.
  - `a_home_closing_the_only_connection_fails_the_row_unresent`: io-http src/layer.rs `after_error_fails_on_a_new_connection`.
  - `a_colour_is_written_in_apples_namespace`: io-webdav tests/rfc4791.rs `a_calendar_color_is_written_in_the_apple_ical_namespace`.
  - `a_clear_lost_with_its_connection_is_not_sent_again`: io-http src/layer.rs `after_error_fails_a_write_lost_with_a_reused_connection` (PROPPATCH listed); io-webdav's `a_write_lost_on_a_reused_connection_is_sent_once` no longer exists.
  - `a_listed_item_id_is_decoded`: io-webdav tests/rfc4791.rs `a_listed_calendar_or_item_id_is_decoded_when_its_encoding_gives_it_back`.
  - `a_created_item_is_named_as_the_listing_names_it`: src/caldav/backend.rs `a_resource_name_comes_from_the_uid_when_it_is_url_safe`; io-webdav src/rfc4918.rs `an_encoded_id_is_sent_and_returned_as_it_stands`.
  - `a_caldav_listing_keeps_the_whole_item`: io-webdav tests/rfc4791.rs `an_item_keeps_its_calendar_data_whole`.
  - `a_discovery_naming_another_origin_stays_on_the_configured_one`: io-webdav src/client.rs `a_principal_named_on_another_origin_is_asked_on_the_base_url`.
  - `a_raw_report_is_sent_again_on_a_fresh_connection`: io-http src/layer.rs `after_error_resends_a_safe_request_lost_with_a_reused_connection` (REPORT among `HTTP_SAFE_METHODS`).
  - `an_id_holding_a_hash_or_an_at_names_its_own_resource`: io-gcal tests/paths.rs `writes_every_id_as_one_encoded_segment`.
  - `a_url_off_the_api_origin_sends_nothing`: src/shared/raw_json.rs `a_full_url_off_the_api_origin_is_coded_request_origin`.
  - `a_calendar_page_link_off_the_graph_origin_is_not_followed`: io-msgraph tests/coroutines.rs `rejects_a_link_off_the_graph_origin`.
  - `no_instances_request_spans_five_years_or_more`: io-msgraph src/v1/rest/users/events/ical.rs `a_series_over_five_years_is_cut_in_windows_graph_accepts`.
  - `a_read_lost_with_its_connection_is_sent_again`: io-http tests/layer.rs `reused_connection_lost_before_the_response_is_retried`.
  - `a_write_lost_with_its_connection_is_not_sent_again`: io-http src/layer.rs `after_error_fails_a_write_lost_with_a_reused_connection` (POST listed).

## 1. Pure rewrites (U, P), the fake untouched

- [x] src/caldav/backend.rs: extract `calendar_patches`, `mkcalendar_duplicate`, `find_listed`, `create_refusal`, `read_refusal`, `page_places` and `placed`; rewrite its 13 U rows over built `WebdavClientError` and `WebdavUnreadableEntry` values.
- [x] src/caldav/backend.rs: extract `after_any_refused(read) -> UpdateRetry` (`Gated(etag)`, `NotFound`, `Fail`) from `update_existing`; its P row becomes one test per read outcome (ETag, none, 400, 404, 410, another failure).
- [x] src/caldav/client.rs, src/caldav/propfind.rs, src/caldav/report/entries.rs, raw.rs, sync.rs: assert `open`'s `session.layer.alpn`, extract `probed_root` and the commands' output builders; rewrite their 10 U rows.
- [x] src/account/check.rs: `unauthenticated` over a built 401, `checked` over a built Graph refusal (2 U rows).
- [x] src/gcal/backend.rs, calendars.rs, request.rs: extract `gcal_patch_refusal`, the listing params builder, `live_event`, the calendar patch builder and the request builder; rewrite their 13 U rows over built `GcalApiError` values and parsed events.
- [x] src/jmap/backend.rs: extract `stale`, the `calendarIds` decision of `held`, `create_args`, `created_id`, `query_more`, `empty_listing` and the `Calendar/set` argument builders; rewrite its 10 U rows; extract `hatch_retry(err: &JmapSetError, retried: bool) -> HatchStep` for its P row.
- [x] src/msgraph/backend.rs, client.rs, cli.rs, src/shared/event/delete.rs: extract `reread_outcome`, `listed_places`, `conflicts` and the lookup fallback of `check`; rewrite their 20 U rows over built `MsgraphSendError::Api` values; the JSON `refusal` envelope helper copied into each test module needing it (ruling 5).
- [x] src/app/remote.rs: extract `remote_view(profile: NetProfileView) -> NetView` from `App::remote`; the two U rows of tests/deadline.rs become one unit test asserting the three `NET_TIMEOUT` deadlines.
- [x] Each extracted function is used by the production path it came from, unchanged in behaviour; no production change to make a test pass.

## 2. O coroutines, app-owned, unit tested by hand

- [x] A small hand driver (resume the coroutine, answer each yield with canned bytes, collect what it writes) copied into each test module using it: src/account/check.rs, src/caldav/backend.rs, src/gcal/backend.rs, src/msgraph/backend.rs (ruling 5; no shared test module).
- [x] `caldav_check` (discovery, then PROPFIND Depth 0 on a pinned `home`), replacing the body of `check_caldav_client`: 2 O rows.
- [x] `caldav_calendar_create` (MKCALENDAR, duplicate decision, colour read back): 1 O row.
- [x] `caldav_item_update` (PUT `If-Match: *`, GET on 412, `after_any_refused`, PUT on the read ETag): 1 O row.
- [x] `gcal_calendar_create` (insert, then paint naming the created id on failure): 1 O row.
- [x] `gcal_event_create` (`iCalUID` pages, insert or import, instances then gated PUT per override, master deleted on failure): 2 O rows, plus the undo case.
- [x] `msgraph_event_create` (master, instances and per-change delete or patch, master deleted on failure): 2 O rows.
- [x] `msgraph_event_read`, `msgraph_event_update`, `msgraph_event_delete` (the `check_held` probe first): 1 O row, one case per coroutine.
- [ ] Per Q2: the other ordered flows named there turned into coroutines with their own unit tests, or recorded as left to the live suites. Left with the owner (Q2): no coroutine beyond the ten O rows; `hatch_retry` landed as the P row alone (Q3).
- [x] Each backend method runs its coroutine on its `App`, behaviour unchanged.

## 3. Deletions

- [x] Delete the 16 D rows of src/ once step 0 confirms their cover.
- [x] Delete tests/deadline.rs (its fake `silent_server`) once the `remote_view` unit test lands.

## 4. Store fixture and constants

- [x] Copy `StoreDir`, `store_dir` and `sync_from` into the test modules of src/pimdir/backend.rs, src/pimdir/index.rs, src/pimdir/queue.rs and src/shared/event/update.rs, and `StoreDir` with `store_dir` alone into src/account/check.rs (ruling 5); repoint the 77 tests.
- [x] Remove the four items from src/pimdir/client.rs (lines 241-301).
- [x] Per Q4: `scan` and `counted` take the batch size, production passing 500 and `a_streamed_listing_lists_what_the_whole_read_listed` passing 7; drop the `cfg(test)` `SCAN_BATCH`. Landed as a `pub(crate) scan_batch` field of `PimdirBackend` (500 from `new`, 7 set by the test `store` helper) rather than an argument, the shape cardamum took; no `cfg` left.
- [x] The pimdir oracle `eager` cuts its own window, and `window`'s `cfg` loses `all(test, feature = "pimdir")`.

## 5. Fake and seams out of production

- [x] Remove `CalendarClient::over_msgraph` and `into_msgraph` (src/shared/client.rs) and the test module `msgraph::backend::scripted`.
- [x] Remove `CaldavClient::scripted` and `from_parts`, `GcalClient::scripted` and `gcal::client::scripted`, `MsgraphClient::scripted`, `JmapClient::from_parts` and its `Arc` import.
- [x] Remove `App::scripted`, `App::sent`, `NetModule::Script` and its arms, src/http_script.rs and its `mod` line in src/main.rs; reword the net module's docs; decide whether `NetModule` stays a one-variant type or becomes io-net-std's host. src/app/net.rs keeps `pub struct NetModule(NetHostStd)`; dropping the file for io-net-std's module straight in `app!` is the owner's call.
- [x] `rg 'cfg\(.*test' src` finds the closing test modules alone.

## 6. tests/

- [x] Split tests/common.rs: each of tests/google.rs, tests/microsoft.rs, tests/fastmail.rs (and the new proxy binary) carries its own copy of the helpers it uses (ruling 5); delete tests/common.rs. No proxy binary: tests/proxy.rs (a fake peer) is deleted, G1 left.
- [ ] Per Q7: tests/docs.rs's two README lints kept, moved to a CI step, or deleted. Left with the owner (Q7); kept as they are.

## 7. Integration gaps (ruling 8)

- [ ] G1: a 3proxy container script (on io-http tests/proxy.sh) fronting a Radicale and a Stalwart container on a private network; tests/proxy.rs rewritten to run `account check` for `caldav` and `jmap` through it, plain and authenticated; the Google and Microsoft suites run `account check` once through it; a CI job like io-http's `proxy-tests`. Left for the owner: no container suite exists in the repo. tests/proxy.rs (fake peer) is deleted; the proxy tables stay unit-covered by src/config.rs `an_account_proxy_fills_every_backend_naming_none`.
- [ ] G2, per Q8: the deadline cases on paused Radicale and Stalwart containers, or recorded as left to io-net-std. Left for the owner (Q8): no container suite; src/app/remote.rs `a_silent_server_fails_at_the_network_deadline` asserts the three `NET_TIMEOUT` deadlines of the view.
- [ ] G3: a Radicale container suite (Stalwart CalDAV too): calendar create, update and delete, MKCALENDAR duplicate, item create, update and delete, stale `If-Match`, held UID, `account check` on a pinned `home` and with a refused credential. Left for the owner: no container suite.
- [ ] G4, per Q9: the JMAP backend on Stalwart (or Fastmail credentialed): check, calendar and event writes, a window listing, a `--if-match` refusal. Left for the owner (Q9): no container suite, no Fastmail credentialed job.
- [x] G5: Google writes in `pimalaya-live-calendula-<purpose>` calendars: a series with exceptions, a held UID, a calendar update, a stale `If-Match` on delete. tests/google.rs `credentialed::gcal_series_creates_its_exceptions`, `gcal_create_of_a_held_uid_is_a_duplicate`, `gcal_calendar_update_clears_the_description_and_paints`, `gcal_delete_on_a_stale_if_match_is_refused`, in `ScratchCalendar`s the test creates and deletes (the suite's existing helper); compiled, never run here.
- [x] G6: Graph writes in scratch calendars: a series with exceptions, an event read through another calendar, a moved change key refusing a delete. tests/microsoft.rs `credentialed::graph_series_creates_its_exceptions`, `graph_event_of_another_calendar_is_not_found`, `graph_delete_on_a_moved_change_key_is_refused`; compiled, never run here.
- [ ] G7: Fastmail CalDAV credentialed: check, calendar list, event list. Left for the owner: no Fastmail credentialed CI job or secrets.
- [x] G8: recorded as uncovered (Q6).

## 8. Gate and record

- [x] `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --all-features` and the default features, the twelve sets of the `features` job, `cargo deny check`, cairn/verify.sh. Clippy ran over the twelve sets; tests over all features and the default.
- [ ] The unit test binary under `strace -f -e trace=socket,connect,bind` opens no socket, as log 2026-11-26-the-unit-tests-need-no-network checked. Not run (strace is not in the dev shell); the unit tests hold no network module since `NetModule::Script` left.
- [x] Counts per test binary before and after (before: src/ 466; tests/ 144 in 23 binaries), every disappeared test named with its row. Measured with `cargo test --all-features`: before src/ 466, tests/ 139 in 24 binaries (119 run, 20 ignored live); after src/ 451, tests/ 140 in 21 binaries (113 run, 27 ignored live); see log 2026-12-14-two-level-tests.
- [ ] Fold a "Two test levels" requirement into cairn/spec/packaging.md beside "Live provider suites" (the containers and the proxy job included); archive this change as landed with its delta; log 2026-MM-DD-two-level-tests.md. No CHANGELOG entry: nothing a user sees changes. Folded and logged 2026-12-14 without the containers (left); the change stays active while the owner rows remain.
