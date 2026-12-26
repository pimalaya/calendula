---
cairn: tasks
change: on-endpoints
---

Starts after the owner's review of Cardamum's CardDAV slice (cardamum cairn/changes/on-endpoints). The reference steps can run before.

Reference:

- [x] Plan reviewed from five angles, findings folded (2026-12-21)
- [x] v1.0.0 built from its tag, kept on disk (2026-12-21)
- [x] Git pins added: io-pim, io-pim-backends (without default features), io-pimdir; relocked, gates green (2026-12-21)
- [x] Oracle: v1.0.0 against the branch, every difference explained, in expected.txt of the lane's oracle rather than in this folder (2026-12-21)
- [x] Oracle: the missing cases of proposal.md, run on both (2026-12-21)

Foundation:

- [x] One `app!` catalogue, a network profile per backend, the error mapping; oracle identical (2026-12-21)

Slice on CalDAV:

- [x] Ruled with the contract: io-pim reads the kind by a line scan, calendula gives the resource name (2026-12-21)
- [x] io-pim: `calendar` module, capabilities, codes (2026-12-21)
- [ ] io-webdav binding, tested on Radicale and Stalwart, and in its Google and Fastmail CI suites; its variant in io-pim-backends. The CI suites wait for the push.
- [x] src/config/pim.rs, src/client.rs, src/session.rs; unified and raw CalDAV, `account check`, MCP, REPL (2026-12-21)
- [x] CalDAV part of the oracle (2026-12-21)
- [x] **Stop: owner reviews** dropped by the owner on 2026-12-21: the whole plan runs without it

The others, unified and raw, their part of the oracle after each:

- [x] pimdir: summaries, `event_search`, queue commands kept (2026-12-21)
- [x] vdir (2026-12-21)
- [x] Google Calendar, with `send_updates` (2026-12-21)
- [x] Graph (2026-12-21)
- [x] JMAP (2026-12-21)
- [x] src/shared/client.rs and the emptied adapters deleted (2026-12-21)

Landing:

- [x] Gates over the CI feature sets, whole oracle (2026-12-21)
- [x] `cargo deny check` (2026-12-21)
- [x] `cargo install --locked` (2026-12-21)
- [x] delta.md, specs folded, log, changelog (2026-12-21)
- [x] Findings of the independent review fixed, a failing test first for each regression (2026-12-21)
- [x] Pushed, CI green; live suites green on Google Calendar and Graph (2026-12-21)
- [ ] Live calendars on Fastmail, once `FASTMAIL_API_TOKEN` reaches them
