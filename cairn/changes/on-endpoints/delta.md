---
cairn: delta
change: on-endpoints
---

## MODIFIED Requirements

What a user of v1.0.0 sees change with the move, one line each. The requirements themselves are folded into the spec (backends, commands, config, packaging, projection, repl). The changelog marks the first two as breaking.

### Outputs

- `account capability` names `backends`, a list, in place of `backend` (S3).
- `account check` prints an event per backend, `backend-checked` under `--json`, `Checking <backend>…` on a terminal, before its result, whose text is a count followed by the failed backends (S3). The shape of the JSON result is unchanged; its backends come in the order `auto` tries them, `gcal` before `msgraph`, where they came the other way round.
- The capability details are cut to 50 characters at most: `account capability`, the `Backends:` footer of `--help` (the default build included: `event delete`, `calendar create`) and the refusals quoting them, a colour refused by Graph among them (C3).
- A build leaving backends out names the ones it carries alone, in `--help` and in `account capability` (R5).

### Sessions (REPL and MCP)

- The account is loaded once, a secret command runs once and each backend connects once per client (one for the unified commands, one for the raw ones) while the commands succeed, where every raw command did it all again.
- A failed command forgets the account, its secrets and the raw connections, so a corrected file is read again as in v1. A file changed or deleted while every command succeeds is not: a moved `default` no longer switches the account.
- A raw command runs on a kept connection and secret: a token rotated, or a connection lost during a write, fails that one command, as it already failed a unified one.
- A JMAP, Graph or Google command goes on, on a new connection, after the server closed the idle one, writes included, where it failed.
- A request lost on the new connection it opened is not sent again, a read included, where CalDAV sent it a second time: `account check` on a pinned `home` whose server drops its first connection fails that row.
- An account of two backends sharing one secret may run its command again after the first backend is refused, a refused secret being forgotten.

### Errors

- A refused connection reads `HTTP send failed: cannot connect`, then `Network request failed`, `connect <address>` and its cause (`Connection refused (os error 111)`) in `sources`, where it read `connect <address>` first: the address is one level of the chain.
- A JMAP call the server refuses `forbidden` is coded `permission-denied`, where its code was `null`.
- A vdir file that cannot be read says so in the words of io-vdir and io-fs, `Vdir filesystem request on <path> failed` then `Permission denied on path`.
- A pimdir account left ambiguous is refused when a command first reads the store, rather than when the store opens; the text and the code are v1's.
- A JMAP block with both a wrong `server` and a wrong proxy reports the proxy first.
- Three refusals come before anything connects, so they win over a network error: a colour cleared on Google (`calendar update --color ''`), guests to mail on an event another organizer holds (`event add --send-updates all` on Google), which v1 refused once connected, and a Graph window reaching past the year 9999, which v1 refused after listing the calendar.
- A window opening on `0000-01-01` east of UTC, its bound in year -1, lists on Graph, where v1 refused it (`Cannot read the day of`), and fails on JMAP by the refusal of the server rather than calendula's. CalDAV and Google are sent that bound with a four-digit year, and answer as before.
- A warning of a backend is logged under `calendula::error::note`, where it was under the module of its protocol (`calendula::jmap::backend` and the like): a `RUST_LOG` naming one of these no longer shows it.

The foundation changed the texts of the network, proxy, secret and timeout errors and refuses a username holding a colon and SOCKS5 credentials of a wrong length before connecting: see the changelog, Unreleased.
