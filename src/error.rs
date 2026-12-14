//! # Error codes
//!
//! A stable, machine-readable name for the failures a caller is expected
//! to act on, printed as `code` beside the message under `--json`.
//!
//! The message stays for humans and may be reworded at any time; the
//! code is the contract. A failure with no code prints as before, with
//! no `code` field. The mechanism (`CodedError`, `code_of`, the report)
//! lives in `pimalaya_cli::error`; only the vocabulary is calendula's.
//!
//! A server's refusal takes a code of the vocabulary Himalaya shares,
//! `permission-denied`, `quota-exceeded` and `rate-limited`, read from the
//! typed error of the protocol that answered it by that protocol's
//! `refusal_code` reader, and an account pimalaya-config could not take
//! one of the `account-*` codes, read from its `AccountError`: [`code`]
//! walks the chain through them, and pimalaya-cli's `with_code` hands the
//! code to the failure object, which reads coded errors alone.

use std::fmt::Display;

use anyhow::Error;
use pimalaya_cli::error::{self, CodedError, PartialOutcome, code_of, with_code};
use pimalaya_config::toml::AccountError;
use schemars::JsonSchema;
use serde::Serialize;

use crate::backend;

#[cfg(feature = "caldav")]
use crate::caldav::client;

#[cfg(feature = "jmap")]
use crate::jmap;

#[cfg(feature = "gcal")]
use crate::gcal;

#[cfg(feature = "msgraph")]
use crate::msgraph;

#[cfg(feature = "vdir")]
use crate::vdir;

