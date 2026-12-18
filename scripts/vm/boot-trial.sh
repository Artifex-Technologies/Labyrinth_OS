#!/usr/bin/env bash
# Boot-loader trial: GRUB (with its own per-snapshot keeper), Limine and systemd-boot against the GRUB-in-LUKS install of
# Labyrinth OS 1.0 and 1.1, in KVM virtual machines, as the normal user: the trial that chose systemd-boot. Everything that
# touches a disk, a boot entry or a key (cryptsetup, efibootmgr, bootctl, sbctl, mount) runs inside the guest, from scripts that
# reach it on a read-only drive; the host only starts qemu, types, takes screenshots and reads output.
#
#   ISO=/path/to/labyrinth-full-*.iso scripts/vm/boot-trial.sh SUBCOMMAND [ARGS]
#
# ISO= must name a Labyrinth OS 1.0 or 1.1 image, which installs GRUB inside LUKS: base, baseline and prepare need that layout
# (/boot/efi in fstab, /etc/default/grub, the key file), and a later image installs systemd-boot.
#
#   base                  install the ISO's system once (encrypted, German layout, unattended) into a read-only base image
#   baseline              B0: 1.0/1.1's GRUB inside LUKS, started and checked, with a snapshot entry started (the overlay question)
#   prepare G|L|S         a variant's disk: base, slot 0 killed, the EFI partition as /boot, linux-lts A, then its loader
#   snapshots VAR         an older snapshot (S1) made, then kernel B installed as an update (the snapshot keeps kernel A)
#   own-kernel VAR        T1: S1's entry starts with its own kernel and modules; a control entry (S1 with kernel B) must not
#   secureboot VAR        T2: our keys enrolled, everything signed, the normal and S1 entries start under Secure Boot
#   tamper VAR            T5: one change at a time to what the loader reads: the start-up image, the kernel, the options
#   timing VAR            T4: RUNS cold starts from power-on to the disk prompt, the menu shown and hidden; medians (the
#                         firmware's 5 s boot-menu wait, set with SECBOOT=1, is in every value)
#   rollback VAR          T8: labyrinth-rollback to S1 (T8_EXTRA: one more command after it, {n} is S1), then a normal start
#   report                results.tsv into report.md
#   chain B0|G|L|S        one variant's steps in order (B0: baseline; G, L, S: prepare to rollback)
#   all                   base when there is none, then the chain of B0, G, L and S, each in a process of its own (an error
#                         ends that variant only), then the report
#   exec VAR 'COMMAND'    a normal start of the variant's disk and one command on its serial shell
#   live VAR 'COMMAND'    the live ISO with the variant's disk opened on /target and one command
#
# Files (OUT, default ~/.cache/labyrinth-boot-trial): the ISO (ISO= must name a copy under OUT, not the build folder), base.qcow2
# and base-vars.fd, one qcow2 overlay and one variables file per variant, results.tsv (variant, check, value, PASS|FAIL|INFO per
# line), shots/ (screenshots), logs/ (what the guest printed), vm/ (run-iso.sh's own folder: sockets, TPM state), and
# ref-prompt.ppm, the screen of the image's disk prompt: the first start without one types after a fixed wait and keeps that
# screen once the disk opened; own-kernel, tamper and timing need it.
# Env: RES (1920x1080), RUNS (5), RAM (6G). One run and one VM per OUT at a time (a lock), each VM under systemd-run --user --scope
# -p MemoryMax=8G. run-iso.sh refuses while an ISO or package build runs; start it outside game time, on an idle machine.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=boot-trial/lib.sh
. "$HERE/boot-trial/lib.sh"
# shellcheck source=boot-trial/stages.sh
. "$HERE/boot-trial/stages.sh"
OUT=${OUT:-${XDG_CACHE_HOME:-$HOME/.cache}/labyrinth-boot-trial}
RES=${RES:-1920x1080}
RUNS=${RUNS:-5}
RAM=${RAM:-6G}
VM=$OUT/vm
# the disk password the plan gives the install (a made-up one, for these VMs only)
PW=$(sed -n 's/.*"encrypt_password":"\([^"]*\)".*/\1/p' "$HERE/boot-trial/plan.json")
ISO=${ISO:-$(ls -t "$OUT"/*.iso 2>/dev/null | head -n1 || true)}
export QMP_SOCK=$VM/qmp.sock
mkdir -p "$OUT/shots" "$OUT/logs" "$VM"

ser() { python3 "$HERE/serial.py" --sock "$VM/ser.sock" "$@"; }
shot() { python3 "$HERE/qmp-shot.py" "$@"; }
log() { printf '%s %s\n' "$(date +%T)" "$*" >&2; }

# the ISO must be a readable copy in OUT (by its path: a build folder's ISO changes under a running trial)
iso_ok() {
  [[ -r $ISO && $(realpath -s "$(dirname "$ISO")") == "$(realpath -s "$OUT")" ]] || {
    echo "error: set ISO=<a copy of the ISO in $OUT>" >&2
    exit 1
  }
}

# one result line; a tab or line break inside the value (efibootmgr puts a tab before the path) becomes a space
record() {
  local value=${3//$'\t'/ }
  value=${value//$'\n'/ }
  printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$value" "$4" >>"$OUT/results.tsv"
  log "$1 $2 = $value [$4]"
}

# the guest scripts as a read-only ext4 image (no root needed)
build_trial_img() {
  rm -f "$OUT/trial.img"
  truncate -s 16M "$OUT/trial.img"
  mkfs.ext4 -q -d "$HERE/boot-trial" "$OUT/trial.img"
}

variant_disk() { echo "$OUT/$1.qcow2"; }
variant_vars() { echo "$OUT/$1-vars.fd"; }

# a fresh overlay and variables file for variant $1 over the base image
new_overlay() {
  local v=$1 extra=${2:-}
  [[ -f $OUT/base.qcow2 ]] || { echo "error: no base image: run the base subcommand first" >&2; exit 1; }
  rm -f "$(variant_disk "$v")"
  qemu-img create -q -f qcow2 -b "$OUT/base.qcow2" -F qcow2 "$(variant_disk "$v")"
  [[ -z $extra ]] || qemu-img resize -q "$(variant_disk "$v")" "$extra"
  cp "$OUT/base-vars.fd" "$(variant_vars "$v")"
}

# vm_up MODE VARIANT [extra run-iso.sh env as NAME=VALUE...]: starts qemu in the background and waits for its sockets
vm_up() {
  local mode=$1 v=$2
  shift 2
  local env=(OUT="$VM" SECBOOT=1 TPM=1 RAM="$RAM" SERIAL_LOG=1 "VGA_ARGS=-device virtio-vga,xres=${RES%x*},yres=${RES#*x}" "$@")
  if [[ $v != - ]]; then
    env+=(DISK="$(variant_disk "$v")" VARS="$(variant_vars "$v")" EXTRA_DRIVE="$OUT/trial.img")
  fi
  [[ $mode != iso ]] || { iso_ok; env+=(ISO="$ISO"); }
  rm -f "$VM/qmp.sock" "$VM/ser.sock" "$VM/serial.log"
  systemd-run --user --scope --quiet -p MemoryMax=8G env "${env[@]}" "$HERE/run-iso.sh" "$mode" >"$OUT/logs/run-iso.log" 2>&1 &
  for _ in $(seq 100); do [[ -S $VM/qmp.sock && -S $VM/ser.sock ]] && return 0; sleep 0.3; done
  echo "error: the VM did not start: $(tail -n3 "$OUT/logs/run-iso.log")" >&2
  return 1
}

# the qemu of this data folder (its sockets are under $VM), not another folder's VM that runs at the same time
vm_pid() {
  local p
  for p in $(pgrep -f '^qemu-system-x86_64 '); do
    tr '\0' ' ' 2>/dev/null <"/proc/$p/cmdline" | grep -qF -- "$VM/" && { echo "$p"; return 0; }
  done
  return 1
}

# waits for qemu to be gone (the guest powered itself off); stops it by pid when it is not after $1 seconds
vm_wait_exit() {
  local limit=${1:-120} pid
  pid=$(vm_pid) || true
  [[ -n $pid ]] || return 0
  for _ in $(seq "$limit"); do kill -0 "$pid" 2>/dev/null || return 0; sleep 1; done
  log "the VM did not power off in ${limit}s: stopping it"
  kill "$pid" 2>/dev/null || true
  sleep 2
}

# a clean power-off from inside (run-iso.sh opens the disk with cache=unsafe, so a killed qemu loses the last writes)
vm_poweroff() {
  ser --timeout 20 'sync; systemctl poweroff' >/dev/null 2>&1 || true
  vm_wait_exit 180
}

wait_serial() {
  local limit=${1:-300}
  for _ in $(seq $((limit / 5))); do
    ser --timeout 6 'echo UP' 2>/dev/null | grep -q '^UP$' && return 0
    sleep 3
  done
  return 1
}

# the live ISO: a root shell on the serial port, the trial drive mounted
live_ready() {
  wait_serial 400 || { echo "error: the live system never answered on the serial port" >&2; return 1; }
  ser --timeout 30 'mkdir -p /mnt/trial && mount -o ro /dev/disk/by-id/virtio-boot-trial /mnt/trial && ls /mnt/trial | tr "\n" " "'
}

# type the disk password into GRUB's own prompt (a US keyboard layout there) once it is up
grub_password() {
  sleep "${1:-26}"
  shot "$OUT/shots/last-grub.png" --type "$PW" >/dev/null
  shot "$OUT/shots/last-grub.png" --key ret >/dev/null
}

cmd_base() {
  iso_ok
  # every variant's overlay is built on the base: a new one is made only after the old one (and its overlays) is removed by hand
  [[ ! -e $OUT/base.qcow2 ]] || { echo "error: $OUT/base.qcow2 exists: remove it and the overlays on it first" >&2; exit 1; }
  rm -f "$OUT/base-vars.fd"
  OUT=$VM DISK_GB=80 SECBOOT=1 "$HERE/run-iso.sh" new
  # the unattended plan: run-iso.sh's PLAN= mode attaches the plan drive with a serial= on a raw drive, which this qemu refuses;
  # the plan drive is attached here as a device instead (and, as a device, it comes before the target disk: it is /dev/vda)
  cp "$HERE/boot-trial/plan.json" "$VM/plan.img"
  truncate -s 1M "$VM/plan.img"
  vm_up iso - ISO="$ISO" "VGA_ARGS=-device virtio-vga,xres=${RES%x*},yres=${RES#*x} -drive file=$VM/plan.img,if=none,id=plandrv,format=raw,readonly=on -device virtio-blk-pci,drive=plandrv,serial=yggdrasil-plan -smbios type=11,value=io.systemd.boot.kernel-cmdline-extra=yggdrasil.install=unattended"
  wait_serial 400 || { echo "error: the live system never answered" >&2; exit 1; }
  # the unit is not pulled in by the command line here: start it once the live system is up
  ser --timeout 20 'systemctl start --no-block yggdrasil-install-unattended.service' >/dev/null
  for _ in $(seq 120); do
    out=$(ser --timeout 20 'journalctl -b -u yggdrasil-install-unattended -o cat --no-pager | grep -E "^(DONE|ERROR)"' 2>/dev/null || true)
    [[ -n $out ]] && break
    sleep 10
  done
  ser --timeout 30 'journalctl -b -u yggdrasil-install-unattended -o cat --no-pager' >"$OUT/logs/base-install.log" || true
  [[ $out == DONE* ]] || { echo "error: the install did not finish: ${out:-timeout} (logs/base-install.log)" >&2; exit 1; }
  vm_poweroff
  mv "$VM/disk.qcow2" "$OUT/base.qcow2"
  mv "$VM/OVMF_VARS.fd" "$OUT/base-vars.fd"
  chmod a-w "$OUT/base.qcow2"
  log "base image ready"
}

# a variant's disk: guest-common, then the loader's own script
cmd_prepare() {
  local v=${1:?usage: prepare B0|G|L|S} script
  script=guest-$(echo "$v" | tr 'A-Z' 'a-z').sh
  [[ $v == G ]] && script=guest-grub.sh
  [[ $v == L ]] && script=guest-limine.sh
  [[ $v == S ]] && script=guest-sdboot.sh
  [[ $v == B0 ]] && script=guest-b0.sh
  # SKIP_COMMON=1 runs only the variant's own script on an already prepared disk
  [[ -n ${SKIP_COMMON:-} ]] || { new_overlay "$v"; rm -f "$OUT/$v.state"; }
  vm_up iso "$v"
  live_ready >/dev/null
  if [[ $v != B0 && -z ${SKIP_COMMON:-} ]]; then
    ser --timeout 900 'bash /mnt/trial/guest-common.sh >/tmp/common.log 2>&1 </dev/null; echo rc=$?; grep -niE "error|fail|rc=" /tmp/common.log | tail -n 15; tail -n 12 /tmp/common.log' | tee "$OUT/logs/prepare-$v-common.log"
    grep -q '^rc=0$' "$OUT/logs/prepare-$v-common.log" || { echo "error: guest-common failed (logs/prepare-$v-common.log)" >&2; exit 1; }
    record "$v" T0 "no slot 0, no key file in any image" PASS
  fi
  ser --timeout 900 "bash /mnt/trial/$script >/tmp/variant.log 2>&1 </dev/null; echo rc=\$?; grep -niE \"error|fail\" /tmp/variant.log | tail -n 15; tail -n 12 /tmp/variant.log" | tee "$OUT/logs/prepare-$v.log"
  grep -q '^rc=0$' "$OUT/logs/prepare-$v.log" || { echo "error: $script failed (logs/prepare-$v.log)" >&2; exit 1; }
  vm_poweroff
}

# start a variant's disk and wait for its serial shell; PASSWORD_MODE grub: type the password at GRUB's own prompt first
boot_disk() {
  local v=$1 mode=${2:-none}
  vm_up disk "$v"
  case $mode in grub) grub_password ;; esac
  wait_serial 300
}

# the guest checks into FILE (logs/VAR-....checks); T0 holds on every start of G, L and S: a disk key in any image on /boot (each
# unified image's own start-up image too) stops the run. B0 keeps its key in an image by design: its /boot is inside the LUKS
# volume
checks_to() {
  local file=$1 v leak
  v=${file##*/}
  v=${v%%-*}
  ser --timeout 30 'mkdir -p /mnt/trial && mountpoint -q /mnt/trial || mount -o ro /dev/disk/by-id/virtio-boot-trial /mnt/trial' >/dev/null
  ser --timeout 120 'bash /mnt/trial/guest-checks.sh' >"$file"
  [[ $v != B0 ]] || return 0
  leak=$(sed -n 's/^KEYFILE_IN_IMAGE=//p' "$file")
  [[ $leak != no ]] || return 0
  record "$v" T0 "a disk key in an image: ${leak:-not checked} (${file##*/})" FAIL
  exit 1
}

