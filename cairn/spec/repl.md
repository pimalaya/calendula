---
cairn: spec
capability: repl
status: current
---

# REPL

`calendula repl` keeps one process alive for one account and runs the CLI's own commands over its stdin, so each backend connects once for the unified commands and once for the raw ones rather than once per command. Every command, one-shot or not, runs over a session (src/session.rs). The loop is pimalaya-cli's shared REPL (pimalaya-cli cairn/spec/repl.md), calendula adding `--backend` to the flags a session fixes and its own refusals.

### Requirement: A session runs the CLI over one account
`calendula repl` SHALL start a session bound to one account, its configuration and one `--backend`, and run pimalaya-cli's shared REPL loop over it: read one command per stdin line, split as a shell splits it, a blank line or a line whose first word starts a `#` comment skipped, parse it with the one-shot grammar plus `--json`, subcommand names inferred from a unique prefix, and run it, until `quit`, `exit` or EOF. A line whose quote is not closed, a line that is not UTF-8, a parse error or a command error SHALL be printed, on stdout as the failure object when piped, a parse error's coded `usage-invalid`, and the loop SHALL continue. A missing configuration or account SHALL fail the session before its first line.

### Requirement: A session connects once
Every command SHALL run over a session holding the account, its secrets and two clients, the unified commands' and the raw ones', each built the first time a command needs it and kept for the commands after it. A command that fails SHALL forget them as "A session keeps its connections and drops them on a failure" (backends) says, so the next command loads and connects again; the failed command SHALL NOT be retried. A one-shot run SHALL use a fresh session for its single command.

### Requirement: A session refuses what cannot finish inside it
Inside a session, `repl` and `mcp` SHALL be refused by pimalaya-cli's loop before calendula runs anything, with `Cannot start a session inside a session`, coded `usage-invalid`, and the composer (`-i`, with or without `--composer`, on `event build`, `event add` and `event update`) SHALL be refused by name, its editor needing the terminal the session reads its commands from. The session SHALL go on after each.

### Requirement: A session never reads command input from stdin
A command run inside the session that would read its input from stdin (an iCalendar source given as `-`) SHALL be refused with the code `stdin-taken`, its input given as text instead.

#### Scenario: An event given as stdin
- GIVEN a piped session started with `--json`
- WHEN the line `event add -` is followed by `event list`
- THEN the first answers the failure object with `code` `stdin-taken` and the second lists the calendar, the event not created

### Requirement: A piped session answers once per line
When stdin is not a terminal, every line SHALL produce one flushed answer on stdout: the result, or the failure object (`calendula-error` under `--json`). Nothing SHALL be added after a result, every text output ending with its own newline. When stdin is a terminal, the prompt `calendula> ` SHALL render on stderr, a line clap cannot parse SHALL print clap's rendering on stderr, and a failed command SHALL print the failure object on stdout.

### Requirement: A line switches itself to JSON
A line carrying `--json` SHALL print its answer as JSON, the lines after it keeping the session's format. `--json` given to `repl` SHALL make every line JSON.

#### Scenario: One JSON line in a text session
- GIVEN a text session
- WHEN the lines `event list --json` and `calendar list` are read
- THEN the first prints one JSON value and the second the text list

### Requirement: Session flags are refused by name
A line clap cannot parse that sets a flag the session fixes when it starts, `-a`, `--account`, `-c`, `--config`, `--log-level`, `--log`, `--log-file`, `-b` or `--backend`, SHALL fail with ``Cannot set `<flag>` inside a session, start a new session with it instead`` in place of clap's error, the flag recognised alone, as `--<long>=<value>` or as a short flag with its value attached, before any `--`.

### Requirement: A version line prints the version
A `-V` or `--version` line SHALL print the version the command line prints, `-V` the short one and `--version` the long one, the `Command` enum carrying `#[command(version, long_version = long_version!())]` for pimalaya-cli's loop to read; the session SHALL go on after it.

#### Scenario: The version in a text session
- GIVEN a text session
- WHEN the lines `-V` and `--version` are read
- THEN stdout holds `calendula <version>`, then `calendula v<version> <features>` and the build lines

### Requirement: Help keeps JSON lines whole
A line asking for help SHALL print clap's text on stdout in a text session, and on stderr when the session's `--json` or a `--json` word of the line before any `--` is set, so stdout keeps one JSON value per line. Its usage line SHALL name the binary before the command, as `Usage: calendula event list [OPTIONS]`.
