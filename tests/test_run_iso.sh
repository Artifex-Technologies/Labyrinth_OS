#!/usr/bin/env bash
# scripts/vm/run-iso.sh: the words QEMU gets, with a stand-in for it. No VM.
set -u
cd "$(dirname "$0")/.." || exit 1
tmp=$(mktemp -d)
trap 'rm -rf "${tmp:?}"' EXIT
mkdir "$tmp/bin"
printf '#!/bin/sh\nprintf "%%s\\n" "$@"\n' >"$tmp/bin/qemu-system-x86_64"
printf '#!/bin/sh\nexit 1\n' >"$tmp/bin/pgrep" # no build runs
chmod +x "$tmp/bin/"*
touch "$tmp/disk" "$tmp/vars" "$tmp/x.iso" "$tmp/plan"
fails=0
words() { # [NAME=VALUE...] MODE: QEMU's words, one a line
  local mode=${!#}
  env -u PLAN -u CACHE -u SMBIOS -u VGA_ARGS PATH="$tmp/bin:$PATH" OUT="$tmp" DISK="$tmp/disk" VARS="$tmp/vars" ISO="$tmp/x.iso" "${@:1:$#-1}" \
    scripts/vm/run-iso.sh "$mode"
}
has() { # WHAT LINE
  if grep -qxF -- "$2" <<<"$got"; then echo "ok   $1"; else echo "FAIL $1: no word $2"; fails=1; fi
}
hasnt() { # WHAT PART
  if grep -qF -- "$2" <<<"$got"; then echo "FAIL $1: $2"; fails=1; else echo "ok   $1"; fi
}

got=$(words disk)
has "a killed VM keeps what the guest synced" "file=$tmp/disk,if=none,id=target,format=qcow2,cache=writeback"
has "the disk alone needs no boot order" "virtio-blk-pci,drive=target"
hasnt "no strings for the guest unless asked for" "-smbios"
got=$(words CACHE=directsync disk)
has "CACHE" "file=$tmp/disk,if=none,id=target,format=qcow2,cache=directsync"

got=$(words iso)
has "the medium starts first" "ide-cd,drive=cd0,bootindex=0"
has "the disk is in the boot order, or the firmware drops the install's entry" "virtio-blk-pci,drive=target,bootindex=1"

got=$(words PLAN="$tmp/plan" iso)
has "the plan's drive" "file=$tmp/plan.img,if=none,id=plan,format=raw,readonly=on"
has "its serial is the device's" "virtio-blk-pci,drive=plan,serial=yggdrasil-plan"
has "the install starts by itself" "type=11,value=io.systemd.boot.kernel-cmdline-extra=systemd.wants=yggdrasil-install-unattended.service yggdrasil.install=unattended"
got=$(words PLAN="$tmp/plan" PLAN_HOLD=1 iso)
has "PLAN_HOLD: it waits" "type=11,value=io.systemd.boot.kernel-cmdline-extra=yggdrasil.install=unattended"

got=$(words SMBIOS=$'one=a b\ntwo=c,d' disk)
has "SMBIOS: a space" "type=11,value=one=a b"
has "SMBIOS: a second line, its comma doubled for QEMU" "type=11,value=two=c,,d"
got=$(words PLAN="$tmp/plan" SMBIOS=$'one=1\nio.systemd.boot.kernel-cmdline-extra=quiet' iso 2>&1)
has "boot words beside the plan's would be lost: refused" \
  "error: PLAN has boot words of its own: SMBIOS cannot set io.systemd.boot.kernel-cmdline-extra with it"
got=$(words PLAN="$tmp/plan" SMBIOS=one=1 iso)
has "another string goes with the plan" "type=11,value=one=1"
exit $fails
