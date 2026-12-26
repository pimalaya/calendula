//! # Pimdir queue
//!
//! The `pimdir queue` commands, over the writes and intents staged in the
//! store's queue for its owner to apply or perform, as Himalaya's: list
//! the rows staged in the account's calendars, show where one stands,
//! cancel one.

pub mod cancel;
pub mod list;
pub mod show;

use anyhow::{Error, Result, anyhow};
use clap::Subcommand;
use io_pimdir::{
    client::{
        PimdirError, PimdirStore,
        producer::{PimdirActionStatus, PimdirPendingAction},
    },
    codec::{
        PimdirAction, PimdirActionHandle, PimdirPayloadOutcome, PimdirStoreIdentity,
        action_from_payload, payload_outcome,
    },
    intent::{PimdirIntentItem, PimdirInvitation},
    object::PimdirHash,
    summary::{PimdirSummary, calendar::derive},
};
use pimalaya_cli::{error::CodedError, printer::Printer};

use crate::{
    error::{code::ErrorCode, item::ItemError},
    pimdir::{
        client::PimdirClient,
        error::{failure, refusal},
        queue::{
            cancel::PimdirQueueCancelCommand,
            list::{PimdirQueueListCommand, PimdirQueueRow},
            show::PimdirQueueShowCommand,
        },
    },
};

/// Read and retract the writes staged in the store's queue.
///
/// A pimdir store is a replica its sync engine owns, so a write, a reply
/// or a cancellation is appended to the store's queue and applied or sent
/// on the engine's next run. A staged update or deletion shows in the
/// ordinary listing straight away; a staged creation has no id until the
/// engine applies it, and an intent no item at all, which is what these
/// commands are for.
#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub enum PimdirQueueCommand {
    #[command(alias = "ls")]
    List(PimdirQueueListCommand),
    Show(PimdirQueueShowCommand),
    Cancel(PimdirQueueCancelCommand),
}

impl PimdirQueueCommand {
    pub fn execute(self, printer: &mut impl Printer, client: PimdirClient) -> Result<()> {
        match self {
            Self::List(cmd) => cmd.execute(printer, client),
            Self::Show(cmd) => cmd.execute(printer, client),
            Self::Cancel(cmd) => cmd.execute(printer, client),
        }
    }
}

