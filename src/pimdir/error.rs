//! # Pimdir errors
//!
//! A failure of the store as calendula reports it, whichever door it came
//! through: a raw command ([`refusal`]) or io-pimdir's PIM backend
//! ([`failure`]), which leaves to the application the names of its
//! options, of its configuration and of itself.

use std::fmt;

use anyhow::Error;
use io_pim::error::PimError;
use io_pimdir::{
    capability::{CALENDAR_COMPONENT_VTODO, CALENDAR_ONLINE_MEETING, CALENDAR_SCHEDULING},
    client::{PimdirDuplicate, PimdirError, pim::PimdirPimError},
    sql::FORMAT_VERSION,
    version::PimdirFormatRefusal,
};
use pimalaya_cli::error::CodedError;

use crate::error::{code::ErrorCode, pim::report};

/// Why a store refuses an update of a calendar, which names nothing to
/// change.
pub const UNWRITABLE_CALENDAR: &str = "pimdir cannot update a calendar: the store is an \
    offline cache, and its collections come from the sync engine that fills it. Run the \
    operation against the account the store syncs, then sync again.";

/// The step of a write the store refuses to stage, as io-pimdir names it.
const STAGING: &str = "Stage the pimdir action";

/// The pimdir codes calendula relays, by io-pimdir's spelling, which
/// serialises each: Himalaya's, but `tag-refused`, which only a mail tag
/// raises.
const PIMDIR_CODES: &[(&str, ErrorCode)] = &[
    ("store-version", ErrorCode::StoreVersion),
    ("store-uncreated", ErrorCode::StoreUncreated),
    ("store-foreign", ErrorCode::StoreForeign),
    ("store-corrupt", ErrorCode::StoreCorrupt),
    ("store-not-current", ErrorCode::StoreNotCurrent),
    ("store-hash-algo", ErrorCode::StoreHashAlgo),
    ("sync-version", ErrorCode::SyncVersion),
    ("store-busy", ErrorCode::StoreBusy),
    ("store-owned", ErrorCode::StoreOwned),
    ("store-staging", ErrorCode::StoreStaging),
    ("store-in-flight", ErrorCode::StoreInFlight),
    ("store-exposed", ErrorCode::StoreExposed),
    ("store-reset", ErrorCode::StoreReset),
    ("source-empty", ErrorCode::SourceEmpty),
    ("lock-replaced", ErrorCode::LockReplaced),
    ("item-duplicate", ErrorCode::ItemDuplicate),
    ("flag-invalid", ErrorCode::FlagInvalid),
    ("action-malformed", ErrorCode::ActionMalformed),
    ("conflict-unread", ErrorCode::ConflictUnread),
    ("unsupported", ErrorCode::Unsupported),
    ("no-performer", ErrorCode::NoPerformer),
    ("ambiguous-performer", ErrorCode::AmbiguousPerformer),
    ("index-missing", ErrorCode::IndexMissing),
    ("index-outdated", ErrorCode::IndexOutdated),
    ("index-version", ErrorCode::IndexVersion),
    ("index-zone-unknown", ErrorCode::IndexZoneUnknown),
    ("index-fts5-missing", ErrorCode::IndexFts5Missing),
    ("query-refused", ErrorCode::QueryRefused),
    ("query-unanswerable", ErrorCode::QueryUnanswerable),
];

impl ErrorCode {
    /// The code of a pimdir failure, `None` for one the caller cannot act
    /// on (an SQL, I/O or JSON failure).
    pub fn of_pimdir(err: &PimdirError) -> Option<Self> {
        let code = err.code();
        PIMDIR_CODES
            .iter()
            .find(|(pimdir, _)| *pimdir == code)
            .map(|(_, ours)| *ours)
    }
}

/// The error of a failed store operation, `context` naming it, carrying
/// the code of [`ErrorCode`] that io-pimdir's own stable one maps to.
///
/// Only the failures a caller acts on get one, the ones Himalaya relays
/// (`PIMDIR_CODES`): a store state, a sync or a producer holding it, a
/// write a source or the store refuses before anything is queued, an
/// intent no source or several can perform, an empty source id, a search
/// index state, and a search query refused or unanswered; an SQL, I/O or
/// JSON failure gets none. The message is io-pimdir's, but for a store of
/// another format version, worded by [`version_message`].
pub fn refusal(err: PimdirError, context: impl fmt::Display) -> Error {
    let context = context.to_string();
    let message = match &err {
        PimdirError::Version { found } => version_message(found.as_deref(), FORMAT_VERSION),
        err => err.to_string(),
    };

    match ErrorCode::of_pimdir(&err) {
        Some(code) => Error::new(CodedError::new(code, message)).context(context),
        None => Error::new(err).context(context),
    }
}

