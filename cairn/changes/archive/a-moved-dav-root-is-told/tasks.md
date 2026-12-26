---
cairn: tasks
change: a-moved-dav-root-is-told
---

# Tasks

- [x] src/caldav/client.rs: `origin_moved`, logged by `probe_caldav_context_root` as a warning. Check: `a_probe_moving_to_another_origin_is_told_by_origin_alone` (same origin with another path and an explicit default port tell nothing; another host and another port are told, without userinfo, path or query); the function absent on c9131a9, so the test cannot build there; it fails with the origin comparison taken out (every root told).
- [x] Spec (config), CHANGELOG, log.
