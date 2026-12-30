# The day's updates, downloaded and not installed: both attempts then take the very same packages, without a mirror.
set -u
said=/run/daily-check-download
for _ in $(seq 60); do [ -e /var/lib/pacman/db.lck ] || break; sleep 5; done
# (a mirror that is just taking over new packages lacks some of them for a while; what has come stays)
for try in 1 2 3 4 5 6 7 8; do
  [ $try = 1 ] || sleep 180
  LC_ALL=C pacman -Syuw --noconfirm >$said 2>&1 && exit 0
  # packages that do not fit together are the updates' fault, not the mirror's: the update itself will be refused in the same way
  grep -q '^error: failed to prepare transaction' $said && exit 0
done
grep -v ' downloading\.\.\.$' $said | tail -n 30
exit 1
