#!/bin/sh
# To try the daily check itself: greetd as it is installed, but its program ends at once, as an update from a package file. The
# result must be "failed" at "login-screen".
set -eu
d=$(mktemp -d)
pacman -Qlq greetd | while read -r f; do [ -d "$f" ] || { mkdir -p "$d$(dirname "$f")"; cp -a "$f" "$d$f"; }; done
printf '#!/bin/sh\nexit 1\n' >"$d/usr/bin/greetd"
chmod 755 "$d/usr/bin/greetd"
printf 'pkgname = greetd\npkgbase = greetd\npkgver = 99-1\npkgdesc = broken on purpose\nurl = none\nbuilddate = 1\npackager = test\nsize = 1\narch = x86_64\n' >"$d/.PKGINFO"
cd "$d"
# shellcheck disable=SC2046 # (nothing, when it has no etc)
bsdtar --uid 0 --gid 0 -cf /run/greetd-99-1-x86_64.pkg.tar .PKGINFO usr $(if [ -d etc ]; then echo etc; fi)
pacman -U --noconfirm /run/greetd-99-1-x86_64.pkg.tar
pacman -Q greetd
