#!/usr/bin/env bash
# boot-trial's pure helpers (scripts/vm/boot-trial/lib.sh), on recorded guest outputs: no VM.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
# shellcheck source=../scripts/vm/boot-trial/lib.sh
. "$here/scripts/vm/boot-trial/lib.sh"
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# median and range
check "median of an odd count" "[[ \$(median_ms 900 100 500) == 500 ]]"
check "median of an even count is the mean of the middle two" "[[ \$(median_ms 400 100 300 200) == 250 ]]"
check "median of one number" "[[ \$(median_ms 7) == 7 ]]"
check "median sorts numerically, not as text" "[[ \$(median_ms 9 10 100) == 10 ]]"
check "range" "[[ \$(range_ms 300 100 200) == 100-300 ]]"
check "median of nothing fails" "! median_ms 2>/dev/null"

# space per version
check "bytes per added version" "[[ \$(space_per_version 100000000 250000000 3) == 50000000 ]]"
check "zero versions fails" "! space_per_version 1 2 0 2>/dev/null"

# T1's judge, on recorded outputs of the guest checks
good() { cat >"$tmp/$1" <<EOC
KERNEL=6.18.66-1-lts
MODDIR=yes
MODPROBE=ok
ROOT=overlay overlay
MARK=S1
EOC
}
good ok
check "an older snapshot with its own kernel passes" "[[ \$(judge_own_kernel '$tmp/ok' 6.18.66-1-lts S1) == PASS ]]"
sed 's/^KERNEL=.*/KERNEL=6.18.67-1-lts/' "$tmp/ok" >"$tmp/wrongkernel"
check "the wrong kernel fails" "[[ \$(judge_own_kernel '$tmp/wrongkernel' 6.18.66-1-lts S1) == FAIL:kernel* ]]"
sed 's/^MODDIR=.*/MODDIR=no/;s/^MODPROBE=.*/MODPROBE=fail/' "$tmp/ok" >"$tmp/nomod"
check "missing modules fail" "[[ \$(judge_own_kernel '$tmp/nomod' 6.18.66-1-lts S1) == FAIL:*modules* ]]"
sed 's/^MODPROBE=.*/MODPROBE=fail/' "$tmp/ok" >"$tmp/noprobe"
check "a module that does not load fails" "[[ \$(judge_own_kernel '$tmp/noprobe' 6.18.66-1-lts S1) == FAIL:modprobe* ]]"
sed 's/^ROOT=.*/ROOT=btrfs \/dev\/mapper\/labyrinth-root/' "$tmp/ok" >"$tmp/ro"
check "a read-only root without an overlay fails" "[[ \$(judge_own_kernel '$tmp/ro' 6.18.66-1-lts S1) == FAIL:root* ]]"
sed 's/^MARK=.*/MARK=post/' "$tmp/ok" >"$tmp/mark"
check "the wrong mark fails" "[[ \$(judge_own_kernel '$tmp/mark' 6.18.66-1-lts S1) == FAIL:mark* ]]"

# the negative control: snapshot N's system with the newer kernel must not load modules
cat >"$tmp/ctl" <<'EOC'
KERNEL=6.18.67-1-lts
MODPROBE=fail
CMDLINE=quiet root=/dev/mapper/labyrinth-root rootflags=subvol=@ rootflags=subvol=@/.snapshots/2/snapshot systemd.volatile=overlay
EOC
check "the control on snapshot 2 without modules passes" "[[ \$(judge_control '$tmp/ctl' 2) == PASS ]]"
sed 's/^MODPROBE=.*/MODPROBE=ok/' "$tmp/ctl" >"$tmp/ctlmod"
check "a control whose modules load fails" "[[ \$(judge_control '$tmp/ctlmod' 2) == FAIL:modprobe* ]]"
sed 's#^CMDLINE=.*#CMDLINE=quiet root=/dev/mapper/labyrinth-root rootflags=subvol=@#' "$tmp/ctl" >"$tmp/ctldefault"
check "the default entry started instead of the control fails" "[[ \$(judge_control '$tmp/ctldefault' 2) == FAIL:snapshot* ]]"
check "snapshot 2's control is not snapshot 20's" "[[ \$(judge_control '$tmp/ctl' 20) == FAIL:snapshot* ]]"

# a rollback: the snapshot's kernel and modules on a normal (not overlay) root
cat >"$tmp/rb" <<'EOC'
KERNEL=6.18.66-1-lts
MODDIR=yes
MODPROBE=ok
ROOT=btrfs /dev/mapper/labyrinth-root[/@]
MARK=S1
EOC
check "a rollback with its own kernel passes on a normal root" "[[ \$(judge_rollback '$tmp/rb' 6.18.66-1-lts S1) == PASS ]]"
sed 's/^KERNEL=.*/KERNEL=6.18.67-1-lts/;s/^MODDIR=.*/MODDIR=no/;s/^MODPROBE=.*/MODPROBE=fail/' "$tmp/rb" >"$tmp/rbnew"
check "a rollback that starts the newer kernel fails" "[[ \$(judge_rollback '$tmp/rbnew' 6.18.66-1-lts S1) == FAIL:kernel* ]]"
sed 's/^MARK=.*/MARK=post/' "$tmp/rb" >"$tmp/rbmark"
check "a rollback to the wrong system fails" "[[ \$(judge_rollback '$tmp/rbmark' 6.18.66-1-lts S1) == FAIL:mark* ]]"
sed 's/^ROOT=.*/ROOT=overlay overlay/' "$tmp/rb" >"$tmp/rbov"
check "S1's own snapshot entry is not a rollback" "[[ \$(judge_rollback '$tmp/rbov' 6.18.66-1-lts S1) == FAIL:root* ]]"

# which loader started
printf 'LOADER=systemd-boot 262.2-1-arch\n' >"$tmp/lsd"
printf 'LOADER=Limine 12.11.3\n' >"$tmp/llim"
printf 'LOADER=GRUB 2.16\n' >"$tmp/lgrub"
printf 'LOADER=\n' >"$tmp/lnone"
check "systemd-boot is S's loader" "[[ \$(loader_ok S '$tmp/lsd') == PASS ]]"
check "Limine is L's loader" "[[ \$(loader_ok L '$tmp/llim') == PASS ]]"
check "GRUB is G's loader" "[[ \$(loader_ok G '$tmp/lgrub') == PASS ]]"
check "nothing reported on G fails" "[[ \$(loader_ok G '$tmp/lnone') == FAIL:* ]]"
check "systemd-boot on L fails" "[[ \$(loader_ok L '$tmp/lsd') == FAIL:systemd-boot* ]]"
check "Limine on G fails" "[[ \$(loader_ok G '$tmp/llim') == FAIL:Limine* ]]"
check "nothing reported on S fails" "[[ \$(loader_ok S '$tmp/lnone') == FAIL:* ]]"

echo "$pass passed, $fail failed"
[[ $fail == 0 ]]