/// What a store of another format version than `own` reads as, `found`
/// being the version it names, `None` for one naming none: io-pimdir's
/// one wording ([`PimdirFormatRefusal`]), naming calendula, which orders
/// the two by pimdir STORAGE §4.2 and never advises deleting the store.
fn version_message(found: Option<&str>, own: &str) -> String {
    let refusal = PimdirFormatRefusal {
        found,
        own,
        program: "calendula",
    };

    refusal.to_string()
}

/// A failure of the PIM backend as calendula reports it, the steps it met
/// it in as the contexts.
///
/// A store failure is worded by [`refusal`] under its step, one met while
/// staging a write by [`unstaged`], and passed as it is, uncoded, without
/// a step.
pub fn failure(err: PimdirPimError) -> Error {
    match err {
        PimdirPimError::Context { text, cause } => match *cause {
            PimdirPimError::Store(err) if text == STAGING => unstaged(err),
            PimdirPimError::Store(err) => refusal(err, text),
            cause => failure(cause).context(text),
        },
        PimdirPimError::Store(err) => err.into(),
        PimdirPimError::Uncreated(root) => {
            let context = format!("Open pimdir store `{}`", root.display());
            refusal(PimdirError::Uncreated, context)
        }
        PimdirPimError::AccountUnknown { account, held } => {
            let message = format!(
                "The pimdir store holds no account `{account}` ({}); fix `pimdir.account`",
                names(&held),
            );
            CodedError::new(ErrorCode::StoreAccountUnknown, message).into()
        }
        PimdirPimError::AccountAmbiguous { accounts, .. } => {
            let message = format!(
                "The pimdir store holds several accounts of calendars ({}); name one with \
                 `pimdir.account`",
                names(&accounts),
            );
            CodedError::new(ErrorCode::StoreAccountAmbiguous, message).into()
        }
        err @ PimdirPimError::CollectionUnsynced { .. } => {
            CodedError::new(ErrorCode::NoPerformer, err.to_string()).into()
        }
        err => {
            let mut err = PimError::from(err);
            err.origin = None;
            report(err)
        }
    }
}

/// The names of `accounts`, joined.
fn names(accounts: &[Option<String>]) -> String {
    let names = accounts
        .iter()
        .map(|account| account.as_deref().unwrap_or("<ungrouped>"));
    Vec::from_iter(names).join(", ")
}

/// What a write the store refuses to stage reads as, naming the way out
/// where there is one.
fn unstaged(err: PimdirError) -> Error {
    let staged = |code: ErrorCode, message: String| -> Error {
        Error::new(CodedError::new(code, message)).context(STAGING)
    };
    let unsupported = |message: String| staged(ErrorCode::Unsupported, message);

    match err {
        PimdirError::Unsupported(refusal) if refusal.capability == CALENDAR_SCHEDULING => {
            unsupported(format!(
                "{refusal}; to write it without notifying \
                 anyone, first mark its ORGANIZER and ATTENDEE with \
                 SCHEDULE-AGENT=NONE"
            ))
        }
        PimdirError::Unsupported(refusal) if refusal.capability == CALENDAR_ONLINE_MEETING => {
            let who = match refusal.source.is_empty() {
                true => "no source of this store declares it".to_owned(),
                false => format!("source {} does not support it", refusal.source),
            };
            unsupported(format!(
                "An online meeting (X-PIMDIR-ONLINE-MEETING) needs \
                 {}, and {who}; drop --online-meeting to write the event without one",
                refusal.capability,
            ))
        }
        PimdirError::Unsupported(refusal) if refusal.capability == CALENDAR_COMPONENT_VTODO => {
            let why = match &refusal.detail {
                Some(detail) => format!(" ({detail})"),
                None => String::new(),
            };
            unsupported(format!(
                "This calendar takes no to-do, source {} \
                 states {} none{why}; store it in another calendar with -k/--calendar",
                refusal.source, refusal.capability,
            ))
        }
        PimdirError::Duplicate {
            collection,
            link_id,
            existing,
        } => {
            let message = match existing {
                PimdirDuplicate::Live(seq) => format!(
                    "Calendar `{collection}` already holds \
                     `{link_id}` as item {seq}; update that item instead"
                ),
                PimdirDuplicate::Pending(row) => format!(
                    "Calendar `{collection}` already has a \
                     create of `{link_id}` queued (row {row}) for the next sync"
                ),
            };
            staged(ErrorCode::ItemDuplicate, message)
        }
        err => refusal(err, STAGING),
    }
}

