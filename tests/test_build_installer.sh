#!/usr/bin/env bash
# scripts/build.sh stops when the installer among the local packages does not know Labyrinth's start-up presets (LAB-143). Runs its
# installer_fits on its own on made-up package databases (the build itself needs root) and reads where build.sh calls it; no root.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
b=$here/scripts/build.sh
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
t=$(mktemp -d)

fn=$(sed -n '/^installer_fits() {$/,/^}$/p' "$b")
check "build.sh has the function" "[[ -n \$fn ]]"
eval "$fn"

# a database as repo-add makes it, with these packages
repo() {
  rm -rf "${t:?}/db" "${t:?}/repo"; mkdir -p "$t/db" "$t/repo"
  local p
  for p in "$@"; do mkdir "$t/db/$p"; echo "%NAME%" >"$t/db/$p/desc"; done
  tar -C "$t/db" -czf "$t/repo/labyrinth.db" "$@"
}
for v in 1.1.0-137 1.1.0-200 1.1.1-1 1.2.0-1 2.0.0-3; do
  repo labyrinth-tools-1.1.0-9 "yggdrasil-installer-$v" yggdrasil-minos-1.1.0-3
  check "the installer $v is new enough" "installer_fits '$t/repo' 2>'$t/said' && [[ ! -s '$t/said' ]]"
done
for v in 1.0.0-135 1.1.0-6 1.1.0-136; do
  repo labyrinth-tools-1.1.0-9 "yggdrasil-installer-$v" yggdrasil-minos-1.1.0-300
  check "the installer $v is not" "! installer_fits '$t/repo' 2>'$t/said'"
  check "and one sentence says so" "[[ \$(wc -l <'$t/said') == 1 ]] && grep -qF 'repo/x86_64 has $v: update the Yggdrasil checkout' '$t/said'"
done
repo labyrinth-tools-1.1.0-9 yggdrasil-installer-extra-9.0.0-1
check "nor is none, whatever else has its name in its own" "! installer_fits '$t/repo' 2>'$t/said' && grep -qF 'has none' '$t/said'"

line() { grep -n -m1 -F -- "$1" "$b" | cut -d: -f1; }
check "build.sh asks before it makes anything" \
  "(( \$(line 'installer_fits \"\$repo_root/repo/x86_64\" || exit 1') < \$(line 'Preparing the work copy of profile/') ))"

rm -rf "${t:?}"
echo; echo "$pass passed, $fail failed"
((fail == 0))
