---
cairn: change
id: two-level-tests
status: active
created: 2026-12-14
---

# Two test levels

## Why

GUIDELINES tests-002 (ruled 2026-12-14) and the owner's rulings 1 to 9 of io-free cairn/changes/family-two-level-tests: unit tests live in src/, touch no network and drive a coroutine by hand; integration tests live in tests/ and run the binary against real implementations (the Google pimalaya.org, Microsoft and Fastmail accounts, a local container such as Radicale, Stalwart or 3proxy, the OS). A hand-written peer or a scripted network module is a fake and goes (ruling 2). Production files hold no test code (ruling 3); a failure policy becomes a pure decision (ruling 3); an orchestration whose command order matters becomes an app-owned io-free coroutine unit tested by hand (ruling 6); a helper several test modules need is copied into each (ruling 5); integration gaps are filled (ruling 8).

calendula answers the network of 96 unit tests through a fake built into the binary under `cfg(test)`: src/http_script.rs `Script`, plugged into the remote `app!` catalogue as the `NetModule::Script` variant (src/app/net.rs) by `App::scripted`, and reached through a scripted constructor per client. It stands in for the network inside an `app!` catalogue, so it is a fake under ruling 2, not a hand driver: no test in src/ drives a coroutine by hand today. 77 more unit tests open a local pimdir store through `store_dir` and `sync_from`, a fixture written as `#[cfg(test)]` items of the production file src/pimdir/client.rs. tests/ holds the three live suites, 18 files running the binary on local files, and two files over a hand-written loopback peer (tests/deadline.rs, tests/proxy.rs).

This change is the inventory, revised on 2026-12-14 from the first one written the same day before rulings 2, 5, 6, 8 and 9 and the hand-driver correction: every test that is not a plain unit test, classified by its target, the test code in production files, the fakes, and the integration gaps. Nothing is rewritten yet. Read on branch `coroutine-v2` at 740a30e, no build, no test run.

## Counts

Counts are `#[test]` attributes read in the sources, every feature set together; a build with fewer features compiles fewer of them.

Before: src/ 466 tests (293 plain unit tests, 77 unit tests on the production store fixture, 96 over the fake `Script`); tests/ 144 tests in 23 binaries (tests/common.rs holds no test): 20 on the accounts, 118 running the binary on local files, 2 over the loopback fake of tests/deadline.rs, 4 over the loopback fake of tests/proxy.rs.

| Category | src/, fake `Script` | src/, unit | tests/ | Total |
|---|---|---|---|---|
| D duplicate: delete | 16 | 0 | 0 | 16 |
| U unit: rewrite as a pure test of the function named | 68 | 0 | 2 | 70 |
| H hand driver in tests/ | 0 | 0 | 0 | 0 |
| F fake-module test | 0 | 0 | 4 | 4 |
| C coroutine by hand (library coroutine) | 0 | 0 | 0 | 0 |
| O orchestration: app-owned coroutine | 10 | 0 | 0 | 10 |
| P policy: pure decision | 2 | 0 | 0 | 2 |
| G global instrument | 0 | 0 | 0 | 0 |
| I integration | 0 | 0 | 136 | 136 |
| K keep otherwise | 0 | 0 | 2 | 2 |
| Unit in src/, kept (counted, not listed) | 0 | 370 | 0 | 370 |
| Total | 96 | 370 | 144 | 610 |

- D 16: library tests or calendula's own unit tests already pin the behaviour (rows naming io-http tests/layer.rs 7, io-webdav 6, io-gcal 1, io-msgraph 2, calendula src/ 2; two rows name two covers). Each holds only while its cover survives its own library's two-level change (Q1).
- U 70: 68 scripted tests whose target is a mapping, a refusal code or an output builder of calendula's, rewritten over built values; 2 in tests/deadline.rs, whose target is the `NetView` `App::remote` builds.
- H 0, C 0, G 0: no test drives a coroutine by hand today, every network test of src/ calls a backend method of calendula's, and nothing installs a global allocator or logger.
- F 4: tests/proxy.rs, rewritten as integration on a 3proxy container (gap G1).
- O 10: eight app-owned coroutines (`caldav_check`, `caldav_calendar_create`, `caldav_item_update`, `gcal_calendar_create`, `gcal_event_create`, `msgraph_event_create`, and the probe-first `msgraph_event_read`, `msgraph_event_update`, `msgraph_event_delete`).
- P 2: `after_any_refused` (the iCloud workaround) and `hatch_retry` (JMAP's hatch refusal).
- I 136: 20 on the accounts (tests/google.rs 12, tests/microsoft.rs 6, tests/fastmail.rs 2), 116 running the built binary on local files (a tempdir configuration, a vdir home, a pimdir store, piped stdin for MCP and the REPL), one of them meeting the kernel's refusal on 127.0.0.1:9.
- K 2: tests/docs.rs, two README lints that run no production code (Q7).
- Unit kept 370: 293 plain unit tests (some write a tempdir vdir home or run a local command, allowed: no network), and 77 on a tempdir pimdir store whose fixture moves out of the production file (copied per test module, ruling 5).

The first inventory's categories map as follows: D 20 became D 16 and F 4 (tests/proxy.rs runs over a fake peer, so it is rewritten on 3proxy rather than deleted); U 70 stays U 70; C 9 became O 9 (they are calendula's own request sequences, ruling 6); P 3 became P 2 and O 1 (`an_update_refused_on_any_version_is_sent_again_on_the_read_one` pins the order PUT, GET, PUT); L 20 became I 20; B 118 became I 116 and K 2; "U already, the helper moves" 77 became unit kept.

## Tests

`Script` below is the fake `NetModule::Script` (src/http_script.rs) inside the remote `app!` catalogue, reached through the constructor named. Each target keeps the reason the first inventory gave, after "Why:".

