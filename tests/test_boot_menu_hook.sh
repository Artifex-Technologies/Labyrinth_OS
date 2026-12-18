#!/usr/bin/env bash
# The start-up image hook labyrinth-boot-menu (profile/airootfs/usr/lib/initcpio/install) and its drop-in (LAB-154): on a
# system that starts through systemd-boot, an image built with systemd gets bootctl and labyrinth-boot-menu-initrd.service
# (labyrinth-tools' unit, checked in tests/test_boot_keeper.py), wanted by the image's initrd.target; a system on GRUB, the
# live medium's image and a busybox one get nothing. The hook never fails the build.
# shellcheck disable=SC2034,SC2329  # the stand-ins and variables are used by the sourced hook and inside eval
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
hook=$here/profile/airootfs/usr/lib/initcpio/install/labyrinth-boot-menu
conf=$here/profile/airootfs/etc/mkinitcpio.conf.d/labyrinth-boot-menu.conf
unit=labyrinth-boot-menu-initrd.service

# stand-ins for mkinitcpio's functions (add_systemd_unit is its systemd hook's): each prints what it would add or say
run() {  # $1 = the folder the hook finds the unit in; what it adds, one item per ';', and build's status
  (
    add_binary() { echo "binary $*"; }
    add_systemd_unit() { echo "unit $*"; }
    add_symlink() { echo "link $*"; }
    warning() { echo "warning"; }
    LABYRINTH_UNITS=$1
    # shellcheck source=/dev/null
    . "$hook"; build; echo "status $?"
  ) | tr '\n' ';'
}

check "the image gets the unit, wanted by its initrd.target, and bootctl" \
  "[[ \"\$(run '$here/packages/tools/units/system')\" == 'unit $unit;link /usr/lib/systemd/system/initrd.target.wants/$unit /usr/lib/systemd/system/$unit;binary /usr/bin/bootctl;status 0;' ]]"
check "without the unit (labyrinth-tools not installed) it adds nothing and only warns, so mkinitcpio counts no error" \
  "[[ \"\$(run /nonexistent)\" == 'warning;status 0;' ]]"
check "the hook looks for the unit where the package puts it" "grep -qF 'LABYRINTH_UNITS:-/usr/lib/systemd/system' '$hook'"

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
check "a busybox image (no systemd hook, so no add_systemd_unit) stays as it was, and the settings still read without an error" \
  "(HOOKS=(base udev autodetect block encrypt filesystems); . '$t/sd-boot.conf' && [[ \"\${HOOKS[*]}\" == 'base udev autodetect block encrypt filesystems' ]])"
check "the live medium's image stays as it was" \
  "(HOOKS=(base udev microcode modconf kms memdisk archiso archiso_loop_mnt block filesystems keyboard); . '$t/sd-boot.conf'; [[ \" \${HOOKS[*]} \" != *labyrinth-boot-menu* ]])"
rm -rf "$t"

# what the hook relies on in mkinitcpio's systemd hook (only where mkinitcpio is installed): it defines add_systemd_unit, puts
# systemd-hibernate-resume.service in the image (the unit is ordered after it), and leaves out the program of an Exec line
# whose failure is ignored ('-'), which is why the hook adds bootctl itself
sd=/usr/lib/initcpio/install/systemd
if [[ -r $sd ]]; then
  grep -q '^add_systemd_unit() {' "$sd" && grep -qE '^ +systemd-hibernate-resume\.service \\$' "$sd"; defines=$?
  grep -qxF -- '                    -*)  ;;' "$sd"; dash=$?
  check "mkinitcpio's systemd hook still defines add_systemd_unit and adds the hibernation resume unit" "((defines == 0))"
  check "add_systemd_unit still adds no program for an Exec line starting with '-'" "((dash == 0))"
else
  echo "SKIP mkinitcpio's systemd hook is not installed here"
fi
echo; echo "$pass passed, $fail failed"
((fail == 0))
