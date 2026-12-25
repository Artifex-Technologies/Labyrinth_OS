#!/usr/bin/env bash
# The start-up image hook labyrinth-disk-link (profile/airootfs/usr/lib/initcpio/install), its drop-in and its udev rule (LAB-228):
# the UUID of the opened labyrinth-root becomes the name of a folder, here and in the image, with the rule; on a system without
# such a disk nothing is written and nothing goes in the image. What udev makes of the rule was tried in virtual machines.
# shellcheck disable=SC2034,SC2329  # the stand-ins and variables are used by the sourced hook and inside eval
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
air=$here/profile/airootfs
hook=$air/usr/lib/initcpio/install/labyrinth-disk-link
conf=$air/etc/mkinitcpio.conf.d/labyrinth-disk-link.conf
rule=/usr/lib/udev/rules.d/66-labyrinth-disk-link.rules
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
own=$t/own
A=5126ffb7-eb86-42d0-becf-7650c7f3c298 B=0a1b2c3d-0000-4000-8000-123456789abc
ROOT_UUID=CRYPT-LUKS2-12306c2b3b51498f92b46254705f74e6-labyrinth-root
sed "s|/var/lib/labyrinth/own-uuid|$own|; s|/sys/class/block|$t/sys|; s|/sys/fs/btrfs|$t/btrfs|" "$hook" >"$t/hook"

# stand-ins for mkinitcpio's functions and for the programs that look at the disk
run() {  # $1 = the mapping's name in the kernel ('' = / is on no such device); $2 = the UUID that blkid reads
  (
    BUILDROOT=$t/image; rm -rf "$BUILDROOT" "${t:?}/sys"; mkdir -p "$BUILDROOT" "$t/sys/dm-0/dm"
    [[ -z $1 ]] && rm -r "$t/sys/dm-0/dm" || echo "$1" >"$t/sys/dm-0/dm/uuid"
    findmnt() { [[ $* == '-nvo SOURCE /' ]] && echo /dev/mapper/labyrinth-root; }
    readlink() { [[ $* == '-e -- /dev/mapper/labyrinth-root' ]] && echo /dev/dm-0; }
    blkid() { [[ $* == '-p -s UUID -o value -- /dev/dm-0' ]] && echo "$UUID"; }
    # shellcheck disable=SC2059
    warning() { printf "warning $1\n" "${@:2}"; }
    add_dir() { mkdir -p "$BUILDROOT$1"; echo "dir ${1#"$t"/}"; }
    add_file() { echo "file $*"; }
    UUID=$2
    # shellcheck source=/dev/null
    . "$t/hook"; build; echo "status $?"
  ) | tr '\n' ';'
}
names() { (shopt -s nullglob; cd "$own" 2>/dev/null && for n in *; do echo -n "$n "; done); }

check "no encrypted disk: nothing in the image, nothing written" "[[ \"\$(run '' $A)\" == 'status 0;' && ! -e '$own' ]]"
for other in CRYPT-LUKS2-12306c2b3b51498f92b46254705f74e6-other LVM-abcdef-labyrinth-root CRYPT-PLAIN-labyrinth-root; do
  check "$other is not the installer's disk: the same" "[[ \"\$(run $other $A)\" == 'status 0;' && ! -e '$own' ]]"
done
unread='warning labyrinth-disk-link: no UUID can be read from /dev/dm-0, so it stays as it was;'
check "a UUID that is no plain name is not taken, and the output says so" \
  "[[ \"\$(run $ROOT_UUID ../../etc)\" == '${unread}status 0;' && ! -e '$own' ]]"
check "a disk that blkid reads nothing on: no rule in the image, and the output says so" \
  "[[ \"\$(run $ROOT_UUID '')\" == '${unread}status 0;' && ! -e '$own' ]]"
mkdir "$own"
check "the folder for it there and empty: the same" "[[ \"\$(run $ROOT_UUID '')\" == '${unread}status 0;' && ! \"\$(names)\" ]]"
check "the opened labyrinth-root: its UUID, here and in the image, and the rule" \
  "[[ \"\$(run $ROOT_UUID $A)\" == 'dir own/$A;file $rule;status 0;' && \"\$(names)\" == '$A ' ]]"
