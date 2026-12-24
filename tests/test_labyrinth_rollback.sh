#!/usr/bin/env bash
# needs: root
# Tests labyrinth-rollback on a throwaway btrfs image with Labyrinth's layout (@, @home, @/.snapshots/N/snapshot, and @/swap
# with a hibernation swap file), never on a real disk. The image is built without root (mkfs.btrfs --rootdir) and attached
# with udisksctl; the tool, and btrfs, swapon and swapoff on the image's swap file, run as root through $SUDO (default sudo).
# Its last part does the same with a system that starts through systemd-boot, on a second btrfs image with a vfat image as its
# /boot (written and read as the user with mtools; it needs systemd's stub, mtools and arch-chroot, and is skipped without).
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
SWAPTOP=""   # the mounted top level while the image's swap file may be on
fail() { echo "FAIL: $*" >&2; exit 1; }
pass() { echo "ok - $*"; }
done_() {
  if [[ -n $SWAPTOP ]]; then   # a check stopped while the swap file was on: off again, wherever it is now
    for f in "$SWAPTOP"/@*/swap/swapfile; do $SUDO swapoff "$f" 2>/dev/null || true; done
  fi
  for d in "$LOOP" "$LOOP2" "$BLOOP"; do
    [[ -n $d ]] || continue
    udisksctl unmount --no-user-interaction -b "$d" >/dev/null 2>&1 || true
    udisksctl loop-delete --no-user-interaction -b "$d" >/dev/null 2>&1 || true
  done
  rm -rf "$W"
}
trap done_ EXIT

info() { printf '<?xml version="1.0"?>\n<snapshot>\n  <type>%s</type>\n  <num>%s</num>\n  <date>%s</date>\n  <description>%s</description>\n</snapshot>\n' "${4:-single}" "$1" "$2" "$3"; }

# the layout: the system now, two snapshots of it, a home; each snapshot has an empty folder where @'s nested subvolumes are
R=$W/root
mkdir -p "$R/@/etc" "$R/@/boot/grub/x86_64-efi" "$R/@home/user" "$R/@/.snapshots" "$R/@/swap"
echo current >"$R/@/etc/marker"
echo "/swap/swapfile none swap defaults,pri=1 0 0" >"$R/@/etc/fstab"   # where a hibernated system's image is looked for
echo grub-now >"$R/@/boot/grub/x86_64-efi/normal.mod"
echo "Sarina lives here" >"$R/@home/user/vault.md"
for n in 1 2; do
  s=$R/@/.snapshots/$n/snapshot
  mkdir -p "$s/etc" "$s/boot/grub/x86_64-efi" "$s/.snapshots" "$s/swap"
  echo "snap$n" >"$R/@/.snapshots/$n/snapshot/etc/marker"
  cp "$R/@/etc/fstab" "$s/etc/"
done
echo grub-now >"$R/@/.snapshots/1/snapshot/boot/grub/x86_64-efi/normal.mod"
echo grub-old >"$R/@/.snapshots/2/snapshot/boot/grub/x86_64-efi/normal.mod"   # grub-install ran after snapshot 2
# snap-pac takes a pre snapshot while pacman holds its lock, so snapshot 2 holds the lock file
mkdir -p "$R/@/.snapshots/2/snapshot/var/lib/pacman" && : >"$R/@/.snapshots/2/snapshot/var/lib/pacman/db.lck"
info 1 "2026-10-26 22:00:01" "timeline" >"$R/@/.snapshots/1/info.xml"
info 2 "2026-10-26 23:30:00" "before NVIDIA drivers" pre >"$R/@/.snapshots/2/info.xml"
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

out=$(T last-update --dry-run) || fail "last-update --dry-run: $out"
grep -q "Dry run: nothing was changed" <<<"$out" || fail "last-update --dry-run: $out"
grep -q "Snapshot 2 is the newest one from before a change of the packages" <<<"$out" || fail "last-update says which one: $out"
left=$(findmnt -rn -S "$LOOP" -o TARGET || true)
if [[ -n $left ]]; then xargs -r -d '\n' $SUDO umount <<<"$left"; fail "last-update left the partition mounted at $left"; fi
pass "last-update finds the snapshot from before the update and leaves nothing mounted"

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
  grep -q "from snapshot 2" "$m/@/.labyrinth-rollback" || { echo "no note"; return 1; }
}
look check_rolled || fail "after rollback"
pass "rollback: snapshot 2 is the system, the old one kept, snapshots moved, GRUB carried over, home untouched"
pass "rollback: pacman's lock from the snapshot is not in the new system; the snapshot keeps it"
pass "rollback: the swap subvolume moved into @, swapon takes its file, and the resume offset is the same"

