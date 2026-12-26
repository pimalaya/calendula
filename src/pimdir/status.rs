//! # Pimdir status
//!
//! The `pimdir status` command and the report it renders.

use std::fmt;

use anyhow::Result;
use clap::Parser;
use io_pim::capability::PimDomain;
use io_pimdir::client::pim::SCAN_BATCH;
use pimalaya_cli::{columns::Columns, fields::Fields, printer::Printer, sanitize};
use schemars::JsonSchema;
use serde::Serialize;

use crate::pimdir::{client::PimdirClient, error::failure, queue};

/// Report what the local pimdir store holds.
///
/// Shows the account this client reads, every account the store groups
/// collections under, one row per calendar with how many of its items
/// carry a local body and how many creations are still queued, and
/// every write the store's owner parked in those calendars, and every
/// event a server refused for good.
///
/// A calendar whose items list but do not read is waiting on a sync to
/// hydrate them, and this is where to see that coming. A parked write
/// never lands: it is shown by its queue row handle (ROW), which `pimdir
/// queue cancel` cancels it by, `pimdir queue list` listing every row of a
/// calendar. A refused event was applied in the store, but a server
/// refused for good the change it led to (a time its calendar does not
/// take, a value it does not store): the sync engine holds that change,
/// pushing it again only once the event is edited or removed (pimdir
/// STORAGE §15.4).
///
/// JSON output: `{"account", "accounts", "calendars": [{"id", "name",
/// "total", "hydrated", "queued"}], "parked": [{"row", "handle", "collection",
/// "kind", "error"}], "refused": [{"calendarId", "itemId", "source",
/// "reason", "refusedAt"}]}`, `kind` kebab-case as the queue spells it.
#[derive(Debug, Parser)]
pub struct PimdirStatusCommand;

impl PimdirStatusCommand {
    pub fn execute(self, printer: &mut impl Printer, client: PimdirClient) -> Result<()> {
        printer.out(client.status()?)
    }
}

impl PimdirClient<'_> {
    /// Collects the accounts, the per-calendar hydration state, the parked
    /// actions and the refusals standing that `pimdir status` reports.
    pub fn status(&self) -> Result<PimdirStatusOutput> {
        let accounts = self.session.reader.list_accounts()?;
        let mut calendars = Vec::new();
        let mut refused = Vec::new();

        for collection in self.calendar_collections()? {
            let refusals = self.session.reader.refusals(&collection.id)?;
            refused.extend(refusals.into_iter().map(|row| PimdirRefusedStatus {
                calendar_id: collection.id.clone(),
                item_id: row.seq.to_string(),
                source: row.source,
                reason: row.reason,
                refused_at: row.refused_at,
            }));

            let (total, hydrated) = self.counted(&collection.id)?;
            let queued = self.session.reader.count_pending_creates(&collection.id)?;

            calendars.push(PimdirCalendarStatus {
                name: if collection.name.is_empty() {
                    collection.id.clone()
                } else {
                    collection.name
                },
                id: collection.id,
                total,
                hydrated,
                queued,
            });
        }

        calendars.sort_by(|a, b| a.name.cmp(&b.name));

        let identity = self.store_identity()?;
        let parked = self
            .session
            .reader
            .parked_actions()?
            .into_iter()
            .filter(|parked| {
                calendars
                    .iter()
                    .any(|calendar| calendar.id == parked.collection)
            })
            .map(|parked| PimdirParkedStatus {
                row: parked.id,
                handle: queue::handle(&identity, parked.id),
                collection: parked.collection,
                kind: parked.action,
                error: parked.error,
            })
            .collect();

        Ok(PimdirStatusOutput {
            account: self.session.account(PimDomain::Calendar).map_err(failure)?,
            accounts,
            calendars,
            parked,
            refused,
        })
    }

    /// How many live items a collection holds, and how many of them have
    /// a local body, walked by keyset paging without their summaries, which
    /// a count does not read.
    fn counted(&self, calendar_id: &str) -> Result<(usize, usize)> {
        let (mut total, mut hydrated) = (0, 0);
        let mut cursor: Option<(String, i64)> = None;

        loop {
            let batch = self.session.reader.list_items_page_asc(
                calendar_id,
                cursor.as_ref().map(|(key, seq)| (key.as_str(), *seq)),
                SCAN_BATCH,
            )?;
            let count = batch.len();

            if let Some(last) = batch.last() {
                cursor = Some((last.sort_key.clone(), last.seq));
            }

            total += count;
            hydrated += batch.iter().filter(|item| item.object.is_some()).count();

            if count < SCAN_BATCH {
                return Ok((total, hydrated));
            }
        }
    }
}

