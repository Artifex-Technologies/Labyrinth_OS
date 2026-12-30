#!/usr/bin/env bash
# packages/daily-check/github/image.sh with a gh, a docker and a sudo that are made up: which packages come from the checkout with
# --own, that pacman finds them before the published ones, and that nothing of it happens for the daily check.
set -euo pipefail
image=$(realpath "$(dirname "$0")/../packages/daily-check/github/image.sh")
top=$(mktemp -d)
trap 'rm -rf -- "${top:?}"' EXIT
mkdir "$top/bin"
printf '#!/bin/sh\nexit 0\n' >"$top/bin/gh"
# shellcheck disable=SC2016 # (the stand-in's own variables)
printf '#!/bin/sh\nexec "$@"\n' >"$top/bin/sudo"
cat >"$top/bin/docker" <<'EOF'
#!/usr/bin/env bash
# what comes after the script and its name are the packages to build
set -euo pipefail
work=''
while [ "$1" != -euc ]; do
  if [ "$1" = -v ]; then work=${2%:/w}; fi
  shift
done
bash -nc "$2"
echo "${*:4}" >"$SEEN"
cp "$work/src/profile/pacman.conf" "$SEEN.conf"
echo iso >"$work/out/some.iso"
EOF
chmod +x "$top"/bin/*
export PATH=$top/bin:$PATH SEEN=$top/seen

bad=0
is() { # WHAT IS SHOULD-BE
  if [ "$2" = "$3" ]; then echo "ok    $1"; else printf 'FAIL  %s\n      is        %s\n      should be %s\n' "$1" "$2" "$3"; bad=1; fi
}
repositories() { grep -o '^\[[a-z0-9-]*\]$' "$SEEN.conf" | tail -n 2 | xargs; }

bash "$image" "$top/a.iso" >/dev/null
is "the image is where it was asked for" "$(cat "$top/a.iso")" iso
is "the daily check: every package as it is published" "$(cat "$SEEN")|$(repositories)" "|[multilib] [labyrinth]"
bash "$image" --own "$top/b.iso" >/dev/null
is "a pull request: what is made from this repository alone" "$(tr ' ' '\n' <"$SEEN" | sort | xargs)" "labyrinth-distress labyrinth-keyring labyrinth-system-files labyrinth-tools"
is "found before the published ones" "$(repositories)" "[own] [labyrinth]"
is "the published ones keep their signatures" "$(sed -n '/^\[labyrinth\]/,$ s/^SigLevel = //p' "$SEEN.conf")" Required
git -c advice.detachedHead=false clone --quiet "$(dirname "$image")/../../.." "$top/repo"
cp "$image" "$top/repo/packages/daily-check/github/image.sh"
for n in labyrinth-boot-stub labyrinth-sudo-rs labyrinth-keyring icarus-git; do echo "# changed" >>"$top/repo/packages/pkgbuilds/$n/PKGBUILD"; done
git -C "$top/repo" -c user.name=test -c user.email=test@localhost commit --quiet -am "four recipes"
is "a changed recipe that comes as published is named" \
  "$(bash "$top/repo/packages/daily-check/github/image.sh" --own "$top/c.iso" | sed -n 's/^::warning.*::\([^ ]*\) is in the image as it is published.*/\1/p' | sort | xargs)" \
  "labyrinth-boot-stub labyrinth-sudo-rs"
is "nothing is left beside the image" "$(find "$top" -maxdepth 1 -name 'image.*')" ""
exit $bad
