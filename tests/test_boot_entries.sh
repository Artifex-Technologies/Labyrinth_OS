#!/usr/bin/env bash
# The install medium's boot menu (profile/efiboot/loader): the desktop starts at once from the stick (copytoram=n, so the
# boot does not wait for the image to be read into memory), and one entry runs it from memory for anyone who wants the
# stick out. The Rescue entries start the live system without its desktop and run labyrinth-rescue on the first console
# (docs/RESCUE.md).
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
e=$here/profile/efiboot/loader/entries
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }

linux=$(grep -l 'archisobasedir=' "$e"/*.conf)
bad=; for f in $linux; do [[ $(grep -o 'copytoram=[a-z]*' "$f" | wc -l) == 1 ]] || bad+=" ${f##*/}"; done
check "every system entry says copytoram once" "[[ -z '$bad' ]]"
ram=$(grep -l 'copytoram=y' "$e"/*.conf)
check "exactly one entry runs from memory" "[[ \$(wc -w <<<'$ram') == 1 ]]"
check "its title says so" "grep -q '^title .*run from memory' '$ram'"
default=$(awk '$1 == "default" {print $2}' "$here/profile/efiboot/loader/loader.conf")
check "the default entry exists and starts from the stick" "grep -q 'copytoram=n' '$e/$default'"
check "no two entries share a sort key" "[[ -z \$(grep -h '^sort-key' '$e'/*.conf | sort | uniq -d) ]]"

# the rescue: its entries, the unit they pull in, and the program it runs
unit=$here/profile/airootfs/etc/systemd/system/labyrinth-rescue.service
rescue=$(grep -l 'labyrinth.rescue=1' "$e"/*.conf)
n=$(wc -w <<<"$rescue"); speech=$(grep -l 'accessibility=on' $rescue | wc -l)
check "two Rescue entries, one with speech" "[[ $n == 2 && $speech == 1 ]]"
bad=; for f in $rescue; do
  for w in systemd.unit=multi-user.target systemd.wants=labyrinth-rescue.service copytoram=n; do grep -q "^options .* $w\( \|\$\)" "$f" || bad+=" ${f##*/}:$w"; done
  grep -q '^title .*rescue' "$f" || bad+=" ${f##*/}:title"
done
check "each starts without the desktop and pulls in the rescue's unit" "[[ -z '$bad' ]]"
check "the default entry is not a Rescue one" "! grep -q 'labyrinth.rescue' '$e/$default'"
check "the unit runs the rescue on the first console, only after a Rescue entry" \
  "grep -qx 'ConditionKernelCommandLine=labyrinth.rescue=1' '$unit' && grep -qx 'ExecStart=/usr/bin/labyrinth-rescue --console' '$unit' && grep -qx 'TTYPath=/dev/tty1' '$unit' && grep -qx 'Conflicts=getty@tty1.service' '$unit'"
check "the unit is the live medium's only" "grep -qx '/etc/systemd/system/labyrinth-rescue.service' '$here/profile/not-packaged.txt' && grep -q '\"/etc/systemd/system/labyrinth-rescue.service\"' '$here/packages/tools/src/install_cleanup.rs'"
check "the program is built and installed (labyrinth-tools)" \
  "grep -q '^name = \"labyrinth-rescue\"' '$here/packages/tools/Cargo.toml' && grep -q ' labyrinth-rescue ' '$here/packages/pkgbuilds/labyrinth-tools/PKGBUILD'"
check "arch-chroot is on the medium (arch-install-scripts)" "grep -qx 'arch-install-scripts' '$here/profile/packages.x86_64'"
echo; echo "$pass passed, $fail failed"
((fail == 0))
