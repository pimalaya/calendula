---
cairn: delta
change: coroutine-v2
---

# Delta

The requirements this change will add, modify or remove once it lands, each under the spec file it belongs to. Every MODIFIED text below is what the migration inherits from a library or needs to stay true; no requirement moves by calendula's own choice but "Network deadlines" (question 5 of the proposal). commands.md, projection.md, mcp.md and repl.md do not move: exit codes, error codes, `--json` shapes and configuration keys stay as they are.

## ADDED Requirements

### packaging.md: calendula is an io-free host
calendula SHALL run every coroutine of io-webdav, io-jmap, io-gcal, io-msgraph and io-vdir on a host of its own, and src/ SHALL use no std client of a family crate. The four network backends SHALL share one HTTP host type, io-http's `HttpLayer` over pimalaya-stream's `NetHost`, and vdir SHALL run on a host over pimalaya-stream's `FsHost`; each host SHALL implement the client trait of its library (`WebdavClient`, `JmapClient`, `GcalClient`, `MsgraphClient`, `VdirClient`), so a backend calls the library's operations as methods. Those libraries SHALL be taken with their `client` feature and without `std`, so no std client is compiled into the binary. pimdir is the exception: calendula uses io-pimdir's 1.x client as it is and pumps none of its coroutines. io-oauth's std client MAY mint the tokens of the live suites.

#### Scenario: A std client named in src
- GIVEN a source file naming `WebdavClientStd`, `JmapClientStd`, `GcalClientStd`, `MsgraphClientStd` or `VdirClientStd`
- WHEN any feature set of the `features` job builds
- THEN the build fails, the name being behind a feature calendula leaves off

### packaging.md: Minimum Rust version
`rust-version` SHALL be 1.92, the single MSRV of the family's libraries.

### backends.md: Network deadlines
Every network backend SHALL bound the connect to each address its server resolves to, the TLS handshake, each read and each write at one minute, each socket operation its own budget, so a transfer that progresses never runs out. The name resolution is not bounded. A deadline passing SHALL fail the command uncoded, and fail the backend's row of `account check`.

#### Scenario: A server that accepts and never answers
- GIVEN a CalDAV `home` on a server accepting the connection and sending nothing
- WHEN `calendula --json account check` runs
- THEN the `caldav` row reads `"ok": false`, `"code": null` about one minute later, and the command exits 3

### backends.md: The HTTP host follows no redirect itself
The HTTP host SHALL hand a 3xx back to the coroutine that asked, and SHALL decide a redirect a coroutine may follow as that coroutine proposes: a CalDAV discovery stops at a redirect, failing with its target; a JMAP session discovery follows one on the origin it asked, with the credential, and stops at another origin. The `.well-known/caldav` probe keeps its own rule ("CalDAV locates its home-set two ways" in config): its redirect target is taken as the context root over `https` alone.

#### Scenario: A discovery redirected to another host
- GIVEN a CalDAV server answering the principal PROPFIND 301 to another host
- WHEN `calendula calendar list` runs
- THEN it exits 1 naming the redirect, and no request carrying the credential reaches the other host

### backends.md: A credential stays on its server's origins
A credential SHALL go only to the origin the configuration names (the CalDAV `server` or `home`, or the `https` target its well-known probe named; the JMAP `server`; Google's and Graph's API origins) and, for JMAP, to the origins the session document of that server names (`apiUrl`, `downloadUrl`, `uploadUrl`), the host keeping one connection per origin. A link a server answers that names another origin SHALL be refused before anything is sent: a Graph `@odata.nextLink` or delta link through io-msgraph's page coroutines, a `request` URL through `request-origin`.

#### Scenario: A Graph page link off origin
- GIVEN Graph answering a listing with an `@odata.nextLink` on another host
- WHEN `calendula event list` follows the pages
- THEN the listing fails, and nothing is written to that host

#### Scenario: A JMAP session naming its API elsewhere
- GIVEN a JMAP session fetched from `jmap.server` whose `apiUrl` names another host over `https`
- WHEN `calendula calendar list` runs
- THEN `Calendar/get` goes to that host, on a connection of its own

## MODIFIED Requirements

