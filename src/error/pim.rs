//! # PIM errors
//!
//! The failures of io-pim's capabilities as calendula reports them: an
//! error under calendula's code ([`report`]), in its own words where a
//! backend has none ([`worded`]), and the item errors of a
//! listing ([`item_errors`]).

use std::iter;

use anyhow::{Error, anyhow};
use io_pim::error::{PimError, PimErrorCode};
#[cfg(feature = "pimdir")]
use io_pimdir::client::pim::PimdirPimError;
use pimalaya_cli::error::with_code;

use crate::{
    backend::Backend,
    error::{code::ErrorCode, item::ItemError},
};

/// The error of a contract's failure: its text over its sources, under
/// calendula's code, one of a pimdir store under the store's own.
#[cfg_attr(not(feature = "pimdir"), allow(unused_mut))]
pub fn report(mut err: PimError) -> Error {
    #[cfg(feature = "pimdir")]
    if let Some(failure) = store_failure(&mut err) {
        return crate::pimdir::error::failure(failure);
    }

    let code = code(err.code);

    let mut chain = iter::once(err.text).chain(err.sources).rev();
    let innermost = anyhow!(chain.next().unwrap_or_default());
    let err = chain.fold(innermost, |err, text| err.context(text));
    with_code(err, move |_| code)
}

/// The failure of the pimdir store `err` was made of, taken out of it.
#[cfg(feature = "pimdir")]
fn store_failure(err: &mut PimError) -> Option<PimdirPimError> {
    let failure = err.origin.take()?.downcast().ok()?;
    Some(*failure)
}

/// `err`, a failure of `backend`, with the words only calendula has: what an
/// option, a command or an id of its own answers it.
#[cfg_attr(not(bindings), allow(unused_variables))]
pub fn worded(backend: Backend, err: PimError) -> PimError {
    match backend {
        #[cfg(feature = "caldav")]
        Backend::Caldav => crate::caldav::error::worded(err),
        #[cfg(feature = "gcal")]
        Backend::Gcal => crate::gcal::client::worded(err),
        #[cfg(feature = "vdir")]
        Backend::Vdir => crate::vdir::client::worded(err),
        _ => err,
    }
}

/// Calendula's item errors of the contract's, under its codes.
pub fn item_errors(errors: Vec<(Option<String>, PimError)>) -> Vec<ItemError> {
    let errors = errors.into_iter().map(|(id, err)| item_error(id, err));
    errors.collect()
}

/// Calendula's error of the item `id`, under its code, one of a pimdir
/// store under the store's own.
#[cfg_attr(not(feature = "pimdir"), allow(unused_mut))]
pub fn item_error(id: Option<String>, mut err: PimError) -> ItemError {
    #[cfg(feature = "pimdir")]
    if let Some(failure) = store_failure(&mut err) {
        let failure = crate::pimdir::error::failure(failure);
        return crate::error::item::unreadable(id.as_deref(), failure);
    }

    ItemError {
        id,
        code: code(err.code),
        error: err.text,
        sources: err.sources,
    }
}

/// Calendula's code of a contract code, `None` for those it prints as
/// `null`.
///
/// The codes of mail and contacts are among these: no calendar capability
/// fails with one.
pub fn code(code: PimErrorCode) -> Option<ErrorCode> {
    match code {
        PimErrorCode::Unsupported => Some(ErrorCode::CapabilityMissing),
        PimErrorCode::PermissionDenied => Some(ErrorCode::PermissionDenied),
        PimErrorCode::QuotaExceeded => Some(ErrorCode::QuotaExceeded),
        PimErrorCode::RateLimited => Some(ErrorCode::RateLimited),
        PimErrorCode::Busy => Some(ErrorCode::StoreBusy),
        PimErrorCode::SearchUnsupported => Some(ErrorCode::QueryUnanswerable),
        PimErrorCode::CalendarNotFound => Some(ErrorCode::CalendarNotFound),
        PimErrorCode::CalendarDuplicate => Some(ErrorCode::CalendarDuplicate),
        PimErrorCode::EventNotFound => Some(ErrorCode::EventNotFound),
        PimErrorCode::EventUnreadable => Some(ErrorCode::EventUnreadable),
        PimErrorCode::EventInvalid => Some(ErrorCode::EventInvalid),
        PimErrorCode::PreconditionFailed => Some(ErrorCode::PreconditionFailed),
        PimErrorCode::ItemDuplicate => Some(ErrorCode::ItemDuplicate),
        PimErrorCode::BodyPending => Some(ErrorCode::BodyPending),
        PimErrorCode::PageTokenInvalid => Some(ErrorCode::PageTokenInvalid),
        PimErrorCode::Secret
        | PimErrorCode::Session
        | PimErrorCode::Disconnected
        | PimErrorCode::Backend => None,
        PimErrorCode::MailboxUnreadable
        | PimErrorCode::MailboxNotFound
        | PimErrorCode::MailboxDuplicate
        | PimErrorCode::MessageInvalid
        | PimErrorCode::MessageUnreadable
        | PimErrorCode::MessageNotFound
        | PimErrorCode::RecipientRefused => None,
        PimErrorCode::AddressbookNotFound
        | PimErrorCode::AddressbookDuplicate
        | PimErrorCode::CardNotFound
        | PimErrorCode::CardUnreadable
        | PimErrorCode::CardInvalid => None,
    }
}

#[cfg(test)]
mod tests {
    use pimalaya_cli::error::code_of;

    use crate::error::pim::*;

    #[test]
    fn a_failure_reads_as_its_text_then_its_sources() {
        let code = PimErrorCode::EventNotFound;
        let mut err = PimError::new(code, "Item `a` not found");
        err.sources = vec!["HTTP 404".to_string(), "Gone".to_string()];

        let err = report(err);
        assert_eq!(code_of(&err), Some(ErrorCode::EventNotFound));
        let chain = Vec::from_iter(err.chain().map(ToString::to_string));
        assert_eq!(chain, ["Item `a` not found", "HTTP 404", "Gone"]);
    }

    /// A secret refused, a session lost and a failure io-pim names no
    /// better all print `"code": null`.
    #[test]
    fn a_failure_no_caller_acts_on_has_no_code() {
        use PimErrorCode::{Backend, Secret, Session};

        for code in [Secret, Session, Backend] {
            let err = report(PimError::new(code, "HTTP 401"));
            assert_eq!(code_of::<ErrorCode>(&err), None, "{code:?}");
        }
    }
}
