#!/usr/bin/env bash
# needs: root
# Tests labyrinth-rollback on a throwaway btrfs image with Labyrinth's layout (@, @home, @/.snapshots/N/snapshot, and @/swap
# with a hibernation swap file), never on a real disk. The image is built without root (mkfs.btrfs --rootdir) and attached
# with udisksctl; the tool, and btrfs, swapon and swapoff on the image's swap file, run as root through $SUDO (default sudo).
# Its last part does the same with a system that starts through systemd-boot, on a second btrfs image with a vfat image as its
# /boot (written and read as the user with mtools). It needs systemd's stub, mtools, arch-chroot and python3, and is skipped without
# them, and on a computer with Secure Boot on: that one takes signed images only.
#
# At the end labyrinth-rescue, the program beside it, repairs the boot loader of such a system on an image of a whole disk.
#
#   SUDO=sudo bash tests/test_labyrinth_rollback.sh [path/to/labyrinth-rollback]
set -euo pipefail
# labyrinth-tools' Rust program (cargo build --release in packages/tools first); the shell script it replaced was kept in
# packages/tools/shell until 2026-11-15
TOOL=${1:-$(dirname "$0")/../packages/tools/target/release/labyrinth-rollback}
SUDO=${SUDO:-sudo}
W=$(mktemp -d)
LOOP=""
LOOP2=""     # the systemd-boot part's btrfs image
BLOOP=""     # and its /boot
PLOOP=""     # the rescue's disk
SWAPTOP=""   # the mounted top level while the image's swap file may be on
fail() { echo "FAIL: $*" >&2; exit 1; }
pass() { echo "ok - $*"; }
# a part that cannot run here: said, or a failure where everything has to run (LABYRINTH_NO_SKIP=1, as CI does)
skip() { [[ ${LABYRINTH_NO_SKIP:-} != 1 ]] || fail "nothing may be skipped here: $*"; echo "skip - $*"; }
done_() {
  if [[ -n $SWAPTOP ]]; then   # a check stopped while the swap file was on: off again, wherever it is now
    for f in "$SWAPTOP"/@*/swap/swapfile; do $SUDO swapoff "$f" 2>/dev/null || true; done
  fi
  [[ -z $PLOOP ]] || udisksctl unmount --no-user-interaction -b "${PLOOP}p1" >/dev/null 2>&1 || true
  for d in "$LOOP" "$LOOP2" "$BLOOP" "$PLOOP"; do
    [[ -n $d ]] || continue
    udisksctl unmount --no-user-interaction -b "$d" >/dev/null 2>&1 || true
    udisksctl loop-delete --no-user-interaction -b "$d" >/dev/null 2>&1 || true
  done
  rm -rf "$W"
}
trap done_ EXIT

info() { printf '<?xml version="1.0"?>\n<snapshot>\n  <type>%s</type>\n  <num>%s</num>\n  <date>%s</date>\n  <description>%s</description>\n</snapshot>\n' "${4:-single}" "$1" "$2" "$3"; }

packages() { mkdir -p "$1/var/lib/pacman/local/filesystem-2026.01.01-1"; }   # pacman's database: a system without one is not rolled back to

# the layout: the system now, two snapshots of it, a home; each snapshot has an empty folder where @'s nested subvolumes are
R=$W/root
mkdir -p "$R/@/etc" "$R/@/boot/grub/x86_64-efi" "$R/@home/user" "$R/@log" "$R/@/.snapshots" "$R/@/swap"
echo current >"$R/@/etc/marker"
packages "$R/@"
echo "/swap/swapfile none swap defaults,pri=1 0 0" >"$R/@/etc/fstab"   # where a hibernated system's image is looked for
echo grub-now >"$R/@/boot/grub/x86_64-efi/normal.mod"
echo "Sarina lives here" >"$R/@home/user/vault.md"
for n in 1 2; do
  s=$R/@/.snapshots/$n/snapshot
  mkdir -p "$s/etc" "$s/boot/grub/x86_64-efi" "$s/.snapshots" "$s/swap"
  echo "snap$n" >"$R/@/.snapshots/$n/snapshot/etc/marker"
  packages "$s"
  cp "$R/@/etc/fstab" "$s/etc/"
done
echo grub-now >"$R/@/.snapshots/1/snapshot/boot/grub/x86_64-efi/normal.mod"
echo grub-old >"$R/@/.snapshots/2/snapshot/boot/grub/x86_64-efi/normal.mod"   # grub-install ran after snapshot 2
# a pre snapshot is taken while pacman holds its lock, so snapshot 2 holds the lock file
mkdir -p "$R/@/.snapshots/2/snapshot/var/lib/pacman" && : >"$R/@/.snapshots/2/snapshot/var/lib/pacman/db.lck"
info 1 "2026-10-26 22:00:01" "timeline" >"$R/@/.snapshots/1/info.xml"
info 2 "2026-10-26 23:30:00" "before NVIDIA drivers" pre >"$R/@/.snapshots/2/info.xml"
mkdir -p "$R/@/var/lib/labyrinth"   # an update after both had none (labyrinth-snapshot)
echo '{"date":"2026-10-28 12:00:00"}' >"$R/@/var/lib/labyrinth/update-without-snapshot.json"
truncate -s 400M "$W/disk.img"
mkfs.btrfs -q -L RBTEST --rootdir "$R" -u rw:@ -u rw:@home -u rw:@/.snapshots -u rw:@/swap -u ro:@/.snapshots/1/snapshot \
  -u ro:@/.snapshots/2/snapshot "$W/disk.img" >/dev/null
LOOP=$(udisksctl loop-setup --no-user-interaction -f "$W/disk.img" | grep -o '/dev/loop[0-9]*')
[[ -b $LOOP ]] || fail "no loop device"
udisksctl unmount --no-user-interaction -b "$LOOP" >/dev/null 2>&1 || true   # in case something mounted it

T() { $SUDO "$TOOL" --device "$LOOP" "$@"; }
look() { # mount the top level as the user (udisks) to check the result, then unmount
  local m; m=$(udisksctl mount --no-user-interaction -b "$LOOP" | sed -n 's/.* at \(.*\)$/\1/p'); m=${m%.}
  "$@" "$m"; local rc=$?
  udisksctl unmount --no-user-interaction -b "$LOOP" >/dev/null
  return $rc
}

# the swap file, made as labyrinth-install-bootfinish makes it (on the mounted btrfs), and its resume offset
mkswap_() { $SUDO btrfs filesystem mkswapfile --size 16m "$1/@/swap/swapfile" >/dev/null; }
offset() { $SUDO btrfs inspect-internal map-swapfile -r "$1/@/swap/swapfile"; }
look mkswap_ || fail "could not make the swap file"
OFF=$(look offset) && [[ $OFF =~ ^[0-9]+$ ]] || fail "no resume offset: ${OFF:-none}"
# the swap subvolume is in @ (a subvolume's top folder is inode 256; a plain or a snapshot's empty folder is not), the kernel
# takes the file as swap, and the file lies where it did, so the resume offset on the kernel line still fits
check_swap() {
  local m=$1
  [[ $(stat -c %i "$m/@/swap") == 256 && -f $m/@/swap/swapfile ]] || { echo "the swap subvolume is not in @"; return 1; }
  [[ $(offset "$m") == "$OFF" ]] || { echo "resume offset $(offset "$m"), was $OFF"; return 1; }
  SWAPTOP=$m
  $SUDO swapon "$m/@/swap/swapfile" || { echo "swapon refused the swap file"; return 1; }
  $SUDO swapoff "$m/@/swap/swapfile" || { echo "swapoff failed"; return 1; }
  SWAPTOP=""
}

out=$(T list)
grep -q "before NVIDIA drivers" <<<"$out" && grep -qE '^1 .*timeline' <<<"$out" || fail "list: $out"
pass "list shows both snapshots with their descriptions"

out=$(T 2 --dry-run)
grep -q "Dry run: nothing was changed" <<<"$out" && grep -q "GRUB was reinstalled" <<<"$out" &&
  grep -q "the swap subvolume" <<<"$out" || fail "dry run: $out"
look bash -c '[[ $(cat "$0/@/etc/marker") == current ]] && ! compgen -G "$0/@broken-*" >/dev/null' || fail "dry run changed something"
pass "dry run shows the plan (including the GRUB carry-over and the swap subvolume) and changes nothing"

if T 2 </dev/null >/dev/null 2>&1; then fail "ran without --yes and without a terminal"; fi
pass "refuses without --yes when there is no terminal"
if T 9 --yes >/dev/null 2>&1; then fail "accepted a snapshot that does not exist"; fi
pass "refuses a snapshot that does not exist"

