# Microsoft Graph, offline: the responder answers graph.microsoft.com
# with fixtures/routes/msgraph.json, reached through `proxy.url` and
# trusted through `tls.cert`. Every request is logged for the comparison.

F="$ORACLE/fixtures"

run mg-check -- -a mg account check
run mg-capability -- -a mg account capability
run mg-cal-list -- -a mg calendar list
run mg-cal-create -- -a mg calendar create Friends -C "#123456"
run mg-cal-update -- -a mg calendar update K1 -n "Best friends"
run mg-cal-update-missing -- -a mg calendar update nope -n Nope
run mg-cal-delete -- -a mg calendar delete K1
run mg-ev-list -- -a mg event list -k K1
run mg-ev-list-page -- -a mg event list -k K1 -s 1 -p 2
run mg-ev-list-window -- -a mg event list -k K1 --from 2026-12-01 --to 2026-12-31
run mg-ev-list-default -- -a mg event list
run mg-ev-list-token -- -a mg event list -k K1 --page-token 'https://graph.microsoft.com/v1.0/me/calendars/K1/events?$skiptoken=S2'
run mg-ev-list-token-off -- -a mg event list -k K1 --page-token 'https://evil.example.org/v1.0/me/calendars/K1/events?$skiptoken=S2'
run mg-ev-read -- -a mg event read -k K1 E1
run mg-ev-read-missing -- -a mg event read -k K1 nope
run mg-ev-add -- -a mg event add -k K1 "$F/event.ics"
run mg-ev-update -- -a mg event update -k K1 E1 "$F/event-updated.ics"
run mg-ev-delete -- -a mg event delete -k K1 E1
run mg-ev-agenda -- -a mg event agenda -k K1 dec 2026
run mg-c-list -- -a mg msgraph calendars list
run mg-c-get -- -a mg msgraph calendars get K1
run mg-c-get-missing -- -a mg msgraph calendars get nope
run mg-c-create -- -a mg msgraph calendars create Raw
run mg-c-rename -- -a mg msgraph calendars rename K1 Renamed
run mg-c-delete -- -a mg msgraph calendars delete K1
run mg-e-list -- -a mg msgraph events list -k K1
run mg-e-list-default -- -a mg msgraph events list --top 2 --select subject,start
run mg-e-list-filter -- -a mg msgraph events list --filter "startswith(subject,'L')"
run mg-e-get -- -a mg msgraph events get E1
run mg-e-get-missing -- -a mg msgraph events get nope
run mg-e-create -- -a mg msgraph events create -k K1 '{"subject":"Raw event","start":{"dateTime":"2026-12-11T10:00:00","timeZone":"UTC"},"end":{"dateTime":"2026-12-11T11:00:00","timeZone":"UTC"}}'
run mg-e-create-bad -- -a mg msgraph events create '{"subject":'
run mg-e-update -- -a mg msgraph events update E1 '{"subject":"Renamed"}'
run mg-e-delete -- -a mg msgraph events delete E1
run mg-e-delta -- -a mg msgraph events delta -k K1 --from 2026-12-01 --to 2026-12-31
run mg-e-delta-link -- -a mg msgraph events delta --delta-link 'https://graph.microsoft.com/v1.0/me/calendars/K1/calendarView/delta?$deltatoken=D2'
run mg-e-delta-link-off -- -a mg msgraph events delta --delta-link 'https://evil.example.org/v1.0/me/calendarView/delta?$deltatoken=D2'
run mg-profile -- -a mg msgraph profile get
run mg-request -- -a mg msgraph request GET /me/calendars
run mg-request-post -- -a mg msgraph request POST /me/calendars '{"name":"Posted"}'
run mg-request-off -- -a mg msgraph request GET https://evil.example.org/v1.0/me
