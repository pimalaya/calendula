# Google Calendar, offline: the responder answers www.googleapis.com with
# fixtures/routes/gcal.json, reached through `proxy.url` and trusted
# through `tls.cert`. Every request is logged for the comparison.

F="$ORACLE/fixtures"

run gc-check -- -a gc account check
run gc-capability -- -a gc account capability
run gc-cal-list -- -a gc calendar list
run gc-cal-create -- -a gc calendar create Friends -d "Close ones" -C "#123456"
run gc-cal-update -- -a gc calendar update G1 -n "Best friends"
run gc-cal-update-missing -- -a gc calendar update nope -n Nope
run gc-cal-delete -- -a gc calendar delete G1
run gc-ev-list -- -a gc event list -k G1
run gc-ev-list-page -- -a gc event list -k G1 -s 1 -p 2
run gc-ev-list-window -- -a gc event list -k G1 --from 2026-12-01 --to 2026-12-31
run gc-ev-list-default -- -a gc event list
run gc-ev-list-token -- -a gc event list -k G1 --page-token P2
run gc-ev-read -- -a gc event read -k G1 e1
run gc-ev-read-missing -- -a gc event read -k G1 nope
run gc-ev-add -- -a gc event add -k G1 "$F/event.ics"
run gc-ev-update -- -a gc event update -k G1 e1 "$F/event-updated.ics"
run gc-ev-delete -- -a gc event delete -k G1 e1
run gc-ev-agenda -- -a gc event agenda -k G1 dec 2026
run gc-calendars -- -a gc gcal calendars
run gc-acl-list -- -a gc gcal acl list -k G1
run gc-acl-create -- -a gc gcal acl create -k G1 --scope user --value ada@example.org --role reader
run gc-acl-update -- -a gc gcal acl update -k G1 user:ada@example.org --role writer
run gc-acl-delete -- -a gc gcal acl delete -k G1 user:ada@example.org
run gc-free-busy -- -a gc gcal free-busy -k G1 --from 2026-12-01 --to 2026-12-31
run gc-instances -- -a gc gcal events instances -k G1 e2 --from 2026-12-01 --to 2026-12-31
run gc-move -- -a gc gcal events move -k G1 e1 G2
run gc-quick-add -- -a gc gcal events quick-add -k G1 "Lunch with Ada tomorrow at noon"
run gc-colors -- -a gc gcal colors
run gc-settings -- -a gc gcal settings
run gc-request -- -a gc gcal request GET /users/me/calendarList
run gc-request-post -- -a gc gcal request POST /calendars '{"summary":"Posted"}'
run gc-request-off -- -a gc gcal request GET https://evil.example.org/calendar/v3/users/me/calendarList