out=$(T status)
grep -q "from snapshot 2" <<<"$out" && grep -q "@broken-" <<<"$out" || fail "status: $out"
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
grep -qF "is not hibernated" <<<"$out" || fail "discard-hibernation with no image: $out"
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
  echo "skip - could not mount @ through udisks to test a rollback while it is in use"
fi

# a snapshot, a rollback to it and the undo while the swap file is on, as on the running system. The snapshot is taken as
# snapper takes one, so it holds empty folders (inode 2) where .snapshots and swap are. The kernel renames a subvolume whose
# swap file is on (it refuses only to snapshot or delete one), so the file moves with the subvolume and stays on.
sleep 1   # kept systems are named by the second
SWAPTOP=$(udisksctl mount --no-user-interaction -b "$LOOP" | sed -n 's/.* at \(.*\)$/\1/p'); SWAPTOP=${SWAPTOP%.}
[[ -d $SWAPTOP/@ ]] || fail "could not mount the image's top level"
m=$SWAPTOP
$SUDO swapon "$m/@/swap/swapfile" || fail "swapon before the rollback"
mkdir "$m/@/.snapshots/3"
info 3 "2026-10-27 08:00:00" "with the swap file on" >"$m/@/.snapshots/3/info.xml"
$SUDO btrfs subvolume snapshot -r "$m/@" "$m/@/.snapshots/3/snapshot" >/dev/null || fail "snapshot of @ with the swap file on"
[[ $(stat -c %i "$m/@/.snapshots/3/snapshot/swap") == 2 ]] || fail "the snapshot has no empty folder in place of /swap"
before=$(cat "$m/@/etc/marker")
T 3 --yes >/dev/null || fail "rollback with the swap file on"
grep -q "from snapshot 3" "$m/@/.labyrinth-rollback" || fail "rollback to 3 with the swap file on: no note"
for d in .snapshots swap; do
  [[ $(stat -c %i "$m/@/$d") == 256 ]] || fail "rollback with the swap file on: $d is not a subvolume in @"
done
[[ $(offset "$m") == "$OFF" ]] || fail "rollback with the swap file on: resume offset $(offset "$m"), was $OFF"
T undo --yes >/dev/null || fail "undo with the swap file on"
[[ $(cat "$m/@/etc/marker") == "$before" && ! -e $m/@/.labyrinth-rollback ]] || fail "undo with the swap file on"
[[ $(stat -c %i "$m/@/swap") == 256 && $(offset "$m") == "$OFF" ]] ||
  fail "undo with the swap file on: the swap subvolume is not in @ or its resume offset changed"
# swapoff finds the swap area by the file: it works on @/swap/swapfile only if the file in use is that one
$SUDO swapoff "$m/@/swap/swapfile" || fail "the swap file in use is not the one in @/swap"
SWAPTOP=""
udisksctl unmount --no-user-interaction -b "$LOOP" >/dev/null
pass "rollback and undo with the swap file on: it moves in use, stays on, and its resume offset is unchanged"

# a swap subvolume that cannot move: snapshot 4 holds a folder with a file in it where /swap is, so the rollback cannot remove
# that folder. The rollback still finishes, and it and status say where the swap file stays and that deleting the kept system
# would delete it too. The steps it prints run as written, with the image's top level for /mnt: mv -T refuses the folder while
# it holds the file, rather than moving the subvolume into it, and moves the subvolume once the folder is empty.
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
grep -qF "The swap file stays in $k/swap/swapfile." "$W/err" && grep -qF "mv -T /mnt/$k/swap /mnt/@/swap" "$W/err" &&
  grep -qF "the swap file is moved out of it" <<<"$out" || fail "the rollback did not say where the swap file stays: $out"
out=$(T status)
grep -qF "The swap file stays in $k/swap/swapfile." <<<"$out" && grep -qF "deleting $k would delete it too" <<<"$out" ||
  fail "status does not say that $k holds the swap file: $out"