# the guest checks of the system that is running, to $OUT/logs/$1.checks, and the lines that matter into results.tsv
guest_checks() {
  local v=$1 tag=$2
  ser --timeout 30 'mkdir -p /mnt/trial && mountpoint -q /mnt/trial || mount -o ro /dev/disk/by-id/virtio-boot-trial /mnt/trial' >/dev/null
  checks_to "$OUT/logs/$v-$tag.checks"
  local k
  for k in KERNEL ROOT MARK FAILED BOOTCURRENT SECUREBOOT SETUPMODE KEYFILE_IN_IMAGE; do
    record "$v" "$tag $k" "$(sed -n "s/^$k=//p" "$OUT/logs/$v-$tag.checks" | head -n1)" INFO
  done
}

# B0's GRUB menu by keys: the "Labyrinth OS snapshots" submenu, the first snapshot's first kernel (what GRUB's own menu offers; a
# step per key and a second between them, as the menu draws slowly)
b0_pick_snapshot() {
  sleep 26
  shot "$OUT/shots/b0-grub.png" --type "$PW" >/dev/null
  shot "$OUT/shots/b0-grub.png" --key ret >/dev/null
  sleep 2
  for _ in 1 2 3 4; do shot "$OUT/shots/b0-grub.png" --key esc >/dev/null; done
  # the snapshots entry is the one above the last (the memory tester); its first row is a header
  shot "$OUT/shots/b0-menu.png" --key end >/dev/null
  shot "$OUT/shots/b0-menu.png" --key up >/dev/null
  shot "$OUT/shots/b0-menu.png" --key ret >/dev/null
  shot "$OUT/shots/b0-submenu.png" --key down >/dev/null
  shot "$OUT/shots/b0-submenu.png" --key ret >/dev/null
  shot "$OUT/shots/b0-kernels.png" --key down >/dev/null
  shot "$OUT/shots/b0-kernels.png" >/dev/null
  shot "$OUT/shots/b0-kernels.png" --key ret >/dev/null
}

