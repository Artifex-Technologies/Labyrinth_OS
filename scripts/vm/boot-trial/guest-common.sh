#!/usr/bin/env bash
# Prepares the installed (encrypted) disk for a boot-loader variant. Runs in the live ISO's root shell, from the read-only drive
# scripts/vm/boot-trial.sh attaches:   bash /mnt/trial/guest-common.sh
# It leaves the disk with no disk key in any start-up image, the EFI partition as /boot, two linux-lts versions installable, a
# root shell on the serial port and the variant-neutral kernel options in /etc/boot-trial-cmdline; the loaders come after.
set -euo pipefail
here=$(dirname "$(readlink -f "$0")")
. "$here/kernels.conf"
. "$here/guest-lib.sh"
LUKS=$(blkid -t TYPE=crypto_LUKS -o device | head -n1)
DISKDEV=/dev/$(lsblk -dno PKNAME "$LUKS" | head -n1)
ESP=${DISKDEV}1
[[ -b $ESP && -b $LUKS ]] || { echo "error: no encrypted install found (LUKS=$LUKS ESP=$ESP)" >&2; exit 1; }
# (a) slot 0 holds the key file that sits in the start-up image: kill it before any image leaves the encryption
if cryptsetup luksDump "$LUKS" | grep -q '^  0: luks2'; then
  printf %s "$PW" | cryptsetup luksKillSlot --key-file=- "$LUKS" 0
fi
cryptsetup luksDump "$LUKS" | grep -q '^  0: luks2' && { echo "error: slot 0 is still there" >&2; exit 1; }
[[ -e /dev/mapper/labyrinth-root ]] || printf %s "$PW" | cryptsetup open --key-file=- "$LUKS" labyrinth-root
mkdir -p "$T"
mountpoint -q "$T" || mount -o subvol=@ /dev/mapper/labyrinth-root "$T"
sed -i '/crypto_keyfile/d' "$T"/etc/mkinitcpio.conf.d/labyrinth-encrypt.conf
rm -f "$T/crypto_keyfile.bin"
# (b) the EFI partition becomes /boot: what the install kept in the root's /boot goes (images are rebuilt below), except the
# memory tester and the microcode images, which move to the EFI partition
keep_dir=$(mktemp -d)
[[ -d $T/boot/memtest86+ ]] && cp -a "$T/boot/memtest86+" "$keep_dir/"
cp -a "$T"/boot/*-ucode.img "$keep_dir/" 2>/dev/null || true
if [[ -d $T/boot/grub/themes ]]; then mkdir -p "$keep_dir/grub" && cp -a "$T/boot/grub/themes" "$keep_dir/grub/"; fi
[[ -d $T/boot/grub/fonts ]] && { mkdir -p "$keep_dir/grub" && cp -a "$T/boot/grub/fonts" "$keep_dir/grub/"; }
find "${T:?}/boot" -mindepth 1 -delete
sed -i 's|^\(UUID=[^ ]*\)[ \t]\+/boot/efi[ \t]|\1 /boot |' "$T/etc/fstab"
grep -q ' /boot ' "$T/etc/fstab" || { echo "error: the /boot/efi line in fstab was not found" >&2; exit 1; }
mount "$ESP" "$T/boot"
cp -a "$keep_dir"/. "$T/boot/"
rm -rf "$keep_dir"
# (c) the kernel options every variant shares: the install's, without the key file, splash, resume and root words, plus ours
opts=$(sed -n 's/^GRUB_CMDLINE_LINUX_DEFAULT=//p' "$T/etc/default/grub" | tr -d "\"'")
keep=
for w in $opts; do
  case $w in rd.luks.key=* | splash | resume=* | resume_offset=* | root=* | rd.luks.name=* | rootflags=* | rw | ro) ;; *) keep="$keep $w" ;; esac
done
LUUID=$(blkid -s UUID -o value "$LUKS")
echo "${keep# } rd.luks.name=$LUUID=labyrinth-root root=/dev/mapper/labyrinth-root rootflags=subvol=@ rw console=ttyS0,115200 console=tty0" >"$T/etc/boot-trial-cmdline"
# (d) the snapshot overlay: grub-btrfs-overlayfs is a busybox late hook, so it never runs under the systemd hook; sd-volatile
# (with systemd.volatile=overlay on a snapshot's command line) does
rm -f "$T"/etc/mkinitcpio.conf.d/labyrinth-snapshot-overlay.conf
cat >"$T/etc/mkinitcpio.conf.d/zz-boot-trial-volatile.conf" <<'EOC'
# sd-volatile only under the systemd hook
if [[ " ${HOOKS[*]} " == *" systemd "* ]]; then HOOKS+=(sd-volatile); fi
EOC
# (e) trial only: a root shell on the serial port
serial_shell
# (f) the cachyos kernels go (their modules and 150 MB of images would only blur the space numbers); linux-lts A comes from the
# Arch archive, its sha256 checked before pacman fetches it (and its signature) itself
export SNAP_PAC_SKIP=y
gone=$(arch-chroot "$T" pacman -Qq linux-cachyos linux-cachyos-lts linux-cachyos-headers linux-cachyos-lts-headers 2>/dev/null || true)
# shellcheck disable=SC2086
# -Rc: what depends on them goes too (their NVIDIA module packages), so no package is left with a missing dependency
[[ -z $gone ]] || arch-chroot "$T" pacman -Rc --noconfirm $gone 2>&1 | tail -3
curl -sfo "$T/var/tmp/kernel-a.pkg" "$KERNEL_A_URL"
echo "$KERNEL_A_SHA256  $T/var/tmp/kernel-a.pkg" | sha256sum -c -
rm -f "$T/var/tmp/kernel-a.pkg"
# the installed system sets its package keyring up at its first start: do it here, so pacman can check the kernel package's signature
arch-chroot "$T" bash -c 'pacman-key --init && pacman-key --populate $(ls /usr/share/pacman/keyrings/*.gpg | xargs -n1 basename | sed "s/\.gpg$//")' 2>&1 | tail -n 3
arch-chroot "$T" env SNAP_PAC_SKIP=y pacman -U --noconfirm "$KERNEL_A_URL"
# (g) every image again, from the root's own mkinitcpio
arch-chroot "$T" /usr/bin/mkinitcpio -P
# (h)
echo base >"$T/etc/boot-trial-mark"
arch-chroot "$T" systemctl disable grub-btrfsd.service snapper-timeline.timer || true
chmod -x "$T/etc/grub.d/41_snapshots-btrfs" 2>/dev/null || true
# (i) the gate: no slot 0, no key file in any image
cryptsetup luksDump "$LUKS" | grep -q '^  0: luks2' && { echo "T0 FAIL: slot 0 present" >&2; exit 1; }
for f in "$T"/boot/initramfs-*.img; do
  if lsinitcpio -l "$f" | grep -q crypto_keyfile; then echo "T0 FAIL: $f lists crypto_keyfile" >&2; exit 1; fi
done
echo "T0 PASS: no slot 0, no key file in any image; kernel A $KERNEL_A_VERSION installed"
sync
