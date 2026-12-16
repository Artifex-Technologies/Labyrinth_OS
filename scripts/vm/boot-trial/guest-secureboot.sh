#!/usr/bin/env bash
# T2's guest part: our keys made and enrolled with Microsoft's, everything on the EFI partition signed. Runs in the booted guest
# while the firmware is in setup mode:   bash /mnt/trial/guest-secureboot.sh G|L|S
# Files that sbctl's pacman hook should keep signed are signed with -s; the copies made per snapshot are signed without it.
set -euo pipefail
variant=${1:?variant}
sbctl create-keys
sbctl enroll-keys -m
sign() { sbctl sign -s "$@"; }
sign /boot/memtest86+/memtest86x64.efi
case $variant in
  G)
    sign /boot/EFI/Labyrinth/grubx64.efi
    sign /boot/EFI/BOOT/BOOTX64.EFI
    sign /boot/vmlinuz-linux-lts
    for k in /boot/snapshots/*/vmlinuz; do [[ -f $k ]] && sbctl sign "$k"; done
    ;;
  S)
    sign -o /usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed /usr/lib/systemd/boot/efi/systemd-bootx64.efi
    bootctl install --esp-path=/boot
    for u in /boot/EFI/Linux/*.efi; do sign "$u"; done
    for u in /boot/snapshots/*/linux.efi; do [[ -f $u ]] && sbctl sign "$u"; done
    ;;
  L)
    bash "$(dirname "$(readlink -f "$0")")/limine-sign.sh"
    ;;
  *) echo "unknown variant $variant" >&2; exit 1 ;;
esac
sbctl verify
sbctl status
