#!/usr/bin/env bash
# Variant L: Limine with the upstream tools (limine-entry-tool through limine-mkinitcpio-hook, and limine-snapper-sync with its
# watcher service). Runs in the live ISO's root shell after guest-common.sh:   bash /mnt/trial/guest-limine.sh
# What the tools made (limine.conf, the boot partition, the firmware entries) is written to /root/limine-setup.txt on the disk.
set -euo pipefail
here=$(dirname "$(readlink -f "$0")")
. "$here/guest-lib.sh"
open_target
export SNAP_PAC_SKIP=y
opts=$(cat "$T/etc/boot-trial-cmdline")
grep -q archiso <<<"$opts" && { echo "error: the command line names archiso" >&2; exit 1; }
# the settings exist before the packages: their install hooks would otherwise fall back to the running system's (the live ISO's)
# command line. The keys of limine-entry-tool and limine-snapper-sync both read /etc/default/limine.
cat >"$T/etc/default/limine" <<EOC
TARGET_OS_NAME="Labyrinth OS"
ESP_PATH="/boot"
KERNEL_CMDLINE[default]="$opts"
ENABLE_UKI=no
ENABLE_VERIFICATION=yes
ENABLE_LIMINE_FALLBACK=yes
SNAPPER_CONFIG_NAME="root"
ROOT_SUBVOLUME_PATH="/@"
ROOT_SNAPSHOTS_PATH="/@/.snapshots"
RESTORE_METHOD=replace
SNAPSHOT_KERNEL_PARAMETERS+=systemd.volatile=overlay
EOC
# GRUB's files and its firmware entry go first, so nothing finds or starts the old loader
rm -rf "${T:?}/boot/EFI/Labyrinth" "${T:?}/boot/grub"
for id in $(arch-chroot "$T" efibootmgr | sed -n 's/^Boot\([0-9A-Fa-f]\{4\}\)\* Labyrinth\(\t.*\)\?$/\1/p'); do arch-chroot "$T" efibootmgr -q -B -b "$id"; done
arch-chroot "$T" pacman -Sy --noconfirm limine limine-mkinitcpio-hook limine-snapper-sync xxhash
arch-chroot "$T" limine-install
arch-chroot "$T" limine-update
arch-chroot "$T" systemctl enable limine-snapper-sync.service
conf=$T/boot/limine.conf
[[ -f $conf ]] || { echo "error: no $conf after limine-update" >&2; exit 1; }
grep -q archiso "$conf" && { echo "error: limine.conf carries archiso words" >&2; exit 1; }
# the menu as today's: 2 seconds, our name
sed -i -E '/^(timeout|interface_branding):/d' "$conf"
sed -i "1i timeout: 2\ninterface_branding: Labyrinth OS" "$conf"
echo L >"$T/etc/boot-trial-variant"
{
  echo "--- limine.conf"; cat "$conf"
  echo "--- boot"; find "$T/boot" -maxdepth 4 | sed "s|^$T||" | head -n 80
  echo "--- firmware entries"; arch-chroot "$T" efibootmgr
  echo "--- hooks"; grep -lis limine "$T"/usr/share/libalpm/hooks/* "$T"/etc/pacman.d/hooks/* 2>/dev/null | while read -r h; do echo "# $h"; grep -E 'Exec|Target' "$h"; done
} 2>&1 | tee "$T/root/limine-setup.txt"
close_target
echo "L prepared"
