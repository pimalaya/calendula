//! # Microsoft Graph client
//!
//! calendula's Microsoft Graph client, built from a [`MsgraphConfig`] for
//! the backend and the `msgraph` commands alike: the remote catalogue and
//! io-msgraph's [`MsgraphSession`], holding the credential and the user.

use std::path::PathBuf;

use anyhow::{Error, Result, anyhow};
use io_free::run::Run;
use io_msgraph::v1::{
    client::MsgraphSession,
    page::{MsgraphPage, msgraph_page_get},
    send::{MSGRAPH_API_BASE, MsgraphRequest, MsgraphSendError, MsgraphSendOutput, msgraph_send},
};
use pimalaya_config::secret::SecretResolver;
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use serde_json::Value;
use url::Url;

use crate::{
    app::{local, remote::App},
    cli::resolve_account,
    config::{MsgraphConfig, default_msgraph_alpn},
    error::{ErrorCode, recoded},
};

/// A Graph client, for the backend and the `msgraph` commands alike: the
/// catalogue its requests run on, and the session io-msgraph's commands
/// are lent.
pub struct MsgraphClient {
    /// The catalogue the requests run on.
    pub app: App<'static>,
    /// The token, the calendars owner and the connections.
    pub session: MsgraphSession,
}

impl MsgraphClient {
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
/// Loads the configuration, picks the active account, then opens the
/// client.
///
/// Bails when the account carries no `[msgraph]` block.
pub fn build_msgraph_client(
    config_paths: &[PathBuf],
    account_name: Option<&str>,
) -> Result<MsgraphClient> {
    let (_, name, mut account_config) = resolve_account(config_paths, account_name)?;

    let config = account_config
        .msgraph
        .take()
        .ok_or_else(|| anyhow!("Microsoft Graph configuration is missing for account `{name}`"))?;

    connect(&config, &mut SecretResolver::new())
}

/// Opens a client sending the configured bearer token, resolved through
/// `resolver` so a command another backend of the same account names too
/// is spawned once.
///
/// The connection opens at the first request. The account's
/// `msgraph.alpn` wins, else [`default_msgraph_alpn`] pins the HTTP/1.1
/// io-http speaks.
pub fn connect(config: &MsgraphConfig, resolver: &mut SecretResolver) -> Result<MsgraphClient> {
    let token = local::App::local().run(|io| resolver.resolve(io, &config.auth.token))?;
    let app = App::from_tables(&config.tls, config.proxy.as_ref(), resolver)?;

    let http_auth = SecretString::from(format!("Bearer {}", token.expose_secret()));
    let mut session = MsgraphSession::new(http_auth);
    session.user_id.clone_from(&config.user_id);
    session.layer.alpn = config.alpn.clone().unwrap_or_else(default_msgraph_alpn);

    Ok(MsgraphClient { app, session })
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

#[cfg(test)]
mod tests {
    use clap::Parser;
    use io_msgraph::v1::{
        page::MsgraphPage,
        rest::users::{
            calendars::MsgraphCalendar,
            events::{MsgraphEvent, delta::MsgraphEventDelta},
        },
        send::{MsgraphApiError, MsgraphSendError},
    };
    use serde::de::DeserializeOwned;
    use serde_json::json;

    use crate::{
        error::{self, ErrorCode},
        msgraph::{
            calendars::render::MsgraphCalendarsOutput,
            client::{calendar_refusal, event_refusal},
            events::{
                delta::MsgraphEventDeltaOutput, list::MsgraphEventListCommand,
                render::MsgraphEventsOutput,
            },
        },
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
        assert_eq!(error::code(&err), Some(ErrorCode::EventNotFound), "{err:#}");
        assert!(format!("{err:#}").contains("Refused"), "{err:#}");

        let err = event_refusal(refusal(400, "ErrorInvalidIdMalformed"));
        assert_eq!(error::code(&err), Some(ErrorCode::EventNotFound), "{err:#}");

        let err = event_refusal(refusal(403, "ErrorAccessDenied"));
        let code = error::code(&err);
        assert_eq!(code, Some(ErrorCode::PermissionDenied), "{err:#}");

        let err = calendar_refusal(refusal(404, "ErrorItemNotFound"));
        let code = error::code(&err);
        assert_eq!(code, Some(ErrorCode::CalendarNotFound), "{err:#}");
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
