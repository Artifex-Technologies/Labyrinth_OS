# After the password was typed: the desktop of the test account, and that it stays.
for _ in $(seq 90); do
  if pgrep -u test -f '^(/usr/bin/)?yggdrasil-compositor' >/dev/null && pgrep -u test -f '^(/usr/bin/)?yggdrasil-panel' >/dev/null; then break; fi
  sleep 1
done
was=$(pgrep -o -u test -f '^(/usr/bin/)?yggdrasil-compositor') || { echo "no compositor"; exit 1; }
pgrep -u test -f '^(/usr/bin/)?yggdrasil-panel' >/dev/null || { echo "no panel"; exit 1; }
sleep 15
[ "$(pgrep -o -u test -f '^(/usr/bin/)?yggdrasil-compositor')" = "$was" ] || { echo "the compositor started again"; exit 1; }