out=$(T last-update --dry-run 2>&1) || fail "last-update --dry-run: $out"
grep -q "there's no restore point from before the last full update (2026-10-2[789] ..:..)" <<<"$out" || fail "last-update says that the last one has none: $out"
grep -q "Dry run: nothing was changed" <<<"$out" || fail "last-update --dry-run: $out"
grep -q "Restore point 2 is the newest one made right before packages were changed" <<<"$out" || fail "last-update says which one: $out"
left=$(findmnt -rn -S "$LOOP" -o TARGET || true)
if [[ -n $left ]]; then xargs -r -d '\n' $SUDO umount <<<"$left"; fail "last-update left the partition mounted at $left"; fi
pass "last-update finds the snapshot from before the update and leaves nothing mounted"
if out=$(T last-update --yes 2>&1); then fail "last-update --yes went back further than to before the last update"; fi
grep -q "labyrinth-rollback --device $LOOP 2 --yes" <<<"$out" || fail "last-update --yes names the way: $out"
pass "last-update --yes does not go back further than it was asked to"

T 2 --yes >/dev/null || fail "rollback to 2"
check_rolled() {
  local m=$1
  [[ $(cat "$m/@/etc/marker") == snap2 ]] || { echo "marker: $(cat "$m/@/etc/marker")"; return 1; }
  local b; b=$(compgen -G "$m/@broken-*" | head -1); [[ -n $b && $(cat "$b/etc/marker") == current ]] || { echo "broken copy missing"; return 1; }
  [[ -f $m/@/.snapshots/2/info.xml && -d $m/@/.snapshots/1/snapshot ]] || { echo "snapshots not moved"; return 1; }
  [[ ! -e $b/.snapshots ]] || { echo "snapshots left behind"; return 1; }
  [[ ! -e $b/swap ]] || { echo "swap subvolume left behind"; return 1; }
  check_swap "$m" || return 1
  [[ $(cat "$m/@/boot/grub/x86_64-efi/normal.mod") == grub-now ]] || { echo "grub not carried"; return 1; }
  [[ ! -e $m/@/var/lib/pacman/db.lck && -f $m/@/.snapshots/2/snapshot/var/lib/pacman/db.lck ]] ||
    { echo "pacman's lock is in the new system, or gone from the snapshot"; return 1; }
  [[ $(cat "$m/@home/user/vault.md") == "Sarina lives here" ]] || { echo "home touched"; return 1; }
  grep -q "from restore point 2" "$m/@/.labyrinth-rollback" || { echo "no note"; return 1; }
}
look check_rolled || fail "after rollback"
look bash -c '[[ $(grep -c "rollback to restore point 2 (.*previous system is kept as @broken-\|rollback to restore point 2 done" "$0/@log/labyrinth-rollback.log") == 2 ]]' ||
  fail "the rollback is not in the log of the system on the image"
pass "rollback: its log lines are in the log of the system it changed, not in that of the system it ran from"
pass "rollback: snapshot 2 is the system, the old one kept, snapshots moved, GRUB carried over, home untouched"
pass "rollback: pacman's lock from the snapshot is not in the new system; the snapshot keeps it"
pass "rollback: the swap subvolume moved into @, swapon takes its file, and the resume offset is the same"

out=$(T status)
grep -q "from restore point 2" <<<"$out" && grep -q "@broken-" <<<"$out" || fail "status: $out"
pass "status says where the system came from and what is kept"

T undo --yes >/dev/null || fail "undo"
check_undone() {
  local m=$1
  [[ $(cat "$m/@/etc/marker") == current ]] || return 1
  [[ -d $m/@/.snapshots/2/snapshot && ! -e $m/@/.labyrinth-rollback ]] || return 1
  compgen -G "$m/@rolled-back-*" >/dev/null || return 1
  [[ ! -e $(compgen -G "$m/@rolled-back-*" | head -1)/swap ]] || return 1
  check_swap "$m" || return 1
  ! compgen -G "$m/@broken-*" >/dev/null
}
look check_undone || fail "after undo"
pass "undo puts the previous system back, keeps the rolled-back one aside"
pass "undo: the swap subvolume moved back into @, swapon takes its file, and the resume offset is the same"

# a hibernated system. Its file system was in use, so its log holds what was written last, which a plain read-only mount would
# write into the file system: the image is replaced by a copy made while it was mounted. The hibernation's signature is written
# into the swap file's first page as the kernel writes it, straight to the device. A rollback refuses and changes no byte of the
# image, its read-only looks included; a discard changes the ten bytes of the signature and no other. (sync -d: without it the sync(1)
# of uutils, which Labyrinth has, syncs every file system, and then there is no log.)
m=$(udisksctl mount --no-user-interaction -b "$LOOP" | sed -n 's/.* at \(.*\)$/\1/p'); m=${m%.}
echo "written last" >"$m/@home/user/last.md" && sync -d "$m/@home/user/last.md" && cp --sparse=always "$W/disk.img" "$W/in-use.img" ||
  fail "could not copy the image in use"
udisksctl unmount --no-user-interaction -b "$LOOP" >/dev/null
udisksctl loop-delete --no-user-interaction -b "$LOOP" >/dev/null
mv "$W/in-use.img" "$W/disk.img"
[[ $(btrfs inspect-internal dump-super "$W/disk.img" | awk '$1 == "log_root" { print $2 }') != 0 ]] || fail "the image in use has no log"
LOOP=$(udisksctl loop-setup --no-user-interaction -f "$W/disk.img" | grep -o '/dev/loop[0-9]*')
[[ -b $LOOP ]] || fail "no loop device for the image in use"
udisksctl unmount --no-user-interaction -b "$LOOP" >/dev/null 2>&1 || true   # in case something mounted it
page=$(getconf PAGESIZE)
sig=$((OFF * page + page - 10))
printf 'SWAPSPACE2S1SUSPEND\0' | $SUDO dd of="$LOOP" bs=1 seek=$((sig - 10)) conv=notrunc,fsync status=none
cp --sparse=always "$W/disk.img" "$W/hibernated.img"
if T 1 --yes >/dev/null 2>"$W/err"; then fail "a rollback of a hibernated system went through"; fi
grep -qF "is hibernated: the swap file /swap/swapfile" "$W/err" && grep -qF "discard-hibernation" "$W/err" ||
  fail "a hibernated system: $(cat "$W/err")"
T list >/dev/null || fail "list of a hibernated system"
sync "$W/disk.img"
cmp -s "$W/hibernated.img" "$W/disk.img" || fail "looking at a hibernated system changed its disk"
T discard-hibernation --yes >/dev/null || fail "discard-hibernation"
sync "$W/disk.img"
changed=$({ cmp -l "$W/hibernated.img" "$W/disk.img" || true; } | awk -v s="$sig" '$1 <= s || $1 > s + 10 { print "byte " $1 - 1 }')
[[ -z $changed ]] || fail "discarding the image changed more than its signature: $(head -3 <<<"$changed")"
rm "$W/hibernated.img"
look check_swap || fail "the swap file after the discard"
look bash -c '[[ $(cat "$0/@home/user/last.md") == "written last" ]]' || fail "what was written last is gone after the discard"
out=$(T discard-hibernation --yes)
grep -qF "isn't hibernated" <<<"$out" || fail "discard-hibernation with no image: $out"
pass "a hibernated system: a rollback refuses and changes nothing, and discarding the image changes only its signature"

# a rollback while @ is in use (mounted), as when it is run from the running system
m2=$(udisksctl mount --no-user-interaction -b "$LOOP" -o subvol=@ 2>/dev/null | sed -n 's/.* at \(.*\)$/\1/p') || true
m2=${m2%.}
if [[ -n $m2 ]]; then
  T 1 --yes >/dev/null || fail "rollback while @ is mounted"
  [[ $(cat "$m2/etc/marker") == current ]] || fail "the running system changed under it"
  udisksctl unmount --no-user-interaction -b "$LOOP" >/dev/null
  look bash -c '[[ $(cat "$0/@/etc/marker") == snap1 && $(stat -c %i "$0/@/swap") == 256 ]]' ||
    fail "after rollback while mounted"
  pass "rollback works while the system is running from @ (it keeps running; the change applies at the next start)"
else
  skip "could not mount @ through udisks to test a rollback while it is in use"
fi

