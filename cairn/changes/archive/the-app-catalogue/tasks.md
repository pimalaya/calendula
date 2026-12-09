---
cairn: tasks
change: the-app-catalogue
---

# Tasks

- [x] Baseline on the unported tree (2026-12-09, `--all-features`): 585 passed, 20 ignored (466 unit, 119 under tests/).
- [x] Manifest: pimalaya-stream and io-proxy out, io-free and io-free-hosts in, git pins moved; local builds through `--config 'patch.crates-io.<name>.path=...'`, never committed.
- [x] src/app.rs, src/app/local.rs, src/app/remote.rs, src/app/net.rs; src/http.rs, src/net.rs and src/vdir/host.rs removed.
- [x] Configuration through `toml::load`, the `tls` and `proxy` tables from pimalaya-config, the expansion tests through the loader.
- [x] vdir, CalDAV, JMAP, Google Calendar, Microsoft Graph on their extension traits; `account check`; the composer on `argv`.
- [x] tests/google.rs and tests/microsoft.rs mint their tokens through `Oauth20Run` on a catalogue of their own.
- [x] Checks: fmt, clippy `-D warnings` and tests on the 12 sets of the `features` job and `--all-features`.
- [x] Docs: CONTRIBUTING, CHANGELOG, the src/main.rs header; spec folded (packaging, config, backends), log written.