steps=$(grep -E '^  (rmdir|mv) ' "$W/err" | sed "s|/mnt/|$m/|g")
[[ $(wc -l <<<"$steps") == 2 ]] || fail "the printed steps: $steps"
if $SUDO bash -c "$steps" 2>/dev/null; then fail "the printed steps moved the swap subvolume into a folder that is not empty"; fi
[[ $(stat -c %i "$b/swap") == 256 && ! -e $m/@/swap/swap ]] || fail "the printed steps moved something while /swap held a file"
$SUDO rm "$m/@/swap/leftover"
$SUDO bash -c "$steps" || fail "the printed steps did not move the swap subvolume"
[[ $(stat -c %i "$m/@/swap") == 256 && ! -e $b/swap && $(offset "$m") == "$OFF" ]] || fail "after the printed steps"
out=$(T status)
if grep -qF "The swap file stays" <<<"$out"; then fail "status still says the swap file stays: $out"; fi
udisksctl unmount --no-user-interaction -b "$LOOP" >/dev/null
pass "a swap subvolume that cannot move: the rollback finishes, it and status say so, and the printed steps move it safely"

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

# what could not go back when a rollback failed stays in its copy, @labyrinth-rollback-next (made by hand here): status names it
# and says that deleting the copy would delete it, the next rollback does not delete it, and the printed steps move it into @
x=@labyrinth-rollback-next
$SUDO btrfs subvolume snapshot "$m/@" "$m/$x" >/dev/null && $SUDO rmdir "$m/$x/.snapshots" "$m/$x/swap" &&
  $SUDO mv -T "$m/@/swap" "$m/$x/swap" || fail "could not make $x"
if T 1 --yes >/dev/null 2>"$W/err"; then fail "a rollback went over a $x that holds the swap file"; fi
grep -qF "could not be deleted; nothing was changed" "$W/err" && [[ -f $m/$x/swap/swapfile ]] ||
  fail "a rollback while $x holds the swap file: $(cat "$W/err")"
$SUDO mv -T "$m/@/.snapshots" "$m/$x/.snapshots" || fail "could not move the snapshot collection into $x"
out=$(T status)
grep -qF "The snapshot collection stays in $x/.snapshots." <<<"$out" && grep -qF "The swap file stays in $x/swap/swapfile." <<<"$out" &&
  grep -qF "deleting $x would delete them all too" <<<"$out" && grep -qF "deleting $x would delete it too" <<<"$out" ||
  fail "status does not say what $x holds: $out"
steps=$(grep -E '^  (rmdir|mv) ' <<<"$out" | sed "s|/mnt/|$m/|g")
$SUDO bash -c "$steps" 2>/dev/null || fail "the printed steps did not empty $x: $steps"
for d in .snapshots swap; do
  [[ $(stat -c %i "$m/@/$d") == 256 && ! -e $m/$x/$d ]] || fail "after the printed steps $d is not in @"
done
[[ $(offset "$m") == "$OFF" ]] || fail "after the printed steps: resume offset $(offset "$m"), was $OFF"
out=$(T status)
if grep -qF " stays in " <<<"$out"; then fail "status still says that something stays: $out"; fi
sleep 1   # kept systems are named by the second
T 1 --yes >/dev/null || fail "rollback after $x was emptied"
[[ ! -e $m/$x && $(cat "$m/@/etc/marker") == snap1 ]] || fail "the emptied $x is still there, or snapshot 1 is not the system"
udisksctl unmount --no-user-interaction -b "$LOOP" >/dev/null
pass "what stayed in $x: status names it, no rollback deletes it, and the printed steps move it into @"

# ---- on systemd-boot. The boot files are on a vfat /boot outside the subvolumes: a rollback makes the next system's own (a
# unified kernel image from its stub, kernel, start-up image, os-release and command line, and its kernel copy) inside it with
# arch-chroot, keeps the ones they replace in /boot/rollback/<the system set aside>/, and its undo puts them back. A rollback
# to a system with Secure Boot keys whose images cannot be signed (it has no sbctl here) changes nothing. The systems'
# /etc/fstab names the vfat image's own loop device, so nothing else is ever mounted as their /boot. The vfat image is written
# before it is attached and read back after each run, both as the user (mtools); the images have no keeper, whose run the tool
# then says it could not make.
STUB=/usr/lib/systemd/boot/efi/linuxx64.efi.stub
if [[ ! -f $STUB ]] || ! command -v mcopy >/dev/null || ! command -v arch-chroot >/dev/null || ! command -v objcopy >/dev/null
then
  echo "skip - systemd-boot: needs systemd's stub ($STUB), mtools, arch-chroot and objcopy"
  echo "all passed"
  exit 0
fi
export MTOOLS_SKIP_CHECK=1
B=$W/boot.img
truncate -s 64M "$B" && mkfs.fat -n RBBOOT "$B" >/dev/null && mmd -i "$B" ::/EFI ::/EFI/Linux ::/loader ||
  fail "could not make the vfat image"