### backends.md: (introduction)
Each backend is a `<Proto>Backend` adapter in the backend.rs of its own directory under src/, implementing the unified operations over calendula's own host for one io-* crate, a host implementing that crate's client trait (io-pimdir's client for pimdir), and converting its results into calendula's own shared types (`Calendar`, `CalendarDiff`, `CalendarItem`, `CalendarTimeRange`).

### backends.md: A CalDAV request survives a closed connection
Every CalDAV request calendula sends, a unified command's, a `caldav` command's (`report raw` included) and `account check`'s PROPFIND on a pinned home alike, SHALL go through io-webdav's client trait on calendula's HTTP host, by one of its methods or, for a request it has no method for, `WebdavClient::run`, never by hand over a socket. A connection the server closed while idle (`Connection: close`, a keep-alive timing out) SHALL be replaced by a fresh one before the next request is written. A request lost with a reused connection before any byte of its response came SHALL be sent again, once, on a fresh connection when its method is safe (`GET`, `PROPFIND`, `REPORT`); a request lost on the fresh connection it opened SHALL fail with its network error, whatever its method; a write (`PUT`, `DELETE`, `PROPPATCH`, `MKCALENDAR`) lost that way SHALL fail with the network error that lost it, written once, since its first attempt may have landed. A refusal such a request meets SHALL carry the code any CalDAV refusal carries ("A server's refusal carries its code").

#### Scenario: A listing lost with a kept connection
- GIVEN a CalDAV server answering a first PROPFIND on a connection it keeps, then closing that connection unanswered as the next PROPFIND arrives on it
- WHEN `calendula calendar list` runs
- THEN that PROPFIND is sent again on a fresh connection, and the listing succeeds

#### Scenario: A pinned home closing the check's only connection
- GIVEN the account `test` whose `caldav.home` pins a home-set on a server closing the check's first and only connection unanswered
- WHEN `calendula --json account check` runs
- THEN the PROPFIND is written once, since no earlier request kept that connection, the `caldav` row reads `"ok": false`, `"code": null`, and the command exits 3

#### Scenario: A write lost with its connection
- GIVEN a CalDAV server closing a kept-alive connection as a PROPPATCH or a PUT arrives on it
- WHEN `calendula calendar update cal -d Text` or `calendula event update` runs
- THEN the request is written once and the command exits 1 with the network error, uncoded

#### Scenario: A raw REPORT refused
- GIVEN a CalDAV server answering a REPORT 403 with no precondition
- WHEN `calendula --json caldav report raw cal query.xml` runs
- THEN it exits 1 coded `permission-denied`

### backends.md: CalDAV backend
(Its `update_calendar` paragraph only: the clause on sending again goes, "A CalDAV request survives a closed connection" stating the rule.)

`update_calendar` SHALL write only the properties the patch names, setting a given one and removing (`DAV:remove`) a cleared one, through io-webdav's calendar update (`CaldavCalendarPatch`): a property the server refuses, or answers nothing of (RFC 4918 §9.2.1), fails the update. A colour SHALL go first, in a PROPPATCH of its own, so a server keeping the rest of a PROPPATCH while it ignores a colour leaves the calendar as it was: the update fails ``Write the colour of calendar `<id>`, nothing else written``. A calendar no listed id addresses SHALL fail `calendar-not-found` before anything is written. `create_calendar` given a colour SHALL read the calendars back and log a warning naming the colour when the server kept none.

### backends.md: JMAP backend
(Its second paragraph, one name; the rest stands.)

`calendar list` SHALL read `Calendar/get`, and the calendar writes SHALL go through io-jmap's `Calendar/set` (`JmapClient::calendar_set`, on calendula's HTTP host), addressed to the calendar account, one object per call.

### packaging.md: One cargo feature per backend
(Its first paragraph; `jmap` joins the list, which omitted it.)

Each backend SHALL sit behind its own cargo feature (`caldav`, `jmap`, `gcal`, `msgraph`, `vdir`, `pimdir`), pulling its io-* crates through `dep:`. A network backend's feature SHALL turn on pimalaya-stream's `net`, and `vdir` its `fs`, so a build pays for the hosts its backends run on alone. A build with none SHALL compile: it serves `account list`, `completion`, `manual` and `json-schema`, and `account check` and the unified commands fail: with `backend-not-built` on an account carrying the block of a backend it leaves out, else no backend matching being configured.

### packaging.md: TLS providers are orthogonal
`rustls-ring` (the default), `rustls-aws` and `native-tls` SHALL each select a pimalaya-stream provider and forward to pimalaya-stream alone, the protocol crates declaring no TLS feature. `vendored` SHALL forward to pimalaya-stream and, weakly, to io-pimdir.

### config.md: A proxy is set per account and per backend
An account's `proxy` SHALL apply to every network backend of that account (CalDAV, JMAP, Google Calendar, Microsoft Graph) whose own block names no `proxy`, and a backend's own `proxy` SHALL win over it. With neither, the connection SHALL read the first variable set among `all_proxy`, `ALL_PROXY`, `https_proxy` and `HTTPS_PROXY`, an empty one counting as unset, honouring `no_proxy`; a first variable whose value is no proxy URL SHALL fail the connection, naming the variable and never its credentials, rather than fall through to the next variable or to a direct connection.

`proxy.url` SHALL take `socks5://`, `socks5h://` or `http://`. An `https://` URL SHALL be refused, in `proxy.url` and in the environment alike, saying that TLS to the proxy is not supported: taking it as plain HTTP would send credentials believed encrypted in clear. A port the URL names SHALL be the port reached. The user info of the URL SHALL be percent-decoded before it authenticates, and credentials that could never authenticate (a SOCKS5 username or password outside 1 to 255 bytes, a missing password included; an HTTP username holding a colon) SHALL fail. `proxy.username` and `proxy.password` SHALL override the URL's user info, the password being a secret like any credential; a password without a username SHALL be rejected.

#### Scenario: An https proxy
- GIVEN `proxy.url = "https://proxy.corp:3128"`
- WHEN `calendula --json account check` runs on an account with a network backend
- THEN that backend's row reads `"ok": false`, its error saying a proxy speaking plain HTTP is named `http://`, and nothing is connected

#### Scenario: A mistyped proxy variable
- GIVEN `all_proxy=htp://proxy.corp:3128` and an account naming no `proxy`
- WHEN a command connects
- THEN it fails naming `all_proxy`, and no direct connection is opened

### config.md: A backend names the ALPN it offers
(Its first paragraph; the rest stands.)

A backend whose protocol pins an HTTP version SHALL expose an `alpn` key, a list of identifiers offered during the TLS handshake, under rustls and native-tls alike. Unset offers the protocol default, an explicit empty list skips ALPN negotiation and a non-empty list replaces the default.

## REMOVED Requirements

(none)
