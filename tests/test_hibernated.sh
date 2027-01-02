#!/usr/bin/env bash
# needs: root
# Tests labyrinth-hibernated on real file systems, in throwaway images: a look at a hibernated system may not change one byte of
# its disk. Each image is a copy made while it is mounted, as a hibernated system leaves its disk: with a log that is still to be
# written into the file system, and with a file that was open when it was deleted. (The Rust tests have no such disk: a stand-in is
# there in the place of mount(8), and no loop device can be had.) A hibernated system on the disk itself is the whole answer, so no
# other disk of this computer is looked at.
#
#   SUDO=sudo bash tests/test_hibernated.sh [path/to/labyrinth-hibernated]      (cargo build --release in packages/tools first)
set -euo pipefail
TOOL=$(realpath "${1:-$(dirname "$0")/../packages/tools/target/release/labyrinth-hibernated}")
if [[ ${2:-} != apart ]]; then   # as root, and with mounts that nobody else sees
  AS=${SUDO:-sudo}; ((EUID)) || AS=
  exec $AS unshare --mount bash "$0" "$TOOL" apart
fi
W=$(mktemp -d)
LOOP=""
fail() { echo "FAIL: $*" >&2; exit 1; }
detach() {
  [[ -n $LOOP ]] || return 0
  exec 9<&-; blockdev --flushbufs "$LOOP"; losetup -d "$LOOP"; LOOP=""
}
done_() {
  set +e   # each of these, whatever the one before says
  exec 8>&-; umount "$W/top" 2>/dev/null
  detach
  rm -rf "$W"
}
trap done_ EXIT
mkdir "$W/top"

# the image as a disk that can be written to; while it is locked, udev leaves it alone, and so nothing else mounts it
attach() { LOOP=$(losetup -f --show "$W/disk"); exec 9<"$LOOP"; flock 9; }
bytes() { sha256sum <"$W/disk"; }
loops() { find /sys/block -maxdepth 1 -name 'loop*' | wc -l; }

# $W/disk: a file system of this kind with a Labyrinth system that is hibernated into its swap file
hibernated() {
  local system=$W/top
  truncate -s 400M "$W/work"
  "mkfs.$1" -q "$W/work"
  mount -o loop "$W/work" "$W/top"
  if [[ $1 == btrfs ]]; then system=$W/top/@; btrfs -q subvolume create "$system"; fi
  mkdir -p "$system"/{etc,usr/lib,swap}
  echo ID=labyrinth >"$system/usr/lib/os-release"
  ln -s ../usr/lib/os-release "$system/etc/os-release"
  echo "/swap/swapfile none swap defaults 0 0" >"$system/etc/fstab"
  { head -c 4086 /dev/zero; printf 'S1SUSPEND\0'; } >"$system/swap/swapfile"
  umount "$W/top"; mount -o loop "$W/work" "$W/top"   # the system is older than its last start: an xfs has new files only in its log
  exec 8>"$system/open"; echo "still open" >&8; rm "$system/open"
  sync -f "$system"
  # these are in the log only (-d: sync(1) of uutils, which Labyrinth has, syncs every file system without it, and a btrfs has no log then)
  for n in 1 2 3; do echo "$n" >"$system/late$n"; sync -d "$system/late$n"; done
  sync -d "$W/work"; cp --sparse=always "$W/work" "$W/disk"
  exec 8>&-; umount "$W/top"; rm "$W/work"
}

# something waits on the image that a mount would write
waits() {
  case $1 in
    btrfs) [[ $(btrfs inspect-internal dump-super "$W/disk" | awk '$1 == "log_root" {print $2}') != 0 ]] ;;
    ext4) dumpe2fs -h "$W/disk" 2>/dev/null >"$W/head"; grep -q needs_recovery "$W/head" && grep -Eqi 'orphan_present|first orphan inode' "$W/head" ;;
    xfs) xfs_logprint -t "$W/disk" 2>/dev/null >"$W/log"; grep -q '<DIRTY>' "$W/log" ;;
  esac
}

for kind in btrfs ext4 xfs; do
  if ! command -v "mkfs.$kind" >/dev/null; then
    [[ ${LABYRINTH_NO_SKIP:-} != 1 ]] || fail "nothing may be skipped here: there is no mkfs.$kind"
    echo "skipped - $kind: there is no mkfs.$kind here"; continue
  fi
  hibernated "$kind"
  waits "$kind" || fail "$kind: the image is not as a hibernated system leaves its disk"
  before=$(bytes)
  attach
  answer=$("$TOOL" "$LOOP")
  [[ $answer == "image"$'\n'"the system on it is hibernated: the swap file /swap/swapfile has an image of everything that was open" ]] || fail "$kind: $answer"
  # whoever starts a look can halt it, also when it has just locked a free loop device, which is the free one for every other look then
  losetup -f >/dev/null
  locks=()
  for free in /sys/block/loop*; do
    [[ -e $free/loop ]] || { exec {lock}<"/dev/${free##*/}"; flock "$lock"; locks+=("$lock"); }
  done
  # (a btrfs needs none)
  there=$(loops) new=1; [[ $kind != btrfs ]] || new=0
  for _ in 1 2 3; do
    answer=$("$TOOL" "$LOOP")
    [[ $answer == image* ]] || fail "$kind, while every free loop device is locked: $answer"
  done
  [[ $(loops) == $((there + new)) ]] || fail "$kind: there were $there loop devices, and three looks made $(($(loops) - there)) more"
  for lock in "${locks[@]}"; do exec {lock}<&-; done
  # the loop device that takes no writes is made of the disk, and goes with the look
  for _ in {1..50}; do left=$(losetup -nO BACK-FILE | grep -Fx "$LOOP" || true); [[ -n $left ]] || break; sleep 0.1; done
  [[ -z $left ]] || fail "$kind: a loop device is left"
  detach
  [[ $(bytes) == "$before" ]] || fail "$kind: the look changed the disk"
  # and this test would notice: a plain read-only mount
  attach
  mount -o ro "$LOOP" "$W/top"; umount "$W/top"
  detach
  [[ $(bytes) != "$before" ]] || fail "$kind: nothing on the image changes in a mount"
  echo "ok - $kind: the image is found, and every byte of the disk is as it was"
done