bput() { printf '%s' "$2" >"$W/f" && mcopy -i "$B" "$W/f" "::/$1"; }
bfiles() { mdir -/ -b -i "$B" ::/ | grep -v '/$' | sed 's|^::/||' | LC_ALL=C sort; }   # every file on it, by path
bget() { mcopy -n -i "$B" "::/$1" "$W/got" 2>/dev/null && cat "$W/got"; }
bstate() { local f; for f in $(bfiles); do bget "$f" >/dev/null && printf '%s %s\n' "$f" "$(md5sum <"$W/got")"; done; }
bsum() { bget "$1" >/dev/null && md5sum <"$W/got"; }
# an image as mkinitcpio leaves it: the stub with its kernel's version in .uname, which an undo reads before it puts it back
VMA=$(printf '0x%x' $((0x$(objdump -p "$STUB" | awk '$1 == "ImageBase" {print $2}') + 0x10000000)))
uki() {
  printf '%s' "$2" >"$W/uname" && objcopy --add-section .uname="$W/uname" --change-section-vma .uname="$VMA" "$STUB" "$W/uki" &&
    mcopy -i "$B" "$W/uki" "::/$1" && md5sum <"$W/uki"
}
UKI=$(uki EFI/Linux/labyrinth-linux-cachyos.efi 6.19.0-1-cachyos) &&
  UKI_LTS=$(uki EFI/Linux/labyrinth-linux-cachyos-lts.efi 6.12.9-1-lts) || fail "could not make the images"
bput EFI/Linux/arch-linux.efi "another system's"
bput vmlinuz-linux-cachyos "kernel 6.19.0-1-cachyos"
bput vmlinuz-linux-cachyos-lts "kernel 6.12.9-1-lts"
bput loader/loader.conf "timeout 2"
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
  for kv in "$@"; do
    base=${kv%%=*} ver=${kv#*=}
    mkdir -p "$d/usr/lib/modules/$ver"
    echo "$base" >"$d/usr/lib/modules/$ver/pkgbase"
    printf 'kernel %s' "$ver" >"$d/usr/lib/modules/$ver/vmlinuz"
    # (a rollback takes a whole start-up image only: an archive with this text in it)
    printf 'image of %s %s' "$base" "$ver" >"$W/init"
    bsdtar -C "$W" --format newc -cf "$d/var/lib/labyrinth/boot/initramfs-$base.img" init
  done
}
R2=$W/root2
sd_system "$R2/@" linux-cachyos=6.19.0-1-cachyos linux-cachyos-lts=6.12.9-1-lts
echo current >"$R2/@/etc/marker"
for n in 1 2; do
  s=$R2/@/.snapshots/$n/snapshot
  sd_system "$s" "linux-cachyos=6.18.$n-1-cachyos"
  mkdir -p "$s/.snapshots"
  echo "snap$n" >"$s/etc/marker"
  mkdir -p "$s/var/lib/pacman" && : >"$s/var/lib/pacman/db.lck"   # taken while pacman held its lock, as snap-pac takes them
  info "$n" "2026-12-1$n 10:00:00" "pacman -Syu" >"$R2/@/.snapshots/$n/info.xml"
done
mkdir -p "$R2/@/.snapshots/2/snapshot/var/lib/sbctl/keys"   # Secure Boot keys, and no sbctl to sign with
truncate -s 300M "$W/sd.img"
mkfs.btrfs -q -L RBSDTEST --rootdir "$R2" -u rw:@ -u rw:@/.snapshots -u ro:@/.snapshots/1/snapshot \
  -u ro:@/.snapshots/2/snapshot "$W/sd.img" >/dev/null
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

before=$(bstate)
out=$(T2 1 --dry-run)
grep -qF "its boot files go onto /boot" <<<"$out" && grep -qF "(linux-cachyos 6.18.1-1-cachyos)" <<<"$out" &&
  grep -qF "not signed: it has no Secure Boot keys" <<<"$out" && grep -qF "kept in /boot/rollback/@broken-" <<<"$out" ||
  fail "systemd-boot: dry run: $out"
out=$(T2 2 --dry-run)
grep -qF "signed with its Secure Boot keys" <<<"$out" || fail "systemd-boot: dry run of snapshot 2: $out"
[[ $(bstate) == "$before" ]] || fail "systemd-boot: a dry run changed /boot"
pass "systemd-boot: the dry run names the kernels, whether their images are signed, and where the old boot files stay"

