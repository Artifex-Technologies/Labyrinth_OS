#!/usr/bin/env bash
# The start-up image hook labyrinth-boot-menu (profile/airootfs/usr/lib/initcpio/install) and its drop-in (LAB-154): on a
# system that starts through systemd-boot, an image built with systemd gets bootctl and labyrinth-boot-menu-initrd.service
# (checked in tests/test_boot_keeper.py), wanted by the image's initrd.target; a system on GRUB, the live medium's image and a
# busybox one get nothing. The unit comes from the hook's own package (labyrinth-system-files), from a folder of mkinitcpio's,
# so that a new version of it builds the images again.
# shellcheck disable=SC2034,SC2329  # the stand-ins and variables are used by the sourced hook and inside eval
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
hook=$here/profile/airootfs/usr/lib/initcpio/install/labyrinth-boot-menu
conf=$here/profile/airootfs/etc/mkinitcpio.conf.d/labyrinth-boot-menu.conf
unit=labyrinth-boot-menu-initrd.service
shipped=/usr/lib/initcpio/labyrinth/$unit

# stand-ins for mkinitcpio's functions: each prints what it would add
run() {  # what the hook adds, one item per ';', and build's status
  (
    add_binary() { echo "binary $*"; }
    add_file() { echo "file $*"; }
    add_symlink() { echo "link $*"; }
    # shellcheck source=/dev/null
    . "$hook"; build; echo "status $?"
  ) | tr '\n' ';'
}

check "the image gets the unit among its own, wanted by its initrd.target, and bootctl" \
  "[[ \"\$(run)\" == 'file $shipped /usr/lib/systemd/system/$unit;link /usr/lib/systemd/system/initrd.target.wants/$unit /usr/lib/systemd/system/$unit;binary /usr/bin/bootctl;status 0;' ]]"
check "the unit is where the hook takes it from, in the hook's own package (profile/airootfs)" \
  "[[ -f '$here/profile/airootfs$shipped' ]]"

# the drop-in decides by /etc/kernel/cmdline, which only the installer writes, on a system that starts through systemd-boot:
# here a file of the test's own, there or not
check "the drop-in looks for /etc/kernel/cmdline" "[[ \$(grep -c -- '-e /etc/kernel/cmdline ' '$conf') == 1 ]]"
t=$(mktemp -d)
sed "s|/etc/kernel/cmdline|$t/cmdline|" "$conf" >"$t/sd-boot.conf"
sed "s|/etc/kernel/cmdline|$t/absent|" "$conf" >"$t/grub.conf"
: >"$t/cmdline"
image='base systemd autodetect microcode modconf kms keyboard sd-vconsole block sd-encrypt filesystems fsck'
check "systemd-boot, an image built with systemd: the hook appended, after systemd" \
  "(HOOKS=($image); . '$t/sd-boot.conf'; [[ \"\${HOOKS[*]}\" == '$image labyrinth-boot-menu' ]])"
check "the drop-in read twice adds it once" \
  "(HOOKS=($image); . '$t/sd-boot.conf'; . '$t/sd-boot.conf'; [[ \"\${HOOKS[*]}\" == '$image labyrinth-boot-menu' ]])"
check "a system on GRUB: its image stays as it was" "(HOOKS=($image); . '$t/grub.conf'; [[ \"\${HOOKS[*]}\" == '$image' ]])"
check "a busybox image (no systemd to run a unit) stays as it was, and the settings still read without an error" \
  "(HOOKS=(base udev autodetect block encrypt filesystems); . '$t/sd-boot.conf' && [[ \"\${HOOKS[*]}\" == 'base udev autodetect block encrypt filesystems' ]])"
check "the live medium's image stays as it was" \
  "(HOOKS=(base udev microcode modconf kms memdisk archiso archiso_loop_mnt block filesystems keyboard); . '$t/sd-boot.conf'; [[ \" \${HOOKS[*]} \" != *labyrinth-boot-menu* ]])"
rm -rf "$t"

# what the unit relies on in mkinitcpio's systemd hook (only where mkinitcpio is installed): it puts
# systemd-hibernate-resume.service in the image, which the unit is ordered after
sd=/usr/lib/initcpio/install/systemd
if [[ -r $sd ]]; then
  grep -qE '^ +systemd-hibernate-resume\.service \\$' "$sd"; resume=$?
  check "mkinitcpio's systemd hook still adds the hibernation resume unit" "((resume == 0))"
else
  echo "SKIP mkinitcpio's systemd hook is not installed here"
fi
echo; echo "$pass passed, $fail failed"
((fail == 0))
