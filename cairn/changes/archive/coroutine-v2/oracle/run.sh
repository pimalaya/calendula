#!/usr/bin/env bash
# Runs the oracle's command list with one binary, on fresh state.
#
#   run.sh BINARY OUTDIR [LEG...]
#
# Every leg of legs/ runs unless some are named. Each case writes
# OUTDIR/out/NAME.out (stdout), NAME.err (stderr) and NAME.code (exit
# status); the responder's request log is OUTDIR/requests.jsonl. The
# servers of servers.sh must be up, with ORACLE_STATE set as for them.
#
# State is never shared between two runs: a fresh Stalwart and Radicale
# user, a fresh vdir tree and a fresh pimdir store per run.

set -eu

ORACLE="$(cd "$(dirname "$0")" && pwd)"
BIN="$(realpath "$1")"
OUT="$(realpath -m "$2")"
shift 2
LEGS=("$@")
if [ ${#LEGS[@]} -eq 0 ]; then
    LEGS=(vdir pimdir jmap caldav msgraph gcal proxy session deadline)
fi

: "${ORACLE_STATE:?ORACLE_STATE names the directory of the servers}"
: "${ORACLE_TOOLS:?ORACLE_TOOLS names the directory holding responder, seed-pimdir and silent}"
STALWART="http://127.0.0.1:${ORACLE_STALWART_PORT:-18680}"
RADICALE="http://127.0.0.1:${ORACLE_RADICALE_PORT:-18681}"
RESPONDER_PORT="${ORACLE_RESPONDER_PORT:-18682}"
SILENT_PORT="${ORACLE_SILENT_PORT:-18683}"
PASS="${ORACLE_PASS:-P!malaya-oracle-2026}"
TIMEOUT="${ORACLE_TIMEOUT:-90}"

rm -rf "$OUT"
mkdir -p "$OUT/out" "$OUT/work"
WORK="$OUT/work"
USER_NAME="o$(date +%s%N | tail -c 10)"
"$ORACLE/servers.sh" user "$USER_NAME"

unset all_proxy ALL_PROXY https_proxy HTTPS_PROXY http_proxy HTTP_PROXY no_proxy NO_PROXY
export HOME="$WORK" XDG_CONFIG_HOME="$WORK"
unset XDG_CONFIG_DIRS
export RUST_LOG=off TZ=UTC

CONFIG="$WORK/config.toml"
sed -e "s|@WORK@|$WORK|g" \
    -e "s|@USER@|$USER_NAME|g" \
    -e "s|@PASS@|$PASS|g" \
    -e "s|@STALWART@|$STALWART|g" \
    -e "s|@STALWART_HOSTPORT@|${STALWART#http://}|g" \
    -e "s|@RADICALE@|$RADICALE|g" \
    -e "s|@RESPONDER@|http://127.0.0.1:$RESPONDER_PORT|g" \
    -e "s|@RESPONDER_PORT@|$RESPONDER_PORT|g" \
    -e "s|@SILENT@|127.0.0.1:$SILENT_PORT|g" \
    "$ORACLE/config.toml" > "$CONFIG"

mkdir -p "$WORK/vdir"
cp -r "$ORACLE/fixtures/vdir/." "$WORK/vdir/"
"$ORACLE_TOOLS/seed-pimdir" "$WORK/pimdir" cal other
chmod 700 "$WORK/pimdir"

cat "$ORACLE"/fixtures/routes/*.json | jq -s 'add' > "$WORK/routes.json"
"$ORACLE_TOOLS/responder" "127.0.0.1:$RESPONDER_PORT" "$WORK/ca.pem" \
    "$WORK/routes.json" "$OUT/requests.jsonl" > "$OUT/responder.log" 2>&1 &
RESPONDER=$!
"$ORACLE_TOOLS/silent" "127.0.0.1:$SILENT_PORT" > /dev/null 2>&1 &
SILENT=$!
trap 'kill $RESPONDER $SILENT 2>/dev/null || true' EXIT
for _ in $(seq 1 50); do
    [ -s "$WORK/ca.pem" ] && break
    sleep 0.1
done

LAST=""

# Runs one case: run NAME [ENV=VALUE...] -- ARGS..., stdin closed.
run() {
    name="$1"
    shift
    envs=()
    while [ "$1" != "--" ]; do
        envs+=("$1")
        shift
    done
    shift
    set +e
    env "${envs[@]}" timeout "$TIMEOUT" "$BIN" -c "$CONFIG" --json "$@" \
        < /dev/null > "$OUT/out/$name.out" 2> "$OUT/out/$name.err"
    echo $? > "$OUT/out/$name.code"
    set -e
    LAST="$OUT/out/$name.out"
}

# Runs one case with FILE as stdin: run_in NAME FILE ARGS...
run_in() {
    name="$1"
    file="$2"
    shift 2
    set +e
    timeout "$TIMEOUT" "$BIN" -c "$CONFIG" "$@" \
        < "$file" > "$OUT/out/$name.out" 2> "$OUT/out/$name.err"
    echo $? > "$OUT/out/$name.code"
    set -e
    LAST="$OUT/out/$name.out"
}

# Reads a value off the last case's output: cap VAR JQ.
cap() {
    value=$(jq -r "$2" "$LAST" 2>/dev/null || true)
    printf -v "$1" '%s' "$value"
}

# Records a directory's files and contents as a case: tree NAME DIR.
#
# A UUID in a file name is masked, and the files are sorted on what is
# left of them, so a name the binary drew at random sorts the same in
# every run.
tree() {
    uuid='[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}'
    (cd "$2" && find . -type f | while read -r file; do
        printf '== %s\n' "$file" | sed -E "s/$uuid/UUID/g"
        tr -d '\r' < "$file"
        printf '\n'
    done) | awk 'BEGIN { RS = "== "; ORS = "" } NR > 1 { print "== " $0 "\001\n" }' |
        tr '\n' '\002' | tr '\001' '\n' | sed 's/^\x02//' | sort |
        tr '\002' '\n' > "$OUT/out/$1.out"
    echo 0 > "$OUT/out/$1.code"
}

for leg in "${LEGS[@]}"; do
    # shellcheck source=/dev/null
    . "$ORACLE/legs/$leg.sh"
done

echo "oracle: $(ls "$OUT/out" | grep -c '\.code$') cases in $OUT"