# a snapshot, a rollback to it and the undo while the swap file is on, as on the running system. The snapshot is taken as
# snapper takes one, so it holds empty folders (inode 2) where .snapshots and swap are. The kernel renames a subvolume whose
# swap file is on (it refuses only to snapshot or delete one), so the file moves with the subvolume. It stays on here: the tool
# switches it off only when it moved out of the system that runs, and none of the image's does.
sleep 1   # kept systems are named by the second
SWAPTOP=$(udisksctl mount --no-user-interaction -b "$LOOP" | sed -n 's/.* at \(.*\)$/\1/p'); SWAPTOP=${SWAPTOP%.}
[[ -d $SWAPTOP/@ ]] || fail "could not mount the image's top level"
m=$SWAPTOP
$SUDO swapon "$m/@/swap/swapfile" || fail "swapon before the rollback"
mkdir "$m/@/.snapshots/3"
info 3 "2026-10-27 08:00:00" "with the swap file on" >"$m/@/.snapshots/3/info.xml"
$SUDO btrfs subvolume snapshot -r "$m/@" "$m/@/.snapshots/3/snapshot" >/dev/null || fail "snapshot of @ with the swap file on"
[[ $(stat -c %i "$m/@/.snapshots/3/snapshot/swap") == 2 ]] || fail "the snapshot has no empty folder in place of /swap"
# (a rollback made this system too, unless its test was skipped)
before=$(cat "$m/@/etc/marker" "$m/@/.labyrinth-rollback" 2>/dev/null) || true
T 3 --yes >/dev/null || fail "rollback with the swap file on"
grep -q "from restore point 3" "$m/@/.labyrinth-rollback" || fail "rollback to 3 with the swap file on: no note"
for d in .snapshots swap; do
  [[ $(stat -c %i "$m/@/$d") == 256 ]] || fail "rollback with the swap file on: $d is not a subvolume in @"
done
[[ $(offset "$m") == "$OFF" ]] || fail "rollback with the swap file on: resume offset $(offset "$m"), was $OFF"
T undo --yes >/dev/null || fail "undo with the swap file on"
[[ $(cat "$m/@/etc/marker" "$m/@/.labyrinth-rollback" 2>/dev/null) == "$before" ]] ||
  fail "undo with the swap file on: it is not the system from before"
[[ $(stat -c %i "$m/@/swap") == 256 && $(offset "$m") == "$OFF" ]] ||
  fail "undo with the swap file on: the swap subvolume is not in @ or its resume offset changed"
# swapoff finds the swap area by the file: it works on @/swap/swapfile only if the file in use is that one
$SUDO swapoff "$m/@/swap/swapfile" || fail "the swap file in use is not the one in @/swap"
SWAPTOP=""
udisksctl unmount --no-user-interaction -b "$LOOP" >/dev/null
pass "rollback and undo with the swap file on: it moves in use, stays on, and its resume offset is unchanged"

# a swap subvolume that cannot move: snapshot 4 holds a folder with a file in it where /swap is, so the rollback cannot remove
# that folder. The rollback still finishes, and it and status say where the swap file stays, that deleting the kept system would
# delete it too, and the command that moves it: that one refuses while the folder holds the file, and moves it once it is empty.
m=$(udisksctl mount --no-user-interaction -b "$LOOP" | sed -n 's/.* at \(.*\)$/\1/p'); m=${m%.}
[[ -d $m/@ ]] || fail "could not mount the image's top level"
s=$m/@/.snapshots/4/snapshot
mkdir "$m/@/.snapshots/4"
info 4 "2026-10-27 09:00:00" "a file in /swap" >"$m/@/.snapshots/4/info.xml"
$SUDO btrfs subvolume snapshot "$m/@" "$s" >/dev/null && $SUDO rmdir "$s/swap" && $SUDO mkdir "$s/swap" &&
  $SUDO touch "$s/swap/leftover" || fail "snapshot 4 with a file in /swap"
