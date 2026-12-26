//! # Microsoft Graph client
//!
//! What a `msgraph` command runs on: the App and io-msgraph's
//! [`MsgraphSession`] of the account's Graph backend, opened by the session
//! of the run (`crate::session`) and lent for one command; and what the
//! commands read of a refusal, which the binding words for the unified
//! ones.

use core::error::Error as StdError;

use anyhow::{Error, Result, anyhow};
use io_free::run::Run;
use io_msgraph::{
    pim::MsgraphPimConfig,
    v1::{
        client::MsgraphSession,
        page::{MsgraphPage, msgraph_page_get},
        send::{
            MSGRAPH_API_BASE, MsgraphRequest, MsgraphSendError, MsgraphSendOutput, msgraph_send,
        },
    },
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use url::Url;

use crate::{
    app::App,
    error::{
        code::{ErrorCode, recoded},
        pim,
    },
    shared::refusal::Refusal,
};

/// The Graph client every command runs against.
pub struct MsgraphClient<'a> {
    /// The catalogue io-msgraph's commands run on.
    pub app: &'a mut App<'static>,
    /// The session they are lent: the token, the calendars owner and the
    /// connections.
    pub session: &'a mut MsgraphSession,
}

impl MsgraphClient<'_> {
    /// What Graph answers `request`, parsed as `T`, the passthrough of the
    /// commands io-msgraph does not cover.
    pub fn raw<T: DeserializeOwned>(
        &mut self,
        request: MsgraphRequest,
    ) -> Result<MsgraphSendOutput<T>, MsgraphSendError> {
        let Self { app, session } = self;
        app.run(|io| session.run(io, async |http, _, _| msgraph_send(http, request).await))
    }

    /// The page of `T` an `@odata.nextLink` or an `@odata.deltaLink`
    /// names, of at most `max_page_size` items when given.
    pub fn page_get<T: DeserializeOwned>(
        &mut self,
        link: &str,
        max_page_size: Option<u32>,
    ) -> Result<MsgraphSendOutput<MsgraphPage<T>>, MsgraphSendError> {
        let Self { app, session } = self;
        app.run(|io| {
            session.run(io, async |http, auth, _| {
                msgraph_page_get(http, auth, link, max_page_size).await
            })
        })
    }

    /// The resource at `segments` under the account's owner (`me` or
    /// `users/<id>`), each segment percent-encoded, as Graph sent it.
    pub fn raw_get(&mut self, segments: &[&str]) -> Result<Value> {
        let mut url = Url::parse(MSGRAPH_API_BASE)?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| anyhow!("Cannot build a Graph URL"))?;
            path.pop_if_empty();
            match self.session.user_id.as_str() {
                "me" => path.push("me"),
                user => path.push("users").push(user),
            };
            path.extend(segments);
        }

        let auth = self.session.http_auth.clone();
        Ok(self.raw::<Value>(MsgraphRequest::get(&auth, url))?.response)
    }
}
/// The failure of a request naming one event: `event-not-found` when Graph
/// holds no such event ([`is_missing`]), its message kept.
pub fn event_refusal(err: MsgraphSendError) -> Error {
    match is_missing(&err) {
        true => recoded(ErrorCode::EventNotFound, err),
        false => err.into(),
    }
}

/// `err` coded by `refusal` when it is Graph's answer, else as it is.
pub fn coded(err: Error, refusal: fn(MsgraphSendError) -> Error) -> Error {
    match err.downcast::<MsgraphSendError>() {
        Ok(err) => refusal(err),
        Err(err) => err,
    }
}

/// The failure of a request naming one calendar: `calendar-not-found` when
/// Graph holds no such calendar ([`is_missing`]), its message kept.
pub fn calendar_refusal(err: MsgraphSendError) -> Error {
    match is_missing(&err) {
        true => recoded(ErrorCode::CalendarNotFound, err),
        false => err.into(),
    }
}

/// Whether a request naming one resource found none: a 404, or the 400
/// Graph answers an id it reads as no id of its own
/// (`ErrorInvalidIdMalformed`).
pub fn is_missing(err: &MsgraphSendError) -> bool {
    err.api().is_some_and(|api| {
        api.status == 404 || (api.status == 400 && api.code == "ErrorInvalidIdMalformed")
    })
}