impl PimdirClient<'_> {
    /// The store's identity, its id and incarnation (pimdir STORAGE §4.5),
    /// which a listed row's handle names.
    pub fn store_identity(&self) -> Result<PimdirStoreIdentity> {
        self.session.store_identity().map_err(failure)
    }

    /// The handle `given` names under this store: as given when it names a
    /// store, a bare id named under this store's identity, as `pimdir queue
    /// list` prints its handle.
    pub fn named(&self, given: &PimdirActionHandle) -> Result<PimdirActionHandle> {
        if given.store.is_some() {
            return Ok(given.clone());
        }

        Ok(PimdirActionHandle {
            id: given.id,
            store: Some(self.store_identity()?),
        })
    }

    /// The calendars a queue listing reads: `calendar` alone, refused
    /// `calendar-not-found` unless the account holds it, else every one of
    /// the account's.
    fn queue_calendars(&self, calendar: Option<&str>) -> Result<Vec<String>> {
        match calendar {
            Some(id) => {
                self.known_collection(id)?;
                Ok(vec![id.to_owned()])
            }
            None => Ok(self
                .calendar_collections()?
                .into_iter()
                .map(|collection| collection.id)
                .collect()),
        }
    }

    /// The pending rows of every kind in `calendar`, or in every calendar
    /// of the account, in append order, and an item error coded
    /// `action-malformed` for each row whose payload does not decode,
    /// listed beside the others with its error until the store's owner
    /// parks it (pimdir STORAGE §15.4).
    pub fn pending_rows(
        &self,
        calendar: Option<&str>,
    ) -> Result<(Vec<PimdirQueueRow>, Vec<ItemError>)> {
        let identity = self.store_identity()?;
        let mut rows = Vec::new();
        let mut errors = Vec::new();

        for collection in self.queue_calendars(calendar)? {
            let pending = match self.session.reader.pending_actions(&collection) {
                Ok(pending) => pending,
                Err(err @ PimdirError::Action(_)) => {
                    let context = format!("Decode the pimdir queue of calendar `{collection}`");
                    errors.push(ItemError::new(None, &refusal(err, context)));
                    continue;
                }
                Err(err) => return Err(refusal(err, "Read the pimdir queue")),
            };

            for queued in pending {
                let row = self.pending_row(&identity, queued);

                if let Some(error) = &row.error {
                    let context = format!(
                        "Decode pimdir queue row {} of calendar `{}`",
                        row.row, row.collection
                    );
                    let err =
                        Error::new(CodedError::new(ErrorCode::ActionMalformed, error.clone()))
                            .context(context);
                    errors.push(ItemError::new(Some(&row.row.to_string()), &err));
                }

                rows.push(row);
            }
        }

        rows.sort_by_key(|row| row.row);
        Ok((rows, errors))
    }

    /// The queue row `handle` names, pending or parked in `collection`, as
    /// `pimdir queue list` prints it, refused `row-not-found` when the
    /// queue holds it no more.
    pub fn listed_row(
        &self,
        handle: &PimdirActionHandle,
        collection: &str,
    ) -> Result<PimdirQueueRow> {
        let parked = self.parked_rows(Some(collection))?;

        if let Some(row) = parked.into_iter().find(|row| row.row == handle.id) {
            return Ok(row);
        }

        let identity = self.store_identity()?;
        let pending = self
            .session
            .reader
            .pending_actions(collection)
            .map_err(|err| refusal(err, format!("Read queue row {handle}")))?;

        match pending.into_iter().find(|queued| queued.id == handle.id) {
            Some(queued) => Ok(self.pending_row(&identity, queued)),
            None => Err(row_not_found(handle)),
        }
    }

    /// The listed row of the pending action `queued`.
    fn pending_row(
        &self,
        identity: &PimdirStoreIdentity,
        queued: PimdirPendingAction,
    ) -> PimdirQueueRow {
        let addressed = self.addressed(&queued.collection, &queued.action);

        PimdirQueueRow {
            row: queued.id,
            handle: handle(identity, queued.id),
            kind: queued.action.kind().to_owned(),
            collection: queued.collection,
            link_id: addressed.link_id,
            item_id: addressed.item_id,
            producer: queued.producer,
            queued_at: queued.created_at,
            attempts: u64::try_from(queued.attempts).unwrap_or_default(),
            unconfirmed: false,
            error: malformed(&queued.action),
            summary: addressed.summary,
        }
    }

    /// The summary of the event `seq` of `collection`, `None` when the
    /// store holds no such event or it has none.
    pub fn summary(&self, collection: &str, seq: i64) -> Option<String> {
        let item = self.item(collection, &seq.to_string()).ok()?;
        title(item.summary?)
    }

    /// The rows the store's owner parked in `calendar`, or in every
    /// calendar of the account, in append order.
    pub fn parked_rows(&self, calendar: Option<&str>) -> Result<Vec<PimdirQueueRow>> {
        let calendars = self.queue_calendars(calendar)?;
        let identity = self.store_identity()?;

        Ok(self
            .session
            .reader
            .parked_actions()
            .map_err(|err| refusal(err, "Read the pimdir queue"))?
            .into_iter()
            .filter(|parked| calendars.contains(&parked.collection))
            .map(|parked| {
                // NOTE: a payload the store parked for not decoding
                // addresses nothing calendula can name.
                let addressed = action_from_payload(&parked.action, &parked.payload)
                    .map(|action| self.addressed(&parked.collection, &action))
                    .unwrap_or_default();

                PimdirQueueRow {
                    row: parked.id,
                    handle: handle(&identity, parked.id),
                    unconfirmed: parked.unconfirmed().is_some(),
                    kind: parked.action,
                    collection: parked.collection,
                    link_id: addressed.link_id,
                    item_id: addressed.item_id,
                    producer: parked.producer,
                    queued_at: parked.created_at,
                    attempts: u64::try_from(parked.attempts).unwrap_or_default(),
                    error: Some(parked.error),
                    summary: addressed.summary,
                }
            })
            .collect())
    }

    /// What a row of `collection` holding `action` addresses: the item it
    /// creates by its link id, the stored item it acts on by its id, and
    /// the summary of the body it pins, else of the item it addresses.
    fn addressed(&self, collection: &str, action: &PimdirAction) -> Addressed {
        let pinned = |hash: &PimdirHash| {
            let body = self.session.blobs.get(hash).ok().flatten()?;
            title(derive(&body).summary?)
        };

        let stored = |seq: i64| {
            let id = seq.to_string();
            let item = self.item(collection, &id).ok();
            let summary = item.and_then(|item| title(item.summary?));

            Addressed {
                item_id: Some(id),
                summary,
                ..Default::default()
            }
        };

        match action {
            PimdirAction::Add {
                link_id, object, ..
            } => Addressed {
                link_id: link_id.as_ref().map(|id| id.0.clone()),
                summary: object.as_ref().and_then(pinned),
                ..Default::default()
            },
            PimdirAction::Update { seq, object, .. } => {
                let addressed = stored(*seq);

                Addressed {
                    summary: pinned(object).or(addressed.summary),
                    ..addressed
                }
            }
            PimdirAction::SetFlags { seq, .. }
            | PimdirAction::SetProperty { seq, .. }
            | PimdirAction::Remove { seq, .. }
            | PimdirAction::Move { seq, .. }
            | PimdirAction::Copy { seq, .. } => stored(*seq),
            PimdirAction::SetPerformer { .. } => Addressed::default(),
            PimdirAction::Unknown { kind, payload, .. } => {
                match PimdirInvitation::from_payload(kind, payload).map(|it| it.item) {
                    Ok(PimdirIntentItem::Seq(seq)) => stored(seq),
                    Ok(PimdirIntentItem::Link(link_id)) => Addressed {
                        link_id: Some(link_id.0),
                        ..Default::default()
                    },
                    Err(_) => Addressed::default(),
                }
            }
        }
    }

    /// Where the queue row `handle` names stands, `Unknown` for a row of a
    /// calendar another account holds, `Reset` for a handle another store,
    /// or another incarnation of this one, answered (pimdir STORAGE §4.5).
    pub fn queue_row(&self, handle: &PimdirActionHandle) -> Result<PimdirActionStatus> {
        let status = self
            .session
            .reader
            .action_status(handle.clone())
            .map_err(|err| refusal(err, format!("Read queue row {handle}")))?;

        let collection = match &status {
            PimdirActionStatus::Pending { collection, .. }
            | PimdirActionStatus::Parked { collection, .. }
            | PimdirActionStatus::Unconfirmed { collection, .. }
            | PimdirActionStatus::Applied {
                collection: Some(collection),
                ..
            } => collection,
            PimdirActionStatus::Applied {
                collection: None, ..
            }
            | PimdirActionStatus::Unknown
            | PimdirActionStatus::Reset => return Ok(status),
        };

        let ours = self
            .calendar_collections()?
            .iter()
            .any(|ours| &ours.id == collection);

        Ok(match ours {
            true => status,
            false => PimdirActionStatus::Unknown,
        })
    }

    /// Drops the queued or parked row `handle` names of the account's
    /// queue and returns the action kind it held.
    ///
    /// Dropping a row is the store owner's write, so this takes that role
    /// for the call and fails `store-owned` while a sync holds it.
    pub fn cancel_queued(&self, handle: &PimdirActionHandle) -> Result<String> {
        let kind = match self.queue_row(handle)? {
            PimdirActionStatus::Pending { kind, .. }
            | PimdirActionStatus::Parked { kind, .. }
            | PimdirActionStatus::Unconfirmed { kind, .. } => kind,
            status => return Err(uncancellable(handle, &status)),
        };

        let root = &self.session.root;
        let mut owner = PimdirStore::open_current(root).map_err(|err| match err {
            PimdirError::Owned(_) => CodedError::new(
                ErrorCode::StoreOwned,
                format!(
                    "A sync is running on `{}`, so the queue cannot be edited; the action may \
                     have been applied already",
                    root.display(),
                ),
            )
            .into(),
            err => refusal(err, format!("Cancel queued action {handle}")),
        })?;

        let dropped = owner
            .drop_action(handle.clone())
            .map_err(|err| refusal(err, format!("Cancel queued action {handle}")))?;

        if !dropped {
            return Err(row_not_found(handle));
        }

        Ok(kind)
    }
}

