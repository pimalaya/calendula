//! # Google Calendar client
//!
//! What a `gcal` command runs on: the App and io-gcal's [`GcalSession`] of
//! the account's Google backend, opened by the session of the run
//! (`crate::session`) and lent for one command; and what the commands read
//! of a refusal.
//!
//! There is no discovery step: the Calendar API lives at one well-known
//! base URL, and the connection opens at the first request, through the
//! proxy the account names.

use core::error::Error;

use anyhow::Result;
use io_free::run::Run;
use io_gcal::{
    pim::GcalPimConfig,
    v3::{
        client::GcalSession,
        send::{GcalSendError, gcal_api_url, gcal_request, gcal_request_json, gcal_send},
    },
};
use io_http::{rfc3986::query::http_query_append, rfc9110::request::HttpRequest};
use io_pim::error::PimError;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use crate::{
    account::context::Account,
    app::App,
    error::{code::ErrorCode, pim},
    shared::refusal::Refusal,
};

/// The Calendar client every command runs against.
pub struct GcalClient<'a> {
    /// The catalogue io-gcal's commands run on.
    pub app: &'a mut App<'static>,
    /// The session they are lent: the token and the connections.
    pub session: &'a mut GcalSession,
    /// The name of the account the client runs for.
    pub name: &'a str,
    /// The account the commands take defaults from.
    pub account: &'a Account,
}

impl GcalClient<'_> {
    /// What the Calendar API answers `request`, parsed as `T`, the
    /// passthrough of the commands io-gcal does not cover.
    pub fn raw<T: DeserializeOwned>(&mut self, request: HttpRequest) -> Result<T, GcalSendError> {
        let Self { app, session, .. } = self;
        app.run(|io| session.run(io, async |http, _| gcal_send(http, request).await))
    }

    /// The resource at `segments` under the Calendar API, as Google sent
    /// it.
    pub fn raw_get(&mut self, segments: &[&str]) -> Result<Value> {
        let url = gcal_api_url(segments)?;
        let request = gcal_request(&self.session.http_auth, "GET", url)?;
        Ok(self.raw(request)?)
    }

    /// What the Calendar API answers a `POST` of `body` to `segments`, as
    /// Google sent it.
    pub fn raw_post<B: Serialize>(&mut self, segments: &[&str], body: &B) -> Result<Value> {
        let url = gcal_api_url(segments)?;
        let request = gcal_request_json(&self.session.http_auth, "POST", url, body, None)?;
        Ok(self.raw(request)?)
    }

    /// Every item of the listing at `segments` under the Calendar API,
    /// queried by `params`, each as Google sent it: the pages followed
    /// through `nextPageToken`, the items of each read from `items`, a
    /// page leaving the key out holding none.
    pub fn raw_items<P: Serialize>(&mut self, segments: &[&str], params: &P) -> Result<Vec<Value>> {
        let mut base = gcal_api_url(segments)?;
        http_query_append(&mut base, params).map_err(GcalSendError::from)?;

        let mut items = Vec::new();
        let mut page_token: Option<String> = None;

        loop {
            let mut url = base.clone();

            if let Some(token) = &page_token {
                url.query_pairs_mut().append_pair("pageToken", token);
            }

            let request = gcal_request(&self.session.http_auth, "GET", url)?;
            let mut page: Map<String, Value> = self.raw(request)?;

            if let Some(Value::Array(page_items)) = page.remove("items") {
                items.extend(page_items);
            }

            match page.remove("nextPageToken") {
                Some(Value::String(next)) => page_token = Some(next),
                _ => return Ok(items),
            }
        }
    }
}

