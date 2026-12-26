//! # Event add
//!
//! The `event add` command, storing one VEVENT into the selected
//! calendar, from an iCalendar source, from field flags, from the
//! composer, or from any combination of the three.

use core::fmt;

use anyhow::{Result, bail};
use clap::Parser;
use pimalaya_cli::{printer::Printer, sanitize};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    client::Client,
    shared::{
        arg::{CalendarIdArg, IcalComposerArgs, SendUpdatesArg},
        composer::IcalComposer,
        event::{ensure_event_source, fields::EventFieldsArgs},
        ical::{blank_event, ensure_valid, read_source},
    },
};
use io_pim::capability::PimCapability;

/// Add a new event to a calendar, from an iCalendar source.
///
/// The source, the field flags and `-i` stack: the source is the event
/// to start from, the flags set the properties they name on it, and `-i`
/// opens the result in the composer. With no source the event is minted
/// fresh, carrying nothing but a `UID`, a `DTSTAMP` and a `DTSTART` of
/// now.
///
/// The flags cover the common fields and one display alarm before the
/// start (`--alarm`); a recurrence, any other alarm, a conference link
/// and a hand-written `VTIMEZONE` are left to the composer, the complete
/// surface. `--online-meeting` asks a pimdir
/// store's sync engine to create a meeting, and is refused elsewhere. An
/// event built from flags alone is checked before it is written; a
/// source goes to the backend as written.
///
/// The bytes are stored as given, so they carry the UID the event is
/// addressed by afterwards.
///
/// JSON output: `{"id", "queued"}`, the identifier the backend assigned
/// and whether a sync engine applies the write later.
#[derive(Debug, Parser)]
pub struct EventCreateCommand {
    #[command(flatten)]
    pub calendar: CalendarIdArg,
    /// The composer the event is refined in before it is written.
    #[command(flatten)]
    pub composer: IcalComposerArgs,
    /// The properties the command sets on the event.
    #[command(flatten)]
    pub fields: EventFieldsArgs,
    /// Whom a gcal create mails.
    #[command(flatten)]
    pub send_updates: SendUpdatesArg,
    /// iCalendar to store: a path to a file, raw iCalendar contents, or
    /// `-` for stdin. Omit to mint one.
    #[arg(value_name = "ICAL")]
    pub ical: Option<String>,
}

impl EventCreateCommand {
    pub fn execute(mut self, printer: &mut impl Printer, client: &mut Client) -> Result<()> {
        let mut capabilities = vec![PimCapability::EventAdd];
        if self.fields.online_meeting {
            capabilities.push(PimCapability::EventAddOnlineMeeting);
        }
        if self.send_updates.send_updates.is_some() {
            capabilities.push(PimCapability::EventUpdateSendUpdates);
        }
        client.require(&capabilities)?;

        if self.ical.is_none() && self.fields.is_empty() && !self.composer.interactive {
            bail!("Nothing to create; give an iCalendar, a field flag, or -i to compose one");
        }

        self.fields.check_backend(client.backend_name())?;
        self.fields.anchor_floating(client.backend_name());

        let calendar_id = client.account.calendar_id(self.calendar.id)?;

        let base = match &self.ical {
            Some(source) => {
                let base = read_source(source)?;
                ensure_event_source(&base)?;
                base
            }
            None => blank_event()?,
        };

        let seed = self.fields.apply(&base)?;

        if !self.composer.interactive {
            // NOTE: only an event calendula minted is checked. An
            // iCalendar given on the command line goes to the backend as
            // it was written, which is what the projections promise too.
            if self.ical.is_none() {
                ensure_valid(&seed)?;
            }

            let id = client.create_item(&calendar_id, &seed, self.send_updates.send_updates)?;
            return printer.out(EventCreateOutput::Created(EventCreatedOutput {
                id,
                queued: client.queues_writes(),
            }));
        }

        let composer = IcalComposer {
            command: client.account.event_composer(self.composer.composer)?,
        };

        // NOTE: nothing has reached the network yet, the client opening
        // on the first call that needs it, so the editor runs with no
        // connection held and the create below opens one.
        let Some(draft) = composer.edit(printer, &seed)? else {
            return printer.out(EventCreateOutput::Abandoned {});
        };

        let created = client.create_item(
            &calendar_id,
            &draft.contents,
            self.send_updates.send_updates,
        );
        let id = draft.finish(created)?;

        printer.out(EventCreateOutput::Created(EventCreatedOutput {
            id,
            queued: client.queues_writes(),
        }))
    }
}

/// What `event add` prints, which is whether it wrote anything.
///
/// Untagged, so the write serializes exactly as it would on its own. The
/// second shape is reachable through `-i` alone, which `--json` refuses
/// to run.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum EventCreateOutput {
    /// The event the backend created.
    Created(EventCreatedOutput),
    /// Nothing, the edit having been abandoned: an empty object rather
    /// than null, so every payload of the command is a JSON object.
    Abandoned {},
}

impl fmt::Display for EventCreateOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Created(out) => out.fmt(f),
            Self::Abandoned {} => writeln!(f, "Event not created"),
        }
    }
}

/// The event the backend created.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EventCreatedOutput {
    /// Backend-assigned identifier of the new event; for a queued write, the
    /// link id it was staged under, which no command addresses before a
    /// sync applies it.
    pub id: String,
    /// Whether a sync engine applies the write later rather than now.
    pub queued: bool,
}

impl fmt::Display for EventCreatedOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let id = sanitize::text(&self.id);

        match self.queued {
            true => writeln!(f, "Event `{id}` queued for the next sync"),
            false => writeln!(f, "Event `{id}` successfully created"),
        }
    }
}

#[cfg(all(test, feature = "vdir"))]
mod tests {
    use core::fmt;
    use std::fs;

    use anyhow::Result;
    use clap::Parser;
    use pimalaya_cli::{output::Bytes, printer::Printer};
    use serde::Serialize;

    use crate::{
        backend::Backend,
        client::Client,
        config::{AccountConfig, Config, VdirConfig},
        session::LoadedAccount,
        shared::{event::create::EventCreateCommand, item::CalendarItemQuery},
    };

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

    #[test]
    fn an_online_meeting_is_refused_off_pimdir_by_name() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("cal")).unwrap();
        let client = || {
            let account = AccountConfig {
                vdir: Some(VdirConfig {
                    root: dir.path().to_path_buf(),
                }),
                ..Default::default()
            };
            let loaded = LoadedAccount::new(Config::default(), "a".into(), account);
            Client::unified(&loaded, Backend::Auto).unwrap()
        };

        let command = EventCreateCommand::try_parse_from([
            "create",
            "-k",
            "cal",
            "--summary",
            "Sync",
            "--online-meeting",
        ])
        .unwrap();
        let err = command
            .execute(&mut Quiet, &mut client())
            .unwrap_err()
            .to_string();

        assert!(err.contains("--online-meeting"), "{err}");
        assert!(err.contains("vdir backend"), "{err}");

        let listed = client()
            .list_items("cal", None, None, CalendarItemQuery::default())
            .unwrap();
        assert!(listed.items.is_empty());
    }
}
