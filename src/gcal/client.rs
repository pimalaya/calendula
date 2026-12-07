//! # Google Calendar client
//!
//! calendula's HTTP host serving the Google Calendar API, built from a
//! [`GcalConfig`]: the host implements io-gcal's [`GcalClientMethods`]
//! over the bearer token its [`GcalContext`] holds.
//!
//! There is no discovery step: the Calendar API lives at one well-known
//! base URL, and the connection opens at the first request, through the
//! proxy the account names.

use std::{
    ops::{Deref, DerefMut},
    path::PathBuf,
    pin::pin,
};

use anyhow::{Result, anyhow};
use io_gcal::v3::{
    client::{GcalClient as GcalClientMethods, GcalClientError},
    send::{GcalApiError, GcalSendError, gcal_api_url, gcal_request, gcal_request_json},
};
use io_http::rfc3986::query::http_query_append;
use pimalaya_config::secret::SecretResolver;
use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    account::context::Account,
    cli::resolve_account,
    config::{GcalConfig, ProxyConfig, default_gcal_alpn},
    error::{ErrorCode, recoded},
    http::HttpHost,
};

/// calendula's HTTP host serving the Google Calendar API.
pub type GcalHost = HttpHost<GcalContext>;

/// What io-gcal's client trait reads off the host.
pub struct GcalContext {
    /// The `Authorization` header value every request carries (`Bearer
    /// <token>`).
    pub http_auth: SecretString,
}

impl GcalClientMethods for GcalHost {
    fn run<F, T, E>(&mut self, coroutine: F) -> Result<T, GcalClientError>
    where
        F: Future<Output = Result<T, E>>,
        GcalClientError: From<E>,
    {
        let coroutine = pin!(coroutine);
        Ok(self.pump(coroutine)?)
    }

    fn http_auth(&self) -> &SecretString {
        &self.context.http_auth
    }
}

#[cfg(test)]
impl GcalHost {
    /// A host over `script` sending `token`.
    pub fn scripted_token(script: crate::http_script::Script, token: &str) -> Self {
        let context = GcalContext {
            http_auth: SecretString::from(format!("Bearer {token}")),
        };

        Self::scripted(script, context)
    }
}

/// A Calendar host bundled with the merged runtime [`Account`].
pub struct GcalClient {
    inner: GcalHost,
    /// The name of the account the client runs for.
    pub name: String,
    /// The account the protocol-specific subcommands take defaults from.
    pub account: Account,
}

impl GcalClient {
    /// Wraps a Calendar host.
    pub fn new(inner: GcalHost, name: String, account: Account) -> Self {
        Self {
            inner,
            name,
            account,
        }
    }
}

impl GcalClient {
    /// The resource at `segments` under the Calendar API, as Google sent
    /// it.
    pub fn raw_get(&mut self, segments: &[&str]) -> Result<Value> {
        let url = gcal_api_url(segments)?;
        let request = gcal_request(self.http_auth(), "GET", url)?;
        Ok(self.raw(request)?)
    }