cmd_baseline() {
  [[ ${1:-} == snapshot ]] || {
    cmd_prepare B0
    # a normal start: GRUB asks for the disk password itself
    vm_up disk B0
    grub_password
    if wait_serial 300; then
      record B0 start "disk prompt by GRUB, desktop reached" PASS
      guest_checks B0 normal
      ser --timeout 60 'findmnt -no FSTYPE,SOURCE,OPTIONS /; snapper -c root list | tail -n 3' >"$OUT/logs/B0-snapshots.txt" || true
    else
      record B0 start "no answer on the serial port" FAIL
    fi
    qmp_reset
    sleep 1
  }
  [[ ${1:-} == snapshot ]] && vm_up disk B0
  # the snapshot guest-b0.sh took after the serial setup (grub-btrfs lists it first), started from GRUB's snapshot menu (the
  # overlay question)
  b0_pick_snapshot
  if wait_serial 240; then
    guest_checks B0 snapshot
    ser --timeout 30 'journalctl -b -u systemd-logind --no-pager | tail -n 25' >"$OUT/logs/B0-snapshot-logind.log" || true
    if ! grep -q '^CMDLINE=.*\.snapshots/' "$OUT/logs/B0-snapshot.checks"; then
      record B0 overlay-bug "the menu keys started the normal entry, not a snapshot: nothing shown" FAIL
    elif grep -q '^ROOT=overlay' "$OUT/logs/B0-snapshot.checks"; then
      record B0 overlay-bug "a snapshot start has an overlay root: not confirmed" PASS
    else
      record B0 overlay-bug "a snapshot start has no overlay root: confirmed" INFO
    fi
  else
    record B0 snapshot-start "no serial shell after 240 s" FAIL
    cp "$VM/serial.log" "$OUT/logs/B0-snapshot-serial.log" 2>/dev/null || true
    shot "$OUT/shots/b0-snapshot-end.png" >/dev/null
  fi
  vm_stop
}

