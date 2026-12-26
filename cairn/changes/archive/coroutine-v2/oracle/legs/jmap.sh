# JMAP: a fresh user on the loopback Stalwart, the unified verbs, the
# `jmap` scheme, the session URL, a wrong password.

F="$ORACLE/fixtures"

run jmap-check -- -a sj account check
run jmap-capability -- -a sj account capability
run jmap-cal-list -- -a sj calendar list
run jmap-cal-create -- -a sj calendar create Friends -d "Close ones" -C "#123456"
cap JMAP_CAL '.id // .calendar.id // empty'
run jmap-cal-update -- -a sj calendar update "$JMAP_CAL" -n "Best friends"
run jmap-cal-update-missing -- -a sj calendar update nope -n Nope
run jmap-cal-list-2 -- -a sj calendar list
run jmap-ev-add -- -a sj event add -k "$JMAP_CAL" "$F/event.ics"
cap JMAP_EV '.id // .event.id // empty'
run jmap-ev-add-raw -- -a sj event add -k "$JMAP_CAL" "$F/raw.ics"
cap JMAP_RAW '.id // .event.id // empty'
run jmap-ev-add-recurring -- -a sj event add -k "$JMAP_CAL" "$F/vdir/personal/standup.ics"
cap JMAP_REC '.id // .event.id // empty'
run jmap-ev-add-broken -- -a sj event add -k "$JMAP_CAL" "$F/broken.ics"
run jmap-ev-list -- -a sj event list -k "$JMAP_CAL"
run jmap-ev-list-page -- -a sj event list -k "$JMAP_CAL" -s 1 -p 2
run jmap-ev-list-missing -- -a sj event list -k nope
run jmap-ev-read -- -a sj event read -k "$JMAP_CAL" "$JMAP_EV"
run jmap-ev-read-occurrence -- -a sj event read -k "$JMAP_CAL" "$JMAP_REC" -r 20261209T090000Z
run jmap-ev-read-missing -- -a sj event read -k "$JMAP_CAL" nope
run jmap-ev-update -- -a sj event update -k "$JMAP_CAL" "$JMAP_EV" "$F/event-updated.ics"
run jmap-ev-update-missing -- -a sj event update -k "$JMAP_CAL" nope "$F/event-updated.ics"
run jmap-ev-read-updated -- -a sj event read -k "$JMAP_CAL" "$JMAP_EV"
run jmap-ev-delete -- -a sj event delete -k "$JMAP_CAL" "$JMAP_RAW"
run jmap-ev-delete-missing -- -a sj event delete -k "$JMAP_CAL" "$JMAP_RAW"
run jmap-ev-agenda -- -a sj event agenda -k "$JMAP_CAL" dec 2026
run jmap-cal-delete -- -a sj calendar delete "$JMAP_CAL"
run jmap-cal-delete-missing -- -a sj calendar delete "$JMAP_CAL"
run jmap-scheme-list -- -a sjs calendar list
run jmap-session-url-list -- -a sjsession calendar list
run jmap-bad-password -- -a sjbad calendar list
run jmap-bad-password-check -- -a sjbad account check