out=$(T 4 --yes 2>"$W/err") || fail "rollback when the swap subvolume cannot move: $(cat "$W/err")"
b=$(compgen -G "$m/@broken-*" | tail -1); k=${b##*/}
[[ $(stat -c %i "$b/swap") == 256 && -f $b/swap/swapfile && -f $m/@/swap/leftover ]] || fail "the swap subvolume left $k"
grep -qF "The swap file stays in $k/swap/swapfile." "$W/err" && grep -qFx "To move it: labyrinth-rollback --device $LOOP finish" "$W/err" &&
  grep -qF "the swap file has been moved out of it" <<<"$out" || fail "the rollback did not say where the swap file stays: $out"
cp "$W/err" "$W/err0"
out=$(T status)
grep -qF "The swap file stays in $k/swap/swapfile." <<<"$out" && grep -qF "deleting $k would delete it too" <<<"$out" ||
  fail "status does not say that $k holds the swap file: $out"
if T finish --yes >/dev/null 2>"$W/err"; then fail "finish moved the swap subvolume into a folder that is not empty"; fi
grep -qF "the swap file stays in $k: @/swap has something else in it" "$W/err" || fail "finish with a file in /swap: $(cat "$W/err")"
[[ $(stat -c %i "$b/swap") == 256 && ! -e $m/@/swap/swap ]] || fail "finish moved something while /swap held a file"
$SUDO rm "$m/@/swap/leftover"
out=$(T finish --dry-run) && [[ $(stat -c %i "$b/swap") == 256 ]] || fail "finish --dry-run: $out"
grep -qF "1. the swap file, from $k" <<<"$out" || fail "finish --dry-run does not say what it would move: $out"
line=$(sed -n 's/^To move it: labyrinth-rollback //p' "$W/err0")
# shellcheck disable=SC2086 # the words of the command as status gives them
$SUDO "$TOOL" $line --yes >/dev/null || fail "'$line' did not move the swap subvolume"
[[ $(stat -c %i "$m/@/swap") == 256 && ! -e $b/swap && $(offset "$m") == "$OFF" ]] || fail "after finish"
out=$(T finish --yes) && [[ $out == *"nothing left to move"* ]] || fail "finish once nothing is left: $out"
out=$(T status)
if grep -qF "The swap file stays" <<<"$out"; then fail "status still says the swap file stays: $out"; fi
udisksctl unmount --no-user-interaction -b "$LOOP" >/dev/null
pass "a swap subvolume that cannot move: the rollback finishes, it and status say so, and finish moves it"

# a snapshot collection that cannot move: snapshot 5 holds a folder with a file in it where .snapshots is. The new system could
# not do without its snapshots, so the previous one is put back as it was, and the copy of the snapshot is gone.
m=$(udisksctl mount --no-user-interaction -b "$LOOP" | sed -n 's/.* at \(.*\)$/\1/p'); m=${m%.}
[[ -d $m/@ ]] || fail "could not mount the image's top level"
s=$m/@/.snapshots/5/snapshot
mkdir "$m/@/.snapshots/5"
info 5 "2026-10-27 10:00:00" "a file in .snapshots" >"$m/@/.snapshots/5/info.xml"
$SUDO btrfs subvolume snapshot "$m/@" "$s" >/dev/null && $SUDO rmdir "$s/.snapshots" && $SUDO mkdir "$s/.snapshots" &&
  $SUDO touch "$s/.snapshots/leftover" && echo snap5 | $SUDO tee "$s/etc/marker" >/dev/null ||
  fail "snapshot 5 with a file in .snapshots"
before=$(ls "$m"; cat "$m/@/etc/marker" "$m/@/.labyrinth-rollback")
sleep 1   # kept systems are named by the second
if T 5 --yes >/dev/null 2>"$W/err"; then fail "a rollback went through whose snapshot collection cannot move"; fi
grep -qF "the system was put back as it was" "$W/err" || fail "the snapshot collection cannot move: $(cat "$W/err")"
[[ $(ls "$m"; cat "$m/@/etc/marker" "$m/@/.labyrinth-rollback") == "$before" ]] ||
  fail "the snapshot collection cannot move: the systems are not as they were: $(ls "$m")"
for d in .snapshots swap; do
  [[ $(stat -c %i "$m/@/$d") == 256 ]] || fail "the snapshot collection cannot move: $d is not a subvolume in @"
done
[[ -f $m/@/.snapshots/5/info.xml && $(offset "$m") == "$OFF" ]] ||
  fail "the snapshot collection cannot move: the snapshots or the swap file's place changed"
pass "a snapshot collection that cannot move: the previous system is put back as it was, with its snapshots and swap file"

# LAB-273: snapshot 6 has no package database from its time: it mounts /var from elsewhere (among a comment in another encoding),
# or its folder is empty, as where a subvolume was, or a link leads into the system that runs. The refusal comes before the question and in a
# dry run, too. /opt from elsewhere is said, and no more.
s=$m/@/.snapshots/6/snapshot
mkdir "$m/@/.snapshots/6"
info 6 "2026-10-27 11:00:00" "var apart" >"$m/@/.snapshots/6/info.xml"
$SUDO btrfs subvolume snapshot "$m/@" "$s" >/dev/null && $SUDO cp "$s/etc/fstab" "$s/etc/fstab.was" || fail "snapshot 6"
before=$(ls "$m"; cat "$m/@/etc/marker" "$m/@/.labyrinth-rollback")
refused_6() { # WHAT, and how the reason begins
  local how
  for how in --dry-run --yes; do
    if T 6 "$how" >/dev/null 2>"$W/err"; then fail "a rollback $how went through to a snapshot without a package database: $1"; fi
    grep -qF "restore point 6 $2" "$W/err" && grep -qF "A newer restore point might have one" "$W/err" || fail "$1, $how: $(cat "$W/err")"
  done
  [[ $(ls "$m"; cat "$m/@/etc/marker" "$m/@/.labyrinth-rollback") == "$before" ]] || fail "$1: something was changed: $(ls "$m")"
}
printf '# f\xfcr /var\n/dev/mapper/labyrinth-var /var ext4 noatime 0 2\n' | $SUDO tee -a "$s/etc/fstab" >/dev/null
refused_6 "/var apart" "has no package database from its time: it mounts /var from elsewhere"
echo "/dev/mapper/labyrinth-opt /opt ext4 noatime 0 2" | $SUDO cat "$s/etc/fstab.was" - | $SUDO tee "$s/etc/fstab" >/dev/null
out=$(T 6 --dry-run) && grep -qF "What restore point 6 has in /opt is mounted from elsewhere, so it stays as it is now" <<<"$out" || fail "/opt apart: $out"
$SUDO rmdir "$s/var/lib/pacman/local/"filesystem-*
refused_6 "an empty database" "has no package database."
$SUDO rm -r "$s/var/lib/pacman" && $SUDO ln -s "$m/@/var/lib/pacman" "$s/var/lib/pacman"
refused_6 "a link" "has no package database."
# (the system has it in a subvolume of its own, without a line in fstab: no newer snapshot has it either, and none is spoken of)
p=$m/@/var/lib/pacman
$SUDO mv "$p" "$p.was" && $SUDO btrfs subvolume create "$p" >/dev/null && $SUDO cp -a "$p.was/." "$p/" || fail "a subvolume for the database"
if T 6 --dry-run >/dev/null 2>"$W/err"; then fail "a rollback to a snapshot whose package database is in a subvolume of its own"; fi
if ! grep -qF "restore point 6 has no package database." "$W/err" || grep -qF "newer restore point" "$W/err"; then fail "a nested subvolume: $(cat "$W/err")"; fi
$SUDO btrfs subvolume delete "$p" >/dev/null && $SUDO mv "$p.was" "$p" || fail "the database back in the system"
$SUDO btrfs subvolume delete "$s" >/dev/null && rm -r "$m/@/.snapshots/6" || fail "snapshot 6 taken away again"
pass "a snapshot without a package database from its time: a rollback to it is refused with the reason, and nothing is changed"

# what could not go back when a rollback failed stays in its copy, @labyrinth-rollback-next (made by hand here): status names it
# and says that deleting the copy would delete it, the next rollback does not delete it, and finish moves it into @
x=@labyrinth-rollback-next
$SUDO btrfs subvolume snapshot "$m/@" "$m/$x" >/dev/null && $SUDO rmdir "$m/$x/.snapshots" "$m/$x/swap" &&
  $SUDO mv -T "$m/@/swap" "$m/$x/swap" || fail "could not make $x"
if T 1 --yes >/dev/null 2>"$W/err"; then fail "a rollback went over a $x that holds the swap file"; fi
grep -qF "the unfinished copy of an earlier rollback; nothing was changed" "$W/err" && [[ -f $m/$x/swap/swapfile ]] ||
  fail "a rollback while $x holds the swap file: $(cat "$W/err")"
$SUDO mv -T "$m/@/.snapshots" "$m/$x/.snapshots" || fail "could not move the snapshot collection into $x"
out=$(T status)
grep -qF "The collection of restore points stays in $x/.snapshots." <<<"$out" && grep -qF "The swap file stays in $x/swap/swapfile." <<<"$out" &&
  grep -qF "deleting $x would delete them all too" <<<"$out" && grep -qF "deleting $x would delete it too" <<<"$out" ||
  fail "status does not say what $x holds: $out"
if T 1 --yes >/dev/null 2>"$W/err"; then fail "a rollback went through without a snapshot collection"; fi
grep -qF "The collection of restore points is in $x: 'labyrinth-rollback " "$W/err" || fail "no snapshots, and not where they are: $(cat "$W/err")"
T finish --yes >/dev/null || fail "finish did not empty $x"
for d in .snapshots swap; do
  [[ $(stat -c %i "$m/@/$d") == 256 && ! -e $m/$x/$d ]] || fail "after finish $d is not in @"
done
[[ $(offset "$m") == "$OFF" ]] || fail "after finish: resume offset $(offset "$m"), was $OFF"
out=$(T status)
if grep -qF " stays in " <<<"$out"; then fail "status still says that something stays: $out"; fi
sleep 1   # kept systems are named by the second
T 1 --yes >/dev/null || fail "rollback after $x was emptied"
[[ ! -e $m/$x && $(cat "$m/@/etc/marker") == snap1 ]] || fail "the emptied $x is still there, or snapshot 1 is not the system"
pass "what stayed in $x: status names it, no rollback deletes it, and finish moves it into @"

# the system that this last one set aside is deleted: an undo takes the one before it, and says so before it asks
last=$(sed 's/.*; previous system: //' "$m/@/.labyrinth-rollback")
out=$(T undo --dry-run)
if grep -qF "isn't there anymore" <<<"$out" || ! grep -qF "Put back $last as the system" <<<"$out"; then fail "undo: $out"; fi
# (LAB-273: with the package database of both mounted from elsewhere, it says whose that one is)
if grep -qF "package database" <<<"$out"; then fail "undo speaks of a package database that each system has in itself: $out"; fi
for d in @ "$last"; do
  $SUDO cp "$m/$d/etc/fstab" "$m/$d/etc/fstab.was" && echo "UUID=v /var ext4 defaults 0 2" | $SUDO tee -a "$m/$d/etc/fstab" >/dev/null
done
out=$(T undo --dry-run)
grep -qF "Both systems use the same package database, because /var is mounted from elsewhere" <<<"$out" &&
  grep -qF "Can't check whether $last has everything it needs to start" <<<"$out" && ! grep -qF "might not start" <<<"$out" || fail "undo, /var apart: $out"
# (each has one of its own: nothing is said of the present one's)
$SUDO sed -i 's/^UUID=v /UUID=w /' "$m/@/etc/fstab"
out=$(T undo --dry-run)
if grep -qF "use the same package database" <<<"$out" || ! grep -qF "needs to start: its package database is on /var" <<<"$out"; then fail "undo, two of /var: $out"; fi
for d in @ "$last"; do $SUDO mv "$m/$d/etc/fstab.was" "$m/$d/etc/fstab"; done
$SUDO btrfs subvolume delete "$m/$last" >/dev/null || fail "could not delete $last"
out=$(T undo --dry-run)
grep -qF "$last, which the last rollback set aside, isn't there anymore. $k is an older one." <<<"$out" &&
  grep -qF "Put back $k as the system" <<<"$out" || fail "undo once $last is deleted: $out"
udisksctl unmount --no-user-interaction -b "$LOOP" >/dev/null
pass "an undo that can only take an older system says so"

# ---- on systemd-boot. The boot files are on a vfat /boot outside the subvolumes: a rollback and its undo make the ones of the
# system that starts next from its own files (a unified kernel image from its stub, kernel, start-up image, os-release and command
# line, and its kernel copy where its preset has that on /boot, as the snapshots' has), and nothing of the replaced ones stays.
# Both refuse a system that could not start. When the present system has Secure Boot keys, the next one gets a copy of them and signs
# its images with it; one that cannot sign (it has no sbctl here) changes nothing. The systems' /etc/fstab names the vfat image's own loop device, so nothing else is ever mounted as
# their /boot. The vfat image is written before it is attached and read back after each run, both as the user (mtools); the images
# have no keeper, whose run the tool then says it could not make.
STUB=/usr/lib/systemd/boot/efi/linuxx64.efi.stub
secure=$(od -An -tu1 -j4 -N1 /sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c 2>/dev/null) || true
if [[ ! -f $STUB || ${secure// /} == 1 ]] || ! command -v mcopy >/dev/null || ! command -v arch-chroot >/dev/null ||
  ! command -v python3 >/dev/null
then
  skip "systemd-boot: needs systemd's stub ($STUB), mtools, arch-chroot and python3, and Secure Boot off"
  echo "all passed"
  exit 0
fi
export MTOOLS_SKIP_CHECK=1
B=$W/boot.img
truncate -s 64M "$B" && mkfs.fat -F 32 -n RBBOOT "$B" >/dev/null && mmd -i "$B" ::/EFI ::/EFI/Linux ::/loader ||
  fail "could not make the vfat image"
bput() { printf '%s' "$2" >"$W/f" && mcopy -i "$B" "$W/f" "::/$1"; }
bfiles() { mdir -/ -b -i "$B" ::/ | grep -v '/$' | sed 's|^::/||' | LC_ALL=C sort; }   # every file on it, by path
bget() { mcopy -n -i "$B" "::/$1" "$W/got" 2>/dev/null && cat "$W/got"; }
bkernel() { bget "$1" >/dev/null && tail -c +$(($(stat -c %s "$STUB") + 1)) "$W/got"; }   # which one it is (as sd_system makes it)
bstate() { local f; for f in $(bfiles); do bget "$f" >/dev/null && printf '%s %s\n' "$f" "$(md5sum <"$W/got")"; done; }
bput EFI/Linux/labyrinth-linux-cachyos.efi "image of before"
bput EFI/Linux/labyrinth-linux-cachyos-lts.efi "lts image of before"
bput EFI/Linux/arch-linux.efi "another system's"
CONF="preferred labyrinth-linux-cachyos-lts.efi"   # (comes before what somebody chose in the menu of this computer)
bput loader/loader.conf "$CONF"
BLOOP=$(udisksctl loop-setup --no-user-interaction -f "$B" | grep -o '/dev/loop[0-9]*')
[[ -b $BLOOP ]] || fail "no loop device for the vfat image"
udisksctl unmount --no-user-interaction -b "$BLOOP" >/dev/null 2>&1 || true   # in case something mounted it

# a system that starts through systemd-boot at DIR, with the kernels given as package=version
sd_system() {
  local d=$1 kv base ver
  shift
  mkdir -p "$d/etc/kernel" "$d/usr/lib/initcpio/labyrinth" "$d/var/lib/labyrinth/boot" "$d"/{boot,proc,sys,dev,run,tmp}
  echo "quiet root=UUID=1 rootflags=subvol=@ rw" >"$d/etc/kernel/cmdline"
  printf 'NAME="Labyrinth OS"\nID=labyrinth\n' >"$d/etc/os-release"
  printf '%s /boot vfat umask=0077 0 2\n' "$BLOOP" >"$d/etc/fstab"
  cp "$STUB" "$d/usr/lib/initcpio/labyrinth/"
  packages "$d"
  for kv in "$@"; do
    base=${kv%%=*} ver=${kv#*=}
    mkdir -p "$d/usr/lib/modules/$ver"
    echo "$base" >"$d/usr/lib/modules/$ver/pkgbase"
    # (a rollback takes a whole program and a whole start-up image only: the stub, and an archive, with these words in them)
    { cat "$STUB" && printf 'kernel %s' "$ver"; } >"$d/usr/lib/modules/$ver/vmlinuz"
    printf 'image of %s %s' "$base" "$ver" >"$W/init"
    bsdtar -C "$W" --format newc -cf "$d/var/lib/labyrinth/boot/initramfs-$base.img" init
  done
}
R2=$W/root2
sd_system "$R2/@" linux-cachyos=6.19.0-1-cachyos linux-cachyos-lts=6.12.9-1-lts
echo current >"$R2/@/etc/marker"
for n in 1 2 3; do
  s=$R2/@/.snapshots/$n/snapshot
  sd_system "$s" "linux-cachyos=6.18.$n-1-cachyos"
  mkdir -p "$s/.snapshots" "$s/etc/mkinitcpio.d"
  # from before labyrinth-boot-keeper made the images: mkinitcpio read the kernel's version from a copy on /boot
  printf '%s\n' 'ALL_kver="/boot/vmlinuz-linux-cachyos"' "PRESETS=('default')" \
    'default_image="/var/lib/labyrinth/boot/initramfs-linux-cachyos.img"' \
    'default_uki="/boot/EFI/Linux/labyrinth-linux-cachyos.efi"' >"$s/etc/mkinitcpio.d/linux-cachyos.preset"
  echo "snap$n" >"$s/etc/marker"
  mkdir -p "$s/var/lib/pacman" && : >"$s/var/lib/pacman/db.lck"   # taken while pacman held its lock, as those around a change are
  info "$n" "2026-12-1$n 10:00:00" "pacman -Syu" >"$R2/@/.snapshots/$n/info.xml"
done
mkdir -p "$R2/@/.snapshots/2/snapshot/var/lib/sbctl/keys/db"   # Secure Boot keys of its own, from before they were in no snapshot
echo old >"$R2/@/.snapshots/2/snapshot/var/lib/sbctl/keys/db/db.key"
truncate -s 200 "$R2/@/.snapshots/3/snapshot/var/lib/labyrinth/boot/initramfs-linux-cachyos.img"   # without its end
truncate -s 300M "$W/sd.img"
mkfs.btrfs -q -L RBSDTEST --rootdir "$R2" -u rw:@ -u rw:@/.snapshots -u ro:@/.snapshots/1/snapshot \
  -u ro:@/.snapshots/2/snapshot -u ro:@/.snapshots/3/snapshot "$W/sd.img" >/dev/null
LOOP2=$(udisksctl loop-setup --no-user-interaction -f "$W/sd.img" | grep -o '/dev/loop[0-9]*')
[[ -b $LOOP2 ]] || fail "no loop device for the systemd-boot image"
udisksctl unmount --no-user-interaction -b "$LOOP2" >/dev/null 2>&1 || true
T2() { $SUDO "$TOOL" --device "$LOOP2" "$@"; }
look2() { # as look, on the systemd-boot image
  local m; m=$(udisksctl mount --no-user-interaction -b "$LOOP2" | sed -n 's/.* at \(.*\)$/\1/p'); m=${m%.}
  "$@" "$m"; local rc=$?
  udisksctl unmount --no-user-interaction -b "$LOOP2" >/dev/null
  return $rc
}
kept() { look2 bash -c 'b=$(compgen -G "$1/$0*" | head -1); echo "${b##*/}"' "$1"; }   # the kept system named PREFIX*
listed() { # the list of the system that starts next has the image of each of these kernels as it is on /boot, and no other one but
  # those that had to go, which are gone ("- -", until the keeper has run)
  local base list uki gone; list=$(look2 bash -c '$0 cat "$1/@/var/lib/labyrinth/boot/images.list"' "$SUDO"); LISTED=$list
  gone=$(sed -n 's#^- - /boot/##p' <<<"$list")
  for uki in $gone; do ! bget "$uki" >/dev/null || return 1; done
  [[ $(grep -c '^[0-9a-f]' <<<"$list") == "$#" ]] || return 1
  for base; do
    uki=EFI/Linux/labyrinth-$base.efi
    bget "$uki" >/dev/null && grep -qE "^$(sha256sum <"$W/got" | cut -d' ' -f1) [0-9:.]+ /boot/$uki$" <<<"$list" || return 1
  done
}

before=$(bstate)
out=$(T2 1 --dry-run)
files="boot files replace the ones on /boot: made from its own kernels"
grep -qF "4. its $files (linux-cachyos 6.18.1-1-cachyos) and not signed, since there are no Secure Boot keys" <<<"$out" ||
  fail "systemd-boot: dry run: $out"
out=$(T2 2 --dry-run)
grep -qF "and not signed, since there are no Secure Boot keys" <<<"$out" ||
  fail "systemd-boot: dry run of snapshot 2, whose keys are not the present ones: $out"
# the present system gets keys, in a subvolume of their own as an install has them
look2 bash -c 'k="$1/@/var/lib/sbctl"; $0 mkdir -p "${k%/*}" && $0 btrfs -q subvolume create "$k" && $0 mkdir -p "$k/keys/db" &&
  $0 tee "$k/keys/db/db.key" <<<key >/dev/null' "$SUDO"
out=$(T2 2 --dry-run)
grep -qF "and signed with the Secure Boot keys" <<<"$out" || fail "systemd-boot: dry run with keys: $out"
[[ $(bstate) == "$before" ]] || fail "systemd-boot: a dry run changed /boot"
pass "systemd-boot: the dry run names the kernels and whether their images are signed"

# snapshot 3's start-up image is half written: the plan is refused before any question
if out=$(T2 3 --dry-run 2>&1) || T2 3 --yes >/dev/null 2>"$W/err"; then fail "systemd-boot: a snapshot that cannot start is taken: $out"; fi
why="restore point 3 can't start: linux-cachyos: its startup image isn't complete, or can't be unpacked here; nothing was changed"
grep -qF "$why" <<<"$out" && grep -qF "$why" "$W/err" || fail "systemd-boot: a snapshot that cannot start: $out $(cat "$W/err")"
[[ $(bstate) == "$before" ]] || fail "systemd-boot: a refused rollback changed /boot"
pass "systemd-boot: a snapshot whose start-up image is not whole is refused before the question"

if T2 2 --yes >/dev/null 2>"$W/err"; then fail "systemd-boot: a rollback whose images could not be signed went through"; fi
grep -qF "nothing was changed" "$W/err" || fail "systemd-boot: a failed signing: $(cat "$W/err")"
[[ $(bstate) == "$before" ]] || fail "systemd-boot: a failed signing changed /boot: $(bfiles)"
look2 bash -c '[[ $(cat "$0/@/etc/marker") == current && $(stat -c %i "$0/@/.snapshots") == 256 ]] &&
  ! compgen -G "$0/@broken-*" >/dev/null && [[ ! -e $0/@labyrinth-rollback-next ]]' ||
  fail "systemd-boot: a failed signing changed the systems, or left its copy of the snapshot"
look2 bash -c 'k="$1/@/var/lib/sbctl"; [[ $($0 cat "$k/keys/db/db.key") == key ]] && $0 btrfs -q subvolume delete "$k"' "$SUDO" ||
  fail "systemd-boot: a failed signing took the present system's keys"
pass "systemd-boot: when its images cannot be signed, nothing changes: the system, its subvolumes, its keys and /boot are as they were"

T2 1 --yes >"$W/out" 2>"$W/err" || fail "systemd-boot: rollback to 1: $(cat "$W/err")"
grep -qF "labyrinth-boot-keeper sync didn't work" "$W/err" || fail "systemd-boot: the keeper's run is not said: $(cat "$W/err")"
grep -qF "Its boot files are in place, made from its own kernels (linux-cachyos 6.18.1-1-cachyos)" "$W/out" ||
  fail "systemd-boot: rollback: $(cat "$W/out")"
k=$(kept @broken-)
[[ $k == @broken-* ]] || fail "systemd-boot: no system was set aside"
look2 bash -c '[[ $(cat "$0/@/etc/marker") == snap1 && $(stat -c %i "$0/@/.snapshots") == 256 ]]' ||
  fail "systemd-boot: snapshot 1 is not the system, or the snapshot collection did not move into it"
look2 bash -c '[[ ! -e $0/@/var/lib/pacman/db.lck && -f $0/@/.snapshots/1/snapshot/var/lib/pacman/db.lck ]]' ||
  fail "systemd-boot: pacman's lock is in the new system, or gone from the snapshot"
bget EFI/Linux/labyrinth-linux-cachyos.efi >/dev/null || fail "systemd-boot: no image after the rollback"
[[ $(head -c 2 "$W/got") == MZ ]] && grep -qaF "kernel 6.18.1-1-cachyos" "$W/got" &&
  grep -qaF "image of linux-cachyos 6.18.1-1-cachyos" "$W/got" && grep -qaF "rootflags=subvol=@ rw" "$W/got" ||
  fail "systemd-boot: the image is not snapshot 1's own"
[[ $(bkernel vmlinuz-linux-cachyos) == "kernel 6.18.1-1-cachyos" ]] || fail "systemd-boot: the kernel copy is not snapshot 1's"
want="EFI/Linux/arch-linux.efi
EFI/Linux/labyrinth-linux-cachyos.efi
loader/loader.conf
vmlinuz-linux-cachyos"
[[ $(bfiles) == "$want" ]] || fail "systemd-boot: /boot after the rollback: $(bfiles)"
# (the snapshot's preset has mkinitcpio make the image, and nobody would write that down)
listed || fail "systemd-boot: the list of the new system is not what lies on /boot: $LISTED"
pass "systemd-boot: rollback: snapshot 1's own image and kernel copy, none for the kernel it lacks, and nothing else is left on /boot"
pass "systemd-boot: rollback: pacman's lock from the snapshot is not in the new system; the snapshot keeps it"

# the system set aside cannot start from its own files any more: the undo is refused, and says where an earlier version kept others.
# (the kernel that its menu starts by itself. That is known once its /boot is mounted; before the question this computer's own menu
# can say the same)
lts=var/lib/labyrinth/boot/initramfs-linux-cachyos-lts.img
top2() { look2 bash -c 'm=$2; '"$1" "$SUDO" "$k"; }   # COMMAND on the systemd-boot image, its top at $m; $0: sudo, $1: the kept system
top2 '$0 mv "$m/$1/'$lts'" "$m/$1/'$lts'.away"' || fail "could not take a start-up image away"
why="linux-cachyos-lts: no startup image at /$lts; nothing was changed"
refused_undo() { # its message is one of two beginnings, WHY and then $1; nothing has changed
  before=$(bstate)
  if T2 undo --yes >/dev/null 2>"$W/err"; then fail "systemd-boot: an undo to a system that cannot start went through"; fi
  grep -qxF -e "labyrinth-rollback: couldn't make its boot files: $why$1" -e "labyrinth-rollback: $k can't start: $why$1" "$W/err" ||
    fail "systemd-boot: refused undo: $(cat "$W/err")"
  [[ $(bstate) == "$before" && $(kept @broken-) == "$k" ]] || fail "systemd-boot: a refused undo changed something: $(bfiles)"
}
refused_undo ""
mmd -i "$B" ::/rollback "::/rollback/$k" && bput "rollback/$k/labyrinth-linux-cachyos.efi" "what an earlier version kept"
refused_undo ". Its old boot files are still in /boot/rollback/$k (see the recovery guide)"
mdeltree -i "$B" ::/rollback
top2 '$0 mv "$m/$1/'$lts'.away" "$m/$1/'$lts'"' || fail "could not put the start-up image back"
pass "systemd-boot: an undo to a system that lacks a start-up image is refused, with the place of the boot files it had"

T2 undo --yes >"$W/out" 2>"$W/err" || fail "systemd-boot: undo: $(cat "$W/err")"
grep -qF "made from its own kernels (linux-cachyos 6.19.0-1-cachyos, linux-cachyos-lts 6.12.9-1-lts)" "$W/out" ||
  fail "systemd-boot: undo: $(cat "$W/out")"
a=$(kept @rolled-back-)
[[ $a == @rolled-back-* ]] || fail "systemd-boot: the rolled-back system was not set aside"
look2 bash -c '[[ $(cat "$0/@/etc/marker") == current ]] && ! compgen -G "$0/@broken-*" >/dev/null' ||
  fail "systemd-boot: undo did not put the previous system back"
want="EFI/Linux/arch-linux.efi
EFI/Linux/labyrinth-linux-cachyos-lts.efi
EFI/Linux/labyrinth-linux-cachyos.efi
loader/loader.conf"
[[ $(bfiles) == "$want" ]] || fail "systemd-boot: /boot after the undo: $(bfiles)"
for kv in linux-cachyos=6.19.0-1-cachyos linux-cachyos-lts=6.12.9-1-lts; do
  base=${kv%%=*} ver=${kv#*=}
  bget "EFI/Linux/labyrinth-$base.efi" >/dev/null && grep -qaF "kernel $ver" "$W/got" && grep -qaF "image of $base $ver" "$W/got" ||
    fail "systemd-boot: undo: the image of $base is not the system's own"
done
listed linux-cachyos linux-cachyos-lts || fail "systemd-boot: undo: the list of the system is not what lies on /boot: $LISTED"
[[ $(bget EFI/Linux/arch-linux.efi) == "another system's" && $(bget loader/loader.conf) == "$CONF" ]] ||
  fail "systemd-boot: what is not the system's has changed"
fsck.fat -n "$B" >"$W/out" || fail "systemd-boot: the file check of /boot finds a fault: $(cat "$W/out")"
pass "systemd-boot: undo makes both kernels' images from the system's own, the kernel copy goes, and /boot is without a fault"

# one at a time: the second one would delete the copy of the first
before=$(bstate)
if $SUDO flock /run/labyrinth-rollback.lock "$TOOL" --device "$LOOP2" 1 --yes >/dev/null 2>"$W/err"; then fail "two rollbacks at once"; fi
grep -qF "another labyrinth-rollback is running" "$W/err" && [[ $(bstate) == "$before" ]] || fail "two rollbacks at once: $(cat "$W/err")"
pass "a second rollback at the same time is refused"

# the present system has lost the file that says how it starts, as a broken one can: the boot files change all the same, and since
# it could not start from what it has, no undo is promised
top2 '$0 mv "$m/@/etc/kernel/cmdline" "$m/@/etc/kernel/away"' || fail "could not take the command line away"
out=$(T2 1 --dry-run)
top2 '$0 mv "$m/@/etc/kernel/away" "$m/@/etc/kernel/cmdline"' || fail "could not put the command line back"
grep -qF "4. its $files" <<<"$out" && grep -qF "You can't undo this afterwards: the current system is from before" <<<"$out" ||
  fail "systemd-boot: a system without a command line: $out"
pass "systemd-boot: a system that has lost its command line gets the snapshot's boot files, and hears that there is no undo"

# at a terminal, as a person runs it: KEYS are typed when it asks, with a | between those for one question and for the next. What it
# says, and its exit code; 99 when it stands still
at_terminal() {   # (as root from the start: sudo would ask for the password again at a new terminal)
  $SUDO python3 - "$@" <<'END'
import os, pty, select, signal, sys, time
keys, argv = sys.argv[1].encode().decode("unicode_escape").encode().split(b"|"), sys.argv[2:]
pid, terminal = pty.fork()
if pid == 0:
    os.execvp(argv[0], argv)
said, end = b"", time.monotonic() + 120
while time.monotonic() < end:
    if not select.select([terminal], [], [], 1)[0]:
        continue
    try:
        said += os.read(terminal, 4096)
    except OSError:  # nobody has it open any more
        break
    if keys and said.endswith((b"Type yes to go ahead: ", b"Type yes or no: ", b"Checking: ")):
        os.write(terminal, keys.pop(0))
else:
    print(said.decode(errors="replace"), flush=True)
    os.kill(pid, signal.SIGKILL)
    os._exit(99)
print(said.decode(errors="replace"))
sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))
END
}
mounts() { findmnt -rn -S "$LOOP2" -o TARGET; find /run -maxdepth 1 -type d -name 'labyrinth-rollback*'; }

# what it says cannot be written, as when nobody reads the pipe any more: it ends as always, and nothing stays mounted
had=$(mounts)
for c in list status "1 --dry-run" --help; do
  # shellcheck disable=SC2086 # the words of one command
  T2 $c >/dev/full 2>"$W/err" || fail "$c when its output cannot be written: $(cat "$W/err")"
done
[[ $(mounts) == "$had" ]] || fail "still mounted: $(mounts)"
pass "output that cannot be written stops nothing, and nothing stays mounted"
# another program looks at the partition just then, so umount refuses: it is detached all the same
mkdir "$W/busy"
# shellcheck disable=SC2016 # the stand-in's own words
printf '#!/bin/sh\ncase " $* " in *" -l "*) exec /usr/bin/umount "$@" ;; esac\nexit 32\n' >"$W/busy/umount"
chmod +x "$W/busy/umount"
$SUDO env PATH="$W/busy:$PATH" "$TOOL" --device "$LOOP2" list >/dev/null || fail "list while another program uses the partition"
[[ $(mounts) == "$had" ]] || fail "still mounted after another program used it: $(mounts)"
pass "a partition that another program uses does not stay mounted"
before=$(bstate) had=$(mounts)
rc=0; out=$(at_terminal '\x03' "$TOOL" --device "$LOOP2" 1) || rc=$?
[[ $rc == 1 && $out == *"stopped; nothing was changed"* && $(bstate) == "$before" ]] || fail "Ctrl+C at the question ($rc): $out"
[[ $(mounts) == "$had" ]] || fail "Ctrl+C at the question left something behind: $(mounts)"
pass "Ctrl+C at the question ends it, and the partition is not mounted any more"

# its /boot was in use when the power went (the dirty bit is set) and is not mounted: it gets the file check of a start first. The
# kernel leaves the bit as it finds it, so it is gone only when that check has run
dirty() { od -An -tu1 -j65 -N1 "$B" | tr -d ' '; }
printf '\1' | dd of="$B" bs=1 seek=65 conv=notrunc status=none
grep -qF "/boot isn't mounted, so it's checked first" <<<"$(T2 1 --dry-run)" && [[ $(dirty) == 1 ]] ||
  fail "systemd-boot: the plan does not name the file check, or a dry run made it"
sleep 1   # kept systems are named by the second
rc=0; out=$(at_terminal 'yes\n' "$TOOL" --device "$LOOP2" 1) || rc=$?
[[ $rc == 0 && $out == *"Automatically removing dirty bit"* && $out == *"Until then, you can use it to go back."* ]] ||
  fail "systemd-boot: a rollback at a terminal ($rc): $out"
[[ $(dirty) == 0 && $(bkernel vmlinuz-linux-cachyos) == "kernel 6.18.1-1-cachyos" ]] ||
  fail "systemd-boot: a rollback at a terminal: /boot is not snapshot 1's, or was not checked"
pass "systemd-boot: at a terminal, a /boot that is not mounted gets the file check of a start before the rollback writes to it"

# mounted somewhere, it is in use, and a check that repairs would do harm
sleep 1   # kept systems are named by the second
udisksctl mount --no-user-interaction -b "$BLOOP" >/dev/null || fail "could not mount the vfat image"
rc=0; out=$(T2 undo --yes 2>&1) || rc=$?
udisksctl unmount --no-user-interaction -b "$BLOOP" >/dev/null || fail "the vfat image is still in use"
[[ $rc == 0 && $out != *"fsck.fat"* && $(bfiles) == "$want" ]] || fail "systemd-boot: an undo while /boot is mounted elsewhere ($rc): $out"
fsck.fat -n "$B" >"$W/out" || fail "systemd-boot: the file check of /boot finds a fault: $(cat "$W/out")"
pass "systemd-boot: a /boot that is mounted elsewhere is not repaired while it is in use"

# ---- labyrinth-rescue: the boot loader of such a system repaired, its two partitions on one disk as in a computer. What runs inside
# the system is a stand-in (arch-chroot), and so is efibootmgr: the firmware's list of this computer is neither read nor written.
# fsck.fat is the real one behind a stand-in that writes down how it is called.
RESCUE=${RESCUE:-$(dirname "$TOOL")/labyrinth-rescue}
if [[ ! -x $RESCUE || ! -d /sys/firmware/efi ]] || ! command -v sfdisk >/dev/null; then
  skip "labyrinth-rescue: needs the program ($RESCUE), sfdisk, and a computer that started through UEFI"
  echo "all passed"
  exit 0
fi
PC=$W/pc.img
truncate -s 400M "$PC" && truncate -s 300M "$W/pcroot.img" && truncate -s 64M "$W/pcboot.img"
printf 'label: gpt\nstart=1MiB, size=64MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B\nstart=65MiB, size=300MiB\n' |
  sfdisk -q "$PC" || fail "rescue: no partitions"
mkfs.fat -F 32 -i 1ABE1BED "$W/pcboot.img" >/dev/null
R3=$W/root3 program=/usr/lib/systemd/boot/efi/systemd-bootx64.efi
sd_system "$R3/@" linux-cachyos=6.19.0-1-cachyos
echo "UUID=1ABE-1BED /boot vfat umask=0077 0 2" >"$R3/@/etc/fstab"
mkdir -p "$R3/@/.snapshots" "$R3/@${program%/*}" && cp "$program" "$R3/@$program"   # (one that is not whole is not installed)
for f in modules.dep modules.dep.bin modules.alias.bin modules.softdep modules.devname; do
  echo listed >"$R3/@/usr/lib/modules/6.19.0-1-cachyos/$f"
done
mkfs.btrfs -q --rootdir "$R3" -u rw:@ -u rw:@/.snapshots "$W/pcroot.img" >/dev/null
dd if="$W/pcboot.img" of="$PC" bs=1M seek=1 conv=notrunc status=none
dd if="$W/pcroot.img" of="$PC" bs=1M seek=65 conv=notrunc,sparse status=none
B=$PC@@1M   # what bput, bfiles and bget read and write
bput keep.txt "a file of somebody's"
PLOOP=$(udisksctl loop-setup --no-user-interaction -f "$PC" | grep -o '/dev/loop[0-9]*')
$SUDO udevadm settle
[[ -b ${PLOOP}p1 && -b ${PLOOP}p2 ]] || fail "rescue: no loop device with partitions"
for n in 1 2; do udisksctl unmount --no-user-interaction -b "${PLOOP}p$n" >/dev/null 2>&1 || true; done
mkdir "$W/stick"
cat >"$W/stick/fsck.fat" <<END
#!/bin/sh
echo "fsck.fat \$*" >>'$W/calls'
if [ "\$1" = -a ] && [ -e '$W/slow' ]; then printf 'Checking: '; sleep 1; fi
/usr/bin/fsck.fat "\$@"; rc=\$?
echo "fsck.fat ended" >>'$W/calls'
exit \$rc
END
cat >"$W/stick/arch-chroot" <<END
#!/bin/sh
root=\$1; shift
echo "inside: \$*" >>'$W/calls'
[ "\$1" != bootctl ] || install -D "\$root$program" "\$root/boot/EFI/systemd/systemd-bootx64.efi"
END
printf '#!/bin/sh\n' >"$W/stick/efibootmgr"
chmod +x "$W/stick"/*
dirty() { od -An -tu1 -j$((1048576 + 65)) -N1 "$PC" | tr -d ' '; }
in_use_when_the_power_went() { printf '\1' | dd of="$PC" bs=1 seek=$((1048576 + 65)) conv=notrunc status=none; }
rescue() { : >"$W/calls"; rc=0; out=$(at_terminal "$1" env PATH="$W/stick:$PATH" "$RESCUE" --device "${PLOOP}p2") || rc=$?; }
closed() { [[ -z $(findmnt -rn -S "${PLOOP}p1" -o TARGET; findmnt -rn -S "${PLOOP}p2" -o TARGET) ]]; }

in_use_when_the_power_went
: >"$W/slow"
rescue 'yes\n|\x03'
rm "$W/slow"
# (one that was cut short would be done over: each one that began ended)
began=$(grep -cxF "fsck.fat -a ${PLOOP}p1" "$W/calls" || true)
[[ $rc == 130 && $began -gt 0 && $(<"$W/calls") == *$'\n'"fsck.fat ended" && $(dirty) == 0 &&
  $(grep -cxF "fsck.fat ended" "$W/calls") == "$(grep -cF "fsck.fat -" "$W/calls")" ]] ||
  fail "rescue: Ctrl+C while /boot is repaired ($rc): $out $(<"$W/calls")"
closed || fail "rescue: Ctrl+C left something mounted"
pass "labyrinth-rescue: Ctrl+C does not cut the repair of /boot's file system short, and ends the rescue after it"

in_use_when_the_power_went
rescue 'yes\n|yes\n|no\n|no\n|no\n'
[[ $rc == 0 && $(dirty) == 0 && $(grep -F "fsck.fat -" "$W/calls" | head -n 2) == "fsck.fat -n ${PLOOP}p1"$'\n'"fsck.fat -a ${PLOOP}p1" ]] || fail "rescue: the repair ($rc): $out"
for c in "bootctl install --esp-path=/boot" "efibootmgr -q -c -d $PLOOP -p 1" "labyrinth-boot-keeper preset" "mkinitcpio -P" \
  "labyrinth-boot-keeper sync"; do
  grep -qF "inside: $c" "$W/calls" || fail "rescue: $c was not run: $(<"$W/calls")"
done
[[ $(bget loader/loader.conf) == $'timeout menu-hidden\neditor no\ndefault labyrinth-linux-cachyos.efi' &&
  $(bfiles) == $'EFI/systemd/systemd-bootx64.efi\nkeep.txt\nloader/loader.conf' ]] || fail "rescue: /boot: $(bfiles)"
# (a file there is written only once this look has found no fault)
grep -qxF "fsck.fat -n /dev/block/$(stat -c %Hr:%Lr "${PLOOP}p1")" "$W/calls" || fail "rescue: loader.conf was written without a look at the file system: $(<"$W/calls")"
# (mkinitcpio is a stand-in here and made nothing. The system that this runs on is another one, and whole)
[[ $out == *"the system is still missing something"*"has no startup image of an installed kernel"* && $out != *"is repaired"* ]] || fail "rescue: the end: $out"
closed || fail "rescue: something is still mounted"
dd if="$PC" of="$W/pcboot.img" bs=1M skip=1 count=64 status=none
fsck.fat -n "$W/pcboot.img" >"$W/out" || fail "rescue: the file check of /boot finds a fault: $(<"$W/out")"
pass "labyrinth-rescue: /boot is checked, systemd-boot and loader.conf are written, and what the system still misses is said"

udisksctl mount --no-user-interaction -b "${PLOOP}p1" >/dev/null || fail "rescue: could not mount its /boot"
rescue 'yes\n|no\n|no\n|no\n|no\n'
udisksctl unmount --no-user-interaction -b "${PLOOP}p1" >/dev/null || fail "rescue: its /boot is still in use"
[[ $rc == 0 && $(<"$W/calls") != *"fsck.fat -a"* ]] || fail "rescue: /boot is mounted elsewhere ($rc): $out $(<"$W/calls")"
closed || fail "rescue: something is still mounted"
pass "labyrinth-rescue: a /boot that is mounted elsewhere is not repaired while it is in use"

# this system was rolled back, and the one from before that is kept: the rescue offers to undo it, first the plan, then a yes
top3() { # COMMAND at the top of that disk's btrfs; $0: sudo, $1: the kept system
  mkdir -p "$W/pctop" && $SUDO mount -o subvolid=5 "${PLOOP}p2" "$W/pctop" || return 1
  local rc=0; (cd "$W/pctop" && bash -c "$1" "$SUDO" "$k") || rc=$?
  $SUDO umount "$W/pctop" && return $rc
}
k=@broken-2026-12-30-120000
# (with no list of modules, which its start-up image would have to hold)
top3 '$0 btrfs -q subvolume snapshot @ "$1" && $0 rm "$1/usr/lib/modules/6.19.0-1-cachyos"/modules.* && $0 rmdir "$1/.snapshots" && $0 mkdir "$1/.snapshots" @log &&
  $0 tee "$1/etc/marker" <<<before >/dev/null && $0 tee @/.labyrinth-rollback <<<"from restore point 7 at 2026-12-30 12:00:00; previous system: $1" >/dev/null' ||
  fail "rescue: could not set a system aside"
rescue 'no\n|yes\n|no\n|no\n|no\n|no\n'
[[ $rc == 0 && $out == *"Undo that, so that $k, the system from before it"*"Put back $k as the system"*"Dry run: nothing was changed"* ]] ||
  fail "rescue: the plan of an undo ($rc): $out"
top3 '[[ -e $1 && ! -e @/etc/marker && ! -e @log/labyrinth-rollback.log ]]' || fail "rescue: a no to the plan changed something"
rescue 'no\n|yes\n|yes\n|no\n|no\n|no\n'
[[ $rc == 0 && $out == *"Done. Restart to go back to the system that was set aside."* && $out == *"Roll the system back to one of the restore points?"* ]] ||
  fail "rescue: the undo ($rc): $out"
top3 '[[ $(cat @/etc/marker) == before && ! -e $1 && ! -e @/.labyrinth-rollback && $(stat -c %i @/.snapshots) == 256 ]] &&
  grep -q " undo: $1 becomes the system again" @log/labyrinth-rollback.log && grep -q " undo done$" @log/labyrinth-rollback.log' ||
  fail "rescue: after the undo the system from before is not @, or its log does not have it"
closed || fail "rescue: something is still mounted"
pass "labyrinth-rescue: the last rollback is undone after its plan and a yes, and the log of the installed system has it"

before=$(bget EFI/systemd/systemd-bootx64.efi | sha256sum)
mkdir "$W/pcsystem" && $SUDO mount -o subvol=@ "${PLOOP}p2" "$W/pcsystem" && $SUDO truncate -s 20000 "$W/pcsystem$program" &&
  $SUDO umount "$W/pcsystem" || fail "rescue: could not cut systemd-boot's program short"
rescue 'yes\n|yes\n|no\n|no\n|no\n'
[[ $(<"$W/calls") != *"inside: bootctl"* && $(bget EFI/systemd/systemd-bootx64.efi | sha256sum) == "$before" &&
  $out == *"$program is damaged"* && $out != *"The boot loader is written again"* ]] || fail "rescue: a damaged program ($rc): $out $(<"$W/calls")"
closed || fail "rescue: something is still mounted"
pass "labyrinth-rescue: a systemd-boot that is cut short in the system does not replace the one on /boot"
echo "all passed"
