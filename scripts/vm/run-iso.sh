#!/usr/bin/env bash
# Boot the built ISO in QEMU with UEFI (OVMF) and KVM, with a blank target disk to install onto.
#   scripts/vm/run-iso.sh iso        boot the ISO (live session) with the blank disk attached
#   scripts/vm/run-iso.sh disk       boot from the target disk only (after an install)
#   scripts/vm/run-iso.sh new        delete and recreate the blank disk and UEFI variables
# Headless. Screenshots and input: `QMP_SOCK="$OUT/qmp.sock" scripts/vm/qmp-shot.py` (its default socket is /root/vm/qmp.sock).
# Serial console (a root shell on the live ISO): socket $OUT/ser.sock, driven by `scripts/vm/serial.py --sock "$OUT/ser.sock"`
# (its default is /root/vmiso/ser.sock).
# Env: ACCEL (default -enable-kvm; "-accel tcg" for pure emulation), CPU (QEMU cpu model, default host), VGA_ARGS (display adapter args, default virtio-vga; try "-vga std"), DISK_GB (80), RAM (6G).
# Where things are, as root or as a normal user (the script needs no root; /dev/kvm is root:kvm 0660, so a user must be in the
# kvm group, or set ACCEL="-accel tcg" CPU=max: QEMU refuses -cpu host without KVM):
#   OUT      the VM's files (disk, UEFI variables, sockets, TPM state)   root: /root/vmiso      user: ~/.cache/labyrinth-vm
#   ISO      the ISO to boot (iso mode); default is the newest labyrinth-*.iso in ISO_DIR
#   ISO_DIR  where to look for it                                        root: /root/isoout     user: ~/.cache/labyrinth-vm/iso
# SECBOOT=1: Secure Boot firmware (OVMF_CODE.secboot.4m.fd, SMM on, the flash locked to the firmware). The variables file
# (OVMF_VARS.4m.fd) holds no keys, so the VM starts in setup mode: the installer can set Secure Boot up and its keys get enrolled
# at the installed system's first start. From the start after that Secure Boot is on (OVMF turns it on by itself once a platform
# key exists), so the stick (iso mode) then needs it switched off in OVMF's menu, or `new` for a fresh start. With SECBOOT=1 the
# firmware waits 5 s at the start (-boot menu=on,splash-time=5000; without it the window for the key is almost nothing on a
# headless VM): within those seconds `scripts/vm/qmp-shot.py shot.png --key esc` (with QMP_SOCK set as above) opens OVMF's boot
# device menu; `--key ret` on its first entry, EFI Firmware Setup, opens the setup, and Device Manager > Secure Boot Configuration
# (`--key down`, `--key ret`, each shot looked at) has the "Attempt Secure Boot" switch.
# OVMF keeps that switch ("Attempt Secure Boot") in $OUT/OVMF_VARS.fd, so a disk start after switching it off also runs with
# Secure Boot off: switch it on again in the same menu before a start that is meant to check Secure Boot.
# TPM=1: a software TPM 2.0 (swtpm, its state in $OUT/tpm, kept between runs; `new` wipes it). Never the computer's own TPM:
# nothing here passes a real device through. Labyrinth's Secure Boot on systemd-boot needs none (docs/INSTALLER.md), so a run
# without it checks that.
# The first run with SECBOOT=1 on variables made without it is fine (the same file); `new` starts over, setup mode again.
# Not while an ISO or package build runs (the VM takes 6 CPUs and RAM, and the build must have the machine): the script refuses.
# Nor while a VM of this OUT is already running: a lock on $OUT/.vm.lock, held by qemu until it exits, refuses a second start.
# PLAN=FILE (iso only): an unattended install for timing, with FILE a whole install plan (the installer window's JSON, the
# disk "/dev/vda"; Yggdrasil's docs/INSTALLER.md, "An unattended install in a virtual machine"). The plan goes on a second
# virtio drive (serial yggdrasil-plan, /dev/vdb) and the two boot words through systemd-boot's SMBIOS string. With PLAN_HOLD=1 the
# install does not start by itself, so the live system can be looked at first; then `systemctl start --no-block
# yggdrasil-install-unattended` in it. The install's lines:
#   scripts/vm/serial.py --sock "$OUT/ser.sock" --timeout 1800 'until journalctl -b -u yggdrasil-install-unattended -o cat | grep -qE "^(DONE|ERROR)"; do sleep 5; done; journalctl -b -u yggdrasil-install-unattended -o cat'
# DISK=FILE and VARS=FILE: another target disk (qcow2) and UEFI variables file instead of $OUT/disk.qcow2 and $OUT/OVMF_VARS.fd,
# for a copy-on-write overlay per test; both must exist, and `new` refuses to run while either is set (it would delete them).
# PAUSED=1: qemu starts stopped (-S): `scripts/vm/qmp-shot.py OUT.png --cont` (or QMP `cont`) lets it run, for timing from
# power-on.
# SERIAL_LOG=1: the serial console is also written to $OUT/serial.log (what the guest printed, kernel and boot messages included).
# CACHE=WORD: how QEMU writes the target disk (its cache= word). By default (writeback) what the guest has synced survives a VM that
# is killed. unsafe is quicker and loses writes at random then; with directsync a kill is what a power cut is.
# SMBIOS=LINES: SMBIOS strings (type 11) for the guest, one on each line, spaces and commas as they are, e.g.
#   SMBIOS='io.systemd.boot.kernel-cmdline-extra=systemd.unit=multi-user.target quiet'     (this name not together with PLAN)
set -eu
if [[ $EUID -eq 0 ]]; then
  OUT=${OUT:-/root/vmiso}
  ISO_DIR=${ISO_DIR:-/root/isoout}