# a hard reset of the running VM through QMP (the disk is not written to meanwhile: nothing to flush)
qmp_reset() {
  python3 - "$VM/qmp.sock" <<'EOP'
import json, socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
f = s.makefile("rw")
f.readline()
for c in ("qmp_capabilities", "system_reset"):
    f.write(json.dumps({"execute": c}) + "\n")
    f.flush()
    f.readline()
EOP
}

# the VM stopped by its pid (nothing is left to flush: the checks were read-only, or the next step starts from a fresh overlay)
vm_stop() {
  local pid
  pid=$(vm_pid) || true
  [[ -z $pid ]] || kill "$pid" 2>/dev/null || true
  vm_wait_exit 30
}

# the disk prompt of the image (systemd's, drawn by the start-up image): the German-layout keys, once the start has got that far
# PROMPT_SEEN=yes when the prompt was matched on the screen (the start-up image ran), no when the wait ran out, unread when the
# screen could not be read (qmp-shot failed); empty without a reference
PROMPT_SEEN=
image_password() {
  # with a reference of the disk prompt (ref-prompt.ppm), type when it is on the screen; else after a fixed wait. Typed too
  # early the keys are lost, and the serial shell's polls then answer the prompt and use its tries up. The region is the
  # line's start ("Please enter passphrase for disk Labyrinth (labyrinth-"): its end is sometimes drawn over
  PROMPT_SEEN=
  local rc=0
  if [[ -s $OUT/ref-prompt.ppm ]]; then
    shot "$OUT/shots/last-prompt.png" --wait-match "$OUT/ref-prompt.ppm" --region 0,0,430,18 --timeout 180 >/dev/null || rc=$?
    case $rc in
      0) PROMPT_SEEN=yes ;;
      1) PROMPT_SEEN=no; sleep 5 ;;
      *) PROMPT_SEEN=unread ;;
    esac
    sleep 1
  else
    # no reference yet: the screen after the fixed wait is a candidate (kept by boot_image once the disk opened)
    rm -f "$OUT/ref-prompt.ppm.new"
    sleep "${1:-32}"
    shot "$OUT/shots/ref-prompt.png" --save-ppm "$OUT/ref-prompt.ppm.new" --require-text 0,0,430,18 >/dev/null 2>&1 || true
  fi
  shot "$OUT/shots/last-prompt.png" --layout de --type "$PW" >/dev/null
  shot "$OUT/shots/last-prompt.png" --key ret >/dev/null
}

