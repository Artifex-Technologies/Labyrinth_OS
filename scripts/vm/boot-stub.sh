#!/usr/bin/env bash
# What a signed unified kernel image (UKI) takes from outside itself, shown in a VM with Secure Boot on: systemd's own stub and
# labyrinth-boot-stub's (packages/pkgbuilds/labyrinth-boot-stub), with the same kernel, start-up image and throwaway key.
#   scripts/vm/boot-stub.sh STUB    STUB: the stub under test (after a build: the package's
#                                 usr/lib/initcpio/labyrinth/linuxx64.efi.stub)
# These lie beside the signed image or in the VM's SMBIOS, as someone with the unencrypted boot partition or the board could put
# them: a start-up image that the menu entry names, credentials and system and configuration extension images, each for every
# image and for this one, an add-on signed with a key in the firmware's db, an add-on that nobody signed (the image's profile lets
# systemd's stub trust it on first use, as no image of ours does), and an SMBIOS word for the command line. A menu entry of the
# newer kind (`uki`, not `linux`) names a signed add-on and a credential instead. Checked, seven starts of a few seconds each:
#   1. the throwaway key is enrolled    2. systemd's stub, with all of them: takes them all
#   3. systemd's, with the newer entry: takes the entry's add-on and credential
#   4. ours, nothing beside it: starts  5. ours, with all of them: takes none  6. ours, with the newer entry: takes none
#   7. ours, Secure Boot off: takes the SMBIOS word, and the menu entry's command line in place of its own, as every stub does then
# Starts 2 and 3 are there to notice a change: a systemd whose own stub no longer takes one of them makes this script fail, and
# the patch may then be needed no more. Headless, as a normal user (/dev/kvm), no network, no TPM; everything is in a temporary folder.
# Needs qemu, edk2-ovmf, mtools, dosfstools, binutils, openssl, cpio, rust, systemd. KERNEL: the kernel (default: the newest here).
set -euo pipefail
((EUID != 0)) || { echo "run it as a normal user" >&2; exit 1; }
STUB=$(realpath "${1:?usage: scripts/vm/boot-stub.sh STUB}")
HERE=$(cd "$(dirname "$0")" && pwd)
KERNEL=${KERNEL:-$(printf '%s\n' /usr/lib/modules/*/vmlinuz | sort -V | tail -n1)}
SD=/usr/lib/systemd/boot/efi
FW=/usr/share/edk2/x64
export MTOOLS_SKIP_CHECK=1
W=$(mktemp -d "${XDG_CACHE_HOME:-$HOME/.cache}/boot-stub.XXXXXX")
trap 'rm -rf "${W:?}"' EXIT
cd "$W"

# ---- the parts
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=throwaway -keyout key -out crt 2>/dev/null
sign() { /usr/lib/systemd/systemd-sbsign sign --private-key=key --certificate=crt --output="$2" "$1" >/dev/null 2>&1; }
mkdir -p tree/{dev,proc,sys} outside menu
rustc --edition 2024 -O -C target-feature=+crt-static -o tree/init "$HERE/boot-stub/init.rs"
pack() { (cd "$1" && find . -print0 | sort -z | cpio --null -o -H newc --quiet -R 0:0); }
pack tree >initrd
touch outside/from-the-menu-entry && pack outside >menu.cpio
echo "a credential" >outside.cred
for e in sysext confext; do echo "an extension image" >outside.$e.raw; done
printf 'console=ttyS0 quiet panic=-1 stub.own' >cmdline
printf 'ID=stub-check\nVERSION_ID=1\n' >osrel
printf 'ID=main\nTOFU=stub-check\n' >profile
# add STUB OUT .SECTION=FILE...: the sections after the stub's own, at its section alignment
add() {
  local stub=$1 out=$2 align next=0 size vma sec args=()
  shift 2
  align=$((16#$(objdump -p "$stub" | awk '$1 == "SectionAlignment" {print $2}')))
  while read -r size vma; do ((16#$size + 16#$vma > next)) && next=$((16#$size + 16#$vma)); done \
    < <(objdump -h "$stub" | awk 'NF == 7 && $1 ~ /^[0-9]+$/ {print $3, $4}')
  for sec in "$@"; do
    next=$(((next + align - 1) / align * align))
    args+=(--add-section "$sec" --change-section-vma "${sec%%=*}=$(printf 0x%x "$next")")
    next=$((next + $(stat -Lc %s "${sec#*=}")))
  done
  objcopy "${args[@]}" "$stub" "$out.unsigned"
  sign "$out.unsigned" "$out"
}
for u in systemd ours; do
  [[ $u == ours ]] && s=$STUB || s=$SD/linuxx64.efi.stub
  add "$s" "$u.efi" .osrel=osrel .cmdline=cmdline .initrd=initrd .linux="$KERNEL" .profile=profile
done
for a in addon entry-addon unsigned-addon; do
  printf 'stub.%s' "$a" >"$a.cmdline"
  add "$SD/addonx64.efi.stub" "$a.addon.efi" .cmdline="$a.cmdline"
done
sign "$SD/systemd-bootx64.efi" loader.efi
# the files the loader enrolls the key from; a plain folder stands in for the EFI partition, and for the boot partition, so that
# bootctl does not look at this computer's own /boot
mkdir esp
SYSTEMD_RELAX_ESP_CHECKS=1 SYSTEMD_XBOOTLDR_PATH="$W/esp" bootctl install --esp-path="$W/esp" --no-variables --secure-boot-auto-enroll=yes \
  --private-key=key --certificate=crt >bootctl.log 2>&1 || { cat bootctl.log >&2; exit 1; }

# ---- the starts
# start NAME IMAGE VARS outside|newer|alone: what the start-up image said goes to NAME.said
start() {
  local name=$1 image=$2 vars=$3 with=$4 img=$1.img more=()
  truncate -s 128M "$img" && mkfs.fat -F32 "$img" >/dev/null
  mmd -i "$img" ::EFI ::EFI/BOOT ::check ::check/u.efi.extra.d ::loader ::loader/{entries,credentials,extensions,addons}
  mcopy -i "$img" loader.efi ::EFI/BOOT/BOOTX64.EFI
  mcopy -i "$img" "$image" ::check/u.efi
  printf 'timeout 0\ndefault t.conf\nsecure-boot-enroll force\n' >l && mcopy -i "$img" l ::loader/loader.conf
  [[ $name != enroll ]] || mcopy -s -i "$img" esp/loader/keys ::loader/
  printf 'title t\nlinux /check/u.efi\n' >e
  if [[ $with == outside ]]; then
    echo 'initrd /check/menu.cpio' >>e
    mcopy -i "$img" menu.cpio ::check/
    mcopy -i "$img" outside.cred ::loader/credentials/
    mcopy -i "$img" outside.cred ::check/u.efi.extra.d/
    mcopy -i "$img" outside.{sysext,confext}.raw ::loader/extensions/
    mcopy -i "$img" outside.{sysext,confext}.raw ::check/u.efi.extra.d/
    mcopy -i "$img" addon.addon.efi ::loader/addons/
    mcopy -i "$img" unsigned-addon.addon.efi.unsigned ::check/u.efi.extra.d/unsigned.addon.efi
    more=(-smbios type=11,value=io.systemd.stub.kernel-cmdline-extra=stub.smbios)
  elif [[ $with == newer ]]; then
    printf 'title t\nuki /check/u.efi\nextra /check/entry-addon.addon.efi\nextra /check/outside.cred\n' >e
    mcopy -i "$img" entry-addon.addon.efi outside.cred ::check/
  fi
  mcopy -i "$img" e ::loader/entries/t.conf
  timeout 60 qemu-system-x86_64 -name boot-stub -machine q35,smm=on -enable-kvm -cpu host -smp 2 -m 1G -display none -nodefaults \
    -no-reboot -monitor none -nic none -serial "file:$name.serial" -global driver=cfi.pflash01,property=secure,value=on \
    -drive "if=pflash,unit=0,format=raw,readonly=on,file=$FW/OVMF_CODE.secboot.4m.fd" -drive "if=pflash,unit=1,format=raw,file=$vars" \
    -drive "if=virtio,format=raw,file=$img" "${more[@]}" || echo "($name: QEMU ended with $?)"
  tr -d '\r' <"$name.serial" | sed -n 's/^.*RESULT //p' >"$name.said"
}
bad=0
# expect NAME SECURE-BOOT OWN-LINE INITRD GLOBAL IMAGE EXTENSIONS ADDON UNSIGNED-ADDON ENTRY-ADDON SMBIOS
expect() {
  local name=$1 what want got
  shift
  echo "== $name"
  [[ $(tail -n1 "$name.said") == end ]] || { echo "  FAIL it did not reach its start-up image:"; tail -n5 "$name.serial"; bad=1; return 0; }
  for what in secure-boot own-command-line menu-entry-initrd global-credential image-credential extensions addon unsigned-addon \
    entry-addon smbios-word; do
    want=$1
    shift
    got=$(awk -v w="$what" '$1 == w {print $2}' "$name.said")
    if [[ $got == "$want" ]]; then echo "  ok   $what: $got"; else echo "  FAIL $what: $got (expected $want)"; bad=1; fi
  done
}
cp "$FW/OVMF_VARS.4m.fd" off.fd && cp off.fd on.fd
start enroll ours.efi on.fd alone   # the loader enrolls the key and restarts, which ends the VM (-no-reboot)
start systemd-all systemd.efi on.fd outside
start systemd-newer-entry systemd.efi on.fd newer
start ours-alone ours.efi on.fd alone
start ours-all ours.efi on.fd outside
start ours-newer-entry ours.efi on.fd newer
start ours-all-secure-boot-off ours.efi off.fd outside
expect systemd-all yes yes yes yes yes yes yes yes no yes
expect systemd-newer-entry yes yes no no yes no no no yes no
expect ours-alone yes yes no no no no no no no no
expect ours-all yes yes no no no no no no no no
expect ours-newer-entry yes yes no no no no no no no no
expect ours-all-secure-boot-off no no no no no no no no no yes
if ((bad)); then echo "NOT as expected"; exit 1; fi
echo "all as expected"
