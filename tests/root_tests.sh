#!/usr/bin/env bash
# Runs every test marked "# needs: root" as CI does (job root in .github/workflows/checks.yml): as root, in a container or a VM
# that is thrown away, with the programs of `cargo build --release` in packages/tools. It fails when a part of a test is skipped.
#
# Not on a computer that somebody uses: the tests attach loop devices, mount images and switch a swap file on.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
((EUID == 0)) || { echo "root_tests.sh: needs root" >&2; exit 1; }
export LABYRINTH_NO_SKIP=1 SUDO=
if ! busctl --system status >/dev/null 2>&1; then   # a container: nothing runs there yet
  mkdir -p /run/dbus && dbus-daemon --system --fork
fi
if ! udisksctl status >/dev/null 2>&1; then
  /usr/lib/udisks2/udisksd >/dev/null 2>&1 &
  for _ in {1..50}; do udisksctl status >/dev/null 2>&1 && break; sleep 0.2; done
fi
if [[ ! -d /sys/firmware/efi ]]; then
  # labyrinth-rescue repairs a boot loader only on a computer that started through UEFI. It looks for this folder, and what would
  # read or write the firmware is a stand-in in its test.
  mount -t tmpfs tmpfs /sys/firmware && mkdir /sys/firmware/efi
fi
ran=0
for t in tests/test_*.sh; do
  grep -q '^# needs: root' "$t" || continue
  echo "== $t"
  bash "$t"
  ran=$((ran + 1))
done
((ran)) || { echo "root_tests.sh: found no test that needs root" >&2; exit 1; }
echo "$ran tests ran, nothing was skipped"