### src/account/check.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_refused_backend_row_carries_the_refusal_code` | fake `Script` via `msgraph::backend::scripted::answering` | U | `checked("msgraph", Err(..))` over a built `MsgraphSendError::Api` (403, `ErrorAccessDenied`). Why: The row's code is `checked` reading `refusal_code` off a Graph refusal; the script only builds that refusal. |
| `a_refused_credential_fails_the_home_route_as_the_server_route` | fake `Script` via `CaldavClient::scripted` | O | `caldav_check`, an app-owned io-free coroutine replacing the body of `check_caldav_client`: discovery (io-webdav's), then on a pinned `home` one PROPFIND Depth 0 asking `RESOURCETYPE`, a failure of either mapped by `unauthenticated`. Driven by hand: a 401 to the discovery PROPFIND and to the home PROPFIND, the written heads asserted (`Authorization` sent). Why: Pins calendula's check flow: discovery on `server`, one PROPFIND Depth 0 presenting the credential on `home`, both failing alike. |
| `a_401_without_auth_names_the_missing_auth` | fake `Script` via `CaldavClient::scripted` | U | `caldav::client::unauthenticated(err, &auth)` over a built `WebdavClientError::Send(HttpStatus { status: 401, .. })`, with `auth = none` and with a credential. Why: The hint is `unauthenticated` deciding on the auth table and a 401 in the chain. |
| `a_home_answering_its_propfind_passes` | fake `Script` via `CaldavClient::scripted` | O | `caldav_check` driven by hand: a 207 to the home PROPFIND ends it, nothing else written. Why: The success path of the same flow: one PROPFIND Depth 0 on the pinned home, nothing else. |
| `a_home_propfind_is_sent_again_on_a_fresh_connection` | fake `Script` via `CaldavClient::scripted` | D | Delete, covered by io-http tests/layer.rs `propfind_on_a_lost_reused_connection_is_retried`. Why: The resend on a fresh connection is io-http's layer, which the check only runs through. |
| `a_home_closing_the_only_connection_fails_the_row_unresent` | fake `Script` via `CaldavClient::scripted` | D | Delete, covered by io-http tests/layer.rs `fresh_connection_lost_is_not_retried`. Why: Not resending on a fresh connection is io-http's layer; the uncoded row is `checked` on a network error. |

### src/caldav/backend.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_cleared_description_is_removed` | fake `Script` via `CaldavClient::from_parts` | U | Extract `calendar_patches(id, diff) -> (Option<CaldavCalendarPatch>, Option<CaldavCalendarPatch>)` (colour alone, then the rest) and assert the rest carries `description: Some(None)` and the name. Why: calendula builds the patch from the `CalendarDiff`; io-webdav writes the `DAV:remove` (io-webdav tests/rfc4791.rs `update_calendar_removes_the_properties_the_patch_clears`). |
| `an_ignored_colour_writes_nothing_else` | fake `Script` via `CaldavClient::from_parts` | U | `calendar_patches`: a diff naming a colour, a name and a description gives the colour patch alone first; the error context stays on the method. Why: The colour-first rule is the split of the patch; a colour the server ignores failing is io-webdav's. |
| `a_colour_dropped_on_create_is_read_back` | fake `Script` via `CaldavClient::from_parts` | O | `caldav_calendar_create`, an app-owned coroutine for `CaldavBackend::create_calendar`: MKCALENDAR, its refusal handed to the duplicate decision; when a colour was asked, the home listing (PROPFIND) reading the colour back, a missing colour or a failed read a warning only. Driven by hand: a 201 then a 207 without the colour, one PROPFIND written, the id returned. Why: A two-request flow: MKCALENDAR, then a listing to read the colour back, a warning only. |
| `a_calendar_created_twice_is_a_duplicate` | fake `Script` via `CaldavClient::from_parts` | U | Extract `mkcalendar_duplicate(refusal: Option<(u16, &str)>, listed: impl FnOnce() -> bool) -> bool`, then `existing_calendar`'s message and code. Why: The duplicate decision reads the refusal body or a 405/412 confirmed by the listing. |
| `a_refused_mkcalendar_of_a_new_calendar_is_no_duplicate` | fake `Script` via `CaldavClient::from_parts` | U | `mkcalendar_duplicate` given a 405 and a listing not holding `cal` is false. Why: The same decision with a listing that does not hold the id. |
| `a_colour_is_written_in_apples_namespace` | fake `Script` via `CaldavClient::from_parts` | D | Delete, covered by io-webdav tests/rfc4791.rs `a_calendar_color_is_written_in_the_apple_ical_namespace`. Why: The namespace the colour is written in is io-webdav's serialisation. |
| `a_clear_lost_with_its_connection_is_not_sent_again` | fake `Script` via `CaldavClient::from_parts` | D | Delete, covered by io-http tests/layer.rs `methods_left_out_on_a_lost_reused_connection_are_not_retried`; io-webdav tests/client.rs `a_write_lost_on_a_reused_connection_is_sent_once`. Why: Never resending a PROPPATCH lost with a reused connection is io-http's layer. |
| `a_listing_lost_with_its_connection_is_sent_again` | fake `Script` via `CaldavClient::from_parts` | D | Delete, covered by io-http tests/layer.rs `propfind_on_a_lost_reused_connection_is_retried`. Why: The resend of a lost PROPFIND is io-http's layer. |
| `a_calendar_is_found_by_either_spelling` | fake `Script` via `CaldavClient::from_parts` | U | Extract `find_listed(home_path, id, listed) -> Option<CaldavCalendar>`: `My Cal` and `My%20Cal` find the same, `a/b` does not find `a%2Fb`. Why: calendula compares the asked id with the listed ones by `collection_path`; the decoding of the listed id is io-webdav's. |
| `a_listed_item_id_is_decoded` | fake `Script` via `CaldavClient::from_parts` | D | Delete, covered by io-webdav tests/rfc4791.rs `a_listed_calendar_or_item_id_is_decoded_when_its_encoding_gives_it_back`. Why: Decoding a listed item id is io-webdav's. |
| `a_created_item_is_named_as_the_listing_names_it` | fake `Script` via `CaldavClient::from_parts` | D | Delete, covered by src/caldav/backend.rs `a_resource_name_comes_from_the_uid_when_it_is_url_safe`; io-webdav tests/rfc4918.rs `an_encoded_id_is_sent_and_returned_as_it_stands`. Why: The `%40` name is `new_resource_name`, already unit-tested here; the id sent and returned as it stands is io-webdav's. |
| `a_refused_write_carries_its_code` | fake `Script` via `CaldavClient::from_parts` | U | `create_error` over built `WebdavClientError::Send(HttpStatus)` for each (status, body) of the table, then `code`. Why: The code is `create_error` then `crate::error::code` on the refusal. |
| `a_refused_icalendar_is_invalid_and_keeps_the_answer_as_its_cause` | fake `Script` via `CaldavClient::from_parts` | U | `create_error` and `update_error` over built refusals, asserting the hint, the cause and `event-invalid`. Why: The hint and its code are `invalid_item` and `rejects_item` on the status and body. |
| `a_duplicate_uid_and_a_stale_version_carry_their_code` | fake `Script` via `CaldavClient::from_parts` | U | Extract `create_refusal(err, calendar_id, id) -> anyhow::Error` from `create_item`; `update_error` on a built 412. Why: The 412 of a create is recoded `item-duplicate` inline in `create_item`; an update's 412 is `update_error`. |
| `an_update_of_a_missing_item_creates_nothing` | fake `Script` via `CaldavClient::from_parts` | P | Extract `after_any_refused(read: Result<Option<String>, WebdavClientError>) -> UpdateRetry` (`Gated(etag)`, `NotFound`, `Fail`); one unit test per read outcome. Why: The iCloud workaround is a retry policy: a 412 to `If-Match: *` leads to a read, whose 400/404/410 ends in `event-not-found`. |
| `an_update_refused_on_any_version_is_sent_again_on_the_read_one` | fake `Script` via `CaldavClient::from_parts` | O | `caldav_item_update`, an app-owned coroutine for `update_existing`: PUT with `If-Match: *`; on a 412, GET the item; `after_any_refused` (the P row above) decides; on `Gated(etag)` PUT again with `If-Match: <etag>`. Driven by hand: 412, then 200 with ETag `"e2"`, then 204; the second PUT carries `If-Match: "e2"`. Why: The same workaround, pinned as an order of three requests (the decision alone is the P row). |
| `an_item_the_server_does_not_hold_is_not_found` | fake `Script` via `CaldavClient::from_parts` | U | Extract `read_refusal(err) -> anyhow::Error` from `get_item`; `item_refusal` on built 404 and 410. Why: A read's 404/410 and a delete's 404 are `item_refusal` and the read's own mapping. |
| `a_read_answered_400_is_not_found_and_a_write_is_not` | fake `Script` via `CaldavClient::from_parts` | U | `read_refusal` on a built 400; `update_error` on a built 400 keeps no code. Why: The 400 of a read is recoded in `get_item`, the 400 of a write is `update_error`. |
| `a_caldav_listing_names_the_rows_it_could_not_read` | fake `Script` via `CaldavClient::from_parts` | U | `unreadable_row` over built `WebdavUnreadableEntry` values (status 403, a refused property, none) and `truncated()`. Why: The entries are `unreadable_row` and `truncated` over io-webdav's rows; the row parsing is io-webdav's (tests/rfc4791.rs `list_items_returns_the_rows_it_could_not_read`). |
| `a_caldav_page_reads_its_own_bodies` | fake `Script` via `CaldavClient::from_parts` | U | Extract `page_places(refs, skip, take) -> Vec<String>` and `placed(places, fetched) -> (Vec<CalendarItem>, Vec<ItemError>)` from `list_places`. Why: calendula cuts the places over the references and keeps the multiget's answers in their order; the two request bodies are io-webdav's. |
| `an_unreadable_row_keeps_its_place_and_no_item_shifts` | fake `Script` via `CaldavClient::from_parts` | U | `placed` with a 403 row among the places, then `CalendarItemList::into_page(Some(2))`. Why: The same split, a refused body kept beside its entry, then `into_page`. |
| `a_caldav_listing_keeps_the_whole_item` | fake `Script` via `CaldavClient::from_parts` | D | Delete, covered by io-webdav tests/rfc4791.rs `an_item_keeps_its_calendar_data_whole`. Why: The final CRLF of `calendar-data` is io-webdav's parse; `item_from` copies it. |

### src/caldav/client.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `the_caldav_alpn_reaches_the_tls_endpoint` | fake `Script` via `CaldavClient::scripted` | U | `open(&config, ..)` (it connects nothing) and assert `session.layer.alpn` for unset, `["h2"]` and `[]`; io-webdav tests/client.rs `a_command_connects_with_the_session_profile_and_alpn` covers the endpoint. Why: calendula's part is `open` setting `session.layer.alpn` from `caldav.alpn`; the endpoint built from it is io-webdav's. |
| `the_well_known_probe_moves_the_base_url_over_https_only` | fake `Script` via `CaldavClient::scripted` | U | Extract `probed_root(server, redirect: Option<Url>) -> Option<Url>` from `probe_caldav_context_root` (beside `https_only` and `origin_moved`, already unit-tested). Why: calendula decides the new base from the probe's redirect; the GET to /.well-known/caldav with no credential is io-http's request builder (tests/coroutine.rs `prepare_request_sets_well_known_path`). |
| `a_discovery_naming_another_origin_stays_on_the_configured_one` | fake `Script` via `CaldavClient::scripted` | D | Delete, covered by io-webdav tests/client.rs `a_principal_named_on_another_origin_is_asked_on_the_base_url`. Why: Discovery staying on the configured origin is io-webdav's. |

### src/caldav/propfind.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_home_propfind_keeps_the_former_listing_shape` | fake `Script` via `CaldavClient::from_parts` | U | Extract the output builder of `CaldavPropfindCommand` from `Vec<CaldavCalendar>` and assert the JSON. Why: The JSON shape is calendula's projection of io-webdav's typed calendars; the request is io-webdav's. |
| `a_calendar_propfind_enumerates_its_items` | fake `Script` via `CaldavClient::from_parts` | U | The output builder from io-webdav's enumeration result (`refs`, `truncated`). Why: The same projection for io-webdav's item references. |

### src/caldav/report/entries.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_query_names_the_rows_it_could_not_read` | fake `Script` via `CaldavClient::from_parts` | U | Extract `CaldavItemEntriesOutput` (and its partial outcome) from io-webdav's list result; `unreadable_row` codes the entry. Why: The rows, the entries and the exit 3 are calendula's projection of io-webdav's listing. |
| `a_multiget_names_the_items_it_could_not_read` | fake `Script` via `CaldavClient::from_parts` | U | The same builder over a multiget result holding a 404 row. Why: The same projection for a multiget, a 404 row coded `event-not-found`. |

### src/caldav/report/raw.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_raw_report_counts_the_whole_item_on_an_encoded_path` | fake `Script` via `CaldavClient::from_parts` | U | `EntryRow::from(&WebdavResponseEntry)` over the multistatus parsed by io-webdav; io-webdav tests/rfc4918.rs `a_relative_collection_id_is_percent_encoded` covers the path. Why: `dataBytes` is `EntryRow::from`; the encoded path is io-webdav's `collection_path`. |
| `a_raw_report_is_sent_again_on_a_fresh_connection` | fake `Script` via `CaldavClient::from_parts` | D | Delete, covered by io-http tests/layer.rs `webdav_safe_methods_on_a_lost_reused_connection_are_retried`. Why: Resending a lost REPORT is io-http's layer. |
| `a_refused_raw_report_is_coded` | fake `Script` via `CaldavClient::from_parts` | U | `code` over a built `WebdavClientError::Send(HttpStatus { status: 403, .. })`. Why: The code is `crate::error::code` on the refusal. |
| `a_raw_report_refuses_an_id_out_of_its_home` | fake `Script` via `CaldavClient::from_parts` | U | `caldav::client::check_calendar_id` for each id of the table. Why: The refusal is `check_calendar_id`, run before any request; the script only stands in for a client. |

### src/caldav/report/sync.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_member_the_server_refused_is_an_error_and_exits_3` | fake `Script` via `CaldavClient::from_parts` | U | Extract the `CaldavReportSyncCommand` output builder from io-webdav's sync result and assert the JSON and the partial outcome. Why: The changed, vanished and errors keys and the exit 3 are calendula's projection of io-webdav's sync result (rows parsed there, tests/rfc6578.rs `an_enumeration_returns_the_member_rows_it_could_not_read`). |

### src/gcal/backend.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_cleared_colour_is_refused_before_the_rename` | fake `Script` via `gcal::client::scripted` | U | Extract `gcal_patch_refusal(&CalendarDiff) -> Option<anyhow::Error>` from `update_calendar`. Why: The refusal is decided from the diff before any request. |
| `a_failed_paint_names_the_calendar_created` | fake `Script` via `gcal::client::scripted` | O | `gcal_calendar_create`, an app-owned coroutine for `GcalBackend::create_calendar`: `calendars.insert`, then when a colour was asked the `calendarList` patch (`paint`), a failed paint failing with the created id named. Driven by hand: a 200 insert, a 400 paint, the error naming the id. Why: A two-request flow: insert, then paint; the failure path names the created id. |
| `an_id_holding_a_hash_or_an_at_names_its_own_resource` | fake `Script` via `gcal::client::scripted` | D | Delete, covered by io-gcal tests/paths.rs `writes_every_id_as_one_encoded_segment`. Why: Writing an id as one encoded path segment is io-gcal's. |
| `a_stash_over_what_google_stores_is_written_without_the_lines_left_out` | fake `Script` via `gcal::client::scripted` | U | `project(contents)`: `left_out` names `X-LINE-39`, the master's stash keeps `X-LINE-0`. Why: What is left out of the stash is the projection `project` returns. |
| `a_create_naming_a_held_uid_is_refused_and_imports_nothing` | fake `Script` via `gcal::client::scripted` | O | `gcal_event_create`, an app-owned coroutine for `GcalBackend::create_item`: (1) `holding`, the `events.list` pages filtered on `iCalUID` until a match or the last page, a match refusing `item-duplicate`; (2) `events.insert` or `events.import` by `create_path`; (3) per override, `instances` listed then the occurrence PUT gated on its etag; (4) on a failed (3), `events.delete` of the master. Driven by hand: an empty page with a token, a page holding the UID, no insert or import asked. Why: `holding` pages an `iCalUID` listing (an empty page first) before the create, which then sends nothing. |
| `a_uid_search_lists_through_the_ical_uid_filter` | fake `Script` via `gcal::client::scripted` | U | Extract the `GcalEventListParams` builder of `list_items`: a UID alone sets `ical_uid`, a UID with `take` does not. Why: Whether the listing carries `iCalUID` is decided from the query. |
| `an_event_write_answered_400_is_invalid` | fake `Script` via `gcal::client::scripted` | U | `invalid_event` over a built `GcalSendError::Api` (400 `timeRangeEmpty`), a 404 kept uncoded; `refusal_code` on a 400 is none. Why: The code is `invalid_event` on a write's 400 and `refusal_code` on a listing's. |
| `a_refusal_carries_its_code` | fake `Script` via `gcal::client::scripted` | U | `refusal_code` over a built `GcalApiError` for each (status, reason, message) row. Why: The table is `refusal_code` (`google_code`, `throttles`) on Google's envelope. |
| `a_stale_if_match_and_a_missing_event_carry_their_code` | fake `Script` via `gcal::client::scripted` | U | `refusal_code` and `item_refusal` over built `GcalApiError` values. Why: 412 is `refusal_code`, 404/410 of an event `item_refusal`, a calendar's 404 none. |
| `a_cancelled_event_is_not_found` | fake `Script` via `gcal::client::scripted` | U | Extract `live_event(event) -> Result<GcalEvent>` from `event()`, over a parsed stub. Why: A cancelled stub read back is turned into `event-not-found` by the read. |
| `a_cleared_description_is_sent_empty` | fake `Script` via `gcal::client::scripted` | U | Extract the calendar patch builder from `update_calendar` (description `Some("")`); `calendar_from` already runs pure in the test. Why: The PATCH entry is built from the diff; its `""` is io-gcal's serialisation. |
| `a_series_creates_its_exceptions` | fake `Script` via `gcal::client::scripted` | O | `gcal_event_create` (steps above) driven by hand: an empty `iCalUID` page, the import, the instances page, the PUT asserted with its `If-Match`; a further case answering the PUT 403 asserts step (4), the master deleted. Why: A three-request flow: import, list the instances, PUT the override gated on its etag. |
| `a_zoned_series_keeps_its_wall_time_across_dst` | fake `Script` via `gcal::client::scripted` | U | `item_from("primary", &event, &[])` over the parsed event, then `expand::occurrences`. Why: The wall time comes from `item_from` over Google's event and calendula's expansion. |
| `the_primary_calendar_is_the_default` | fake `Script` via `gcal::client::scripted` | U | `calendar_from(GcalCalendarListEntry { primary: Some(true), .. })`. Why: The default mark is `calendar_from`. |

### src/gcal/calendars.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `every_entry_prints_as_google_sent_it` | fake `Script` via `GcalClient::scripted` | U | `GcalCalendarListOutput` (JSON and text) from two pages of entries; the `nextPageToken` loop is left to the live tests/google.rs `gcal_calendar_list` (see Q5). Why: The output keeps Google's entries raw; the paging by `nextPageToken` is calendula's loop over io-gcal's request. |

### src/gcal/request.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_request_prints_the_raw_answer` | fake `Script` via `GcalClient::scripted` | U | Extract the request builder of `GcalRequestCommand` (method, `resolve_url`, body) and assert it; the `{"response": ..}` output from a `Value`. Why: The method, the URL and the body sent are built from the command's arguments. |
| `an_unknown_method_is_refused` | fake `Script` via `GcalClient::scripted` | U | The method parse of `GcalRequestCommand`. Why: The refusal is the method parse, before any request. |
| `a_url_off_the_api_origin_sends_nothing` | fake `Script` via `GcalClient::scripted` | D | Delete, covered by src/shared/raw_json.rs `a_full_url_off_the_api_origin_is_coded_request_origin` (Google's base included). Why: The origin check is `request_url`, already unit-tested. |

### src/jmap/backend.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_write_is_guarded_by_the_hash_of_the_event_it_reads` | fake `Script` via `JmapClient::from_parts` | U | Extract `stale(if_match, &base) -> bool` from `update_item`; `project::etag` and `project::to_patch` over built events. Why: The guard compares `--if-match` with `project::etag` of the copy read. |
| `an_event_of_another_calendar_is_not_found` | fake `Script` via `JmapClient::from_parts` | U | Extract the `calendarIds` decision of `held` and test it on built `JmapCalendarEvent` values. Why: `held` refuses an event whose `calendarIds` lack the calendar named. |
| `a_to_do_is_neither_listed_nor_written` | fake `Script` via `JmapClient::from_parts` | U | The kind decision of `list_items` and `project::to_event` over a VTODO source. Why: A kind other than VEVENT short-circuits the listing; a source with no VEVENT is refused by the projection. |
| `a_create_reports_the_id_the_server_minted` | fake `Script` via `JmapClient::from_parts` | U | Extract `create_args(calendar_id, event)` and `created_id(out)` from `create_item`. Why: The create's arguments and the id read back are calendula's. |
| `a_write_refused_for_the_hatch_goes_again_without_it` | fake `Script` via `JmapClient::from_parts` | P | Extract `hatch_retry(err: &JmapSetError, retried: bool) -> HatchStep` (`Again`, `Fail`) beside `project::names_hatches_only` and `strip_hatches`. Why: Sending a write again without the hatch, once, is a retry policy over the server's `SetError`. |
| `a_zoned_series_until_round_trips` | fake `Script` via `JmapClient::from_parts` | U | `project::to_item` and `project::to_event` over a zoned series. Why: The `until` conversion is the projection. |
| `a_window_is_pushed_down_to_the_query` | fake `Script` via `JmapClient::from_parts` | U | `filter(calendar_id, range)` and `sort`; extract `query_more(position, answered, total) -> bool` from `query`. Why: The filter, the sort and the paging decision are calendula's; a short page followed is the loop's stop rule. |
| `an_unknown_calendar_is_not_found` | fake `Script` via `JmapClient::from_parts` | U | Extract `empty_listing(holds: bool, queried) -> Result<Vec<JmapCalendarEvent>>` from `list_items`. Why: An empty answer is told apart by whether the account holds the calendar. |
| `the_calendar_writes_are_calendar_set_calls` | fake `Script` via `JmapClient::from_parts` | U | Extract the three argument builders from `create_calendar`, `update_calendar` and `delete_calendar`. Why: The `Calendar/set` arguments of a create, an update and a destroy are built by calendula. |
| `a_calendar_create_the_account_may_not_make_is_refused` | fake `Script` via `JmapClient::from_parts` | U | `may_create_calendar` over a built `JmapSession`; `set_error` over a built `SetError`. Why: `mayCreateCalendar` is read off the session; a server refusal is `set_error`. |
| `an_api_refusal_is_coded_by_its_status` | fake `Script` via `JmapClient::from_parts` | U | `code` over built io-jmap errors carrying 403 and 429. Why: The code is `crate::error::code` on io-jmap's HTTP refusal. |

### src/msgraph/backend.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_calendar_page_link_off_the_graph_origin_is_not_followed` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | D | Delete, covered by io-msgraph tests/coroutines.rs `rejects_a_link_off_the_graph_origin`. Why: Refusing a `nextLink` off the Graph origin is io-msgraph's. |
| `an_unset_colour_is_none_and_the_default_is_graphs` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | `calendar_from(MsgraphCalendar { hex_color: "", is_default_calendar: true, .. })`. Why: The colour and the default mark are `calendar_from`. |
| `a_series_creates_its_exceptions` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | O | `msgraph_event_create`, an app-owned coroutine for `MsgraphBackend::create_item`: (1) the master created in the calendar; (2) per change, the master's instances listed (following `@odata.nextLink`) and the matching occurrence deleted or patched; (3) on a failed (2), the master deleted again. Driven by hand, the order of the five requests asserted. Why: A five-request flow: the master, then per change the instances listed and the occurrence deleted or patched. |
| `a_series_whose_exception_fails_is_deleted_again` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | O | `msgraph_event_create` driven by hand: a 403 to the DELETE of `I2`, then step (3), the DELETE of `M`, asked and the error kept. Why: The failure path of the same flow: a refused occurrence deletes the master again. |
| `a_refusal_carries_its_code` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | `refusal_code` over built `MsgraphSendError::Api` values. Why: The table is `refusal_code` on Graph's envelope. |
| `a_calendar_named_twice_is_a_duplicate` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | `refusal_code` on a built 409 `ErrorFolderExists`, then `error::existing_calendar("Work", err)`. Why: `ErrorFolderExists` is `calendar-duplicate`, then `existing_calendar`'s message. |
| `an_event_graph_does_not_hold_is_not_found` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | `event_refusal` over built refusals, `ErrorInvalidRequest` kept uncoded. Why: 404 `ErrorItemNotFound` and 400 `ErrorInvalidIdMalformed` are `event_refusal`. |
| `a_refused_reread_is_an_entry_and_a_gone_one_is_left_out` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | Extract `reread_outcome(result) -> Reread` (`Item`, `Gone`, `Entry`) from `list_items`. Why: What a reread failure becomes (entry, left out) is decided in the listing loop. |
| `a_series_out_of_the_range_is_not_read_again` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | `reaches(&event, range_days(range))` over built series bounded before, inside and after. Why: Skipping a series out of the range is `reaches`. |
| `a_refused_write_prints_its_code_in_the_failure_object` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | `event_refusal` over a built refusal, then `ErrorReport::<ErrorCode>::from`. Why: The failure object is `ErrorReport` over `event_refusal`. |
| `an_event_of_another_calendar_is_not_found` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | O | `msgraph_event_read`, `msgraph_event_update` and `msgraph_event_delete`, app-owned coroutines for `get_item`, `update_item` and `delete_item`, each opening with the `check_held` probe (GET `calendars/{cal}/events/{id}`, a 404 or 400 ending it `event-not-found`), then for update and delete the change-key read when `--if-match` is given, then the write. Driven by hand: a 404 to the probe ends each, nothing else asked. Why: `check_held` runs before every read, update and delete: an ordering of requests. |
| `a_restamped_event_is_no_conflict_against_its_own_read` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | Extract `conflicts(expected, current_key, read, base) -> bool` from `update_item`; `restamped_only` over built bodies. Why: The conflict decision reads the change key, `--if-match` and `restamped_only`. |
| `a_moved_change_key_refuses_the_delete_as_a_precondition` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | `conflicts` (delete side, no read) and `changed(item_id)`'s code. Why: The delete's guard is the same change-key decision, coded as a 412. |
| `an_open_series_older_than_five_years_lists_this_week_moved_occurrence` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | `read_within(Some(&week), today)` over a fixed `today`, then `item_from` with the moved occurrence. Why: The instances are read over `read_within(range, today)`; the windows are io-msgraph's (tests/events_ical.rs `an_open_ended_series_ends_where_the_range_does`). |
| `no_instances_request_spans_five_years_or_more` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | D | Delete, covered by io-msgraph tests/events_ical.rs `a_series_over_five_years_is_cut_in_windows_graph_accepts`. Why: Cutting a series into windows Graph accepts is io-msgraph's `instance_windows`. |
| `a_refused_window_lists_the_other_events_beside_the_error` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | `reread_outcome` over a refused `exceptions` result. Why: A refused instance window makes its series an entry, the decision of the listing loop. |
| `a_graph_page_reads_its_own_masters` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | Extract `listed_places(events, query) -> (Vec<MsgraphEvent>, Option<Vec<String>>)` from `list_items`. Why: The window is cut over the listed events before any master is read again. |
| `an_unreadable_master_keeps_its_place_and_no_event_shifts` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | `listed_places` and `reread_outcome`, then `CalendarItemList::into_page(Some(1))`. Why: The same cut, a refused master kept beside its entry, then `into_page`. |

### src/msgraph/client.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_msgraph_command_on_a_missing_resource_is_coded` | fake `Script` via `MsgraphClient::scripted` | U | The event and calendar refusal mappings of src/msgraph/client.rs over built `MsgraphSendError::Api` values (404 `ErrorItemNotFound`, 400 `ErrorInvalidIdMalformed`, 403). Why: The codes of the `msgraph` commands are the client's refusal mappings. |
| `a_graph_listing_pages_by_next_page` | fake `Script` via `MsgraphClient::scripted` | U | The list commands' output builders from an `MsgraphPage<Value>`; `try_parse_from` for the refused pair. Why: `nextPage` is calendula's projection of Graph's `@odata.nextLink`; `--page-token` beside `-k` is clap. |
| `a_graph_delta_pages_by_next_page_and_keeps_its_delta_link` | fake `Script` via `MsgraphClient::scripted` | U | The delta command's output builder from two pages. Why: The same projection, the `@odata.deltaLink` kept raw on the last page. |
| `a_read_lost_with_its_connection_is_sent_again` | fake `Script` via `MsgraphClient::scripted` | D | Delete, covered by io-http tests/layer.rs `reused_connection_lost_before_the_response_is_retried`. Why: Resending a lost GET is io-http's layer. |
| `a_write_lost_with_its_connection_is_not_sent_again` | fake `Script` via `MsgraphClient::scripted` | D | Delete, covered by io-http tests/layer.rs `post_on_a_lost_reused_connection_is_not_retried`. Why: Never resending a lost POST is io-http's layer. |

### src/msgraph/cli.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_single_read_prints_what_graph_sent` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | The get command's output from a `Value` holding an unmodelled key. Why: The command prints Graph's `Value` as it came. |
| `a_refused_request_is_the_result` | fake `Script` via `MsgraphClient::scripted` (`scripted::answering`) | U | `shared::refusal::print(printer, &[msgraph::backend::refusal], Err(..))` over a built 403 `ErrorAccessDenied`. Why: The refusal object and the exit 3 are `shared::refusal::print` with Graph's `refusal`. |

### src/shared/event/delete.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_refused_lookup_fails_coded_and_lists_nothing` | fake `Script` via `CalendarClient::over_msgraph` | U | Extract the fallback decision of `check` (a 403 does not search) and `error::read_failed`'s wording over a built refusal. Why: `check` decides whether a lookup failure falls back to a UID search and how it is worded. |
| `a_missing_id_is_not_found_and_lists_nothing` | fake `Script` via `CalendarClient::over_msgraph` | U | The same decision over a built 404 `ErrorItemNotFound`. Why: A 404 lookup is `event-not-found` naming `event read --uid`, with no search. |

### Unit tests on the store fixture (counted, not listed)

77 unit tests open a tempdir pimdir store through `store_dir` and `sync_from` (src/pimdir/client.rs, test code in a production file): src/pimdir/backend.rs 52, src/pimdir/index.rs 16, src/pimdir/queue.rs 5, src/shared/event/update.rs 3, src/account/check.rs 1 (`a_held_staging_lock_fails_the_check_as_busy`, `store_dir` alone). They touch no network and stay unit tests, unchanged; the fixture is copied into each of the five test modules (ruling 5, about 60 lines each, `sync_from` only where used). src/pimdir/backend.rs `a_streamed_listing_lists_what_the_whole_read_listed` spans several pages only because `SCAN_BATCH` is 7 under `cfg(test)`: `scan` and `counted` take the batch as an argument, production passing 500 and the test 7 (Q4).

### tests/

Each file below runs the built binary unless its row says otherwise.

#### tests/account_check.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_failed_backend_prints_the_report_and_exits_3` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir home and a missing pimdir store: the report, its code and exit 3 or 0. |
| `a_failed_backend_is_the_json_result_with_its_code` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir home and a missing pimdir store: the report, its code and exit 3 or 0. |
| `a_passing_check_exits_0` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir home and a missing pimdir store: the report, its code and exit 3 or 0. |

#### tests/account.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `an_unknown_account_is_coded_account_missing` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files alone: account resolution codes, unknown keys, a backend left out. |
| `default_is_a_name_like_any_other` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files alone: account resolution codes, unknown keys, a backend left out. |
| `no_default_account_is_coded_account_default_missing` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files alone: account resolution codes, unknown keys, a backend left out. |
| `several_default_accounts_are_coded_account_default_several` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files alone: account resolution codes, unknown keys, a backend left out. |
| `a_backend_left_out_fails_coded_backend_not_built` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files alone: account resolution codes, unknown keys, a backend left out. |
| `a_typo_beside_a_backend_left_out_is_refused` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files alone: account resolution codes, unknown keys, a backend left out. |
| `the_account_commands_meet_a_backend_left_out` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files alone: account resolution codes, unknown keys, a backend left out. |
| `auto_stops_on_a_backend_left_out_naming_the_built_one` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files alone: account resolution codes, unknown keys, a backend left out. |
| `a_caldav_discover_key_is_an_unknown_one` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files alone: account resolution codes, unknown keys, a backend left out. |
| `a_vdir_home_dir_key_is_an_unknown_one_and_root_is_read` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files alone: account resolution codes, unknown keys, a backend left out. |
| `the_account_list_is_the_shared_text` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files alone: account resolution codes, unknown keys, a backend left out. |

#### tests/caldav_id.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_calendar_id_out_of_the_home_is_not_found` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a CalDAV account whose ids are refused before its secret command runs; nothing connects. |
| `an_item_id_out_of_its_calendar_is_not_found` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a CalDAV account whose ids are refused before its secret command runs; nothing connects. |
| `a_new_calendar_id_out_of_the_home_is_refused` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a CalDAV account whose ids are refused before its secret command runs; nothing connects. |
| `a_clean_id_goes_on_to_open_the_account` | binary on local files, a connect to 127.0.0.1:9 refused by the OS | I | Keep: the built binary, the secret command run, the connect refused by the kernel (the OS as the real peer). Runs the binary on a CalDAV account pinned at 127.0.0.1:9 and connects there, refused: the one B test touching a socket. |

#### tests/calendar_duplicate.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_calendar_created_twice_is_a_duplicate` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir home: duplicates refused coded, files left as they were. |
| `a_calendar_renamed_onto_another_is_a_duplicate` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir home: duplicates refused coded, files left as they were. |
| `an_item_moved_or_copied_onto_its_id_is_a_duplicate` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir home: duplicates refused coded, files left as they were. |

#### tests/calendar_not_found.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `every_unified_command_refuses_an_unknown_calendar` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir home: unknown or escaping calendars refused coded. |
| `a_calendar_reaching_out_of_the_home_is_not_found` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir home: unknown or escaping calendars refused coded. |
| `the_vdir_commands_refuse_an_unknown_collection` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir home: unknown or escaping calendars refused coded. |
| `a_new_id_reaching_out_of_the_home_is_refused` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir home: unknown or escaping calendars refused coded. |
| `a_calendar_the_home_holds_is_read` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir home: unknown or escaping calendars refused coded. |

#### tests/capability.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_vdir_write_gated_on_a_version_is_refused` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files: capability gates refuse before any secret, store or connection is reached. |
| `a_refusal_names_the_backend_serving_it` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files: capability gates refuse before any secret, store or connection is reached. |
| `a_caldav_flag_it_does_not_serve_is_refused_before_connecting` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files: capability gates refuse before any secret, store or connection is reached. |
| `a_pimdir_calendar_write_is_refused_before_opening_the_store` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files: capability gates refuse before any secret, store or connection is reached. |
| `a_gcal_online_meeting_is_refused_before_the_token_is_resolved` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files: capability gates refuse before any secret, store or connection is reached. |
| `a_graph_calendar_description_is_refused_before_the_token_is_resolved` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files: capability gates refuse before any secret, store or connection is reached. |
| `a_calendar_id_on_a_minting_backend_is_refused_before_the_token_is_resolved` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files: capability gates refuse before any secret, store or connection is reached. |
| `account_capability_lists_what_the_backend_serves` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files: capability gates refuse before any secret, store or connection is reached. |
| `account_capability_names_the_backend_each_capability_resolves_to` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files: capability gates refuse before any secret, store or connection is reached. |
| `a_backend_the_account_lacks_resolves_none` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files: capability gates refuse before any secret, store or connection is reached. |
| `the_help_names_what_each_backend_serves` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on configuration files: capability gates refuse before any secret, store or connection is reached. |

#### tests/deadline.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_silent_server_fails_the_check_at_the_read_deadline` | loopback fake `silent_server` (tests/deadline.rs) | U | Extract `remote_view(profile: NetProfileView) -> NetView` from `App::remote` (src/app/remote.rs) and assert its connect, read and write timeouts are `NET_TIMEOUT`; the deadline firing is io-net-std's (tests/net.rs `a_silent_peer_times_the_read_out`, `a_silent_tls_server_fails_the_connect_within_the_deadline`). Delete the test; the end-to-end gap is G2. |
| `a_silent_tls_server_fails_the_check_at_the_handshake_deadline` | loopback fake `silent_server` (tests/deadline.rs) | U | Extract `remote_view(profile: NetProfileView) -> NetView` from `App::remote` (src/app/remote.rs) and assert its connect, read and write timeouts are `NET_TIMEOUT`; the deadline firing is io-net-std's (tests/net.rs `a_silent_peer_times_the_read_out`, `a_silent_tls_server_fails_the_connect_within_the_deadline`). Delete the test; the end-to-end gap is G2. |

#### tests/docs.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `the_readme_features_are_eight_short_bullets_at_most` | pure (reads README.md, no binary) | K | Keep, a documentation lint of the guidelines' readme-007 and readme-008, not a test of production code (see Q7). |
| `the_readme_sections_follow_the_cli_order` | pure (reads README.md, no binary) | K | Keep, a documentation lint of the guidelines' readme-007 and readme-008, not a test of production code (see Q7). |
| `the_readme_header_block_prints_what_it_shows` | binary on local files | I | Keep: the built binary on a tempdir vdir home, its output compared with the README header block (readme-006). |

#### tests/event_kind.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_listing_shows_the_event_alone` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar holding an event and a to-do. |
| `a_to_do_is_no_event` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar holding an event and a to-do. |
| `a_to_do_source_is_refused` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar holding an event and a to-do. |

#### tests/event_list.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `an_event_list_prints_a_header_then_one_line_per_event` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: listing text, paging tokens, unreadable items, agenda. |
| `a_listing_resumes_at_the_next_page_it_names` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: listing text, paging tokens, unreadable items, agenda. |
| `a_page_token_that_is_no_page_number_is_refused` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: listing text, paging tokens, unreadable items, agenda. |
| `a_uid_is_read_by_event_read_and_a_search_takes_a_query` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: listing text, paging tokens, unreadable items, agenda. |
| `a_uid_is_no_event_id` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: listing text, paging tokens, unreadable items, agenda. |
| `a_page_token_wins_over_a_page` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: listing text, paging tokens, unreadable items, agenda. |
| `an_unreadable_item_is_named_last_and_exits_3` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: listing text, paging tokens, unreadable items, agenda. |
| `an_entry_prints_on_its_page` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: listing text, paging tokens, unreadable items, agenda. |
| `the_agenda_json_holds_its_events_and_its_errors` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: listing text, paging tokens, unreadable items, agenda. |
| `the_agenda_stamps_an_event_in_the_local_zone` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: listing text, paging tokens, unreadable items, agenda. |
| `a_window_pages_its_events_in_start_order` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: listing text, paging tokens, unreadable items, agenda. |

#### tests/exit.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_refused_command_line_under_json_prints_the_usage_failure_object` | binary on local files | I | Keep, the OS is the real peer: the built binary runs with no configuration: the exit statuses of a refused command line. |
| `a_refused_command_line_without_json_is_clap_rendering_on_stderr` | binary on local files | I | Keep, the OS is the real peer: the built binary runs with no configuration: the exit statuses of a refused command line. |
| `a_json_word_after_the_separator_leaves_the_refusal_on_stderr` | binary on local files | I | Keep, the OS is the real peer: the built binary runs with no configuration: the exit statuses of a refused command line. |
| `a_standard_command_without_its_argument_is_a_refused_command_line` | binary on local files | I | Keep, the OS is the real peer: the built binary runs with no configuration: the exit statuses of a refused command line. |

#### tests/fastmail.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `caldav_account_check_refused` | account Fastmail (anonymous) | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `caldav_calendar_list_refused` | account Fastmail (anonymous) | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |

#### tests/first_run.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_bare_invocation_prints_the_help_when_a_configuration_exists` | binary on local files | I | Keep, the OS is the real peer: the built binary runs with and without a configuration file: help, missing configuration, MCP stderr. |
| `a_bare_invocation_prints_the_help_over_a_broken_configuration` | binary on local files | I | Keep, the OS is the real peer: the built binary runs with and without a configuration file: help, missing configuration, MCP stderr. |
| `a_bare_json_invocation_is_a_refused_command_line` | binary on local files | I | Keep, the OS is the real peer: the built binary runs with and without a configuration file: help, missing configuration, MCP stderr. |
| `a_bare_invocation_without_configuration_names_the_missing_path` | binary on local files | I | Keep, the OS is the real peer: the built binary runs with and without a configuration file: help, missing configuration, MCP stderr. |
| `a_command_without_configuration_names_the_path_and_the_sample` | binary on local files | I | Keep, the OS is the real peer: the built binary runs with and without a configuration file: help, missing configuration, MCP stderr. |
| `a_json_caller_gets_the_missing_configuration_as_the_failure_object` | binary on local files | I | Keep, the OS is the real peer: the built binary runs with and without a configuration file: help, missing configuration, MCP stderr. |
| `an_mcp_server_missing_its_configuration_leaves_stdout_empty` | binary on local files | I | Keep, the OS is the real peer: the built binary runs with and without a configuration file: help, missing configuration, MCP stderr. |

#### tests/google.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `gcal_account_check_refused` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `gcal_calendar_list_refused` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `caldav_account_check_refused` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `caldav_calendar_list_refused` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `gcal_account_check` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `gcal_calendar_list` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `gcal_event_list` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `gcal_event_delete_of_an_unknown_uid_is_not_found` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `caldav_account_check` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `caldav_calendar_list` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `caldav_event_list` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `gcal_event_alarm_round_trip` | account Google pimalaya.org | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |

#### tests/help.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `an_unknown_backend_lists_the_possible_values` | binary on local files | I | Keep, the OS is the real peer: the built binary runs for its help texts and backend refusals. |
| `a_backend_left_out_names_its_feature` | binary on local files | I | Keep, the OS is the real peer: the built binary runs for its help texts and backend refusals. |
| `the_backend_help_reads_as_himalayas` | binary on local files | I | Keep, the OS is the real peer: the built binary runs for its help texts and backend refusals. |
| `the_abouts_read_as_himalayas` | binary on local files | I | Keep, the OS is the real peer: the built binary runs for its help texts and backend refusals. |
| `every_protocol_command_documents_exit_status_3` | binary on local files | I | Keep, the OS is the real peer: the built binary runs for its help texts and backend refusals. |

#### tests/mcp.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `initialize_tells_the_agent_how_to_use_the_tools` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `reading_tools_only_without_flags` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `writes_are_listed_under_allow_write_without_scheduling` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `scheduling_is_listed_under_allow_send_as_well` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `a_gate_moves_no_hint_by_itself` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `sending_without_writing_is_refused_at_start` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `a_message_that_is_no_request_is_refused_and_the_server_goes_on` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `a_call_answers_the_payload_its_output_schema_describes` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `account_capability_answers_one_row_per_capability` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `a_listing_with_errors_answers_its_payload_as_a_tool_error` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `an_unknown_argument_is_a_tool_error` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `a_value_the_command_refuses_is_a_usage_invalid_tool_error` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `an_ical_source_is_taken_as_text_never_as_a_local_path` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `a_write_naming_attendees_needs_allow_send` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `a_calendar_holding_an_invitation_needs_allow_send_to_go` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |
| `a_tool_the_account_cannot_serve_is_not_listed` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the MCP server over a vdir account on piped stdin. |

#### tests/microsoft.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `graph_account_check_refused` | account Microsoft | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `graph_calendar_list_refused` | account Microsoft | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `graph_account_check` | account Microsoft | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `graph_calendar_list` | account Microsoft | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `graph_event_list` | account Microsoft | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |
| `graph_event_alarm_round_trip` | account Microsoft | I | Keep: the built binary against the real provider, `#[ignore]`, run by hand and weekly in CI. |

#### tests/pimdir_queue.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `every_pending_row_lists_and_shows_as_listed` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a local pimdir store: queue rows, refusals and their codes. |
| `the_queue_refusals_carry_their_codes` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a local pimdir store: queue rows, refusals and their codes. |
| `a_set_property_row_of_another_producer_lists` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a local pimdir store: queue rows, refusals and their codes. |
| `a_malformed_queue_row_fails_no_listing` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a local pimdir store: queue rows, refusals and their codes. |
| `an_existing_calendar_is_a_duplicate_before_a_missing_capability` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a local pimdir store: queue rows, refusals and their codes. |

#### tests/pimdir_search.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_search_resumes_at_the_next_page_it_names` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a local indexed pimdir store: search paging, sort names, refused queries. |
| `an_unreadable_page_token_is_refused` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a local indexed pimdir store: search paging, sort names, refused queries. |
| `an_event_search_answers_the_query_as_event_rows` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a local indexed pimdir store: search paging, sort names, refused queries. |
| `a_search_sorts_by_the_pimdir_order_names` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a local indexed pimdir store: search paging, sort names, refused queries. |
| `the_event_search_tool_lists_the_pimdir_order_names` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a local indexed pimdir store: search paging, sort names, refused queries. |
| `a_reserved_form_is_refused_and_instants_are_answered` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a local indexed pimdir store: search paging, sort names, refused queries. |

#### tests/proxy.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `caldav_connects_through_the_account_proxy` | loopback fake `refusing_proxy` (tests/proxy.rs) | F | Rewrite as integration on a 3proxy container (see gap G1): `account check` reaching a Radicale (caldav) or Stalwart (jmap) container only through 3proxy, the live suites run once through it for gcal and msgraph. The table reaching each backend stays covered by src/config.rs `an_account_proxy_fills_every_backend_naming_none`. |
| `jmap_connects_through_the_account_proxy` | loopback fake `refusing_proxy` (tests/proxy.rs) | F | Rewrite as integration on a 3proxy container (see gap G1): `account check` reaching a Radicale (caldav) or Stalwart (jmap) container only through 3proxy, the live suites run once through it for gcal and msgraph. The table reaching each backend stays covered by src/config.rs `an_account_proxy_fills_every_backend_naming_none`. |
| `gcal_connects_through_its_own_proxy` | loopback fake `refusing_proxy` (tests/proxy.rs) | F | Rewrite as integration on a 3proxy container (see gap G1): `account check` reaching a Radicale (caldav) or Stalwart (jmap) container only through 3proxy, the live suites run once through it for gcal and msgraph. The table reaching each backend stays covered by src/config.rs `an_account_proxy_fills_every_backend_naming_none`. |
| `msgraph_connects_through_the_account_proxy` | loopback fake `refusing_proxy` (tests/proxy.rs) | F | Rewrite as integration on a 3proxy container (see gap G1): `account check` reaching a Radicale (caldav) or Stalwart (jmap) container only through 3proxy, the live suites run once through it for gcal and msgraph. The table reaching each backend stays covered by src/config.rs `an_account_proxy_fills_every_backend_naming_none`. |

#### tests/read.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_read_prints_the_stored_body_defused` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: a read defused in text, its bytes kept in JSON. |
| `a_read_keeps_the_stored_bytes_in_json` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: a read defused in text, its bytes kept in JSON. |
| `an_unknown_id_is_coded_not_found` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: a read defused in text, its bytes kept in JSON. |
| `a_read_prints_the_resource_its_list_names` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: a read defused in text, its bytes kept in JSON. |
| `a_body_that_is_not_utf8_is_base64_in_json` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: a read defused in text, its bytes kept in JSON. |
| `an_absent_description_or_location_is_null` | binary on local files | I | Keep, the OS is the real peer: the built binary runs on a vdir calendar: a read defused in text, its bytes kept in JSON. |

#### tests/repl.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_session_answers_each_line_and_survives_its_failures` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the REPL over a vdir account on a piped session. |
| `a_partial_outcome_keeps_the_session_client` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the REPL over a vdir account on a piped session. |
| `a_line_json_flag_switches_that_line_alone` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the REPL over a vdir account on a piped session. |
| `a_session_flag_is_refused_by_name` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the REPL over a vdir account on a piped session. |
| `a_comment_line_is_skipped` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the REPL over a vdir account on a piped session. |
| `help_goes_to_stderr_in_a_json_session` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the REPL over a vdir account on a piped session. |
| `what_cannot_run_in_a_session_is_refused_and_the_session_goes_on` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the REPL over a vdir account on a piped session. |
| `a_version_line_prints_the_version` | binary on local files | I | Keep, the OS is the real peer: the built binary runs the REPL over a vdir account on a piped session. |

#### tests/write.rs

| Test | Today | Cat | Target |
|---|---|---|---|
| `every_write_receipt_says_whether_it_is_queued` | binary on local files | I | Keep, the OS is the real peer: the built binary runs writing to a vdir account: receipts, calendar arguments, build output. |
| `no_calendar_and_no_default_one_is_coded` | binary on local files | I | Keep, the OS is the real peer: the built binary runs writing to a vdir account: receipts, calendar arguments, build output. |
| `a_build_written_to_a_file_names_its_size` | binary on local files | I | Keep, the OS is the real peer: the built binary runs writing to a vdir account: receipts, calendar arguments, build output. |
| `the_calendar_commands_take_the_calendar_as_an_argument` | binary on local files | I | Keep, the OS is the real peer: the built binary runs writing to a vdir account: receipts, calendar arguments, build output. |
| `the_item_family_is_refused_as_unknown` | binary on local files | I | Keep, the OS is the real peer: the built binary runs writing to a vdir account: receipts, calendar arguments, build output. |
| `create_still_adds` | binary on local files | I | Keep, the OS is the real peer: the built binary runs writing to a vdir account: receipts, calendar arguments, build output. |
| `a_local_start_keeps_the_zone_of_the_event` | binary on local files | I | Keep, the OS is the real peer: the built binary runs writing to a vdir account: receipts, calendar arguments, build output. |

## Test-only code in production files

| File | Lines | Count | What removing it needs |
|---|---|---|---|
| src/http_script.rs | 1-153 | 153 | The fake: `Script`, `Requests`, `Endpoints`, `response`, answering io-net's yields inside the remote catalogue. Every scripted row above rewritten (U, O, P) or deleted (D) first. |
| src/main.rs | 235-244 | 10 | `#[cfg(all(test, any(..)))] mod http_script;`. Goes with the file. |
| src/app/net.rs | 21-22, 28-30, 53-54, 65-66 | 9 | The `Script` import, the `NetModule::Script` variant and its two match arms; the module docs (lines 4-6) name the script and are reworded. `NetModule` may then become io-net-std's host alone (a newtype kept or a type alias, decided when written). |
| src/app/remote.rs | 101-117 | 17 | `App::scripted` and `App::sent`. Goes with the file. |
| src/caldav/client.rs | 49-73 | 25 | `CaldavClient::scripted` and `CaldavClient::from_parts`. The CalDAV scripted rows (src/caldav/, src/account/check.rs) gone. |
| src/gcal/client.rs | 103-127 | 25 | `GcalClient::scripted` and the free `scripted`. The Google scripted rows gone. |
| src/msgraph/client.rs | 86-100 | 15 | `MsgraphClient::scripted`. The Graph scripted rows gone. |
| src/jmap/client.rs | 8-9, 37-56 | 22 | The `Arc` import kept for it and `JmapClient::from_parts`. The JMAP scripted rows gone. |
| src/shared/client.rs | 1036-1056 | 21 | `#[cfg(all(test, feature = "msgraph"))] impl CalendarClient` with `over_msgraph` and `into_msgraph`. The two rows of src/shared/event/delete.rs rewritten as U. |
| src/shared/client.rs | 945 | 1 | `all(test, feature = "pimdir")` in the `cfg` of `window`, compiled for the pimdir test oracle `eager` (src/pimdir/backend.rs tests) alone. The oracle cuts its own window (`skip`, `take`). |
| src/pimdir/client.rs | 241-301 | 61 | `StoreDir`, its `Deref`, `store_dir`, `sync_from`: a store fixture and a sync round under `#[cfg(test)]` beside the production items. Copied into the five test modules using them (ruling 5), then removed. |
| src/pimdir/backend.rs | 78-84 | 7 | `SCAN_BATCH` 500, or 7 under `cfg(test)`. `scan` and `counted` take the batch as an argument (Q4). |

In all 366 lines outside test modules. Beside them, src/msgraph/backend.rs 879-928 (50 lines) is `#[cfg(test)] pub(crate) mod scripted`, inside a test module but shared with src/msgraph/cli.rs, src/shared/event/delete.rs and src/account/check.rs: `answering`, `MsgraphBackend::into_client`, `requests`, `refusal`, `HELD`, the Graph side of the fake. It goes with the Graph scripted rows; `refusal` (a JSON envelope string) is copied into the test modules whose U rows build a refusal from JSON (ruling 5). `EventUpdateCommand::execute_at` (src/shared/event/update.rs:99) takes the clock as an argument the production path fills with `Timestamp::now`: a parameter, not test code, kept.

## Fakes in tests/

| File | Lines | Stands in for | Fate |
|---|---|---|---|
| tests/deadline.rs | 32-50 (`silent_server`; the file is 121 lines) | A CalDAV server accepting connections and never answering, plain and TLS, written by hand on 127.0.0.1. | Deleted with the file once its two U rows land; the deadline end to end is gap G2. |
| tests/proxy.rs | 29-53 (`refusing_proxy`; the file is 122 lines) | An HTTP proxy reading one `CONNECT` and answering 403, written by hand on 127.0.0.1. | Replaced by a 3proxy container (gap G1); the file is rewritten over it. |

tests/common.rs (379 lines, no test) is not a fake: the configuration writer, the binary runner, the JSON assertions, the sample sections, the environment readers and the `ScratchCalendar` of the live suites. It is shared by five binaries (tests/google.rs, tests/microsoft.rs, tests/fastmail.rs, tests/deadline.rs, tests/proxy.rs) through `mod common;`. Under ruling 5 each remaining binary gets its own copy of the helpers it uses, and tests/common.rs goes. The other 18 binaries already carry their own helpers.

## Integration gaps

Behaviour no test runs against a real implementation today, with what would cover it (ruling 8):

- G1, the proxy wiring per backend: the account's `proxy` table and a backend's own `proxy` table reaching `App::from_tables` and each client's connect. Today only tests/proxy.rs (a fake) proves the binary dials through it. Cover: a 3proxy container (io-http tests/proxy.sh recipe, image 3proxy/3proxy) in front of a Radicale container for `caldav` and a Stalwart container for `jmap`, neither exposed to the host, so `account check` passes only through the proxy; the authenticated port covers the proxy password resolution; the Google and Microsoft live suites run `account check` once through the same 3proxy (a backend's own table for `gcal`, the account's for `msgraph`).
- G2, the network deadlines end to end: a server that accepts and never answers, plain and TLS. Cover: a Radicale (plain) and a Stalwart (TLS) container frozen with `docker pause` after start, the kernel still accepting the connection; about a minute per case (Q8).
- G3, CalDAV writes and the check's pinned `home` route: the Google CalDAV live tests read only (check, calendar list, event list). Cover: a Radicale container (and Stalwart's CalDAV) for calendar create (colour read back), update (colour first, description removed), delete, MKCALENDAR of an existing calendar (`calendar-duplicate`), item create, update and delete, a stale `If-Match` (`precondition-failed`), a held UID (`item-duplicate`), `account check` with `home` pinned and with a refused credential.
- G4, the JMAP backend: no test against any server. Cover: a Stalwart container serving JMAP for Calendars (Q9), or Fastmail credentialed: `account check`, calendar create, update, delete, event create, read, update, delete, a window listing, a `--if-match` refusal.
- G5, Google writes beyond the alarm round trip: a series with exceptions (`gcal_event_create` steps 3 and 4), a create naming a held UID, a calendar update clearing the description and setting the colour, a stale `If-Match` on delete. Cover: the Google pimalaya.org account, in `pimalaya-live-calendula-<purpose>` calendars (cairn/spec/packaging.md, live suites).
- G6, Graph writes beyond the alarm round trip: a series with exceptions, an event read through another calendar (`check_held`), a moved change key refusing a delete. Cover: the Microsoft account, in the same scratch calendars.
- G7, Fastmail CalDAV credentialed: tests/fastmail.rs only checks a refused credential. Cover: the Fastmail account (credentialed in the family): `account check`, calendar list, event list.
- G8, the iCloud workaround (`after_any_refused`, `caldav_item_update`): no account or container answers 412 to `If-Match: *`. No cover found; the P and O unit tests stay its only tests (Q6).

## Questions for the owner

- Q1, the 16 D rows name library tests that are themselves on fakes or hand drivers in their own inventories (io-http tests/layer.rs: P rows becoming pure resend decisions; io-webdav tests/client.rs, rfc4791.rs, rfc4918.rs over the `NetWire` fake; io-gcal tests/paths.rs; io-msgraph tests/coroutines.rs and events_ical.rs). A D row is deleted only once its library names the test replacing its cover. Confirm.
- Q2, the reach of the O coroutines: the 10 O rows need eight app-owned coroutines. Other multi-request flows of calendula's carry an order no test pins today: `CaldavBackend::update_calendar` (listing, colour PROPPATCH, then the rest), `GcalBackend::update_calendar` (patch then paint), `GcalBackend::update_item` (read then PUT), `MsgraphBackend::update_item` (probe, read, PATCH), the JMAP writes resent without the hatch, and the page loops (`holding`, `GcalCalendarListCommand`, Graph's `@odata.nextLink`, JMAP's `query_more`). Recommended: make them coroutines in the same pass, with a unit test each, since a backend method turned coroutine for one test costs the same as for none.
- Q3, `hatch_retry`: the decision is P; the resend is the same `CalendarEvent/set` once more. P alone (recommended), or a `jmap_event_write` coroutine too (it falls under Q2 if ruled so)?
- Q4, `SCAN_BATCH`: the batch becomes an argument of `scan` and `counted`, production giving 500, the test 7. It is a parameter production fills, like the clock of `execute_at`, not a test-only constant. The alternative, a test store of over 2,000 items at the production batch, is slow. Recommended: the argument.
- Q5, the `nextPageToken` loop of `GcalCalendarListCommand` stays covered only by the live `gcal_calendar_list` (one page on the test account, so the second page is never asked) unless Q2 makes it a coroutine.
- Q6, the iCloud workaround (G8) has no real cover: accept the unit tests alone.
- Q7, tests/docs.rs `the_readme_features_are_eight_short_bullets_at_most` and `the_readme_sections_follow_the_cli_order` read README.md and run nothing of calendula's: neither unit nor integration. Keep them as a documentation lint (K), move them to a CI step, or delete them (ruling 4)?
- Q8, G2 costs about two minutes of CI per run for a deadline io-net-std already proves on its own; with the U rows asserting `NET_TIMEOUT` on the view, is the container test worth it?
- Q9, G4: does the family's Stalwart image serve `urn:ietf:params:jmap:calendars`? If not, the JMAP backend's integration cover is Fastmail credentialed only, which this suite does not run in CI on forks.
- Q10, tests/caldav_id.rs `a_clean_id_goes_on_to_open_the_account` expects nothing to listen on 127.0.0.1:9 and takes the kernel's refusal as its real peer (I). Accept, or stop it before connecting (it proves the secret command ran).
