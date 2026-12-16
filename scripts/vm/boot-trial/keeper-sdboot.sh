#!/usr/bin/env bash
# Installed as /usr/lib/snapper/plugins/50-boot-trial-keep by guest-sdboot.sh. snapper runs it as
#   50-boot-trial-keep create-snapshot-post|delete-snapshot-post SUBVOLUME FSTYPE NUMBER
# After a snapshot it builds /boot/snapshots/N/linux.efi (a unified kernel image: systemd's stub, the kernel and image on /boot, and
# a command line with that snapshot's subvolume and systemd.volatile=overlay) and a Type #1 entry /boot/loader/entries/snapshot-N.conf
# that points at it with `uki`. Nothing goes into /EFI/Linux (systemd-boot would list every file there as an entry of its own). The
# file is signed with its own key use when signing is set up (sbctl sign, without -s: not in sbctl's database). Must finish
# within seconds.
set -u
action=${1:-}
n=${4:-}
subvol=${KEEPER_SUBVOL:-$n}
BOOT=/boot
DIR=$BOOT/snapshots/$n
LOG=/var/log/boot-trial-keeper.log
say() { printf '%s %s\n' "$(date +%T.%N)" "$*" >>"$LOG"; }
case $action in
  create-snapshot-post)
    t0=$(date +%s%N)
    kernel=$BOOT/vmlinuz-linux-lts
    image=/var/lib/boot-trial/initramfs-linux-lts.img
    [[ -f $kernel && -f $image ]] || { say "snapshot $n: no kernel or image"; exit 0; }
    mkdir -p "$DIR" "$BOOT/loader/entries"
    echo "$(cat /etc/kernel/cmdline) rootflags=subvol=@/.snapshots/$subvol/snapshot systemd.volatile=overlay" | tr -d '\n' >"$DIR/cmdline"
    # the added sections go after the stub's own, each at the stub's section alignment (the stub's image base is high, so fixed
    # small addresses would land below it and the file would not start); .linux last, the kernel may use memory past its section
    stub=/usr/lib/systemd/boot/efi/linuxx64.efi.stub
    align=$(( 16#$(objdump -p "$stub" | awk '$1 == "SectionAlignment" {print $2}') ))
    next=0
    while read -r _ _ size vma _; do
      (( 16#$size + 16#$vma > next )) && next=$(( 16#$size + 16#$vma ))
    done < <(objdump -h "$stub" | awk 'NF == 7')
    args=()
    for sec in .osrel=/usr/lib/os-release .cmdline="$DIR/cmdline" .initrd="$image" .linux="$kernel"; do
      next=$(( (next + align - 1) / align * align ))
      args+=(--add-section "$sec" --change-section-vma "${sec%%=*}=$(printf 0x%x "$next")")
      next=$(( next + $(stat -c %s "${sec#*=}") ))
    done
    objcopy "${args[@]}" "$stub" "$DIR/linux.efi.tmp" 2>>"$LOG" || { say "snapshot $n: objcopy failed"; rm -rf "$DIR"; exit 0; }
    if [[ -d /var/lib/sbctl/keys ]]; then
      sbctl sign -o "$DIR/linux.efi" "$DIR/linux.efi.tmp" >>"$LOG" 2>&1 && rm -f "$DIR/linux.efi.tmp"
      echo "$(date +%s)" >>/var/lib/boot-trial/sign-uses
    else
      mv "$DIR/linux.efi.tmp" "$DIR/linux.efi"
    fi
    rm -f "$DIR/cmdline"
    printf 'title Snapshot %s\nsort-key snapshot-%s\nuki /snapshots/%s/linux.efi\n' "$n" "$n" "$n" >"$BOOT/loader/entries/snapshot-$n.conf"
    say "snapshot $n: UKI and entry written in $(( ($(date +%s%N) - t0) / 1000000 )) ms"
    ;;
  delete-snapshot-post)
    rm -rf "${DIR:?}" "$BOOT/loader/entries/snapshot-$n.conf"
    ;;
esac
exit 0
