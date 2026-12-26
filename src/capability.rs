//! # Capabilities
//!
//! What each backend serves of the unified API.
//!
//! A capability is io-pim's ([`PimCapability`]), named after the unified
//! command it stands for, `<noun>.<verb>` (`event.delete`), or
//! `<noun>.<verb>.<argument>` for a flag of that command a backend may
//! not serve (`event.add.online-meeting`). Its level comes from the rows
//! each library declares; calendula words the ones a library leaves out
//! ([`support`]).
//!
//! A verb or a flag the backend does not serve fails before connecting,
//! with the `capability-missing` code. The `--help` the rows annotate names
//! the backends the build carries.

use anyhow::Result;
use io_pim::capability::{PimCapability, PimSupport, pim_capability_support};
use pimalaya_cli::{capability::CapabilityLevel, error::CodedError};

use crate::{backend::Backend, error::code::ErrorCode};

use PimCapability as C;

/// Every capability of the unified API, in the order the listings print
/// them.
pub const ALL: [PimCapability; 17] = [
    C::CalendarList,
    C::CalendarCreate,
    C::CalendarCreateId,
    C::CalendarUpdate,
    C::CalendarDelete,
    C::CalendarUpdateDescription,
    C::CalendarUpdateColor,
    C::EventList,
    C::EventRead,
    C::EventSearch,
    C::EventAdd,
    C::EventUpdate,
    C::EventDelete,
    C::EventUpdateIfMatch,
    C::EventDeleteIfMatch,
    C::EventAddOnlineMeeting,
    C::EventUpdateSendUpdates,
];

/// Why a backend other than pimdir answers no `event search`.
const NO_SEARCH: PimSupport = PimSupport::None("a pimdir store's search index answers it");

/// Why a backend other than pimdir takes no `--online-meeting`.
const NO_MEETING: PimSupport = PimSupport::None("the sync engine of a pimdir store creates it");

/// Why a server mailing the attendees by itself takes no `--send-updates`.
const NO_SEND_UPDATES: PimSupport =
    PimSupport::None("the server notifies the attendees as it decides");

/// The rows the library of `backend` declares.
fn declared(backend: Backend) -> &'static [(PimCapability, PimSupport)] {
    #[cfg(bindings)]
    use io_pim::capability::PimCapabilities;

    match backend {
        Backend::Auto => &[],
        #[cfg(feature = "caldav")]
        Backend::Caldav => io_webdav::pim::caldav::CaldavPimConfig::CAPABILITIES,
        #[cfg(feature = "gcal")]
        Backend::Gcal => io_gcal::pim::GcalPimConfig::CAPABILITIES,
        #[cfg(feature = "jmap")]
        Backend::Jmap => io_jmap::pim::JmapPimConfig::CAPABILITIES,
        #[cfg(feature = "msgraph")]
        Backend::Msgraph => io_msgraph::pim::MsgraphPimConfig::CAPABILITIES,
        #[cfg(feature = "pimdir")]
        Backend::Pimdir => io_pimdir::client::pim::PimdirPimConfig::CAPABILITIES,
        #[cfg(feature = "vdir")]
        Backend::Vdir => io_vdir::pim::VdirPimConfig::CAPABILITIES,
    }
}

/// How `backend` serves `capability`, `none` for a row its library leaves
/// out.
pub fn support(backend: Backend, capability: PimCapability) -> PimSupport {
    let declared = pim_capability_support(declared(backend), capability);
    declared.unwrap_or(match capability {
        C::EventSearch => NO_SEARCH,
        C::EventAddOnlineMeeting => NO_MEETING,
        C::EventUpdateSendUpdates => NO_SEND_UPDATES,
        _ => PimSupport::None("not declared"),
    })
}

/// The level of `support`, as the help and `account capability` print it.
pub fn level(support: PimSupport) -> CapabilityLevel {
    match support {
        PimSupport::Full => CapabilityLevel::Full,
        PimSupport::Partial(_) => CapabilityLevel::Partial,
        PimSupport::Server(_) => CapabilityLevel::Server,
        PimSupport::None(_) => CapabilityLevel::None,
    }
}

