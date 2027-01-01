# Two pages with their certificates checked, for about 90 s: one connection can break off, and the next one is well. One page is enough:
# the other one's server may be down.
while :; do
  for page in https://archlinux.org/ https://github.com/; do
    curl -fsS --connect-timeout 10 --max-time 15 -o /dev/null "$page" && exit 0
  done
  [ "$SECONDS" -lt 75 ] || exit 1
  sleep 5
done