/// What a queue row addresses, each `None` when it addresses none.
#[derive(Debug, Default)]
struct Addressed {
    /// The link id of the item the row creates.
    link_id: Option<String>,
    /// The id of the stored item the row acts on.
    item_id: Option<String>,
    /// The summary of the body the row pins, else of the item.
    summary: Option<String>,
}

/// Why queue row `row`, standing at `status`, cannot be cancelled nor
/// shown as a queued row: applied already, queued in another store than
/// this one under `store-reset`, or not a row of the account's queue under
/// `row-not-found`. A bare row id states no store, so io-pimdir follows it
/// unchecked and never answers a reset for it.
pub fn uncancellable(row: &PimdirActionHandle, status: &PimdirActionStatus) -> Error {
    match status {
        PimdirActionStatus::Applied { .. } => anyhow!("Row {row} was applied already"),
        PimdirActionStatus::Reset => {
            let message = format!(
                "Row {row} was queued in another store: a copy restored since, where \
                 its id may name another row"
            );
            CodedError::new(ErrorCode::StoreReset, message).into()
        }
        _ => row_not_found(row),
    }
}

/// The refusal of a queue row the account's queue does not hold.
pub fn row_not_found(row: &PimdirActionHandle) -> Error {
    let message = format!(
        "No queued action with row {row} in this account's queue; it may have been synced already"
    );
    CodedError::new(ErrorCode::RowNotFound, message).into()
}