/// Fails with `capability-missing` on the first of `capabilities` that
/// `backend` does not serve, naming it, why, what becomes of its flag and
/// the first of the account's `configured` backends serving it, before
/// anything connects.
pub fn require(
    backend: Backend,
    configured: &[Backend],
    capabilities: &[PimCapability],
) -> Result<()> {
    for capability in capabilities {
        let PimSupport::None(detail) = support(backend, *capability) else {
            continue;
        };

        let mut message = format!("The {backend} backend does not serve `{capability}`: {detail}");

        if let Some(needed) = needed(*capability) {
            message.push_str(&format!("; {needed}"));
        }

        let serving = configured
            .iter()
            .find(|other| **other != backend && support(**other, *capability).is_served());

        if let Some(other) = serving {
            message.push_str(&format!(
                "; this account's {other} backend serves it (`--backend {other}`)"
            ));
        }

        return Err(CodedError::new(ErrorCode::CapabilityMissing, message).into());
    }

    Ok(())
}

/// What becomes of the flag of `capability`: the backend it needs, for
/// those one backend alone serves, whatever the account configures.
fn needed(capability: PimCapability) -> Option<&'static str> {
    match capability {
        C::EventUpdateIfMatch | C::EventDeleteIfMatch => Some("`--if-match` is refused"),
        C::EventAddOnlineMeeting => Some("`--online-meeting` needs the pimdir backend"),
        C::EventUpdateSendUpdates => Some("`--send-updates` needs the gcal backend"),
        _ => None,
    }
}

/// The capabilities a unified leaf reaches, flag-dependent ones included.
const LEAVES: &[(&str, &str, &[PimCapability])] = &[
    ("calendar", "list", &[C::CalendarList]),
    (
        "calendar",
        "create",
        &[
            C::CalendarCreate,
            C::CalendarCreateId,
            C::CalendarUpdateDescription,
            C::CalendarUpdateColor,
        ],
    ),
    (
        "calendar",
        "update",
        &[
            C::CalendarUpdate,
            C::CalendarUpdateDescription,
            C::CalendarUpdateColor,
        ],
    ),
    ("calendar", "delete", &[C::CalendarDelete]),
    ("event", "agenda", &[C::EventList]),
    ("event", "list", &[C::EventList]),
    ("event", "read", &[C::EventRead]),
    ("event", "search", &[C::EventSearch]),
    (
        "event",
        "add",
        &[
            C::EventAdd,
            C::EventAddOnlineMeeting,
            C::EventUpdateSendUpdates,
        ],
    ),
    (
        "event",
        "update",
        &[
            C::EventUpdate,
            C::EventUpdateIfMatch,
            C::EventAddOnlineMeeting,
            C::EventUpdateSendUpdates,
        ],
    ),
    (
        "event",
        "delete",
        &[
            C::EventDelete,
            C::EventDeleteIfMatch,
            C::EventUpdateSendUpdates,
        ],
    ),
];

/// Whether `backend` serves the leaf `group leaf` at all, its first
/// capability being the verb itself. A leaf the tables do not list
/// reaches no backend, so it is served.
pub fn serves(backend: Backend, group: &str, leaf: &str) -> bool {
    let leaf = LEAVES
        .iter()
        .find(|(known_group, known_leaf, _)| *known_group == group && *known_leaf == leaf);

    leaf.and_then(|(_, _, capabilities)| capabilities.first())
        .is_none_or(|capability| support(backend, *capability).is_served())
}

