//! # CalDAV errors
//!
//! The answers refusing a `caldav` command, read off io-webdav's typed
//! errors: the refusal a command prints as its result, the code of each,
//! and the entry of an item a REPORT answered without its data.
//!
//! The codes are io-webdav's binding's, as those of the unified commands,
//! whose own failures come coded from it (`crate::error::pim`).

use core::error::Error;

use anyhow::Error as AnyError;
use io_pim::error::{PimError, PimErrorCode};
use io_webdav::{
    client::error::WebdavClientError,
    pim::{WebdavPimAuth, caldav::CaldavPimConfig},
    rfc4918::{
        follow_redirects::WebdavFollowRedirectsError, send::WebdavSendError,
        typed::WebdavUnreadableEntry,
    },
    rfc6578::sync_collection::WebdavSyncCollectionError,
};

use crate::{
    error::{
        code::{ErrorCode, recoded},
        item::ItemError,
        pim,
    },
    shared::refusal::Refusal,
};

/// What a server refusing an iCalendar leaves the caller to fix.
const ITEM_HINT: &str =
    "calendula sends the item unchanged, so the server's answer says what to fix";

/// `err`, a failure of the binding, a refused iCalendar told what to do of
/// it.
pub fn worded(mut err: PimError) -> PimError {
    if matches!(err.code, PimErrorCode::EventInvalid) {
        err.text = format!("{}: {ITEM_HINT}", err.text);
    }

    err
}

