# Hides in one line of output only what a run or a server assigns: UUIDs,
# long hex digests, timestamps, an iCalendar DTSTAMP, a server's numeric
# entity tags, a JMAP account id, and the order of a listing whose members
# have random names: a report's members, a vdir collection's items,
# calendars the server named.

def mask:
  gsub("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"; "UUID")
  | gsub("[0-9a-f]{32,}"; "HEX")
  | gsub("[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\\.[0-9]+)?Z"; "TIME")
  | gsub("DTSTAMP:[0-9]{8}T[0-9]{6}Z"; "DTSTAMP:TIME");

def norm:
  walk(
    if type == "string" then mask
    elif type == "object" then
      (if (.etag | type) == "string" and (.etag | test("^\"?[0-9]+\"?$")) then .etag = "ETAG" else . end)
      | (if has("currentUserPrincipalId") then .currentUserPrincipalId = "ACCOUNT" else . end)
      | (if has("accounts") and has("primaryAccounts") then
           .accounts |= with_entries(.key = "ACCOUNT")
           | .primaryAccounts |= map_values("ACCOUNT")
         else . end)
      | (if (.changed | type) == "array" then .changed |= sort_by(tostring) else . end)
      | (if (.responses | type) == "array" then .responses |= sort_by(tostring) else . end)
      | (if (.items | type) == "array" and (.items | all(type == "object" and has("kind"))) then .items |= sort_by(tostring) else . end)
      | (if (.calendars | type) == "array" and ([.calendars[] | objects | select(.id == "UUID")] | length) > 0 then .calendars |= sort_by(tostring) else . end)
    else . end);

. as $line | try (fromjson | norm | tojson) catch ($line | mask)
