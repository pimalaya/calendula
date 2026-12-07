//! # Microsoft Graph client
//!
//! calendula's HTTP host serving Microsoft Graph, built from a
//! [`MsgraphConfig`] for the backend and the `msgraph` commands alike: the
//! host implements io-msgraph's [`MsgraphClientMethods`] over the
//! credential and the user its [`MsgraphContext`] holds.

use std::{
    ops::{Deref, DerefMut},
    path::PathBuf,
    pin::pin,
};

use anyhow::{Result, anyhow};
use io_msgraph::v1::{
    client::{MsgraphClient as MsgraphClientMethods, MsgraphClientError},
    send::{MSGRAPH_API_BASE, MsgraphRequest},
};
use pimalaya_config::secret::SecretResolver;
use secrecy::{ExposeSecret, SecretString};
use serde_json::Value;
use url::Url;

use crate::{
    cli::resolve_account,
    config::{MsgraphConfig, ProxyConfig, default_msgraph_alpn},
    error::{ErrorCode, recoded},
    http::HttpHost,
};

/// calendula's HTTP host serving Microsoft Graph.
pub type MsgraphHost = HttpHost<MsgraphContext>;

/// What io-msgraph's client trait reads off the host.
pub struct MsgraphContext {
    /// The `Authorization` header value every request carries (`Bearer
    /// <token>`).
    pub http_auth: SecretString,
    /// The calendars owner: `me`, a user id or a principal name.
    pub user_id: String,
}

impl MsgraphClientMethods for MsgraphHost {
    fn run<F, T, E>(&mut self, coroutine: F) -> Result<T, MsgraphClientError>
    where
        F: Future<Output = Result<T, E>>,
        MsgraphClientError: From<E>,
    {
        let coroutine = pin!(coroutine);
        Ok(self.pump(coroutine)?)
    }

    fn http_auth(&self) -> &SecretString {
        &self.context.http_auth
    }

    fn user_id(&self) -> &str {
        &self.context.user_id
    }
}

#[cfg(test)]
impl MsgraphHost {
    /// A host over `script` sending `token` for the calendars of `me`.
    pub fn scripted_me(script: crate::http_script::Script, token: &str) -> Self {
        let context = MsgraphContext {
            http_auth: SecretString::from(format!("Bearer {token}")),
            user_id: String::from("me"),
        };

        Self::scripted(script, context)
    }
}

/// A Graph host, for the protocol-specific subcommands.
pub struct MsgraphClient {
    inner: MsgraphHost,
}

impl MsgraphClient {
    /// Wraps a Graph host.
    pub fn new(inner: MsgraphHost) -> Self {
        Self { inner }
    }
}

impl MsgraphClient {
    /// The resource at `segments` under the account's owner (`me` or
    /// `users/<id>`), each segment percent-encoded, as Graph sent it.
    pub fn raw_get(&mut self, segments: &[&str]) -> Result<Value> {
        let mut url = Url::parse(MSGRAPH_API_BASE)?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| anyhow!("Cannot build a Graph URL"))?;
            path.pop_if_empty();
            match self.context.user_id.as_str() {
                "me" => path.push("me"),
                user => path.push("users").push(user),
            };
            path.extend(segments);
        }

        let auth = self.context.http_auth.clone();
        Ok(self.raw::<Value>(MsgraphRequest::get(&auth, url))?.response)
    }
}

