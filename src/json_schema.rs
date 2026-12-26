//! # JSON Schema registry
//!
//! Maps a CLI-invocation key, the command path joined with hyphens and
//! prefixed `calendula-`, to the JSON Schema of that command's `--json`
//! payload. [`JsonSchemaCommand`] writes one file per entry.
//!
//! Every runnable command appears, a write by its receipt, and a command
//! printing one of two types is described by both, through `OneOf`. A
//! `build`, a `create` and an `update` answer data too, an abandoned edit
//! being an outcome they report.
//!
//! Protocol-specific entries are gated behind the same cargo features as
//! their command modules, so the registry stays coherent under any
//! feature combination, none included.
//!
//! [`JsonSchemaCommand`]: pimalaya_cli::clap::commands::json_schema::JsonSchemaCommand

use pimalaya_cli::{
    account::{AccountCheckEvent, AccountCheckOutput, AccountListOutput},
    capability::AccountCapabilityOutput,
    clap::commands::json_schema::JsonSchemaRegistry,
    error::ErrorReport,
    output::SavedOutput,
};
use schemars::JsonSchema;

use crate::{
    error::{code::ErrorCode, item::ItemError},
    shared::{
        calendar::{create::CalendarCreateOutput, list::CalendarListOutput},
        event::{
            agenda::EventAgendaOutput, build::EventBuildOutput, create::EventCreateOutput,
            list::EventListOutput, read::EventReadOutput, update::EventUpdateOutput,
        },
        receipt::WriteReceipt,
    },
};

#[cfg(any(
    feature = "caldav",
    feature = "gcal",
    feature = "msgraph",
    feature = "vdir"
))]
use crate::shared::receipt::IdReceipt;

#[cfg(any(feature = "caldav", feature = "gcal", feature = "msgraph"))]
use crate::shared::refusal::Refusable;

#[cfg(feature = "pimdir")]
use crate::{
    pimdir::{
        count::PimdirCountOutput,
        intent::PimdirIntentOutput,
        queue::{
            cancel::PimdirQueueCancelOutput, list::PimdirQueueListOutput,
            show::PimdirQueueShowOutput,
        },
        search::PimdirSearchOutput,
        status::PimdirStatusOutput,
    },
    shared::event::search::EventSearchOutput,
};

#[cfg(feature = "caldav")]
use crate::caldav::{
    discover::CaldavDiscoverOutput,
    get::CaldavGetOutput,
    propfind::CaldavPropfindOutput,
    put::CaldavPutOutput,
    report::{
        entries::CaldavItemEntriesOutput, raw::CaldavReportRawOutput, sync::CaldavReportSyncOutput,
    },
};

#[cfg(feature = "msgraph")]
use crate::msgraph::{
    calendars::render::{MsgraphCalendarOutput, MsgraphCalendarsOutput},
    events::{
        delta::MsgraphEventDeltaOutput,
        render::{MsgraphEventOutput, MsgraphEventsOutput},
    },
};

#[cfg(any(feature = "msgraph", feature = "gcal"))]
use crate::shared::raw_json::{RawJsonOutput, RawRead};

#[cfg(feature = "gcal")]
use crate::gcal::{
    acl::list::GcalAclListOutput, calendars::GcalCalendarListOutput,
    events::instances::GcalInstancesOutput, settings::GcalSettingsOutput,
};

#[cfg(feature = "vdir")]
use crate::vdir::{
    item::{add::VdirItemAddOutput, get::VdirItemGetOutput, list::VdirItemListOutput},
    list::VdirCollectionListOutput,
};

