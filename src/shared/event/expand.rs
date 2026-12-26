//! # Event projection and expansion
//!
//! Reads the VEVENTs of an item into [`Event`]s, and walks a recurring
//! one into the occurrences a window holds.
//!
//! Expansion is ical-rs's [`IcalRecurSet`]: `DTSTART` plus every `RRULE`
//! and `RDATE`, minus every `EXDATE`, with the `RECURRENCE-ID` overrides
//! of the same `UID` applied, a `UNTIL`, an `EXDATE`, an `RDATE` or a
//! `RECURRENCE-ID` written on another clock told on the `DTSTART`'s first
//! (RFC 5545 3.3.10). It is civil, so the zone step comes after:
//! a `TZID` the time-zone database knows resolves through it, one the
//! calendar defines through its `VTIMEZONE`, a `Z` time is UTC, and a
//! floating time, or a zone nobody defines, is read in the local zone
//! (the `TZ` variable, then the system's).
//!
//! A local time a transition jumps over is read with the offset before
//! the gap, and one it repeats as its first occurrence (RFC 5545 3.3.5).
//!
//! An occurrence is addressed by its item id and its recurrence id, the
//! instance identity a `RECURRENCE-ID` would carry, spelled as the
//! series' `DTSTART` is (a date, a local time, or a `Z` time).

use std::{
    cell::{OnceCell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use ical::{
    component::{IcalComponent, IcalComponentKind, IcalComponentName},
    ical::Ical,
    param::IcalParam,
    prop::{IcalProp, IcalPropKind, IcalPropName},
    recur::{
        IcalRecurDateTime,
        set::{IcalRecurOverride, IcalRecurSet},
    },
    tree::{cst::IcalCst, error::IcalParseError},
    tz::{IcalTz, IcalTzOffset, IcalTzTransitions},
    tzdb,
    value::IcalValue,
};
use jiff::{
    Timestamp,
    civil::DateTime,
    tz::{Offset, TimeZone},
};
use log::warn;

use crate::shared::{
    event::{Event, EventAlarm, EventAttendee, EventPerson},
    item::{CalendarItem, CalendarTimeRange},
};

/// What walking the series of one item takes at most, in ical-rs's steps, a
/// third of a second or so: a rule recurring every second must not stall a
/// listing, nor one removing its own every instance, nor one bounded by
/// `COUNT`, walked from its start since it cannot jump to the window.
///
/// An ordinary series takes a dozen steps an instance.
const STEPS: u64 = 10_000_000;

/// What an occurrence listed costs in those steps, beside a step every 16
/// bytes of the texts it copies: what bounds the memory of a listing.
const LISTED_STEPS: u64 = 50;

/// How far past a window's end an instance identity may sit and still
/// start inside it: a whole day of offsets either way.
const BOUND_SLACK: i64 = 2 * 86_400;

/// How far a window open on its end reaches: a year.
const OPEN_REACH: i64 = 366 * 86_400;

/// The vendors' own properties an online meeting's join link rides in, in
/// order of preference, read when no `CONFERENCE` (RFC 7986) gives one.
const MEETING_PROPS: &[&str] = &[
    "X-GOOGLE-CONFERENCE",
    "X-GOOGLE-HANGOUT-LINK",
    "X-MICROSOFT-SKYPETEAMSMEETINGURL",
    "X-MICROSOFT-ONLINEMEETINGCONFLINK",
];

/// Every VEVENT of an item, one [`Event`] each, unexpanded.
///
/// A series lists once, at its own `DTSTART`, and each override once at
/// its own. An item whose bytes do not parse is the parse error.
pub fn project(item: &CalendarItem) -> Result<Vec<Event>, IcalParseError> {
    let cst = IcalCst::parse(&item.contents)?;
    let ical = cst.decode();
    let context = Context::new(&ical);

    Ok(projected(item, &ical, &context))
}

/// The VEVENTs of an already decoded item, as [`project`] reads them.
fn projected<'a>(item: &CalendarItem, ical: &'a Ical<'a>, context: &Context<'a>) -> Vec<Event> {
    vevents(ical)
        .map(|vevent| {
            let start = stamp(vevent, IcalPropKind::DtStart);
            let times = start
                .as_ref()
                .map(|start| context.times(start, start.civil, Span::of(context, vevent, start)))
                .unwrap_or_default();
            let recurrence_id = prop(vevent, IcalPropKind::RecurrenceId).and_then(date_text);

            context.event(&item.id, vevent, times, recurrence_id, is_recurring(vevent))
        })
        .collect()
}

/// The calendar's `METHOD` uppercased (RFC 5546: `REQUEST`, `CANCEL`,
/// `REPLY`...), `None` when it carries none or its bytes do not parse.
pub fn method(contents: &[u8]) -> Option<String> {
    let cst = IcalCst::parse(contents).ok()?;
    let ical = cst.decode();
    ical.props
        .iter()
        .find(|prop| matches!(prop.name, IcalPropName::Kind(IcalPropKind::Method)))
        .and_then(|prop| value_text(&prop.value))
        .map(|method| method.trim().to_uppercase())
        .filter(|method| !method.is_empty())
}

/// The occurrences of an item's events overlapping `range`, recurring
/// series expanded, in start order, or the parse error of an item whose
/// bytes do not parse.
pub fn occurrences(
    item: &CalendarItem,
    range: Option<&CalendarTimeRange>,
) -> Result<Vec<Event>, IcalParseError> {
    let cst = IcalCst::parse(&item.contents)?;
    let ical = cst.decode();
    let context = Context::new(&ical);

    Ok(expanded(item, &ical, &context, range))
}

/// The occurrences of an already decoded item, as [`occurrences`] reads
/// them.
fn expanded<'a>(
    item: &CalendarItem,
    ical: &'a Ical<'a>,
    context: &Context<'a>,
    range: Option<&CalendarTimeRange>,
) -> Vec<Event> {
    let window = range.map(Window::of).unwrap_or_default();

    let mut events: Vec<(i64, Event)> = Vec::new();
    let mut steps = STEPS;

    for group in groups(ical) {
        let (floor, bound) = (window.floor(), window.bound());
        for (_, event, at) in context.walk(&item.id, &group, floor, bound, &mut steps) {
            if window.overlaps(&event) {
                events.push((at, event));
            }
        }
    }

    if steps == 0 {
        let id = &item.id;
        warn!("item {id} takes too much work, some of its occurrences are left out");
    }

    events.sort_by_key(|(at, _)| *at);
    events.into_iter().map(|(_, event)| event).collect()
}

/// The one occurrence of an item addressed by `recurrence_id`, as an
/// occurrence listing spells it.
pub fn occurrence(item: &CalendarItem, recurrence_id: &str) -> Option<Event> {
    let wanted = IcalRecurDateTime::parse(recurrence_id).ok()?;
    let cst = IcalCst::parse(&item.contents).ok()?;
    let ical = cst.decode();
    let context = Context::new(&ical);
    let mut steps = STEPS;

    groups(&ical).iter().find_map(|group| {
        context
            .walk(&item.id, group, Some(wanted), Some(wanted), &mut steps)
            .into_iter()
            .find(|(id, ..)| *id == Some(wanted))
            .map(|(_, event, _)| event)
    })
}

/// The events of one `UID`: its series, if the item carries it, and the
/// components overriding one of its instances.
struct Group<'a> {
    master: Option<&'a IcalComponent<'a>>,
    overrides: Vec<&'a IcalComponent<'a>>,
}

/// The VEVENTs of a calendar grouped by `UID`, in source order.
///
/// A component with no `UID` is a group of its own.
fn groups<'a>(ical: &'a Ical<'a>) -> Vec<Group<'a>> {
    let mut groups: Vec<(Option<String>, Group<'a>)> = Vec::new();

    for vevent in vevents(ical) {
        let uid = text(vevent, IcalPropKind::Uid);
        let index = match &uid {
            Some(uid) => groups
                .iter()
                .position(|(other, _)| other.as_deref() == Some(uid)),
            None => None,
        };
        let index = index.unwrap_or_else(|| {
            groups.push((
                uid,
                Group {
                    master: None,
                    overrides: Vec::new(),
                },
            ));
            groups.len() - 1
        });

        let group = &mut groups[index].1;
        if has(vevent, IcalPropKind::RecurrenceId) {
            group.overrides.push(vevent);
        } else if group.master.is_none() {
            group.master = Some(vevent);
        }
    }

    groups.into_iter().map(|(_, group)| group).collect()
}

/// The VEVENTs a calendar carries at its top level.
fn vevents<'a>(ical: &'a Ical<'a>) -> impl Iterator<Item = &'a IcalComponent<'a>> {
    ical.components.iter().filter(|component| {
        matches!(
            component.name,
            IcalComponentName::Kind(IcalComponentKind::VEvent)
        )
    })
}

