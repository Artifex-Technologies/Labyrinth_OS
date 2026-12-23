#!/usr/bin/env bash
# The ISO's checksum (LAB-108): scripts/build.sh writes NAME.iso.sha256 beside each ISO mkarchiso makes, in sha256sum's format
# with the bare file name, so `sha256sum -c NAME.iso.sha256` in that folder checks it. Runs build.sh's iso_checksum on its own
# on made-up files (the build itself needs root) and reads where build.sh calls it; no root.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
b=$here/scripts/build.sh
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
t=$(mktemp -d)

fn=$(sed -n '/^iso_checksum() {$/,/^}$/p' "$b")
check "build.sh has the function" "[[ -n \$fn ]]"
eval "$fn"

out=$t/out; mkdir -p "$out"
iso=labyrinth-1.0.0-2026.12.05-x86_64.iso
head -c 1048576 /dev/urandom >"$out/$iso"
cd "$t" || exit 1
iso_checksum "$out/$iso"; rc=$?
check "it succeeds" "[[ $rc == 0 ]]"
check "it leaves the caller's folder as it was" "[[ \$PWD == '$t' ]]"
check "NAME.iso.sha256 is beside the ISO" "[[ -f '$out/$iso.sha256' ]]"
check "one line: the ISO's hash, two spaces, the bare file name" \
  "[[ \$(cat '$out/$iso.sha256') == \"\$(sha256sum <'$out/$iso' | cut -d' ' -f1)  $iso\" ]]"
check "sha256sum -c checks it in that folder" "(cd '$out' && sha256sum -c '$iso.sha256' >/dev/null)"
check "no partial file is left" "[[ ! -e '$out/$iso.sha256.part' ]]"
printf 'x' >>"$out/$iso"
check "and a changed ISO fails the check" "! (cd '$out' && sha256sum -c '$iso.sha256' >/dev/null 2>&1)"
iso_checksum "$out/$iso"
check "a second run writes the new hash over the old one" "(cd '$out' && sha256sum -c '$iso.sha256' >/dev/null)"
preset=labyrinth-minimal-1.0.0-2026.12.05-x86_64.iso
: >"$out/$preset"
check "a preset's ISO gets its own" "iso_checksum '$out/$preset' && (cd '$out' && sha256sum -c '$preset.sha256' >/dev/null)"
mkdir -p "$t/no-write"; : >"$t/no-write/a.iso"; chmod a-w "$t/no-write"
if [[ $EUID -ne 0 ]]; then
  check "a folder it cannot write to is an error" "! iso_checksum '$t/no-write/a.iso' 2>/dev/null"
fi
chmod u+w "$t/no-write"

# build.sh marks the time before mkarchiso and, after the image's checks, writes the checksum of each ISO newer than the mark
line() { grep -n -m1 -F -- "$1" "$b" | cut -d: -f1; }
mk=$(line 'mkarchiso -v -w')
check "the mark is set right before mkarchiso" "(( \$(line 'touch -- \"\$started\"') < $mk && \$(line 'touch -- \"\$started\"') > $mk - 4 ))"
check "the checksums come after mkarchiso and the image's AppArmor check" \
  "(( \$(line 'iso_checksum \"\$iso\"') > \$(line 'test_apparmor_profiles.py\" OnTheImage') && \$(line 'test_apparmor_profiles.py\" OnTheImage') > $mk ))"
check "for each ISO in the output folder newer than the mark" \
  "grep -qF -- \"find \\\"\\\$out_dir\\\" -maxdepth 1 -type f -name '*.iso' -newer \\\"\\\$started\\\" -print0\" '$b'"
check "the header says so" "grep -qF 'out/labyrinth-VERSION-DATE-x86_64.iso.sha256' '$b'"

cd / || exit 1
rm -rf "$t"
echo; echo "$pass passed, $fail failed"
((fail == 0))
