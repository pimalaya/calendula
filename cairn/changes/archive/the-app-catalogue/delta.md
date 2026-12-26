---
cairn: delta
change: the-app-catalogue
---

# Delta

## ADDED Requirements

### packaging.md: calendula runs on io-free catalogues
Replaces "calendula is an io-free host": every coroutine on an `app!` catalogue of io-free-hosts' modules, the local one for the configuration, the secrets and vdir, a remote one per network backend client projected from its `tls` and `proxy` tables, the libraries' extension traits called on it; no hand-written pump, no proxy or TLS glue.

### config.md: a CalDAV Basic username holding a colon is refused
Under "A CalDAV server may ask for no credentials".

## MODIFIED Requirements

### packaging.md: One cargo feature per backend
A network backend turns on io-free-hosts' `net` and pimalaya-config's `net`; the local catalogue's modules are in every build.

### packaging.md: TLS providers are orthogonal
The providers and `vendored` forward to io-free-hosts alone.

### config.md: A proxy is set per account and per backend
The environment is read in io-free-hosts' order: `https_proxy`, `HTTPS_PROXY`, `all_proxy`, `ALL_PROXY` for an HTTPS target, `all_proxy` and `ALL_PROXY` for any other, `no_proxy` and `NO_PROXY` honoured, a loopback target direct.

### config.md: Paths are shell-expanded
By the loader, the field marked by pimalaya-config's `shell::expanded`; the Basic usernames too.

### backends.md: A CalDAV request survives a closed connection
Through `WebdavRun` or `WebdavSession::run` inside `app.run`.

### backends.md: The HTTP host follows no redirect itself
Renamed "No redirect is followed behind a coroutine": io-http's layer hands a 3xx back, a session's `redirect_decide` taking what the coroutine proposed.

## REMOVED Requirements

### packaging.md: calendula is an io-free host
Replaced by "calendula runs on io-free catalogues".
