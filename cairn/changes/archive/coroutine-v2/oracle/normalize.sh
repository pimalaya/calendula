#!/usr/bin/env bash
# Normalizes a run's outputs into OUTDIR/norm, one file per case, its exit
# status first: the run's own paths and user are replaced, then each line
# goes through normalize.jq. The responder's request log becomes
# norm/_requests, a trailing bare `?` dropped from each target.
#
#   normalize.sh OUTDIR

set -eu

ORACLE="$(cd "$(dirname "$0")" && pwd)"
OUT="$(realpath "$1")"
user=$(sed -n 's/^jmap.auth.basic.username = "\(o[0-9]*\)@pimalaya.org"$/\1/p' "$OUT/work/config.toml" | head -1)
rm -rf "$OUT/norm"
mkdir -p "$OUT/norm"

for file in "$OUT"/out/*.out; do
    name=$(basename "$file" .out)
    {
        printf 'exit %s\n' "$(cat "$OUT/out/$name.code")"
        sed -e "s|$OUT/work|@WORK@|g" -e "s|$user|@USER@|g" "$file" |
            jq -R -r -f "$ORACLE/normalize.jq"
    } > "$OUT/norm/$name"
done

if [ -f "$OUT/requests.jsonl" ]; then
    jq -c '.target |= sub("\\?$"; "")' "$OUT/requests.jsonl" |
        jq -R -r -f "$ORACLE/normalize.jq" > "$OUT/norm/_requests"
fi