/// The refusal of a WebDAV error in a chain, for the `caldav` commands:
/// the status and the body the server answered, which names no reason.
pub fn refusal(cause: &(dyn Error + 'static)) -> Option<Refusal> {
    let (status, body) = match cause.downcast_ref::<WebdavClientError>()? {
        WebdavClientError::Send(WebdavSendError::HttpStatus { status, body })
        | WebdavClientError::WebdavSyncCollection(WebdavSyncCollectionError::Send(
            WebdavSendError::HttpStatus { status, body },
        ))
        | WebdavClientError::WebdavFollowRedirects(WebdavFollowRedirectsError::HttpStatus {
            status,
            body,
        }) => (*status, body),
        _ => return None,
    };

    Some(Refusal {
        status: Some(status),
        reason: None,
        message: body.trim().to_owned(),
        code: None,
        retry_after: None,
    })
}

/// `err` under a message saying the account configures no `auth`, when
/// the server answered a request 401 (RFC 9110 §15.5.2) and `auth` sent
/// no credential; any other failure is `err` unchanged, its code kept.
pub fn unauthenticated(err: AnyError, auth: &WebdavPimAuth) -> AnyError {
    let asked = |cause: &(dyn Error + 'static)| {
        let refusal = refusal(cause);
        refusal.is_some_and(|refusal| refusal.status == Some(401))
    };

    if *auth != WebdavPimAuth::None || !err.chain().any(asked) {
        return err;
    }

    err.context(
        "CalDAV server answered 401: it asks for credentials, and the account configures no `auth`",
    )
}

/// The code of a CalDAV refusal in an error chain.
pub fn refusal_code(cause: &(dyn Error + 'static)) -> Option<ErrorCode> {
    let err = cause.downcast_ref::<WebdavClientError>()?;
    pim::code(CaldavPimConfig::error_code(err))
}

/// The failure of a request naming one item: a 404 or a 410 is
/// `event-not-found`, the item gone or never there.
pub fn item_refusal(err: WebdavClientError) -> AnyError {
    match err {
        WebdavClientError::Send(WebdavSendError::HttpStatus {
            status: 404 | 410, ..
        }) => recoded(ErrorCode::EventNotFound, err),
        err => err.into(),
    }
}

/// The entry of a listed item the server answered without its data, as
/// `event list` prints it.
pub fn unreadable_row(row: WebdavUnreadableEntry) -> ItemError {
    let (id, err) = CaldavPimConfig::unreadable_error(row);
    pim::item_error(id, err)
}

#[cfg(test)]
mod tests {
    use anyhow::Error;
    use io_webdav::rfc4918::WebdavPropFailure;
    use pimalaya_cli::error::{ErrorReport, code_of, with_code};

    use crate::{caldav::error::*, error::report::code};

    /// A refusal of `status` carrying `body`, as io-webdav builds it.
    fn refused(status: u16, body: &str) -> WebdavClientError {
        let body = body.to_owned();
        WebdavClientError::Send(WebdavSendError::HttpStatus { status, body })
    }

    /// A `DAV:error` body naming the CalDAV precondition `name`.
    fn precondition(name: &str) -> String {
        format!(
            r#"<?xml version="1.0"?><D:error xmlns:D="DAV:"><C:{name} xmlns:C="urn:ietf:params:xml:ns:caldav"/></D:error>"#
        )
    }

    /// A refused `caldav` command is coded as the unified ones are, from
    /// its status and the precondition its body names, whatever wraps it.
    #[test]
    fn a_refused_command_carries_its_code() {
        let quota = r#"<D:error xmlns:D="DAV:"><D:quota-not-exceeded/></D:error>"#;
        let invalid = precondition("valid-calendar-data");
        let size = precondition("max-resource-size");

        let cases = [
            (403, "", Some(ErrorCode::PermissionDenied)),
            (403, quota, Some(ErrorCode::QuotaExceeded)),
            (507, "", Some(ErrorCode::QuotaExceeded)),
            (429, "", Some(ErrorCode::RateLimited)),
            (412, "", Some(ErrorCode::PreconditionFailed)),
            (403, invalid.as_str(), Some(ErrorCode::EventInvalid)),
            (400, "Cannot parse VCALENDAR", Some(ErrorCode::EventInvalid)),
            (403, size.as_str(), None),
            (401, "", None),
            (404, "", None),
            (500, "", None),
        ];
        for (status, body, expected) in cases {
            let err = Error::from(refused(status, body)).context("Put item `e1.ics`");
            assert_eq!(code(&err), expected, "{status} {body}: {err:#}");
            assert_eq!(code_of(&with_code(err, code)), expected);
        }

        let body = precondition("no-uid-conflict");
        let send = WebdavSendError::DuplicateUid { status: 409, body };
        let err = Error::from(WebdavClientError::Send(send));
        assert_eq!(code(&err), Some(ErrorCode::ItemDuplicate), "{err:#}");
    }

    /// `caldav get` and `caldav delete` naming an item the server does not
    /// hold carry `event-not-found`, as `event read` does, the server's
    /// message kept, a failure object printing both.
    #[test]
    fn a_command_on_a_missing_item_is_coded() {
        for status in [404, 410] {
            let err = item_refusal(refused(status, "record Id not found"));
            assert!(err.to_string().contains("record Id not found"), "{err:#}");
            let report = ErrorReport::<ErrorCode>::from(with_code(err, code));
            let object = serde_json::to_value(&report).unwrap();
            assert_eq!(object["code"], "event-not-found", "{object}");
        }

        let err = item_refusal(refused(403, ""));
        assert_eq!(code(&err), Some(ErrorCode::PermissionDenied), "{err:#}");
    }

    /// A refused iCalendar says what to do of it, the server's answer its
    /// cause; any other failure is worded as it was.
    #[test]
    fn a_refused_icalendar_says_what_to_fix() {
        let refused = PimError::new(PimErrorCode::EventInvalid, "HTTP 403").wrap(
            PimErrorCode::EventInvalid,
            "The server rejected the iCalendar as invalid",
        );
        let err = worded(refused);
        assert_eq!(
            err.text,
            "The server rejected the iCalendar as invalid: calendula sends the item unchanged, \
             so the server's answer says what to fix"
        );
        assert_eq!(err.sources, ["HTTP 403"]);

        let other = worded(PimError::new(PimErrorCode::Backend, "HTTP 500"));
        assert_eq!(other.text, "HTTP 500");
    }

    /// Each row the server refused is an entry naming its item, a 403
    /// `permission-denied`, its refused properties in its sources.
    #[test]
    fn a_report_names_the_rows_it_could_not_read() {
        let row = |id: &str, status, failures: &[(&str, u16)]| {
            let failures = failures.iter().map(|(property, status)| WebdavPropFailure {
                status: *status,
                property: String::from(*property),
            });
            let row = WebdavUnreadableEntry {
                id: id.to_owned(),
                href: format!("/calendars/me/cal/{id}"),
                status,
                failures: failures.collect(),
            };
            let entry = unreadable_row(row);
            (entry.id.unwrap(), entry.code, entry.error, entry.sources)
        };
        let expected = |id: &str, code, error: &str, sources: &[&str]| {
            let sources = Vec::from_iter(sources.iter().map(ToString::to_string));
            (id.to_owned(), Some(code), error.to_owned(), sources)
        };

        assert_eq!(
            row("e2.ics", Some(403), &[]),
            expected(
                "e2.ics",
                ErrorCode::PermissionDenied,
                "The server refused the item with status 403",
                &[]
            )
        );
        assert_eq!(
            row("e3.ics", None, &[("calendar-data", 403)]),
            expected(
                "e3.ics",
                ErrorCode::PermissionDenied,
                "The server refused the item data",
                &["calendar-data (403)"]
            )
        );
        assert_eq!(
            row("e4.ics", None, &[]),
            expected(
                "e4.ics",
                ErrorCode::EventUnreadable,
                "The server sent the item without its data",
                &[]
            )
        );
    }
}
