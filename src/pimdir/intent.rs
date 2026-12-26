//! # Pimdir intents
//!
//! The `pimdir reply` and `pimdir cancel` commands, queueing what a
//! store cannot do by itself: a scheduling message sent by the source
//! the account syncs (pimdir STORAGE Annex B.2).
//!
//! Neither touches the item: the performer sends the message, and the
//! change it makes on the server (the account's new `PARTSTAT`, the
//! removal of a cancelled event) comes back with the next sync.

use std::fmt;

use anyhow::{Error, Result, anyhow, bail};
use clap::{Parser, ValueEnum};
use ical::{
    component::{IcalComponentKind, IcalComponentName},
    tree::cst::IcalCst,
};
use io_pimdir::{
    capability::{
        CALENDAR_CANCEL, CALENDAR_CANCEL_OCCURRENCE, CALENDAR_REPLY, CALENDAR_REPLY_OCCURRENCE,
    },
    client::{
        PimdirError,
        pim::{PimdirItemDomain, PimdirPimError},
        reader::PimdirItem,
    },
    codec::PimdirActionHandle,
    intent::{self, PimdirIntentItem, PimdirInvitation},
};
use log::warn;
use pimalaya_cli::{error::CodedError, printer::Printer, sanitize};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    error::code::ErrorCode,
    pimdir::{
        client::PimdirClient,
        error::{failure, refusal},
    },
    shared::{event::Event, item::CalendarItem},
};

/// The answer to an invitation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum PimdirPartstat {
    /// Attend (`ACCEPTED`).
    Accept,
    /// Maybe attend (`TENTATIVE`).
    Tentative,
    /// Do not attend (`DECLINED`).
    Decline,
}

impl PimdirPartstat {
    /// The `PARTSTAT` the intent carries.
    pub fn as_partstat(self) -> &'static str {
        match self {
            Self::Accept => "ACCEPTED",
            Self::Tentative => "TENTATIVE",
            Self::Decline => "DECLINED",
        }
    }
}

/// Reply to an invitation, sent by the next sync.
///
/// Queues a `calendar-reply` intent for the event: the source the
/// account syncs sends the reply to the organizer, with the comment, and
/// the account's new participation status comes back with the sync after.
/// The event itself is left untouched until then.
///
/// When several sources of the account can send it, pass `--source`.
///
/// JSON output: `{"row", "handle", "id", "calendarId", "recurrenceId",
/// "partstat", "comment", "source"}`, `row` being the queue row, `handle`
/// the row under the store's identity, and `id` the event.
#[derive(Debug, Parser)]
pub struct PimdirReplyCommand {
    /// Calendar holding the event; falls back to `calendar.default`.
    #[arg(short = 'k', long = "calendar", value_name = "CALENDAR-ID")]
    pub calendar: Option<String>,

    /// Identifier of the event, as `event list` shows it.
    #[arg(value_name = "EVENT-ID")]
    pub event_id: String,

    /// Limit it to one occurrence of a series, by the `recurrenceId` an
    /// expanded `event list` shows (`YYYYMMDD`, `YYYYMMDDTHHMMSS` or with
    /// a `Z`, as the series' `DTSTART` is written).
    #[arg(long, short = 'r', value_name = "RECURRENCE-ID")]
    pub recurrence_id: Option<String>,

    /// The answer.
    #[arg(value_name = "ANSWER", value_enum)]
    pub answer: PimdirPartstat,

    /// A note for the organizer, sent with the reply.
    #[arg(long, short = 'm', value_name = "TEXT")]
    pub comment: Option<String>,

    /// The source to send it, among several able to.
    #[arg(long, value_name = "SOURCE")]
    pub source: Option<String>,
}

impl PimdirReplyCommand {
    pub fn execute(self, printer: &mut impl Printer, client: PimdirClient) -> Result<()> {
        let calendar_id = client.calendar_id(self.calendar)?;
        let partstat = self.answer.as_partstat();

        let queued = client.reply(
            &calendar_id,
            &self.event_id,
            partstat,
            self.recurrence_id.as_deref(),
            self.comment.as_deref(),
            self.source.as_deref(),
        )?;

        printer.out(PimdirIntentOutput::new(
            queued,
            calendar_id,
            self.event_id,
            self.recurrence_id,
            Some(partstat),
            self.comment,
        ))
    }
}

/// Cancel an event you organise, notifying its attendees on the next sync.
///
/// Queues a `calendar-cancel` intent for the event: the source the
/// account syncs cancels it and notifies the attendees, with the comment,
/// and the removal comes back with the sync after. An event inviting
/// nobody has nobody to notify, so `event delete` removes it instead.
///
/// When several sources of the account can send it, pass `--source`.
///
/// JSON output: `{"row", "handle", "id", "calendarId", "recurrenceId",
/// "partstat", "comment", "source"}`, `partstat` being `null`.
#[derive(Debug, Parser)]
pub struct PimdirCancelCommand {
    /// Calendar holding the event; falls back to `calendar.default`.
    #[arg(short = 'k', long = "calendar", value_name = "CALENDAR-ID")]
    pub calendar: Option<String>,

    /// Identifier of the event, as `event list` shows it.
    #[arg(value_name = "EVENT-ID")]
    pub event_id: String,

    /// Limit it to one occurrence of a series, by the `recurrenceId` an
    /// expanded `event list` shows (`YYYYMMDD`, `YYYYMMDDTHHMMSS` or with
    /// a `Z`, as the series' `DTSTART` is written).
    #[arg(long, short = 'r', value_name = "RECURRENCE-ID")]
    pub recurrence_id: Option<String>,