/// The code of a Calendar refusal in an error chain, the one io-gcal's
/// binding gives a refused capability.
pub fn refusal_code(cause: &(dyn Error + 'static)) -> Option<ErrorCode> {
    let err = cause.downcast_ref::<GcalSendError>()?;
    pim::code(GcalPimConfig::error_code(err))
}

/// `err`, a failure of the binding, in the words of calendula: the option
/// or the command a user answers it with.
pub fn worded(mut err: PimError) -> PimError {
    const ASK: &str = "ask to mail nobody or leave the choice out";
    const PAINT: &str = "set it with an update";

    if let Some(text) = err.text.strip_suffix(ASK) {
        err.text = format!("{text}give --send-updates none or leave it out");
    }

    let id = err.text.strip_prefix("Calendar `");
    let id = id.and_then(|text| text.split('`').next());
    if let Some(id) = id
        && err.text.contains(PAINT)
    {
        let paint = format!("set it with `calendar update {id} -C <COLOR>`");
        err.text = err.text.replace(PAINT, &paint);
    }

    err
}

/// The refusal of a Calendar API error in a chain, for the `gcal`
/// commands: the status, the first reason and the message Google
/// answered.
pub fn refusal(cause: &(dyn Error + 'static)) -> Option<Refusal> {
    let err = cause.downcast_ref::<GcalSendError>()?.api()?;

    Some(Refusal {
        status: Some(err.status),
        reason: err.reasons.first().cloned(),
        message: err.message.clone(),
        code: None,
        retry_after: err.retry_after.map(|delay| delay.as_secs()),
    })
}

#[cfg(test)]
mod tests {
    use io_gcal::v3::{rest::events::GcalEvent, send::GcalApiError};
    use io_pim::{collection::PimItem, error::PimErrorCode};
    use serde_json::json;

    use crate::{
        gcal::client::*,
        shared::{
            event::{Event, expand},
            item::CalendarItem,
        },
    };

    /// The item io-gcal's binding lists for the event `value` Google
    /// answers.
    fn item(value: Value) -> CalendarItem {
        let event: GcalEvent = serde_json::from_value(value).unwrap();
        CalendarItem::from(PimItem {
            id: event.id.clone().unwrap_or_default(),
            collection: String::from("primary"),
            contents: Some(event.to_ical_series(&[]).into_bytes()),
            ..Default::default()
        })
    }

    /// The iCalendar an event of Google becomes projects as one a server
    /// keeps.
    #[test]
    fn an_event_of_google_feeds_the_shared_projection() {
        let events = Event::project(&item(json!({
            "id": "event-1",
            "summary": "Stand-up",
            "start": { "dateTime": "2026-08-14T09:00:00Z" },
            "end": { "dateTime": "2026-08-14T10:00:00Z" },
        })));

        let [event] = &events[..] else {
            panic!("{events:?}");
        };
        assert_eq!((&*event.id, &*event.calendar_id), ("event-1", "primary"));
        assert_eq!(event.summary.as_deref(), Some("Stand-up"));
        assert_eq!(event.start.as_deref(), Some("2026-08-14T09:00:00Z"));
        assert_eq!(event.end.as_deref(), Some("2026-08-14T10:00:00Z"));
    }

    /// A weekly series at 09:00 in Paris read from a calendar in UTC keeps
    /// 09:00 across the daylight-saving change, as Google expands it.
    #[test]
    fn a_zoned_series_keeps_its_wall_time_across_dst() {
        let item = item(json!({
            "id": "w",
            "status": "confirmed",
            "iCalUID": "w@example.org",
            "start": { "dateTime": "2027-03-15T08:00:00Z", "timeZone": "Europe/Paris" },
            "end": { "dateTime": "2027-03-15T08:30:00Z", "timeZone": "Europe/Paris" },
            "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=3"],
        }));

        let events = expand::occurrences(&item, None).unwrap().into_iter();
        let starts = Vec::from_iter(events.filter_map(|event| event.start));
        assert_eq!(
            starts,
            [
                "2027-03-15T09:00:00+01:00",
                "2027-03-22T09:00:00+01:00",
                "2027-03-29T09:00:00+02:00",
            ]
        );
    }

    /// A refused `gcal` command is coded as the unified ones are.
    #[test]
    fn a_refused_command_carries_its_code() {
        let code = |status: u16, reason: &str| {
            let refused = GcalApiError {
                status,
                reasons: vec![reason.to_owned()],
                ..Default::default()
            };
            refusal_code(&GcalSendError::Api(Box::new(refused)))
        };

        let denied = Some(ErrorCode::PermissionDenied);
        assert_eq!(code(403, "insufficientPermissions"), denied);
        let limited = Some(ErrorCode::RateLimited);
        assert_eq!(code(403, "rateLimitExceeded"), limited);
        assert_eq!(code(429, ""), limited);
        let stale = Some(ErrorCode::PreconditionFailed);
        assert_eq!(code(412, "conditionNotMet"), stale);
        assert_eq!(code(500, "backendError"), None);
    }

    /// A refusal names the option or the command answering it.
    #[test]
    fn a_refusal_names_the_option_answering_it() {
        let worded = |text: &str| worded(PimError::new(PimErrorCode::Backend, text)).text;

        assert_eq!(
            worded(
                "Cannot mail the attendees of an event organized by a@b.c: Google imports it and \
                 mails nobody; ask to mail nobody or leave the choice out"
            ),
            "Cannot mail the attendees of an event organized by a@b.c: Google imports it and \
             mails nobody; give --send-updates none or leave it out"
        );
        assert_eq!(
            worded(
                "Calendar `x` was created without its colour; set it with an update rather than \
                 creating it again"
            ),
            "Calendar `x` was created without its colour; set it with \
             `calendar update x -C <COLOR>` rather than creating it again"
        );
        assert_eq!(worded("HTTP 500"), "HTTP 500");
    }
}
