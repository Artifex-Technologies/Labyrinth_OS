#!/usr/bin/env bash
# The start-up image hook labyrinth-plymouth-card (profile/airootfs/usr/lib/initcpio/install), its drop-in and its udev rule
# (LAB-170): an image with Plymouth's drm renderer gets the rule that has Plymouth look at the graphics card again once the
# kernel knows its screens; any other image gets nothing. What the boot screen does with it was tried in virtual machines.
# shellcheck disable=SC2034,SC2329  # the stand-ins and variables are used by the sourced hook and inside eval
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
air=$here/profile/airootfs
hook=$air/usr/lib/initcpio/install/labyrinth-plymouth-card
conf=$air/etc/mkinitcpio.conf.d/labyrinth-plymouth-card.conf
name=90-labyrinth-plymouth-card.rules
rule=$air/usr/lib/initcpio/labyrinth/$name
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT

# stand-ins for mkinitcpio's functions
run() {  # $1 = the renderer's file in the image ('' = an image without Plymouth)
  (
    BUILDROOT=$t/image; rm -rf "$BUILDROOT"; mkdir -p "$BUILDROOT/usr/lib/plymouth/renderers"
    [[ -z $1 ]] || : >"$BUILDROOT/usr/lib/plymouth/renderers/$1"
    add_file() { echo "file $*"; }
    add_binary() { echo "binary $*"; }
    # shellcheck source=/dev/null
    . "$hook"; build; echo "status $?"
  ) | tr '\n' ';'
}
check "an image with Plymouth's drm renderer gets the rule and udevadm, which the rule runs" \
  "[[ \"\$(run drm.so)\" == 'binary /usr/bin/udevadm;file /usr/lib/initcpio/labyrinth/$name /usr/lib/udev/rules.d/$name;status 0;' ]]"
check "an image without Plymouth gets nothing" "[[ \"\$(run '')\" == 'status 0;' ]]"
check "nor does one whose Plymouth draws on the frame buffer alone" "[[ \"\$(run frame-buffer.so)\" == 'status 0;' ]]"

image='base systemd autodetect microcode modconf kms keyboard sd-vconsole block sd-encrypt filesystems fsck'
check "the drop-in appends the hook, once, and ends the settings with status 0" \
  "(HOOKS=($image); . '$conf'; . '$conf' && [[ \"\${HOOKS[*]}\" == '$image labyrinth-plymouth-card' ]])"
# Settings' boot screen (yggdrasil-plymouth.conf) puts plymouth after kms, and is read after this drop-in
check "so it runs after plymouth's, though plymouth joins the list later" \
  "(HOOKS=($image); . '$conf'; HOOKS=(\${HOOKS[*]/kms/kms plymouth}); [[ \"\${HOOKS[*]}\" == *' plymouth '*' labyrinth-plymouth-card' ]])"

# the rule: one line, for a frame buffer that is added; it tells of the cards and not of their connectors (card1-HDMI-A-1)
mapfile -t lines < <(grep -vE '^(#|$)' "$rule")
check "the rule is one line, for a frame buffer that appears" \
  "[[ \${#lines[@]} == 1 && \${lines[0]} == 'ACTION==\"add\", SUBSYSTEM==\"graphics\", KERNEL==\"fb[0-9]*\", RUN+='* ]]"
check "it sends a change of the drm cards alone, which the rule itself does not answer" \
  "[[ \${lines[0]} == *'RUN+=\"/usr/bin/udevadm trigger --action=change --subsystem-match=drm --sysname-match=card[0-9]\"' ]]"
check "it is for the start-up image alone: the installed system's udev never reads it" \
  "[[ ! -e $air/usr/lib/udev/rules.d/$name && ! -e $air/etc/udev/rules.d/$name ]]"
if udevadm verify --help >/dev/null 2>&1; then
  check "udev reads it without a complaint" "udevadm verify --no-summary '$rule'"
else
  echo "SKIP no udevadm verify here"
fi

# what the hook relies on in plymouth's own (only where it is installed)
ph=/usr/lib/initcpio/install/plymouth
if [[ -r $ph ]]; then
  check "plymouth's hook still puts the drm renderer where this one looks" "grep -qF \"'/usr/lib/plymouth/renderers/drm.so'\" $ph"
else
  echo "SKIP plymouth is not installed here"
fi
echo; echo "$pass passed, $fail failed"
((fail == 0))