/// Where a projection reads zones from: the calendar's own `VTIMEZONE`s
/// and the local zone floating times are read in.
struct Context<'a> {
    ical: &'a Ical<'a>,
    local: TimeZone,
    /// The calendar's own zones by `TZID`, once one is asked for.
    defined: OnceCell<BTreeMap<String, IcalTz>>,
    /// The zone of each `TZID` read so far, `None` when nothing defines it.
    zones: RefCell<BTreeMap<String, Option<Zone>>>,
}

/// A zone a time is read in.
#[derive(Clone)]
enum Zone {
    /// A `Z` time.
    Utc,
    /// A zone the time-zone database resolves, or the local one.
    Named(TimeZone),
    /// A zone only the calendar defines, its transitions held from one time
    /// to the next.
    Defined(Rc<RefCell<IcalTzTransitions>>),
}

/// A time property, decoded.
#[derive(Clone, Debug)]
struct Stamp {
    /// The civil time it spells.
    civil: IcalRecurDateTime,
    /// Whether it is a `DATE`.
    date: bool,
    /// Whether it carries a trailing `Z`.
    utc: bool,
    /// Its `TZID` parameter.
    tzid: Option<String>,
}

/// The times of one occurrence, resolved.
#[derive(Clone, Debug, Default)]
pub(crate) struct Times {
    /// The start, spelled as iCalendar does.
    start: String,
    /// The end, spelled as iCalendar does.
    end: String,
    /// Whether the event spans whole days.
    all_day: bool,
    /// The start, RFC 3339 with its offset, or a date for a whole day.
    starts_at: Option<String>,
    /// The end, as `starts_at` is spelled; exclusive for a whole day.
    ends_at: Option<String>,
    /// The start in Unix seconds, a whole day's at midnight UTC.
    start_secs: Option<i64>,
    /// The end in Unix seconds, a whole day's at midnight UTC.
    end_secs: Option<i64>,
    /// The zone the start names.
    time_zone: Option<String>,
}

/// How long an event lasts, measured the way it adds to a start.
#[derive(Clone, Copy, Debug)]
enum Span {
    /// Whole days, for a `DATE` start.
    Days(i64),
    /// Seconds on the wall clock, added to the civil start.
    Civil(i64),
    /// Seconds on the timeline, added to the start instant.
    Exact(i64),
}

impl Span {
    /// The length of a component: `DTEND` minus `DTSTART`, else its
    /// `DURATION`, else a day for a date and nothing for a time.
    fn of(context: &Context<'_>, component: &IcalComponent<'_>, start: &Stamp) -> Self {
        let end = stamp(component, IcalPropKind::DtEnd);
        let duration = prop(component, IcalPropKind::Duration).and_then(|prop| match &prop.value {
            IcalValue::Duration(duration) => duration.seconds(),
            _ => None,
        });

        if start.date {
            let days = match (end, duration) {
                (Some(end), _) => (end.civil.seconds() - start.civil.seconds()) / 86_400,
                (None, Some(seconds)) => seconds / 86_400,
                (None, None) => 1,
            };
            return Self::Days(days.max(0));
        }

        match (end, duration) {
            (Some(end), _) if end.tzid == start.tzid && end.utc == start.utc => {
                Self::Civil(end.civil.seconds() - start.civil.seconds())
            }
            (Some(end), _) => {
                let from = context.resolve(start, start.civil).map(|(at, _)| at);
                let to = context.resolve(&end, end.civil).map(|(at, _)| at);
                match (from, to) {
                    (Some(from), Some(to)) => Self::Exact(to - from),
                    _ => Self::Civil(end.civil.seconds() - start.civil.seconds()),
                }
            }
            (None, Some(seconds)) => Self::Civil(seconds),
            (None, None) => Self::Civil(0),
        }
    }
}

/// What an occurrence listing narrows to, in Unix seconds and days.
#[derive(Clone, Copy, Debug, Default)]
struct Window {
    /// Inclusive start, as a UTC instant.
    start: Option<IcalRecurDateTime>,
    /// Exclusive end, as a UTC instant.
    end: Option<IcalRecurDateTime>,
}

impl Window {
    /// The window a day range names.
    fn of(range: &CalendarTimeRange) -> Self {
        let parse = |bound: &Option<String>| {
            bound
                .as_deref()
                .and_then(|bound| IcalRecurDateTime::parse(bound).ok())
        };

        Self {
            start: parse(&range.start),
            end: parse(&range.end),
        }
    }

    /// The earliest identity an instance overlapping the window may carry
    /// before its length is taken off, `None` for a window open on its
    /// start.
    fn floor(&self) -> Option<IcalRecurDateTime> {
        let start = self.start?;
        Some(IcalRecurDateTime::from_seconds(
            start.seconds() - BOUND_SLACK,
        ))
    }

    /// The latest identity an instance starting inside the window may
    /// carry.
    ///
    /// A window open on its end reaches [`OPEN_REACH`] past its start, or
    /// past now when it has none: an endless rule has no last instance.
    fn bound(&self) -> Option<IcalRecurDateTime> {
        let end = match self.end {
            Some(end) => end.seconds(),
            None => {
                let from = match self.start {
                    Some(start) => start.seconds(),
                    None => Timestamp::now().as_second(),
                };
                from + OPEN_REACH
            }
        };

        Some(IcalRecurDateTime::from_seconds(end + BOUND_SLACK))
    }

    /// Whether an occurrence overlaps the window.
    ///
    /// A whole day compares by date, every other by instant; one taking
    /// no time is in when its start is.
    fn overlaps(&self, event: &Event) -> bool {
        let (Some(start), Some(end)) = (event.start_secs, event.end_secs) else {
            return false;
        };

        if let Some(bound) = self.end
            && start >= bound.seconds()
        {
            return false;
        }

        if let Some(bound) = self.start.map(|bound| bound.seconds()) {
            let before = match start == end {
                true => start < bound,
                false => end <= bound,
            };
            if before {
                return false;
            }
        }

        true
    }
}

impl<'a> Context<'a> {
    fn new(ical: &'a Ical<'a>) -> Self {
        Self {
            ical,
            local: TimeZone::try_system().unwrap_or(TimeZone::UTC),
            defined: OnceCell::new(),
            zones: RefCell::default(),
        }
    }

    /// The zone the calendar defines under `tzid`, if its definition states
    /// an offset.
    ///
    /// A `VTIMEZONE` with no `STANDARD` nor `DAYLIGHT` (RFC 5545 3.6.5 owes
    /// one) defines nothing: read as one, it would place every time in UTC.
    fn defined(&self, tzid: &str) -> Option<&IcalTz> {
        let zones = self.defined.get_or_init(|| {
            let mut zones = BTreeMap::new();
            for zone in IcalTz::of_components(&self.ical.components) {
                zones.entry(zone.id.clone()).or_insert(zone);
            }
            zones
        });

        zones.get(tzid).filter(|zone| !zone.observances.is_empty())
    }

    /// The zone a `TZID` names, the time-zone database's before the
    /// calendar's own, `None` when neither has it.
    fn named(&self, tzid: &str) -> Option<Zone> {
        if let Some(zone) = self.zones.borrow().get(tzid) {
            return zone.clone();
        }

        let zone = named_zone(tzid).map(Zone::Named).or_else(|| {
            let zone = IcalTzTransitions::of_zone(self.defined(tzid)?.clone());
            Some(Zone::Defined(Rc::new(RefCell::new(zone))))
        });
        self.zones
            .borrow_mut()
            .insert(tzid.to_owned(), zone.clone());

        zone
    }

    /// The zone a time is read in.
    fn zone(&self, stamp: &Stamp) -> Zone {
        if stamp.utc {
            return Zone::Utc;
        }

        let zone = stamp.tzid.as_deref().and_then(|tzid| self.named(tzid));
        zone.unwrap_or_else(|| Zone::Named(self.local.clone()))
    }

