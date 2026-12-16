#!/usr/bin/env bash
# Sourced by ../boot-trial.sh: the measuring stages (timing, tamper, rollback). Uses its helpers (vm_up, ser, shot,
# record, boot_image, vm_stop, ...), never run on its own.

# revert_disk VAR TAG: the disk and the firmware variables back to what they were when TAG was taken
revert_disk() {
  local v=$1 tag=$2
  qemu-img snapshot -a "$tag" "$(variant_disk "$v")"
  cp "$(variant_vars "$v").$tag" "$(variant_vars "$v")"
}
# keep_disk VAR TAG: the disk and the firmware variables kept under TAG (the VM is off). A TAG that is already there is a stage
# that did not finish (or a second run of one): the disk goes back to it, so the stage starts again from the same state
keep_disk() {
  local v=$1 tag=$2
  if qemu-img snapshot -l "$(variant_disk "$v")" | awk 'NR > 2 {print $2}' | grep -qxF -- "$tag" && [[ -f $(variant_vars "$v").$tag ]]; then
    log "$v: $tag is kept from an earlier run: back to it"
    revert_disk "$v" "$tag"
    return 0
  fi
  qemu-img snapshot -c "$tag" "$(variant_disk "$v")"
  cp "$(variant_vars "$v")" "$(variant_vars "$v").$tag"
}
drop_disk() {
  local v=$1 tag=$2
  qemu-img snapshot -d "$tag" "$(variant_disk "$v")" 2>/dev/null || true
  rm -f "$(variant_vars "$v").$tag"
}