if T2 2 --yes >/dev/null 2>"$W/err"; then fail "systemd-boot: a rollback whose images could not be signed went through"; fi
grep -qF "nothing was changed" "$W/err" || fail "systemd-boot: a failed signing: $(cat "$W/err")"
[[ $(bstate) == "$before" ]] || fail "systemd-boot: a failed signing changed /boot: $(bfiles)"
look2 bash -c '[[ $(cat "$0/@/etc/marker") == current && $(stat -c %i "$0/@/.snapshots") == 256 ]] &&
  ! compgen -G "$0/@broken-*" >/dev/null && [[ ! -e $0/@labyrinth-rollback-next ]]' ||
  fail "systemd-boot: a failed signing changed the systems, or left its copy of the snapshot"
pass "systemd-boot: when its images cannot be signed, nothing changes: the system, its subvolumes and /boot are as they were"

T2 1 --yes >"$W/out" 2>"$W/err" || fail "systemd-boot: rollback to 1: $(cat "$W/err")"
grep -qF "labyrinth-boot-keeper sync did not do its work" "$W/err" || fail "systemd-boot: the keeper's run is not said: $(cat "$W/err")"
grep -qF "Its boot files: linux-cachyos 6.18.1-1-cachyos (built)" "$W/out" || fail "systemd-boot: rollback: $(cat "$W/out")"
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
[[ $(bget vmlinuz-linux-cachyos) == "kernel 6.18.1-1-cachyos" ]] || fail "systemd-boot: the kernel copy is not snapshot 1's"
want="EFI/Linux/arch-linux.efi
EFI/Linux/labyrinth-linux-cachyos.efi
loader/loader.conf
rollback/$k/labyrinth-linux-cachyos-lts.efi
rollback/$k/labyrinth-linux-cachyos.efi
rollback/$k/vmlinuz-linux-cachyos
rollback/$k/vmlinuz-linux-cachyos-lts
vmlinuz-linux-cachyos"
[[ $(bfiles) == "$want" ]] || fail "systemd-boot: /boot after the rollback: $(bfiles)"
[[ $(bsum "rollback/$k/labyrinth-linux-cachyos.efi") == "$UKI" &&
   $(bget "rollback/$k/vmlinuz-linux-cachyos-lts") == "kernel 6.12.9-1-lts" ]] || fail "systemd-boot: the replaced files changed"
pass "systemd-boot: rollback: snapshot 1's own image and kernel copy, none for the kernel it lacks, the old ones in /boot/rollback/$k"
pass "systemd-boot: rollback: pacman's lock from the snapshot is not in the new system; the snapshot keeps it"

T2 undo --yes >"$W/out" 2>"$W/err" || fail "systemd-boot: undo: $(cat "$W/err")"
grep -qF "linux-cachyos 6.19.0-1-cachyos (put back)" "$W/out" && grep -qF "linux-cachyos-lts 6.12.9-1-lts (put back)" "$W/out" ||
  fail "systemd-boot: undo: $(cat "$W/out")"
a=$(kept @rolled-back-)
[[ $a == @rolled-back-* ]] || fail "systemd-boot: the rolled-back system was not set aside"
look2 bash -c '[[ $(cat "$0/@/etc/marker") == current ]] && ! compgen -G "$0/@broken-*" >/dev/null' ||
  fail "systemd-boot: undo did not put the previous system back"
want="EFI/Linux/arch-linux.efi
EFI/Linux/labyrinth-linux-cachyos-lts.efi
EFI/Linux/labyrinth-linux-cachyos.efi
loader/loader.conf
rollback/$a/labyrinth-linux-cachyos.efi
rollback/$a/vmlinuz-linux-cachyos
vmlinuz-linux-cachyos
vmlinuz-linux-cachyos-lts"
[[ $(bfiles) == "$want" ]] || fail "systemd-boot: /boot after the undo: $(bfiles)"
[[ $(bsum EFI/Linux/labyrinth-linux-cachyos.efi) == "$UKI" && $(bsum EFI/Linux/labyrinth-linux-cachyos-lts.efi) == "$UKI_LTS" &&
   $(bget vmlinuz-linux-cachyos) == "kernel 6.19.0-1-cachyos" && $(bget vmlinuz-linux-cachyos-lts) == "kernel 6.12.9-1-lts" ]] ||
  fail "systemd-boot: undo did not put the old boot files back"
bget "rollback/$a/labyrinth-linux-cachyos.efi" >/dev/null && grep -qaF "kernel 6.18.1-1-cachyos" "$W/got" ||
  fail "systemd-boot: the rolled-back system's image is not kept"
pass "systemd-boot: undo puts the old images back, writes the kernel copies from the system, keeps the rolled-back ones in /boot/rollback/$a"
echo "all passed"
