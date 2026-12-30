# After the right password was typed: the desktop is back, the same one as before.
u=$(id -u test)
as() { runuser -u test -- env XDG_RUNTIME_DIR="/run/user/$u" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$u/bus" "$@"; }
for _ in $(seq 60); do
  if [ "$(as yggdrasil-compositor ctl lock | head -n 1)" = unlocked ]; then
    pgrep -o -u test -f '^(/usr/bin/)?yggdrasil-compositor' | cmp -s - /run/daily-check-compositor || { echo "the compositor started again"; exit 1; }
    pgrep -u test -f '^(/usr/bin/)?yggdrasil-panel' >/dev/null || { echo "no panel"; exit 1; }
    exit 0
  fi
  sleep 1
done
echo "the right password does not open it"
exit 1
