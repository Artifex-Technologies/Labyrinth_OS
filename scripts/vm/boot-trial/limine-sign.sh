#!/usr/bin/env bash
# T2's Limine part, run by guest-secureboot.sh after the keys are enrolled. limine-entry-tool's own way: the config's checksum is
# enrolled into the Limine binary and the binary signed (sbctl sign, no -s) on every change, through its boot hooks.
# The firmware's fallback copy (EFI/BOOT/BOOTX64.EFI) must be that same enrolled binary: a signed Limine without an enrolled
# checksum treats Secure Boot as off and starts any limine.conf. So limine-update no longer writes the fallback
# (ENABLE_LIMINE_FALLBACK=no; it would write an unenrolled copy), and a last boot hook copies the enrolled, signed binary there.
set -euo pipefail
sed -i -E '/^(ENABLE_ENROLL_LIMINE_CONFIG|ENABLE_LIMINE_FALLBACK)=/d' /etc/default/limine
printf 'ENABLE_ENROLL_LIMINE_CONFIG=yes\nENABLE_LIMINE_FALLBACK=no\n' >>/etc/default/limine
mkdir -p /etc/boot/hooks/pre.d /etc/boot/hooks/post.d
ln -sfn /usr/bin/limine-reset-enroll /etc/boot/hooks/pre.d/10-limine-reset-enroll
ln -sfn /usr/bin/limine-enroll-config /etc/boot/hooks/post.d/90-limine-enroll-config
cat >/etc/boot/hooks/post.d/95-boot-trial-fallback <<'EOH'
#!/usr/bin/env bash
# the firmware's fallback path gets the enrolled, signed Limine binary (after 90-limine-enroll-config)
cp /boot/EFI/limine/limine_x64.efi /boot/EFI/BOOT/BOOTX64.EFI.new && mv /boot/EFI/BOOT/BOOTX64.EFI.new /boot/EFI/BOOT/BOOTX64.EFI && sync
EOH
chmod 755 /etc/boot/hooks/post.d/95-boot-trial-fallback
limine-update
limine-snapper-sync
echo "--- the fallback is the enrolled binary"
h=$(b2sum /boot/limine.conf | cut -d' ' -f1)
for f in /boot/EFI/limine/limine_x64.efi /boot/EFI/BOOT/BOOTX64.EFI; do
  echo "$f: holds the current config checksum: $(grep -c "$h" "$f" || true)"
done
cmp /boot/EFI/limine/limine_x64.efi /boot/EFI/BOOT/BOOTX64.EFI && echo "the same file"
echo "--- limine.conf paths without a hash"
grep -nE '^[[:space:]]*(path|module_path|kernel_path):' /boot/limine.conf | grep -v '#' || echo "(none)"
