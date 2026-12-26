//! # Microsoft Graph commands
//!
//! Dispatches the Graph-specific command tree, one subtree per Graph
//! resource.

use anyhow::Result;
use clap::Subcommand;
use pimalaya_cli::printer::Printer;

use crate::{
    msgraph::{
        calendars::cli::MsgraphCalendarsCommand,
        client::{self, MsgraphClient},
        events::cli::MsgraphEventsCommand,
        profile::cli::MsgraphProfileCommand,
        request::MsgraphRequestCommand,
    },
    shared::refusal,
};

/// Microsoft Graph-specific API.
///
/// Nested by Graph resource (calendars, events, the signed-in user), each
/// command named after its Graph operation. Works with the raw Graph event
/// model: `create` / `update` take a Graph JSON body and `--json` prints
/// the raw Graph payload.
#[derive(Debug, Subcommand)]
#[command(rename_all = "kebab-case")]
pub enum MsgraphCommand {
    #[command(subcommand, alias = "calendar")]
    Calendars(MsgraphCalendarsCommand),
    #[command(subcommand, alias = "event")]
    Events(MsgraphEventsCommand),
    #[command(subcommand)]
    Profile(MsgraphProfileCommand),
    Request(MsgraphRequestCommand),
}

impl MsgraphCommand {
    pub fn execute(self, printer: &mut impl Printer, client: MsgraphClient) -> Result<()> {
        let result = match self {
            Self::Calendars(cmd) => cmd.execute(printer, client),
            Self::Events(cmd) => cmd.execute(printer, client),
            Self::Profile(cmd) => cmd.execute(printer, client),
            Self::Request(cmd) => cmd.execute(printer, client),
        };

        refusal::print(printer, &[client::refusal], result)
    }
}

#[cfg(test)]
mod tests {
    use anyhow::anyhow;
    use io_msgraph::v1::send::{MsgraphApiError, MsgraphSendError};
    use pimalaya_cli::{error::PartialOutcome, printer::CapturePrinter};
    use serde_json::json;

    use crate::{
        msgraph::{client::refusal, events::get::event_read},
        shared::refusal::print,
    };

    /// A single read prints the event as Graph sent it, a property
    /// io-msgraph does not model kept.
    #[test]
    fn a_single_read_prints_what_graph_sent() {
        let event = json!({"id": "E1", "subject": "Standup", "transactionId": "t1"});

        let read = event_read(event.clone());
        assert_eq!(serde_json::to_value(&read).unwrap(), event);
        assert!(read.text.contains("Standup"), "{}", read.text);
    }

    /// COH-5: a request Graph refuses is the command's result, under
    /// `refusal`, coded as a failure would be, and exits 3.
    #[test]
    fn a_refused_request_is_the_result() {
        let body = br#"{"error":{"code":"ErrorAccessDenied","message":"Refused"}}"#;
        let api = MsgraphApiError::parse(403, [], body);
        let refused = Err(MsgraphSendError::Api(Box::new(api)).into());
        let mut printer = CapturePrinter::default();

        let err = print(&mut printer, &[refusal], refused).unwrap_err();

        assert!(err.downcast_ref::<PartialOutcome>().is_some(), "{err}");
        let output = printer.into_single().unwrap();
        assert_eq!(output["refusal"]["status"], 403, "{output}");
        assert_eq!(output["refusal"]["reason"], "ErrorAccessDenied", "{output}");
        assert_eq!(output["refusal"]["message"], "Refused", "{output}");
        assert_eq!(output["refusal"]["code"], "permission-denied", "{output}");

        let other = Err(anyhow!("lost"));
        let err = print(&mut CapturePrinter::default(), &[refusal], other).unwrap_err();
        assert!(err.downcast_ref::<PartialOutcome>().is_none(), "{err}");
    }
}