/// The stable codes, each serialised in kebab-case.
///
/// Declared in every build, whatever the backends compiled in, so the
/// `calendula-error` schema a caller reads does not change with them: a
/// build raises only the codes of its backends.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    /// No account of the configuration has the name `-a` gives, `default`
    /// included: the caller names one the configuration holds, or omits
    /// `-a` to take the account marked default.
    AccountMissing,
    /// No `-a` names an account and none is marked `default = true`: the
    /// caller names one or marks one.
    AccountDefaultMissing,
    /// No `-a` names an account and several are marked `default = true`,
    /// the configuration layers merged: the caller unmarks all but one.
    AccountDefaultSeveral,
    /// The account's backend is one this build leaves out, its block
    /// loaded unread: the caller rebuilds with its cargo feature, or picks
    /// another backend of the account with `--backend`.
    BackendNotBuilt,
    /// The backend the account resolves to does not serve a capability
    /// the command reaches, refused before connecting: the caller picks
    /// another backend or leaves the option out.
    CapabilityMissing,
    /// A command would read its input off stdin, or run a composer, inside
    /// a session, which reads its commands there: the caller passes the
    /// input as text.
    StdinTaken,
    /// The event a command names is not in the calendar, or holds no
    /// VEVENT, as is the resource a protocol command names: the failure of
    /// a command reading or writing that one resource, or an `errors`
    /// entry.
    EventNotFound,
    /// The calendar a command names does not exist: nothing was read or
    /// written.
    CalendarNotFound,
    /// A create names a calendar that already exists: a vdir directory of
    /// that name, a CalDAV collection at that URL, a Graph calendar of that
    /// name. Nothing was written. Also a `vdir rename` whose new id the
    /// home holds, nothing moved.
    CalendarDuplicate,
    /// A command naming no calendar found no `calendar.default` either:
    /// the caller names one with `-k` or sets the key. Nothing was read.
    CalendarDefaultMissing,
    /// The backend answered for an item calendula could not read: an
    /// `errors` entry, or the failure of a command reading that one item.
    EventUnreadable,
    /// The source given is neither a readable file nor iCalendar contents,
    /// or the server refused the item written as no iCalendar it takes (a
    /// CalDAV `valid-calendar-data`, `supported-calendar-data`,
    /// `valid-calendar-object-resource` or `supported-calendar-component`
    /// precondition, a refusal naming the iCalendar, a 400 answering a
    /// Google or Graph event write, a JMAP `invalidProperties`): nothing
    /// was written, and the caller fixes the item rather than its rights.
    EventInvalid,
    /// The server refused the request to the account: an HTTP 403 that
    /// is no rate limit and, on CalDAV, names no precondition but
    /// `need-privileges` (RFC 3744 §7.1.1).
    PermissionDenied,
    /// The write would exceed the account's quota: an HTTP 507, a CalDAV
    /// `quota-not-exceeded` (RFC 4331 §6), Graph's `ErrorQuotaExceeded`.
    QuotaExceeded,
    /// The server throttled the request: an HTTP 429, or a Google rate
    /// limit or quota. calendula retries nothing, so this is the first
    /// one met.
    RateLimited,
    /// The item is listed but its body is not local yet: a sync will
    /// bring it, so the caller waits rather than reports a loss.
    BodyPending,
    /// A write named, by `--if-match`, a version the item no longer has
    /// (an HTTP 412, Graph's `changeKey` read before the write, a pimdir
    /// version that moved): the caller reads it again rather than
    /// overwrites a change.
    PreconditionFailed,
    /// A reply or a cancel named one occurrence, which its performer
    /// cannot act on alone: the caller acts on the whole series or not
    /// at all.
    OccurrenceUnsupported,
    /// A reply or a cancel named an event that invites nobody it could
    /// address: a reply one naming no `ORGANIZER` to answer or no
    /// `ATTENDEE` to answer as, a cancel one naming no `ATTENDEE` to
    /// notify. Nothing was queued.
    InvitationMissing,
    /// A create names a `UID` its calendar already holds (a CalDAV
    /// `no-uid-conflict`, RFC 4791 §5.3.2) or, on pimdir, has queued: the
    /// caller updates that item rather than creates it again.
    ItemDuplicate,
    /// The pimdir store has no schema yet: its sync engine creates it.
    StoreUncreated,
    /// The pimdir store is of a format version this calendula does not
    /// open, never migrated: an earlier sync engine's store, any draft's,
    /// is drained by that engine then set aside, a later one whose floors
    /// are above this calendula's needs a later calendula.
    StoreVersion,
    /// The pimdir database is not a pimdir store, another program having
    /// written it: the caller points calendula at the store its sync
    /// engine fills.
    StoreForeign,
    /// The pimdir store's two version stamps disagree.
    StoreCorrupt,
    /// The pimdir store holds no schema yet and the verb creates none: its
    /// sync engine creates it.
    StoreNotCurrent,
    /// The pimdir store names its bodies by a hash this calendula does not
    /// know: the caller upgrades calendula.
    StoreHashAlgo,
    /// The pimdir store's sync state was written by another version of
    /// its sync engine.
    SyncVersion,
    /// The pimdir store holds several accounts of calendars and
    /// `pimdir.account` names none: nothing was read.
    StoreAccountAmbiguous,
    /// The pimdir store holds no collection of the account
    /// `pimdir.account` names: nothing was read.
    StoreAccountUnknown,
    /// Another process holds the pimdir store: the caller retries.
    StoreBusy,
    /// A sync owns the pimdir store: the caller retries once it ends.
    StoreOwned,
    /// A producer is staging a body in the pimdir store: the caller
    /// retries.
    StoreStaging,
    /// A pimdir store verb is between two of its chunks: the caller
    /// retries.
    StoreInFlight,
    /// A path of the pimdir store is a link or another user can reach it:
    /// the caller restricts it, a store being its user's alone.
    StoreExposed,
    /// The pimdir store is not the one that answered a queue row's handle,
    /// a copy restored since: nothing was done with the row.
    StoreReset,
    /// The pimdir store was bound to an empty source id, which no row may
    /// hold: nothing was done.
    SourceEmpty,
    /// The lock file of the pimdir store was removed or replaced under a
    /// write: nothing was queued, and the caller retries.
    LockReplaced,
    /// A flag set holds a flag the pimdir store cannot: refused before
    /// anything is queued.
    FlagInvalid,
    /// A queue action's payload is one its schema refuses: refused before
    /// anything is queued.
    ActionMalformed,
    /// The pimdir conflict holds a body nobody has read: the caller
    /// fetches it first.
    ConflictUnread,
    /// A source of the pimdir store does not support the write: nothing
    /// was queued.
    Unsupported,
    /// No source of the pimdir store can perform the intent: nothing was
    /// queued.
    NoPerformer,
    /// Several sources of the pimdir store can perform the intent and none
    /// is chosen: nothing was queued.
    AmbiguousPerformer,
    /// The pimdir store has no search index yet: its sync engine builds
    /// it.
    IndexMissing,
    /// The pimdir search index was built otherwise or from another store:
    /// its sync engine rebuilds it.
    IndexOutdated,
    /// The pimdir search index is of another version or shape: its sync
    /// engine rebuilds one of an earlier version, any draft's, and leaves
    /// any other.
    IndexVersion,
    /// The zone the pimdir search index reads floating times in, or the one
    /// a search reads days in, is not one of the IANA time zone database.
    IndexZoneUnknown,
    /// The SQLite calendula links lacks what the pimdir search index
    /// needs (FTS5, 3.43 or later).
    IndexFts5Missing,
    /// The pimdir search query is malformed or names an unknown field or
    /// value: nothing was searched.
    QueryRefused,
    /// The pimdir search index could not answer an accepted query, an
    /// implementation fault.
    QueryUnanswerable,
    /// No pimdir queue row of the account has the id given: nothing was
    /// read or cancelled.
    RowNotFound,
    /// The command asks to confirm, and no terminal can answer: pass
    /// `--yes`. Nothing was done.
    ConfirmationRequired,
    /// The page token is not one the command printed: nothing was listed.
    PageTokenInvalid,
    /// Inside an MCP server started without `--allow-send`, a write would
    /// touch an item naming an attendee, whom the server or a sync may
    /// notify: nothing was written.
    SendingClosed,
}