else
  OUT=${OUT:-${XDG_CACHE_HOME:-$HOME/.cache}/labyrinth-vm}
  ISO_DIR=${ISO_DIR:-$OUT/iso}
fi
MODE=${1:-iso}
case $MODE in iso | disk | new) ;; *) echo "usage: $0 iso|disk|new" >&2; exit 2 ;; esac
# mkarchiso and scripts/build.sh are bash scripts (their process name is bash): matched by the interpreter and the script at
# the start of the command line; labyrinth-publish-repo runs between the package builds' makepkg runs
# (bash options may sit between the interpreter and the script: bash -x scripts/build.sh)
if pgrep -x makepkg >/dev/null || pgrep -f '^[^ ]*bash( -[^ ]+)* [^ ]*/mkarchiso( |$)' >/dev/null \
  || pgrep -f '^[^ ]*bash( -[^ ]+)* ([^ ]*/)?scripts/build\.sh( |$)' >/dev/null || pgrep -f '^[^ ]*labyrinth-publish-repo( |$)' >/dev/null; then
  echo "error: an ISO or package build is running: start the VM after it" >&2
  exit 1
fi
# one VM, one swtpm and one disk per OUT: a lock held from here on (qemu keeps descriptor 9 through the final exec; swtpm is
# started without it), so two quick starts cannot both pass. Nothing below deletes the lock file.
mkdir -p "$OUT"
exec 9>"$OUT/.vm.lock"
flock -n 9 || { echo "error: a VM of $OUT is already running (its disk, UEFI variables and TPM are in use)" >&2; exit 1; }
# a swtpm of an earlier run of this VM that is still there (qemu failed to start): stopped by its pid, only when it is ours
stop_swtpm() {
  local old
  [[ -f $OUT/tpm/swtpm.pid ]] || return 0
  old=$(cat "$OUT/tpm/swtpm.pid")
  if [[ $old =~ ^[0-9]+$ ]] && tr '\0' ' ' 2>/dev/null <"/proc/$old/cmdline" | grep -qF -- "$OUT/tpm/swtpm.sock"; then
    kill "$old" || true
    sleep 0.5
  fi
}
if [[ $MODE == iso ]]; then
  ISO=${ISO:-$(ls -t "$ISO_DIR"/labyrinth-*.iso 2>/dev/null | head -n1)}
  [[ -f ${ISO:-} ]] || { echo "error: no ISO: set ISO=FILE, or put labyrinth-*.iso in $ISO_DIR" >&2; exit 1; }
  [[ -z ${PLAN:-} || -f $PLAN ]] || { echo "error: PLAN=$PLAN is not a file" >&2; exit 1; }
  # (systemd-boot takes the first string of a name, and the plan's comes first)
  [[ -z ${PLAN:-} || $'\n'${SMBIOS:-} != *$'\n'io.systemd.boot.kernel-cmdline-extra=* ]] \
    || { echo "error: PLAN has boot words of its own: SMBIOS cannot set io.systemd.boot.kernel-cmdline-extra with it" >&2; exit 1; }
fi
DISK_GB=${DISK_GB:-80}
RAM=${RAM:-6G}
RES=${RES:-1720x720}
FW=/usr/share/edk2/x64
if [[ -n ${DISK:-}${VARS:-} ]]; then
  [[ $MODE != new ]] || { echo "error: new would delete the disk and variables, so it refuses while DISK or VARS is set" >&2; exit 1; }
  [[ -f ${DISK:-$OUT/disk.qcow2} && -f ${VARS:-$OUT/OVMF_VARS.fd} ]] || { echo "error: DISK=${DISK:-$OUT/disk.qcow2} and VARS=${VARS:-$OUT/OVMF_VARS.fd} must both exist" >&2; exit 1; }
fi
DISK=${DISK:-$OUT/disk.qcow2}
VARS=${VARS:-$OUT/OVMF_VARS.fd}
if [[ $MODE == new || ! -f $DISK ]]; then
  stop_swtpm
  rm -f "$DISK" "$VARS"
  rm -rf "${OUT:?}/tpm"
  qemu-img create -q -f qcow2 "$DISK" "${DISK_GB}G"
  cp "$FW/OVMF_VARS.4m.fd" "$VARS"
  [[ $MODE == new ]] && { echo "fresh disk, UEFI variables (no keys: setup mode) and TPM state in $OUT"; exit 0; }
