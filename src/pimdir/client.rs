//! # Pimdir client
//!
//! What a `pimdir` command runs on: io-pimdir's [`PimdirPimSession`] of the
//! account's pimdir backend, opened by the session of the run
//! (`crate::session`) and lent for one command. It reads what no
//! capability serves: what the store holds, the rows of its queue and its
//! search index, and stages the intents.
//!
//! The reader takes no lock (pimdir STORAGE §8) and folds the queue's
//! pending actions over the committed rows (§15.4), so an action staged
//! reads back before the store's owner applies it. A write opens a
//! producer of its own and drops it, so nothing here ever holds what a
//! sync has to wait on.

use anyhow::Result;
use io_pim::capability::PimDomain;
use io_pimdir::client::{
    pim::{PimdirItemDomain::Calendar, PimdirPimSession},
    producer::PimdirProducer,
    reader::{PimdirCollection, PimdirItem},
};

use crate::{
    account::context::Account,
    pimdir::error::{failure, refusal},
};

/// The pimdir client every command runs against.
#[derive(Clone, Copy)]
pub struct PimdirClient<'a> {
    /// The store opened.
    pub session: &'a PimdirPimSession,
    /// The name of the account.
    pub name: &'a str,
    /// The settings the commands read their defaults from.
    pub account: &'a Account,
}

