//! # Event update
//!
//! The `event update` command, replacing one VEVENT of the selected
//! calendar, from an iCalendar source, from field flags, from the
//! composer, or from any combination of the three.

use core::fmt;

use anyhow::{Result, bail};
use clap::Parser;
use jiff::Timestamp;
use pimalaya_cli::{printer::Printer, sanitize};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    client::Client,
    error::item::event_missing,
    shared::{
        arg::{CalendarIdArg, IcalComposerArgs, SendUpdatesArg},
        composer::IcalComposer,
        event::{
            delete, ensure_event, ensure_event_source,
            fields::{EventFieldsArgs, revise},
        },
        ical::read_source,
    },
};
use io_pim::capability::PimCapability;

/// Overwrite an existing event from an iCalendar source.
///
/// The source, the field flags and `-i` stack: the source replaces the
/// event's bytes, the flags set the properties they name on it, and `-i`
/// opens the result in the composer. The whole component is replaced, so
/// a source has to carry every property the event keeps: what it omits
/// is dropped.
///
/// With no source the event is read from the backend first, and the
/// version it answered guards the write; `--summary "New title"` alone
/// then changes the title and nothing else. A `--start` given without
/// `--end` or `--duration` moves the event, which keeps its length. An
/// empty text or person flag removes its property: `--location ""`.
///
/// Whatever it writes, the event is marked as revised then: `DTSTAMP`
/// is set to the time of the write, in UTC, and `LAST-MODIFIED` to the
/// same instant when the event carries one.
///
/// The flags cover the common fields and one display alarm before the
/// start (`--alarm`); a recurrence, any other alarm, a conference link
/// and a hand-written `VTIMEZONE` are left to the composer, the complete
/// surface. `--online-meeting` asks a pimdir
/// store's sync engine to create a meeting, and is refused elsewhere.
///
/// JSON output: `{"id", "queued"}`, the event the backend updated and
/// whether a sync engine applies the write later.
#[derive(Debug, Parser)]
pub struct EventUpdateCommand {
    #[command(flatten)]
    pub calendar: CalendarIdArg,
    /// Gate the update on this ETag, as returned by a previous read.
    ///
    /// The update only lands if the backend still holds that version
    /// (RFC 9110 `If-Match`), which is how a concurrent write is caught.
    /// With no source the command sends the ETag it read when this is
    /// omitted.
    #[arg(long, value_name = "ETAG")]
    pub if_match: Option<String>,
    /// The composer the event is refined in before it is written.
    #[command(flatten)]
    pub composer: IcalComposerArgs,
    /// The properties the command sets on the event.
    #[command(flatten)]
    pub fields: EventFieldsArgs,
    /// Whom a gcal update mails.
    #[command(flatten)]
    pub send_updates: SendUpdatesArg,
    /// Event to update, as `event list` reports it.
    #[arg(value_name = "EVENT-ID")]
    pub event_id: String,
    /// iCalendar replacing the current contents: a path to a file, raw
    /// iCalendar contents, or `-` for stdin. Omit to start from the
    /// stored event.
    #[arg(value_name = "ICAL")]
    pub ical: Option<String>,
}

impl EventUpdateCommand {
    pub fn execute(self, printer: &mut impl Printer, client: &mut Client) -> Result<()> {
        self.execute_at(printer, client, Timestamp::now)
    }

