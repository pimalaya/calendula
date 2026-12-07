# Sessions: a piped REPL and an MCP exchange, over vdir and over JMAP,
# where one connection serves several commands.

F="$ORACLE/fixtures"

printf '%s\n' \
    'calendar list' \
    'event list -k personal' \
    'event read -k personal lunch' \
    'event read -k personal nobody' \
    '--json event list -k work' \
    "event add -k work $F/raw.ics" \
    'event list -k work' \
    'repl' \
    'event add -i -k personal' \
    > "$WORK/repl-vdir.txt"
run_in session-repl-vdir "$WORK/repl-vdir.txt" -a v repl

printf '%s\n' \
    'calendar list' \
    'event list -k b' \
    "event add -k b $F/raw.ics" \
    'event list -k b' \
    'event list -k nope' \
    'calendar list' \
    > "$WORK/repl-jmap.txt"
run_in session-repl-jmap "$WORK/repl-jmap.txt" --json -a sj repl

mcp_init='{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"oracle","version":"0"}}}'
mcp_ready='{"jsonrpc":"2.0","method":"notifications/initialized"}'
mcp_call() {
    printf '{"jsonrpc":"2.0","id":%s,"method":"tools/call","params":{"name":"%s","arguments":%s}}\n' "$1" "$2" "$3"
}
{
    echo "$mcp_init"
    echo "$mcp_ready"
    echo '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'
    mcp_call 2 calendar_list '{}'
    mcp_call 3 event_list '{"calendar":"personal"}'
    mcp_call 4 event_read '{"calendar":"personal","id":"lunch"}'
    mcp_call 5 event_read '{"calendar":"personal","id":"nobody"}'
} > "$WORK/mcp-vdir.jsonl"
run_in session-mcp-vdir "$WORK/mcp-vdir.jsonl" -a v mcp

{
    echo "$mcp_init"
    echo "$mcp_ready"
    mcp_call 1 calendar_list '{}'
    mcp_call 2 event_list '{"calendar":"b"}'
    mcp_call 3 event_list '{"calendar":"nope"}'
} > "$WORK/mcp-jmap.jsonl"
run_in session-mcp-jmap "$WORK/mcp-jmap.jsonl" -a sj mcp
