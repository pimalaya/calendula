//! # Raw request command
//!
//! Sends an arbitrary Google Calendar API request and prints the JSON
//! response, the escape hatch for the endpoints no command covers.

use anyhow::{Context, Result, bail};
use clap::Parser;
use io_gcal::v3::send::{GCAL_API_BASE, gcal_request, gcal_request_json};
use io_http::rfc9110::request::HttpRequest;
use pimalaya_cli::printer::Printer;
use secrecy::SecretString;
use serde_json::Value;
use url::Url;

use crate::{
    gcal::client::GcalClient,
    shared::raw_json::{RawJsonOutput, request_url},
};

/// Send a raw Google Calendar API request and print the JSON response.
///
/// The path is joined onto the Calendar `v3/` base, or a full URL is used
/// as-is when it is on Google's API origin, refused before anything is
/// sent otherwise. JSON output: `{response}`, the raw Calendar response.
#[derive(Debug, Parser)]
pub struct GcalRequestCommand {
    /// HTTP method: get, post, put, patch, delete.
    #[arg(value_name = "METHOD")]
    pub method: String,
    /// Calendar path (joined onto `v3/`) or a full URL.
    #[arg(value_name = "PATH")]
    pub path: String,
    /// Raw JSON body for post / put / patch.
    #[arg(value_name = "JSON")]
    pub body: Option<String>,
}

impl GcalRequestCommand {
    pub fn execute(self, printer: &mut impl Printer, mut client: GcalClient) -> Result<()> {
        let auth = client.session.http_auth.clone();
        let request = self.request(&auth)?;
        let response: Value = client.raw(request)?;

        printer.out(RawJsonOutput { response })
    }

    /// The request the command sends, authorized by `auth`: the method
    /// parsed, the URL resolved and the body read before anything is sent.
    fn request(&self, auth: &SecretString) -> Result<HttpRequest> {
        let url = resolve_url(&self.path)?;
        let method = self.method.to_ascii_uppercase();

        let request = match method.as_str() {
            "GET" | "DELETE" => gcal_request(auth, &method, url)?,
            "POST" | "PUT" | "PATCH" => {
                let body = parse_body(self.body.as_deref())?;
                gcal_request_json(auth, &method, url, &body, None)?
            }
            other => bail!("Unsupported method `{other}` (use get/post/put/patch/delete)"),
        };

        Ok(request)
    }
}

/// Parses the optional raw body, an absent one meaning JSON null.
fn parse_body(body: Option<&str>) -> Result<Value> {
    serde_json::from_str(body.unwrap_or("null")).context("Parse request body JSON error")
}

/// The request URL: a path joined onto the Calendar base, a full URL
/// as-is when it is on Google's API origin and refused otherwise.
fn resolve_url(path: &str) -> Result<Url> {
    request_url(GCAL_API_BASE, path)
}

#[cfg(test)]
mod tests {
    use secrecy::SecretString;
    use serde_json::json;

    use crate::{gcal::request::GcalRequestCommand, shared::raw_json::RawJsonOutput};

    /// The command `method` on `path` sending `body`.
    fn command(method: &str, path: &str, body: Option<&str>) -> GcalRequestCommand {
        GcalRequestCommand {
            method: method.into(),
            path: path.into(),
            body: body.map(Into::into),
        }
    }

    /// A path is joined onto the Calendar base, the body sent as given,
    /// and the answer prints raw under `response`.
    #[test]
    fn a_request_prints_the_raw_answer() {
        let auth = SecretString::from("Bearer made-up");
        let command = command("post", "/calendars", Some(r#"{"summary":"Work"}"#));

        let request = command.request(&auth).unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(
            request.url.as_str(),
            "https://www.googleapis.com/calendar/v3/calendars"
        );
        assert_eq!(request.body, br#"{"summary":"Work"}"#);

        let answer = json!({"kind": "calendar#calendar", "id": "c1", "summary": "Work"});
        let output = RawJsonOutput {
            response: answer.clone(),
        };
        let printed = serde_json::to_value(output).unwrap();
        assert_eq!(printed, json!({"response": answer}));
    }

    #[test]
    fn an_unknown_method_is_refused() {
        let auth = SecretString::from("Bearer made-up");

        let err = command("head", "colors", None).request(&auth).unwrap_err();
        assert!(err.to_string().contains("`HEAD`"), "{err}");
    }
}