state_get() { { sed -n "s/^$2=//p" "$OUT/$1.state" 2>/dev/null || true; } | tail -n1; }
# the older snapshot's number, from the snapshots step
s1_of() {
  local n
  n=$(state_get "$1" S1)
  [[ $n =~ ^[0-9]+$ ]] || { echo "error: no older snapshot recorded for $1: run snapshots $1 first" >&2; exit 1; }
  echo "$n"
}
state_set() { echo "$2=$3" >>"$OUT/$1.state"; }

# start variant $1's disk to a root shell on the serial port: the loader's default entry, the image asks for the password
boot_image() {
  vm_up disk "$1"
  image_password "${2:-32}"
  wait_serial 240 || { shot "$OUT/shots/$1-noboot.png" >/dev/null; rm -f "$OUT/ref-prompt.ppm.new"; return 1; }
  keep_prompt_ref
  ser --timeout 30 'mkdir -p /mnt/trial && mountpoint -q /mnt/trial || mount -o ro /dev/disk/by-id/virtio-boot-trial /mnt/trial' >/dev/null
}

# the candidate taken at the fixed wait becomes ref-prompt.ppm once the password typed then has opened the disk, and only when
# it is a screen of the guest's own size (the firmware's and the loader's are smaller); qmp-shot kept it only with text in the
# prompt's region
keep_prompt_ref() {
  local f=$OUT/ref-prompt.ppm.new
  [[ -s $f ]] || return 0
  if [[ ! -s $OUT/ref-prompt.ppm && $(ppm_size "$f") == "$RES" ]]; then
    mv "$f" "$OUT/ref-prompt.ppm"
    log "the disk prompt's screen kept as ref-prompt.ppm"
  else
    [[ -s $OUT/ref-prompt.ppm ]] || log "the disk prompt's screen is $(ppm_size "$f"), not RES=$RES: not kept"
    rm -f "$f"
  fi
}

# a PPM's WIDTHxHEIGHT (its header's second line, as qemu writes it)
ppm_size() { head -n 2 "$1" | tail -n 1 | tr ' ' x; }

