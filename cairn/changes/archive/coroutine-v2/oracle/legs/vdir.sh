# vdir: the unified verbs, the vdir commands and their refusals over a
# scratch tree, then the tree itself.

F="$ORACLE/fixtures"

run vdir-account-list -- account list
run vdir-account-check -- account check
run vdir-account-capability -- account capability
run vdir-cal-list -- calendar list
run vdir-cal-create -- calendar create Friends -d "Close ones" -C "#123456"
cap VDIR_CAL '.id // .calendar.id // empty'
run vdir-cal-create-dup -- calendar create Friends
run vdir-cal-update -- calendar update "$VDIR_CAL" -n "Best friends" -d "" -C "#654321"
run vdir-cal-update-missing -- calendar update nope -n Nope
run vdir-cal-list-2 -- calendar list
run vdir-ev-list -- event list
run vdir-ev-list-page -- event list -k personal -s 1 -p 2
run vdir-ev-list-missing -- event list -k nope
run vdir-ev-read -- event read -k personal lunch
run vdir-ev-read-recurring -- event read -k personal standup
run vdir-ev-read-occurrence -- event read -k personal standup -r 20261209T090000Z
run vdir-ev-read-missing -- event read -k personal nobody
run vdir-ev-agenda -- event agenda -k personal dec 2026
run vdir-ev-add-file -- event add -k "$VDIR_CAL" "$F/event.ics"
cap VDIR_EV '.id // .event.id // empty'
run vdir-ev-add-broken -- event add -k "$VDIR_CAL" "$F/broken.ics"
run vdir-ev-add-dup -- event add -k "$VDIR_CAL" "$F/event.ics"
run_in vdir-ev-add-composer /dev/null event add -k "$VDIR_CAL" -i "$F/raw.ics"
run vdir-ev-add-composer-json -- event add -k "$VDIR_CAL" -i "$F/raw.ics"
run vdir-ev-update -- event update -k "$VDIR_CAL" "$VDIR_EV" "$F/event-updated.ics"
run vdir-ev-update-missing -- event update -k "$VDIR_CAL" nobody "$F/event-updated.ics"
run vdir-ev-read-updated -- event read -k "$VDIR_CAL" "$VDIR_EV"
run vdir-ev-delete -- event delete -k "$VDIR_CAL" "$VDIR_EV"
run vdir-ev-delete-missing -- event delete -k "$VDIR_CAL" "$VDIR_EV"
run vdir-coll-list -- vdir list
run vdir-coll-create -- vdir create scratch -n Scratch -C "#abcdef"
run vdir-coll-rename -- vdir rename scratch scratched
run vdir-item-add -- vdir item add scratched "$F/raw.ics"
run vdir-item-list -- vdir item list personal
run vdir-item-get -- vdir item get personal lunch
run vdir-item-get-missing -- vdir item get personal nobody
run vdir-item-update -- vdir item update personal lunch "$F/raw.ics"
run vdir-item-copy -- vdir item copy personal work standup
run vdir-item-move -- vdir item move personal work lunch
run vdir-item-delete -- vdir item delete work standup
run vdir-coll-delete -- vdir delete scratched
run vdir-coll-delete-missing -- vdir delete scratched
run vdir-cal-delete -- calendar delete "$VDIR_CAL"
run vdir-backend-refused -- -b jmap event list
chmod 000 "$WORK/vdir/work/review.ics"
run vdir-ev-list-unreadable -- event list -k work
run vdir-ev-read-unreadable -- event read -k work review
run vdir-item-get-unreadable -- vdir item get work review
chmod 644 "$WORK/vdir/work/review.ics"
chmod 000 "$WORK/vdir/work"
run vdir-cal-list-unreadable -- calendar list
run vdir-ev-list-unreadable-dir -- event list -k work
run vdir-item-list-unreadable-dir -- vdir item list work
chmod 755 "$WORK/vdir/work"
tree vdir-tree "$WORK/vdir"