check "the next image: the same" "[[ \"\$(run $ROOT_UUID $A)\" == 'dir own/$A;file $rule;status 0;' && \"\$(names)\" == '$A ' ]]"
check "blkid reads nothing this time: what an earlier image had stays, and the output says so" \
  "[[ \"\$(run $ROOT_UUID '')\" == '${unread}dir own/$A;file $rule;status 0;' && \"\$(names)\" == '$A ' ]]"
check "blkid reads something that is no UUID: the same" \
  "[[ \"\$(run $ROOT_UUID ../../etc)\" == '${unread}dir own/$A;file $rule;status 0;' && \"\$(names)\" == '$A ' ]]"
check "where / cannot be told, what is there goes in the image and stays" \
  "[[ \"\$(run '' $A)\" == 'dir own/$A;file $rule;status 0;' && \"\$(names)\" == '$A ' ]]"
check "another UUID on the same disk: the new one only" \
  "[[ \"\$(run $ROOT_UUID $B)\" == 'dir own/$B;file $rule;status 0;' && \"\$(names)\" == '$B ' ]]"
mkdir -p "$t/btrfs/$B/devices/dm-0"
check "a btrfs on this disk alone: the same" "[[ \"\$(run $ROOT_UUID $B)\" == 'dir own/$B;file $rule;status 0;' ]]"
mkdir "$t/btrfs/$B/devices/sdb1"
check "a btrfs over several disks: nothing in the image, and the folder goes" "[[ \"\$(run $ROOT_UUID $B)\" == 'status 0;' && ! \"\$(names)\" ]]"
mkdir "$own/$B"
check "the same where the kernel names another of them as the one / is on" "[[ \"\$(run '' $B)\" == 'status 0;' && ! \"\$(names)\" ]]"
rm -rf "$own"; : >"$own"
check "where the folder cannot be made, a warning, and no rule in the image" \
  "[[ \"\$(run $ROOT_UUID $A 2>/dev/null)\" == \"warning labyrinth-disk-link: $own/$A cannot be made;status 0;\" ]]"

image='base systemd autodetect microcode modconf kms keyboard sd-vconsole block sd-encrypt filesystems fsck'
check "the drop-in appends the hook, once" \
  "(HOOKS=($image); . '$conf'; . '$conf' && [[ \"\${HOOKS[*]}\" == '$image labyrinth-disk-link' ]])"
check "a busybox image (GRUB) gets it as well" \
  "(HOOKS=(base udev block encrypt filesystems); . '$conf'; [[ \"\${HOOKS[*]}\" == 'base udev block encrypt filesystems labyrinth-disk-link' ]])"
check "the live medium's image stays as it was" \
  "(HOOKS=(base udev memdisk archiso block filesystems); . '$conf' && [[ \"\${HOOKS[*]}\" == 'base udev memdisk archiso block filesystems' ]])"

# the hook and the rule mean the same folder and the same disk
check "the rule looks where the hook writes, for the disk that the hook takes" \
  "grep -qF 'own=/var/lib/labyrinth/own-uuid ' '$hook' && grep -qF 'TEST==\"/var/lib/labyrinth/own-uuid/\$env{ID_FS_UUID_ENC}\"' '$air$rule' &&
   grep -qF '== CRYPT-LUKS?-*-labyrinth-root ]]' '$hook' && grep -qF 'ENV{DM_UUID}==\"CRYPT-LUKS?-*-labyrinth-root\"' '$air$rule'"
if command -v udevadm >/dev/null && udevadm verify --help >/dev/null 2>&1; then
  check "udev reads the rule without a complaint" "udevadm verify --no-summary '$air$rule'"
else
  echo "SKIP udevadm verify is not here"
fi
# the rule has to come after every one that sets the link: with a lower number it would do nothing
late=$(grep -lsE '^[^#]*SYMLINK\+="disk/by-uuid/' /usr/lib/udev/rules.d/*.rules | sed 's|.*/||' | LC_ALL=C sort | tail -1)
if [[ $late ]]; then
  check "no rule of this system sets the link after it (the last is $late)" "[[ '$late' < '${rule##*/}' ]]"
else
  echo "SKIP no udev rules here"
fi

echo "$pass passed, $fail failed"
((fail == 0))