/// What a store holds, as `pimdir status` reports it.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PimdirStatusOutput {
    /// The account this client reads, `None` in a store grouping none.
    pub account: Option<String>,
    /// Every account the store groups collections under.
    pub accounts: Vec<String>,
    /// One row per calendar collection.
    pub calendars: Vec<PimdirCalendarStatus>,
    /// Every action the store's owner parked in those calendars, in the
    /// order it was queued.
    pub parked: Vec<PimdirParkedStatus>,
    /// Every refusal standing in those calendars, per event and source.
    pub refused: Vec<PimdirRefusedStatus>,
}

/// One calendar's row in a [`PimdirStatusOutput`].
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PimdirCalendarStatus {
    /// The collection id.
    pub id: String,
    /// The collection display name.
    pub name: String,
    /// How many live items it holds.
    pub total: usize,
    /// How many of those carry a local body.
    pub hydrated: usize,
    /// How many creations are queued for it.
    ///
    /// They carry no public id until the store's owner applies them,
    /// so they list nowhere else.
    pub queued: usize,
}

/// One parked action in a [`PimdirStatusOutput`].
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PimdirParkedStatus {
    /// The queue row, which addresses the action rather than an item.
    pub row: i64,
    /// The row's handle, its id under the store's identity (pimdir STORAGE
    /// §4.5), which `pimdir queue show` and `cancel` take and check.
    pub handle: String,
    /// The calendar the action is queued on, as a queue row names it.
    pub collection: String,
    /// The action kind, as the queue spells it: `add`, `update`, `remove`,
    /// `calendar-reply`...
    pub kind: String,
    /// Why the owner parked it.
    pub error: String,
}

/// One refused event in a [`PimdirStatusOutput`] (pimdir STORAGE §15.4).
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PimdirRefusedStatus {
    /// The calendar holding the event.
    pub calendar_id: String,
    /// The event, as `event read` takes it.
    pub item_id: String,
    /// The source whose server refused the change.
    pub source: String,
    /// The text the server gave.
    pub reason: String,
    /// When the refusal was recorded, RFC 3339.
    pub refused_at: String,
}