/// The `--help` footer of `group leaf`: for each capability it reaches,
/// the backends declaring it by level, then what each detail says.
///
/// Generated from the tables, so it never drifts from what the commands
/// enforce. Empty for a leaf reaching no backend, or in a build carrying
/// none.
pub fn help(group: &str, leaf: &str) -> String {
    let Some((_, _, capabilities)) = LEAVES
        .iter()
        .find(|(known_group, known_leaf, _)| *known_group == group && *known_leaf == leaf)
    else {
        return String::new();
    };

    if Backend::COMPILED.is_empty() {
        return String::new();
    }

    let mut help = String::from("Backends:");

    for capability in *capabilities {
        let mut levels: Vec<(CapabilityLevel, Vec<&str>)> = Vec::new();
        let mut details: Vec<(&str, Vec<&str>)> = Vec::new();

        for backend in Backend::COMPILED {
            let support = support(*backend, *capability);
            group_by(&mut levels, level(support), backend.name());

            if let Some(detail) = support.note() {
                group_by(&mut details, detail, backend.name());
            }
        }

        let levels: Vec<String> = levels
            .into_iter()
            .map(|(level, backends)| format!("{level} on {}", backends.join(", ")))
            .collect();

        help.push_str(&format!("\n  {capability}: {}", levels.join("; ")));

        for (detail, backends) in details {
            help.push_str(&format!("\n    {}: {detail}", backends.join(", ")));
        }
    }

    help
}

/// Pushes `item` under `key`, opening the group on first sight so the
/// groups keep the order they were met in.
fn group_by<K: PartialEq>(groups: &mut Vec<(K, Vec<&'static str>)>, key: K, item: &'static str) {
    match groups.iter_mut().find(|(known, _)| *known == key) {
        Some((_, items)) => items.push(item),
        None => groups.push((key, vec![item])),
    }
}

#[cfg(test)]
mod tests {
    use crate::capability::*;

    /// Every backend of the build declares every capability, so `account
    /// capability` and the help never fall back to "not declared".
    #[test]
    fn every_backend_declares_every_capability() {
        for backend in Backend::COMPILED {
            for capability in ALL {
                let support = support(*backend, capability);
                let undeclared = PimSupport::None("not declared");
                assert_ne!(support, undeclared, "{backend} {capability}");
            }
        }
    }

    /// A detail fits the column `account capability` prints it in.
    #[test]
    fn every_detail_holds_in_fifty_characters() {
        for backend in Backend::COMPILED {
            for capability in ALL {
                let detail = support(*backend, capability).note().unwrap_or_default();
                assert!(
                    detail.chars().count() <= 50,
                    "{backend} {capability}: {detail}"
                );
            }
        }
    }

    #[cfg(all(feature = "vdir", feature = "pimdir", feature = "caldav"))]
    #[test]
    fn an_unserved_flag_is_refused_naming_the_backend_serving_it() {
        use pimalaya_cli::error::code_of;

        use Backend::{Caldav, Pimdir, Vdir};

        let capabilities = [C::EventDelete, C::EventDeleteIfMatch];

        let err = require(Vdir, &[Vdir, Pimdir, Caldav], &capabilities).unwrap_err();
        assert_eq!(code_of(&err), Some(ErrorCode::CapabilityMissing));
        let message = err.to_string();
        assert!(message.starts_with("The vdir backend"), "{message}");
        assert!(message.contains("`event.delete.if-match`"), "{message}");
        let named = "pimdir backend serves it (`--backend pimdir`)";
        assert!(message.ends_with(named), "{message}");

        let alone = require(Vdir, &[Vdir], &capabilities).unwrap_err();
        assert!(!alone.to_string().contains("--backend"), "{alone}");

        assert!(require(Caldav, &[Vdir, Caldav], &capabilities).is_ok());
    }

    /// The help names the backends of the build alone, by level, with what
    /// each detail says.
    #[cfg(bindings)]
    #[test]
    fn the_help_names_the_backends_the_build_carries() {
        let help = help("event", "delete");
        assert!(help.starts_with("Backends:\n  event.delete: "), "{help}");
        for backend in Backend::COMPILED {
            assert!(help.contains(backend.name()), "{help}");
        }
    }
}