    /// Whether a time names a `TZID` nothing defines, and so is read in
    /// the local zone rather than its own.
    fn assumed(&self, stamp: &Stamp) -> bool {
        match &stamp.tzid {
            Some(tzid) if !stamp.utc && !stamp.date => self.named(tzid).is_none(),
            _ => false,
        }
    }

    /// The instant a civil time names in a stamp's zone, with the offset
    /// it is shown at.
    fn resolve(&self, stamp: &Stamp, civil: IcalRecurDateTime) -> Option<(i64, i32)> {
        resolve(&self.zone(stamp), civil)
    }

    /// The times of an occurrence starting at `civil`, a start spelled
    /// like `start`, lasting `span`.
    fn times(&self, start: &Stamp, civil: IcalRecurDateTime, span: Span) -> Times {
        if start.date {
            let days = match span {
                Span::Days(days) => days,
                Span::Civil(seconds) | Span::Exact(seconds) => seconds / 86_400,
            };
            let end = IcalRecurDateTime::from_seconds(civil.seconds() + days * 86_400);

            return Times {
                start: wire(civil, true, false),
                end: wire(end, true, false),
                all_day: true,
                starts_at: Some(iso_date(civil)),
                ends_at: Some(iso_date(end)),
                start_secs: Some(civil.seconds()),
                end_secs: Some(end.seconds()),
                time_zone: None,
            };
        }

        let resolved_start = self.resolve(start, civil);
        let (end_civil, resolved_end) = match span {
            Span::Days(days) => {
                let end = IcalRecurDateTime::from_seconds(civil.seconds() + days * 86_400);
                (end, self.resolve(start, end))
            }
            Span::Civil(seconds) => {
                let end = IcalRecurDateTime::from_seconds(civil.seconds() + seconds);
                (end, self.resolve(start, end))
            }
            Span::Exact(seconds) => {
                let end = resolved_start.map(|(at, offset)| (at + seconds, offset));
                let civil = end
                    .map(|(at, offset)| IcalRecurDateTime::from_seconds(at + i64::from(offset)))
                    .unwrap_or(civil);
                (civil, end)
            }
        };

        Times {
            start: wire(civil, false, start.utc),
            end: wire(end_civil, false, start.utc),
            all_day: false,
            starts_at: resolved_start.and_then(|(at, offset)| rfc3339(at, offset)),
            ends_at: resolved_end.and_then(|(at, offset)| rfc3339(at, offset)),
            start_secs: resolved_start.map(|(at, _)| at),
            end_secs: resolved_end.map(|(at, _)| at),
            time_zone: match self.zone(start) {
                Zone::Utc => Some("UTC".into()),
                Zone::Named(zone) => start
                    .tzid
                    .clone()
                    .or_else(|| zone.iana_name().map(ToOwned::to_owned)),
                Zone::Defined(zone) => Some(zone.borrow().zone().id.clone()),
            },
        }
    }

    /// Walks a group into its occurrences: `(identity, event, sort key)`,
    /// the identity `None` for an event that does not recur.
    ///
    /// Starts at the first instance whose identity, its length added, may
    /// reach `floor`, stops at the first whose identity passes `bound` or
    /// once no step is left, and still yields an override moved into reach
    /// from either side.
    fn walk(
        &self,
        item_id: &str,
        group: &Group<'_>,
        floor: Option<IcalRecurDateTime>,
        bound: Option<IcalRecurDateTime>,
        steps: &mut u64,
    ) -> Vec<(Option<IcalRecurDateTime>, Event, i64)> {
        let mut out = Vec::new();

        let series = group.master.and_then(|master| {
            let start = stamp(master, IcalPropKind::DtStart)?;
            let zones = self.zones(group, start.civil.seconds());
            let set = IcalRecurSet::of_component_in(master, &zones);
            (!set.rules.is_empty() || !set.dates.is_empty()).then_some((master, start, set, zones))
        });

        let Some((master, start, mut set, zones)) = series else {
            // NOTE: a lone event, plus whatever overrides travel without
            // their series, an invitation to one instance being the
            // common case.
            for component in group.master.iter().chain(&group.overrides) {
                let event = self.lone(item_id, component);
                let at = event.start_secs.unwrap_or_default();
                out.push((None, event, at));
            }
            return out;
        };

        let mut named = Vec::new();
        for component in &group.overrides {
            let over = IcalRecurOverride::of_component(component, &set.zone, &zones);
            if let Some(id) = override_id(component, over.as_ref()) {
                named.push((id, *component));
            }
            set.overrides.extend(over);
        }
        set.overrides.sort_by_key(|over| over.id);

        let overriding: BTreeMap<_, _> = named.iter().rev().copied().collect();

        let span = Span::of(self, master, &start);
        let own = start.tzid.as_deref();
        let mut walk = match own.and_then(|tzid| self.defined(tzid)) {
            Some(zone) => set.expand_in_zone(zone),
            None => set.expand(),
        };
        let length = match span {
            Span::Days(days) => days * 86_400,
            Span::Civil(seconds) | Span::Exact(seconds) => seconds,
        };
        let floor =
            floor.map(|floor| IcalRecurDateTime::from_seconds(floor.seconds() - length.max(0)));

        let mut rules = set.rules.iter().chain(&set.exrules);
        let jumps = rules.all(|rule| rule.count.is_none());
        if let Some(floor) = floor.filter(|_| jumps) {
            walk.skip_to(floor);
        }
        if let Some(bound) = bound {
            walk.stop_after(bound);
        }

        let mut seen = BTreeSet::new();
        while let Some(occurrence) = walk.next_within(steps) {
            if bound.is_some_and(|bound| occurrence.id > bound) {
                break;
            }
            if floor.is_some_and(|floor| occurrence.id < floor) {
                continue;
            }
            seen.insert(occurrence.id);

            let recurrence_id = wire(occurrence.id, start.date, start.utc);
            let over = occurrence.over.map(|index| set.overrides[index].id);
            let event = match over.and_then(|id| overriding.get(&id)) {
                Some(component) => {
                    let mut event = self.lone(item_id, component);
                    event.recurrence_id = Some(recurrence_id);
                    event
                }
                None => {
                    let times = self.times(&start, occurrence.start, span);
                    self.event(item_id, master, times, Some(recurrence_id), true)
                }
            };

            let texts = texts(&event) as u64;
            *steps = steps.saturating_sub(LISTED_STEPS + texts / 16);

            let at = event.start_secs.unwrap_or_default();
            out.push((Some(occurrence.id), event, at));
        }

        // NOTE: the walk runs in identity order, so an override moved
        // into the window from an identity past the bound was never
        // reached; it is still an occurrence of the series.
        for (id, component) in named {
            if seen.contains(&id) || set.exdates.binary_search(&id).is_ok() {
                continue;
            }
            let mut event = self.lone(item_id, component);
            event.recurrence_id = Some(wire(id, start.date, start.utc));
            let at = event.start_secs.unwrap_or_default();
            out.push((Some(id), event, at));
        }

        out
    }

    /// The zones a group's times are told through, one per `TZID` it
    /// names, each resolved as [`zone`](Self::zone) reads it, so the set
    /// brings a time written on another clock onto its series' (RFC 5545
    /// 3.3.10).
    ///
    /// A zone the database resolves is described around `anchor`, the
    /// series' start. One the calendar alone defines is its `VTIMEZONE`.
    /// One nobody defines is the local zone, under the same `TZID`.
    fn zones(&self, group: &Group<'_>, anchor: i64) -> Vec<IcalTz> {
        let mut zones: Vec<IcalTz> = Vec::new();
        let mut seen = BTreeSet::new();

        let tzids = group
            .master
            .iter()
            .chain(&group.overrides)
            .flat_map(|component| &component.props)
            .flat_map(|prop| &prop.params)
            .filter_map(|param| match param {
                IcalParam::TzId(tzid) => Some(tzid.as_ref()),
                _ => None,
            });

        for tzid in tzids {
            if !seen.insert(tzid) {
                continue;
            }

            let zone = match self.named(tzid) {
                Some(Zone::Named(zone)) => database_zone(&zone, anchor),
                Some(Zone::Defined(zone)) => Some(zone.borrow().zone().clone()),
                Some(Zone::Utc) | None => database_zone(&self.local, anchor),
            };

            if let Some(mut zone) = zone {
                zone.id = tzid.to_owned();
                zones.push(zone);
            }
        }

        zones
    }