impl fmt::Display for PimdirStatusOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut fields = Fields::default();

        match &self.account {
            Some(account) => fields.push("Reading account", sanitize::text(account)),
            None => fields.push("Reading account", "none, the store groups no account"),
        }

        match self.accounts.as_slice() {
            [] => fields.push("Grouped accounts", "none"),
            accounts => fields.push("Grouped accounts", sanitize::text(&accounts.join(", "))),
        }

        write!(f, "{fields}")?;

        if !self.calendars.is_empty() {
            let header = ["ID", "ITEMS", "DOWNLOADED", "QUEUED", "NAME"];
            let mut columns = Columns::new(header);

            for calendar in &self.calendars {
                columns.push([
                    sanitize::text(&calendar.id).into_owned(),
                    calendar.total.to_string(),
                    calendar.hydrated.to_string(),
                    calendar.queued.to_string(),
                    sanitize::text(&calendar.name).into_owned(),
                ]);
            }

            writeln!(f)?;
            write!(f, "{columns}")?;
        }

        if !self.parked.is_empty() {
            let mut columns = Columns::new(["ROW", "KIND", "CALENDAR", "ERROR"]);

            for parked in &self.parked {
                columns.push([
                    sanitize::text(&parked.handle).into_owned(),
                    sanitize::text(&parked.kind).into_owned(),
                    sanitize::text(&parked.collection).into_owned(),
                    sanitize::text(&parked.error).into_owned(),
                ]);
            }

            writeln!(f)?;
            write!(f, "{columns}")?;
            writeln!(f, "Parked by the store's owner, never applied")?;
        }

        if !self.refused.is_empty() {
            let mut columns = Columns::new(["EVENT", "CALENDAR", "SOURCE", "REASON"]);

            for refused in &self.refused {
                columns.push([
                    sanitize::text(&refused.item_id).into_owned(),
                    sanitize::text(&refused.calendar_id).into_owned(),
                    sanitize::text(&refused.source).into_owned(),
                    sanitize::text(&refused.reason).into_owned(),
                ]);
            }

            writeln!(f)?;
            write!(f, "{columns}")?;
            writeln!(
                f,
                "Refused by the server, held until the event is edited or removed"
            )?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{ops::Deref, path::Path};

    use anyhow::Result;
    use io_pim_backends::Backend as Binding;
    use io_pimdir::{
        change::PimdirWriteOp,
        client::{
            PimdirSourceStore, PimdirStore,
            pim::{CALENDAR_KIND, PimdirPimSession},
        },
        codec::{PimdirAction, PimdirActionHandle},
        collection::{PimdirCheckpoint, PimdirCollectionId, PimdirScope},
        placement::PimdirFlags,
        summary::calendar::derive,
    };
    use pimalaya_cli::error::code_of;
    use tempfile::{TempDir, tempdir};

    use crate::{
        backend::Backend,
        client::Client,
        config::{AccountConfig, Config, PimdirConfig},
        error::code::ErrorCode,
        pimdir::client::PimdirClient,
        session::LoadedAccount,
        shared::calendar::Calendar,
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

        fn list_calendars(&mut self) -> Result<Vec<Calendar>> {
            self.client.list_calendars()
        }

        fn create_item(&mut self, calendar: &str, contents: Vec<u8>) -> Result<String> {
            self.client.create_item(calendar, &contents, None)
        }
    }

    /// An event inviting nobody.
    const ALONE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\n\
        BEGIN:VEVENT\r\nUID:alone@example.org\r\nDTSTAMP:20261001T080000Z\r\n\
        DTSTART:20261005T090000Z\r\nSUMMARY:Focus\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    /// A client reads one account: the one a store groups everything
    /// under when `pimdir.account` is unset, and never several merged.
    #[test]
    fn an_unset_account_reads_the_only_one_and_refuses_several() {
        let dir = store_dir();
        let open = || Opened::new(dir.path(), None);

        PimdirStore::open(dir.path())
            .unwrap()
            .for_account("work")
            .ensure_collection("caldav/work", CALENDAR_KIND)
            .unwrap();
        let backend = open().unwrap();
        assert_eq!(
            backend.raw().status().unwrap().account.as_deref(),
            Some("work")
        );
        drop(backend);

        PimdirStore::open(dir.path())
            .unwrap()
            .for_account("home")
            .ensure_collection("caldav/home", CALENDAR_KIND)
            .unwrap();
        let err = open().unwrap().raw().status().unwrap_err().to_string();
        assert!(err.contains("home, work"), "{err}");
        assert!(err.contains("pimdir.account"), "{err}");
    }

    /// An account holding no calendar makes no store ambiguous, as
    /// himalaya counts accounts holding mail; several holding calendars
    /// do, coded.
    #[test]
    fn an_account_holding_no_calendar_is_not_counted() {
        let dir = store_dir();
        let open = || Opened::new(dir.path(), None);
        for (account, collection, kind) in [
            ("work", "caldav/work", CALENDAR_KIND),
            ("cards", "carddav/book", "text/vcard"),
        ] {
            PimdirStore::open(dir.path())
                .unwrap()
                .for_account(account)
                .ensure_collection(collection, kind)
                .unwrap();
        }
        let backend = open().unwrap();
        assert_eq!(
            backend.raw().status().unwrap().account.as_deref(),
            Some("work")
        );
        drop(backend);

        PimdirStore::open(dir.path())
            .unwrap()
            .for_account("home")
            .ensure_collection("caldav/home", CALENDAR_KIND)
            .unwrap();
        let err = open().unwrap().raw().status().unwrap_err();
        assert_eq!(
            code_of(&err),
            Some(ErrorCode::StoreAccountAmbiguous),
            "{err:#}"
        );
        assert!(
            err.to_string()
                .contains("accounts of calendars (home, work)"),
            "{err:#}"
        );
    }

    /// A collection declaring no kind is no calendar: its account makes no
    /// store ambiguous, and no listing shows it.
    #[test]
    fn a_collection_of_no_kind_is_no_calendar() {
        let dir = store_dir();
        let open = |account: Option<&str>| Opened::new(dir.path(), account);
        for (account, collection, kind) in [
            ("work", "caldav/work", CALENDAR_KIND),
            ("old", "legacy", ""),
        ] {
            PimdirStore::open(dir.path())
                .unwrap()
                .for_account(account)
                .ensure_collection(collection, kind)
                .unwrap();
        }

        let backend = open(None).unwrap();
        assert_eq!(
            backend.raw().status().unwrap().account.as_deref(),
            Some("work")
        );
        drop(backend);

        let mut backend = open(Some("old")).unwrap();
        assert!(backend.list_calendars().unwrap().is_empty());
    }

    /// A `pimdir.account` is taken on a store holding no collection yet,
    /// a first sync not having run.
    #[test]
    fn a_configured_account_reads_an_empty_store() {
        let dir = store_dir();
        PimdirStore::open(dir.path()).unwrap();

        let mut backend = Opened::new(dir.path(), Some("work")).unwrap();

        assert_eq!(
            backend.raw().status().unwrap().account.as_deref(),
            Some("work")
        );
        assert!(backend.list_calendars().unwrap().is_empty());
    }

    /// CAL-14: a `pimdir.account` the store holds no collection of is
    /// refused, naming those it holds, rather than read as empty.
    #[test]
    fn a_configured_account_the_store_lacks_is_refused() {
        let dir = store_dir();
        PimdirStore::open(dir.path())
            .unwrap()
            .for_account("work")
            .ensure_collection("caldav/work", CALENDAR_KIND)
            .unwrap();

        let err = Opened::new(dir.path(), Some("wrok")).err().unwrap();

        assert_eq!(code_of(&err), Some(ErrorCode::StoreAccountUnknown));
        let err = err.to_string();
        assert!(err.contains("no account `wrok` (work)"), "{err}");
    }

    /// A write the owner parks never lands, so status shows it by its
    /// queue row, for the account read alone.
    #[test]
    fn status_shows_the_parked_actions_of_the_account_read() {
        let dir = store_dir();
        for (account, collection) in [("work", "caldav/work"), ("home", "caldav/home")] {
            synced(dir.path(), Some(account), collection);
        }
        let open = |account: &str| Opened::new(dir.path(), Some(account)).unwrap();

        // NOTE: the second add of one `UID` is the one the owner parks,
        // the first having made it live. calendula refuses it before
        // queueing, so the producer stages it bare.
        for (account, collection) in [("work", "caldav/work"), ("home", "caldav/home")] {
            let mut backend = open(account);
            backend.create_item(collection, ALONE.into()).unwrap();

            let mut producer = backend.raw().producer().unwrap();
            let object = producer.stage_body(ALONE.as_bytes()).unwrap();
            let add = PimdirAction::Add {
                link_id: Some(derive(ALONE.as_bytes()).link_id),
                flags: PimdirFlags::default(),
                object: Some(object.hash.clone()),
                supersedes: None,
            };
            producer.enqueue(collection, &add, Some(&object)).unwrap();
        }
        let mut owner = owner(dir.path());
        assert_eq!(owner.drain().unwrap().parked, 2);
        drop(owner);

        let status = open("work").raw().status().unwrap();
        assert_eq!(status.parked.len(), 1, "{:?}", status.parked);
        let parked = &status.parked[0];
        assert_eq!(parked.collection, "caldav/work");
        assert_eq!(parked.kind, "add");
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["parked"][0]["kind"], "add", "{json}");
        assert!(json["parked"][0].get("action").is_none(), "{json}");
        assert!(
            parked.error.contains("alone@example.org"),
            "{}",
            parked.error
        );

        let text = status.to_string();
        let head = |line: &str| {
            line.split_whitespace()
                .eq(["ROW", "KIND", "CALENDAR", "ERROR"])
        };
        assert!(text.lines().any(head), "{text}");
        let handle: PimdirActionHandle = parked.handle.parse().unwrap();
        assert_eq!(handle.id, parked.row);
        assert!(handle.store.is_some(), "{handle:?}");
        assert_eq!(json["parked"][0]["handle"], parked.handle, "{json}");
        let row = parked.handle.clone();
        let words = |line: &str| line.split_whitespace().take(2).eq([row.as_str(), "add"]);
        assert!(text.lines().any(words), "{text}");
        assert!(text.contains(&parked.error), "{text}");
    }
}
