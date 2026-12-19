#!/usr/bin/env bash
# The start-up image hook labyrinth-plymouth-font (profile/airootfs/usr/lib/initcpio/install) and its drop-in (LAB-174): an
# image with Plymouth's label-freetype gets an fc-match that answers nothing, so that label-freetype takes the font
# plymouth's hook copied without "sh: /usr/bin/fc-match: not found" in the journal for every text the boot screen draws; any
# other image gets nothing. The drop-in appends the hook to every image's list, so it runs after plymouth's.
# shellcheck disable=SC2034,SC2329  # the variables are used by the sourced hook and inside eval
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
hook=$here/profile/airootfs/usr/lib/initcpio/install/labyrinth-plymouth-font
conf=$here/profile/airootfs/etc/mkinitcpio.conf.d/labyrinth-plymouth-font.conf
tmps=()
trap 'rm -rf "${tmps[@]}"' EXIT

image() {  # a build root as plymouth's hook leaves it, with the given plugins ($@, names in /usr/lib/plymouth)
  local t p; t=$(mktemp -d); tmps+=("$t")
  mkdir -p "$t/usr/bin" "$t/usr/lib/plymouth"
  for p in "$@"; do : >"$t/usr/lib/plymouth/$p"; done
  root=$t
}
build_in() {  # runs the hook's build on $root
  # shellcheck source=/dev/null
  ( BUILDROOT=$root; . "$hook"; build )
}
listing() { (cd "$root" && find . -printf '%P %y %m %s %l\n' | LC_ALL=C sort); }

image label-freetype.so; build_in; s=$?
fc=$root/usr/bin/fc-match
check "an image with label-freetype gets an fc-match the image's shell runs" \
  "((s == 0)) && [[ -f $fc && ! -L $fc && \$(stat -c %a $fc) == 755 && \$(head -n1 $fc) == '#!/bin/sh' ]]"
# asked as label-freetype asks (popen: sh -c), each of its four questions: an empty answer is what sends it to the fonts
# plymouth's hook copied (not even a newline, which label-freetype would take for a font's path, and draw no text), and
# nothing on stderr is what keeps the journal clean. The status goes after the answer, so that $( ) trims no lone newline.
quiet=1
for q in '' ' :weight=bold' ' monospace' ' monospace:weight=bold'; do
  out=$(sh -c "$fc -f %{file}$q" 2>&1; echo "status $?")
  [[ $out == 'status 0' ]] || { quiet=0; echo "      '$q': $(printf %q "$out")"; }
done
check "asked for each face as label-freetype asks, it answers nothing, prints nothing and succeeds" "((quiet))"

image; before=$(listing); build_in; s=$?
check "an image without Plymouth's text plugin gets nothing" "((s == 0)) && [[ \$(listing) == \"\$before\" ]]"
image label-freetype.so label-pango.so; before=$(listing); build_in; s=$?
check "an image with label-pango (tried first, it asks no fc-match) gets nothing" "((s == 0)) && [[ \$(listing) == \"\$before\" ]]"
image label-freetype.so; printf 'fontconfig\n' >"$root/usr/bin/fc-match"; chmod 755 "$root/usr/bin/fc-match"
before=$(listing); build_in; s=$?
check "an fc-match another hook put in the image stays as it was" "((s == 0)) && [[ \$(listing) == \"\$before\" ]]"
image label-freetype.so; mkdir "$root/usr/lib/fontconfig"; ln -s ../lib/fontconfig/fc-match "$root/usr/bin/fc-match"
before=$(listing); build_in; s=$?
check "so does a link in fc-match's place, even one to a file not (yet) in the image" \
  "((s == 0)) && [[ \$(listing) == \"\$before\" ]]"

installed='base systemd autodetect microcode modconf kms keyboard sd-vconsole block sd-encrypt filesystems fsck'
check "the drop-in appends the hook to an image's list" \
  "(HOOKS=($installed); . '$conf'; [[ \"\${HOOKS[*]}\" == '$installed labyrinth-plymouth-font' ]])"
check "the drop-in read twice adds it once, and still ends the settings with status 0" \
  "(HOOKS=($installed); . '$conf'; . '$conf' && [[ \"\${HOOKS[*]}\" == '$installed labyrinth-plymouth-font' ]])"
# the boot screen's drop-in (yggdrasil-plymouth.conf, from Settings) puts plymouth after kms; mkinitcpio.conf may list it
boot_screen() { local h out=(); for h in "${HOOKS[@]}"; do out+=("$h"); [[ $h == kms ]] && out+=(plymouth); done; HOOKS=("${out[@]}"); }
after_plymouth() {
  local i p=-1 o=-1
  for i in "${!HOOKS[@]}"; do
    [[ ${HOOKS[i]} == plymouth ]] && p=$i
    [[ ${HOOKS[i]} == labyrinth-plymouth-font ]] && o=$i
  done
  ((p >= 0 && o > p))
}
check "the hook runs after plymouth's when the boot screen's drop-in is read first" \
  "(HOOKS=($installed); boot_screen; . '$conf'; after_plymouth)"
check "and when it is read after this one" "(HOOKS=($installed); . '$conf'; boot_screen; after_plymouth)"
check "and with plymouth in mkinitcpio.conf's own list" "(HOOKS=($installed plymouth); . '$conf'; after_plymouth)"

# what the hook relies on in plymouth (only where it is installed): its hook puts label-freetype in the image, not
# label-pango, and copies the regular font to where label-freetype falls back to; label-freetype asks fc-match through a
# shell and falls back to that path when the answer is empty
ph=/usr/lib/initcpio/install/plymouth lf=/usr/lib/plymouth/label-freetype.so
if [[ -r $ph && -r $lf ]]; then
  check "plymouth's hook adds label-freetype, not label-pango, and copies the font to /usr/share/fonts/Plymouth.ttf" \
    "grep -qF \"'/usr/lib/plymouth/label-freetype.so'\" $ph && ! grep -q label-pango $ph && grep -qF \"'/usr/share/fonts/Plymouth.ttf'\" $ph"
  check "label-freetype still asks /usr/bin/fc-match and falls back to /usr/share/fonts/Plymouth.ttf" \
    "grep -qaF '/usr/bin/fc-match -f %{file}' $lf && grep -qaF '/usr/share/fonts/Plymouth.ttf' $lf"
else
  echo "SKIP plymouth is not installed here"
fi
echo; echo "$pass passed, $fail failed"
((fail == 0))