/// Builds the command-to-schema registry consumed by `json-schema <DIR>`.
///
/// Each value describes the type the command hands to the printer, and
/// `calendula-error` the failure object every command prints instead, and
/// `calendula-item-error` an entry of the `errors` a listing prints.
pub fn registry() -> JsonSchemaRegistry {
    let mut registry = JsonSchemaRegistry::new("calendula", env!("CARGO_PKG_VERSION"));

    macro_rules! insert {
        ($key:expr, $ty:ty) => {
            registry.insert::<$ty>($key);
        };
    }

    #[cfg(any(feature = "caldav", feature = "gcal", feature = "msgraph"))]
    macro_rules! refusable {
        ($key:expr, $ty:ty) => {
            registry.insert::<Refusable<$ty>>($key);
        };
    }

    insert!("calendula-account-list", AccountListOutput);
    insert!("calendula-account-check", AccountCheckOutput<ErrorCode>);
    registry.insert_events::<AccountCheckEvent<ErrorCode>>("calendula-account-check");
    insert!("calendula-account-capability", AccountCapabilityOutput);

    insert!("calendula-calendar-list", CalendarListOutput);
    insert!("calendula-event-agenda", EventAgendaOutput);
    insert!("calendula-event-list", EventListOutput);
    insert!("calendula-event-read", EventReadOutput);
    #[cfg(feature = "pimdir")]
    insert!("calendula-event-search", EventSearchOutput);

    // NOTE: a build prints the item, or under `-o` the file written.
    insert!(
        "calendula-event-build",
        OneOf<EventBuildOutput, SavedOutput>
    );
    insert!("calendula-event-add", EventCreateOutput);
    insert!("calendula-event-update", EventUpdateOutput);

    insert!("calendula-calendar-create", CalendarCreateOutput);

    for key in [
        "calendula-calendar-update",
        "calendula-calendar-delete",
        "calendula-event-delete",
    ] {
        insert!(key, WriteReceipt);
    }

    #[cfg(feature = "caldav")]
    {
        refusable!("calendula-caldav-discover", CaldavDiscoverOutput);
        refusable!("calendula-caldav-propfind", CaldavPropfindOutput);
        refusable!("calendula-caldav-proppatch", IdReceipt);
        refusable!("calendula-caldav-mkcalendar", IdReceipt);
        refusable!("calendula-caldav-rmcol", IdReceipt);
        for key in [
            "calendula-caldav-report-query",
            "calendula-caldav-report-multiget",
        ] {
            refusable!(key, CaldavItemEntriesOutput);
        }
        refusable!("calendula-caldav-report-sync", CaldavReportSyncOutput);
        refusable!("calendula-caldav-report-raw", CaldavReportRawOutput);
        refusable!("calendula-caldav-get", CaldavGetOutput);
        refusable!("calendula-caldav-put", CaldavPutOutput);
        refusable!("calendula-caldav-delete", IdReceipt);
    }

    #[cfg(feature = "msgraph")]
    {
        refusable!("calendula-msgraph-calendars-list", MsgraphCalendarsOutput);
        for key in [
            "calendula-msgraph-calendars-get",
            "calendula-msgraph-calendars-create",
            "calendula-msgraph-calendars-rename",
        ] {
            refusable!(key, MsgraphCalendarOutput);
        }
        refusable!("calendula-msgraph-calendars-delete", IdReceipt);
        refusable!("calendula-msgraph-events-list", MsgraphEventsOutput);
        for key in [
            "calendula-msgraph-events-get",
            "calendula-msgraph-events-create",
            "calendula-msgraph-events-update",
        ] {
            refusable!(key, MsgraphEventOutput);
        }
        refusable!("calendula-msgraph-events-delete", IdReceipt);
        refusable!("calendula-msgraph-events-delta", MsgraphEventDeltaOutput);
        refusable!("calendula-msgraph-profile-get", RawRead);
        refusable!("calendula-msgraph-request", RawJsonOutput);
    }

    #[cfg(feature = "gcal")]
    {
        refusable!("calendula-gcal-calendars", GcalCalendarListOutput);
        refusable!("calendula-gcal-acl-list", GcalAclListOutput);
        refusable!("calendula-gcal-acl-create", IdReceipt);
        refusable!("calendula-gcal-acl-update", IdReceipt);
        refusable!("calendula-gcal-acl-delete", IdReceipt);
        // NOTE: the former names keep their schema beside the new ones.
        for key in [
            "calendula-gcal-events-move",
            "calendula-gcal-events-quick-add",
            "calendula-gcal-move",
            "calendula-gcal-quick-add",
        ] {
            refusable!(key, IdReceipt);
        }
        refusable!("calendula-gcal-free-busy", RawRead);
        for key in [
            "calendula-gcal-events-instances",
            "calendula-gcal-instances",
        ] {
            refusable!(key, GcalInstancesOutput);
        }
        refusable!("calendula-gcal-colors", RawRead);
        refusable!("calendula-gcal-settings", GcalSettingsOutput);
        refusable!("calendula-gcal-request", RawJsonOutput);
    }

    #[cfg(feature = "pimdir")]
    insert!("calendula-pimdir-status", PimdirStatusOutput);
    #[cfg(feature = "pimdir")]
    {
        insert!("calendula-pimdir-queue-list", PimdirQueueListOutput);
        insert!("calendula-pimdir-queue-show", PimdirQueueShowOutput);
        insert!("calendula-pimdir-queue-cancel", PimdirQueueCancelOutput);
    }
    #[cfg(feature = "pimdir")]
    insert!("calendula-pimdir-reply", PimdirIntentOutput);
    #[cfg(feature = "pimdir")]
    insert!("calendula-pimdir-cancel", PimdirIntentOutput);
    #[cfg(feature = "pimdir")]
    insert!("calendula-pimdir-search", PimdirSearchOutput);
    #[cfg(feature = "pimdir")]
    insert!("calendula-pimdir-count", PimdirCountOutput);

    #[cfg(feature = "vdir")]
    {
        insert!("calendula-vdir-list", VdirCollectionListOutput);
        insert!("calendula-vdir-create", IdReceipt);
        insert!("calendula-vdir-rename", IdReceipt);
        insert!("calendula-vdir-delete", IdReceipt);
        insert!("calendula-vdir-item-list", VdirItemListOutput);
        insert!("calendula-vdir-item-get", VdirItemGetOutput);
        insert!("calendula-vdir-item-add", VdirItemAddOutput);
        for key in [
            "calendula-vdir-item-update",
            "calendula-vdir-item-delete",
            "calendula-vdir-item-copy",
            "calendula-vdir-item-move",
        ] {
            insert!(key, IdReceipt);
        }
    }

    insert!("calendula-error", ErrorReport<ErrorCode>);
    insert!("calendula-item-error", ItemError);

    registry
}

/// The schema of a command printing one of two types, told apart by their
/// keys.
#[derive(JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum OneOf<A, B> {
    A(A),
    B(B),
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use crate::{cli::Cli, json_schema::registry};

    /// The commands printing nothing a schema could describe.
    const SILENT: &[&str] = &["calendula", "calendula-repl", "calendula-mcp"];

    #[test]
    fn every_payload_is_an_object() {
        assert_eq!(registry().non_object_roots(), Vec::<String>::new());
    }

    #[test]
    fn every_command_is_described() {
        let problems = registry().check(&Cli::command(), SILENT);
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}