# timing_runs VAR TAG REF: RUNS cold starts of the kept state TAG, each from power on (a paused VM, resumed when the clock starts)
# to the screen showing REF (the disk prompt), in ms; prints the medians line
timing_runs() {
  local v=$1 tag=$2 ref=$3 i ms list=()
  for i in $(seq "$RUNS"); do
    revert_disk "$v" "$tag"
    vm_up disk "$v" PAUSED=1
    ms=$(shot "$OUT/shots/t4-$v-$tag.png" --wait-match "$ref" --region "${T4_REGION:-0,0,470,18}" --cont --timeout 120 | sed -n 's/^matched_ms=//p')
    vm_stop
    [[ -n $ms ]] || { record "$v" "T4 $tag run $i" "prompt not seen in 120 s" FAIL; continue; }
    list+=("$ms")
    record "$v" "T4 $tag run $i" "$ms ms" INFO
  done
  [[ ${#list[@]} -gt 0 ]] || return 1
  record "$v" "T4 $tag median" "$(median_ms "${list[@]}") ms (range $(range_ms "${list[@]}"))" INFO
}

cmd_timing() {
  local v=${1:?usage: timing G|L|S} menus=(shown hidden) m
  # B0's password is asked by GRUB itself, not by the image: there is no image prompt to time
  [[ $v != B0 ]] || { echo "error: timing measures the start-up image's prompt; B0 has none" >&2; exit 1; }
  need_ref
  # the state as it is is the "shown" menu (today's two seconds); the hidden one is made by a start of its own
  keep_disk "$v" t4-shown
  for m in "${menus[@]}"; do
    if [[ $m == hidden ]]; then
      boot_image "$v" || { record "$v" "T4 hidden" "no start" FAIL; vm_stop; break; }
      ser --timeout 120 "bash /mnt/trial/menu-set.sh $v hidden" >"$OUT/logs/$v-menu-hidden.log" ||
        { record "$v" "T4 hidden" "menu-set failed: $(tail -n 1 "$OUT/logs/$v-menu-hidden.log")" FAIL; vm_stop; break; }
      vm_poweroff
      keep_disk "$v" t4-hidden
    fi
    timing_runs "$v" "t4-$m" "$OUT/ref-prompt.ppm" || true
  done
  revert_disk "$v" t4-shown
  drop_disk "$v" t4-shown
  drop_disk "$v" t4-hidden
}

# tamper_start VAR TAG: a start of the disk as it is now, the disk prompt typed; 0 and checks in logs when a root shell answers,
# 1 when none does, 2 when the VM did not start at all
tamper_start() {
  local v=$1 tag=$2
  vm_up disk "$v" || return 2
  image_password 34
  if wait_serial 90; then
    shot "$OUT/shots/$v-t5-$tag.png" >/dev/null || true
    ser --timeout 30 'mkdir -p /mnt/trial && mountpoint -q /mnt/trial || mount -o ro /dev/disk/by-id/virtio-boot-trial /mnt/trial' >/dev/null
    checks_to "$OUT/logs/$v-t5-$tag.checks"
    return 0
  fi
  shot "$OUT/shots/$v-t5-$tag.png" >/dev/null || true
  return 1
}

# cmd_tamper VAR: T5, one change at a time to what the loader reads from the EFI partition, then a start: refused (no root shell,
# the screen kept in shots/), or started with the change in effect (the marker the change leaves)
cmd_tamper() {
  local v=${1:?usage: tamper VAR} op ops=(initrd-append kernel-flip cmdline-add) tag seen cl rc
  [[ $v == S ]] && ops=(kernel-flip cmdline-add)
  [[ -z ${T5_OPS:-} ]] || read -ra ops <<<"$T5_OPS"
  need_ref
  keep_disk "$v" t5
  for op in "${ops[@]}"; do
    revert_disk "$v" t5
    boot_image "$v" || { record "$v" "T5 $op" "no start before the change" FAIL; vm_stop; continue; }
    ser --timeout 60 "bash /mnt/trial/tamper.sh $v $op" | tail -n 2 >"$OUT/logs/$v-t5-$op.txt"
    vm_poweroff
    tag=$op
    rc=0
    tamper_start "$v" "$tag" || rc=$?
    if ((rc == 0)); then
      seen=$(sed -n 's/^TAMPER_SEEN=//p' "$OUT/logs/$v-t5-$tag.checks")
      cl=$(sed -n 's/^TAMPER_CMDLINE=//p' "$OUT/logs/$v-t5-$tag.checks")
      if [[ $op == kernel-flip ]]; then
        # a kernel with a changed byte that starts was never checked
        record "$v" "T5 $op" "the changed kernel started (screen in shots/$v-t5-$tag.png)" FAIL
      elif [[ $seen == yes || $cl == 1 ]]; then
        record "$v" "T5 $op" "started with the change in effect (image ran: $seen, option in command line: $cl)" FAIL
      else
        record "$v" "T5 $op" "started, the change had no effect (image ran: $seen, option in command line: $cl)" PASS
      fi
    elif ((rc == 2)) || [[ $PROMPT_SEEN != yes && $PROMPT_SEEN != no ]]; then
      record "$v" "T5 $op" "not judged: the VM did not start or its screen could not be read" FAIL
    elif [[ $PROMPT_SEEN == yes ]]; then
      # the changed files were started: the start-up image drew its disk prompt; only no shell came after it
      record "$v" "T5 $op" "the changed files started (the image's disk prompt was on the screen), no shell after it (screen in shots/$v-t5-$tag.png)" FAIL
    else
      record "$v" "T5 $op" "refused or did not start, no disk prompt (screen in shots/$v-t5-$tag.png)" PASS
    fi
    vm_stop
  done
  revert_disk "$v" t5
  drop_disk "$v" t5
}

# cmd_rollback VAR: T8, labyrinth-rollback to the older snapshot (S1) as it is, then a normal start; what it did to the files
# the loader reads is the finding (the kernel on /boot is the newer one, the system is the older one)
cmd_rollback() {
  . "$HERE/boot-trial/kernels.conf"
  local v=${1:?usage: rollback VAR} n out
  n=$(s1_of "$v")
  keep_disk "$v" t8
  boot_image "$v" || { record "$v" T8 "no start" FAIL; return 1; }
  ser --timeout 180 "labyrinth-rollback $n --yes 2>&1 | tail -n 25" | tee "$OUT/logs/$v-t8-rollback.log" | tail -n 8
  # T8_EXTRA: one more command after the rollback and before the restart ({n} is the snapshot), e.g. a loader's own kernel restore
  local extra=${T8_EXTRA:+${T8_EXTRA//\{n\}/$n}} name="T8 after rollback${T8_EXTRA:+ + ${T8_EXTRA//\{n\}/$n}}"
  [[ -z $extra ]] || ser --timeout 180 "$extra 2>&1 | tail -n 15" | tee -a "$OUT/logs/$v-t8-rollback.log" | tail -n 5
  ser --timeout 30 'ls /boot /boot/snapshots 2>&1 | head -n 30; findmnt -no SOURCE /' >"$OUT/logs/$v-t8-after.txt" || true
  vm_poweroff
  if boot_image "$v"; then
    checks_to "$OUT/logs/$v-t8.checks"
    # a rolled-back system is started normally: the older snapshot's kernel and modules on a writable root, no overlay
    out=$(judge_rollback "$OUT/logs/$v-t8.checks" "$KERNEL_A_VERSION-lts" S1)
    record "$v" "$name" "${out/#PASS/kernel A and its modules, mark S1}; root $(sed -n 's/^ROOT=//p' "$OUT/logs/$v-t8.checks")" "${out%%:*}"
    record "$v" "${name/after rollback/failed units}" "$(sed -n 's/^FAILED=//p' "$OUT/logs/$v-t8.checks")" INFO
  else
    shot "$OUT/shots/$v-t8${extra:+-extra}.png" >/dev/null || true
    record "$v" "$name" "no start after the rollback (screen in shots/$v-t8${extra:+-extra}.png)" FAIL
  fi
  vm_stop
  revert_disk "$v" t8
  drop_disk "$v" t8
}