impl PimdirClient<'_> {
    /// The calendar a `pimdir` command operates on: the `-k/--calendar`
    /// flag, then `calendar.default`, else coded `calendar-default-missing`.
    pub fn calendar_id(&self, flag: Option<String>) -> Result<String> {
        self.account.calendar_id(flag)
    }

    /// The store's calendar collections, of the account read.
    pub fn calendar_collections(&self) -> Result<Vec<PimdirCollection>> {
        let held = self.session.collections(PimDomain::Calendar);
        held.map_err(failure)
    }

    /// Fails unless `calendar_id` names a calendar the store knows.
    pub fn known_collection(&self, calendar_id: &str) -> Result<()> {
        let checked = self.session.check_collection(Calendar, calendar_id);
        checked.map_err(failure)
    }

    /// The stored item behind a public item id, or a clear miss.
    pub fn item(&self, calendar_id: &str, item_id: &str) -> Result<PimdirItem> {
        let found = self.session.find_item(Calendar, calendar_id, item_id);
        found.map_err(failure)
    }

    /// Opens a producer for one write.
    ///
    /// The enqueue-only role takes the shared staging lock, not the
    /// owner's exclusive one, so it keeps no sync out and holds nothing
    /// while idle.
    pub fn producer(&self) -> Result<PimdirProducer> {
        self.session.producer(PimDomain::Calendar).map_err(failure)
    }

    /// Fails unless a producer of the store can stage, so a staging lock or
    /// a write lock out of reach fails here rather than on a first write.
    ///
    /// The probe takes and releases both locks and writes nothing into the
    /// store.
    pub fn probe(&self) -> Result<()> {
        let probed = self.producer()?.probe();
        probed.map_err(|err| {
            let root = self.session.root.display();
            refusal(
                err,
                format_args!("Probe pimdir store `{root}` as a producer"),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use core::fmt::Display;

    use std::{
        fs::{self, Permissions},
        ops::Deref,
        path::{Path, PathBuf},
        thread,
        time::{Duration, Instant},
    };

    use io_pim::calendar::PimComponentKind;
    use io_pim_backends::Backend as Binding;
    use io_pimdir::{
        capability::{
            self, CALENDAR, CALENDAR_COMPONENT_VTODO, CALENDAR_ONLINE_MEETING, PimdirCapability,
            PimdirSupport,
        },
        change::PimdirWriteOp,
        client::{PimdirSourceStore, PimdirStore, pim::CALENDAR_KIND},
        collection::{PimdirCheckpoint, PimdirCollectionId, PimdirScope},
        hub::PimdirSourceId,
        object::PimdirObject,
        placement::{PimdirBase, PimdirStatus},
        summary::calendar::derive,
    };
    use pimalaya_cli::{error::code_of, output::Bytes};
    use rusqlite::Connection;
    use serde::Serialize;
    use tempfile::{TempDir, tempdir};

    use crate::{
        backend::Backend,
        client::Client,
        config::{AccountConfig, Config, PimdirConfig},
        error::code::ErrorCode,
        pimdir::client::*,
        session::LoadedAccount,
        shared::{
            calendar::{Calendar, CalendarDiff},
            event::Event,
            item::{CalendarItem, CalendarItemPage, CalendarItemQuery, CalendarTimeRange},
        },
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

        fn list_calendars(&mut self) -> Result<Vec<Calendar>> {
            self.client.list_calendars()
        }

        fn list_items(
            &mut self,
            calendar: &str,
            query: CalendarItemQuery<'_>,
        ) -> Result<CalendarItemPage> {
            self.client.list_items(calendar, None, None, query)
        }

        fn get_item(&mut self, calendar: &str, id: &str) -> Result<CalendarItem> {
            self.client.get_item(calendar, id)
        }

        fn create_item(&mut self, calendar: &str, contents: Vec<u8>) -> Result<String> {
            self.client.create_item(calendar, &contents, None)
        }

        fn update_item(
            &mut self,
            calendar: &str,
            id: &str,
            contents: Vec<u8>,
            if_match: Option<&str>,
        ) -> Result<()> {
            let client = &mut self.client;
            client.update_item(calendar, id, &contents, if_match, None, None)
        }

        fn delete_item(&mut self, calendar: &str, id: &str, if_match: Option<&str>) -> Result<()> {
            self.client.delete_item(calendar, id, if_match, None)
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

    /// An event asking for an online meeting (Annex B.1).
    const MEETING: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\n\
        BEGIN:VEVENT\r\nUID:meet@example.org\r\nDTSTAMP:20261001T080000Z\r\n\
        DTSTART:20261005T090000Z\r\nSUMMARY:Sync\r\nX-PIMDIR-ONLINE-MEETING:TRUE\r\n\
        END:VEVENT\r\nEND:VCALENDAR\r\n";

    /// Declares every calendar capability for `caldav`, and
    /// `calendar.online-meeting` at `support`.
    fn declare_meeting(dir: &StoreDir, support: capability::PimdirSupport) {
        let mut owner = owner(dir.path());
        let declaration: Vec<_> = capability::CALENDAR
            .iter()
            .map(|name| capability::PimdirCapability {
                collection: None,
                name: name.to_string(),
                support: match *name == CALENDAR_ONLINE_MEETING {
                    true => support,
                    false => capability::PimdirSupport::Full,
                },
                detail: None,
            })
            .collect();
        owner.declare("caldav", &declaration).unwrap();
    }

    /// Lands `theirs` on the first item of `cal` while a write waits in
    /// the queue, then drains the queue: as its body, the way a sync
    /// pulling the server's own edit does, or when `conflicted` as the
    /// diverging body of a conflict the sync left on it. Answers the hash
    /// of the body landed and how many actions the drain applied and
    /// parked.
    fn land_and_drain(
        dir: &StoreDir,
        backend: &Opened,
        theirs: &str,
        conflicted: bool,
    ) -> (String, usize, usize) {
        let mut owner = owner(dir.path());
        let collection = PimdirCollectionId("cal".into());
        let mut placement = owner
            .load_hub("cal")
            .unwrap()
            .project(&collection, &PimdirSourceId("caldav".into()))
            .remove(0);
        let object = PimdirObject {
            hash: backend.session.reader.hash(theirs.as_bytes()),
            size: theirs.len(),
        };
        let landed = object.hash.0.clone();
        placement.origin = None;
        if conflicted {
            placement.status = PimdirStatus::Conflict;
            placement.conflict_revision = Some("2".into());
            placement.conflict_object = Some(object.hash.clone());
            placement.base = Some(PimdirBase {
                flags: placement.flags.clone(),
                revision: Some("1".into()),
                object: placement.object.clone(),
            });
        } else {
            let derived = derive(theirs.as_bytes());
            placement.object = Some(object.hash.clone());
            placement.summary = derived.summary;
            placement.sort_key = derived.sort_key;
            placement.status = PimdirStatus::Clean;
            placement.base = Some(PimdirBase {
                flags: placement.flags.clone(),
                revision: Some("2".into()),
                object: Some(object.hash.clone()),
            });
        }
        owner
            .write(vec![
                PimdirWriteOp::StoreObject {
                    object,
                    body: Some(theirs.to_owned().into_bytes()),
                },
                PimdirWriteOp::UpsertPlacement(placement),
            ])
            .unwrap();

        let report = owner.drain().unwrap();

        (landed, report.applied, report.parked)
    }

    /// A whole iCalendar resource around `components`.
    fn resource(components: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\n{components}END:VCALENDAR\r\n"
        )
    }

    /// One component of `kind` carrying `lines`.
    fn component(kind: &str, lines: &str) -> String {
        format!("BEGIN:{kind}\r\nDTSTAMP:20260101T000000Z\r\n{lines}END:{kind}\r\n")
    }

    /// A calendar mixing every shape a window, a kind or a UID has to
    /// answer: singles, all-day and long events, open and closed series,
    /// an override moved into a window from an identity past it, a
    /// resource holding overrides and no master, an escaped `UID`, to-dos, journals and a resource no
    /// summary table takes.
    fn mixed_calendar() -> Vec<String> {
        let mut bodies = Vec::new();

        for (index, day) in [3, 9, 14, 21, 28].into_iter().enumerate() {
            for month in [8, 9, 10, 11, 12] {
                bodies.push(resource(&component(
                    "VEVENT",
                    &format!(
                        "UID:single-{month}-{index}@example.org\r\nSUMMARY:Single {month} {index}\r\n\
                         DTSTART:2026{month:02}{day:02}T090000Z\r\nDTEND:2026{month:02}{day:02}T100000Z\r\n"
                    ),
                )));
            }
        }

        bodies.push(resource(&component(
            "VEVENT",
            "UID:all-day@example.org\r\nSUMMARY:All day\r\n\
             DTSTART;VALUE=DATE:20261013\r\nDTEND;VALUE=DATE:20261014\r\n",
        )));
        bodies.push(resource(&component(
            "VEVENT",
            "UID:long@example.org\r\nSUMMARY:Long\r\n\
             DTSTART:20260920T090000Z\r\nDTEND:20261020T090000Z\r\n",
        )));
        bodies.push(resource(&component(
            "VEVENT",
            "UID:weekly@example.org\r\nSUMMARY:Weekly\r\n\
             DTSTART:20200106T090000Z\r\nDTEND:20200106T100000Z\r\nRRULE:FREQ=WEEKLY\r\n",
        )));
        bodies.push(resource(&component(
            "VEVENT",
            "UID:ended@example.org\r\nSUMMARY:Ended\r\n\
             DTSTART:20250106T090000Z\r\nRRULE:FREQ=WEEKLY;UNTIL=20250301T000000Z\r\n",
        )));
        bodies.push(resource(&format!(
            "{}{}",
            component(
                "VEVENT",
                "UID:moved@example.org\r\nSUMMARY:Moved\r\n\
                 DTSTART:20250106T090000Z\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\n",
            ),
            component(
                "VEVENT",
                "UID:moved@example.org\r\nSUMMARY:Moved out\r\n\
                 RECURRENCE-ID:20250120T090000Z\r\nDTSTART:20261014T090000Z\r\n",
            ),
        )));
        bodies.push(resource(&format!(
            "{}{}",
            component(
                "VEVENT",
                "UID:orphans@example.org\r\nSUMMARY:First instance\r\n\
                 RECURRENCE-ID:20250106T090000Z\r\nDTSTART:20250106T090000Z\r\n",
            ),
            component(
                "VEVENT",
                "UID:orphans@example.org\r\nSUMMARY:Later instance\r\n\
                 RECURRENCE-ID:20261012T090000Z\r\nDTSTART:20261012T090000Z\r\n",
            ),
        )));
        bodies.push(resource(&component(
            "VEVENT",
            "UID:esc\\,aped@example.org\r\nSUMMARY:Escaped\r\nDTSTART:20261016T090000Z\r\n",
        )));
        for day in [2, 12, 22] {
            bodies.push(resource(&component(
                "VTODO",
                &format!("UID:todo-{day}@example.org\r\nSUMMARY:Todo {day}\r\nDUE;VALUE=DATE:202610{day:02}\r\n"),
            )));
            bodies.push(resource(&component(
                "VJOURNAL",
                &format!("UID:journal-{day}@example.org\r\nSUMMARY:Journal {day}\r\nDTSTART:202610{day:02}T080000Z\r\n"),
            )));
        }
        bodies.push(resource(&component(
            "VTODO",
            "UID:undated-todo@example.org\r\nSUMMARY:Someday\r\n",
        )));
        bodies.push(resource(&component(
            "VFREEBUSY",
            "UID:busy@example.org\r\nDTSTART:20261012T000000Z\r\nDTEND:20261013T000000Z\r\n",
        )));

        bodies
    }

    /// What `event search` prints for `uid` out of `items`.
    fn found(items: &[CalendarItem], uid: &str) -> Vec<Event> {
        items
            .iter()
            .flat_map(Event::project)
            .filter(|event| event.uid.as_deref() == Some(uid))
            .collect()
    }

    /// Makes the bodies of `ids` unreadable: each blob loses every
    /// permission, so any read of it is an entry of the listing's errors,
    /// and fails the eager one.
    ///
    /// A blob turned into a directory would do too: the store reads such
    /// an entry as no body at all (pimdir STORAGE §5), the state of a
    /// missing one. Run as root, the open would still succeed.
    fn poison(backend: &Opened, ids: &[&String]) {
        use std::os::unix::fs::PermissionsExt;

        for id in ids {
            let stored = backend.raw().item("cal", id).unwrap();
            let path = backend
                .session
                .blobs
                .path(stored.object.as_ref().unwrap())
                .unwrap();
            fs::set_permissions(&path, Permissions::from_mode(0o000)).unwrap();
        }
    }

    /// The calendar the server names the default carries the mark, read
    /// from the role the sync engine recorded (pimdir STORAGE §14).
    #[test]
    fn the_default_calendar_is_the_one_its_store_marks() {
        let dir = store_dir();
        {
            let store = PimdirStore::open(dir.path()).unwrap().for_account("work");
            for id in ["caldav/default", "caldav/team"] {
                store.ensure_collection(id, CALENDAR_KIND).unwrap();
            }
            store
                .set_collection_role("caldav/default", Some("default"))
                .unwrap();
        }

        let mut backend = Opened::new(dir.path(), None).unwrap();
        let defaults: Vec<(String, bool)> = backend
            .list_calendars()
            .unwrap()
            .into_iter()
            .map(|calendar| (calendar.id, calendar.default))
            .collect();
        assert_eq!(
            defaults,
            [
                ("caldav/default".into(), true),
                ("caldav/team".into(), false)
            ]
        );
    }

    /// One calendar may hold two resources carrying one `UID` (pimdir
    /// STORAGE §9), which the store keys apart under their own public ids.
    ///
    /// What addresses an item here is that id, never the identity its
    /// body states, and the two copies need not be the same event.
    #[test]
    fn two_items_sharing_one_uid_list_under_their_own_public_ids() {
        let body = |summary: &str| {
            format!(
                "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:demo@example.org\r\n\
                 SUMMARY:{summary}\r\nDTSTART:20260814T090000Z\r\n\
                 END:VEVENT\r\nEND:VCALENDAR\r\n"
            )
            .into_bytes()
        };
        let item = |seq: &str, summary: &str| CalendarItem {
            id: seq.into(),
            calendar_id: "personal".into(),
            etag: None,
            contents: body(summary),
            stand_in: None,
        };

        let woonies = item("1", "Pre demo woonies");
        let minis = item("2", "Pre demo MINIS");

        // NOTE: the identity the two bodies state is one string, so it
        // names both of them and addresses neither.
        assert_eq!(
            derive(&woonies.contents).link_id,
            derive(&minis.contents).link_id
        );

        let events: Vec<Event> = [&woonies, &minis]
            .into_iter()
            .flat_map(Event::project)
            .collect();

        assert_eq!(events.len(), 2);
        assert_eq!(events[0].id, "1");
        assert_eq!(events[0].summary.as_deref(), Some("Pre demo woonies"));
        assert_eq!(events[1].id, "2");
        assert_eq!(events[1].summary.as_deref(), Some("Pre demo MINIS"));
    }

    /// A read and a listing report the one version, the body's hash,
    /// and a staged update moves it at once.
    #[test]
    fn the_version_is_the_body_hash_and_follows_a_staged_update() {
        let (_dir, mut backend, ids) = store(&[ALONE]);

        let read = backend.get_item("cal", &ids[0]).unwrap();
        let listed = backend
            .list_items("cal", CalendarItemQuery::default())
            .unwrap()
            .items;
        let etag = read.etag.clone().unwrap();
        assert_eq!(listed[0].etag.as_deref(), Some(etag.as_str()));
        assert_eq!(etag, backend.session.reader.hash(ALONE.as_bytes()).0);

        let edited = ALONE.replace("SUMMARY:", "SUMMARY:Edited ");
        backend
            .update_item("cal", &ids[0], edited.clone().into_bytes(), Some(&etag))
            .unwrap();

        let moved = backend.get_item("cal", &ids[0]).unwrap().etag.unwrap();
        assert_ne!(moved, etag);
        assert_eq!(moved, backend.session.reader.hash(edited.as_bytes()).0);
    }

    /// A write naming a version the item no longer has stages nothing,
    /// and says so with the stable prefix.
    /// The refusals a caller acts on carry their stable code.
    #[test]
    fn a_stale_if_match_and_an_unsupported_occurrence_carry_their_code() {
        let (_dir, mut backend, ids) = store(&[ALONE]);
        let err = backend
            .delete_item("cal", &ids[0], Some("stale"))
            .unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::PreconditionFailed));

        let (_dir, backend, ids) = store(&[WEEKLY]);
        let err = backend
            .raw()
            .cancel("cal", &ids[0], Some("20261012T090000Z"), None, None)
            .unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::OccurrenceUnsupported));
    }

    /// An id naming no item, a non-numeric one included, and a calendar
    /// the store does not hold carry their code.
    #[test]
    fn a_missing_item_or_calendar_carries_its_code() {
        let (_dir, mut backend, ids) = store(&[ALONE]);

        for id in ["999", "abc@example.org"] {
            let err = backend.get_item("cal", id).unwrap_err();
            assert_eq!(code_of(&err), Some(ErrorCode::EventNotFound), "{err:#}");
        }

        let err = backend.get_item("nope", &ids[0]).unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::CalendarNotFound), "{err:#}");
    }

    /// An update naming nothing asks no capability, so the store itself
    /// refuses it, uncoded, as in 1.0.0.
    #[test]
    fn an_update_of_a_calendar_naming_nothing_says_who_writes_calendars() {
        let (_dir, mut backend, _) = store(&[]);

        let err = backend
            .client
            .update_calendar("cal", CalendarDiff::default());
        let err = err.unwrap_err();

        assert!(
            err.to_string()
                .starts_with("pimdir cannot update a calendar: ")
        );
        assert_eq!(code_of::<ErrorCode>(&err), None);
    }

    #[test]
    fn a_stale_if_match_refuses_the_update_and_the_delete() {
        let (_dir, mut backend, ids) = store(&[ALONE]);
        let update = backend.update_item("cal", &ids[0], ALONE.into(), Some("stale"));
        let err = update.unwrap_err().to_string();
        assert!(err.starts_with("Precondition failed"), "{err}");
        assert!(err.contains("`stale`"), "{err}");

        let delete = backend.delete_item("cal", &ids[0], Some("stale"));
        assert!(
            delete
                .unwrap_err()
                .to_string()
                .starts_with("Precondition failed")
        );
        assert_eq!(backend.pending("cal"), 0);

        let etag = backend.get_item("cal", &ids[0]).unwrap().etag.unwrap();
        backend
            .delete_item("cal", &ids[0], Some(&format!("\"{etag}\"")))
            .unwrap();
        assert_eq!(backend.pending("cal"), 1);
        assert!(backend.get_item("cal", &ids[0]).is_err());
    }

    #[test]
    fn a_series_started_before_a_window_lists_in_it() {
        let series = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\n\
            BEGIN:VEVENT\r\nUID:weekly@example.org\r\nDTSTAMP:20200101T000000Z\r\n\
            DTSTART:20200106T090000Z\r\nRRULE:FREQ=WEEKLY\r\nSUMMARY:Weekly\r\n\
            END:VEVENT\r\nEND:VCALENDAR\r\n";
        let (_dir, mut backend, ids) = store(&[series, ALONE]);
        let range = CalendarTimeRange {
            start: Some("20261012T000000Z".into()),
            end: Some("20261019T000000Z".into()),
        };

        let items = backend
            .list_items(
                "cal",
                CalendarItemQuery {
                    range: Some(&range),
                    ..Default::default()
                },
            )
            .unwrap()
            .items;

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, ids[0]);
        assert_eq!(
            Event::try_occurrences(&items[0], Some(&range)).unwrap()[0]
                .start
                .as_deref(),
            Some("2026-10-12T09:00:00Z")
        );
    }

    #[test]
    fn an_online_meeting_in_an_undeclared_store_queues_nothing() {
        let (_dir, mut backend, ids) = store(&[ALONE]);

        let err = backend.create_item("cal", MEETING.into()).unwrap_err();
        let code = code_of(&err);
        assert_eq!(code, Some(ErrorCode::Unsupported), "{err:#}");

        let err = format!("{err:#}");
        assert!(err.starts_with("Stage the pimdir action"), "{err}");
        assert!(err.contains("calendar.online-meeting"), "{err}");
        assert!(err.contains("no source of this store declares it"), "{err}");

        let asked = ALONE.replace("SUMMARY", "X-PIMDIR-ONLINE-MEETING:TRUE\r\nSUMMARY");
        let err = backend.update_item("cal", &ids[0], asked.into(), None);
        assert!(err.is_err());

        assert_eq!(backend.pending("cal"), 0);
    }

    #[test]
    fn an_online_meeting_a_source_does_not_support_names_it() {
        let (dir, mut backend, _) = store(&[ALONE]);
        declare_meeting(&dir, capability::PimdirSupport::None);

        let err = backend.create_item("cal", MEETING.into()).unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains("source caldav does not support it"), "{err}");
        assert_eq!(backend.pending("cal"), 0);
    }

    #[test]
    fn an_online_meeting_a_source_declares_fully_or_in_part_is_queued() {
        for support in [PimdirSupport::Full, PimdirSupport::Partial] {
            let (dir, mut backend, ids) = store(&[ALONE]);
            declare_meeting(&dir, support);

            backend.create_item("cal", MEETING.into()).unwrap();

            let asked = ALONE.replace("SUMMARY", "X-PIMDIR-ONLINE-MEETING:TRUE\r\nSUMMARY");
            backend
                .update_item("cal", &ids[0], asked.into(), None)
                .unwrap();

            assert_eq!(backend.pending("cal"), 2, "{support:?}");
        }
    }

    #[test]
    fn an_online_meeting_the_event_already_asked_for_is_no_new_ask() {
        // NOTE: the ask lands while the source supports it, which it
        // stops declaring afterwards.
        let (dir, mut backend, ids) = store(&[ALONE]);
        declare_meeting(&dir, PimdirSupport::Full);
        let asked = ALONE.replace("SUMMARY", "X-PIMDIR-ONLINE-MEETING:TRUE\r\nSUMMARY");
        backend
            .update_item("cal", &ids[0], asked.clone().into(), None)
            .unwrap();

        let mut owner = owner(dir.path());
        owner.drain().unwrap();
        drop(owner);
        declare_meeting(&dir, PimdirSupport::None);
        assert_eq!(backend.pending("cal"), 0);

        let edited = asked.replace("SUMMARY:Focus", "SUMMARY:Deep focus");
        backend
            .update_item("cal", &ids[0], edited.into(), None)
            .unwrap();

        assert_eq!(backend.pending("cal"), 1);
    }

    /// An update is pushed by the sources binding its item, so another
    /// source syncing the calendar and declaring the capability does not
    /// make the ask one somebody acts on.
    #[test]
    fn an_online_meeting_on_an_update_is_gated_by_the_item_sources() {
        let (dir, mut backend, ids) = store(&[ALONE]);

        // NOTE: a checkpoint makes `gcal` sync the calendar without
        // binding the item, which `caldav` alone binds and declares
        // nothing for.
        let mut owner = PimdirStore::open(dir.path())
            .unwrap()
            .for_source("gcal")
            .unwrap();
        owner
            .write(vec![PimdirWriteOp::SetCheckpoint {
                collection: PimdirCollectionId("cal".into()),
                checkpoint: PimdirCheckpoint(b"token".to_vec()),
            }])
            .unwrap();
        let declaration: Vec<_> = CALENDAR
            .iter()
            .map(|name| PimdirCapability {
                collection: None,
                name: name.to_string(),
                support: PimdirSupport::Full,
                detail: None,
            })
            .collect();
        owner.declare("gcal", &declaration).unwrap();
        drop(owner);

        let asked = ALONE.replace("SUMMARY", "X-PIMDIR-ONLINE-MEETING:TRUE\r\nSUMMARY");
        let err = backend
            .update_item("cal", &ids[0], asked.into(), None)
            .unwrap_err();
        let err = format!("{err:#}");

        assert!(err.contains("calendar.online-meeting"), "{err}");
        assert_eq!(backend.pending("cal"), 0);
    }

    /// A calendar whose source takes no to-do refuses one, created or
    /// edited in, naming the way out.
    #[test]
    fn a_to_do_into_an_events_only_calendar_names_the_way_out() {
        let todo = |uid: &str| {
            resource(&component(
                "VTODO",
                &format!("UID:{uid}\r\nSUMMARY:Call back\r\n"),
            ))
        };
        let (dir, mut backend, ids) = store(&[ALONE]);

        let mut owner = owner(dir.path());
        let mut declaration: Vec<_> = CALENDAR
            .iter()
            .map(|name| PimdirCapability {
                collection: None,
                name: name.to_string(),
                support: PimdirSupport::Full,
                detail: None,
            })
            .collect();
        declaration.push(PimdirCapability {
            collection: Some("cal".into()),
            name: CALENDAR_COMPONENT_VTODO.into(),
            support: PimdirSupport::None,
            detail: Some("events only".into()),
        });
        owner.declare("caldav", &declaration).unwrap();
        drop(owner);

        let created = backend
            .create_item("cal", todo("todo@example.org").into())
            .unwrap_err();
        let created = format!("{created:#}");
        let updated = backend
            .update_item("cal", &ids[0], todo("alone@example.org").into(), None)
            .unwrap_err();
        let updated = format!("{updated:#}");

        for err in [created, updated] {
            assert!(err.starts_with("Stage the pimdir action:"), "{err}");
            assert!(err.contains("takes no to-do"), "{err}");
            assert!(err.contains("caldav"), "{err}");
            assert!(err.contains("events only"), "{err}");
            assert!(err.contains("calendar.component.vtodo none"), "{err}");
            assert!(err.contains("-k/--calendar"), "{err}");
        }
        assert_eq!(backend.pending("cal"), 0);
    }

    /// `calendar.component.vtodo` is read only where a row states it
    /// (pimdir STORAGE §15.6): `none` source-wide refuses a to-do, a row on
    /// the calendar overrides the source-wide one, and a declaration
    /// stating nothing of it, as one written before it was named, refuses
    /// nothing.
    #[test]
    fn a_to_do_is_gated_only_where_a_row_states_it() {
        let todo = resource(&component(
            "VTODO",
            "UID:todo@example.org\r\nSUMMARY:Call back\r\n",
        ));
        let row = |collection: Option<&str>, support| PimdirCapability {
            collection: collection.map(Into::into),
            name: CALENDAR_COMPONENT_VTODO.into(),
            support,
            detail: None,
        };

        let cases = [
            (vec![row(None, PimdirSupport::None)], false),
            (vec![], true),
            (vec![row(None, PimdirSupport::Full)], true),
            (
                vec![
                    row(None, PimdirSupport::None),
                    row(Some("cal"), PimdirSupport::Full),
                ],
                true,
            ),
        ];

        for (rows, accepted) in cases {
            let (dir, mut backend, _) = store(&[ALONE]);
            let mut owner = owner(dir.path());
            let mut declaration: Vec<_> = CALENDAR
                .iter()
                .map(|name| PimdirCapability {
                    collection: None,
                    name: name.to_string(),
                    support: PimdirSupport::Full,
                    detail: None,
                })
                .collect();
            declaration.extend(rows.clone());
            owner.declare("caldav", &declaration).unwrap();
            drop(owner);

            let created = backend.create_item("cal", todo.clone().into());
            assert_eq!(created.is_ok(), accepted, "{rows:?}: {created:?}");
            assert_eq!(backend.pending("cal"), usize::from(accepted), "{rows:?}");
        }
    }

    #[test]
    fn a_create_whose_uid_is_live_or_queued_is_refused() {
        let (_dir, mut backend, _) = store(&[ALONE]);
        let fresh = ALONE.replace("alone@example.org", "fresh@example.org");
        backend.create_item("cal", fresh.clone().into()).unwrap();

        let live = backend.create_item("cal", ALONE.into()).unwrap_err();
        let queued = backend.create_item("cal", fresh.into()).unwrap_err();

        assert_eq!(code_of(&live), Some(ErrorCode::ItemDuplicate));
        assert!(
            format!("{live:#}").contains("as item 1; update"),
            "{live:#}"
        );
        assert_eq!(code_of(&queued), Some(ErrorCode::ItemDuplicate));
        assert!(format!("{queued:#}").contains("queued"), "{queued:#}");
        assert_eq!(backend.pending("cal"), 1);
    }

    /// A create the store refuses leaves no body behind: the body is
    /// written in the transaction appending its row, after every check
    /// passed, never before.
    #[test]
    fn a_refused_create_leaves_no_body_in_the_tree() {
        let (dir, mut backend, _) = store(&[ALONE]);
        let before = blob_files(dir.path());

        let again = ALONE.replace("SUMMARY:Focus", "SUMMARY:Focus again");
        backend.create_item("cal", again.into()).unwrap_err();

        assert_eq!(blob_files(dir.path()), before);
        assert_eq!(backend.pending("cal"), 0);
    }

    /// An edit names the body it was made against: when the item holds
    /// another by the time the store's owner applies it, the owner parks
    /// it rather than drop the other write, and `pimdir status` shows it.
    #[test]
    fn an_edit_whose_body_changed_underneath_is_parked() {
        let (dir, mut backend, ids) = store(&[ALONE]);
        let mine = ALONE.replace("SUMMARY:Focus", "SUMMARY:Mine");
        let theirs = ALONE.replace("SUMMARY:Focus", "SUMMARY:Theirs");

        let etag = backend.get_item("cal", &ids[0]).unwrap().etag.unwrap();
        backend
            .update_item("cal", &ids[0], mine.into(), Some(&etag))
            .unwrap();

        let (landed, applied, parked) = land_and_drain(&dir, &backend, &theirs, false);
        assert_eq!((applied, parked), (0, 1));

        let held = backend.get_item("cal", &ids[0]).unwrap();
        assert_eq!(held.contents, theirs.as_bytes());

        let status = backend.raw().status().unwrap();
        assert_eq!(status.parked.len(), 1, "{:?}", status.parked);
        let parked = &status.parked[0];
        assert_eq!(parked.kind, "update");
        assert!(parked.error.contains(&etag), "{}", parked.error);
        assert!(parked.error.contains(&landed), "{}", parked.error);
    }

    /// A parked row lists in the queue's one shape (pimalaya-cli's output
    /// contract): the event it updates as `itemId`, the summary of the
    /// body it pins, its attempts and why it was parked; a pending
    /// creation its `linkId`, its attempts and `error` `null`.
    #[test]
    fn a_parked_and_a_pending_row_list_in_one_shape() {
        let (dir, mut backend, ids) = store(&[ALONE]);
        let mine = ALONE.replace("SUMMARY:Focus", "SUMMARY:Mine");
        let theirs = ALONE.replace("SUMMARY:Focus", "SUMMARY:Theirs");

        let etag = backend.get_item("cal", &ids[0]).unwrap().etag.unwrap();
        backend
            .update_item("cal", &ids[0], mine.into(), Some(&etag))
            .unwrap();
        land_and_drain(&dir, &backend, &theirs, false);

        let fresh = ALONE.replace("alone@example.org", "fresh@example.org");
        backend.create_item("cal", fresh.into()).unwrap();

        let parked = backend.raw().parked_rows(None).unwrap();
        let [parked] = &parked[..] else {
            panic!("{parked:?}");
        };
        assert_eq!(parked.kind, "update");
        assert_eq!(parked.link_id, None);
        assert_eq!(parked.item_id.as_deref(), Some(ids[0].as_str()));
        assert_eq!(parked.summary.as_deref(), Some("Mine"));
        assert!(!parked.unconfirmed);
        assert!(parked.error.as_ref().is_some_and(|err| err.contains(&etag)));

        let queued = backend.raw().pending_rows(None).unwrap().0;
        let [queued] = &queued[..] else {
            panic!("{queued:?}");
        };
        assert_eq!(queued.kind, "add");
        assert_eq!(queued.link_id.as_deref(), Some("fresh@example.org"));
        assert_eq!(queued.item_id, None);
        assert_eq!(queued.attempts, 0);
        assert_eq!(queued.error, None);
    }

    /// A delete gated on a version names the body it deletes (pimdir
    /// STORAGE §15.3): when the item holds another by the time the store's
    /// owner applies it, the owner parks it rather than delete a body
    /// nobody read, and `pimdir status` shows it.
    #[test]
    fn a_delete_whose_body_changed_underneath_is_parked() {
        let (dir, mut backend, ids) = store(&[ALONE]);
        let theirs = ALONE.replace("SUMMARY:Focus", "SUMMARY:Theirs");

        let etag = backend.get_item("cal", &ids[0]).unwrap().etag.unwrap();
        backend.delete_item("cal", &ids[0], Some(&etag)).unwrap();

        let (landed, applied, parked) = land_and_drain(&dir, &backend, &theirs, false);
        assert_eq!((applied, parked), (0, 1));

        let held = backend.get_item("cal", &ids[0]).unwrap();
        assert_eq!(held.contents, theirs.as_bytes());

        let status = backend.raw().status().unwrap();
        assert_eq!(status.parked.len(), 1, "{:?}", status.parked);
        let parked = &status.parked[0];
        assert_eq!(parked.kind, "remove");
        assert!(parked.error.contains(&etag), "{}", parked.error);
        assert!(parked.error.contains(&landed), "{}", parked.error);
    }

    /// A delete gated on no version read no body, and deletes whatever the
    /// item holds by the time the store's owner applies it.
    #[test]
    fn a_delete_naming_no_version_removes_whatever_the_item_holds() {
        let (dir, mut backend, ids) = store(&[ALONE]);
        let theirs = ALONE.replace("SUMMARY:Focus", "SUMMARY:Theirs");

        backend.delete_item("cal", &ids[0], None).unwrap();

        let (_, applied, parked) = land_and_drain(&dir, &backend, &theirs, false);
        assert_eq!((applied, parked), (1, 0));
        assert!(backend.get_item("cal", &ids[0]).is_err());
        assert!(backend.raw().status().unwrap().parked.is_empty());
    }

    /// calendula decides no conflict, so its writes name none (pimdir
    /// STORAGE §15.3): a delete or an edit meeting one is parked by the
    /// store's owner, the item and its diverging body kept, and `pimdir
    /// status` shows it.
    #[test]
    fn a_delete_or_an_edit_over_a_conflicted_item_is_parked() {
        let theirs = ALONE.replace("SUMMARY:Focus", "SUMMARY:Theirs");
        let mine = ALONE.replace("SUMMARY:Focus", "SUMMARY:Mine");

        for action in ["remove", "update"] {
            let (dir, mut backend, ids) = store(&[ALONE]);
            match action {
                "remove" => backend.delete_item("cal", &ids[0], None).unwrap(),
                _ => backend
                    .update_item("cal", &ids[0], mine.clone().into(), None)
                    .unwrap(),
            }

            let (_, applied, parked) = land_and_drain(&dir, &backend, &theirs, true);
            assert_eq!((applied, parked), (0, 1), "{action}");

            let status = backend.raw().status().unwrap();
            assert_eq!(status.parked.len(), 1, "{:?}", status.parked);
            assert_eq!(status.parked[0].kind, action);
            assert!(
                status.parked[0].error.contains("conflict"),
                "{}",
                status.parked[0].error
            );
        }
    }

    /// A store its sync engine has not created, a database declaring
    /// tables at `user_version` 0, another program's, a draft's store and
    /// a later one whose floors are above storage-v1 are refused with
    /// io-pimdir's code and a message saying what to run or upgrade, never
    /// to delete the store; a later store whose floors allow opens.
    #[test]
    fn a_store_calendula_cannot_open_carries_its_code() {
        use std::{
            fs::OpenOptions,
            io::{Seek, SeekFrom, Write},
        };

        let open = |dir: &TempDir| Opened::new(dir.path(), None).err().unwrap();

        let created = || {
            let dir = tempfile::tempdir().unwrap();
            PimdirStore::open(dir.path()).unwrap();
            dir
        };
        let uncreated = open(&tempfile::tempdir().unwrap());

        // NOTE: SQLite keeps `PRAGMA user_version` big-endian at offset 60
        // of the database header.
        let stamped = |version: u32| {
            let dir = created();
            let mut db = OpenOptions::new()
                .write(true)
                .open(dir.path().join("pimdir.db"))
                .unwrap();
            db.seek(SeekFrom::Start(60)).unwrap();
            db.write_all(&version.to_be_bytes()).unwrap();
            drop(db);
            open(&dir)
        };
        let foreign = stamped(0);

        let altered = |sql: &str| {
            let dir = created();
            let db = Connection::open(dir.path().join("pimdir.db")).unwrap();
            db.execute_batch("PRAGMA ignore_check_constraints = ON;")
                .unwrap();
            db.execute_batch(sql).unwrap();
            drop(db);
            dir
        };
        let earlier = open(&altered(
            "UPDATE store_meta SET format_version = 'storage-draft-17'",
        ));
        let later = "UPDATE store_meta SET format_version = 'storage-v2', version = 2;
             PRAGMA user_version = 2;";
        let readable = altered(later);
        Opened::new(readable.path(), None).unwrap();
        let newer = open(&altered(&format!(
            "{later} UPDATE store_meta SET read_version = 2, produce_version = 2;"
        )));

        assert_eq!(code_of(&uncreated), Some(ErrorCode::StoreUncreated));
        assert_eq!(code_of(&foreign), Some(ErrorCode::StoreForeign));
        assert_eq!(code_of(&earlier), Some(ErrorCode::StoreVersion));
        assert_eq!(code_of(&newer), Some(ErrorCode::StoreVersion));
        assert!(
            format!("{earlier:#}").contains("move its directory aside"),
            "{earlier:#}"
        );
        assert!(
            format!("{newer:#}").contains("upgrade calendula"),
            "{newer:#}"
        );
        for err in [uncreated, foreign, earlier, newer] {
            assert!(!format!("{err:#}").contains("delete"), "{err:#}");
        }
    }

    /// An item whose blob is gone holds no version: `--if-match` naming
    /// its former hash is stale, and an update naming none is queued over
    /// whatever the item holds, as cardamum does.
    #[test]
    fn a_write_over_a_missing_body_matches_no_version() {
        let (dir, mut backend, ids) = store(&[ALONE]);
        let former = backend
            .raw()
            .item("cal", &ids[0])
            .unwrap()
            .object
            .unwrap()
            .0;
        for blob in blob_files(dir.path()) {
            fs::remove_file(blob).unwrap();
        }

        let stale = backend
            .update_item("cal", &ids[0], ALONE.as_bytes().to_vec(), Some(&former))
            .unwrap_err();
        assert_eq!(
            code_of(&stale),
            Some(ErrorCode::PreconditionFailed),
            "{stale:#}"
        );
        let stale = backend
            .delete_item("cal", &ids[0], Some(&former))
            .unwrap_err();
        assert_eq!(
            code_of(&stale),
            Some(ErrorCode::PreconditionFailed),
            "{stale:#}"
        );
        assert_eq!(backend.pending("cal"), 0);

        backend
            .update_item("cal", &ids[0], ALONE.as_bytes().to_vec(), None)
            .unwrap();
        assert_eq!(backend.pending("cal"), 1);
    }

    /// A body the store cannot read is an `event-unreadable` entry, kept on
    /// the page holding its item: the item past a page takes
    /// its entry to the next. One its blob tree no longer holds is not
    /// hydrated and not an error (pimdir GUIDE §14): it lists as an
    /// unfetched one, no entry and no version, and its read answers
    /// `body-pending`, as Himalaya reads such a message.
    #[cfg(unix)]
    #[test]
    fn a_body_the_store_cannot_serve_is_an_entry_on_its_page() {
        let (_dir, mut backend, ids) = store(&[INVITATION, ALONE]);
        poison(&backend, &[&ids[0]]);
        let stored = backend.raw().item("cal", &ids[1]).unwrap();
        let blob = backend.session.blobs.path(stored.object.as_ref().unwrap());
        fs::remove_file(blob.unwrap()).unwrap();

        let events = CalendarItemQuery {
            kind: Some(PimComponentKind::Event),
            ..Default::default()
        };
        let listed = backend.list_items("cal", events).unwrap();
        let [bodiless] = &listed.items[..] else {
            panic!("{:?}", listed.items);
        };
        assert_eq!(bodiless.id, ids[1]);
        assert!(bodiless.contents.is_empty());
        assert_eq!(bodiless.etag, None);

        let [unread] = &listed.errors[..] else {
            panic!("{:?}", listed.errors);
        };
        assert_eq!(unread.id.as_deref(), Some(ids[0].as_str()));
        assert_eq!(unread.code, Some(ErrorCode::EventUnreadable));
        assert!(
            unread.error.starts_with("Cannot read the body"),
            "{unread:?}"
        );
        assert!(!unread.sources.is_empty(), "{unread:?}");

        let err = backend.get_item("cal", &ids[1]).unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::BodyPending), "{err:#}");
        assert_eq!(
            err.to_string(),
            format!(
                "Item `{}` in calendar `cal` is not downloaded yet (body not \
                 fetched); run a sync to hydrate it",
                ids[1]
            )
        );

        let second = backend.client.list_items("cal", Some(2), Some(1), events);
        let listed = second.unwrap();
        assert!(listed.errors.is_empty(), "{:?}", listed.errors);
        assert_eq!(listed.items[0].id, ids[1]);

        let page = backend.client.list_items("cal", Some(1), Some(1), events);
        let page = page.unwrap();
        assert!(page.items.is_empty());
        assert!(page.more);
        assert_eq!(page.errors.len(), 1, "{:?}", page.errors);
        assert_eq!(page.errors[0].id.as_deref(), Some(ids[0].as_str()));
    }

    /// TWN-3: a write to a calendar no source syncs is refused, nothing
    /// queued, since nobody would push it.
    #[test]
    fn a_write_no_source_would_push_is_refused() {
        let dir = store_dir();
        let store = PimdirStore::open(dir.path()).unwrap();
        store.ensure_collection("cal", CALENDAR_KIND).unwrap();
        drop(store);
        let mut backend = Opened::new(dir.path(), None).unwrap();

        let err = backend
            .create_item("cal", ALONE.as_bytes().to_vec())
            .unwrap_err();

        assert_eq!(code_of(&err), Some(ErrorCode::NoPerformer), "{err:#}");
        assert!(err.to_string().contains("run a sync first"), "{err:#}");
        assert_eq!(backend.pending("cal"), 0);
    }

    /// A write the next sync pushes is confirmed as queued, never as done.
    #[test]
    fn a_write_is_confirmed_as_queued() {
        use clap::Parser;
        use pimalaya_cli::printer::Printer;

        use crate::shared::event::{
            create::EventCreateCommand, delete::EventDeleteCommand, update::EventUpdateCommand,
        };

        /// A printer keeping what it is handed, as text.
        #[derive(Default)]
        struct Capture(String);

        impl Printer for Capture {
            fn out<T: Display + Serialize>(&mut self, data: T) -> Result<()> {
                self.0.push_str(&data.to_string());
                Ok(())
            }

            fn event<T: Display + Serialize>(&mut self, _event: T) -> Result<()> {
                Ok(())
            }

            fn out_bytes(&mut self, _bytes: Bytes) -> Result<()> {
                Ok(())
            }

            fn is_json(&self) -> bool {
                false
            }
        }

        let (dir, _, ids) = store(&[ALONE]);
        let client = || Opened::new(dir.path(), None).unwrap().client;
        let mut out = Capture::default();

        EventCreateCommand::try_parse_from(["create", "-k", "cal", "--summary", "Sync"])
            .unwrap()
            .execute(&mut out, &mut client())
            .unwrap();
        EventUpdateCommand::try_parse_from(["update", "-k", "cal", &ids[0], "--summary", "Sync"])
            .unwrap()
            .execute(&mut out, &mut client())
            .unwrap();
        EventDeleteCommand::try_parse_from(["delete", "-k", "cal", &ids[0]])
            .unwrap()
            .execute(&mut out, &mut client())
            .unwrap();

        let lines: Vec<&str> = out.0.lines().collect();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(
            lines[0].ends_with("` queued for the next sync"),
            "{lines:?}"
        );
        assert_eq!(
            lines[1],
            format!("Event `{}` update queued for the next sync", ids[0])
        );
        assert_eq!(
            lines[2],
            format!("Event `{}` deletion queued for the next sync", ids[0])
        );
    }

    /// A collector holds the staging lock exclusively across its file
    /// walk and deletes every body no row pins (pimdir STORAGE §8), so a
    /// body landing in the tree while it runs is one it may delete before
    /// the enqueue pins it: the queued action then names a body that is
    /// gone. A write waits for the collector before writing anything.
    #[test]
    fn a_write_puts_no_body_in_the_tree_while_a_collector_runs() {
        let (dir, mut backend, ids) = store(&[ALONE]);
        let before = blob_files(dir.path());

        let created = ALONE.replace("alone@example.org", "new@example.org");
        let edited = ALONE.replace("SUMMARY:Focus", "SUMMARY:Deep focus");

        thread::scope(|scope| {
            // NOTE: what `collect_garbage` takes, held here across the
            // window, and released by unwinding if the assertion fails.
            let collector = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(dir.path().join("objects.lock"))
                .unwrap();
            collector.lock().unwrap();

            let writer = scope.spawn(|| {
                backend.create_item("cal", created.into()).unwrap();
                backend
                    .update_item("cal", &ids[0], edited.into(), None)
                    .unwrap();
            });

            let deadline = Instant::now() + Duration::from_millis(300);
            while Instant::now() < deadline && blob_files(dir.path()) == before {
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(
                blob_files(dir.path()),
                before,
                "a body landed while the collector held the staging lock"
            );

            drop(collector);
            writer.join().unwrap();
        });

        let mut owner = owner(dir.path());
        owner.drain().unwrap();
        owner.collect_garbage().unwrap();
        drop(owner);

        let mut backend = Opened::new(dir.path(), None).unwrap();
        let items = backend
            .list_items("cal", CalendarItemQuery::default())
            .unwrap()
            .items;
        assert_eq!(items.len(), 2);
        for item in items {
            backend.get_item("cal", &item.id).unwrap();
        }
    }

    /// Every page of a listing holds the items the whole of it holds at the
    /// same places, and a window keeps every shape an event takes: a long
    /// one, an all-day one, a series begun years before, an occurrence moved
    /// in and an override without its master.
    #[test]
    fn a_mixed_calendar_lists_by_page_and_by_window() {
        let bodies = mixed_calendar();
        let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
        let (_dir, mut backend, ids) = store(&bodies);
        assert_eq!(ids.len(), bodies.len());

        let query = CalendarItemQuery {
            kind: Some(PimComponentKind::Event),
            ..Default::default()
        };
        let whole = backend.list_items("cal", query).unwrap().items;
        assert!(whole.len() < ids.len());
        for size in [1, 4, 7] {
            let mut walked = Vec::new();
            for page in 1.. {
                let client = &mut backend.client;
                let listed = client.list_items("cal", Some(page), Some(size), query);
                let listed = listed.unwrap();
                walked.extend(listed.items);
                if !listed.more {
                    break;
                }
            }
            assert_eq!(walked, whole, "{size}");
        }

        let hinted = CalendarItemQuery {
            uid: Some("moved@example.org"),
            ..query
        };
        let moved = backend.list_items("cal", hinted).unwrap().items;
        assert_eq!(found(&moved, "moved@example.org").len(), 2);

        let week = CalendarTimeRange {
            start: Some("20261012T000000Z".into()),
            end: Some("20261019T000000Z".into()),
        };
        let window = CalendarItemQuery {
            range: Some(&week),
            ..query
        };
        let listed = backend.list_items("cal", window).unwrap().items;
        let occurrences = listed
            .iter()
            .flat_map(|item| Event::try_occurrences(item, Some(&week)).unwrap());
        let mut summaries: Vec<String> = occurrences.filter_map(|event| event.summary).collect();
        summaries.sort();
        let expected = [
            "All day",
            "Escaped",
            "Later instance",
            "Long",
            "Moved out",
            "Single 10 2",
            "Weekly",
        ];
        assert_eq!(summaries, expected);
    }
}