    /// What the Calendar API answers a `POST` of `body` to `segments`, as
    /// Google sent it.
    pub fn raw_post<B: Serialize>(&mut self, segments: &[&str], body: &B) -> Result<Value> {
        let url = gcal_api_url(segments)?;
        let request = gcal_request_json(self.http_auth(), "POST", url, body, None)?;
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

            let request = gcal_request(self.http_auth(), "GET", url)?;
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

impl Deref for GcalClient {
    type Target = GcalHost;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for GcalClient {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

/// Loads the configuration, picks the active account, then opens the
/// host.
///
/// Bails when the account carries no `[gcal]` block.
pub fn build_gcal_client(
    config_paths: &[PathBuf],
    account_name: Option<&str>,
) -> Result<GcalClient> {
    let (config, name, mut account_config) = resolve_account(config_paths, account_name)?;

    let gcal_config = account_config
        .gcal
        .take()
        .ok_or_else(|| anyhow!("Google Calendar configuration is missing for account `{name}`"))?;

    let account = Account::from(config).merge(Account::from(account_config));
    let inner = connect(&gcal_config, &mut SecretResolver::new())?;

    Ok(GcalClient::new(inner, name, account))
}

/// Opens a host sending the configured bearer token, resolved through
/// `resolver` so a command another backend of the same account names too
/// is spawned once.
///
/// The connection opens at the first request, through the account's
/// proxy. The account's `gcal.alpn` wins, else [`default_gcal_alpn`] pins
/// the HTTP/1.1 io-http is the only client for.
pub fn connect(config: &GcalConfig, resolver: &mut SecretResolver) -> Result<GcalHost> {
    let token = resolver.resolve(config.auth.token.clone())?;
    let alpn = config.alpn.clone().unwrap_or_else(default_gcal_alpn);
    let tls = config.tls.clone().into_tls(alpn);
    let proxy = ProxyConfig::resolve(config.proxy.clone(), resolver)?;
    let context = GcalContext {
        http_auth: SecretString::from(format!("Bearer {}", token.expose_secret())),
    };

    Ok(GcalHost::new(tls, proxy, context))
}

/// The Calendar API's own answer in a client error, if it is one.
fn api_of(err: &GcalClientError) -> Option<&GcalApiError> {
    match err {
        GcalClientError::Send(send) => send.api(),
        GcalClientError::Transport(_) => None,
    }
}

/// The code of a Calendar refusal in an error chain: [`google_code`]'s,
/// else a 412 `precondition-failed`.
pub(crate) fn refusal_code(cause: &(dyn std::error::Error + 'static)) -> Option<ErrorCode> {
    let err = api_of(cause.downcast_ref::<GcalClientError>()?)?;

    match err.status {
        412 => Some(ErrorCode::PreconditionFailed),
        _ => google_code(err),
    }
}

/// The failure of a request naming one event: a 404 or a 410 is
/// `event-not-found`, the event gone or never there.
pub fn item_refusal(err: GcalClientError) -> anyhow::Error {
    match api_of(&err).map(|api| api.status) {
        Some(404 | 410) => recoded(ErrorCode::EventNotFound, err),
        _ => err.into(),
    }
}

/// The failure of an event write (`events.insert`, `events.import`,
/// `events.update`) answered 400, coded `event-invalid`: calendula builds
/// every parameter of that request, so a 400 refuses the event it sends,
/// a field missing or a value Google does not take. The answer is handed
/// back otherwise.
pub fn invalid_event(err: GcalClientError) -> Result<anyhow::Error, GcalClientError> {
    match api_of(&err).map(|api| api.status) {
        Some(400) => Ok(recoded(ErrorCode::EventInvalid, err)),
        _ => Err(err),
    }
}

/// The code of a Google refusal: a 429, or a 403 naming a rate limit or a
/// quota ([`throttles`]), is `rate-limited`; any other 403 is
/// `permission-denied`.
///
/// Neverest's (neverest/src/throttle.rs), which reads it after its waits,
/// calendula taking none.
fn google_code(err: &GcalApiError) -> Option<ErrorCode> {
    match err.status {
        429 => Some(ErrorCode::RateLimited),
        403 if throttles(err) => Some(ErrorCode::RateLimited),
        403 => Some(ErrorCode::PermissionDenied),
        _ => None,
    }
}

/// Whether a 403 throttles, the part of neverest's `google_refusal` a 403
/// reaches: a reason or a wording naming a rate limit or a quota, per
/// minute or per day, a missing credential's daily limit aside.
fn throttles(err: &GcalApiError) -> bool {
    let has_reason = |reason: &str| {
        err.reasons
            .iter()
            .chain(&err.detail_reasons)
            .any(|r| r == reason)
    };

    let mut text = err.message.clone();
    for reason in err.reasons.iter().chain(&err.detail_reasons) {
        text.push(' ');
        text.push_str(reason);
    }
    let squeezed = squeeze(&text);

    let rate = err.google_status.as_deref() == Some("RESOURCE_EXHAUSTED")
        || [
            "rateLimitExceeded",
            "userRateLimitExceeded",
            "quotaExceeded",
            "RATE_LIMIT_EXCEEDED",
        ]
        .iter()
        .any(|reason| has_reason(reason))
        || squeezed.contains("ratelimitexceeded")
        || squeezed.contains("quotaexceeded");

    let daily = has_reason("dailyLimitExceeded")
        || ((squeezed.contains("dailylimit") || squeezed.contains("perday"))
            && !squeezed.contains("unauthenticated"));
    let minute = squeezed.contains("perminute") || squeezed.contains("per100seconds");

    daily || minute || rate
}

/// The ASCII letters and digits of a text, lowercased.
fn squeeze(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The refusal of a Calendar API error in a chain, for the `gcal`
/// commands: the status, the first reason and the message Google
/// answered.
pub(crate) fn refusal(
    cause: &(dyn std::error::Error + 'static),
) -> Option<crate::shared::refusal::Refusal> {
    let err = api_of(cause.downcast_ref::<GcalClientError>()?)?;

    Some(crate::shared::refusal::Refusal {
        status: Some(err.status),
        reason: err.reasons.first().cloned(),
        message: err.message.clone(),
        code: None,
        retry_after: err.retry_after.map(|delay| delay.as_secs()),
    })
}