    /// Runs the update, `now` telling the instant the event is revised
    /// at when it is written.
    ///
    /// The refresh is this shared pipeline's rather than each backend's,
    /// so every backend stores an event revised alike; a projected one
    /// maps `DTSTAMP` and `LAST-MODIFIED` as its projection says.
    pub fn execute_at(
        mut self,
        printer: &mut impl Printer,
        client: &mut Client,
        now: impl Fn() -> Timestamp,
    ) -> Result<()> {
        let mut capabilities = vec![PimCapability::EventUpdate];
        if self.if_match.is_some() {
            capabilities.push(PimCapability::EventUpdateIfMatch);
        }
        if self.fields.online_meeting {
            capabilities.push(PimCapability::EventAddOnlineMeeting);
        }
        if self.send_updates.send_updates.is_some() {
            capabilities.push(PimCapability::EventUpdateSendUpdates);
        }
        client.require(&capabilities)?;

        if self.ical.is_none() && self.fields.is_empty() && !self.composer.interactive {
            bail!("Nothing to update; give an iCalendar, a field flag, or -i to edit the event");
        }

        self.fields.check_backend(client.backend_name())?;

        let calendar_id = client.account.calendar_id(self.calendar.id)?;
        let missing = |err| event_missing(err, &self.event_id, &calendar_id);

        // NOTE: reading the stored bytes also gives the version they are
        // being changed from, so an edit that took a minute cannot
        // silently overwrite a write that landed during it. A source
        // replaces them, but only once the resource reads as an event.
        let (base, etag) = match &self.ical {
            Some(source) => {
                let base = read_source(source)?;
                ensure_event_source(&base)?;
                delete::check(client, &calendar_id, &self.event_id)?;
                (base, None)
            }
            None => {
                let item = client
                    .get_item(&calendar_id, &self.event_id)
                    .map_err(missing)?;
                ensure_event(&item.contents, &self.event_id, &calendar_id)?;
                (item.contents, item.etag)
            }
        };

        // NOTE: the event's own zone first, the local one only for an
        // event naming none.
        self.fields.inherit_zone(&base);
        self.fields.anchor_floating(client.backend_name());

        let read = (self.if_match.is_none() && etag.is_some()).then_some(base.as_slice());
        let if_match = self.if_match.or(etag);
        let send_updates = self.send_updates.send_updates;
        let seed = self.fields.apply_keeping_length(&base)?;

        if !self.composer.interactive {
            let contents = revise(&seed, now())?;
            client
                .update_item(
                    &calendar_id,
                    &self.event_id,
                    &contents,
                    if_match.as_deref(),
                    read,
                    send_updates,
                )
                .map_err(missing)?;

            return printer.out(EventUpdateOutput::Applied(EventUpdatedOutput {
                id: self.event_id,
                queued: client.queues_writes(),
            }));
        }

        let composer = IcalComposer {
            command: client.account.event_composer(self.composer.composer)?,
        };

        // NOTE: reading the event is the one thing that has to happen
        // before the editor, so its connection is dropped here rather
        // than left idle for the minutes an edit takes: a server closes
        // such a connection, and the update below opens a fresh one.
        client.close();

        let Some(draft) = composer.edit(printer, &seed)? else {
            return printer.out(EventUpdateOutput::Abandoned {});
        };

        // NOTE: stamped once the edit is over, the instant it is written,
        // whatever the editor left in DTSTAMP.
        let updated = revise(&draft.contents, now()).and_then(|contents| {
            client
                .update_item(
                    &calendar_id,
                    &self.event_id,
                    &contents,
                    if_match.as_deref(),
                    read,
                    send_updates,
                )
                .map_err(missing)
        });

        draft.finish(updated)?;

        printer.out(EventUpdateOutput::Applied(EventUpdatedOutput {
            id: self.event_id,
            queued: client.queues_writes(),
        }))
    }
}

/// What `event update` prints, which is whether it wrote anything.
///
/// Untagged, so the write serializes exactly as it would on its own. The
/// second shape is reachable through `-i` alone, which `--json` refuses
/// to run.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum EventUpdateOutput {
    /// The event the backend updated.
    Applied(EventUpdatedOutput),
    /// Nothing, the edit having been abandoned: an empty object rather
    /// than null, so every payload of the command is a JSON object.
    Abandoned {},
}

impl fmt::Display for EventUpdateOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Applied(out) => out.fmt(f),
            Self::Abandoned {} => writeln!(f, "Event not updated"),
        }
    }
}

/// The event the backend updated.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EventUpdatedOutput {
    /// Backend-specific identifier of the updated event.
    pub id: String,
    /// Whether a sync engine applies the write later rather than now.
    pub queued: bool,
}

impl fmt::Display for EventUpdatedOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let id = sanitize::text(&self.id);

        match self.queued {
            true => writeln!(f, "Event `{id}` update queued for the next sync"),
            false => writeln!(f, "Event `{id}` successfully updated"),
        }
    }
}

#[cfg(all(test, any(feature = "vdir", feature = "pimdir")))]
mod tests {
    use core::fmt;

    use anyhow::Result;
    use clap::Parser;
    use jiff::Timestamp;
    use pimalaya_cli::{output::Bytes, printer::Printer};
    use serde::Serialize;

    use crate::{client::Client, shared::event::update::EventUpdateCommand};

    /// A printer dropping what it is handed.
    struct Quiet;

    impl Printer for Quiet {
        fn out<T: fmt::Display + Serialize>(&mut self, _data: T) -> Result<()> {
            Ok(())
        }

        fn event<T: fmt::Display + Serialize>(&mut self, _event: T) -> Result<()> {
            Ok(())
        }

        fn out_bytes(&mut self, _bytes: Bytes) -> Result<()> {
            Ok(())
        }

        fn is_json(&self) -> bool {
            true
        }
    }

    /// The instant the updates are written at: 2026-10-06 12:34:56 UTC.
    fn at() -> Timestamp {
        Timestamp::from_second(1_791_290_096).unwrap()
    }

