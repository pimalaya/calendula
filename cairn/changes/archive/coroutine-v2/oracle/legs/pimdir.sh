# pimdir: a seeded store read and queued into, then the queue drained as
# the owning source would, and read again. The store is io-pimdir 1.x on
# both sides, so this leg guards the code around it.

F="$ORACLE/fixtures"

run pd-check -- -a p account check
run pd-capability -- -a p account capability
run pd-status -- -a p pimdir status
run pd-cal-list -- -a p calendar list
run pd-ev-list -- -a p event list
run pd-ev-add -- -a p event add "$F/event.ics"
cap PD_EV '.id // .event.id // empty'
run pd-ev-add-recurring -- -a p event add -k other "$F/vdir/personal/standup.ics"
run pd-queue-list -- -a p pimdir queue list
"$ORACLE_TOOLS/seed-pimdir" drain "$WORK/pimdir"
run pd-ev-list-drained -- -a p event list
run pd-ev-search -- -a p event search added
run pd-search -- -a p pimdir search summary:standup
run pd-count -- -a p pimdir count summary:standup
run pd-search-bad -- -a p pimdir search 'summary:('
run pd-ev-read-missing -- -a p event read nope
run pd-ev-list-missing -- -a p event list -k nope
run pd-cal-create-refused -- -a p calendar create Nope
run pd-queue-list-2 -- -a p pimdir queue list
run pd-status-2 -- -a p pimdir status
