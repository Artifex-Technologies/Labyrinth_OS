# The next start, and only that one, is of the version from before this update, as if it had been picked in the menu.
set -eu
n=$(snapper --csvout -c root list --columns number,type | awk -F, '$2 == "pre" { n = $1 } END { print n + 0 }')
[ "$n" -gt "$(cat /var/log/daily-check-pre)" ] || { echo "no snapshot from before this update"; exit 1; }
if [ -d /boot/loader/entries ]; then
  entry=snapshot-$n-linux-cachyos.conf
  [ -e "/boot/loader/entries/$entry" ] || { echo "the version from before this update is not in the boot menu"; exit 1; }
  bootctl set-oneshot "$entry"
else
  # GRUB: grub-btrfs keeps a menu per snapshot in a file of its own, with an entry per kernel in it. That file is a menu of its own to
  # GRUB, which does not take the rest of the path there: on this copy of the disk it says itself what it starts
  cfg=/boot/grub/grub-btrfs.cfg
  menu=$(grep -oP "submenu '\K[^']+" $cfg | grep -m 1 "/$n/") || true
  entry=$(awk -v m="submenu '$menu'" 'index($0, m) { on = 1 } on' $cfg | grep -m 1 -oP "menuentry '\K[^']*linux-cachyos[^']*") || true
  outer=$(grep -m 1 -oP "^submenu '\K[^']*[Ss]napshot[^']*" /boot/grub/grub.cfg) || true
  [ -n "$menu" ] && [ -n "$entry" ] && [ -n "$outer" ] || { echo "the version from before this update is not in the boot menu"; exit 1; }
  systemctl stop grub-btrfsd 2>/dev/null || true
  { printf "set default='%s>%s'\nset timeout=0\n" "$menu" "$entry"; cat $cfg; } >$cfg.new
  mv $cfg.new $cfg
  grub-reboot "$outer"
fi
