# Locks the session as Super+L, the lid and the idle time do: logind asks for it. Then every screen shows the lock screen and nothing else.
u=$(id -u test)
as() { runuser -u test -- env XDG_RUNTIME_DIR="/run/user/$u" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$u/bus" "$@"; }
pgrep -o -u test -f '^(/usr/bin/)?yggdrasil-compositor' >/run/daily-check-compositor || { echo "no compositor"; exit 1; }
session=$(loginctl show-user test -p Display --value)
[ -n "$session" ] || { echo "logind knows no desktop session"; exit 1; }
date +%s >/run/daily-check-locked
loginctl lock-session "$session" || exit 1
for _ in $(seq 60); do
  # "locked", then a line for each screen with the size of what the lock screen shows there (0x0: nothing yet)
  if as yggdrasil-compositor ctl lock | awk -F '\t' 'NR == 1 { locked = $1 == "locked" } NF == 2 { if ($2 == "0x0") bare = 1; else all++ } END { exit !(locked && all && !bare) }'; then
    pgrep -o -u test -x yggdrasil-lock >/run/daily-check-lock-screen || { echo "locked, but not by yggdrasil-lock"; exit 1; }
    exit 0
  fi
  sleep 1
done
echo "not locked; what the compositor says:"
as yggdrasil-compositor ctl lock
exit 1