/// The error of one item a command could not list or act on.
pub type ItemError = error::ItemError<ErrorCode>;

/// The `errors` entry of the item `id` a listing could not read: coded by
/// the refusal `err` carries, else `event-unreadable`.
pub fn unreadable(id: Option<&str>, err: Error) -> ItemError {
    let mut entry = ItemError::new(id, &with_code(err, code));
    entry.code.get_or_insert(ErrorCode::EventUnreadable);
    entry
}

/// The end of a command that printed its result with `errors`: a partial
/// outcome, exit 3, when one is listed.
pub fn partial_when(errors: &[ItemError]) -> Result<(), Error> {
    match errors.is_empty() {
        true => Ok(()),
        false => Err(PartialOutcome::default().into()),
    }
}

/// A refusal under `event-not-found`: the event a command names is not in
/// the calendar.
#[cfg_attr(
    not(any(feature = "jmap", feature = "gcal", feature = "pimdir")),
    allow(dead_code)
)]
pub fn event_not_found(message: impl Into<String>) -> Error {
    CodedError::new(ErrorCode::EventNotFound, message.into()).into()
}

/// `err` read as the event `event_id` missing from `calendar_id`, when
/// coded `event-not-found`: ``Event `<id>` not found in calendar
/// `<calendar>` ``, then how an event is named, a UID being no id (see
/// [`missing`]).
pub fn event_missing(err: Error, event_id: &str, calendar_id: &str) -> Error {
    missing(err, || {
        format!(
            "Event `{event_id}` not found in calendar `{calendar_id}`; an event is \
             named by the id `event list` shows, `event read --uid <UID>` reading it \
             by its iCalendar UID"
        )
    })
}

/// `err`, a read of the item `item_id` of `calendar_id` failing, under
/// that read, unless coded `event-not-found`: the not-found sentence then
/// names it, the backend's answer its one source.
#[cfg_attr(
    not(any(
        feature = "caldav",
        feature = "jmap",
        feature = "gcal",
        feature = "msgraph",
        feature = "vdir"
    )),
    allow(dead_code)
)]
pub fn read_failed(err: impl Into<Error>, item_id: &str, calendar_id: &str) -> Error {
    let err = err.into();

    if code(&err) == Some(ErrorCode::EventNotFound) {
        return err;
    }

    err.context(format!(
        "Read item `{item_id}` from calendar `{calendar_id}`"
    ))
}

/// `err` under the not-found `sentence`, when coded `event-not-found`, one
/// sentence whatever the backend: its code kept, the backend's own words
/// under it as its sources. Any other failure is returned as it is.
fn missing(err: Error, sentence: impl FnOnce() -> String) -> Error {
    if code(&err) != Some(ErrorCode::EventNotFound) {
        return err;
    }

    let sentence = sentence();

    // NOTE: the pimdir backend words its miss so already.
    let worded = err.to_string();
    match worded == sentence || worded.starts_with(INVALID_ITEM_ID) {
        true => err,
        false => err.context(sentence),
    }
}

/// How the refusal of an id no item can have starts, as cardamum words it.
const INVALID_ITEM_ID: &str = "Invalid item id";

/// A refusal under `event-not-found` of `item_id`, which no item of the
/// backend can have: it reads its own sentence, not the not-found one.
#[cfg_attr(not(feature = "pimdir"), allow(dead_code))]
pub fn invalid_item_id(item_id: &str, expected: &str) -> Error {
    let message = format!("{INVALID_ITEM_ID} `{item_id}` (expected {expected})");
    CodedError::new(ErrorCode::EventNotFound, message).into()
}

/// A refusal under `calendar-not-found`: the calendar a command names does
/// not exist.
#[cfg_attr(
    not(any(
        feature = "caldav",
        feature = "jmap",
        feature = "pimdir",
        feature = "vdir"
    )),
    allow(dead_code)
)]
pub fn calendar_not_found(message: impl Into<String>) -> Error {
    CodedError::new(ErrorCode::CalendarNotFound, message.into()).into()
}

