---
cairn: spec
capability: projection
status: current
---

# iCalendar projection

CalDAV, vdir and pimdir speak iCalendar natively. Google Calendar does not: for that backend the shared `CalendarItem.contents` is an iCalendar document of record io-gcal synthesizes from the Google event and re-projects on the way back ([gcal](https://docs.rs/io-gcal/latest/io_gcal/v3/rest/events/ical/) (io-gcal's `ical` feature)).

The policy is ported from cardamum's spec of the same name, so both products treat provider quirks identically.

### Requirement: Native backends do not project
CalDAV, vdir and pimdir speak iCalendar natively and SHALL store and return the bytes verbatim. Only a backend with no native iCalendar representation projects. gcal, msgraph and jmap project.

### Requirement: JMAP converts through JSCalendar
The jmap projection (io-jmap's binding) SHALL convert a CalendarEvent's JSCalendar payload (RFC 8984, JSCalendar 2.0 on write) through ical-rs's conversion both ways: `Ical::from_jscalendar` then the calendar's text on read, io-jmap's `JmapCalendarEvent::from_ical` (ical-rs's Group export, its one entry carrying the Group's `version`, `2.0`, which Fastmail requires of a create, `method` dropped) on write. The JMAP envelope (`id`, `calendarIds`, `isDraft`, `isOrigin`, `utcStart`, `utcEnd`, `baseEventId`) SHALL be kept out of the document both ways. What JSCalendar cannot express rides ical-rs's escape hatches, so the document round-trips: a document read and written back unedited patches nothing. A document converting to anything but one JSCalendar object (several UIDs, an event beside a to-do) SHALL be refused as not one JMAP event, and one holding several `RRULE`s as io-jmap refuses it. An `RRULE`'s `UNTIL` SHALL be told between UTC and the series' zone both ways (ical-rs 0.7.2, its `tzdb` feature on), on the calendar's `VTIMEZONE` or else the time-zone database, a floating or all-day one keeping its form, so a zoned series keeps its last instance through a read and a write. Two limits remain: a UTC `UNTIL` in the second pass of a daylight-saving fold comes back as the first pass, and one of a zone neither the calendar nor the database knows travels unshifted.

The read conversion SHALL be io-jmap's `JmapCalendarEvent::to_ical`.

#### Scenario: A series read and written back
- GIVEN a JMAP series with one override, as the server answers it
- WHEN it is read as an item and its document converted back
- THEN the document holds the master and the overriding VEVENT, none of the envelope, and the patch against the server copy is empty

### Requirement: A JMAP write refused for the escape hatch goes without it
A `CalendarEvent/set` create or update the server refuses `invalidProperties`, every property it names being an `iCalendar` member (ical-rs's escape hatch, draft-ietf-calext-jscalendar-icalendar 5.1.1) or a pointer through one, SHALL be sent again once with every `iCalendar` member removed, the event's own and any nested one (participants, locations, alerts, overrides), and SHALL log a warning naming what they kept: each property and component JSCalendar does not hold, by its iCalendar name, and the iCalendar form of each member converted from an unexpected property (the `DTEND` form of `duration`). An update whose patch holds nothing else then sends nothing. A refusal naming any other property, or a second refusal, SHALL fail the write as before. What the hatch kept is lost on such a server: the event reads back in JSCalendar's default spelling (a `DTEND` as `DURATION`).

#### Scenario: Fastmail refuses the hatch
- GIVEN a JMAP server refusing a create `invalidProperties` (`iCalendar`, `participants/1/iCalendar`)
- WHEN an event whose `DTEND` and `X-` properties ride the hatch is added
- THEN a second create without any `iCalendar` member is sent, its id reported, and a warning names `X-FOO` and the `DTEND` form of `duration`

### Requirement: gcal synthesizes the document of record
The gcal backend SHALL synthesize the shared `CalendarItem.contents` from the Google event on read and re-project it on write.

The shared type's documentation SHALL name the exception, so a reader of `CalendarItem` learns that one backend's bytes are generated rather than stored.

The synthesized document SHALL be a VCALENDAR wrapping exactly one VEVENT, carrying calendula's own PRODID.

### Requirement: Only well-slotted fields are managed
A Google event field SHALL be *managed* only when it has a well-defined iCalendar slot: `iCalUID`, `summary`, `description`, `location`, `start`, `end`, `recurrence`, `status`, `transparency`, `visibility`, `attendees`, `organizer`, `sequence` and the reminder overrides.

A managed field is read into the iCalendar on the way out and written back on the way in, authoritative in both directions, so clearing the property clears the field on the next update.

`created` and `updated` are managed on the way out only: they project onto CREATED and LAST-MODIFIED, and stand in for the mandatory DTSTAMP, which Google has no field for.

Google stamps them itself, so an incoming CREATED, LAST-MODIFIED or DTSTAMP SHALL be consumed rather than stashed or written.

### Requirement: Provider-only fields are left alone
A Google field with no iCalendar equivalent SHALL stay out of every write and survive an update untouched.

Those fields are `colorId`, `eventLabelId`, `eventType`, `anyoneCanAddSelf`, `guestsCanInviteOthers`, `guestsCanModify`, `guestsCanSeeOtherGuests`, `birthdayProperties`, `focusTimeProperties`, `outOfOfficeProperties`, `workingLocationProperties`, `gadget`, `source` and `attachments`.

Since Google's event write replaces the whole resource, an update SHALL read the current server event first and merge the projection onto it, so the provider-only fields carry over from the server copy while the managed ones stay authoritative.

### Requirement: Provider-scoped fields are minted read-only
A Google field that means nothing outside the account (`htmlLink`, `hangoutLink`, `conferenceData`) SHALL be minted as a read-only `X-GOOGLE-*` property on read and consumed on write, the server value staying authoritative.

A minted property is neither managed nor part of the stash remainder.

### Requirement: The remainder is stashed verbatim
Every iCalendar line the projection neither manages nor mints SHALL be stashed verbatim in `extendedProperties.private` and spliced back on read, so a property no Google field models survives a round-trip instead of being dropped on the next write.

The remainder SHALL be recomputed from the incoming iCalendar on every write, so the stash never drifts.

The VEVENT remainder and the VCALENDAR-level remainder SHALL ride separate key families, since a calendar-level property cannot legally be spliced inside a VEVENT.

A VTIMEZONE naming a zone the database knows SHALL NOT be stashed, since the projection mints it again on every read: a definition runs to a dozen lines or more, and the stash budget is better spent on lines nothing could rebuild.

One naming a zone the database does not know SHALL be stashed like any other remainder. A definition already stashed SHALL be spliced back as it stands and SHALL NOT be doubled by a minted one.

An extended property another client owns SHALL survive a stash rewrite: only the chunks under calendula's own key prefixes are replaced.

### Requirement: The stash is chunked to the provider limit
Google caps an extended property value at 1024 characters, so the stash SHALL be split across numbered keys rather than written as one value.

A line wider than a chunk SHALL run over as many keys as it takes.

Google also caps what an event stores beside itself, io-gcal keeping the two stashes within 30,000 octets together. A line, or a component from its BEGIN to its END, the stash has no room left for SHALL stay in the local document only, never sent, so an oversized remainder cannot fail the whole write: the event SHALL be written without it, on a create and on an update, and a warning SHALL name every line and component left out.

#### Scenario: More lines than Google stores
- GIVEN an event holding more unmanaged lines than the stash has room for
- WHEN it is created or updated on a gcal account
- THEN it is written with the lines that fit, and a warning names the ones left out

### Requirement: Boundaries carry a zone or nothing
An all-day boundary SHALL project as a `VALUE=DATE` property and back; a timed one anchored in a named zone SHALL carry a TZID parameter and Google's `timeZone`; a timed one in UTC SHALL carry the `Z` suffix.

A floating DTSTART (no `Z` suffix and no TZID) has no Google form, since the API needs either a UTC offset or a named zone, so it SHALL be refused by name rather than resolved to a guessed zone.

A VEVENT expressing its length as a DURATION rather than a DTEND SHALL be given the end that DURATION names, since Google requires an end and has no field for a length: the DTSTART shifted by it on its wall clock, in its zone and its shape (a date by whole days only), the DURATION dropped so the event reads back with a DTEND. A negative DURATION, an unreadable one, or one with hours after a `VALUE=DATE` start SHALL still be refused by name.

A recurring event whose boundaries are UTC SHALL be given the `UTC` time zone explicitly, since Google expands a recurrence in the zone of its start and a UTC offset names none.

That zone SHALL project back as the `Z` suffix rather than as a TZID, so the projection is idempotent: projecting a document a second time reproduces it byte for byte.

### Requirement: A named zone arrives with its definition
Every zone the synthesized document names in a TZID SHALL be defined by a VTIMEZONE the same document carries, as RFC 5545 3.2.19 requires.

The Calendar API carries the IANA name alone, so the definition SHALL be minted from a time zone database the gcal feature carries rather than read from the resource.

The zones owed a definition SHALL be read from the finished document, after the recurrence lines and the stash have been spliced in, since a TZID reaches the document through those too and not only through the boundaries.

The reading SHALL resolve RFC 5545 3.1 folds first, and SHALL consider only the parameter section of a line, so free text spelling `TZID=` conjures nothing. A zone the document already defines SHALL NOT be minted again.

A definition SHALL describe the era the item falls in rather than the zone's whole record: the observances in force at the item's start, as a standard and daylight pair, each carrying its offsets.

Each observance SHALL carry a DTSTART that is an occurrence of its own rule, and a yearly RRULE where the following transitions agree on one.

A zone that never shifts, and one whose nearest shift is more than two years from the item, SHALL state one observance and no rule, so a rule a zone abandoned decades ago is not shipped with a present-day item.

The definitions SHALL precede the VEVENT that references them, and a zone named twice SHALL be defined once. A name the database does not know SHALL mint nothing, leaving the TZID as it was rather than inventing a zone.

### Requirement: A recurrence set is one resource
Google returns a modified instance of a recurring event as an event of its own, carrying `recurringEventId` and `originalStartTime`.

The projection SHALL emit a RECURRENCE-ID for such an event, naming the instance it replaces (RFC 5545 3.8.4.4), or the exception reads as an unrelated event.

A listing SHALL fold the exceptions of a series into the document of the master they modify, so a series and its modified instances are one item rather than several.

The folded components SHALL carry the master's UID, since the components of one resource share one UID (RFC 4791 4.1) and an exception projected alone would otherwise mint its own.

The item SHALL keep the master's event id as its identifier, and an exception whose master the batch did not return SHALL still file on its own rather than be dropped.

Reading one item SHALL fold the same way, gathering the exceptions through a listing filtered by the series' iCalUID.

Every event of a series carries the series' own iCalUID, the API offers no query for the children of an event, and expanding the instances would return the occurrences the recurrence rule already generates rather than the modifications alone.

The zones SHALL be minted over the folded document, so an exception moved into a zone the master never named still arrives with the definition RFC 5545 3.2.19 owes it.

### Requirement: An instant outranks a display zone
Google returns a boundary as an absolute instant plus the calendar's display zone, a pair no iCalendar boundary expresses.

Only the offset SHALL decide the instant: a `Z`-stamped boundary SHALL project as a UTC stamp even when a zone is named alongside it, since reading the literal time as that zone's wall time would shift the event by the zone's offset.

The display zone SHALL therefore be treated as a provider-only field and carried over from the server copy on update, so a zoned recurring series keeps expanding where it did instead of falling back to UTC and drifting by an hour after a daylight-saving change.

Only a UTC-stamped boundary SHALL take the server's zone: an offset-less one is wall time in the zone it names, and relabelling it would move the event.

The rule stands whatever database the projection carries. Deriving a wall time from an instant and a zone name is a question about the instant, which the stamp already answers; minting a VTIMEZONE is a question about the zone, which the name answers.

The second is now available and does not license the first.

### Requirement: Alarms project only where Google can model them
A VALARM whose action is DISPLAY or EMAIL and whose trigger is a lead time in whole minutes within Google's four-week ceiling SHALL project onto a reminder override, and back.

Any other alarm SHALL stay in the stash rather than be flattened into one Google can hold.

A document carrying no VALARM SHALL inherit the calendar's default reminders rather than silence the event, since an empty override list with the defaults turned off means no reminder at all.
