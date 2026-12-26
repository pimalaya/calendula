---
cairn: log
change: on-endpoints
landed: 2026-12-21
---

# The move onto the endpoints, reviewed

An independent review of the move found no data loss and these regressions with v1.0.0, each fixed with a test that failed before.

- A to-do of a vdir calendar is told by parsing its file again, in io-vdir's `ical` feature, which the `vdir` feature turns on: one that does not parse is an `event-unreadable` entry, exit 3, and one written in an odd way holds no place in a page (tests/event_kind.rs).
- A window opening in the first year lists east of UTC, its bound falling in year -1 (tests/event_list.rs, src/shared/item.rs).
- An event whose body is empty renders as its summary, as one whose body is not there (src/shared/event/page.rs).
- A vdir directory whose name is not UTF-8 is no calendar again (io-vdir, listing.md).

Beside them: the codes of the raw Google and Graph commands come from their binding (`GcalPimConfig::error_code`, `MsgraphPimConfig::calendar_error_code`), calendula holding no table of its own; three tests lost with the adapters are back over what the bindings list (src/gcal/client.rs, src/msgraph/client.rs); the names follow Cardamum's (`PimPending::broken` an error, `Session::on_unified` and `on_raw`, `not_built` a coded error). delta.md gained the refusals made before anything connects, the log target of the warnings and the request lost on a new connection.
