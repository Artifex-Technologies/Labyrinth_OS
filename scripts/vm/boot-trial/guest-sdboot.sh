#!/usr/bin/env bash
# Variant S: systemd-boot with signed unified kernel images, and a snapper plugin that builds one per snapshot. Runs in the live
# ISO's root shell after guest-common.sh:   bash /mnt/trial/guest-sdboot.sh
set -euo pipefail
here=$(dirname "$(readlink -f "$0")")
. "$here/guest-lib.sh"
open_target
export SNAP_PAC_SKIP=y
# the kernel options exist before any image is built (mkinitcpio would fall back to the running system's, the live ISO's)
cp "$T/etc/boot-trial-cmdline" "$T/etc/kernel/cmdline" 2>/dev/null || { mkdir -p "$T/etc/kernel"; cp "$T/etc/boot-trial-cmdline" "$T/etc/kernel/cmdline"; }
grep -q archiso "$T/etc/kernel/cmdline" && { echo "error: the command line names archiso" >&2; exit 1; }
arch-chroot "$T" bootctl install --esp-path=/boot
cat >"$T/boot/loader/loader.conf" <<'EOC'
timeout 2
editor no
EOC
# the loader is ours alone: GRUB's files and its firmware boot entry go
rm -rf "${T:?}/boot/EFI/Labyrinth" "${T:?}/boot/grub"
for id in $(arch-chroot "$T" efibootmgr | sed -n 's/^Boot\([0-9A-Fa-f]\{4\}\)\* Labyrinth\(\t.*\)\?$/\1/p'); do arch-chroot "$T" efibootmgr -q -B -b "$id"; done
# presets with the real kernel name (no %PKGBASE%), the start-up image kept outside /boot (the keeper reads it from there), the UKI built
# from it on /boot/EFI/Linux
mkdir -p "$T/var/lib/boot-trial" "$T/boot/EFI/Linux"
for p in "$T"/etc/mkinitcpio.d/*.preset; do
  name=$(basename "$p" .preset)
  sed -i "s/%PKGBASE%/$name/g" "$p"
  sed -i -E "s|^#?default_uki=.*|default_uki=\"/boot/EFI/Linux/labyrinth-$name.efi\"|; s|^default_image=.*|default_image=\"/var/lib/boot-trial/initramfs-$name.img\"|" "$p"
  grep -q '^default_uki=' "$p" || echo "default_uki=\"/boot/EFI/Linux/labyrinth-$name.efi\"" >>"$p"
done
arch-chroot "$T" /usr/bin/mkinitcpio -P
# the image guest-common built on /boot is read by nothing now (the unified images carry their own)
rm -f "$T"/boot/initramfs-*.img
install -m755 "$here/keeper-sdboot.sh" "$T/usr/lib/snapper/plugins/50-boot-trial-keep"
# no UKI's command line may carry the live ISO's words
for f in "$T"/boot/EFI/Linux/*.efi; do
  objcopy -O binary --only-section=.cmdline "$f" /tmp/cmdline.out
  grep -q archiso /tmp/cmdline.out && { echo "error: $f carries archiso words" >&2; exit 1; }
done
echo S > "$T/etc/boot-trial-variant"
close_target
echo "S prepared"
