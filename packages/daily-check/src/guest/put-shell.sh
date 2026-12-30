# From the live system, after the install: the shell's unit into the new system, whose kernel takes nothing from the firmware.
set -eu
udevadm settle
part=$(lsblk -rnpo NAME,FSTYPE /dev/vda | awk '$2 == "btrfs" { print $1; exit }')
mkdir -p /run/new
mount -o subvol=@ "$part" /run/new
mkdir -p /run/new/etc/systemd/system/basic.target.wants
echo "$UNIT" | base64 -d >/run/new/etc/systemd/system/daily-check-shell.service
ln -sf ../daily-check-shell.service /run/new/etc/systemd/system/basic.target.wants/daily-check-shell.service
umount /run/new