fi
[[ -f $VARS ]] || cp "$FW/OVMF_VARS.4m.fd" "$VARS"
rm -f "$OUT/qmp.sock" "$OUT/ser.sock"
MACHINE=q35
CODE=OVMF_CODE.4m.fd
EXTRA=()
if [[ ${SECBOOT:-0} == 1 ]]; then
  # SMM, and the flash writable only by the firmware
  MACHINE=q35,smm=on
  CODE=OVMF_CODE.secboot.4m.fd
  EXTRA+=(-global driver=cfi.pflash01,property=secure,value=on -boot menu=on,splash-time=5000)
fi
if [[ ${TPM:-0} == 1 ]]; then
  command -v swtpm >/dev/null || { echo "error: TPM=1 needs swtpm (pacman -S swtpm)" >&2; exit 1; }
  mkdir -p "$OUT/tpm"
  stop_swtpm
  rm -f "$OUT/tpm/swtpm.sock"
  # a software TPM 2.0 for this VM only; it ends when qemu disconnects
  swtpm socket --tpm2 --tpmstate "dir=$OUT/tpm" --ctrl "type=unixio,path=$OUT/tpm/swtpm.sock" \
    --flags not-need-init,startup-clear --pid "file=$OUT/tpm/swtpm.pid" --log "file=$OUT/tpm/swtpm.log" --terminate --daemon 9>&- \
    || { echo "error: swtpm failed to start (see $OUT/tpm/swtpm.log)" >&2; exit 1; }
  for _ in $(seq 50); do [[ -S $OUT/tpm/swtpm.sock ]] && break; sleep 0.1; done
  [[ -S $OUT/tpm/swtpm.sock ]] || { echo "error: swtpm did not start (see $OUT/tpm/swtpm.log)" >&2; exit 1; }
  EXTRA+=(-chardev "socket,id=chrtpm,path=$OUT/tpm/swtpm.sock" -tpmdev emulator,id=tpm0,chardev=chrtpm -device tpm-tis,tpmdev=tpm0)
fi
if [[ ${SERIAL_LOG:-} == 1 ]]; then
  SERIAL_ARGS=(-chardev "socket,id=ser0,path=$OUT/ser.sock,server=on,wait=off,logfile=$OUT/serial.log" -serial chardev:ser0)
else
  SERIAL_ARGS=(-serial "unix:$OUT/ser.sock,server,nowait")
fi
TARGET=virtio-blk-pci,drive=target
# with a boot order from QEMU (the medium's, below) the firmware deletes the entries of every disk that is not in it: the install's too
[[ $MODE != iso ]] || TARGET+=,bootindex=1
# The virtual chipset's watchdog timer must not restart the VM. q35 starts with the timer not halted, so the guest's driver
# (iTCO_wdt) takes it for running and keeps setting it back every 15 s. After a resume from hibernation the timer is a new
# machine's, set to about 2 s, and the VM would be reset within half a minute.
ARGS=(${ACCEL:--enable-kvm} -cpu "${CPU:-host}" -smp 6 -m "$RAM" -machine "$MACHINE" -global ICH9-LPC.noreboot=true "${EXTRA[@]}"
  -drive "if=pflash,format=raw,readonly=on,file=$FW/$CODE"
  -drive "if=pflash,format=raw,file=$VARS"
  -drive "file=$DISK,if=none,id=target,format=qcow2,cache=${CACHE:-writeback}" -device "$TARGET"
  ${VGA_ARGS:--device virtio-vga,xres=${RES%x*},yres=${RES#*x}}
  -device qemu-xhci -device usb-kbd -device usb-tablet
  -nic user,model=virtio-net-pci
  -display none -qmp "unix:$OUT/qmp.sock,server,nowait"
  "${SERIAL_ARGS[@]}"
  -name labyrinth-iso)
[[ ${PAUSED:-} != 1 ]] || ARGS+=(-S)
if [[ $MODE == iso ]]; then
  ARGS+=(-drive "file=$ISO,media=cdrom,if=none,id=cd0,readonly=on" -device ide-cd,drive=cd0,bootindex=0)
  if [[ -n ${PLAN:-} ]]; then
    cp "$PLAN" "$OUT/plan.img" && truncate -s 1M "$OUT/plan.img"
    words=yggdrasil.install=unattended
    [[ ${PLAN_HOLD:-} == 1 ]] || words="systemd.wants=yggdrasil-install-unattended.service $words"
    ARGS+=(-drive "file=$OUT/plan.img,if=none,id=plan,format=raw,readonly=on" -device virtio-blk-pci,drive=plan,serial=yggdrasil-plan
      -smbios "type=11,value=io.systemd.boot.kernel-cmdline-extra=$words")
  fi
fi
while IFS= read -r line; do
  # (QEMU takes a comma for the end of the value unless it is doubled)
  [[ -z $line ]] || ARGS+=(-smbios "type=11,value=${line//,/,,}")
done <<<"${SMBIOS:-}"
exec qemu-system-x86_64 "${ARGS[@]}"