    const EVENT: &str = concat!(
        "BEGIN:VCALENDAR\r\n",
        "VERSION:2.0\r\n",
        "PRODID:-//x//y//EN\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:1@example.org\r\n",
        "DTSTAMP:20260101T000000Z\r\n",
        "DTSTART:20261019T090000Z\r\n",
        "DTEND:20261019T100000Z\r\n",
        "SUMMARY:Stand-up\r\n",
        "LOCATION:Room 1\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );

    fn update(mut client: Client, args: &[&str]) -> Result<()> {
        let command = EventUpdateCommand::try_parse_from([&["update"], args].concat())?;
        command.execute_at(&mut Quiet, &mut client, at)
    }

    #[cfg(feature = "vdir")]
    mod vdir {
        use std::fs;

        use anyhow::Error;
        use clap::Parser;
        use tempfile::{TempDir, tempdir};

        use crate::{
            backend::Backend,
            client::Client,
            config::{AccountConfig, Config, VdirConfig},
            session::LoadedAccount,
            shared::event::{
                create::EventCreateCommand,
                delete::EventDeleteCommand,
                update::tests::{EVENT, Quiet, update},
            },
        };

        /// A vdir home holding one calendar, `cal`, carrying `body`.
        fn home(body: &str) -> (TempDir, String) {
            let dir = tempdir().unwrap();
            fs::create_dir(dir.path().join("cal")).unwrap();
            let id = client(&dir)
                .create_item("cal", body.as_bytes(), None)
                .unwrap();
            (dir, id)
        }

        fn client(dir: &TempDir) -> Client {
            let account = AccountConfig {
                vdir: Some(VdirConfig {
                    root: dir.path().to_path_buf(),
                }),
                ..Default::default()
            };
            let loaded = LoadedAccount::new(Config::default(), "a".into(), account);
            Client::unified(&loaded, Backend::Auto).unwrap()
        }

        fn stored(dir: &TempDir, id: &str) -> String {
            let item = client(dir).get_item("cal", id).unwrap();
            String::from_utf8(item.contents).unwrap()
        }

        #[test]
        fn an_update_from_flags_revises_the_dtstamp() {
            let (dir, id) = home(EVENT);

            update(client(&dir), &["-k", "cal", "--location", "", &id]).unwrap();

            assert_eq!(
                stored(&dir, &id),
                EVENT
                    .replace("DTSTAMP:20260101T000000Z", "DTSTAMP:20261006T123456Z")
                    .replace("LOCATION:Room 1\r\n", "")
            );
        }

        #[test]
        fn an_update_from_a_source_revises_its_last_modified_too() {
            let (dir, id) = home(EVENT);
            let source = EVENT.replace(
                "SUMMARY:Stand-up\r\n",
                "SUMMARY:Retro\r\nLAST-MODIFIED:20260102T000000Z\r\n",
            );

            update(client(&dir), &["-k", "cal", &id, &source]).unwrap();

            assert_eq!(
                stored(&dir, &id),
                source
                    .replace("DTSTAMP:20260101T000000Z", "DTSTAMP:20261006T123456Z")
                    .replace(
                        "LAST-MODIFIED:20260102T000000Z",
                        "LAST-MODIFIED:20261006T123456Z"
                    )
            );
        }

        #[test]
        fn an_online_meeting_is_refused_off_pimdir_by_name() {
            let (dir, id) = home(EVENT);

            let err = update(client(&dir), &["-k", "cal", "--online-meeting", &id]).unwrap_err();
            let err = format!("{err:#}");

            assert!(err.contains("--online-meeting"), "{err}");
            assert!(err.contains("vdir backend"), "{err}");
            assert_eq!(stored(&dir, &id), EVENT);
        }

        #[test]
        fn send_updates_is_refused_off_gcal_by_name_on_every_write() {
            let (dir, id) = home(EVENT);
            let refused = |err: Error| {
                let err = err.to_string();
                assert!(err.contains("--send-updates"), "{err}");
                assert!(err.contains("vdir backend"), "{err}");
            };

            refused(
                update(
                    client(&dir),
                    &[
                        "-k",
                        "cal",
                        "--summary",
                        "Retro",
                        "--send-updates",
                        "none",
                        &id,
                    ],
                )
                .unwrap_err(),
            );

            let delete = EventDeleteCommand::try_parse_from([
                "delete",
                "-k",
                "cal",
                "--send-updates",
                "none",
                &id,
            ])
            .unwrap();
            refused(delete.execute(&mut Quiet, &mut client(&dir)).unwrap_err());

            assert_eq!(stored(&dir, &id), EVENT);

            let create = EventCreateCommand::try_parse_from([
                "create",
                "-k",
                "cal",
                "--summary",
                "Retro",
                "--send-updates",
                "all",
            ])
            .unwrap();
            refused(create.execute(&mut Quiet, &mut client(&dir)).unwrap_err());

            let listed = client(&dir).list_items("cal", None, None, Default::default());
            assert_eq!(listed.unwrap().items.len(), 1);
        }
    }

    #[cfg(feature = "pimdir")]
    mod pimdir {
        use std::{ops::Deref, path::Path};

        use anyhow::Error;
        use clap::Parser;
        use io_pimdir::{
            capability::{CALENDAR, PimdirCapability, PimdirSupport},
            change::PimdirWriteOp,
            client::{
                PimdirSourceStore, PimdirStore, pim::CALENDAR_KIND, producer::PimdirProducer,
            },
            collection::{PimdirCheckpoint, PimdirCollectionId, PimdirScope},
        };
        use tempfile::{TempDir, tempdir};

        use crate::{
            backend::Backend,
            client::Client,
            config::{AccountConfig, Config, PimdirConfig},
            session::LoadedAccount,
            shared::event::{
                create::EventCreateCommand,
                delete::EventDeleteCommand,
                update::tests::{EVENT, Quiet, update},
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

        /// A store holding one calendar, `cal`, carrying `EVENT` as an item
        /// the `caldav` source applied, and its public id.
        fn store() -> (StoreDir, String) {
            let dir = store_dir();
            synced(dir.path(), None, "cal");

            client(&dir)
                .create_item("cal", EVENT.as_bytes(), None)
                .unwrap();

            let mut owner = owner(dir.path());
            owner.drain().unwrap();
            drop(owner);

            let id = client(&dir)
                .list_items("cal", None, None, Default::default())
                .unwrap()
                .items
                .remove(0)
                .id;
            (dir, id)
        }

        fn client(dir: &StoreDir) -> Client {
            let account = AccountConfig {
                pimdir: Some(PimdirConfig {
                    root: dir.path().to_path_buf(),
                    account: None,
                }),
                ..Default::default()
            };
            let loaded = LoadedAccount::new(Config::default(), "a".into(), account);
            Client::unified(&loaded, Backend::Auto).unwrap()
        }

        /// Declares every calendar capability for `caldav`, at `support`.
        fn declare(dir: &StoreDir, support: PimdirSupport) {
            let mut owner = owner(dir.path());
            let declaration: Vec<_> = CALENDAR
                .iter()
                .map(|name| PimdirCapability {
                    collection: None,
                    name: name.to_string(),
                    support,
                    detail: None,
                })
                .collect();
            owner.declare("caldav", &declaration).unwrap();
        }

        #[test]
        fn an_online_meeting_no_source_declares_is_refused_before_it_is_queued() {
            let (dir, id) = store();

            let err = update(client(&dir), &["-k", "cal", "--online-meeting", &id]).unwrap_err();
            let err = format!("{err:#}");

            assert!(err.contains("calendar.online-meeting"), "{err}");
            assert!(err.contains("no source of this store declares it"), "{err}");

            let item = client(&dir).get_item("cal", &id).unwrap();
            assert_eq!(item.contents, EVENT.as_bytes());
        }

        #[test]
        fn an_online_meeting_a_source_declares_is_queued_revised() {
            let (dir, id) = store();
            declare(&dir, PimdirSupport::Full);

            update(client(&dir), &["-k", "cal", "--online-meeting", &id]).unwrap();

            let item = client(&dir).get_item("cal", &id).unwrap();
            let contents = String::from_utf8(item.contents).unwrap();
            assert_eq!(
                contents,
                EVENT
                    .replace("DTSTAMP:20260101T000000Z", "DTSTAMP:20261006T123456Z")
                    .replace(
                        "LOCATION:Room 1\r\n",
                        "LOCATION:Room 1\r\nX-PIMDIR-ONLINE-MEETING:TRUE\r\n"
                    )
            );
        }
        /// `--send-updates` is gcal's: pimdir refuses it by name on every
        /// write, before anything is queued.
        #[test]
        fn send_updates_is_refused_by_name_and_queues_nothing() {
            let (dir, id) = store();
            let refused = |err: Error| {
                let err = err.to_string();
                assert!(err.contains("--send-updates"), "{err}");
                assert!(err.contains("pimdir backend"), "{err}");
            };

            let args = ["-k", "cal", "--summary", "Retro", "--send-updates", "none"];
            refused(update(client(&dir), &[&args[..], &[id.as_str()]].concat()).unwrap_err());

            let delete = EventDeleteCommand::try_parse_from([
                "delete",
                "-k",
                "cal",
                "--send-updates",
                "none",
                &id,
            ])
            .unwrap();
            refused(delete.execute(&mut Quiet, &mut client(&dir)).unwrap_err());

            let create =
                EventCreateCommand::try_parse_from([&["create"][..], &args[..]].concat()).unwrap();
            refused(create.execute(&mut Quiet, &mut client(&dir)).unwrap_err());

            let producer = PimdirProducer::open(dir.path(), "t");
            assert!(producer.unwrap().pending_actions("cal").unwrap().is_empty());
        }
    }
}
