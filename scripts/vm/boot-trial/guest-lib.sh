#!/usr/bin/env bash
# Shared by the guest scripts that run in the live ISO's root shell: finds the installed disk and mounts it at /target (the root
# subvolume @, the EFI partition on /target/boot). Sourced, not run.
# the disk password: the unattended plan's, next to this file on the trial drive
PW=$(sed -n 's/.*"encrypt_password":"\([^"]*\)".*/\1/p' "$(dirname "${BASH_SOURCE[0]}")/plan.json")
T=/target

# open_target: opens the encrypted root and mounts what is not mounted yet; sets LUKS, DISKDEV, ESP
open_target() {
  LUKS=$(blkid -t TYPE=crypto_LUKS -o device | head -n1)
  DISKDEV=/dev/$(lsblk -dno PKNAME "$LUKS" | head -n1)
  ESP=${DISKDEV}1
  [[ -b $ESP && -b $LUKS ]] || { echo "error: no encrypted install found (LUKS=$LUKS ESP=$ESP)" >&2; return 1; }
  # a script that stops half way still leaves the disk unmounted and closed
  trap close_target EXIT
  [[ -e /dev/mapper/labyrinth-root ]] || printf %s "$PW" | cryptsetup open --key-file=- "$LUKS" labyrinth-root
  mkdir -p "$T"
  mountpoint -q "$T" || mount -o subvol=@ /dev/mapper/labyrinth-root "$T"
  mountpoint -q "$T/boot" || { grep -q ' /boot ' "$T/etc/fstab" && mount "$ESP" "$T/boot"; } || true
}

# serial_shell: a root shell on the serial port of the installed system (trial only)
serial_shell() {
  rm -f "$T/etc/systemd/system/serial-getty@ttyS0.service"
  mkdir -p "$T/etc/systemd/system/serial-getty@ttyS0.service.d" "$T/etc/systemd/system/getty.target.wants"
  cat >"$T/etc/systemd/system/serial-getty@ttyS0.service.d/autologin.conf" <<'EOC'
[Service]
ExecStart=
ExecStart=-/sbin/agetty --autologin root --noclear --keep-baud 115200,57600,38400,9600 - $TERM
EOC
  ln -sf /usr/lib/systemd/system/serial-getty@.service "$T/etc/systemd/system/getty.target.wants/serial-getty@ttyS0.service"
}

# close_target: everything flushed and unmounted
close_target() {
  sync
  umount -R "$T" 2>/dev/null || true
  cryptsetup close labyrinth-root 2>/dev/null || true
}
