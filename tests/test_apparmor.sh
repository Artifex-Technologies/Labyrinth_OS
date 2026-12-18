#!/usr/bin/env bash
# AppArmor on (LAB-11): linux-cachyos builds it in but leaves it out of its list of security modules, so one kernel word
# switches it on, on every start of the medium and of an installed system; the apparmor package loads the profiles at start.
# Unprivileged user namespaces stay allowed (Steam's pressure-vessel, browsers' sandboxes and Limbo's bwrap need them).
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
e=$here/profile/efiboot/loader/entries
word=lsm=landlock,lockdown,yama,integrity,apparmor,bpf
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }

# the kernel word: the medium's entries that start Linux (with speech and Rescue too; not the memory tester), and the installer's
linux=$(grep -l 'archisobasedir=' "$e"/*.conf)
check "five boot entries start Linux" "[[ \$(wc -w <<<'$linux') == 5 ]]"
bad=; for f in $linux; do [[ $(grep '^options ' "$f" | grep -o " $word\( \|\$\)" | wc -l) == 1 ]] || bad+=" ${f##*/}"; done
check "each carries the word once" "[[ -z '$bad' ]]"
check "no entry names another list of security modules" "[[ -z \$(grep -h '^options ' '$e'/*.conf | grep -o ' lsm=[^ ]*' | grep -vx ' $word') ]]"
conf=$here/profile/airootfs/usr/share/yggdrasil/integrations/labyrinth-installer.conf
check "the installed system's command line carries it (the installer's kernel_options)" \
  "grep '^kernel_options = ' '$conf' | grep -q ' $word\( \|\$\)'"
check "labyrinth-selfcheck names the same word" "grep -qF 'APPARMOR_WORD: &str = \"$word\";' '$here/packages/tools/src/selfcheck/apparmor.rs'"

# the package and its service, on the medium and so on the installed system (the installer copies the image's links)
check "apparmor is in the base system" "grep -qx apparmor '$here/profile/packages.base' && grep -qx apparmor '$here/profile/packages.x86_64'"
check "the image enables apparmor.service" \
  "grep -qxF 'ln -sf /usr/lib/systemd/system/apparmor.service \"\$sysd/multi-user.target.wants/apparmor.service\"' '$here/scripts/build.sh'"
check "the installed system keeps it (labyrinth-install-cleanup leaves it)" "! grep -q apparmor.service '$here/packages/tools/src/install_cleanup.rs'"

# user namespaces stay allowed: nothing of ours turns on AppArmor's restriction of them
check "the user-namespace restriction is not turned on" \
  "! grep -rEq '^[[:space:]]*-?[[:space:]]*kernel[./]apparmor_restrict_unprivileged_userns[[:space:]]*=[[:space:]]*[1-9]' '$here/profile' '$here/packages/pkgbuilds'"
echo; echo "$pass passed, $fail failed"
((fail == 0))
