#!/usr/bin/env bash
# Pure helpers of scripts/vm/boot-trial.sh, sourced by it and by tests/test_boot_trial.sh. Nothing here starts a VM.
#   median_ms N...                  the median of the numbers (integer milliseconds; the mean of the middle two when even)
#   range_ms N...                   "min-max" of the numbers
#   space_per_version FIRST LAST N  bytes per extra kernel version when N versions were added between two df readings
#   judge_own_kernel FILE KERNEL MARK
#                                   FILE holds guest-checks.sh's KEY=VALUE lines from an older snapshot's start: prints PASS
#                                   when the snapshot started with its own kernel (KERNEL), its modules present and loadable, an
#                                   overlay as root and its mark (MARK), else FAIL:<first reason>
#   judge_control FILE N            the negative control's start (snapshot N's system with the newer kernel), when a shell came:
#                                   PASS when snapshot N's subvolume is the root and modprobe fails, else FAIL:<reason>
#   judge_rollback FILE KERNEL MARK after a rollback to the older snapshot and a normal start: PASS when the root is not an
#                                   overlay (a snapshot entry would be one), the kernel is the snapshot's own (KERNEL), its
#                                   modules load and the mark is MARK, else FAIL:<first reason>
#   loader_ok VARIANT FILE          PASS when the loader that reported itself (LOADER, the Boot Loader Interface's LoaderInfo)
#                                   is the variant's: GRUB for G, systemd-boot for S, Limine for L; else FAIL:<what started>
median_ms() {
  local sorted n
  (($# > 0)) || { echo "median_ms: no numbers" >&2; return 1; }
  mapfile -t sorted < <(printf '%s\n' "$@" | sort -n)
  n=${#sorted[@]}
  if ((n % 2)); then
    echo "${sorted[n / 2]}"
  else
    echo $(((sorted[n / 2 - 1] + sorted[n / 2]) / 2))
  fi
}

range_ms() {
  printf '%s\n' "$@" | sort -n | sed -n '1p;$p' | paste -sd- -
}

space_per_version() {
  local first=$1 last=$2 n=$3
  ((n > 0)) || { echo "space_per_version: no versions" >&2; return 1; }
  echo $(((last - first) / n))
}

judge_own_kernel() {
  local file=$1 want_kernel=$2 want_mark=$3 kernel moddir modprobe root mark
  kernel=$(sed -n 's/^KERNEL=//p' "$file" | head -n1)
  moddir=$(sed -n 's/^MODDIR=//p' "$file" | head -n1)
  modprobe=$(sed -n 's/^MODPROBE=//p' "$file" | head -n1)
  root=$(sed -n 's/^ROOT=//p' "$file" | head -n1)
  mark=$(sed -n 's/^MARK=//p' "$file" | head -n1)
  [[ $kernel == "$want_kernel" ]] || { echo "FAIL:kernel is ${kernel:-none}, wanted $want_kernel"; return 0; }
  [[ $moddir == yes ]] || { echo "FAIL:/usr/lib/modules/$want_kernel is missing"; return 0; }
  [[ $modprobe == ok ]] || { echo "FAIL:modprobe dummy failed"; return 0; }
  [[ $root == overlay* ]] || { echo "FAIL:root is not an overlay (${root:-none})"; return 0; }
  [[ $mark == "$want_mark" ]] || { echo "FAIL:mark is ${mark:-none}, wanted $want_mark"; return 0; }
  echo PASS
}

check_value() { sed -n "s/^$2=//p" "$1" | head -n1; }

judge_control() {
  local file=$1 n=$2 cmdline modprobe
  cmdline=$(check_value "$file" CMDLINE)
  modprobe=$(check_value "$file" MODPROBE)
  [[ $cmdline == *"subvol=@/.snapshots/$n/snapshot"* ]] || { echo "FAIL:snapshot $n is not the root, another entry started"; return 0; }
  [[ $modprobe == fail ]] || { echo "FAIL:modprobe works, the newer kernel found its modules"; return 0; }
  echo PASS
}

judge_rollback() {
  local file=$1 want_kernel=$2 want_mark=$3 kernel
  [[ $(check_value "$file" ROOT) != overlay* ]] || { echo "FAIL:root is an overlay: a snapshot entry started, not the rolled-back system"; return 0; }
  kernel=$(check_value "$file" KERNEL)
  [[ $kernel == "$want_kernel" ]] || { echo "FAIL:kernel is ${kernel:-none}, wanted $want_kernel"; return 0; }
  [[ $(check_value "$file" MODDIR) == yes ]] || { echo "FAIL:/usr/lib/modules/$want_kernel is missing"; return 0; }
  [[ $(check_value "$file" MODPROBE) == ok ]] || { echo "FAIL:modprobe dummy failed"; return 0; }
  [[ $(check_value "$file" MARK) == "$want_mark" ]] || { echo "FAIL:mark is $(check_value "$file" MARK), wanted $want_mark"; return 0; }
  echo PASS
}

loader_ok() {
  local v=$1 file=$2 loader
  loader=$(check_value "$file" LOADER)
  case $v in
    G) [[ $loader == GRUB* ]] ;;
    S) [[ $loader == systemd-boot* ]] ;;
    L) [[ $loader == Limine* ]] ;;
    *) false ;;
  esac && { echo PASS; return 0; }
  echo "FAIL:${loader:-a loader without the Boot Loader Interface} started"
}