# own-kernel, tamper and timing tell "the image ran" from "nothing started" by the prompt on the screen: a reference of the
# screen size this run uses (another size never matches)
need_ref() {
  [[ -s $OUT/ref-prompt.ppm ]] || { echo "error: no ref-prompt.ppm in $OUT: a start of a prepared disk keeps one (snapshots VAR, or on a disk where it ran: exec VAR true)" >&2; exit 1; }
  [[ $(ppm_size "$OUT/ref-prompt.ppm") == "$RES" ]] || { echo "error: ref-prompt.ppm is $(ppm_size "$OUT/ref-prompt.ppm"), this run is RES=$RES" >&2; exit 1; }
}

# the entry commands per loader: what makes the next start take the older snapshot's entry (and the control entry) once
oneshot() {
  local v=$1 what=$2 n=$3
  case $v in
    G) [[ $what == snapshot ]] && echo "grub-reboot 'bt-snapshots>bt-snap-$n'" || echo "grub-reboot bt-control" ;;
    S) [[ $what == snapshot ]] && echo "bootctl set-oneshot snapshot-$n.conf" || echo "bootctl set-oneshot snapshot-control.conf" ;;
    L) [[ $what == snapshot ]] && echo "bash /mnt/trial/limine-oneshot.sh snapshot $n" || echo "bash /mnt/trial/limine-oneshot.sh control $n" ;;
  esac
}

# a snapshot S1 (mark S1), then the post mark and kernel B, installed as an update (snap-pac makes its pre and post snapshots)
cmd_snapshots() {
  local v=${1:?usage: snapshots G|L|S}
  . "$HERE/boot-trial/kernels.conf"
  # once per prepared disk: after it kernel B is installed, so a second S1 would not be kernel A's
  [[ -z $(state_get "$v" S1) ]] || { echo "error: snapshots already ran on $v's disk: prepare $v again first" >&2; exit 1; }
  boot_image "$v" || { record "$v" snapshots "no start" FAIL; return 1; }
  ser --timeout 60 'echo S1 >/etc/boot-trial-mark; snapper -c root create -p -d boot-trial-S1' | tail -n1 | tee "$OUT/logs/$v-s1.txt"
  local n
  n=$(tail -n1 "$OUT/logs/$v-s1.txt" | tr -dc '0-9')
  state_set "$v" S1 "$n"
  ser --timeout 60 'echo post >/etc/boot-trial-mark'
  # a failed download or install is recorded by the check below
  { ser --timeout 600 "curl -sSfo /var/tmp/kb.pkg '$KERNEL_B_URL' && echo '$KERNEL_B_SHA256  /var/tmp/kb.pkg' | sha256sum -c - && rm -f /var/tmp/kb.pkg && pacman -U --noconfirm '$KERNEL_B_URL' 2>&1 | tail -n 15" || true; } | tee "$OUT/logs/$v-kernel-b.log"
  local now
  # only the package's own line: the serial shell also carries pacman's warnings, and on a terminal pacman puts cursor codes in
  # front of its first line (piped in the guest it writes none)
  now=$({ ser --timeout 30 'pacman -Q linux-lts 2>/dev/null | cat' 2>/dev/null || true; } | awk '$1 ~ /linux-lts$/ {print $2}')
  [[ $now == "$KERNEL_B_VERSION" ]] || { record "$v" snapshots "kernel B not installed (linux-lts ${now:-missing})" FAIL; vm_poweroff; return 1; }
  ser --timeout 60 'ls /boot /boot/snapshots 2>&1 | head -n 40; snapper -c root list | tail -n 6' | tee "$OUT/logs/$v-after-b.txt"
  ser --timeout 60 "bash /mnt/trial/control-entry.sh $n" | tail -n1
  record "$v" snapshots "S1=$n, kernel B installed" INFO
  vm_poweroff
}