#[cfg(test)]
mod tests {
    use io_pimdir::{
        capability::PimdirRefusal,
        client::{PimdirError, PimdirNotCurrent},
        codec::PimdirActionError,
        search::query::PimdirQuery,
    };
    use pimalaya_cli::error::code_of;

    use crate::{
        error::code::ErrorCode,
        pimdir::error::{self, PIMDIR_CODES, refusal},
    };

    /// Every store failure a caller acts on carries the very code io-pimdir
    /// names for it, so a script reads one vocabulary whichever program met
    /// the store.
    #[test]
    fn a_store_failure_carries_the_code_io_pimdir_names() {
        let failures = [
            PimdirError::Uncreated,
            PimdirError::Version {
                found: Some("storage-draft-07".into()),
            },
            PimdirError::Version { found: None },
            PimdirError::Foreign,
            PimdirError::VersionMismatch {
                user_version: 1,
                store_meta: 2,
            },
            PimdirError::HashAlgo {
                found: "md5".into(),
            },
            PimdirError::NotCurrent(PimdirNotCurrent::Version { found: 0 }),
            PimdirError::SyncVersion {
                found: "sync-draft-07".into(),
            },
            PimdirError::Busy,
            PimdirError::Exposed("/tmp/store".into()),
            PimdirError::Owned("/tmp/store".into()),
            PimdirError::Staging("/tmp/store".into()),
            PimdirError::InFlight("/tmp/store".into()),
            PimdirError::Unsupported(PimdirRefusal {
                capability: "calendar.online-meeting".into(),
                source: "caldav".into(),
                detail: None,
            }),
            PimdirError::NoPerformer {
                capability: "calendar.reply".into(),
            },
            PimdirError::Ambiguous {
                capability: "calendar.reply".into(),
                candidates: vec!["caldav".into(), "gcal".into()],
            },
            PimdirError::SourceEmpty,
            PimdirError::Unread {
                collection: "cal".into(),
                handle: "h".into(),
            },
            PimdirError::LockReplaced("/tmp/store/objects.lock".into()),
            PimdirError::Flag("two words".into()),
            PimdirError::Action(PimdirActionError::MissingField("source")),
            PimdirError::IndexMissing("/tmp/store/index.db".into()),
            PimdirError::IndexOutdated("/tmp/store/index.db".into()),
            PimdirError::IndexVersion {
                path: "/tmp/store/index.db".into(),
                version: Some("search-draft-07".into()),
                shape: Some("canonical".into()),
            },
            PimdirError::IndexZone("Mars/Olympus".into()),
            PimdirError::Fts5 { version: "3.31.0" },
            PimdirError::Query(PimdirQuery::parse("frm:alice").unwrap_err()),
        ];

        for err in failures {
            let name = err.code();
            let shown = err.to_string();
            let err = refusal(err, "Open pimdir store");
            let code: ErrorCode = code_of(&err).unwrap_or_else(|| panic!("no code for {shown}"));
            assert_eq!(serde_json::to_value(code).unwrap(), name, "{shown}");
        }
    }

    /// The codes relayed keep io-pimdir's spelling, which is Himalaya's.
    #[test]
    fn a_relayed_pimdir_code_keeps_io_pimdirs_spelling() {
        for (pimdir, ours) in PIMDIR_CODES {
            assert_eq!(serde_json::to_value(ours).unwrap(), *pimdir);
        }
    }

    /// A store an earlier sync engine wrote is drained by it, then set
    /// aside, and one a later engine wrote needs a later calendula, the
    /// two ordered by pimdir STORAGE §4.2: under a release, every draft
    /// store is the earlier; neither says to delete the store.
    #[test]
    fn a_store_of_another_version_names_the_drain_or_the_upgrade() {
        let refused = |found: Option<&str>, own: &str| error::version_message(found, own);

        for (found, own) in [
            (None, "storage-draft-14"),
            (Some("storage-draft-10"), "storage-draft-14"),
            (Some("storage-draft-14"), "storage-v1"),
        ] {
            let earlier = refused(found, own);
            assert!(earlier.contains("earlier sync engine"), "{earlier}");
            assert!(earlier.contains("until nothing is queued"), "{earlier}");
            assert!(earlier.contains("move its directory aside"), "{earlier}");
            assert!(!earlier.contains("delet"), "{earlier}");
        }

        for (found, own) in [
            (Some("storage-draft-15"), "storage-draft-14"),
            (Some("storage-v1"), "storage-draft-14"),
        ] {
            let later = refused(found, own);
            assert!(later.contains("upgrade calendula"), "{later}");
            assert!(!later.contains("aside"), "{later}");
            assert!(!later.contains("delet"), "{later}");
        }
    }
}
