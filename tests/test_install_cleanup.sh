#!/usr/bin/env bash
# Exercise labyrinth-install-cleanup against a mock target root (no root, no
# Linux install needed). Run from the repo root: bash tests/test_install_cleanup.sh
# It tests labyrinth-tools' Rust program: packages/tools/target/release (or debug) after a cargo build there, or
# LABYRINTH_CLEANUP=PATH (CI's Rust job gives its debug build). The shell script it replaced was kept in packages/tools/shell
# until 2026-11-15; git has it.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
script=${LABYRINTH_CLEANUP:-}
if [[ -z $script ]]; then
  for k in release debug; do
    [[ -x $here/packages/tools/target/$k/labyrinth-install-cleanup ]] && { script=$here/packages/tools/target/$k/labyrinth-install-cleanup; break; }
  done
fi
if [[ -z $script ]]; then
  echo "SKIP: labyrinth-install-cleanup is not built (cargo build --release in packages/tools) and LABYRINTH_CLEANUP is not set"
  exit 0
fi
# labyrinth-hardware-setup must never run against a mock root: a stand-in that says so if it is started
stubs=$(mktemp -d)
printf '#!/bin/sh\necho started >> %s/hardware-setup-ran\n' "$stubs" >"$stubs/labyrinth-hardware-setup"
chmod +x "$stubs/labyrinth-hardware-setup"
# and neither may pacman (the live medium's own packages are removed only on the real system)
printf '#!/bin/sh\necho "$*" >> %s/pacman-ran\n' "$stubs" >"$stubs/pacman"
chmod +x "$stubs/pacman"
run() { PATH="$stubs:$PATH" "$script"; }
pass=0; failn=0
ok()   { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad()  { printf 'FAIL %s\n' "$1"; failn=$((failn+1)); }
check(){ if eval "$2"; then ok "$1"; else bad "$1"; fi; }

mkroot() {  # $1 = list of kernel pkgbases
  local r; r=$(mktemp -d)
  mkdir -p "$r/etc/mkinitcpio.d" "$r/etc/mkinitcpio.conf.d" \
           "$r/etc/sudoers.d" "$r/etc/greetd" "$r/etc/systemd/system/greetd.service.d" "$r/home/live/.config/yggdrasil" "$r/boot"
  # the system's ID names its unified kernel images (/boot/EFI/Linux/labyrinth-<kernel>.efi)
  printf 'NAME="Labyrinth OS"\nID=labyrinth\nID_LIKE=arch\n' >"$r/etc/os-release"
  printf 'archiso preset\n' >"$r/etc/mkinitcpio.d/linux.preset"
  printf 'HOOKS=(archiso)\n' >"$r/etc/mkinitcpio.conf.d/archiso.conf"
  printf 'live ALL=(ALL) NOPASSWD: ALL\n' >"$r/etc/sudoers.d/00-live-nopasswd"
  printf '[initial_session]\nuser = "live"\n' >"$r/etc/greetd/live.toml"
  printf 'vt = 7\n' >"$r/etc/greetd/config.toml"
  printf '[Service]\nExecStart=\n' >"$r/etc/systemd/system/greetd.service.d/live.conf"
  printf 'x' >"$r/home/live/.config/yggdrasil/appearance.conf"
  mkdir -p "$r/usr/share/labyrinth/sync" "$r/etc/tmpfiles.d"
  printf 'core list' >"$r/usr/share/labyrinth/sync/core.db"
  printf 'C /var/lib/pacman/sync\n' >"$r/etc/tmpfiles.d/labyrinth-live-sync.conf"
  mkdir -p "$r/etc/udev/rules.d"
  printf 'ACTION=="add"\n' >"$r/etc/udev/rules.d/65-labyrinth-live-bfq.rules"
  # the boot entry with speech: archiso's units, the links scripts/build.sh makes, their helper
  mkdir -p "$r/etc/systemd/system/sound.target.wants" "$r/etc/systemd/system/multi-user.target.wants" \
           "$r/usr/local/bin" "$r/usr/local/share/livecd-sound"
  for u in livecd-alsa-unmuter livecd-talk; do printf '[Unit]\n' >"$r/etc/systemd/system/$u.service"; done
  ln -s /etc/systemd/system/livecd-alsa-unmuter.service "$r/etc/systemd/system/sound.target.wants/livecd-alsa-unmuter.service"
  ln -s /etc/systemd/system/livecd-talk.service "$r/etc/systemd/system/multi-user.target.wants/livecd-talk.service"
  ln -s /usr/lib/systemd/system/NetworkManager.service "$r/etc/systemd/system/multi-user.target.wants/NetworkManager.service"
  printf '#!/usr/bin/env bash\n' >"$r/usr/local/bin/livecd-sound"
  printf 'x\n' >"$r/usr/local/share/livecd-sound/asound.conf.in"
  printf 'GPL\n' >"$r/usr/local/share/livecd-sound/LICENSE"
  # the boot menu's Rescue entries' unit
  printf '[Unit]\n' >"$r/etc/systemd/system/labyrinth-rescue.service"
  # the live desktop's screen reader after it, and a user unit every account keeps (components' enable_global)
  mkdir -p "$r/etc/systemd/user/xdg-desktop-autostart.target.wants" "$r/etc/systemd/user/default.target.wants"
  printf '[Unit]\n' >"$r/etc/systemd/user/labyrinth-live-screen-reader.service"
  ln -s /etc/systemd/user/labyrinth-live-screen-reader.service \
    "$r/etc/systemd/user/xdg-desktop-autostart.target.wants/labyrinth-live-screen-reader.service"
  ln -s /usr/lib/systemd/user/yggdrasil-weather-record.timer "$r/etc/systemd/user/default.target.wants/yggdrasil-weather-record.timer"
  # AppArmor's profiles compiled for the stick's kernel (scripts/image-apparmor-cache.sh), and its profiles themselves
  mkdir -p "$r/var/cache/apparmor/0123abcd.0" "$r/etc/apparmor.d/force-complain"
  printf 'policy {\n}\n' >"$r/var/cache/apparmor/0123abcd.0/.features"
  printf 'compiled' >"$r/var/cache/apparmor/0123abcd.0/bin.ping"
  printf 'profile ping {\n}\n' >"$r/etc/apparmor.d/bin.ping"
  ln -s ../bin.ping "$r/etc/apparmor.d/force-complain/bin.ping"
  for k in $1; do
    mkdir -p "$r/usr/lib/modules/6.99-$k"
    printf '%s\n' "$k" >"$r/usr/lib/modules/6.99-$k/pkgbase"
    printf 'kernel-%s' "$k" >"$r/usr/lib/modules/6.99-$k/vmlinuz"
  done
  echo "$r"
}

# Three kernels: success path.
r=$(mkroot "linux-cachyos linux-cachyos-bore linux-cachyos-lts")
out=$(LABYRINTH_ROOT=$r run 2>&1); rc=$?
check "exit 0 with three kernels" "[ $rc -eq 0 ]"
for k in linux-cachyos linux-cachyos-bore linux-cachyos-lts; do
  p=$r/etc/mkinitcpio.d/$k.preset
  check "$k kernel copied to /boot"      "[ \"\$(cat $r/boot/vmlinuz-$k)\" = kernel-$k ]"
  # its unified kernel image where systemd-boot's menu finds it, the start-up image inside the root subvolume, mkinitcpio's
  # own builder with labyrinth-boot-stub's stub, and the kernel's copy in /boot as pacman's script keeps it
  check "$k preset makes its unified kernel image" \
    "grep -qx 'default_uki=\"/boot/EFI/Linux/labyrinth-$k.efi\"' $p && grep -qx 'default_image=\"/var/lib/labyrinth/boot/initramfs-$k.img\"' $p && grep -qx 'default_options=\"--no-ukify --uefistub /usr/lib/initcpio/labyrinth/linuxx64.efi.stub\"' $p && grep -qx 'ALL_kver=\"/boot/vmlinuz-$k\"' $p && grep -qx \"PRESETS=('default')\" $p"
done
# mkinitcpio refuses an image whose folder is missing: the folder is made first, root's alone (the owner is the one running
# the clean-up, root on a real install)
check "the start-up images' folder is made, 0700"  "[ -d $r/var/lib/labyrinth/boot ] && [ \"\$(stat -c '%u %a' $r/var/lib/labyrinth/boot)\" = \"\$(id -u) 700\" ]"
check "no resume or snapshot overlay drop-in"      "[ ! -e $r/etc/mkinitcpio.conf.d/labyrinth-resume.conf ] && [ ! -e $r/etc/mkinitcpio.conf.d/labyrinth-snapshot-overlay.conf ]"
check "archiso preset removed"           "[ ! -e $r/etc/mkinitcpio.d/linux.preset ]"
check "archiso initcpio drop-in removed" "[ ! -e $r/etc/mkinitcpio.conf.d/archiso.conf ]"
check "live sudoers removed"             "[ ! -e $r/etc/sudoers.d/00-live-nopasswd ]"
check "autologin removed"                "[ ! -e $r/etc/greetd/live.toml ] && [ ! -e $r/etc/systemd/system/greetd.service.d ]"
check "login screen config kept"         "[ -e $r/etc/greetd/config.toml ]"
check "live home removed"                "[ ! -d $r/home/live ]"
check "the live package lists removed"   "[ ! -e $r/usr/share/labyrinth/sync ] && [ ! -e $r/etc/tmpfiles.d/labyrinth-live-sync.conf ]"
check "the live BFQ rule removed"        "[ ! -e $r/etc/udev/rules.d/65-labyrinth-live-bfq.rules ]"
check "the speech entry's units removed"  "[ ! -e $r/etc/systemd/system/livecd-alsa-unmuter.service ] && [ ! -e $r/etc/systemd/system/livecd-talk.service ]"
check "and their links (and the empty wants folder)" "[ ! -L $r/etc/systemd/system/sound.target.wants/livecd-alsa-unmuter.service ] && [ ! -e $r/etc/systemd/system/sound.target.wants ] && [ ! -L $r/etc/systemd/system/multi-user.target.wants/livecd-talk.service ]"
check "other services' links kept"       "[ -L $r/etc/systemd/system/multi-user.target.wants/NetworkManager.service ]"
check "the Rescue entries' unit removed"  "[ ! -e $r/etc/systemd/system/labyrinth-rescue.service ]"
check "the speech entry's helper removed" "[ ! -e $r/usr/local/bin/livecd-sound ] && [ ! -e $r/usr/local/share/livecd-sound ]"
check "the live screen reader's unit and link removed" "[ ! -e $r/etc/systemd/user/labyrinth-live-screen-reader.service ] && [ ! -L $r/etc/systemd/user/xdg-desktop-autostart.target.wants/labyrinth-live-screen-reader.service ] && [ ! -e $r/etc/systemd/user/xdg-desktop-autostart.target.wants ]"
check "other user units' links kept"     "[ -L $r/etc/systemd/user/default.target.wants/yggdrasil-weather-record.timer ]"
check "the stick's compiled AppArmor profiles removed" "[ ! -e $r/var/cache/apparmor ]"
check "AppArmor's profiles and force-complain links kept" "[ -f $r/etc/apparmor.d/bin.ping ] && [ -L $r/etc/apparmor.d/force-complain/bin.ping ]"
check "desktop config seeded to skel"    "[ -f $r/etc/skel/.config/yggdrasil/appearance.conf ]"
check "no LTS warning when LTS present"  "! grep -q WARNING <<<\"\$out\""
rm -rf "$r"

# Missing LTS: warns but succeeds.
r=$(mkroot "linux-cachyos")
out=$(LABYRINTH_ROOT=$r run 2>&1); rc=$?
check "single kernel still succeeds" "[ $rc -eq 0 ]"
check "warns when LTS fallback missing" "grep -q 'no fallback kernel' <<<\"\$out\""
rm -rf "$r"

# Two versions of one kernel's package (Arch's kernel-modules-hook copies an updated kernel's folder back): the installed one
# goes to /boot, though the other comes last by name.
r=$(mkroot "linux-cachyos"); new=6.100-linux-cachyos
mkdir -p "$r/usr/lib/modules/$new" "$r/var/lib/pacman/local/linux-cachyos-6.100"
printf 'linux-cachyos\n' >"$r/usr/lib/modules/$new/pkgbase"
printf 'kernel-installed' >"$r/usr/lib/modules/$new/vmlinuz"
printf '%%FILES%%\nusr/lib/modules/%s/vmlinuz\n\n' "$new" >"$r/var/lib/pacman/local/linux-cachyos-6.100/files"
LABYRINTH_ROOT=$r run >/dev/null 2>&1; rc=$?
check "of two versions of a kernel the installed one goes to /boot" "[ $rc -eq 0 ] && [ \"\$(cat $r/boot/vmlinuz-linux-cachyos)\" = kernel-installed ]"
rm -rf "$r"

# No kernel: must fail.
r=$(mkroot "")
LABYRINTH_ROOT=$r run >/dev/null 2>&1; rc=$?
check "fails with no kernel" "[ $rc -ne 0 ]"
rm -rf "$r"

# No os-release: the images could not be named for the menu's default, so it must fail rather than write a preset.
r=$(mkroot "linux-cachyos"); rm "$r/etc/os-release"
LABYRINTH_ROOT=$r run >/dev/null 2>&1; rc=$?
check "fails without the system's ID" "[ $rc -ne 0 ] && [ ! -e $r/etc/mkinitcpio.d/linux-cachyos.preset ]"
rm -rf "$r"

# The images' folder already there with other modes: made root's alone again.
r=$(mkroot "linux-cachyos"); mkdir -p "$r/var/lib/labyrinth/boot"; chmod 755 "$r/var/lib/labyrinth/boot"
LABYRINTH_ROOT=$r run >/dev/null 2>&1; rc=$?
check "an existing images' folder becomes 0700" "[ $rc -eq 0 ] && [ \"\$(stat -c %a $r/var/lib/labyrinth/boot)\" = 700 ]"
rm -rf "$r"

# Hostile pkgbase must be rejected (it names files in /boot and the presets).
r=$(mkroot ""); mkdir -p "$r/usr/lib/modules/x"; printf 'a|b;c\n' >"$r/usr/lib/modules/x/pkgbase"; printf k >"$r/usr/lib/modules/x/vmlinuz"
LABYRINTH_ROOT=$r run >/dev/null 2>&1; rc=$?
check "rejects odd pkgbase" "[ $rc -ne 0 ]"
rm -rf "$r"

check "hardware setup never ran against a mock root" "[ ! -e $stubs/hardware-setup-ran ]"
check "pacman never ran against a mock root" "[ ! -e $stubs/pacman-ran ]"
rm -rf "$stubs"

printf '\n%d passed, %d failed\n' "$pass" "$failn"
[ "$failn" -eq 0 ]
