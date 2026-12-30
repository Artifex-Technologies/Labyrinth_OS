# A program of the desktop's opens a window, and the compositor lists it.
u=$(id -u test)
as() { runuser -u test -- env XDG_RUNTIME_DIR="/run/user/$u" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$u/bus" "$@"; }
as systemd-run --user --collect --quiet --unit=daily-check-window yggdrasil-calculator || exit 1
for _ in $(seq 30); do
  if as yggdrasil-compositor ctl windows | grep -qi calculator; then
    as systemctl --user stop daily-check-window
    exit 0
  fi
  sleep 1
done
echo "no window; what the compositor lists:"
as yggdrasil-compositor ctl windows
exit 1