/// Why the payload of a pending row does not decode, `None` for one that
/// does or that is unknown here (pimdir STORAGE §15.3): the reader lists
/// a malformed row as an unknown action, which the owner parks at its
/// next drain.
fn malformed(action: &PimdirAction) -> Option<String> {
    let PimdirAction::Unknown { kind, payload, .. } = action else {
        return None;
    };

    match payload_outcome(kind, payload) {
        PimdirPayloadOutcome::Malformed => action_from_payload(kind, payload)
            .err()
            .map(|err| err.to_string()),
        PimdirPayloadOutcome::Valid | PimdirPayloadOutcome::Unknown => None,
    }
}

/// The handle of the row `id` of the store `identity`, as `pimdir queue
/// show` and `cancel` take it.
pub fn handle(identity: &PimdirStoreIdentity, id: i64) -> String {
    PimdirActionHandle {
        id,
        store: Some(identity.clone()),
    }
    .to_string()
}

/// The title a calendar summary carries, `None` when empty or when the
/// summary is no calendar one.
fn title(summary: PimdirSummary) -> Option<String> {
    let title = match summary {
        PimdirSummary::Event(event) => event.summary,
        PimdirSummary::Task(task) => task.summary,
        PimdirSummary::Journal(journal) => journal.summary,
        _ => return None,
    };

    (!title.is_empty()).then_some(title)
}

#[cfg(test)]
mod tests {
    use std::{ops::Deref, path::Path};