impl Deref for MsgraphClient {
    type Target = MsgraphHost;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for MsgraphClient {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

/// Loads the configuration, picks the active account, then opens the
/// host.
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

    let inner = connect(&config, &mut SecretResolver::new())?;
    Ok(MsgraphClient::new(inner))
}

/// Opens a host sending the configured bearer token, resolved through
/// `resolver` so a command another backend of the same account names too
/// is spawned once.
///
/// The connection opens at the first request.
pub fn connect(config: &MsgraphConfig, resolver: &mut SecretResolver) -> Result<MsgraphHost> {
    let token = resolver.resolve(config.auth.token.clone())?;
    let alpn = config.alpn.clone().unwrap_or_else(default_msgraph_alpn);
    let tls = config.tls.clone().into_tls(alpn);
    let proxy = ProxyConfig::resolve(config.proxy.clone(), resolver)?;
    let context = MsgraphContext {
        http_auth: SecretString::from(format!("Bearer {}", token.expose_secret())),
        user_id: config.user_id.clone(),
    };

    Ok(MsgraphHost::new(tls, proxy, context))
}

/// The failure of a request naming one event: `event-not-found` when Graph
/// holds no such event ([`is_missing`]), its message kept.
pub fn event_refusal(err: MsgraphClientError) -> anyhow::Error {
    match is_missing(&err) {
        true => recoded(ErrorCode::EventNotFound, err),
        false => err.into(),
    }
}

/// `err` coded by `refusal` when it is Graph's answer, else as it is.
pub fn coded(
    err: anyhow::Error,
    refusal: fn(MsgraphClientError) -> anyhow::Error,
) -> anyhow::Error {
    match err.downcast::<MsgraphClientError>() {
        Ok(err) => refusal(err),
        Err(err) => err,
    }
}

/// The failure of a request naming one calendar: `calendar-not-found` when
/// Graph holds no such calendar ([`is_missing`]), its message kept.
pub fn calendar_refusal(err: MsgraphClientError) -> anyhow::Error {
    match is_missing(&err) {
        true => recoded(ErrorCode::CalendarNotFound, err),
        false => err.into(),
    }
}

/// Whether a request naming one resource found none: a 404, or the 400
/// Graph answers an id it reads as no id of its own
/// (`ErrorInvalidIdMalformed`).
pub fn is_missing(err: &MsgraphClientError) -> bool {
    let MsgraphClientError::Send(send) = err else {
        return false;
    };

    send.api().is_some_and(|api| {
        api.status == 404 || (api.status == 400 && api.code == "ErrorInvalidIdMalformed")
    })
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use io_msgraph::v1::{client::MsgraphClient as _, send::MsgraphRequest};
    use pimalaya_cli::printer::CapturePrinter;
    use serde_json::{Value, json};
    use url::Url;

    use crate::{
        error::{self, ErrorCode},
        http_script::{self, Script},
        msgraph::{
            calendars::{get::MsgraphCalendarGetCommand, list::MsgraphCalendarListCommand},
            client::{MsgraphClient, MsgraphHost},
            events::{
                delete::MsgraphEventDeleteCommand, delta::MsgraphEventDeltaCommand,
                get::MsgraphEventGetCommand, list::MsgraphEventListCommand,
            },
        },
    };

    /// The client over a Graph server answering `status` with an error
    /// envelope of `code`.
    fn refusing(status: u16, code: &str) -> MsgraphClient {
        let body = json!({"error": {"code": code, "message": "Refused"}}).to_string();
        let (script, _) = Script::new([http_script::response(status, "application/json", &body)]);
        MsgraphClient::new(MsgraphHost::scripted_me(script, "token"))
    }

    /// A command naming an event Graph does not hold carries
    /// `event-not-found`, one naming a calendar `calendar-not-found`, as the
    /// unified commands code them, Graph's message kept; another refusal
    /// keeps its own code.
    #[test]
    fn a_msgraph_command_on_a_missing_resource_is_coded() {
        let printer = &mut CapturePrinter::default();

        let get = MsgraphEventGetCommand {
            event_id: String::from("AAMk"),
        };
        let err = get
            .execute(printer, refusing(404, "ErrorItemNotFound"))
            .unwrap_err();
        assert_eq!(error::code(&err), Some(ErrorCode::EventNotFound), "{err:#}");
        assert!(format!("{err:#}").contains("Refused"), "{err:#}");

        let delete = |status, code| {
            let delete = MsgraphEventDeleteCommand {
                event_id: String::from("AAMk"),
            };
            let err = delete
                .execute(&mut CapturePrinter::default(), refusing(status, code))
                .unwrap_err();
            error::code(&err)
        };
        assert_eq!(
            delete(400, "ErrorInvalidIdMalformed"),
            Some(ErrorCode::EventNotFound)
        );
        assert_eq!(
            delete(403, "ErrorAccessDenied"),
            Some(ErrorCode::PermissionDenied)
        );

        let get = MsgraphCalendarGetCommand {
            calendar_id: String::from("AAMk"),
        };
        let err = get
            .execute(printer, refusing(404, "ErrorItemNotFound"))
            .unwrap_err();
        let code = error::code(&err);
        assert_eq!(code, Some(ErrorCode::CalendarNotFound), "{err:#}");
    }

    const NEXT: &str = "https://graph.microsoft.com/v1.0/me/events?$skiptoken=X";
    const DELTA: &str = "https://graph.microsoft.com/v1.0/me/calendarView/delta?$deltatoken=D";

    /// The client over a Graph server answering each of `bodies` 200, and
    /// the requests it receives.
    fn answering(bodies: &[&str]) -> (MsgraphClient, http_script::Requests) {
        let answers = bodies
            .iter()
            .map(|body| http_script::response(200, "application/json", body));
        let (script, requests) = Script::new(answers);
        let client = MsgraphClient::new(MsgraphHost::scripted_me(script, "token"));
        (client, requests)
    }

    /// The request line of the `n`th request.
    fn request_line(requests: &http_script::Requests, n: usize) -> String {
        let requests = requests.lock().unwrap();
        let request = String::from_utf8_lossy(&requests[n]).into_owned();
        request.lines().next().unwrap_or_default().to_owned()
    }

    /// A Graph listing prints Graph's `@odata.nextLink` as `nextPage`,
    /// never beside it, and `--page-token` takes it back as is; the last
    /// page prints `nextPage` `null` (pimalaya-cli output.md, *Paging
    /// resumes*).
    #[test]
    fn a_graph_listing_pages_by_next_page() {
        let first = format!(r#"{{"value":[{{"id":"E1"}}],"@odata.nextLink":"{NEXT}"}}"#);
        let last = r#"{"value":[{"id":"E2"}]}"#;

        let (client, _) = answering(&[&first]);
        let mut printer = CapturePrinter::default();
        let list = MsgraphEventListCommand::try_parse_from(["list"]).unwrap();
        list.execute(&mut printer, client).unwrap();
        let json = printer.into_single().unwrap();
        assert_eq!(json["nextPage"], NEXT, "{json}");
        assert!(json.get("@odata.nextLink").is_none(), "{json}");

        let (client, requests) = answering(&[last]);
        let mut printer = CapturePrinter::default();
        let list = MsgraphEventListCommand::try_parse_from(["list", "--page-token", NEXT]).unwrap();
        list.execute(&mut printer, client).unwrap();
        let json = printer.into_single().unwrap();
        assert_eq!(json["nextPage"], json!(null), "{json}");
        assert!(request_line(&requests, 0).contains("skiptoken=X"));

        // NOTE: the link carries the calendar and the query.
        let both = ["list", "--page-token", NEXT, "-k", "cal"];
        assert!(MsgraphEventListCommand::try_parse_from(both).is_err());

        let calendars = first.replace("E1", "C1");
        let (client, _) = answering(&[&calendars, last]);
        let mut printer = CapturePrinter::default();
        let list = MsgraphCalendarListCommand::try_parse_from(["list"]).unwrap();
        list.execute(&mut printer, client).unwrap();
        let json = printer.into_single().unwrap();
        assert_eq!(json["nextPage"], NEXT, "{json}");
        assert!(json.get("@odata.nextLink").is_none(), "{json}");
        assert_eq!(json["calendars"][0]["id"], "C1", "{json}");
    }

    /// A delta page prints its `@odata.nextLink` as `nextPage`, resumed
    /// through `--page-token`, and keeps the round's `@odata.deltaLink`
    /// raw on its last page.
    #[test]
    fn a_graph_delta_pages_by_next_page_and_keeps_its_delta_link() {
        let first = format!(r#"{{"value":[{{"id":"E1"}}],"@odata.nextLink":"{NEXT}"}}"#);
        let last = format!(r#"{{"value":[{{"id":"E2"}}],"@odata.deltaLink":"{DELTA}"}}"#);

        let args = ["delta", "--from", "2026-11-01", "--to", "2026-11-30"];
        let (client, _) = answering(&[&first]);
        let mut printer = CapturePrinter::default();
        let delta = MsgraphEventDeltaCommand::try_parse_from(args).unwrap();
        delta.execute(&mut printer, client).unwrap();
        let json = printer.into_single().unwrap();
        assert_eq!(json["nextPage"], NEXT, "{json}");
        assert!(json.get("@odata.nextLink").is_none(), "{json}");
        assert!(json.get("@odata.deltaLink").is_none(), "{json}");

        let (client, requests) = answering(&[&last]);
        let mut printer = CapturePrinter::default();
        let args = ["delta", "--page-token", NEXT];
        let delta = MsgraphEventDeltaCommand::try_parse_from(args).unwrap();
        delta.execute(&mut printer, client).unwrap();
        let json = printer.into_single().unwrap();
        assert_eq!(json["nextPage"], json!(null), "{json}");
        assert_eq!(json["@odata.deltaLink"], DELTA, "{json}");
        assert!(request_line(&requests, 0).contains("skiptoken=X"));
    }

    /// A `GET` lost with its kept connection is sent again once, on a fresh
    /// one, which answers it.
    #[test]
    fn a_read_lost_with_its_connection_is_sent_again() {
        let calendars = || http_script::response(200, "application/json", r#"{"value":[]}"#);
        let (script, sent) = Script::new([calendars(), Vec::new(), calendars()]);
        let endpoints = script.endpoints();
        let mut client = MsgraphClient::new(MsgraphHost::scripted_me(script, "token"));

        client.raw_get(&["calendars"]).unwrap();
        client.raw_get(&["calendars"]).unwrap();

        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2], sent[1]);
        let request = String::from_utf8_lossy(&sent[2]);
        assert!(
            request.starts_with("GET /v1.0/me/calendars HTTP/1.1\r\n"),
            "{request}"
        );
        assert_eq!(endpoints.lock().unwrap().len(), 2);
    }

    /// A `POST` lost with its kept connection fails with its network error,
    /// written once: its first attempt may have landed.
    #[test]
    fn a_write_lost_with_its_connection_is_not_sent_again() {
        let calendars = http_script::response(200, "application/json", r#"{"value":[]}"#);
        let (script, sent) = Script::new([calendars, Vec::new()]);
        let endpoints = script.endpoints();
        let mut client = MsgraphClient::new(MsgraphHost::scripted_me(script, "token"));

        client.raw_get(&["calendars"]).unwrap();

        let url = Url::parse("https://graph.microsoft.com/v1.0/me/calendars").unwrap();
        let auth = client.context.http_auth.clone();
        let body = json!({"name": "Work"});
        let create = MsgraphRequest::post_json(&auth, url, &body).unwrap();
        assert!(client.raw::<Value>(create).is_err());

        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 2);
        let request = String::from_utf8_lossy(&sent[1]);
        assert!(
            request.starts_with("POST /v1.0/me/calendars HTTP/1.1\r\n"),
            "{request}"
        );
        assert_eq!(endpoints.lock().unwrap().len(), 1);
    }
}