/// The code of a Graph failure in an error chain, the one io-msgraph's
/// binding gives a refused calendar capability.
pub fn refusal_code(cause: &(dyn StdError + 'static)) -> Option<ErrorCode> {
    let err = cause.downcast_ref::<MsgraphSendError>()?;
    pim::code(MsgraphPimConfig::calendar_error_code(err))
}

/// The refusal of a Graph error in a chain, for the `msgraph` commands:
/// the status, `error.code` and `error.message` of what Graph answered.
pub fn refusal(cause: &(dyn StdError + 'static)) -> Option<Refusal> {
    let err = cause.downcast_ref::<MsgraphSendError>()?.api()?;

    Some(Refusal {
        status: Some(err.status),
        reason: Some(err.code.clone()).filter(|code| !code.is_empty()),
        message: err.message.clone(),
        code: None,
        retry_after: err.retry_after.map(|delay| delay.as_secs()),
    })
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use io_msgraph::{
        pim::MsgraphPimConfig,
        v1::{
            page::MsgraphPage,
            rest::users::{
                calendars::MsgraphCalendar,
                events::{MsgraphEvent, delta::MsgraphEventDelta},
            },
            send::{MsgraphApiError, MsgraphSendError},
        },
    };
    use io_pim::{
        collection::{PimItem, PimItems},
        error::PimError,
    };
    use serde::de::DeserializeOwned;
    use serde_json::json;

    use crate::{
        error::{code::ErrorCode, report::code},
        msgraph::{
            calendars::render::MsgraphCalendarsOutput,
            client::{calendar_refusal, event_refusal},
            events::{
                delta::MsgraphEventDeltaOutput, list::MsgraphEventListCommand,
                render::MsgraphEventsOutput,
            },
        },
        shared::{event::Event, item::CalendarItemPage},
    };

    /// The refusal Graph answers with `status`, naming `code`, as
    /// io-msgraph reads it.
    fn refusal(status: u16, code: &str) -> MsgraphSendError {
        let body = json!({"error": {"code": code, "message": "Refused"}}).to_string();
        let err = MsgraphApiError::parse(status, [], body.as_bytes());
        MsgraphSendError::Api(Box::new(err))
    }

    /// A command naming an event Graph does not hold carries
    /// `event-not-found`, one naming a calendar `calendar-not-found`, as the
    /// unified commands code them, Graph's message kept; another refusal
    /// keeps its own code.
    #[test]
    fn a_msgraph_command_on_a_missing_resource_is_coded() {
        let err = event_refusal(refusal(404, "ErrorItemNotFound"));
        assert_eq!(code(&err), Some(ErrorCode::EventNotFound), "{err:#}");
        assert!(format!("{err:#}").contains("Refused"), "{err:#}");

        let err = event_refusal(refusal(400, "ErrorInvalidIdMalformed"));
        assert_eq!(code(&err), Some(ErrorCode::EventNotFound), "{err:#}");

        let err = event_refusal(refusal(403, "ErrorAccessDenied"));
        assert_eq!(code(&err), Some(ErrorCode::PermissionDenied), "{err:#}");

        let err = calendar_refusal(refusal(404, "ErrorItemNotFound"));
        assert_eq!(code(&err), Some(ErrorCode::CalendarNotFound), "{err:#}");
    }

    /// A series whose window Graph refuses is an entry under the code of
    /// the refusal, the other events listed beside it.
    #[test]
    fn a_refused_window_lists_the_other_events_beside_the_error() {
        let lone: MsgraphEvent = serde_json::from_value(json!({
            "id": "L",
            "changeKey": "k1",
            "subject": "Lone",
            "start": { "dateTime": "2026-12-01T09:00:00", "timeZone": "UTC" },
            "end": { "dateTime": "2026-12-01T10:00:00", "timeZone": "UTC" },
        }))
        .unwrap();
        let denied = refusal(403, "ErrorAccessDenied");
        let denied = PimError::caused(MsgraphPimConfig::calendar_error_code(&denied), &denied);

        let page = CalendarItemPage::from(PimItems {
            items: vec![PimItem {
                id: lone.id.clone(),
                collection: String::from("cal"),
                etag: lone.change_key.clone(),
                contents: Some(lone.to_ical_series(&[]).into_bytes()),
                summary: None,
            }],
            errors: vec![(Some(String::from("S1")), denied)],
            ..Default::default()
        });

        let mut errors = page.errors;
        let (events, read) = Event::read_all(&page.items, &mut errors, |item| {
            Event::try_occurrences(item, None)
        });
        let ids = Vec::from_iter(events.iter().map(|event| event.id.as_str()));
        assert_eq!((ids, read), (vec!["L"], 1));
        assert_eq!(events[0].summary.as_deref(), Some("Lone"));

        let [entry] = &errors[..] else {
            panic!("{errors:?}");
        };
        assert_eq!(entry.id.as_deref(), Some("S1"));
        assert_eq!(entry.code, Some(ErrorCode::PermissionDenied));
    }

    const NEXT: &str = "https://graph.microsoft.com/v1.0/me/events?$skiptoken=X";
    const DELTA: &str = "https://graph.microsoft.com/v1.0/me/calendarView/delta?$deltatoken=D";

    /// A page Graph answers as `json`.
    fn page<T: DeserializeOwned>(json: &str) -> MsgraphPage<T> {
        serde_json::from_str(json).unwrap()
    }

    /// A Graph listing prints Graph's `@odata.nextLink` as `nextPage`,
    /// never beside it; the last page prints `nextPage` `null`
    /// (pimalaya-cli output.md, *Paging resumes*). `--page-token` takes the
    /// link back alone: it carries the calendar and the query.
    #[test]
    fn a_graph_listing_pages_by_next_page() {
        let first = format!(r#"{{"value":[{{"id":"E1"}}],"@odata.nextLink":"{NEXT}"}}"#);
        let last = r#"{"value":[{"id":"E2"}]}"#;

        let output = MsgraphEventsOutput::from(page::<MsgraphEvent>(&first));
        let json = serde_json::to_value(output).unwrap();
        assert_eq!(json["nextPage"], NEXT, "{json}");
        assert!(json.get("@odata.nextLink").is_none(), "{json}");

        let output = MsgraphEventsOutput::from(page::<MsgraphEvent>(last));
        let json = serde_json::to_value(output).unwrap();
        assert_eq!(json["nextPage"], json!(null), "{json}");

        let resumed = ["list", "--page-token", NEXT];
        assert!(MsgraphEventListCommand::try_parse_from(resumed).is_ok());
        let both = ["list", "--page-token", NEXT, "-k", "cal"];
        assert!(MsgraphEventListCommand::try_parse_from(both).is_err());

        let calendars = first.replace("E1", "C1");
        let output = MsgraphCalendarsOutput::from(page::<MsgraphCalendar>(&calendars));
        let json = serde_json::to_value(output).unwrap();
        assert_eq!(json["nextPage"], NEXT, "{json}");
        assert!(json.get("@odata.nextLink").is_none(), "{json}");
        assert_eq!(json["calendars"][0]["id"], "C1", "{json}");
    }

    /// A delta page prints its `@odata.nextLink` as `nextPage`, and keeps
    /// the round's `@odata.deltaLink` raw on its last page.
    #[test]
    fn a_graph_delta_pages_by_next_page_and_keeps_its_delta_link() {
        let first = format!(r#"{{"value":[{{"id":"E1"}}],"@odata.nextLink":"{NEXT}"}}"#);
        let last = format!(r#"{{"value":[{{"id":"E2"}}],"@odata.deltaLink":"{DELTA}"}}"#);

        let output = MsgraphEventDeltaOutput::from(page::<MsgraphEventDelta>(&first));
        let json = serde_json::to_value(output).unwrap();
        assert_eq!(json["nextPage"], NEXT, "{json}");
        assert!(json.get("@odata.nextLink").is_none(), "{json}");
        assert!(json.get("@odata.deltaLink").is_none(), "{json}");

        let output = MsgraphEventDeltaOutput::from(page::<MsgraphEventDelta>(&last));
        let json = serde_json::to_value(output).unwrap();
        assert_eq!(json["nextPage"], json!(null), "{json}");
        assert_eq!(json["@odata.deltaLink"], DELTA, "{json}");
    }
}
