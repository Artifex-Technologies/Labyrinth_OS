#!/usr/bin/env bash
# The ISO gets only what git tracks in profile/ (LAB-117): scripts/build.sh's copy_profile copies the tracked files into the
# work copy and names each untracked one it leaves out; outside a git checkout it copies the whole folder. Runs the function
# on its own on a made-up checkout (the build itself needs root); no root.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
b=$here/scripts/build.sh
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
t=$(mktemp -d)

fn=$(sed -n '/^copy_profile() {$/,/^}$/p' "$b")
check "build.sh has the function" "[[ -n \$fn ]]"
eval "$fn"

r=$t/checkout
mkdir -p "$r/profile/airootfs/usr/bin" "$r/profile/airootfs/etc/x"
echo 'iso_name="labyrinth"' >"$r/profile/profiledef.sh"
printf '#!/bin/sh\n' >"$r/profile/airootfs/usr/bin/tool"; chmod 755 "$r/profile/airootfs/usr/bin/tool"
echo conf >"$r/profile/airootfs/etc/x/a.conf"
ln -s a.conf "$r/profile/airootfs/etc/x/link.conf"
echo gone >"$r/profile/airootfs/etc/x/deleted.conf"
echo "name with space" >"$r/profile/airootfs/etc/x/two words.conf"
git -C "$r" init -q && git -C "$r" add -A && git -C "$r" -c user.name=t -c user.email=t@t commit -qm t
rm "$r/profile/airootfs/etc/x/deleted.conf"
mkdir -p "$r/profile/airootfs/usr/share/icons/Stray/apps"
echo png >"$r/profile/airootfs/usr/share/icons/Stray/apps/a.png"
echo stray >"$r/profile/airootfs/etc/x/stray.conf"

d=$t/work/profile
# shellcheck disable=SC2034 # read inside the checks
err=$(copy_profile "$r" "$d" 2>&1 >/dev/null); rc=$?
check "it succeeds, with a tracked file deleted in the checkout" "[[ $rc == 0 ]]"
check "tracked files are copied" "[[ -f '$d/profiledef.sh' && -f '$d/airootfs/etc/x/a.conf' && -f '$d/airootfs/etc/x/two words.conf' ]]"
check "an executable stays executable" "[[ -x '$d/airootfs/usr/bin/tool' ]]"
check "a link stays a link" "[[ -L '$d/airootfs/etc/x/link.conf' && \$(readlink '$d/airootfs/etc/x/link.conf') == a.conf ]]"
check "an untracked folder is left out" "[[ ! -e '$d/airootfs/usr/share/icons' ]]"
check "an untracked file is left out" "[[ ! -e '$d/airootfs/etc/x/stray.conf' ]]"
check "a deleted tracked file is not made up" "[[ ! -e '$d/airootfs/etc/x/deleted.conf' ]]"
check "each one left out is named" "grep -qF 'profile/airootfs/etc/x/stray.conf' <<<\"\$err\" && grep -qF 'profile/airootfs/usr/share/icons/Stray/apps/a.png' <<<\"\$err\""

p=$t/plain; mkdir -p "$p/profile/airootfs"; echo x >"$p/profile/airootfs/f"; echo y >"$p/profile/extra"
copy_profile "$p" "$t/work2/profile" 2>/dev/null
check "outside a git checkout, the whole folder" "[[ -f '$t/work2/profile/airootfs/f' && -f '$t/work2/profile/extra' ]]"

check "build.sh copies the profile with it" "grep -qF 'copy_profile \"\$repo_root\" \"\$profile_build_dir\"' '$b'"
check "and no longer with cp -r of the whole folder" "! grep -qE '^cp -r \"\\\$repo_root/profile\"' '$b'"

cd / || exit 1
rm -rf "$t"
echo; echo "$pass passed, $fail failed"
((fail == 0))
