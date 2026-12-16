#!/usr/bin/env bash
# Runs in the booted guest (root shell on the serial port) and prints KEY=VALUE lines for scripts/vm/boot-trial.sh:
#   bash /mnt/trial/guest-checks.sh
# KERNEL MODDIR MODPROBE ROOT MARK FAILED CMDLINE BOOTCURRENT LOADER ENTRY SECUREBOOT SETUPMODE SBCTL_VERIFY KEYFILE_IN_IMAGE
# HOOKS_IN_IMAGE BOOT_USED ESP_WRITES ANALYZE TAMPER_SEEN TAMPER_CMDLINE
efivar() { od -An -tu1 "/sys/firmware/efi/efivars/$1-8be4df61-93ca-11d2-aa0d-00e098032b8c" 2>/dev/null | awk '{print $5}'; }
echo "KERNEL=$(uname -r)"
[[ -d /usr/lib/modules/$(uname -r) ]] && echo MODDIR=yes || echo MODDIR=no
modprobe dummy 2>/dev/null && echo MODPROBE=ok || echo MODPROBE=fail
echo "ROOT=$(findmnt -no FSTYPE,SOURCE /)"
echo "MARK=$(cat /etc/boot-trial-mark 2>/dev/null)"
echo "FAILED=$(systemctl --failed --plain --no-legend | awk '{print $1}' | paste -sd, -)"
echo "CMDLINE=$(cat /proc/cmdline)"
cur=$(efibootmgr 2>/dev/null | sed -n 's/^BootCurrent: //p')
echo "BOOTCURRENT=${cur} $(efibootmgr -v 2>/dev/null | grep -i "^Boot${cur}" | head -n1 | cut -c1-200)"
echo "LOADER=$(bootctl status 2>/dev/null | sed -n 's/^ *Product: //p' | head -n1)"
# the entry the loader says it started (systemd-boot and Limine set it; GRUB does not)
sel=$(ls /sys/firmware/efi/efivars/LoaderEntrySelected-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f 2>/dev/null)
echo "ENTRY=$([[ -n $sel ]] && tail -c +5 "$sel" | iconv -f UTF-16LE -t UTF-8 2>/dev/null | tr -d '\0')"
echo "SECUREBOOT=$(efivar SecureBoot)"
echo "SETUPMODE=$(efivar SetupMode)"
if command -v sbctl >/dev/null && [[ -d /var/lib/sbctl/keys ]]; then
  # not counted: files the firmware never starts (GRUB's own copies of its image, the 32-bit memtest; on S the bare kernel,
  # systemd-boot starts the signed unified images only; on L the kernels, which Limine checks by the hashes in its enrolled
  # config, and limine-entry-tool's backup of the binary)
  skip='grub/x86_64-efi/(core|grub)\.efi|memtest86ia32'
  case $(cat /etc/boot-trial-variant 2>/dev/null) in
    S) skip+='|/boot/vmlinuz-' ;;
    L) skip+='|/vmlinuz|/limine_history/|limine_x64\.bak' ;;
  esac
  echo "SBCTL_VERIFY=$(sbctl verify 2>&1 | grep '✗' | grep -vcE "$skip")unsigned"
else
  echo "SBCTL_VERIFY=no-keys"
fi
# a disk key must not sit in any image: every initramfs on /boot (Limine's kept copies too), and each UKI's .initrd section
leak=no
work=$(mktemp -d)
while IFS= read -r f; do
  if [[ $f == *.efi ]]; then
    objcopy -O binary --only-section=.initrd "$f" "$work/initrd" 2>/dev/null || continue
    lsinitcpio -l "$work/initrd" 2>/dev/null | grep -q crypto_keyfile && leak="yes:$f"
  else
    lsinitcpio -l "$f" 2>/dev/null | grep -q crypto_keyfile && leak="yes:$f"
  fi
done < <(find /boot -type f \( -name 'initramfs*' -o -name '*.efi' \) -size +1M 2>/dev/null)
rm -rf "$work"
echo "KEYFILE_IN_IMAGE=$leak"
# the start-up image: the HOOKS its configuration gives (an image with the systemd hook keeps no hook list of its own), and the
# parts of the current kernel's image the trial depends on
hooks=$(bash -c '. /etc/mkinitcpio.conf; for f in /etc/mkinitcpio.conf.d/*.conf; do [[ -f $f ]] && . "$f"; done; echo "${HOOKS[*]}"' 2>/dev/null)
case $(cat /etc/boot-trial-variant 2>/dev/null) in
  S) img=/var/lib/boot-trial/initramfs-linux-lts.img ;;
  L) img=/boot$(sed -n 's/^[[:space:]]*module_path: boot():\([^#]*\/initramfs\).*/\1/p' /boot/limine.conf 2>/dev/null | head -n1) ;;
  *) img=$(ls /boot/initramfs-*.img 2>/dev/null | grep -v fallback | head -n1) ;;
esac
parts=$(lsinitcpio -l "$img" 2>/dev/null | grep -oE 'systemd-volatile-root|plymouthd|systemd-cryptsetup|vconsole\.conf|crypto_keyfile' | sort -u | paste -sd, -)
echo "HOOKS_IN_IMAGE=${hooks:-unknown}; ${img##*/}: ${parts:-unreadable}"
echo "BOOT_USED=$(df -B1 --output=used /boot | tail -n1 | tr -d ' ')"
echo "ESP_WRITES=$(awk '$3 ~ /^vd[a-z]1$/ {print $10 * 512; exit}' /proc/diskstats)"
echo "ANALYZE=$(systemd-analyze 2>/dev/null | head -n1)"
echo "TAMPER_SEEN=$([[ -e /run/tamper-seen ]] && echo yes || echo no)"
echo "TAMPER_CMDLINE=$(grep -c bt_tamper /proc/cmdline || true)"
