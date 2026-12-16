#!/usr/bin/env bash
# Variant G: GRUB with an unencrypted /boot on the EFI partition, and a snapper plugin that keeps the boot files of every snapshot.
# Runs in the live ISO's root shell after guest-common.sh:   bash /mnt/trial/guest-grub.sh
set -euo pipefail
here=$(dirname "$(readlink -f "$0")")
. "$here/guest-lib.sh"
open_target
mkdir -p "$T/boot/grub"
# GRUB's settings: no crypto disk, today's two-second menu, the shared kernel options, a saved default for one-shot entries
sed -i -E '/^(GRUB_ENABLE_CRYPTODISK|GRUB_TOP_LEVEL|GRUB_CMDLINE_LINUX_DEFAULT|GRUB_DEFAULT|GRUB_SAVEDEFAULT|GRUB_TIMEOUT|GRUB_TIMEOUT_STYLE|GRUB_DISABLE_RECOVERY)=/d' "$T/etc/default/grub"
{
  echo "GRUB_DEFAULT=saved"
  echo "GRUB_SAVEDEFAULT=false"
  echo "GRUB_TIMEOUT=2"
  echo "GRUB_DISABLE_RECOVERY=true"
  echo "GRUB_CMDLINE_LINUX_DEFAULT=\"$(cat "$T/etc/boot-trial-cmdline")\""
} >>"$T/etc/default/grub"
# the snapshot entries are written by the keeper into a file of their own; grub.cfg pulls it in
cat >"$T/etc/grub.d/42_boot_trial_snapshots" <<'EOC'
#!/bin/sh
echo 'if [ -f ${prefix}/boot-trial-snapshots.cfg ]; then source ${prefix}/boot-trial-snapshots.cfg; fi'
echo 'if [ -f ${prefix}/boot-trial-control.cfg ]; then source ${prefix}/boot-trial-control.cfg; fi'
EOC
chmod 755 "$T/etc/grub.d/42_boot_trial_snapshots"
install -m755 "$here/keeper-grub.sh" "$T/usr/lib/snapper/plugins/50-boot-trial-keep"
printf 'submenu "Snapshots" --id bt-snapshots {\n}\n' >"$T/boot/grub/boot-trial-snapshots.cfg"
arch-chroot "$T" grub-mkconfig -o /boot/grub/grub.cfg
# built-in modules: what the generated menu and its theme load, plus the ones GRUB needs to read this disk and boot Linux, plus
# the TPM module (under Secure Boot it is what checks the files it reads)
mods=$( { grep -oh 'insmod [a-z0-9_]*' "$T/boot/grub/grub.cfg" | cut -d' ' -f2
  echo part_gpt fat btrfs normal linux search search_fs_uuid configfile echo test all_video gfxterm gfxmenu png font tpm loadenv save_env
} | tr ' ' '\n' | sort -u | while read -r m; do [[ -n $m && -e $T/usr/lib/grub/x86_64-efi/$m.mod ]] && echo "$m"; done | paste -sd' ' -)
echo "modules: $mods"
arch-chroot "$T" grub-install --target=x86_64-efi --efi-directory=/boot --boot-directory=/boot --bootloader-id=Labyrinth \
  --disable-shim-lock --no-nvram --modules="$mods"
arch-chroot "$T" grub-install --target=x86_64-efi --efi-directory=/boot --boot-directory=/boot --bootloader-id=Labyrinth \
  --disable-shim-lock --no-nvram --removable --modules="$mods"
echo G > "$T/etc/boot-trial-variant"
close_target
echo "G prepared"
