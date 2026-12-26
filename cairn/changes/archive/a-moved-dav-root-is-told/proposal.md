---
cairn: change
id: a-moved-dav-root-is-told
status: landed
created: 2026-12-07
---

# A moved DAV root is told

## Why

The fresh review of the coroutine-v2 port (2026-12-07) raised that a `.well-known/caldav` probe redirected to another `https` origin makes that origin the base URL, which then receives the credential, as on master. Owner ruling of 2026-12-07 (question 7 of cairn/changes/archive/coroutine-v2): keep following, and warn. Cardamum took the same change for `.well-known/carddav` the same day.

## What

- src/caldav/client.rs: `origin_moved` compares the probe's target with the configured origin and gives the warning `probe_caldav_context_root` logs when they differ, naming both origins (scheme, host, port) and nothing else.
- No behaviour moves otherwise: the probe still follows an `https` target, wherever it points.

## Owner rulings of 2026-12-07 on the coroutine-v2 questions

Recorded here, the coroutine-v2 change being archived:

- The next release is 1.1.0, the inherited proxy refusals shipped under Security as fixes (question 1).
- The one-minute connect and write deadlines stay (question 5), and a DAV write lost on a reused connection is not sent again (io-http's rule), as folded on 2026-12-07.
- A probe moving to another origin warns (question 7, this change).