    use anyhow::Result;
    use io_pim_backends::Backend as Binding;
    use io_pimdir::{
        change::PimdirWriteOp,
        client::{
            PimdirStore,
            pim::{CALENDAR_KIND, PimdirPimSession},
            producer::PimdirActionStatus,
        },
        codec::{self, PimdirAction, PimdirActionHandle},
        collection::{PimdirCheckpoint, PimdirCollectionId, PimdirScope},
        placement::{PimdirFlags, PimdirLinkId},
    };
    use rusqlite::Connection;
    use tempfile::{TempDir, tempdir};

    use crate::{
        backend::Backend,
        client::Client,
        config::{AccountConfig, Config, PimdirConfig},
        error::{code::ErrorCode, report::code},
        pimdir::client::PimdirClient,
        session::LoadedAccount,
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

        fn create_item(&mut self, calendar: &str, contents: Vec<u8>) -> Result<String> {
            self.client.create_item(calendar, &contents, None)
        }
    }

    const EVENT: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\n\
        BEGIN:VEVENT\r\nUID:standup@example.org\r\nDTSTAMP:20260101T000000Z\r\n\
        DTSTART:20261120T090000Z\r\nSUMMARY:Standup\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    /// A store holding the calendars `cal` and `other`, one event queued
    /// for creation in `cal`, and the account over it.
    fn store() -> (StoreDir, Opened) {
        let dir = store_dir();
        for calendar in ["cal", "other"] {
            synced(dir.path(), None, calendar);
        }

        let mut backend = Opened::new(dir.path(), None).unwrap();
        let queued = backend.create_item("cal", EVENT.as_bytes().to_vec());
        queued.unwrap();

        (dir, backend)
    }

    /// A queued creation lists, in its calendar or every one, by its row
    /// with the link id `event add` reported and the summary of the event
    /// it carries, shows `pending`, and once cancelled leaves the queue,
    /// its row then unknown.
    #[test]
    fn a_queued_creation_lists_shows_and_cancels() {
        let (_dir, backend) = store();

        let rows = backend.raw().pending_rows(None).unwrap().0;
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(
            backend
                .raw()
                .pending_rows(Some("other"))
                .unwrap()
                .0
                .is_empty()
        );
        assert!(backend.raw().parked_rows(None).unwrap().is_empty());

        let row = &rows[0];
        assert_eq!(row.collection, "cal");
        assert_eq!(row.kind, "add");
        assert_eq!(row.link_id.as_deref(), Some("standup@example.org"));
        assert_eq!(row.item_id, None);
        assert_eq!(row.summary.as_deref(), Some("Standup"));
        let row: codec::PimdirActionHandle = row.handle.parse().unwrap();
        assert_eq!(row.store, Some(backend.raw().store_identity().unwrap()));

        let status = backend.raw().queue_row(&row).unwrap();
        assert!(
            matches!(status, PimdirActionStatus::Pending { ref kind, .. } if kind == "add"),
            "{status:?}"
        );

        assert_eq!(backend.raw().cancel_queued(&row).unwrap(), "add");
        assert!(
            backend
                .raw()
                .pending_rows(Some("cal"))
                .unwrap()
                .0
                .is_empty()
        );
        assert_eq!(
            backend.raw().queue_row(&row).unwrap(),
            PimdirActionStatus::Unknown
        );

        let err = backend.raw().cancel_queued(&row).unwrap_err();
        assert!(err.to_string().contains("No queued action"), "{err}");
        assert_eq!(code(&err), Some(ErrorCode::RowNotFound), "{err}");
    }

