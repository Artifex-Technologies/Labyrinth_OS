# After a wrong password was typed: it was looked at, and the screen stays locked.
u=$(id -u test)
as() { runuser -u test -- env XDG_RUNTIME_DIR="/run/user/$u" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$u/bus" "$@"; }
since=$(cat /run/daily-check-locked)
locked() { [ "$(as yggdrasil-compositor ctl lock | head -n 1)" = locked ] || { echo "a wrong password opens it"; exit 1; }; }
for _ in $(seq 30); do
  locked
  if journalctl -b --since "@$since" -o cat --no-pager | grep 'authentication failure' | grep -q 'user=test'; then
    # (one that opens or ends all the same does it when PAM has answered, up to three seconds later. Another would take the place of
    # one that ended)
    sleep 5
    locked
    pgrep -o -u test -x yggdrasil-lock | cmp -s - /run/daily-check-lock-screen || { echo "the lock screen ended at a wrong password"; exit 1; }
    exit 0
  fi
  sleep 1
done
echo "nobody looked at the password that was typed"
exit 1
