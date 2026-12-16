#!/usr/bin/env bash
# Installed as /usr/lib/snapper/plugins/50-boot-trial-keep by guest-grub.sh. snapper runs it as
#   50-boot-trial-keep create-snapshot-post|delete-snapshot-post SUBVOLUME FSTYPE NUMBER (so the number is the fourth word)
# After a snapshot it keeps the kernel and start-up image on the EFI partition (/boot) that belong to it, under /boot/snapshots/
# <12 hex of sha256 of both>/ (the same pair once), and rewrites /boot/grub/boot-trial-snapshots.cfg, a submenu with one entry
# per snapshot that starts that pair on that snapshot's subvolume with systemd.volatile=overlay. Kept files are copies of the
# files already on /boot (signed, when signing is on) and are never added to sbctl's database. Must finish within seconds.
set -u
action=${1:-}
n=${4:-}
BOOT=/boot
KEEP=$BOOT/snapshots
CFG=$BOOT/grub/boot-trial-snapshots.cfg
LOG=/var/log/boot-trial-keeper.log
say() { printf '%s %s\n' "$(date +%T.%N)" "$*" >>"$LOG"; }
mkdir -p "$KEEP/map"
case $action in
  create-snapshot-post)
    t0=$(date +%s%N)
    kernel=$BOOT/vmlinuz-linux-lts
    image=$BOOT/initramfs-linux-lts.img
    [[ -f $kernel && -f $image ]] || { say "snapshot $n: no kernel or image on $BOOT"; exit 0; }
    key=$( { sha256sum <"$kernel"; sha256sum <"$image"; } | sha256sum | cut -c1-12)
    if [[ ! -f $KEEP/$key/vmlinuz ]]; then
      mkdir -p "$KEEP/$key.tmp"
      cp "$kernel" "$KEEP/$key.tmp/vmlinuz"
      cp "$image" "$KEEP/$key.tmp/initramfs.img"
      mv "$KEEP/$key.tmp" "$KEEP/$key"
      say "snapshot $n: kept new set $key"
    fi
    echo "$key" >"$KEEP/map/$n"
    ;;
  delete-snapshot-post)
    rm -f "$KEEP/map/$n"
    for d in "$KEEP"/*/; do
      k=$(basename "$d")
      [[ $k == map ]] && continue
      grep -qx "$k" "$KEEP"/map/* 2>/dev/null || rm -rf "${d:?}"
    done
    ;;
  *) exit 0 ;;
esac
opts=$(cat /etc/boot-trial-cmdline)
{
  echo 'submenu "Snapshots" --id bt-snapshots {'
  for m in "$KEEP"/map/*; do
    [[ -f $m ]] || continue
    s=$(basename "$m")
    k=$(cat "$m")
    echo "  menuentry \"snapshot $s ($k)\" --id bt-snap-$s {"
    echo "    linux /snapshots/$k/vmlinuz $opts rootflags=subvol=@/.snapshots/$s/snapshot systemd.volatile=overlay"
    echo "    initrd /snapshots/$k/initramfs.img"
    echo "  }"
  done
  echo '}'
} >"$CFG.tmp" && mv "$CFG.tmp" "$CFG"
[[ $action == create-snapshot-post ]] && say "snapshot $n: entry written in $(( ($(date +%s%N) - t0) / 1000000 )) ms"
exit 0