    /// A row named by the handle its enqueue answered is followed and
    /// cancelled in the store that answered it, and refused `store-reset`,
    /// nothing dropped, under another store id or incarnation: a restored
    /// copy, where the id may name another row (pimdir STORAGE §4.5).
    #[test]
    fn a_handle_of_another_store_is_refused_as_a_reset() {
        let (_dir, backend) = store();
        let body = EVENT.replace("standup@", "retro@");
        let handle = backend
            .raw()
            .producer()
            .unwrap()
            .enqueue_user_body("cal", body.as_bytes(), |hash| PimdirAction::Add {
                link_id: Some(PimdirLinkId("retro@example.org".into())),
                flags: PimdirFlags::default(),
                object: Some(hash),
                supersedes: None,
            })
            .unwrap()
            .handle;
        let identity = handle.store.clone().unwrap();

        let mut restored = identity.clone();
        restored.incarnation += 1;
        let mut foreign = identity.clone();
        foreign.store_id = "0".repeat(32);

        for store in [restored, foreign] {
            let other = PimdirActionHandle {
                id: handle.id,
                store: Some(store),
            };
            assert_eq!(
                backend.raw().queue_row(&other).unwrap(),
                PimdirActionStatus::Reset
            );
            let err = backend.raw().cancel_queued(&other).unwrap_err();
            assert_eq!(code(&err), Some(ErrorCode::StoreReset), "{err}");
        }
        assert_eq!(backend.raw().pending_rows(Some("cal")).unwrap().0.len(), 2);

        let parsed: PimdirActionHandle = handle.to_string().parse().unwrap();
        assert_eq!(backend.raw().cancel_queued(&parsed).unwrap(), "add");
        assert_eq!(backend.raw().pending_rows(Some("cal")).unwrap().0.len(), 1);
    }

    /// A bare row id is named under the store's identity, the handle
    /// `queue list` prints for it, and a handle is kept as given, another
    /// store's included, so `queue show` and `cancel` print the row as it
    /// was named.
    #[test]
    fn a_row_is_named_under_the_store_identity() {
        let (_dir, backend) = store();
        let listed = backend.raw().pending_rows(None).unwrap().0.remove(0).handle;
        let given: PimdirActionHandle = listed.parse().unwrap();

        let bare = PimdirActionHandle {
            id: given.id,
            store: None,
        };
        assert_eq!(backend.raw().named(&bare).unwrap().to_string(), listed);
        assert_eq!(backend.raw().named(&given).unwrap(), given);

        let mut restored = given.clone();
        restored.store.as_mut().unwrap().incarnation += 1;
        assert_eq!(backend.raw().named(&restored).unwrap(), restored);
    }

    /// The queue of a calendar the store does not hold is refused
    /// `calendar-not-found`, rather than listed empty.
    #[test]
    fn an_unknown_calendar_has_no_queue() {
        let (_dir, backend) = store();

        let err = backend.raw().pending_rows(Some("nope")).unwrap_err();
        assert_eq!(code(&err), Some(ErrorCode::CalendarNotFound));
    }

    /// A pending row that does not decode lists with its error beside the
    /// rows that do, plus an item error coded `action-malformed` naming
    /// its row and calendar, rather than a failure of the whole listing.
    #[test]
    fn an_undecodable_pending_row_is_an_item_error() {
        let (dir, mut backend) = store();
        let other = EVENT.replace("standup@", "other@");
        backend.create_item("cal", other.into_bytes()).unwrap();
        drop(backend);

        let db = Connection::open(dir.path().join("pimdir.db")).unwrap();
        let sql = "UPDATE queue SET payload = replace(payload, '\"v\":1', '\"w\":1') \
                   WHERE id = (SELECT min(id) FROM queue)";
        assert_eq!(db.execute(sql, []).unwrap(), 1);
        drop(db);

        let backend = Opened::new(dir.path(), None).unwrap();
        let (rows, errors) = backend.raw().pending_rows(None).unwrap();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows[0].error.is_some(), "{rows:?}");
        assert_eq!(rows[1].error, None, "{rows:?}");
        assert_eq!(rows[1].kind, "add", "{rows:?}");

        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, Some(ErrorCode::ActionMalformed));
        assert_eq!(errors[0].id.as_deref(), Some(&*rows[0].row.to_string()));
        assert!(errors[0].error.contains("`cal`"), "{errors:?}");
    }
}