    /// A note for the attendees, sent with the cancellation.
    #[arg(long, short = 'm', value_name = "TEXT")]
    pub comment: Option<String>,

    /// The source to send it, among several able to.
    #[arg(long, value_name = "SOURCE")]
    pub source: Option<String>,
}

impl PimdirCancelCommand {
    pub fn execute(self, printer: &mut impl Printer, client: PimdirClient) -> Result<()> {
        let calendar_id = client.calendar_id(self.calendar)?;

        let queued = client.cancel(
            &calendar_id,
            &self.event_id,
            self.recurrence_id.as_deref(),
            self.comment.as_deref(),
            self.source.as_deref(),
        )?;

        printer.out(PimdirIntentOutput::new(
            queued,
            calendar_id,
            self.event_id,
            self.recurrence_id,
            None,
            self.comment,
        ))
    }
}

/// An intent queued, as `pimdir reply` and `pimdir cancel` report it.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PimdirIntentOutput {
    /// The queue row the intent was appended as, as `pimdir queue list`
    /// prints it.
    pub row: i64,
    /// The row's handle, its id under the store's identity (pimdir STORAGE
    /// §4.5): `pimdir queue show` and `pimdir queue cancel` take it, and
    /// refuse it once the store is a restored copy.
    pub handle: String,
    /// The event the intent addresses, as `event list` prints it.
    pub id: String,
    /// The calendar holding the event.
    pub calendar_id: String,
    /// The occurrence it is limited to, `null` for the whole series.
    pub recurrence_id: Option<String>,
    /// The `PARTSTAT` a reply carries, `null` for a cancellation.
    pub partstat: Option<String>,
    /// The comment sent with it.
    pub comment: Option<String>,
    /// The source named to perform it.
    pub source: String,
}

impl PimdirIntentOutput {
    fn new(
        queued: PimdirQueued,
        calendar_id: String,
        event_id: String,
        recurrence_id: Option<String>,
        partstat: Option<&str>,
        comment: Option<String>,
    ) -> Self {
        Self {
            row: queued.handle.id,
            handle: queued.handle.to_string(),
            id: event_id,
            calendar_id,
            recurrence_id,
            partstat: partstat.map(ToOwned::to_owned),
            comment,
            source: queued.source,
        }
    }
}

impl fmt::Display for PimdirIntentOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let id = sanitize::text(&self.id);

        match &self.partstat {
            Some(partstat) => write!(f, "Reply {partstat} to event `{id}`")?,
            None => write!(f, "Cancellation of event `{id}`")?,
        }
        writeln!(
            f,
            " queued as row {} (handle {}); the next sync sends it",
            self.row, self.handle
        )
    }
}