# T1: S1's entry starts with kernel A and its modules; S1 with the current kernel (B) must fail
cmd_own_kernel() {
  local v=${1:?usage: own-kernel G|L|S} n what
  . "$HERE/boot-trial/kernels.conf"
  need_ref
  n=$(s1_of "$v")
  for what in snapshot control; do
    boot_image "$v" || { record "$v" "T1 $what" "no start before the one-shot" FAIL; vm_stop; continue; }
    ser --timeout 30 "$(oneshot "$v" "$what" "$n"); systemctl reboot" >/dev/null 2>&1 || true
    sleep 12   # the firmware's reset has cleared the last start's prompt off the screen
    image_password 34
    if wait_serial 240; then
      ser --timeout 30 'mkdir -p /mnt/trial && mountpoint -q /mnt/trial || mount -o ro /dev/disk/by-id/virtio-boot-trial /mnt/trial' >/dev/null
      checks_to "$OUT/logs/$v-t1-$what.checks"
      local verdict
      verdict=$(judge_own_kernel "$OUT/logs/$v-t1-$what.checks" "$KERNEL_A_VERSION-lts" S1)
      if [[ $what == snapshot ]]; then
        record "$v" "T1 own kernel" "$verdict" "${verdict%%:*}"
      else
        verdict=$(judge_control "$OUT/logs/$v-t1-control.checks" "$n")
        record "$v" "T1 negative control" "${verdict/#PASS/S1 with kernel B: no modules}" "${verdict%%:*}"
      fi
      record "$v" "T1 $what FAILED units" "$(sed -n 's/^FAILED=//p' "$OUT/logs/$v-t1-$what.checks")" INFO
    else
      shot "$OUT/shots/$v-t1-$what-end.png" >/dev/null || true
      if [[ $what == control && $PROMPT_SEEN == yes ]]; then
        record "$v" "T1 negative control" "the newer kernel with the older system does not start (the image's disk prompt came, no serial shell in 240 s; screen in shots/$v-t1-control-end.png)" PASS
      elif [[ $what == control && $PROMPT_SEEN == no ]]; then
        record "$v" "T1 negative control" "the control entry never reached the image's disk prompt (screen in shots/$v-t1-control-end.png)" FAIL
      elif [[ $what == control ]]; then
        record "$v" "T1 negative control" "not judged: the screen could not be read (screen in shots/$v-t1-control-end.png)" FAIL
      else
        record "$v" "T1 own kernel" "no serial shell in 240 s (screen in shots/$v-t1-snapshot-end.png)" FAIL
      fi
    fi
    vm_stop
  done
}

# a restart of the running guest: the image's disk prompt again, then the shell
guest_reboot() {
  ser --timeout 20 'sync; systemctl reboot' >/dev/null 2>&1 || true
  sleep 12
  image_password "${1:-34}"
  wait_serial 240
}

# T2: our keys enrolled (the firmware starts in setup mode), everything signed, a restart under Secure Boot, the entries start
cmd_secureboot() {
  local v=${1:?usage: secureboot G|L|S} n
  . "$HERE/boot-trial/kernels.conf"
  n=$(s1_of "$v")
  # kept for a second run, which starts again from the state before the keys
  keep_disk "$v" pre-sb
  boot_image "$v" || { record "$v" T2 "no start before enrolling" FAIL; return 1; }
  ser --timeout 300 "bash /mnt/trial/guest-secureboot.sh $v 2>&1 | tail -n 40" | tee "$OUT/logs/$v-secureboot.log" | tail -n 12
  guest_reboot || { record "$v" "T2 normal entry" "no start under Secure Boot" FAIL; shot "$OUT/shots/$v-t2-end.png" >/dev/null; vm_stop; return 1; }
  ser --timeout 30 'mkdir -p /mnt/trial && mountpoint -q /mnt/trial || mount -o ro /dev/disk/by-id/virtio-boot-trial /mnt/trial' >/dev/null
  checks_to "$OUT/logs/$v-t2-normal.checks"
  local sb sm vf
  sb=$(sed -n 's/^SECUREBOOT=//p' "$OUT/logs/$v-t2-normal.checks")
  sm=$(sed -n 's/^SETUPMODE=//p' "$OUT/logs/$v-t2-normal.checks")
  vf=$(sed -n 's/^SBCTL_VERIFY=//p' "$OUT/logs/$v-t2-normal.checks")
  [[ $sb == 1 && $sm == 0 ]] && record "$v" "T2 Secure Boot on" "SecureBoot=$sb SetupMode=$sm" PASS || record "$v" "T2 Secure Boot on" "SecureBoot=$sb SetupMode=$sm" FAIL
  [[ $vf == 0unsigned ]] && record "$v" "T2 sbctl verify" "nothing unsigned" PASS || record "$v" "T2 sbctl verify" "$vf" FAIL
  local lo
  lo=$(loader_ok "$v" "$OUT/logs/$v-t2-normal.checks")
  record "$v" "T2 normal entry" "${lo/#PASS/started}, $(sed -n 's/^LOADER=//p' "$OUT/logs/$v-t2-normal.checks"), BOOTCURRENT $(sed -n 's/^BOOTCURRENT=//p' "$OUT/logs/$v-t2-normal.checks" | cut -c1-80)" "${lo%%:*}"
  # S1's entry under Secure Boot
  ser --timeout 30 "$(oneshot "$v" snapshot "$n")" >/dev/null
  if guest_reboot 36; then
    checks_to "$OUT/logs/$v-t2-snapshot.checks"
    local verdict
    verdict=$(judge_own_kernel "$OUT/logs/$v-t2-snapshot.checks" "$KERNEL_A_VERSION-lts" S1)
    record "$v" "T2 S1 entry" "$verdict" "${verdict%%:*}"
  else
    record "$v" "T2 S1 entry" "no start under Secure Boot" FAIL
    shot "$OUT/shots/$v-t2-snapshot-end.png" >/dev/null || true
  fi
  vm_stop
}

