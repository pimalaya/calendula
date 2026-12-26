# CalDAV: both loopback servers, the unified verbs and the caldav
# commands, discovery from a server, a home and a bare origin, refusals.

F="$ORACLE/fixtures"

for a in sd rd; do
    run cd-$a-check -- -a $a account check
    run cd-$a-capability -- -a $a account capability
    run cd-$a-discover -- -a $a caldav discover
    run cd-$a-cal-list -- -a $a calendar list
    run cd-$a-cal-create -- -a $a calendar create Oracle -d "Made by the oracle" -C "#123456"
    cap CD_CAL '.id // .calendar.id // empty'
    run cd-$a-cal-create-dup -- -a $a calendar create Oracle
    run cd-$a-cal-update -- -a $a calendar update "$CD_CAL" -n "Oracle renamed" -d ""
    run cd-$a-cal-update-missing -- -a $a calendar update nope -n Nope
    run cd-$a-cal-list-2 -- -a $a calendar list
    run cd-$a-ev-add -- -a $a event add -k "$CD_CAL" "$F/event.ics"
    cap CD_EV '.id // .event.id // empty'
    run cd-$a-ev-add-recurring -- -a $a event add -k "$CD_CAL" "$F/vdir/personal/standup.ics"
    cap CD_REC '.id // .event.id // empty'
    run cd-$a-ev-add-dup -- -a $a event add -k "$CD_CAL" "$F/event.ics"
    run cd-$a-ev-list -- -a $a event list -k "$CD_CAL"
    run cd-$a-ev-list-page -- -a $a event list -k "$CD_CAL" -s 1 -p 2
    run cd-$a-ev-list-missing -- -a $a event list -k nope
    run cd-$a-ev-read -- -a $a event read -k "$CD_CAL" "$CD_EV"
    run cd-$a-ev-read-occurrence -- -a $a event read -k "$CD_CAL" "$CD_REC" -r 20261209T090000Z
    run cd-$a-ev-read-missing -- -a $a event read -k "$CD_CAL" nope
    run cd-$a-ev-update -- -a $a event update -k "$CD_CAL" "$CD_EV" "$F/event-updated.ics"
    run cd-$a-ev-update-missing -- -a $a event update -k "$CD_CAL" nope "$F/event-updated.ics"
    run cd-$a-propfind -- -a $a caldav propfind
    run cd-$a-propfind-cal -- -a $a caldav propfind "$CD_CAL"
    run cd-$a-propfind-missing -- -a $a caldav propfind nope
    run cd-$a-proppatch -- -a $a caldav proppatch "$CD_CAL" -n "Patched" -C "#abcdef"
    run cd-$a-mkcalendar -- -a $a caldav mkcalendar rawcal -n "Raw calendar"
    run cd-$a-mkcalendar-dup -- -a $a caldav mkcalendar rawcal -n "Raw calendar"
    run cd-$a-put -- -a $a caldav put rawcal rawitem "$F/raw.ics"
    run cd-$a-get -- -a $a caldav get rawcal rawitem
    run cd-$a-get-missing -- -a $a caldav get rawcal nope
    run cd-$a-report-query -- -a $a caldav report query rawcal
    run cd-$a-report-multiget -- -a $a caldav report multiget rawcal rawitem nope
    run cd-$a-report-sync -- -a $a caldav report sync rawcal
    run cd-$a-report-raw -- -a $a caldav report raw rawcal '<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav"><D:prop><D:getetag/></D:prop><C:filter><C:comp-filter name="VCALENDAR"/></C:filter></C:calendar-query>'
    run cd-$a-report-raw-bad -- -a $a caldav report raw rawcal '<nope'
    run cd-$a-delete -- -a $a caldav delete rawcal rawitem
    run cd-$a-delete-missing -- -a $a caldav delete rawcal rawitem
    run cd-$a-rmcol -- -a $a caldav rmcol rawcal
    run cd-$a-rmcol-missing -- -a $a caldav rmcol rawcal
    run cd-$a-ev-delete -- -a $a event delete -k "$CD_CAL" "$CD_EV"
    run cd-$a-ev-delete-missing -- -a $a event delete -k "$CD_CAL" "$CD_EV"
    run cd-$a-cal-delete -- -a $a calendar delete "$CD_CAL"
    run cd-$a-cal-delete-missing -- -a $a calendar delete "$CD_CAL"
done

run cd-home-list -- -a sdhome calendar list
run cd-home-discover -- -a sdhome caldav discover
run cd-bare-list -- -a sdbare calendar list
run cd-bare-discover -- -a sdbare caldav discover
run cd-bad-list -- -a sdbad calendar list
run cd-bad-check -- -a sdbad account check
