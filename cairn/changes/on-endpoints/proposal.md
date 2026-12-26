---
cairn: change
id: on-endpoints
status: active
created: 2026-12-21
---

# Calendula on io-pim's endpoints

Second version, 2026-12-21, after five reviews.

## Why

Calendula is Cardamum's twin: src/shared/client.rs matches six backends in every verb, over six adapters. The goal, the target, the method, the parity rules and the rulings S1 to S4 are those of cardamum cairn/changes/on-endpoints. Only what differs is written here.

It starts once Cardamum's CardDAV slice passed the owner's review. Its needs on the shared types are settled before that slice, so the contract does not move twice.

## What the calendar contract must hold

- **Every component can be listed.** The event commands list VEVENT alone, but deleting a calendar under MCP without `--allow-send` lists everything and refuses on any `ATTENDEE`, a to-do's included (spec/mcp.md). With a VEVENT-only listing, a calendar whose one invitation is a to-do would be deleted, and its server may notify people. The kind is a parameter of the listing.
- **The filter by kind runs before the page is cut**, else pages come short. vdir must parse for that, and CalDAV names a new resource after its `UID`: these bindings take an optional iCalendar parser, or Calendula passes the name and the test. To settle with the contract, CalDAV being the first backend.
- **The window is two UTC instants**, the end excluded, not days: a binding reading days as UTC would lose an evening event of the last day in New York.
- **A window is never combined with a page.** Calendula expands, sorts and pages by itself then. The `UID` hint is ignored when a page is asked.
- **An event whose body is not local carries its summary**, its contents empty. The first version proposed an iCalendar built from the summary: it cannot work, the summary saying that a series repeats but not how. An old series would vanish from the listing, and `event read --uid` would print an invented body.
- **An update takes the contents its version was read with**: Exchange moves a `changeKey` by itself just after a create, and v1 tells that from a conflict.
- **A read returns any component**, Calendula wording the refusal of a to-do itself.
- **The search** takes the local time zone, and its hits may be summaries.

## What stays in Calendula

- src/shared/event whole (8,352 lines: field writing, recurrence expansion, agenda). No binding expands a recurrence.
- The check on attendees, before the write reaches a binding.
- The refusal of `--send-updates` and of the online meeting on a backend not declaring them, before connecting, the text naming the backend to use.

## Answering more than the window

A binding may answer more than the window, Calendula filtering after, with these exceptions kept from v1:

- items carrying a summary are not filtered after: pimdir filters them;
- an unreadable item outside the window would turn into an error and exit 3: CalDAV asks its server for the window;
- Graph keeps its test avoiding a read of every old series;
- pimdir keeps streaming: it never answers a whole collection for a window.

## Search

Nothing is added. `event search` is pimdir's alone in 1.0.0, and io-pimdir has no matcher for events. An account of vdir and pimdir searches the store only with `--backend pimdir`, as today.

## Order

CalDAV, pimdir, vdir, Google Calendar, Graph, JMAP. The work stops after CalDAV for the owner's review. JMAP has no raw commands and gains none.

## Parity

The oracle of cairn/changes/archive/coroutine-v2/oracle (276 cases) ran against b5aeb15, whose source differs slightly from the tag: it is run again with the binary of the tag v1.0.0. Added before any code moves, beside Cardamum's list:

- the clock fixed, `TZ` alone being so today, and a zone other than UTC;
- a series starting before the window with an occurrence inside, an override moved into or out of it, all-day and floating events, on every backend and not on Google and Graph alone;
- more to-dos than a page holds;
- attendees, `--send-updates`, MCP with and without `--allow-send`, a calendar holding a to-do that invites;
- a pimdir store with an undownloaded series.

## Suspected bugs of v1, listed and not fixed here

- JMAP: an event that does not convert holds no place in its page, so the listing may end early and hide what follows. Read in the code, not reproduced.
- Google: an override may be missed on a later page than its series, or moved out of the window. Suspected only.

Each is reproduced on v1.0.0 first, then fixed in a change of its own.

## Risks

- **Events missing with no error** is the failure to fear: windows, time zones and series, hence the cases above.
- **window-from-the-index** and **two-level-tests**, both open, touch the same files: on hold until this lands.

## The run of 2026-12-21

Owner's GO on 2026-12-21, with three changes: the whole plan runs without stopping for a review after the first slice (a reviewer that did not write the code and the oracle against v1.0.0 stand in for it, at every slice); Cargo.toml reads the family by local path meanwhile, so `cargo install --locked`, the CI and the live suites wait for the git pins; commits are local and unsigned, nothing is pushed.

Settled the same day: the kind of a component is read by a line scan in io-pim (the first `BEGIN:` under VCALENDAR other than VTIMEZONE), with no parser; Calendula gives the CalDAV resource name when it adds an event.
