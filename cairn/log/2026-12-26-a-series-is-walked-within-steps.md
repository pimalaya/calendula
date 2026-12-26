---
cairn: log
change: a-series-is-walked-within-steps
landed: 2026-12-26
---

# A series is walked within steps

A listing with a range took 200 000 occurrences from a series at most, which bounds nothing where every one is removed: `RRULE:FREQ=MINUTELY` beside `EXRULE:FREQ=MINUTELY` was followed to the year 9999, in 1.0.0 as well, and one such event in a calendar held `event list` for ever. The walk now ends with the window and counts its work in ical-rs's steps (`IcalRecurSetExpand::next_within` and `stop_after`), ten million for one item, the texts each listed occurrence copies included.

Thirteen events written to be slow were tried: six of them held a listing over 25 s and one filled 4 GB, and each now takes under two seconds in a debug build, the ordinary event beside it listed. Two other costs went with them: the component overriding an instance is found by its identity rather than searched among all of them, and a zone the calendar defines is read once for an item rather than at every time.

The 344 sample calendars of ical-rs and of the store, listed over nine windows, give the same bytes as before, but for one fixture recurring every second that both versions cut.

Capabilities touched: commands.
