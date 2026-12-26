---
cairn: log
change: a-far-count-is-walked-to-a-limit
landed: 2026-12-26
---

# A far count is walked to a limit

The audit before the merge filed one event of `RRULE:FREQ=SECONDLY;COUNT=2000000000`: a listing with a range took a minute, in 1.0.0 as well. ical-rs cannot jump over a rule bounded by a count, so asking it to skip to the window walked everything before it, out of the limit a walk has. Such a rule is now walked under that limit, as the Android application does.

Capabilities touched: commands.