impl PimdirClient<'_> {
    /// Queues the account's reply to an invitation, the `calendar-reply`
    /// intent (pimdir STORAGE Annex B.2): the performer sends it to the
    /// organizer with `comment`, and the new `PARTSTAT` arrives with the
    /// next sync.
    ///
    /// `recurrence_id` limits it to one occurrence of a series, spelled
    /// as the item's `RECURRENCE-ID` would be (the series' `DTSTART`
    /// form), and needs a performer declaring `calendar.reply.occurrence`.
    /// `source` picks the performer for this action alone, among several
    /// able to. Returns the queue row and the performer named in it.
    pub fn reply(
        self,
        calendar_id: &str,
        item_id: &str,
        partstat: &str,
        recurrence_id: Option<&str>,
        comment: Option<&str>,
        source: Option<&str>,
    ) -> Result<PimdirQueued> {
        self.known_collection(calendar_id)?;

        let partstat = intent::PimdirPartstat::parse(partstat)
            .ok_or_else(|| anyhow!("Invalid PARTSTAT `{partstat}` for a reply"))?;

        let stored = self.item(calendar_id, item_id)?;
        if let Some(contents) = self.body(calendar_id, &stored)? {
            if !names(&contents, "ORGANIZER") {
                return Err(invitation_missing(format!(
                    "Event `{item_id}` names no ORGANIZER, so it is not an invitation \
                     and there is nobody to reply to"
                )));
            }
            // NOTE: the account answers as one of the attendees, and an
            // event naming none is its own, or nobody's invitation.
            if !names(&contents, "ATTENDEE") {
                return Err(invitation_missing(format!(
                    "Event `{item_id}` names no ATTENDEE, so nobody is invited to it \
                     and there is no answer to give"
                )));
            }
            check_occurrence(calendar_id, &stored, &contents, recurrence_id)?;
        }

        self.intent(calendar_id, CALENDAR_REPLY, source, |source| {
            PimdirInvitation {
                source,
                item: PimdirIntentItem::Seq(stored.seq),
                partstat: Some(partstat),
                comment: comment.map(ToOwned::to_owned),
                recurrence_id: recurrence_id.map(ToOwned::to_owned),
            }
        })
    }

    /// Queues the cancellation of an event the account organises, the
    /// `calendar-cancel` intent (pimdir STORAGE Annex B.2): the performer
    /// notifies the attendees with `comment`, and the removal arrives
    /// with the next sync.
    ///
    /// `recurrence_id` limits it to one occurrence, as for
    /// [`reply`](Self::reply), and needs `calendar.cancel.occurrence`. An
    /// event inviting nobody has nobody to notify: `event delete` removes
    /// it.
    pub fn cancel(
        self,
        calendar_id: &str,
        item_id: &str,
        recurrence_id: Option<&str>,
        comment: Option<&str>,
        source: Option<&str>,
    ) -> Result<PimdirQueued> {
        self.known_collection(calendar_id)?;

        let stored = self.item(calendar_id, item_id)?;
        if let Some(contents) = self.body(calendar_id, &stored)? {
            if !names(&contents, "ATTENDEE") {
                return Err(invitation_missing(format!(
                    "Event `{item_id}` names no ATTENDEE, so there is nobody to notify; \
                     remove it with `event delete` instead"
                )));
            }
            check_occurrence(calendar_id, &stored, &contents, recurrence_id)?;
        }

        self.intent(calendar_id, CALENDAR_CANCEL, source, |source| {
            PimdirInvitation {
                source,
                item: PimdirIntentItem::Seq(stored.seq),
                partstat: None,
                comment: comment.map(ToOwned::to_owned),
                recurrence_id: recurrence_id.map(ToOwned::to_owned),
            }
        })
    }

    /// Appends an invitation intent, anchored on its collection (pimdir
    /// STORAGE §15.6), naming its performer.
    ///
    /// `invitation` builds the payload around the performer, which every
    /// intent names (Annex B.2): `source` when the user chose one, else
    /// the candidate the store resolves. A store whose sources declare
    /// nothing predates capabilities and resolves none, so the performer
    /// there is `source`, else the one source syncing the calendar.
    fn intent(
        self,
        calendar_id: &str,
        capability: &str,
        source: Option<&str>,
        invitation: impl FnOnce(String) -> PimdirInvitation,
    ) -> Result<PimdirQueued> {
        let mut producer = self.producer()?;

        let syncing = producer.capabilities(calendar_id).map_err(|err| {
            refusal(
                err,
                format_args!("Read the capabilities of `{calendar_id}`"),
            )
        })?;
        let declared = syncing.iter().any(|source| source.declared.is_some());

        let performer = match (declared, source) {
            (false, Some(chosen)) => {
                if !syncing.iter().any(|source| source.source == chosen) {
                    let sources: Vec<&str> = syncing
                        .iter()
                        .map(|source| source.source.as_str())
                        .collect();
                    return Err(CodedError::new(
                        ErrorCode::NoPerformer,
                        format!(
                            "Source `{chosen}` does not sync calendar `{calendar_id}`, so it \
                             cannot perform {capability} there; choose one of: {}",
                            sources.join(", ")
                        ),
                    )
                    .into());
                }
                chosen.to_owned()
            }
            (false, None) => match syncing.as_slice() {
                [only] => only.source.clone(),
                [] => {
                    return Err(CodedError::new(
                        ErrorCode::NoPerformer,
                        format!(
                            "No source syncs calendar `{calendar_id}` to perform \
                             {capability}: name one with --source"
                        ),
                    )
                    .into());
                }
                several => {
                    let sources: Vec<&str> = several
                        .iter()
                        .map(|source| source.source.as_str())
                        .collect();
                    return Err(CodedError::new(
                        ErrorCode::AmbiguousPerformer,
                        format!(
                            "Several sources sync calendar `{calendar_id}` ({}): choose the \
                             one to perform {capability} with --source",
                            sources.join(", "),
                        ),
                    )
                    .into());
                }
            },
            (true, chosen) => match producer.performer(calendar_id, capability, chosen) {
                Ok(source) => source,
                Err(PimdirError::Ambiguous { candidates, .. }) => {
                    return Err(CodedError::new(
                        ErrorCode::AmbiguousPerformer,
                        format!(
                            "Several sources can perform {capability} for this account \
                             ({}): choose one with --source",
                            candidates.join(", "),
                        ),
                    )
                    .into());
                }
                Err(err) => {
                    return Err(refusal(err, format!("Find who performs {capability}")));
                }
            },
        };

        let invitation = invitation(performer);
        let PimdirIntentItem::Seq(seq) = invitation.item else {
            bail!("An invitation intent of calendula names a stored item");
        };

        let action = invitation
            .to_action()
            .map_err(|err| refusal(err.into(), format!("Queue {capability}")))?;

        let refuse = |err: PimdirError| match err {
            PimdirError::Unsupported(refusal)
                if refusal.capability == CALENDAR_REPLY_OCCURRENCE
                    || refusal.capability == CALENDAR_CANCEL_OCCURRENCE =>
            {
                let who = match declared {
                    false => "no source of this store declares it".to_owned(),
                    true => format!("source {} does not support it", refusal.source),
                };
                Error::from(CodedError::new(
                    ErrorCode::OccurrenceUnsupported,
                    format!(
                        "{OCCURRENCE_UNSUPPORTED}: {capability} needs {}, and {who}; omit \
                         --recurrence-id to act on the whole series",
                        refusal.capability,
                    ),
                ))
            }
            err => refusal(err, format!("Queue {capability}")),
        };

        let enqueued = producer
            .enqueue(calendar_id, &action, None)
            .map_err(refuse)?;

        for partial in &enqueued.partial {
            warn!("{partial}");
        }

        Ok(PimdirQueued {
            handle: enqueued.handle,
            seq,
            source: invitation.source,
        })
    }

    /// An item's local body, `None` when the sync has not fetched it.
    ///
    /// An item naming an object whose blob is absent, or fails its name,
    /// fails `body-pending`: not hydrated (pimdir GUIDE §14), and an intent
    /// checked against no body would pass unchecked.
    fn body(&self, calendar_id: &str, stored: &PimdirItem) -> Result<Option<Vec<u8>>> {
        let Some(hash) = &stored.object else {
            return Ok(None);
        };

        match self.session.blobs.get(hash)? {
            Some(contents) => Ok(Some(contents)),
            None => Err(failure(PimdirPimError::ItemPending {
                domain: PimdirItemDomain::Calendar,
                id: stored.seq.to_string(),
                collection: calendar_id.to_owned(),
            })),
        }
    }
}

