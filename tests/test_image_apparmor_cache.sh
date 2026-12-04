#!/usr/bin/env bash
# AppArmor's profiles compiled when the ISO is built (LAB-95, scripts/image-apparmor-cache.sh): the build's copy of airootfs gets
# this kernel's AppArmor features, the script and a pacman hook only when AppArmor is on here; inside the image the hook runs
# apparmor_parser as apparmor.service does but with those features and nothing loaded, only when the image has that kernel,
# and always removes itself; the check after mkarchiso fails when the hook's files are left or the cache is missing. Made-up
# folders and a stand-in apparmor_parser; no root.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
script=$here/scripts/image-apparmor-cache.sh
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
t=$(mktemp -d)
build=/usr/share/labyrinth/build-apparmor-cache
hook=/etc/pacman.d/hooks/zz-labyrinth-apparmor-cache.hook
kernel=7.3.6-3-cachyos

# a kernel's features folder, as securityfs has it (folders and small files)
features=$t/features
mkdir -p "$features/policy/versions" "$features/domain"
printf 'yes\n' >"$features/policy/versions/v9"
printf 'yes\n' >"$features/policy/set_load"
printf '0x0000000f\n' >"$features/domain/version"

# prepare: AppArmor on here
air=$t/airootfs; mkdir -p "$air"
out=$(LABYRINTH_AA_FEATURES=$features LABYRINTH_KERNEL=$kernel "$script" prepare "$air"); rc=$?
check "prepare succeeds" "[[ $rc == 0 ]]"
check "the features are copied file by file" "diff -r '$features' '$air$build/features' >/dev/null"
check "with the kernel they belong to" "[[ \$(cat '$air$build/kernel') == $kernel ]]"
check "the script goes in beside them" "cmp -s '$script' '$air$build/image-apparmor-cache.sh'"
check "the hook runs after the apparmor package is installed" \
  "grep -qx 'Target = apparmor' '$air$hook' && grep -qx 'When = PostTransaction' '$air$hook' && grep -qx 'Exec = /bin/bash $build/image-apparmor-cache.sh compile' '$air$hook'"
check "and says what it uses" "grep -q 'features of this computer.s kernel, $kernel' <<<\"\$out\""
# AppArmor off here: nothing goes into the image
air2=$t/airootfs2; mkdir -p "$air2"
out=$(LABYRINTH_AA_FEATURES=$t/none LABYRINTH_KERNEL=$kernel "$script" prepare "$air2"); rc=$?
check "AppArmor off here: prepare adds nothing" "[[ $rc == 0 && -z \$(ls -A '$air2') ]]"
check "and says the stick compiles at each start" "grep -q 'compiles its profiles at each start' <<<\"\$out\""

# compile, inside the image: a stand-in parser that records its arguments and writes a cache as the real one would
parser=$t/apparmor_parser
cat >"$parser" <<EOF
#!/bin/sh
echo "\$@" >"$t/parser-args"
mkdir -p "\$LABYRINTH_ROOT/var/cache/apparmor/26b63962.0"
printf 'features' >"\$LABYRINTH_ROOT/var/cache/apparmor/26b63962.0/.features"
for p in firefox vivaldi-bin steam; do printf 'compiled' >"\$LABYRINTH_ROOT/var/cache/apparmor/26b63962.0/\$p"; done
EOF
chmod +x "$parser"
image() {  # $1 = the image's kernel: a root after mkarchiso's pacstrap, with the build's files from prepare
  local r
  r=$(mktemp -d "$t/image.XXXXXX")
  mkdir -p "$r/usr/lib/modules/$1" "$r/etc/pacman.d/hooks" "$r${build%/*}"
  cp -r "$air$build" "$r${build%/*}/"
  cp "$air$hook" "$r$hook"
  echo "$r"
}
r=$(image $kernel)
out=$(LABYRINTH_ROOT=$r APPARMOR_PARSER=$parser "$script" compile); rc=$?
check "compile succeeds" "[[ $rc == 0 ]]"
check "the parser compiles /etc/apparmor.d with the features given, loading nothing, writing the cache" \
  "[[ \$(cat '$t/parser-args') == '--skip-kernel-load --write-cache --kernel-features $build/features -- /etc/apparmor.d' ]]"
check "says how many profiles it compiled" "grep -q 'AppArmor: 3 profiles compiled for kernel $kernel' <<<\"\$out\""
check "the hook, the features and the script are gone" "[[ ! -e $r$build && ! -e $r$hook ]]"
check "the cache stays" "[[ -f $r/var/cache/apparmor/26b63962.0/firefox ]]"
check "the check after mkarchiso finds it" \
  "LABYRINTH_AA_FEATURES=$features LABYRINTH_KERNEL=$kernel '$script' check '$r' | grep -q '3 profiles compiled in the image'"
# the image gets another kernel: no parser, no cache, still cleaned up
rm -f "$t/parser-args"
r2=$(image 7.3.7-1-cachyos)
out=$(LABYRINTH_ROOT=$r2 APPARMOR_PARSER=$parser "$script" compile); rc=$?
check "another kernel in the image: the parser does not run" "[[ $rc == 0 && ! -e $t/parser-args && ! -e $r2/var/cache/apparmor ]]"
check "and it says so" "grep -q 'no compiled profiles: the image.s kernel is not $kernel' <<<\"\$out\""
check "the hook, the features and the script are gone there too" "[[ ! -e $r2$build && ! -e $r2$hook ]]"
check "the check after mkarchiso passes: no cache was due" \
  "LABYRINTH_AA_FEATURES=$features LABYRINTH_KERNEL=$kernel '$script' check '$r2' >/dev/null"
# the check fails when the hook never ran, or the image has this kernel but no cache
r3=$(image $kernel)
check "the check fails when the hook's files are left" \
  "! LABYRINTH_AA_FEATURES=$features LABYRINTH_KERNEL=$kernel '$script' check '$r3' >/dev/null 2>&1"
rm -rf "${r3:?}$build" "$r3$hook"
check "and when this kernel is in the image but no cache" \
  "! LABYRINTH_AA_FEATURES=$features LABYRINTH_KERNEL=$kernel '$script' check '$r3' >/dev/null 2>&1"
check "unless AppArmor is off here" "LABYRINTH_AA_FEATURES=$t/none LABYRINTH_KERNEL=$kernel '$script' check '$r3' >/dev/null"

# scripts/build.sh prepares before mkarchiso and checks after it; the installed system drops the cache
b=$here/scripts/build.sh
check "build.sh prepares the build's airootfs before mkarchiso and checks its root after" \
  "[[ \$(grep -n 'image-apparmor-cache.sh\" prepare \"\$profile_build_dir/airootfs\"' '$b' | cut -d: -f1) -lt \$(grep -n '^mkarchiso ' '$b' | cut -d: -f1) &&
     \$(grep -n 'image-apparmor-cache.sh\" check \"\$work_dir/iso/x86_64/airootfs\"' '$b' | cut -d: -f1) -gt \$(grep -n '^mkarchiso ' '$b' | cut -d: -f1) ]]"
check "labyrinth-install-cleanup removes the stick's cache" \
  "grep -qF 'let aa_cache = format!(\"{r}/var/cache/apparmor\");' '$here/packages/tools/src/install_cleanup.rs'"
rm -rf "$t"
echo; echo "$pass passed, $fail failed"
((fail == 0))
