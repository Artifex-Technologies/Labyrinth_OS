# Services that failed, and what labyrinth-selfcheck calls a fault: one line each. The host compares them with the ones before.
systemctl --failed --no-legend --plain | awk '{ print "service " $1 }'
u=$(id -u test)
runuser -u test -- env XDG_RUNTIME_DIR="/run/user/$u" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$u/bus" \
  systemctl --user --failed --no-legend --plain | awk '{ print "service of the desktop " $1 }'
runuser -u test -- env XDG_RUNTIME_DIR="/run/user/$u" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$u/bus" \
  labyrinth-selfcheck --quiet | sed -n 's/^FAIL *\([^:]*\).*/fault \1/p'
# (1: it found a fault, 2: a warning)
[ "${PIPESTATUS[0]}" -le 2 ] || echo "fault labyrinth-selfcheck itself"
exit 0
