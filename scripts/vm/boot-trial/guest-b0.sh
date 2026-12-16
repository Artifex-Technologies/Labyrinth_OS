#!/usr/bin/env bash
# B0, today's install as it is: only a root shell on the serial port, the serial console on the kernel line and a mark file are
# added. Runs in the live ISO's root shell:   bash /mnt/trial/guest-b0.sh
set -euo pipefail
. "$(dirname "$(readlink -f "$0")")/guest-lib.sh"
open_target
mountpoint -q "$T/boot/efi" || mount "$ESP" "$T/boot/efi"
serial_shell
echo base >"$T/etc/boot-trial-mark"
# the installer writes the options in single quotes, an edited file may have double ones
sed -i -E "s/^(GRUB_CMDLINE_LINUX_DEFAULT=)([\"'])(.*)[\"']\$/\1\2\3 console=ttyS0,115200 console=tty0\2/" "$T/etc/default/grub"
grep -q '^GRUB_CMDLINE_LINUX_DEFAULT=.*console=ttyS0' "$T/etc/default/grub" || { echo "error: no serial console in /etc/default/grub" >&2; exit 1; }
# a snapshot taken now has the serial shell (the installer's own one does not): grub-btrfs lists it first, and the baseline
# starts it to see whether a snapshot's root is an overlay
arch-chroot "$T" snapper --no-dbus -c root create -d "boot-trial B0 snapshot"
arch-chroot "$T" grub-mkconfig -o /boot/grub/grub.cfg
close_target
echo "B0 prepared"