    /// One component read on its own times.
    fn lone(&self, item_id: &str, component: &IcalComponent<'_>) -> Event {
        let times = stamp(component, IcalPropKind::DtStart)
            .map(|start| self.times(&start, start.civil, Span::of(self, component, &start)))
            .unwrap_or_default();
        let recurrence_id = prop(component, IcalPropKind::RecurrenceId).and_then(date_text);

        self.event(
            item_id,
            component,
            times,
            recurrence_id,
            is_recurring(component),
        )
    }

    /// The event a component describes, at the given times.
    fn event(
        &self,
        item_id: &str,
        component: &IcalComponent<'_>,
        times: Times,
        recurrence_id: Option<String>,
        recurring: bool,
    ) -> Event {
        Event {
            id: item_id.to_owned(),
            calendar_id: String::new(),
            etag: None,
            uid: text(component, IcalPropKind::Uid),
            recurrence_id,
            summary: text(component, IcalPropKind::Summary),
            description: text(component, IcalPropKind::Description),
            location: text(component, IcalPropKind::Location),
            start: times.starts_at.clone(),
            end: times.ends_at.clone(),
            all_day: times.all_day,
            time_zone: times.time_zone.clone(),
            zone_assumed: [IcalPropKind::DtStart, IcalPropKind::DtEnd]
                .into_iter()
                .filter_map(|kind| stamp(component, kind))
                .any(|stamp| self.assumed(&stamp)),
            recurring,
            sequence: prop(component, IcalPropKind::Sequence)
                .and_then(|prop| match &prop.value {
                    IcalValue::Integer(integer) => integer.get(),
                    value => value_text(value).and_then(|text| text.trim().parse().ok()),
                })
                .and_then(|sequence| u32::try_from(sequence).ok())
                .unwrap_or(0),
            status: text(component, IcalPropKind::Status).map(|status| status.to_uppercase()),
            transparency: text(component, IcalPropKind::Transp).map(|transp| transp.to_uppercase()),
            busy_status: named_text(component, "X-MICROSOFT-CDO-BUSYSTATUS")
                .map(|status| status.to_uppercase()),
            organizer: prop(component, IcalPropKind::Organizer).and_then(person),
            attendees: component
                .props
                .iter()
                .filter(|prop| matches!(prop.name, IcalPropName::Kind(IcalPropKind::Attendee)))
                .filter_map(attendee)
                .collect(),
            online_meeting_url: meeting_url(component),
            alarms: component.components.iter().filter_map(alarm).collect(),
            wire_start: times.start.clone(),
            wire_end: times.end.clone(),
            start_secs: times.start_secs,
            end_secs: times.end_secs,
        }
    }
}

/// The instance an override's `RECURRENCE-ID` names, told on the series'
/// clock.
///
/// A component with no `DTSTART` is no override to the set, and its
/// identity is read as written.
fn override_id(
    component: &IcalComponent<'_>,
    over: Option<&IcalRecurOverride>,
) -> Option<IcalRecurDateTime> {
    over.map(|over| over.id)
        .or_else(|| prop(component, IcalPropKind::RecurrenceId).and_then(civil_of))
}

/// The bytes of the texts an event copies from its component.
fn texts(event: &Event) -> usize {
    let own = [
        &event.uid,
        &event.summary,
        &event.description,
        &event.location,
        &event.status,
        &event.transparency,
        &event.busy_status,
        &event.online_meeting_url,
    ];
    let people = event.attendees.iter().map(|attendee| {
        let name = attendee.name.as_ref().map_or(0, String::len);
        let role = attendee.role.len() + attendee.cutype.len() + attendee.partstat.len();
        size_of::<EventAttendee>() + attendee.email.len() + name + role
    });
    let alarms = event.alarms.iter().map(|alarm| {
        let texts = [&alarm.action, &alarm.trigger].into_iter().flatten();
        size_of::<EventAlarm>() + texts.map(String::len).sum::<usize>()
    });
    let organizer = event.organizer.iter().map(|person| {
        let name = person.name.as_ref().map_or(0, String::len);
        person.email.len() + name
    });

    own.into_iter().flatten().map(String::len).sum::<usize>()
        + people.chain(alarms).chain(organizer).sum::<usize>()
}

/// The zone the time-zone database answers to `tzid`.
///
/// Some writers prefix the IANA name with a path of their own
/// (`/mozilla.org/20050126_1/Europe/Paris`), or a lone slash
/// (`/Europe/Paris`), so the segments are tried after the whole, empty
/// ones dropped, from the first on.
fn named_zone(tzid: &str) -> Option<TimeZone> {
    if let Ok(zone) = TimeZone::get(tzid) {
        return Some(zone);
    }

    let segments: Vec<&str> = tzid
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    (0..segments.len()).find_map(|skip| TimeZone::get(&segments[skip..].join("/")).ok())
}

/// The instant a civil time names in a zone, with the offset it shows.
///
/// A time a transition skips is read with the offset before it, and
/// shown with the one after; one it repeats is its first occurrence.
fn resolve(zone: &Zone, civil: IcalRecurDateTime) -> Option<(i64, i32)> {
    match zone {
        Zone::Utc => Some((civil.seconds(), 0)),
        Zone::Named(zone) => {
            let datetime = DateTime::new(
                i16::try_from(civil.year).ok()?,
                i8::try_from(civil.month).ok()?,
                i8::try_from(civil.day).ok()?,
                i8::try_from(civil.hour).ok()?,
                i8::try_from(civil.minute).ok()?,
                i8::try_from(civil.second.min(59)).ok()?,
                0,
            )
            .ok()?;
            let at = zone.to_ambiguous_timestamp(datetime).compatible().ok()?;
            Some((at.as_second(), zone.to_offset(at).seconds()))
        }
        Zone::Defined(zone) => {
            let local = civil.seconds();
            match zone.borrow_mut().resolve(civil) {
                IcalTzOffset::One(offset) => Some((local - i64::from(offset), offset)),
                IcalTzOffset::Gap { before, after } => Some((local - i64::from(before), after)),
                IcalTzOffset::Fold { earlier, .. } => Some((local - i64::from(earlier), earlier)),
            }
        }
    }
}

/// A zone of the time-zone database as the `VTIMEZONE` describing it
/// around `anchor`, `None` for one with no IANA name.
fn database_zone(zone: &TimeZone, anchor: i64) -> Option<IcalTz> {
    let mut calendar = IcalCst::empty("VCALENDAR");
    calendar.push_component(tzdb::vtimezone(zone.iana_name()?, anchor)?);

    calendar
        .decode()
        .components
        .iter()
        .find_map(IcalTz::of_component)
}

/// An instant at an offset, as RFC 3339 spells it, a zero offset `Z` as
/// pimalaya-cli's output contract and Himalaya spell UTC.
fn rfc3339(at: i64, offset: i32) -> Option<String> {
    let offset = Offset::from_seconds(offset).ok()?;
    let zoned = Timestamp::from_second(at)
        .ok()?
        .to_zoned_datetime(TimeZone::fixed(offset));

    let format = match offset == Offset::UTC {
        true => "%Y-%m-%dT%H:%M:%SZ",
        false => "%Y-%m-%dT%H:%M:%S%:z",
    };

    Some(zoned.strftime(format).to_string())
}

/// A civil date as ISO 8601 spells it.
fn iso_date(civil: IcalRecurDateTime) -> String {
    format!("{:04}-{:02}-{:02}", civil.year, civil.month, civil.day)
}

/// A civil time as iCalendar spells it: a date, a local time, or a UTC
/// time.
pub(crate) fn wire(civil: IcalRecurDateTime, date: bool, utc: bool) -> String {
    let day = format!("{:04}{:02}{:02}", civil.year, civil.month, civil.day);

    if date {
        return day;
    }

    format!(
        "{day}T{:02}{:02}{:02}{}",
        civil.hour,
        civil.minute,
        civil.second,
        if utc { "Z" } else { "" }
    )
}

/// The first property of a kind.
fn prop<'a>(component: &'a IcalComponent<'a>, kind: IcalPropKind) -> Option<&'a IcalProp<'a>> {
    component
        .props
        .iter()
        .find(|prop| matches!(prop.name, IcalPropName::Kind(found) if found == kind))
}

/// Whether a component carries a property of a kind.
fn has(component: &IcalComponent<'_>, kind: IcalPropKind) -> bool {
    prop(component, kind).is_some()
}