# report.md: one table, a row per check and a column per variant (the last value recorded)
cmd_report() {
  [[ -f $OUT/results.tsv ]] || { echo "error: no results yet" >&2; exit 1; }
  python3 - "$OUT/results.tsv" "$OUT/report.md" <<'EOP'
import sys
rows = {}
variants = []
for line in open(sys.argv[1], encoding="utf-8"):
    parts = line.rstrip("\n").split("\t")
    if len(parts) != 4:
        continue
    v, check, value, status = parts
    if v not in variants:
        variants.append(v)
    rows.setdefault(check, {})[v] = (value, status)
out = ["# Boot-loader trial", "", "| check | " + " | ".join(variants) + " |", "|---|" + "---|" * len(variants)]
for check, by in rows.items():
    cells = []
    for v in variants:
        value, status = by.get(v, ("", ""))
        cells.append(f"{status} {value}".strip().replace("|", "/") if value or status else "")
    out.append(f"| {check} | " + " | ".join(cells) + " |")
open(sys.argv[2], "w", encoding="utf-8").write("\n".join(out) + "\n")
EOP
  log "report: $OUT/report.md"
}

cmd_exec() {
  # exec VARIANT 'command': a normal start of the variant's disk, one command over the serial shell, output on stdout
  local v=$1
  shift
  if [[ $v == B0 ]]; then boot_disk B0 grub; else boot_image "$v"; fi
  ser --timeout 120 "$*" || true
  vm_poweroff
}
cmd_live() {
  # live VARIANT 'command': the live ISO with the variant's disk attached, one command over its root shell (the disk is
  # opened and mounted on /target first)
  local v=$1
  shift
  vm_up iso "$v"
  live_ready >/dev/null
  ser --timeout 300 ". /mnt/trial/guest-lib.sh; open_target; $*; close_target" || true
  vm_poweroff
}
# chain VAR: one variant's steps in order; an error, or a FAIL after which the next steps cannot run (no start, no kernel B),
# ends it
cmd_chain() {
  local v=${1:?usage: chain B0|G|L|S}
  if [[ $v == B0 ]]; then
    cmd_baseline
    return 0
  fi
  cmd_prepare "$v"
  cmd_snapshots "$v"
  cmd_own_kernel "$v"
  cmd_secureboot "$v"
  cmd_tamper "$v"
  cmd_timing "$v"
  cmd_rollback "$v"
}

# every variant's chain in a process of its own (under this run's lock), so an error ends that variant only; then the report
cmd_all() {
  local v
  [[ -e $OUT/base.qcow2 ]] || cmd_base
  for v in B0 G L S; do
    BOOT_TRIAL_PARENT=$$ "$HERE/boot-trial.sh" chain "$v" || log "$v stopped at an error: see logs/ and results.tsv"
  done
  cmd_report
}

main() {
  local cmd=${1:-} pid
  shift || true
  case $cmd in
    report) cmd_report; return ;;
    base | baseline | prepare | snapshots | own-kernel | secureboot | rollback | tamper | timing | live | exec | chain | all) ;;
    *) sed -n '2,/^set -euo/p' "$0" | sed '$d' | cut -c3- >&2; exit 2 ;;
  esac
  # one run per OUT: a second one would take the sockets and the VM of the first (all's own chains run under its lock)
  if [[ ${BOOT_TRIAL_PARENT:-} != "$PPID" ]]; then
    exec 9>"$OUT/.driver.lock"
    flock -n 9 || { echo "error: another boot-trial run uses $OUT" >&2; exit 1; }
  fi
  if pid=$(vm_pid); then echo "error: a VM of $OUT still runs (pid $pid): stop it first" >&2; exit 1; fi
  trap vm_stop EXIT
  build_trial_img
  case $cmd in
    base) cmd_base ;;
    prepare) cmd_prepare "$@" ;;
    baseline) cmd_baseline "$@" ;;
    snapshots) cmd_snapshots "$@" ;;
    own-kernel) cmd_own_kernel "$@" ;;
    secureboot) cmd_secureboot "$@" ;;
    rollback) cmd_rollback "$@" ;;
    tamper) cmd_tamper "$@" ;;
    timing) cmd_timing "$@" ;;
    live) cmd_live "$@" ;;
    exec) cmd_exec "$@" ;;
    chain) cmd_chain "$@" ;;
    all) cmd_all ;;
  esac
}
main "$@"
exit $?
