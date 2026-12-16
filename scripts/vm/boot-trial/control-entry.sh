#!/usr/bin/env bash
# The negative control of T1: an entry that starts snapshot N's subvolume with the CURRENT kernel and image (the newer ones), built
# the same way for every loader. Runs in the booted guest after the kernel update:   bash /mnt/trial/control-entry.sh N
set -euo pipefail
n=${1:?snapshot number}
variant=$(cat /etc/boot-trial-variant)
opts=$(cat /etc/boot-trial-cmdline)
case $variant in
  G)
    cat >/boot/grub/boot-trial-control.cfg <<EOC
menuentry "control: snapshot $n, current kernel" --id bt-control {
  linux /vmlinuz-linux-lts $opts rootflags=subvol=@/.snapshots/$n/snapshot systemd.volatile=overlay
  initrd /initramfs-linux-lts.img
}
EOC
    ;;
  S)
    KEEPER_SUBVOL=$n /usr/lib/snapper/plugins/50-boot-trial-keep create-snapshot-post / btrfs control
    ;;
  L)
    # a top-level entry after limine-entry-tool's, with the current kernel and image lines (and their hashes) of its first entry
    conf=/boot/limine.conf
    kpath=$(grep -m1 -E '^[[:space:]]*path: boot\(\):/.*/vmlinuz' "$conf" | sed 's/^[[:space:]]*//')
    ipath=$(grep -m1 -E '^[[:space:]]*module_path: boot\(\):/.*/initramfs' "$conf" | sed 's/^[[:space:]]*//')
    [[ -n $kpath && -n $ipath ]] || { echo "control-entry.sh: no kernel entry in $conf" >&2; exit 1; }
    grep -q '^/bt-control$' "$conf" ||
      printf '\n/bt-control\n  protocol: linux\n  %s\n  %s\n  cmdline: %s rootflags=subvol=@/.snapshots/%s/snapshot systemd.volatile=overlay\n' \
        "$kpath" "$ipath" "$opts" "$n" >>"$conf"
    ;;
  *) echo "control-entry.sh: no variant $variant" >&2; exit 1 ;;
esac
echo "control entry for $n written"
