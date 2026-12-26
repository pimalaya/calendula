---
cairn: log
change: on-endpoints
landed: 2026-12-21
---

# Calendula on io-pim's endpoints

The unified commands run on io-pim's contract, over the binding each protocol library gives (io-pim-backends' `Backend`), and the raw commands on the same endpoints. Calendula holds no adapter of its own any more. What a user sees change with v1.0.0 is in cairn/changes/on-endpoints/delta.md. The change stays `active`: the git pins, the push and the live suites remain.

## What landed

- src/client.rs (`Client`: an account's endpoints and the one `App` they run on), src/session.rs (one unified client and one raw one, the account and its secrets kept until a command fails), src/config/pim.rs (a block of the account into its binding), src/shared/run.rs (one capability per operation), src/error/ (io-pim's errors and notes into calendula's codes and v1's words).
- src/shared/client.rs, the backend.rs of every protocol and src/jmap gone. A protocol's client.rs lends its raw commands the App and the session of the endpoint; its error.rs keeps what the raw commands say of a refusal.
- build.rs sets `bindings`, `raw` and `network`; io-time-std joins the catalogue with `msgraph`; blake3 and io-fs leave Cargo.toml, unused.
- The family is read by local path until the git pins, pimalaya-cli included for the new outputs of `account check` and `account capability`.
- Specs folded: backends, commands, config, packaging, projection, repl.

## Kept as in v1.0.0, against the first plan

- The window of a listing names no zone: v1.0.0 compares an event of a pimdir store without a local body to the UTC days of the bounds, `bound_day` never reading the stamp it is given (jiff asks an offset of `to_timestamp`, a literal `Z` gives none). East of UTC an all-day event of the day asked is so missed. Suspected bug, listed for the owner, not fixed here.
- `calendar update` naming nothing on pimdir says who writes calendars, uncoded, the capability check having nothing to refuse.

## Checks

`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` over the twelve feature sets of the `features` job, `cargo deny check`, cairn/verify.sh, and the lane's oracle against the binary of the tag: 3787 cases, each difference read and explained in its expected.txt. The live suites were compiled, not run.