/// How the refusal of a reply or a cancel naming one occurrence starts
/// when its performer cannot act on one alone, a prefix callers may match
/// on.
pub const OCCURRENCE_UNSUPPORTED: &str = "Occurrence not supported";

/// Fails unless `contents` holds the occurrence `recurrence_id` names,
/// spelled exactly as an expanded listing reports its `recurrenceId`.
///
/// The spelling is the payload's (pimdir STORAGE Annex B.2): the
/// series' `DTSTART` form, which a performer matches verbatim, so a
/// value naming the right instant in another form is refused too.
fn check_occurrence(
    calendar_id: &str,
    stored: &PimdirItem,
    contents: &[u8],
    recurrence_id: Option<&str>,
) -> Result<()> {
    let Some(recurrence_id) = recurrence_id else {
        return Ok(());
    };

    let item = CalendarItem {
        id: stored.seq.to_string(),
        calendar_id: calendar_id.to_owned(),
        etag: None,
        contents: contents.to_vec(),
        stand_in: None,
    };

    match Event::occurrence(&item, recurrence_id) {
        Some(event) if event.recurrence_id.as_deref() == Some(recurrence_id) => Ok(()),
        Some(event) => bail!(
            "Event `{}` spells that occurrence `{}`, not `{recurrence_id}`",
            stored.seq,
            event.recurrence_id.unwrap_or_default(),
        ),
        None => bail!("Event `{}` has no occurrence `{recurrence_id}`", stored.seq),
    }
}

/// What queueing an intent wrote.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PimdirQueued {
    /// The queue row's handle, its id under the store's identity (pimdir
    /// STORAGE §4.5), which `pimdir queue show` and `cancel` take.
    pub handle: PimdirActionHandle,
    /// The public id of the item the intent addresses.
    pub seq: i64,
    /// The source named to perform it.
    pub source: String,
}

/// A refusal under `invitation-missing`: the event a reply or a cancel
/// names invites nobody it could address.
fn invitation_missing(message: String) -> Error {
    CodedError::new(ErrorCode::InvitationMissing, message).into()
}