/// The family sentence of a create naming the calendar `name` that exists
/// already.
#[cfg_attr(
    not(any(
        feature = "caldav",
        feature = "msgraph",
        feature = "vdir",
        feature = "pimdir"
    )),
    allow(dead_code)
)]
fn calendar_exists(name: &str) -> String {
    format!("Cannot create calendar `{name}`: it exists already")
}

/// A refusal under `calendar-duplicate`: a create names the calendar
/// `name` that the store holds already.
#[cfg_attr(not(any(feature = "vdir", feature = "pimdir")), allow(dead_code))]
pub fn calendar_duplicate(name: &str) -> Error {
    CodedError::new(ErrorCode::CalendarDuplicate, calendar_exists(name)).into()
}

/// The failure of a create naming the calendar `name` the server answered
/// exists already, under `calendar-duplicate`, `cause` what it answered
/// kept in `sources`.
#[cfg_attr(not(any(feature = "caldav", feature = "msgraph")), allow(dead_code))]
pub fn existing_calendar(name: &str, cause: impl Into<Error>) -> Error {
    with_code(cause.into(), |_| Some(ErrorCode::CalendarDuplicate)).context(calendar_exists(name))
}

/// The refusal of a page token the command did not print, under
/// `page-token-invalid`.
pub fn page_token_invalid(token: &str) -> Error {
    let message = format!("Invalid page token {token}");
    CodedError::new(ErrorCode::PageTokenInvalid, message).into()
}

/// A refusal under `calendar-default-missing`: a command naming no calendar
/// found no `calendar.default` either.
pub fn calendar_default_missing() -> Error {
    let message = "No default calendar found, name one with `-k <CALENDAR-ID>` or set \
                   `calendar.default`";
    CodedError::new(ErrorCode::CalendarDefaultMissing, message).into()
}

/// A refusal under `backend-not-built`: the account's `backend` block
/// loaded unread, this build leaving that backend out, naming the first of
/// the account's `built` backends, which `--backend` reaches instead.
pub fn backend_not_built(backend: &str, built: &[&str]) -> Error {
    let mut message = backend::not_built(backend);

    if let Some(other) = built.first() {
        message.push_str(&format!(
            "; this account's {other} backend is built (`--backend {other}`)"
        ));
    }

    CodedError::new(ErrorCode::BackendNotBuilt, message).into()
}

/// A failure an item request met, carrying `code` while keeping the text
/// of `err`, which a protocol reader cannot code alone: it does not know
/// which request a refusal answered.
#[cfg_attr(
    not(any(
        feature = "caldav",
        feature = "gcal",
        feature = "msgraph",
        feature = "vdir"
    )),
    allow(dead_code)
)]
pub fn recoded(code: ErrorCode, err: impl Display) -> Error {
    CodedError::new(code, err.to_string()).into()
}

/// The code of `err`: the one a coded error in its chain carries, else
/// the one of the account pimalaya-config could not take, else the server
/// refusal's under it.
pub fn code(err: &Error) -> Option<ErrorCode> {
    code_of(err)
        .or_else(|| account_code(err))
        .or_else(|| refusal_code(err))
}

/// The code of the [`AccountError`] in `err`'s chain: the account `-a`
/// names, or the one marked default, pimalaya-config could not take.
fn account_code(err: &Error) -> Option<ErrorCode> {
    let err = err
        .chain()
        .find_map(|cause| cause.downcast_ref::<AccountError>())?;

    Some(match err {
        AccountError::Missing { .. } => ErrorCode::AccountMissing,
        AccountError::NoDefault => ErrorCode::AccountDefaultMissing,
        AccountError::SeveralDefaults(_) => ErrorCode::AccountDefaultSeveral,
    })
}

/// A reader of one protocol's typed errors, coding the refusals it knows.
type Refusal = fn(&(dyn std::error::Error + 'static)) -> Option<ErrorCode>;

/// The code of the server refusal `err`'s chain carries, read from the
/// typed error of the protocol that answered it: the first cause a
/// protocol codes.
fn refusal_code(err: &Error) -> Option<ErrorCode> {
    let refusals: &[Refusal] = &[
        #[cfg(feature = "caldav")]
        client::refusal_code,
        #[cfg(feature = "jmap")]
        jmap::error::refusal_code,
        #[cfg(feature = "gcal")]
        gcal::client::refusal_code,
        #[cfg(feature = "msgraph")]
        msgraph::backend::refusal_code,
        #[cfg(feature = "vdir")]
        vdir::client::refusal_code,
    ];

    err.chain()
        .find_map(|cause| refusals.iter().find_map(|refusal| refusal(cause)))
}
