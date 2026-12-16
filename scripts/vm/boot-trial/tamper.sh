#!/usr/bin/env bash
# tamper.sh VARIANT OP: one change to what the boot loader reads from the EFI partition (/boot), for the tamper trial. Runs in the
# installed system's root shell.
#   initrd-append  an uncompressed archive appended to the start-up image: a unit that makes /run/tamper-seen when the image runs
#   kernel-flip    one byte in the middle of the kernel (systemd-boot: of the signed bundle that holds it)
#   cmdline-add    bt_tamper=1 added to the kernel options where the loader keeps them (systemd-boot: an entry that passes options)
set -euo pipefail
v=${1:?variant} op=${2:?op}
kernel=/boot/vmlinuz-linux-lts
image=/boot/initramfs-linux-lts.img
# Limine starts the copies limine-entry-tool keeps (the first entry's paths in limine.conf, without the hash suffix)
if [[ $v == L ]]; then
  kernel=/boot$(sed -n 's/^[[:space:]]*path: boot():\([^#]*\/vmlinuz\).*/\1/p' /boot/limine.conf | head -n1)
  image=/boot$(sed -n 's/^[[:space:]]*module_path: boot():\([^#]*\/initramfs\).*/\1/p' /boot/limine.conf | head -n1)
fi
case $op in
  initrd-append)
    d=$(mktemp -d)
    mkdir -p "$d/etc/systemd/system/initrd.target.wants"
    cat >"$d/etc/systemd/system/bt-tamper.service" <<'EOC'
[Unit]
DefaultDependencies=no
[Service]
Type=oneshot
ExecStart=/usr/bin/mkdir /run/tamper-seen
[Install]
WantedBy=initrd.target
EOC
    ln -s ../bt-tamper.service "$d/etc/systemd/system/initrd.target.wants/bt-tamper.service"
    (cd "$d" && bsdtar --format newc -cf /tmp/tamper.cpio etc)
    # archives follow each other on 4-byte boundaries
    pad=$(( (4 - $(stat -c %s "$image") % 4) % 4 ))
    [[ $pad -eq 0 ]] || head -c "$pad" /dev/zero >>"$image"
    cat /tmp/tamper.cpio >>"$image"
    bsdtar -tf /tmp/tamper.cpio | head -n 4
    echo "appended $(stat -c %s /tmp/tamper.cpio) bytes to $image"
    ;;
  kernel-flip)
    f=$kernel
    [[ $v == S ]] && f=$(ls /boot/EFI/Linux/*.efi | head -n1)
    size=$(stat -c %s "$f")
    off=$((size / 2))
    b=$(dd if="$f" bs=1 skip=$off count=1 2>/dev/null | od -An -tu1 | tr -d ' ')
    printf "$(printf '\\%03o' $(((b + 1) % 256)))" | dd of="$f" bs=1 seek=$off conv=notrunc 2>/dev/null
    echo "flipped byte $off of $f"
    ;;
  cmdline-add)
    case $v in
      G) sed -i '0,/^\(\s*linux\s.*vmlinuz-linux-lts.*\)$/s//\1 bt_tamper=1/' /boot/grub/grub.cfg ;;
      S)
        # the default entry is a signed bundle with its own command line: a new entry that starts the same bundle with options
        # added, made the default (systemd-stub ignores passed options under Secure Boot when the bundle has its own)
        u=$(ls /boot/EFI/Linux/*.efi | head -n1)
        printf 'title tamper\nuki /EFI/Linux/%s\noptions %s bt_tamper=1\n' "${u##*/}" "$(cat /etc/kernel/cmdline)" >/boot/loader/entries/zz-tamper.conf
        sed -i '/^default /d' /boot/loader/loader.conf
        echo 'default zz-tamper.conf' >>/boot/loader/loader.conf
        ;;
      L) sed -i '0,/^\(\s*cmdline:.*\)$/s//\1 bt_tamper=1/' /boot/limine.conf ;;
    esac
    hit=$(grep -rl bt_tamper /boot/grub/grub.cfg /boot/loader/entries /boot/limine.conf 2>/dev/null || true)
    echo "${hit:-nothing changed}"
    ;;
esac
sync
