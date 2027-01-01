#!/usr/bin/env bash
# The start-up image hook labyrinth-num-lock (profile/airootfs/usr/lib/initcpio/install), its drop-in and its unit (LAB-277): an
# image built with systemd switches Num Lock on before it asks for the disk's password, unless the login screen's is off.
# shellcheck disable=SC2034,SC2329  # the stand-ins and variables are used by the sourced hook and inside eval
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
air=$here/profile/airootfs
hook=$air/usr/lib/initcpio/install/labyrinth-num-lock
conf=$air/etc/mkinitcpio.conf.d/labyrinth-num-lock.conf
unit=labyrinth-num-lock.service
shipped=/usr/lib/initcpio/labyrinth/$unit
t=$(mktemp -d); trap 'rm -rf "$t"' EXIT

# the hook with the two files of the test's own (this account's in root's place), and stand-ins for mkinitcpio's functions: each
# prints what it would add
check "the hook asks for the login screen's choice and its settings" \
  "[[ \$(grep -c 'handed=/var/lib/yggdrasil/greeter/numlock.conf conf=/etc/yggdrasil/greeter.conf ' '$hook') == 1 && \$(grep -c -- '-user root ' '$hook') == 1 ]]"
check "and for the keyboard's layout" "[[ \$(grep -c 'keys=/etc/vconsole.conf ' '$hook') == 1 ]]"
BUILDROOT=$t/image; made=$BUILDROOT/etc/vconsole.conf.num-lock; mkdir -p "$BUILDROOT/etc"
sed "s|keys=/etc/vconsole.conf |keys=$t/vconsole.conf |; s|=/var/lib/yggdrasil/greeter/numlock.conf|=$t/numlock.conf|; s|=/etc/yggdrasil/greeter.conf|=$t/greeter.conf|; s|-user root |-user $(id -u) |" "$hook" >"$t/hook"
run() {  # $1: greeter.conf's text ('-': there is none); what the hook adds, one item per ';', and build's status
  rm -f "$t/greeter.conf" "$made"; [[ $1 == - ]] || printf '%b' "$1" >"$t/greeter.conf"
  (
    add_binary() { echo "binary $*"; }
    add_file() { echo "file $*"; }
    add_symlink() { echo "link $*"; }
    # shellcheck source=/dev/null
    . "$t/hook"; build; echo "status $?"
  ) | tr '\n' ';'
}
all="file $shipped /usr/lib/systemd/system/$unit;link /usr/lib/systemd/system/initrd.target.wants/$unit /usr/lib/systemd/system/$unit;binary /usr/bin/setleds;status 0;"
check "the image gets the unit, wanted by its initrd.target, and setleds" "[[ \"\$(run -)\" == '$all' ]]"
for on in 'design = split\n' 'numlock = on\n' '#numlock = off\n' 'numlock = offline\n' 'numlock = on\nnumlock = off\n' 'numlock =\n' 'NUMLOCK = off\n' ''; do
  check "the same with ${on:-an empty file}" "[[ \"\$(run '$on')\" == '$all' ]]"
done
for off in 'design = split\nnumlock = off\n' 'numlock=no' ' numlock =  FALSE \n' 'numlock = 0\n' 'numlock = off # for my keyboard\n'; do
  check "nothing with $off" "[[ \"\$(run '$off')\" == 'status 0;' ]]"
done

# the layout file for the boot screen: this system's with the number pad's option, one line of options
pad() { printf '%b' "$1" >"$t/vconsole.conf"; run - >/dev/null; tr '\n' ';' <"$made"; }
check "the layout stays, and the number pad types digits" \
  "[[ \"\$(pad 'KEYMAP=de-latin1\nXKBLAYOUT=de\nXKBVARIANT=nodeadkeys\n')\" == 'KEYMAP=de-latin1;XKBLAYOUT=de;XKBVARIANT=nodeadkeys;XKBOPTIONS=numpad:mac;' ]]"
check "options that are there stay, without their quotes" \
  "[[ \"\$(pad 'XKBOPTIONS=\"caps:escape,compose:ralt\"\nXKBLAYOUT=us')\" == 'XKBLAYOUT=us;XKBOPTIONS=caps:escape,compose:ralt,numpad:mac;' ]]"
check "an empty line of options" "[[ \"\$(pad 'XKBLAYOUT=us\nXKBOPTIONS=\n')\" == 'XKBLAYOUT=us;XKBOPTIONS=numpad:mac;' ]]"
check "another option for the number pad goes" \
  "[[ \"\$(pad 'XKBLAYOUT=us\nXKBOPTIONS=caps:escape,numpad:pc\n')\" == 'XKBLAYOUT=us;XKBOPTIONS=caps:escape,numpad:mac;' &&
      \"\$(pad 'XKBLAYOUT=us\nXKBOPTIONS=numpad:pc,caps:escape\n')\" == 'XKBLAYOUT=us;XKBOPTIONS=caps:escape,numpad:mac;' ]]"