/// Whether a component recurs, or overrides an instance of a series.
fn is_recurring(component: &IcalComponent<'_>) -> bool {
    has(component, IcalPropKind::RRule)
        || has(component, IcalPropKind::RDate)
        || has(component, IcalPropKind::RecurrenceId)
}

/// The text of the first property of a kind, empty ones counting as none.
fn text(component: &IcalComponent<'_>, kind: IcalPropKind) -> Option<String> {
    prop(component, kind)
        .and_then(|prop| value_text(&prop.value))
        .filter(|text| !text.is_empty())
}

/// The text of the first property named `name`, a vendor one included.
/// The join link of an online meeting.
///
/// A conference may offer several ways in, one `CONFERENCE` each (RFC 7986
/// 5.11): the one whose `FEATURE` says `VIDEO` is the link, then a web
/// one, so a dial-in `tel:` is never taken for it. The vendors' own
/// properties come next, then any `CONFERENCE` left.
fn meeting_url(component: &IcalComponent<'_>) -> Option<String> {
    let conferences: Vec<(&IcalProp<'_>, String)> = component
        .props
        .iter()
        .filter(|prop| matches!(prop.name, IcalPropName::Kind(IcalPropKind::Conference)))
        .filter_map(|prop| {
            let text = value_text(&prop.value)?;
            (!text.is_empty()).then_some((prop, text))
        })
        .collect();

    let video = conferences.iter().find(|(prop, _)| {
        prop.params.iter().any(|param| match param {
            IcalParam::Feature(features) => features
                .iter()
                .any(|feature| feature.eq_ignore_ascii_case("VIDEO")),
            _ => false,
        })
    });
    let web = || {
        conferences.iter().find(|(_, text)| {
            let text = text.to_ascii_lowercase();
            text.starts_with("https://") || text.starts_with("http://")
        })
    };

    video
        .or_else(web)
        .map(|(_, text)| text.clone())
        .or_else(|| {
            MEETING_PROPS
                .iter()
                .find_map(|name| named_text(component, name))
        })
        .or_else(|| conferences.first().map(|(_, text)| text.clone()))
}

fn named_text(component: &IcalComponent<'_>, name: &str) -> Option<String> {
    component
        .props
        .iter()
        .find(|prop| prop.name.eq_ignore_ascii_case(name))
        .and_then(|prop| value_text(&prop.value))
        .filter(|text| !text.is_empty())
}

/// A value read as text, whatever type it decoded as.
fn value_text(value: &IcalValue<'_>) -> Option<String> {
    match value {
        IcalValue::Text(text) => Some(text.0.to_string()),
        IcalValue::Uri(uri) => Some(uri.0.to_string()),
        IcalValue::CalAddress(address) => Some(address.0.to_string()),
        IcalValue::Unknown(unknown) => Some(
            unknown
                .components
                .iter()
                .map(|values| values.join(","))
                .collect::<Vec<_>>()
                .join(";"),
        ),
        _ => None,
    }
}

/// The date-ish text of a value, verbatim.
fn date_text(prop: &IcalProp<'_>) -> Option<String> {
    match &prop.value {
        IcalValue::Date(date) => Some(date.0.to_string()),
        IcalValue::DateTime(date) => Some(date.0.to_string()),
        IcalValue::DateTimeList(dates) => dates.0.first().map(ToString::to_string),
        _ => None,
    }
}

/// The civil time a date-ish property names.
fn civil_of(prop: &IcalProp<'_>) -> Option<IcalRecurDateTime> {
    IcalRecurDateTime::parse(&date_text(prop)?).ok()
}

/// A time property, decoded.
fn stamp(component: &IcalComponent<'_>, kind: IcalPropKind) -> Option<Stamp> {
    let prop = prop(component, kind)?;
    let raw = date_text(prop)?;
    let civil = IcalRecurDateTime::parse(&raw).ok()?;

    Some(Stamp {
        civil,
        date: matches!(prop.value, IcalValue::Date(_)) || raw.len() == 8,
        utc: raw.ends_with(['Z', 'z']),
        tzid: prop.params.iter().find_map(|param| match param {
            IcalParam::TzId(tzid) => Some(tzid.to_string()),
            _ => None,
        }),
    })
}

/// The address of a calendar user, `mailto:` removed.
fn address(prop: &IcalProp<'_>) -> Option<String> {
    let value = value_text(&prop.value)?;
    let value = value.trim();
    let address = match value.get(..7) {
        Some(scheme) if scheme.eq_ignore_ascii_case("mailto:") => &value[7..],
        _ => value,
    };
    (!address.is_empty()).then(|| address.to_owned())
}

/// The `CN` of a calendar user.
fn common_name(prop: &IcalProp<'_>) -> Option<String> {
    prop.params.iter().find_map(|param| match param {
        IcalParam::Cn(name) if !name.is_empty() => Some(name.to_string()),
        _ => None,
    })
}

/// An `ORGANIZER`.
fn person(prop: &IcalProp<'_>) -> Option<EventPerson> {
    Some(EventPerson {
        email: address(prop)?,
        name: common_name(prop),
    })
}

/// An `ATTENDEE`, its participation defaulting as RFC 5545 3.2.12 says.
fn attendee(prop: &IcalProp<'_>) -> Option<EventAttendee> {
    let param = |pick: fn(&IcalParam<'_>) -> Option<String>| prop.params.iter().find_map(pick);

    Some(EventAttendee {
        email: address(prop)?,
        name: common_name(prop),
        partstat: param(|param| match param {
            IcalParam::PartStat(value) => Some(value.to_uppercase()),
            _ => None,
        })
        .unwrap_or_else(|| "NEEDS-ACTION".into()),
        role: param(|param| match param {
            IcalParam::Role(value) => Some(value.to_uppercase()),
            _ => None,
        })
        .unwrap_or_else(|| "REQ-PARTICIPANT".into()),
        rsvp: param(|param| match param {
            IcalParam::Rsvp(value) => Some(value.to_uppercase()),
            _ => None,
        })
        .is_some_and(|rsvp| rsvp == "TRUE"),
        cutype: param(|param| match param {
            IcalParam::CuType(value) => Some(value.to_uppercase()),
            _ => None,
        })
        .unwrap_or_else(|| "INDIVIDUAL".into()),
    })
}

/// A `VALARM`, `None` for any other component.
fn alarm(component: &IcalComponent<'_>) -> Option<EventAlarm> {
    if component.name != IcalComponentName::Kind(IcalComponentKind::VAlarm) {
        return None;
    }

    let trigger = prop(component, IcalPropKind::Trigger).and_then(|prop| match &prop.value {
        IcalValue::Duration(duration) => Some(duration.0.to_string()),
        IcalValue::DateTime(date) => Some(date.0.to_string()),
        value => value_text(value),
    });

    Some(EventAlarm {
        action: text(component, IcalPropKind::Action).map(|action| action.to_uppercase()),
        trigger,
    })
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use jiff::tz::TimeZone;
    use serde_json::{Value, json};

    use crate::shared::event::expand::*;

    /// An item of one calendar holding `events`, `zones` before them.
    fn item(zones: &str, events: &str) -> CalendarItem {
        CalendarItem {
            id: "7".into(),
            calendar_id: "cal".into(),
            etag: None,
            contents: format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\n{zones}{events}END:VCALENDAR\r\n"
            )
            .into_bytes(),
            stand_in: None,
        }
    }

    /// A VEVENT carrying `props`, CRLF-separated.
    fn vevent(props: &[&str]) -> String {
        let mut out = String::from("BEGIN:VEVENT\r\nDTSTAMP:20260101T000000Z\r\n");
        for prop in props {
            out.push_str(prop);
            out.push_str("\r\n");
        }
        out.push_str("END:VEVENT\r\n");
        out
    }

    /// The occurrences of the events of `item` overlapping `range`, its
    /// bytes parsing.
    fn overlapping(item: &CalendarItem, range: Option<&CalendarTimeRange>) -> Vec<Event> {
        Event::try_occurrences(item, range).unwrap()
    }

    /// A day window, both bounds inclusive.
    fn days(from: &str, to: &str) -> CalendarTimeRange {
        let day = |day: &str| NaiveDate::parse_from_str(day, "%Y-%m-%d").unwrap();
        CalendarTimeRange::from_days_in(Some(day(from)), Some(day(to)), &TimeZone::UTC)
            .unwrap()
            .unwrap()
    }

    fn starts(events: &[Event]) -> Vec<&str> {
        events
            .iter()
            .map(|event| event.start.as_deref().unwrap())
            .collect()
    }

    fn ids(events: &[Event]) -> Vec<&str> {
        events
            .iter()
            .map(|event| event.recurrence_id.as_deref().unwrap())
            .collect()
    }

    #[test]
    fn a_daily_series_stops_at_its_count() {
        let item = item(
            "",
            &vevent(&[
                "UID:daily@example.org",
                "DTSTART:20261005T090000Z",
                "DTEND:20261005T093000Z",
                "RRULE:FREQ=DAILY;COUNT=3",
                "SUMMARY:Stand-up",
            ]),
        );

        let events = overlapping(&item, Some(&days("2026-10-01", "2026-10-31")));

        assert_eq!(
            starts(&events),
            [
                "2026-10-05T09:00:00Z",
                "2026-10-06T09:00:00Z",
                "2026-10-07T09:00:00Z",
            ]
        );
        assert_eq!(
            ids(&events),
            ["20261005T090000Z", "20261006T090000Z", "20261007T090000Z"]
        );
        assert_eq!(events[2].end.as_deref(), Some("2026-10-07T09:30:00Z"));
        assert!(
            events
                .iter()
                .all(|event| event.id == "7" && event.recurring)
        );
        assert!(
            events
                .iter()
                .all(|event| event.summary.as_deref() == Some("Stand-up"))
        );
    }

    #[test]
    fn a_weekly_series_on_three_days_stops_at_its_until_and_skips_its_exdate() {
        let item = item(
            "",
            &vevent(&[
                "UID:weekly@example.org",
                "DTSTART;TZID=Europe/Paris:20260601T140000",
                "DTEND;TZID=Europe/Paris:20260601T150000",
                "RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR;UNTIL=20260612T120000Z",
                "EXDATE;TZID=Europe/Paris:20260603T140000",
            ]),
        );

        let events = overlapping(&item, Some(&days("2026-06-01", "2026-06-30")));

        assert_eq!(
            starts(&events),
            [
                "2026-06-01T14:00:00+02:00",
                "2026-06-05T14:00:00+02:00",
                "2026-06-08T14:00:00+02:00",
                "2026-06-10T14:00:00+02:00",
                "2026-06-12T14:00:00+02:00",
            ]
        );
        assert_eq!(events[0].time_zone.as_deref(), Some("Europe/Paris"));
        assert_eq!(events[0].recurrence_id.as_deref(), Some("20260601T140000"));
    }

    #[test]
    fn only_the_occurrences_overlapping_the_window_are_kept() {
        let item = item(
            "",
            &vevent(&[
                "UID:weekly@example.org",
                "DTSTART:20200106T090000Z",
                "DTEND:20200106T100000Z",
                "RRULE:FREQ=WEEKLY",
            ]),
        );

        let events = overlapping(&item, Some(&days("2026-10-05", "2026-10-11")));

        assert_eq!(starts(&events), ["2026-10-05T09:00:00Z"]);
    }

    /// CAL-12: a window walks from its own start, so a minutely series
    /// begun past the step cap before it still lists there.
    #[test]
    fn a_series_begun_long_before_the_window_lists_in_it() {
        let item = item(
            "",
            &vevent(&[
                "UID:tick@example.org",
                "DTSTART:20260101T000000Z",
                "DURATION:PT1M",
                "RRULE:FREQ=MINUTELY",
            ]),
        );

        let events = overlapping(&item, Some(&days("2026-06-01", "2026-06-01")));

        assert_eq!(events.len(), 24 * 60);
        assert_eq!(events[0].start.as_deref(), Some("2026-06-01T00:00:00Z"));
    }

    /// No occurrence to count: the walk ends with the window rather than
    /// looking for one up to the year 9999.
    #[test]
    fn a_series_removing_its_every_instance_holds_no_listing() {
        let props = [
            "UID:tick@example.org",
            "DTSTART:20260101T000000Z",
            "DURATION:PT1S",
            "RRULE:FREQ=MINUTELY",
            "EXRULE:FREQ=MINUTELY",
        ];
        let item = item("", &vevent(&props));

        let events = overlapping(&item, Some(&days("2026-06-01", "2026-06-01")));
        assert!(events.is_empty());
        assert!(occurrence(&item, "20260601T000000Z").is_none());
    }

    /// The texts each occurrence copies are paid for, so a long one listed
    /// every minute fills no memory.
    #[test]
    fn a_long_text_recurring_every_minute_lists_few_occurrences() {
        let description = format!("DESCRIPTION:{}", "x".repeat(200_000));
        let props = [
            "UID:tick@example.org",
            "DTSTART:20260601T000000Z",
            "DURATION:PT1S",
            "RRULE:FREQ=MINUTELY",
            &description,
        ];
        let item = item("", &vevent(&props));

        let events = overlapping(&item, Some(&days("2026-06-01", "2026-06-01")));
        assert!((1..1_000).contains(&events.len()), "{}", events.len());
    }

    /// A `COUNT` is walked from the series' start: one past the step cap
    /// lists nothing rather than holding the listing.
    #[test]
    fn a_series_counting_past_the_step_cap_holds_no_listing() {
        let ticks = |rule: &str| {
            let props = [
                "UID:tick@example.org",
                "DTSTART:20260101T000000Z",
                "DURATION:PT1S",
                rule,
            ];
            overlapping(
                &item("", &vevent(&props)),
                Some(&days("2026-06-01", "2026-06-01")),
            )
        };

        assert!(ticks("RRULE:FREQ=SECONDLY;COUNT=4000000000").is_empty());

        let events = ticks("RRULE:FREQ=DAILY;COUNT=200");
        assert_eq!(starts(&events), ["2026-06-01T00:00:00Z"]);
    }

    #[test]
    fn an_event_started_before_the_window_overlaps_it() {
        let item = item(
            "",
            &vevent(&[
                "UID:night@example.org",
                "DTSTART:20261004T220000Z",
                "DTEND:20261005T020000Z",
            ]),
        );

        assert_eq!(
            overlapping(&item, Some(&days("2026-10-05", "2026-10-05"))).len(),
            1
        );
        assert!(overlapping(&item, Some(&days("2026-10-06", "2026-10-06"))).is_empty());
    }

    #[test]
    fn an_override_replaces_its_instance_and_keeps_its_identity() {
        let events = [
            vevent(&[
                "UID:sync@example.org",
                "DTSTART:20261005T090000Z",
                "DTEND:20261005T100000Z",
                "RRULE:FREQ=DAILY;COUNT=3",
                "SUMMARY:Sync",
            ]),
            vevent(&[
                "UID:sync@example.org",
                "RECURRENCE-ID:20261006T090000Z",
                "DTSTART:20261006T150000Z",
                "DTEND:20261006T153000Z",
                "SUMMARY:Sync (moved)",
            ]),
        ]
        .concat();
        let item = item("", &events);

        let events = overlapping(&item, Some(&days("2026-10-01", "2026-10-31")));

        assert_eq!(events.len(), 3);
        assert_eq!(events[1].summary.as_deref(), Some("Sync (moved)"));
        assert_eq!(events[1].start.as_deref(), Some("2026-10-06T15:00:00Z"));
        assert_eq!(events[1].end.as_deref(), Some("2026-10-06T15:30:00Z"));
        assert_eq!(events[1].recurrence_id.as_deref(), Some("20261006T090000Z"));

        let read = Event::occurrence(&item, "20261006T090000Z").unwrap();
        assert_eq!(read.summary.as_deref(), Some("Sync (moved)"));
        assert!(Event::occurrence(&item, "20261009T090000Z").is_none());
    }

    /// A daily series at 14:00 in Paris, three instances, then `extra`.
    fn paris_daily(extra: &[&str]) -> String {
        let mut events = vevent(&[
            "UID:paris@example.org",
            "DTSTART;TZID=Europe/Paris:20260601T140000",
            "DTEND;TZID=Europe/Paris:20260601T150000",
            "RRULE:FREQ=DAILY;COUNT=3",
            "SUMMARY:Sync",
        ]);
        if !extra.is_empty() {
            events.push_str(&vevent(extra));
        }
        events
    }

    #[test]
    fn a_utc_exdate_drops_its_instance_of_a_zoned_series() {
        let events = paris_daily(&[]).replace(
            "SUMMARY:Sync\r\n",
            "SUMMARY:Sync\r\nEXDATE:20260602T120000Z\r\n",
        );
        let item = item("", &events);

        let events = overlapping(&item, Some(&days("2026-06-01", "2026-06-30")));

        assert_eq!(
            starts(&events),
            ["2026-06-01T14:00:00+02:00", "2026-06-03T14:00:00+02:00"]
        );
    }

    #[test]
    fn a_utc_recurrence_id_overrides_its_instance_of_a_zoned_series() {
        let item = item(
            "",
            &paris_daily(&[
                "UID:paris@example.org",
                "RECURRENCE-ID:20260602T120000Z",
                "DTSTART;TZID=Europe/Paris:20260602T160000",
                "DTEND;TZID=Europe/Paris:20260602T170000",
                "SUMMARY:Sync (moved)",
            ]),
        );

        let events = overlapping(&item, Some(&days("2026-06-01", "2026-06-30")));

        assert_eq!(
            starts(&events),
            [
                "2026-06-01T14:00:00+02:00",
                "2026-06-02T16:00:00+02:00",
                "2026-06-03T14:00:00+02:00",
            ]
        );
        assert_eq!(events[1].summary.as_deref(), Some("Sync (moved)"));
        assert_eq!(events[1].recurrence_id.as_deref(), Some("20260602T140000"));

        let read = Event::occurrence(&item, "20260602T140000").unwrap();
        assert_eq!(read.summary.as_deref(), Some("Sync (moved)"));
    }

    #[test]
    fn an_override_moved_into_the_window_from_past_it_is_listed() {
        let events = [
            vevent(&[
                "UID:late@example.org",
                "DTSTART:20261001T090000Z",
                "RRULE:FREQ=MONTHLY;COUNT=6",
            ]),
            vevent(&[
                "UID:late@example.org",
                "RECURRENCE-ID:20270301T090000Z",
                "DTSTART:20261007T090000Z",
            ]),
        ]
        .concat();

        let events = overlapping(&item("", &events), Some(&days("2026-10-05", "2026-10-10")));

        assert_eq!(ids(&events), ["20270301T090000Z"]);
        assert_eq!(starts(&events), ["2026-10-07T09:00:00Z"]);
    }

    #[test]
    fn an_all_day_series_lists_dates_with_an_exclusive_end() {
        let item = item(
            "",
            &vevent(&[
                "UID:birthday@example.org",
                "DTSTART;VALUE=DATE:20200310",
                "DTEND;VALUE=DATE:20200311",
                "RRULE:FREQ=YEARLY",
            ]),
        );

        let events = overlapping(&item, Some(&days("2026-03-10", "2026-03-10")));

        assert_eq!(events.len(), 1);
        assert!(events[0].all_day);
        assert_eq!(events[0].start.as_deref(), Some("2026-03-10"));
        assert_eq!(events[0].end.as_deref(), Some("2026-03-11"));
        assert_eq!(events[0].recurrence_id.as_deref(), Some("20260310"));
        assert_eq!(events[0].time_zone, None);
        assert!(overlapping(&item, Some(&days("2026-03-11", "2026-03-11"))).is_empty());
    }

    #[test]
    fn a_series_crossing_the_autumn_change_in_paris_keeps_its_wall_time() {
        let item = item(
            "",
            &vevent(&[
                "UID:dst@example.org",
                "DTSTART;TZID=Europe/Paris:20261019T090000",
                "DTEND;TZID=Europe/Paris:20261019T100000",
                "RRULE:FREQ=WEEKLY;COUNT=3",
            ]),
        );

        let events = overlapping(&item, Some(&days("2026-10-01", "2026-11-30")));

        assert_eq!(
            starts(&events),
            [
                "2026-10-19T09:00:00+02:00",
                "2026-10-26T09:00:00+01:00",
                "2026-11-02T09:00:00+01:00",
            ]
        );
        assert_eq!(events[1].end.as_deref(), Some("2026-10-26T10:00:00+01:00"));
    }

    #[test]
    fn a_utc_until_bounds_a_series_in_a_zone_only_the_calendar_defines() {
        let item = item(
            ROMANCE,
            &vevent(&[
                "UID:outlook@example.org",
                "DTSTART;TZID=Romance Standard Time:20261019T090000",
                "DTEND;TZID=Romance Standard Time:20261019T100000",
                "RRULE:FREQ=WEEKLY;UNTIL=20261026T080000Z",
            ]),
        );

        let events = overlapping(&item, Some(&days("2026-10-01", "2026-11-30")));

        // NOTE: 08:00 UTC is 09:00 on Oct 26, past the change to +01:00,
        // so the bound keeps that instance.
        assert_eq!(
            starts(&events),
            ["2026-10-19T09:00:00+02:00", "2026-10-26T09:00:00+01:00"]
        );
    }

    /// A zone the time-zone database does not know, as Outlook names it.
    const ROMANCE: &str = "BEGIN:VTIMEZONE\r\nTZID:Romance Standard Time\r\n\
            BEGIN:STANDARD\r\nDTSTART:16011028T030000\r\n\
            RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\r\n\
            TZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\n\
            BEGIN:DAYLIGHT\r\nDTSTART:16010325T020000\r\n\
            RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3\r\n\
            TZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nEND:DAYLIGHT\r\n\
            END:VTIMEZONE\r\n";

    #[test]
    fn a_zone_only_the_calendar_defines_resolves_through_its_vtimezone() {
        let zone = "BEGIN:VTIMEZONE\r\nTZID:Romance Standard Time\r\n\
            BEGIN:STANDARD\r\nDTSTART:16011028T030000\r\n\
            RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\r\n\
            TZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\n\
            BEGIN:DAYLIGHT\r\nDTSTART:16010325T020000\r\n\
            RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3\r\n\
            TZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nEND:DAYLIGHT\r\n\
            END:VTIMEZONE\r\n";
        let item = item(
            zone,
            &vevent(&[
                "UID:outlook@example.org",
                "DTSTART;TZID=Romance Standard Time:20261019T090000",
                "DTEND;TZID=Romance Standard Time:20261019T100000",
                "RRULE:FREQ=WEEKLY;COUNT=2",
            ]),
        );

        let events = overlapping(&item, Some(&days("2026-10-01", "2026-11-30")));

        assert_eq!(
            starts(&events),
            ["2026-10-19T09:00:00+02:00", "2026-10-26T09:00:00+01:00"]
        );
        assert_eq!(
            events[0].time_zone.as_deref(),
            Some("Romance Standard Time")
        );
    }

    #[test]
    fn a_lone_occurrence_without_its_series_lists_on_its_own() {
        let item = item(
            "",
            &vevent(&[
                "UID:one@example.org",
                "RECURRENCE-ID:20261006T090000Z",
                "DTSTART:20261006T090000Z",
                "DTEND:20261006T100000Z",
            ]),
        );

        let events = overlapping(&item, Some(&days("2026-10-06", "2026-10-06")));

        assert_eq!(ids(&events), ["20261006T090000Z"]);
        assert!(events[0].recurring);
    }

    #[test]
    fn the_json_shape_carries_people_and_the_meeting_link() {
        let item = item(
            "",
            &vevent(&[
                "UID:meet@example.org",
                "DTSTART:20261005T090000Z",
                "DURATION:PT45M",
                "SUMMARY:Planning",
                "DESCRIPTION:Agenda\\nfirst",
                "LOCATION:Room 1",
                "STATUS:confirmed",
                "TRANSP:OPAQUE",
                "X-MICROSOFT-CDO-BUSYSTATUS:TENTATIVE",
                "ORGANIZER;CN=Alice:mailto:alice@example.org",
                "ATTENDEE;CN=Bob;PARTSTAT=ACCEPTED;ROLE=REQ-PARTICIPANT;RSVP=TRUE:mailto:bob@example.org",
                "ATTENDEE:MAILTO:carol@example.org",
                "ATTENDEE;CUTYPE=ROOM;PARTSTAT=ACCEPTED:mailto:room@example.org",
                "X-GOOGLE-CONFERENCE:https://meet.example.org/abc-defg-hij",
            ]),
        );

        let events = Event::project(&item);
        let value = serde_json::to_value(&events[0]).unwrap();

        assert_eq!(
            value,
            json!({
                "id": "7",
                "calendarId": "cal",
                "etag": null,
                "uid": "meet@example.org",
                "recurrenceId": null,
                "summary": "Planning",
                "description": "Agenda\nfirst",
                "location": "Room 1",
                "start": "2026-10-05T09:00:00Z",
                "end": "2026-10-05T09:45:00Z",
                "allDay": false,
                "timeZone": "UTC",
                "zoneAssumed": false,
                "recurring": false,
                "sequence": 0,
                "status": "CONFIRMED",
                "transparency": "OPAQUE",
                "busyStatus": "TENTATIVE",
                "organizer": { "email": "alice@example.org", "name": "Alice" },
                "attendees": [
                    {
                        "email": "bob@example.org",
                        "name": "Bob",
                        "partstat": "ACCEPTED",
                        "role": "REQ-PARTICIPANT",
                        "rsvp": true,
                        "cutype": "INDIVIDUAL",
                    },
                    {
                        "email": "carol@example.org",
                        "name": null,
                        "partstat": "NEEDS-ACTION",
                        "role": "REQ-PARTICIPANT",
                        "rsvp": false,
                        "cutype": "INDIVIDUAL",
                    },
                    {
                        "email": "room@example.org",
                        "name": null,
                        "partstat": "ACCEPTED",
                        "role": "REQ-PARTICIPANT",
                        "rsvp": false,
                        "cutype": "ROOM",
                    },
                ],
                "onlineMeetingUrl": "https://meet.example.org/abc-defg-hij",
                "alarms": [],
            })
        );
    }

    /// An event carrying no `UID` nor `SUMMARY` prints both `null`, never
    /// `""`; a whole day prints its dates, the end exclusive.
    #[test]
    fn absent_text_is_null_and_a_whole_day_prints_its_dates() {
        let item = item("", &vevent(&["DTSTART;VALUE=DATE:20261005"]));

        let events = Event::project(&item);
        let value = serde_json::to_value(&events[0]).unwrap();

        assert_eq!(value["uid"], Value::Null, "{value}");
        assert_eq!(value["summary"], Value::Null, "{value}");
        assert_eq!(value["start"], "2026-10-05", "{value}");
        assert_eq!(value["end"], "2026-10-06", "{value}");
        assert_eq!(value["allDay"], true, "{value}");
    }

    #[test]
    fn the_alarms_project_in_document_order_their_triggers_as_written() {
        let item = item(
            "",
            &vevent(&[
                "UID:alarms@example.org",
                "DTSTART:20261005T090000Z",
                "SUMMARY:Planning",
                "BEGIN:VALARM",
                "ACTION:display",
                "TRIGGER:-PT15M",
                "DESCRIPTION:Planning",
                "END:VALARM",
                "BEGIN:VALARM",
                "ACTION:EMAIL",
                "TRIGGER;RELATED=END:P1D",
                "END:VALARM",
                "BEGIN:VALARM",
                "ACTION:AUDIO",
                "TRIGGER;VALUE=DATE-TIME:20261004T080000Z",
                "END:VALARM",
            ]),
        );

        let events = Event::project(&item);
        let value = serde_json::to_value(&events[0].alarms).unwrap();

        assert_eq!(
            value,
            json!([
                { "action": "DISPLAY", "trigger": "-PT15M" },
                { "action": "EMAIL", "trigger": "P1D" },
                { "action": "AUDIO", "trigger": "20261004T080000Z" },
            ])
        );
    }

    #[test]
    fn the_meeting_link_is_the_video_conference_not_the_dial_in() {
        let link = |lines: &[&str]| {
            let mut props = vec!["UID:meet@example.org", "DTSTART:20261005T090000Z"];
            props.extend_from_slice(lines);
            Event::project(&item("", &vevent(&props)))[0]
                .online_meeting_url
                .clone()
        };

        assert_eq!(
            link(&[
                "CONFERENCE;VALUE=URI;FEATURE=PHONE;LABEL=+33 1 00 00 00 00:tel:+33-1-00-00-00-00",
                "CONFERENCE;VALUE=URI;FEATURE=AUDIO,VIDEO;LABEL=meet:https://meet.example.org/a",
            ]),
            Some(String::from("https://meet.example.org/a"))
        );
        assert_eq!(
            link(&[
                "CONFERENCE;VALUE=URI:tel:+33-1-00-00-00-00",
                "CONFERENCE;VALUE=URI:https://meet.example.org/b",
            ]),
            Some(String::from("https://meet.example.org/b"))
        );
        assert_eq!(
            link(&[
                "CONFERENCE;VALUE=URI;FEATURE=PHONE:tel:+33-1-00-00-00-00",
                "X-MICROSOFT-SKYPETEAMSMEETINGURL:https://teams.example.org/l/c",
            ]),
            Some(String::from("https://teams.example.org/l/c"))
        );
        assert_eq!(
            link(&["CONFERENCE;VALUE=URI;FEATURE=PHONE:tel:+33-1-00-00-00-00"]),
            Some(String::from("tel:+33-1-00-00-00-00"))
        );
        assert_eq!(link(&[]), None);
    }

    #[test]
    fn a_series_lists_once_unexpanded_without_a_window() {
        let item = item(
            "",
            &vevent(&[
                "UID:daily@example.org",
                "DTSTART:20261005T090000Z",
                "RRULE:FREQ=DAILY",
            ]),
        );

        let events = Event::project(&item);

        assert_eq!(events.len(), 1);
        assert!(events[0].recurring);
        assert_eq!(events[0].recurrence_id, None);
    }

    #[test]
    fn a_zone_nothing_defines_is_assumed_and_one_defined_is_not() {
        let unknown = item(
            "",
            &vevent(&[
                "UID:unknown@example.org",
                "DTSTART;TZID=Nowhere Standard Time:20261019T090000",
                "DTEND;TZID=Nowhere Standard Time:20261019T100000",
            ]),
        );
        let known = item(
            "",
            &vevent(&[
                "UID:known@example.org",
                "DTSTART;TZID=/mozilla.org/20050126_1/Europe/Paris:20261019T090000",
                "DTEND:20261019T080000Z",
            ]),
        );
        let floating = item(
            "",
            &vevent(&["UID:floating@example.org", "DTSTART:20261019T090000"]),
        );

        assert!(Event::project(&unknown)[0].zone_assumed);
        assert!(!Event::project(&known)[0].zone_assumed);
        assert_eq!(
            Event::project(&known)[0].start.as_deref(),
            Some("2026-10-19T09:00:00+02:00")
        );
        assert!(!Event::project(&floating)[0].zone_assumed);
    }

    #[test]
    fn the_sequence_reads_as_a_number_and_defaults_to_zero() {
        let revised = item(
            "",
            &vevent(&[
                "UID:a@example.org",
                "DTSTART:20261019T090000Z",
                "SEQUENCE:3",
            ]),
        );
        let first = item(
            "",
            &vevent(&["UID:b@example.org", "DTSTART:20261019T090000Z"]),
        );

        assert_eq!(Event::project(&revised)[0].sequence, 3);
        assert_eq!(Event::project(&first)[0].sequence, 0);
    }

    #[test]
    fn the_method_is_the_calendar_one_uppercased() {
        let invitation = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\nMETHOD:request\r\n\
            BEGIN:VEVENT\r\nUID:x@example.org\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:20261019T090000Z\r\n\
            END:VEVENT\r\nEND:VCALENDAR\r\n";

        assert_eq!(method(invitation.as_bytes()).as_deref(), Some("REQUEST"));
        assert_eq!(
            method(&item("", &vevent(&["UID:y@example.org"])).contents),
            None
        );
        assert_eq!(method(b"not a calendar"), None);
    }

    #[test]
    fn a_tzid_with_a_leading_slash_names_its_zone() {
        let item = item(
            "",
            &vevent(&[
                "UID:slash@example.org",
                "DTSTART;TZID=/Europe/Paris:20261019T090000",
                "DTEND;TZID=Europe/Paris:20261019T100000",
            ]),
        );

        let event = &Event::project(&item)[0];

        assert_eq!(event.start.as_deref(), Some("2026-10-19T09:00:00+02:00"));
        assert_eq!(event.end.as_deref(), Some("2026-10-19T10:00:00+02:00"));
        assert!(!event.zone_assumed);
    }

    #[test]
    fn a_vtimezone_without_observances_defines_nothing() {
        let item = item(
            "BEGIN:VTIMEZONE\r\nTZID:Romance Standard Time\r\nEND:VTIMEZONE\r\n",
            &vevent(&[
                "UID:empty@example.org",
                "DTSTART;TZID=Romance Standard Time:20261019T090000",
            ]),
        );

        assert!(Event::project(&item)[0].zone_assumed);
    }
}
