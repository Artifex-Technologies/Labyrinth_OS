#!/usr/bin/env bash
# menu-set.sh G|S|L shown|hidden: the boot menu as it is today (shown for two seconds) or hidden with no wait. Runs in the
# installed system's root shell.
set -euo pipefail
v=${1:?variant} mode=${2:?shown|hidden}
case $v in
  G)
    sed -i -E '/^(GRUB_TIMEOUT|GRUB_TIMEOUT_STYLE)=/d' /etc/default/grub
    if [[ $mode == hidden ]]; then
      printf 'GRUB_TIMEOUT_STYLE=hidden\nGRUB_TIMEOUT=0\n' >>/etc/default/grub
    else
      printf 'GRUB_TIMEOUT=2\n' >>/etc/default/grub
    fi
    grub-mkconfig -o /boot/grub/grub.cfg 2>&1 | tail -n 2
    ;;
  S)
    sed -i -E '/^timeout /d' /boot/loader/loader.conf
    [[ $mode == hidden ]] && echo 'timeout 0' >>/boot/loader/loader.conf || echo 'timeout 2' >>/boot/loader/loader.conf
    ;;
  L)
    sed -i -E '/^(timeout|quiet):/d' /boot/limine.conf
    [[ $mode == hidden ]] && sed -i '1i timeout: 0\nquiet: yes' /boot/limine.conf || sed -i '1i timeout: 2' /boot/limine.conf
    # with the config's checksum enrolled in the signed binary, a changed limine.conf starts only after a new enrolment, and
    # the firmware's fallback copy must be that binary too (the boot hook that copies it)
    if [[ -e /etc/boot/hooks/post.d/90-limine-enroll-config ]]; then
      limine-enroll-config
      [[ ! -x /etc/boot/hooks/post.d/95-boot-trial-fallback ]] || /etc/boot/hooks/post.d/95-boot-trial-fallback
      cmp -s /boot/EFI/limine/limine_x64.efi /boot/EFI/BOOT/BOOTX64.EFI || { echo "error: the fallback copy is not the enrolled binary" >&2; exit 1; }
    fi
    ;;
esac
sync
echo "menu $mode"
