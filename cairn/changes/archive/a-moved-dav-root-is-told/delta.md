---
cairn: delta
change: a-moved-dav-root-is-told
---

# Delta

## ADDED Requirements

None.

## MODIFIED Requirements

In cairn/spec/config.md:

### Requirement: CalDAV locates its home-set two ways
The `caldav` block SHALL offer exactly two mutually exclusive routes, `server` and `home`, and calendula SHALL resolve no domain through DNS SRV records.

`server` names the context root the principal and home-set walk starts from, taking a full URL, a bare domain or `domain:port`, and is parsed when it is used rather than when it is read. A value naming no scheme (no `://`) SHALL be read as `https://` followed by it; a value naming one SHALL be read as written and refused when it does not parse or its scheme is not `http` nor `https`, never prefixed. A `server` naming an `https` origin (no path) SHALL be probed at `.well-known/caldav` (RFC 6764 §5), as cardamum probes `.well-known/carddav`, and the walk SHALL start from the redirect target when the server answers one over `https`; a redirect to another scheme SHALL be ignored with a warning, the credential going where the target points, and a failed probe SHALL leave the origin as it is; an `https` target leaving the origin of `server` (another host or port) SHALL be followed with a warning naming both origins and nothing else of either URL, since the credential follows the base URL there. `home` pins the home-set outright.

A block carrying neither SHALL be rejected by name, and one carrying both SHALL be refused before anything connects, `account check` included.

A `caldav.discover` key, the RFC 6764 route an earlier calendula offered, SHALL fail the load as an unknown field.

#### Scenario: A discover route left in a configuration
- GIVEN a configuration written for 0.2 with `caldav.discover = "fastmail.com"`
- WHEN any calendula command loads it
- THEN it fails before reaching a backend, naming the unknown field `discover`

#### Scenario: A probe moving the DAV root to another origin
- GIVEN `caldav.server = "https://example.org"` whose `.well-known/caldav` answers 301 to `https://dav.other.example/dav/`
- WHEN any CalDAV command opens the account
- THEN the walk goes on at `https://dav.other.example/dav/` as before, and a warning names `https://example.org` and `https://dav.other.example`, with no path or userinfo

## REMOVED Requirements

None.
