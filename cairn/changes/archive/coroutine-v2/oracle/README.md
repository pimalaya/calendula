---
cairn: change
id: coroutine-v2
part: oracle
---

# The oracle of coroutine-v2

Two calendula binaries run the same command list on fresh state, and what they print and send is compared: the released one and the migrated one, case by case (exit status, `--json` output, `code`), plus every request the Google and Graph backends send. A difference is either one of the expected differences below or a defect. It is cardamum's oracle (cardamum cairn/changes/archive/coroutine-v2/oracle), its twin.

## Running it

Build the tools once, then start the servers, run each binary, normalize both runs and compare:

```sh
nix develop /path/to/calendula --command cargo build --manifest-path oracle/tools/Cargo.toml
export ORACLE_STATE=/some/dir ORACLE_TOOLS=/path/to/tools/target/debug
oracle/servers.sh up
oracle/run.sh old-binary runs/old
oracle/run.sh new-binary runs/new
oracle/normalize.sh runs/old
oracle/normalize.sh runs/new
oracle/compare.sh runs/old runs/new
oracle/servers.sh down
```

`run.sh BINARY OUTDIR LEG...` runs the named legs alone. Ports default to 18680 (Stalwart), 18681 (Radicale), 18682 (responder) and 18683 (silent server), each movable through `ORACLE_*_PORT`; the containers are named after `ORACLE_PREFIX` (`wave4-calendula` by default). Docker, jq and curl are needed.

## What it holds

- servers.sh: a Stalwart 0.16 (JMAP, CalDAV) and a Radicale (CalDAV) on loopback, and a fresh user on both per run.
- run.sh: the runner. Each run gets its own user, vdir tree (copied from fixtures/vdir), pimdir store (made by tools' `seed-pimdir`), responder and silent server; the proxy variables of the caller are cleared.
- config.toml: the accounts every leg uses, filled in by run.sh.
- legs/: the command lists, 276 cases. vdir (the unified verbs, the vdir commands and the tree after them), pimdir (a store read and queued into), jmap and caldav (both servers, refusals, a wrong password, a refused redirect), msgraph and gcal (through the responder), proxy (the proxy variables and keys), session (a piped REPL and an MCP exchange), deadline (a server that accepts and never writes, over TLS and over plain HTTP; a minute or more each).
- tools/: `responder`, a loopback HTTP `CONNECT` proxy that terminates TLS with a CA of its own and answers fixtures/routes (Google and Graph live on fixed origins no key moves; the accounts reach it through `proxy.url` and trust it through `tls.cert`), logging each request; `seed-pimdir`; `silent`.
- normalize.sh and normalize.jq: what a run or a server assigns is hidden (the run's paths and user, UUIDs, long hex digests, timestamps, an iCalendar DTSTAMP the binary stamps, the order of calendars a server names with UUIDs), nothing else.
- compare.sh: `diff -ru` of two normalized runs.

## Checks of the oracle itself

- Old against old, on 2026-12-07: the released binary run twice (runs m1 and m2) gives an empty diff over the 276 cases and the request log.
- cd-home-list lists the server's `default` calendar and one it named with a random UUID, sorted by id, so which comes first changes from run to run: normalize.jq sorts a calendar list as soon as one id is a UUID (it sorted only from two before), and m1 against m2 is still empty.

## Expected differences

Each row of the proposal's table of inherited differences, and what the full run of 2026-12-07 (master b5aeb15 against the migrated binary, default features) showed for it. 15 of the 277 normalized files differ, each one below; the 262 others are identical, the Google and Graph legs and their request log included.

| Row | Difference | Cases, as measured |
|---|---|---|
| 1 | An `https://` proxy URL is refused | px-https-scheme: exit 0 becomes 1, `invalid https_proxy` in `sources`; px-key-https: still exit 1, its text the refusal where it was the refused connection to the proxy |
| 2 | The first proxy variable set is the only one read, an invalid one fails | px-invalid-first, px-noscheme-first: exit 0 becomes 1, `invalid all_proxy` in `sources`; the request log loses the three `GET /v1.0/me` rows 1.0.0 sent through the next variable or the `https` proxy |
| 3 | Proxy credentials are percent-decoded, refused when they could never authenticate | px-socks-nopass: still exit 1, refused at parse (`SOCKS5 password empty`) where 1.0.0 failed connecting |
| 4 | `http://proxy:80` reaches port 80 | none: no case names port 80 |
| 5 | A write lost with a reused connection fails, written once | none: no server here drops a kept connection; unit tests cover it (`a_clear_lost_with_its_connection_is_not_sent_again`) |
| 6 | A request lost on the fresh connection it opened is not sent again | none: no server here drops a first connection; written in delta.md (`account check` on a pinned home exits 3) |
| 7 | JMAP follows the session's origins | none: the loopback Stalwart names its own origin |
| 8 | Connect, TLS handshake and write bounded at one minute | dl-tls, dl-plain: both binaries give up after a minute, same exit and `code`; only the text differs (row 11) |
| 9 | ALPN offered under native-tls | none: the oracle builds rustls |
| 10 | vdir writes flushed, staged on random names | none visible: the vdir tree after the leg is identical |
| 11 | Error text one level per message | the five vdir unreadable cases (`Permission denied on path` under `Vdir filesystem request on <path> failed`, or as a listing error's source), cd-bare-list and cd-bare-discover (`WebDAV server returned unexpected redirect to <url>` for `WebDAV server redirected to <url> during a non-redirectable operation`), and the texts of row 8; same exit and `code` everywhere |
| 12 | Google, Graph and a CalDAV `home` connect at their first request | none visible |
| 13 | Request bodies not traced, URLs logged redacted | none: the oracle runs with `RUST_LOG=off` |
| 14 | MSRV 1.92 | none |
