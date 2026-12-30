# The update as Agora does it, from the packages that are there. A hook that fails is only a line of pacman's: it counts too.
# (the newest version from before an update so far: older.sh wants a newer one)
snapper --csvout -c root list --columns number,type | awk -F, '$2 == "pre" { n = $1 } END { print n + 0 }' >/var/log/daily-check-pre
for _ in $(seq 60); do [ -e /var/lib/pacman/db.lck ] || break; sleep 5; done
LC_ALL=C pacman -Su --noconfirm >/var/log/daily-check-update 2>&1
rc=$?
tail -c 200000 /var/log/daily-check-update
[ $rc = 0 ] || exit $rc
! grep -E '^error: (command failed to execute correctly|failed to )' /var/log/daily-check-update || exit 1
# the system's own word that the update did not end well (docs/CONTRACTS.md, "How it ended"); an ordinary update leaves none
! cat /run/labyrinth-update-problem.json 2>/dev/null
