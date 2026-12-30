# Two pages with their certificates checked. One is enough: the other one's server may be down.
for page in https://archlinux.org/ https://github.com/; do
  curl -fsS --max-time 30 -o /dev/null "$page" && exit 0
done
exit 1