/// Whether a VEVENT of `contents` carries the property `name`.
///
/// A body that does not parse answers yes: refusing an intent is the
/// owner's call when the producer cannot read what it addresses.
fn names(contents: &[u8], name: &str) -> bool {
    let Ok(cst) = IcalCst::parse(contents) else {
        return true;
    };
    let ical = cst.decode();

    ical.components
        .iter()
        .filter(|component| {
            matches!(
                component.name,
                IcalComponentName::Kind(IcalComponentKind::VEvent)
            )
        })
        .any(|component| {
            component
                .props
                .iter()
                .any(|prop| prop.name.eq_ignore_ascii_case(name))
        })
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        ops::Deref,
        path::{Path, PathBuf},
    };

    use io_pim_backends::Backend as Binding;
    use io_pimdir::{
        capability,
        change::PimdirWriteOp,
        client::{
            PimdirSourceStore, PimdirStore,
            pim::{CALENDAR_KIND, PimdirPimSession},
        },
        codec::{PimdirAction, PimdirActionHandle, PimdirStoreIdentity},
        collection::{PimdirCheckpoint, PimdirCollectionId, PimdirScope},
        intent::PimdirPartstat as Partstat,
    };
    use pimalaya_cli::error::code_of;
    use serde_json::{Value, json};
    use tempfile::{TempDir, tempdir};

    use crate::{
        backend::Backend,
        client::Client,
        config::{AccountConfig, Config, PimdirConfig},
        pimdir::intent::*,
        session::LoadedAccount,
        shared::item::{CalendarItemPage, CalendarItemQuery},
    };

    /// A temporary directory holding a pimdir store this process owns for as
    /// long as the directory lives.
    ///
    /// A store opened again after its last handle dropped takes its owner lock
    /// anew, and a child another test spawns holds the dropped lock until it
    /// executes, so that open finds the store owned. The handle held here keeps
    /// the lock in this process: every later open shares it.
    struct StoreDir {
        _owner: PimdirStore,
        dir: TempDir,
    }

    impl Deref for StoreDir {
        type Target = TempDir;

        fn deref(&self) -> &TempDir {
            &self.dir
        }
    }

    /// A fresh [`StoreDir`], its store created.
    fn store_dir() -> StoreDir {
        let dir = tempdir().unwrap();
        let owner = PimdirStore::open(dir.path()).unwrap();

        StoreDir { _owner: owner, dir }
    }

    /// The store at `root` as the sync engine of the `caldav` source owns it.
    fn owner(root: &Path) -> PimdirSourceStore {
        let store = PimdirStore::open(root).unwrap();
        store.for_source("caldav").unwrap()
    }

    /// Creates the calendar `id` in the store at `root`, under `account` when
    /// given, and records the `caldav` source as syncing it, as a complete sync
    /// round does.
    fn synced(root: &Path, account: Option<&str>, id: &str) {
        let open = || {
            let store = PimdirStore::open(root).unwrap();
            match account {
                Some(account) => store.for_account(account),
                None => store,
            }
        };

        open().ensure_collection(id, CALENDAR_KIND).unwrap();
        let mut owner = open().for_source("caldav").unwrap();
        let round = vec![
            PimdirWriteOp::OpenRound {
                collection: PimdirCollectionId(id.into()),
                scope: PimdirScope::unbounded(),
                band: false,
            },
            PimdirWriteOp::CloseRound {
                collection: PimdirCollectionId(id.into()),
                coverage: PimdirScope::unbounded(),
                checkpoint: Some(PimdirCheckpoint(b"0".to_vec())),
            },
        ];
        owner.write(round).unwrap();
    }

    /// An account over a pimdir store, its session open.
    struct Opened {
        /// The client of its unified commands.
        client: Client,
        /// The store as the raw commands read it, opened apart: a failed
        /// capability drops the session it ran on.
        session: PimdirPimSession,
    }

    impl Opened {
        /// Opens the store at `root`, reading `account`.
        fn new(root: &Path, account: Option<&str>) -> Result<Self> {
            let config = AccountConfig {
                pimdir: Some(PimdirConfig {
                    root: root.to_path_buf(),
                    account: account.map(String::from),
                }),
                ..Default::default()
            };
            let loaded = LoadedAccount::new(Config::default(), String::from("a"), config);
            let mut client = Client::unified(&loaded, Backend::Auto)?;
            client.open(Backend::Pimdir)?;

            let Some(Binding::Pimdir(endpoint)) = client.backends.pim.get("pimdir") else {
                unreachable!("no pimdir backend");
            };
            let session = PimdirPimSession::open(&endpoint.config).unwrap();

            Ok(Self { client, session })
        }

        /// The view the raw commands run on.
        fn raw(&self) -> PimdirClient<'_> {
            PimdirClient {
                session: &self.session,
                name: &self.client.name,
                account: &self.client.account,
            }
        }

        /// How many actions wait in the queue of `calendar`.
        fn pending(&self, calendar: &str) -> usize {
            let producer = self.raw().producer().unwrap();
            producer.pending_actions(calendar).unwrap().len()
        }

        fn list_items(
            &mut self,
            calendar: &str,
            query: CalendarItemQuery<'_>,
        ) -> Result<CalendarItemPage> {
            self.client.list_items(calendar, None, None, query)
        }

        fn create_item(&mut self, calendar: &str, contents: Vec<u8>) -> Result<String> {
            self.client.create_item(calendar, &contents, None)
        }
    }

    /// An invitation the account received, with its organizer.
    const INVITATION: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\n\
        BEGIN:VEVENT\r\nUID:invite@example.org\r\nDTSTAMP:20261001T080000Z\r\n\
        DTSTART:20261005T090000Z\r\nDTEND:20261005T100000Z\r\nSUMMARY:Review\r\n\
        ORGANIZER;CN=Alice:mailto:alice@example.org\r\n\
        ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:bob@example.org\r\n\
        END:VEVENT\r\nEND:VCALENDAR\r\n";

    /// An event inviting nobody.
    const ALONE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\n\
        BEGIN:VEVENT\r\nUID:alone@example.org\r\nDTSTAMP:20261001T080000Z\r\n\
        DTSTART:20261005T090000Z\r\nSUMMARY:Focus\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    /// A weekly invitation, organised by someone else, inviting the
    /// account.
    const WEEKLY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\n\
        BEGIN:VEVENT\r\nUID:weekly-invite@example.org\r\nDTSTAMP:20261001T080000Z\r\n\
        DTSTART:20261005T090000Z\r\nDTEND:20261005T100000Z\r\nRRULE:FREQ=WEEKLY\r\n\
        SUMMARY:Weekly\r\nORGANIZER;CN=Alice:mailto:alice@example.org\r\n\
        ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:bob@example.org\r\n\
        END:VEVENT\r\nEND:VCALENDAR\r\n";

    /// A store holding one calendar, `cal`, synced by `caldav` and
    /// carrying `bodies` as items a sync applied, and the account over it
    /// with their public ids.
    fn store(bodies: &[&str]) -> (StoreDir, Opened, Vec<String>) {
        let dir = store_dir();
        synced(dir.path(), None, "cal");

        let mut backend = Opened::new(dir.path(), None).unwrap();
        for body in bodies {
            backend
                .create_item("cal", body.as_bytes().to_vec())
                .unwrap();
        }
        owner(dir.path()).drain().unwrap();

        let listed = backend.list_items("cal", CalendarItemQuery::default());
        let ids = listed.unwrap().items.into_iter().map(|item| item.id);
        let ids = ids.collect();

        (dir, backend, ids)
    }

    /// Declares every calendar capability for `caldav`, but `lacking`.
    fn declare(dir: &TempDir, lacking: &[&str]) {
        let mut owner = owner(dir.path());
        let declaration: Vec<_> = capability::CALENDAR
            .iter()
            .map(|name| capability::PimdirCapability {
                collection: None,
                name: name.to_string(),
                support: match lacking.contains(name) {
                    true => capability::PimdirSupport::None,
                    false => capability::PimdirSupport::Full,
                },
                detail: None,
            })
            .collect();
        owner.declare("caldav", &declaration).unwrap();
    }

    /// Every file of the store's blob tree, a write's temporary one
    /// included.
    fn blob_files(dir: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut dirs = vec![dir.join("objects")];

        while let Some(dir) = dirs.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };

            for entry in entries {
                let path = entry.unwrap().path();
                match path.is_dir() {
                    true => dirs.push(path),
                    false => files.push(path),
                }
            }
        }

        files.sort();
        files
    }

    const STORE_ID: &str = "e2646df031cd876334410c4df14ebd86";

    /// The queue row prints as `row` beside its `handle`, the event as
    /// `id` beside its `calendarId`, as every other queue and event output
    /// names them.
    #[test]
    fn a_queued_reply_prints_its_row_and_the_event_id() {
        let queued = PimdirQueued {
            handle: PimdirActionHandle {
                id: 12,
                store: Some(PimdirStoreIdentity {
                    store_id: STORE_ID.into(),
                    incarnation: 1,
                }),
            },
            seq: 7,
            source: "caldav".into(),
        };
        let output = PimdirIntentOutput::new(
            queued,
            "personal".into(),
            "7".into(),
            None,
            Some("ACCEPTED"),
            None,
        );

        assert_eq!(
            serde_json::to_value(&output).unwrap(),
            json!({
                "row": 12,
                "handle": format!("{STORE_ID}.1.12"),
                "id": "7",
                "calendarId": "personal",
                "recurrenceId": null,
                "partstat": "ACCEPTED",
                "comment": null,
                "source": "caldav",
            })
        );
        assert_eq!(
            output.to_string(),
            format!(
                "Reply ACCEPTED to event `7` queued as row 12 (handle {STORE_ID}.1.12); the \
                 next sync sends it\n"
            )
        );
    }

    /// The pending queue rows of `cal` as `(kind, payload)`.
    fn queued(backend: &Opened) -> Vec<(String, Value)> {
        let producer = backend.raw().producer().unwrap();
        producer
            .pending_actions("cal")
            .unwrap()
            .into_iter()
            .map(|pending| match pending.action {
                PimdirAction::Unknown { kind, payload, .. } => {
                    (kind, serde_json::from_str(&payload).unwrap())
                }
                action => panic!("expected an intent, got {action:?}"),
            })
            .collect()
    }

    #[test]
    fn a_reply_queues_one_calendar_reply_row_with_the_spec_payload() {
        let (_dir, backend, ids) = store(&[INVITATION]);

        let queued_row = backend
            .raw()
            .reply(
                "cal",
                &ids[0],
                "ACCEPTED",
                None,
                Some("See you there"),
                None,
            )
            .unwrap();

        let rows = queued(&backend);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "calendar-reply");
        assert_eq!(
            rows[0].1,
            json!({
                "v": 1,
                "source": "caldav",
                "seq": queued_row.seq,
                "partstat": "ACCEPTED",
                "comment": "See you there",
            })
        );
        assert_eq!(queued_row.seq.to_string(), ids[0]);
        assert_eq!(queued_row.source, "caldav");
    }

    #[test]
    fn a_reply_without_comment_carries_no_comment_and_a_chosen_source() {
        let (_dir, backend, ids) = store(&[INVITATION]);

        backend
            .raw()
            .reply("cal", &ids[0], "DECLINED", None, None, Some("caldav"))
            .unwrap();

        let rows = queued(&backend);
        assert_eq!(
            rows[0].1,
            json!({
                "v": 1,
                "seq": ids[0].parse::<i64>().unwrap(),
                "partstat": "DECLINED",
                "source": "caldav",
            })
        );
    }

    /// CAL-17: in a store whose sources declare nothing, a `--source`
    /// syncing nothing of the calendar is refused, a row naming it being
    /// one the sync engine would skip for ever.
    #[test]
    fn a_chosen_source_syncing_nothing_of_the_calendar_is_refused() {
        let (_dir, backend, ids) = store(&[INVITATION]);

        let reply = backend
            .raw()
            .reply("cal", &ids[0], "ACCEPTED", None, None, Some("bogus"))
            .unwrap_err();
        let cancel = backend
            .raw()
            .cancel("cal", &ids[0], None, None, Some("bogus"))
            .unwrap_err();

        for err in [reply, cancel] {
            assert_eq!(code_of(&err), Some(ErrorCode::NoPerformer), "{err:#}");
            assert!(err.to_string().contains("choose one of: caldav"), "{err:#}");
        }
        assert!(queued(&backend).is_empty());
    }

    #[test]
    fn a_cancel_queues_one_calendar_cancel_row() {
        let (_dir, backend, ids) = store(&[INVITATION]);

        backend
            .raw()
            .cancel("cal", &ids[0], None, Some("Moved to next week"), None)
            .unwrap();

        let rows = queued(&backend);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "calendar-cancel");
        assert_eq!(
            rows[0].1,
            json!({
                "v": 1,
                "source": "caldav",
                "seq": ids[0].parse::<i64>().unwrap(),
                "comment": "Moved to next week",
            })
        );
    }

    #[test]
    fn an_event_with_nobody_to_answer_or_notify_queues_nothing() {
        let (_dir, backend, ids) = store(&[ALONE]);

        let reply = backend
            .raw()
            .reply("cal", &ids[0], "ACCEPTED", None, None, None);
        let reply = reply.unwrap_err();
        assert!(reply.to_string().contains("ORGANIZER"), "{reply}");
        assert_eq!(code_of(&reply), Some(ErrorCode::InvitationMissing));

        let cancel = backend.raw().cancel("cal", &ids[0], None, None, None);
        let cancel = cancel.unwrap_err();
        assert!(cancel.to_string().contains("event delete"), "{cancel}");
        assert_eq!(code_of(&cancel), Some(ErrorCode::InvitationMissing));

        assert!(queued(&backend).is_empty());
    }

    /// An event naming its organizer and no attendee, as Graph writes the
    /// account's own, invites nobody to answer as: a reply is refused
    /// before it is queued, never parked by the server after a sync.
    #[test]
    fn a_reply_to_an_event_inviting_nobody_queues_nothing() {
        let own = ALONE.replace(
            "SUMMARY:Focus\r\n",
            "SUMMARY:Focus\r\nORGANIZER:mailto:me@example.org\r\n",
        );
        let (_dir, backend, ids) = store(&[&own]);

        let reply = backend
            .raw()
            .reply("cal", &ids[0], "ACCEPTED", None, None, None);
        let reply = reply.unwrap_err();
        assert!(reply.to_string().contains("names no ATTENDEE"), "{reply}");
        assert_eq!(code_of(&reply), Some(ErrorCode::InvitationMissing));

        assert!(queued(&backend).is_empty());
    }

    #[test]
    fn an_unknown_event_or_calendar_queues_nothing() {
        let (_dir, backend, _) = store(&[INVITATION]);

        assert!(
            backend
                .raw()
                .reply("cal", "999", "ACCEPTED", None, None, None)
                .is_err()
        );
        assert!(
            backend
                .raw()
                .reply("nope", "1", "ACCEPTED", None, None, None)
                .is_err()
        );
        assert!(queued(&backend).is_empty());
    }

    /// Every intent names its performer (pimdir STORAGE Annex B.2): in a
    /// store whose sources declare nothing, a calendar several sources
    /// sync has no performer until the user names one, and nothing is
    /// queued meanwhile.
    #[test]
    fn an_undeclared_calendar_several_sources_sync_needs_a_source() {
        let (dir, backend, ids) = store(&[INVITATION]);
        let mut owner = PimdirStore::open(dir.path())
            .unwrap()
            .for_source("google")
            .unwrap();
        owner
            .write(vec![PimdirWriteOp::SetCheckpoint {
                collection: PimdirCollectionId("cal".into()),
                checkpoint: PimdirCheckpoint(b"1".to_vec()),
            }])
            .unwrap();
        drop(owner);

        let reply = backend
            .raw()
            .reply("cal", &ids[0], "ACCEPTED", None, None, None);
        let cancel = backend.raw().cancel("cal", &ids[0], None, None, None);
        for err in [reply.unwrap_err(), cancel.unwrap_err()] {
            let err = err.to_string();
            assert!(err.contains("caldav, google"), "{err}");
            assert!(err.contains("--source"), "{err}");
        }
        assert!(queued(&backend).is_empty());

        let chosen = backend
            .raw()
            .reply("cal", &ids[0], "ACCEPTED", None, None, Some("google"))
            .unwrap();
        assert_eq!(chosen.source, "google");
        assert_eq!(queued(&backend)[0].1["source"], "google");
    }

    /// What a reply and a cancel queue reads back under the payload's own
    /// schema (pimdir STORAGE Annex B.2), which a performer reads strictly:
    /// a named performer, the item by its `seq` alone, a `partstat` of the
    /// three on a reply and none on a cancel.
    #[test]
    fn a_queued_reply_and_cancel_read_back_under_their_schema() {
        let (_dir, backend, ids) = store(&[INVITATION]);
        let seq: i64 = ids[0].parse().unwrap();

        for (partstat, expected) in [
            ("ACCEPTED", Partstat::Accepted),
            ("TENTATIVE", Partstat::Tentative),
            ("DECLINED", Partstat::Declined),
        ] {
            backend
                .raw()
                .reply("cal", &ids[0], partstat, None, Some("Noted"), None)
                .unwrap();
            let (kind, payload) = queued(&backend).pop().unwrap();
            let read = PimdirInvitation::from_payload(&kind, &payload.to_string()).unwrap();
            assert_eq!(read.source, "caldav");
            assert_eq!(read.item, PimdirIntentItem::Seq(seq));
            assert_eq!(read.partstat, Some(expected));
        }

        backend
            .raw()
            .cancel("cal", &ids[0], None, None, None)
            .unwrap();
        let (kind, payload) = queued(&backend).pop().unwrap();
        assert_eq!(payload.get("partstat"), None);
        let read = PimdirInvitation::from_payload(&kind, &payload.to_string()).unwrap();
        assert_eq!((read.source.as_str(), read.partstat), ("caldav", None));
    }

    /// A participation outside the three a reply sends is refused before
    /// anything is queued, as the payload's schema refuses it.
    #[test]
    fn a_reply_outside_the_three_participations_queues_nothing() {
        let (_dir, backend, ids) = store(&[INVITATION]);

        for partstat in ["NEEDS-ACTION", "DELEGATED", "accepted", ""] {
            let err = backend
                .raw()
                .reply("cal", &ids[0], partstat, None, None, None)
                .unwrap_err()
                .to_string();
            assert!(err.contains("PARTSTAT"), "{err}");
        }
        assert!(queued(&backend).is_empty());
    }

    #[test]
    fn a_declared_store_names_its_single_performer() {
        let (dir, backend, ids) = store(&[INVITATION]);

        let mut owner = owner(dir.path());
        let declaration: Vec<_> = capability::CALENDAR
            .iter()
            .map(|name| capability::PimdirCapability {
                collection: None,
                name: name.to_string(),
                support: capability::PimdirSupport::Full,
                detail: None,
            })
            .collect();
        owner.declare("caldav", &declaration).unwrap();
        drop(owner);

        let queued_row = backend
            .raw()
            .reply("cal", &ids[0], "TENTATIVE", None, None, None)
            .unwrap();

        assert_eq!(queued_row.source, "caldav");
        assert_eq!(queued(&backend)[0].1["source"], "caldav");
    }

    #[test]
    fn a_declared_store_refuses_a_source_lacking_the_capability() {
        let (dir, backend, ids) = store(&[INVITATION]);

        let mut owner = owner(dir.path());
        let declaration: Vec<_> = capability::CALENDAR
            .iter()
            .map(|name| capability::PimdirCapability {
                collection: None,
                name: name.to_string(),
                support: match *name == CALENDAR_CANCEL {
                    true => capability::PimdirSupport::None,
                    false => capability::PimdirSupport::Full,
                },
                detail: None,
            })
            .collect();
        owner.declare("caldav", &declaration).unwrap();
        drop(owner);

        assert!(
            backend
                .raw()
                .cancel("cal", &ids[0], None, None, None)
                .is_err()
        );
        assert!(queued(&backend).is_empty());
    }

    #[test]
    fn a_reply_and_a_cancel_name_one_occurrence() {
        let (dir, backend, ids) = store(&[WEEKLY]);
        declare(&dir, &[]);

        let reply = backend
            .raw()
            .reply(
                "cal",
                &ids[0],
                "ACCEPTED",
                Some("20261012T090000Z"),
                None,
                None,
            )
            .unwrap();
        backend
            .raw()
            .cancel("cal", &ids[0], Some("20261019T090000Z"), None, None)
            .unwrap();

        let rows = queued(&backend);
        assert_eq!(
            rows[0].1,
            json!({
                "v": 1,
                "seq": reply.seq,
                "source": "caldav",
                "partstat": "ACCEPTED",
                "recurrence_id": "20261012T090000Z",
            })
        );
        assert_eq!(rows[1].0, "calendar-cancel");
        assert_eq!(rows[1].1["recurrence_id"], "20261019T090000Z");
    }

    #[test]
    fn an_occurrence_the_series_lacks_or_misspells_queues_nothing() {
        let (dir, backend, ids) = store(&[WEEKLY]);
        declare(&dir, &[]);

        let missing = backend.raw().reply(
            "cal",
            &ids[0],
            "ACCEPTED",
            Some("20261013T090000Z"),
            None,
            None,
        );
        assert!(missing.unwrap_err().to_string().contains("no occurrence"));

        let misspelled = backend
            .raw()
            .cancel("cal", &ids[0], Some("20261012"), None, None);
        assert!(misspelled.is_err());

        assert!(queued(&backend).is_empty());
    }

    #[test]
    fn a_performer_unable_to_act_on_one_occurrence_is_named() {
        let (dir, backend, ids) = store(&[WEEKLY]);
        declare(
            &dir,
            &[CALENDAR_REPLY_OCCURRENCE, CALENDAR_CANCEL_OCCURRENCE],
        );

        let err = backend
            .raw()
            .reply(
                "cal",
                &ids[0],
                "ACCEPTED",
                Some("20261012T090000Z"),
                None,
                None,
            )
            .unwrap_err()
            .to_string();
        assert!(err.starts_with(OCCURRENCE_UNSUPPORTED), "{err}");
        assert!(err.contains("calendar.reply.occurrence"), "{err}");
        assert!(err.contains("caldav"), "{err}");

        // NOTE: the whole series stays answerable.
        backend
            .raw()
            .reply("cal", &ids[0], "ACCEPTED", None, None, None)
            .unwrap();
        assert_eq!(queued(&backend).len(), 1);
    }

    #[test]
    fn an_undeclared_store_refuses_one_occurrence() {
        let (_dir, backend, ids) = store(&[WEEKLY]);

        let err = backend
            .raw()
            .cancel("cal", &ids[0], Some("20261012T090000Z"), None, None)
            .unwrap_err()
            .to_string();
        assert!(err.starts_with(OCCURRENCE_UNSUPPORTED), "{err}");
        assert!(queued(&backend).is_empty());
    }

    /// A reply or a cancel reads the event's body to check it is an
    /// invitation and holds the occurrence named: a body the store lists
    /// but no longer has fails them `body-pending`, as its read, rather
    /// than letting them through unchecked.
    #[test]
    fn a_reply_or_a_cancel_over_a_missing_body_queues_nothing() {
        let (dir, backend, ids) = store(&[INVITATION]);
        for blob in blob_files(dir.path()) {
            fs::remove_file(blob).unwrap();
        }

        let replied = backend
            .raw()
            .reply("cal", &ids[0], "ACCEPTED", None, None, None)
            .unwrap_err();
        let cancelled = backend
            .raw()
            .cancel("cal", &ids[0], None, None, None)
            .unwrap_err();

        for err in [replied, cancelled] {
            assert_eq!(code_of(&err), Some(ErrorCode::BodyPending), "{err:#}");
        }
        assert_eq!(backend.pending("cal"), 0);
    }
}