rm "$t/vconsole.conf"
check "no such file here: no error" "[[ \"\$(run - 2>&1)\" == '$all' && \"\$(<\"$made\")\" == XKBOPTIONS=numpad:mac ]]"
run 'numlock = off\n' >/dev/null
check "none of it when Num Lock is off at the login screen" "[[ ! -e '$made' ]]"
if command -v xkbcli >/dev/null; then
  # the number pad's keys have KP_End and the like first, KP_1 and the like second: the second without any modifier
  check "xkb knows the option: the number pad types digits without Num Lock" \
    "xkbcli compile-keymap --layout de --options caps:escape,numpad:mac | grep -A3 'type \"KEYPAD\" {' | grep -qF 'map[none]= 2;'"
else
  echo "SKIP xkbcli is not here"
fi

# the choice in Settings, as Yggdrasil writes it
chosen() { rm -rf "$t/numlock.conf"; printf '# From Settings > Keyboard, for the login screen\n%b' "$1" >"$t/numlock.conf"; chmod 644 "$t/numlock.conf"; }
chosen 'numlock = off\n'
check "off in Settings goes before on in greeter.conf" "[[ \"\$(run 'numlock = on\n')\" == 'status 0;' && \"\$(run -)\" == 'status 0;' ]]"
chosen 'numlock = on\n'
check "on in Settings goes before off in greeter.conf" "[[ \"\$(run 'numlock = off\n')\" == '$all' ]]"
for bad in 'numlock = no\n' 'numlock = on\nnumlock = off\n' 'numlock = off\nsession = x\n' ''; do
  chosen "$bad"
  check "a file with ${bad:-nothing in it} is no choice" "[[ \"\$(run -)\" == '$all' && \"\$(run 'numlock = off\n')\" == 'status 0;' ]]"
done
chosen 'numlock = off\n'; chmod 664 "$t/numlock.conf"
check "one that others may write is not read" "[[ \"\$(run -)\" == '$all' ]]"
chosen 'numlock = off\n'; mv "$t/numlock.conf" "$t/elsewhere"; ln -s elsewhere "$t/numlock.conf"
check "nor one behind a link" "[[ \"\$(run -)\" == '$all' ]]"
chosen 'numlock = off\n'; sed -i 's/-user [0-9]* /-user 54321 /' "$t/hook"
check "nor one of somebody else's" "[[ \"\$(run -)\" == '$all' ]]"

image='base systemd autodetect microcode modconf kms plymouth keyboard sd-vconsole block sd-encrypt filesystems fsck'
check "the drop-in appends the hook, once" \
  "(HOOKS=($image); . '$conf'; . '$conf' && [[ \"\${HOOKS[*]}\" == '$image labyrinth-num-lock' ]])"
for other in 'base udev autodetect block encrypt filesystems' 'base udev memdisk archiso block filesystems'; do
  check "an image without systemd stays as it was: $other" "(HOOKS=($other); . '$conf' && [[ \"\${HOOKS[*]}\" == '$other' ]])"
done

check "the unit is where the hook takes it from, in the hook's own package" "[[ -f '$air$shipped' ]]"
portable=$(sed -n 's/^ConditionFirmware=smbios-field(chassis_type != \([0-9]*\))$/\1/p' "$air$shipped" | tr '\n' ' ')
check "the unit leaves portable computers alone, and asks the firmware nothing else" \
  "[[ '$portable' == '2 8 9 10 11 14 30 31 32 ' && \$(grep -c '^Condition' '$air$shipped') == 10 ]]"
check "it switches Num Lock on, on the console, and exchanges the boot screen's layout file for the hook's" \
  "grep -qx 'ExecStart=-/usr/bin/setleds -D +num' '$air$shipped' && grep -qx 'StandardInput=file:/dev/tty1' '$air$shipped' &&
   grep -qx 'ExecStart=-/usr/bin/mv -f /etc/vconsole.conf.num-lock /etc/vconsole.conf' '$air$shipped'"
if command -v systemd-analyze >/dev/null; then
  # (a name that exists for what it runs: setleds need not be here)
  sed 's|/usr/bin/setleds|/usr/bin/true|' "$air$shipped" >"$t/$unit"
  check "systemd reads the unit without a complaint" "[[ -z \"\$(systemd-analyze verify --man=no '$t/$unit' 2>&1 | grep -F '$unit')\" ]]"
else
  echo "SKIP systemd-analyze is not here"
fi
before=$(grep '^Before=' "$air$shipped")
for later in plymouth-start.service systemd-ask-password-console.service cryptsetup-pre.target; do
  check "the unit comes before $later" "[[ ' ${before#Before=} ' == *' $later '* ]]"
done
# what the boot screen's own start needs for that: it is one unit, which mkinitcpio's hook of plymouth puts in the image
plymouth=/usr/lib/initcpio/install/plymouth
if [[ -r $plymouth ]]; then
  check "plymouth's hook still starts it by plymouth-start.service" "grep -qF \"'plymouth-start.service'\" '$plymouth'"
else
  echo "SKIP plymouth's hook is not installed here"
fi

echo "$pass passed, $fail failed"
((fail == 0))
