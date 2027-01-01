#!/usr/bin/env bash
# Package files that a download server does not have although its list names them (LAB-284): scripts/build.sh gets the lists anew and
# builds a second time, from an empty work folder; every other failure, and a second one, ends the build at once. Runs build.sh's own
# tries with a real pacman on made-up packages from a server on 127.0.0.1, in a root, database and cache of their own (fakeroot: no
# root needed). mkarchiso is a stand-in that keeps marks of finished steps and calls pacman as the real one does. Then
# packages/daily-check/github/image.sh, with a stand-in for Docker: the run's summary names the second try.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
b=$here/scripts/build.sh
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
t=$(mktemp -d)
server=
trap '[[ -z $server ]] || kill "$server"; rm -rf "${t:?}"' EXIT

{
  echo 'set -euo pipefail'
  sed -n '/^files_missing() {$/,/^}$/p' "$b"
  echo "work_dir=$t/work out_dir=$t/out profile_build_dir=$t/work/profile"
  sed -n '/^started=/,/^done$/p' "$b"
  echo 'echo "the build goes on"'
} >"$t/tries"
check "build.sh has the function and the tries" "grep -q '^files_missing() {' '$t/tries' && grep -q '^for try in 1 2; do' '$t/tries'"

# The server: what $t/srv has, but for the paths in $t/answers, each with the code it is answered with ("/new/x 404")
cat >"$t/serve.py" <<'PY'
import functools, http.server, pathlib, sys
t = pathlib.Path(sys.argv[1])
class Handler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        codes = dict(line.split() for line in (t / "answers").read_text().splitlines())
        if self.path not in codes:
            return super().do_GET()
        # a short page: pacman does not read one that is longer than the package it asked for
        self.send_response(int(codes[self.path]))
        self.send_header("Content-Length", "3")
        self.end_headers()
        self.wfile.write(b"no\n")
    def log_message(self, *_):
        pass
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Handler, directory=t / "srv"))
(t / "port.new").write_text(str(server.server_port))
(t / "port.new").rename(t / "port")
server.serve_forever()
PY
: >"$t/answers"
mkdir "$t/srv"
python3 "$t/serve.py" "$t" &
server=$!
for _ in {1..100}; do [[ -e $t/port ]] && break; sleep 0.1; done
url=http://127.0.0.1:$(<"$t/port")

# repo FOLDER VERSION: a repository on the server with the packages one (always 1-1) and two (this version)
repo() {
  local p
  mkdir -p "$t/srv/$1"
  for p in one-1-1 "two-$2"; do
    rm -rf "${t:?}/pkg"; mkdir -p "$t/pkg/usr/share/made-up"
    echo "$p" >"$t/pkg/usr/share/made-up/${p%%-*}"
    printf '%s\n' "pkgname = ${p%%-*}" "pkgver = ${p#*-}" 'pkgdesc = made up' 'builddate = 1' 'size = 8' 'arch = any' >"$t/pkg/.PKGINFO"
    bsdtar -C "$t/pkg" --zstd -cf "$t/srv/$1/$p-any.pkg.tar.zst" .PKGINFO usr
    echo 'not a signature' >"$t/srv/$1/$p-any.pkg.tar.zst.sig"
  done
  repo-add -q "$t/srv/$1/made.db.tar.gz" "$t/srv/$1"/*.pkg.tar.zst >/dev/null
}
repo old 2-1
repo new 3-1
two="two-2-1-any.pkg.tar.zst"

mkdir "$t/bin"
cat >"$t/bin/mkarchiso" <<'EOF'
#!/usr/bin/env bash
# mkarchiso -v -w WORK -o OUT PROFILE
set -eu
work=$3 out=$5 profile=$6 root=$3/x86_64/airootfs
echo "${LC_ALL:-none}" >>"$T/called"
once() { if [[ ! -e $work/base.$1 ]]; then "$1"; touch "$work/base.$1"; fi; }
_make_custom_airootfs() { mkdir -p "$root/var/lib/pacman" "$T/cache"; cp -r "$profile/airootfs/." "$root"; }
_make_packages() {
  pacman -r "$root" -b "$root/var/lib/pacman" --config "$profile/pacman.conf" --logfile /dev/null --disable-sandbox --noconfirm -Sy one two
}
once _make_custom_airootfs
once _make_packages
echo image >"$out/made.iso"
EOF
# the pause of the build: what the test wants to happen on the server meanwhile
cat >"$t/bin/sleep" <<'EOF'
#!/usr/bin/env bash
echo "$1" >>"$T/slept"
bash "$T/meanwhile"
EOF
chmod +x "$t/bin/"*

# build SIGLEVEL SERVER...: one build; what it says in $t/said, its errors in $t/errors, its exit code in $code
build() {
  local level=$1; shift
  rm -rf "${t:?}/work" "${t:?}/out" "${t:?}/cache"
  mkdir -p "$t/work/profile/airootfs" "$t/out"; : >"$t/called"; : >"$t/slept"
  # (a signature that came with an older list, and is not there any more)
  mkdir -p "$t/work/profile/airootfs/usr/share/labyrinth/sync"; echo old >"$t/work/profile/airootfs/usr/share/labyrinth/sync/made.db.sig"
  # (what an earlier build left: marks of finished steps, and no packages)
  mkdir -p "$t/work/iso/x86_64/airootfs"; touch "$t/work/iso/base."{_make_custom_airootfs,_make_packages}
  printf '%s\n' '[options]' 'Architecture = auto' "SigLevel = $level" "CacheDir = $t/cache" "HookDir = $t/hooks" "GPGDir = $t/gpg" \
    '[made]' "${@/#/Server = }" >"$t/work/profile/pacman.conf"
  T=$t PATH=$t/bin:$PATH fakeroot bash "$t/tries" >"$t/said" 2>"$t/errors"
  code=$?
}
tries() { wc -l <"$t/called"; }
version() { cat "$t/work/iso/x86_64/airootfs/usr/share/made-up/two" 2>/dev/null; }
mkdir -m 700 "$t/gpg"
missing='package files were missing on the download servers'

# a server that is out of step: its list names a file that is not there, and a moment later it has a newer list and that list's files
ln -sfn old "$t/srv/now"
echo "/now/$two 404" >"$t/answers"
echo "ln -sfn new '$t/srv/now'" >"$t/meanwhile"
LC_ALL='' LANG=en_US.UTF-8 LANGUAGE=de build Never "$url/now"
check "a missing file: the second try builds the image" "[[ $code == 0 && $(tries) == 2 && -s '$t/out/made.iso' ]] && grep -qx 'the build goes on' '$t/said'"
check "after one pause of 5 minutes" "[[ \$(<'$t/slept') == 300 ]]"
check "with the packages of the new list" "[[ '$(version)' == two-3-1 ]]"
check "and the installer gets that list, not the first" "[[ \$(sha256sum <'$t/work/profile/airootfs/usr/share/labyrinth/sync/made.db') == \$(sha256sum <'$t/srv/new/made.db') ]]"
check "and nothing that came with an older one" "[[ \$(ls '$t/work/profile/airootfs/usr/share/labyrinth/sync') == made.db ]]"
check "it says so, once" "[[ \$(grep -c '$missing' '$t/said') == 1 ]]"
check "pacman's own message is still shown" "grep -qF \"'$two' from 127.0.0.1\" '$t/errors'"
check "pacman speaks English whatever the language is" "[[ \$(sort -u '$t/called') == C.UTF-8 ]]"

: >"$t/meanwhile"
build Never "$url/old"
check "nothing missing: one try, from an empty folder" "[[ $code == 0 && $(tries) == 1 && '$(version)' == two-2-1 ]] && ! grep -q '$missing' '$t/said'"

for c in 404 410; do
  echo "/old/$two $c" >"$t/answers"
  build Never "$url/old"
  check "still missing at the second try ($c): the build fails" "[[ $code == 1 && $(tries) == 2 && ! -e '$t/out/made.iso' ]] && ! grep -q 'goes on' '$t/said'"
done

# a signature is asked only of the server that gave the package
echo "/old/$two.sig 404" >"$t/answers"
build 'Required DatabaseNever' "$url/old" "$url/new"
check "a missing signature is a missing file" "[[ $(tries) == 2 ]]"

only_one() { check "$1: no second try" "[[ $code == 1 && $(tries) == 1 && ! -s '$t/slept' ]] && ! grep -q '$missing' '$t/said'"; }
: >"$t/answers"
build 'Required DatabaseNever' "$url/old"
check "(the signatures are looked at)" "grep -q 'PGP signature' '$t/errors'"
only_one "a signature that is not good"
for c in 403 500 503; do
  echo "/old/$two $c" >"$t/answers"
  build Never "$url/old"
  check "(the server answers $c)" "grep -q 'returned error: $c' '$t/errors'"
  only_one "the answer $c"
done
# one server does not have the list, and the package fails for another reason
ln -s old "$t/srv/other"
printf '%s\n' '/old/made.db 404' "/old/$two 503" "/other/$two 503" >"$t/answers"
build Never "$url/old" "$url/other"
check "(a list answered with 404, the package with 503)" "grep -q \"'made.db' .*: 404\" '$t/errors' && grep -q \"'$two' .*: 503\" '$t/errors'"
only_one "a missing list"
# the first server does not have the file, the second has it with one byte changed (not made anew: its size could differ then, and
# pacman would stop at that)
cp -R "$t/srv/old" "$t/srv/bad"
python3 - "$t/srv/bad/$two" <<'PY'
import sys
data = bytearray(open(sys.argv[1], "rb").read())
data[-1] ^= 255
open(sys.argv[1], "wb").write(data)
PY
echo "/old/$two 404" >"$t/answers"
build Never "$url/old" "$url/bad"
check "(one server answers 404, the next has a damaged file)" "grep -q 'returned error: 404' '$t/errors' && grep -q 'checksum' '$t/errors'"
only_one "a damaged package"
build Never http://127.0.0.1:1
check "no server at all: the build fails" "[[ $code != 0 && $(tries) == 0 && ! -s '$t/slept' ]]"

# image.sh: Docker's stand-in says what build.sh said in the first case above, or nothing of it
mkdir "$t/image" "$t/image-bin"
cat >"$t/image-bin/docker" <<'EOF'
#!/usr/bin/env bash
while [[ $1 != -v ]]; do shift; done
cat "$T/log"; touch "${2%:/w}/out/made.iso"
exit "$CODE"
EOF
cat >"$t/image-bin/git" <<EOF
#!/usr/bin/env bash
mkdir -p "\${!#}/profile" && cp "$here/profile/profiledef.sh" "\${!#}/profile/"
EOF
printf '#!/bin/sh\n' >"$t/image-bin/gh"
# shellcheck disable=SC2016
printf '#!/bin/sh\nexec "$@"\n' >"$t/image-bin/sudo"
chmod +x "$t/image-bin/"*
note=$(grep -o "$missing (404).*" "$b" | tr -d '"')
image() {
  : >"$t/summary"; rm -f "${t:?}/image/x.iso"
  T=$t CODE=$1 GITHUB_STEP_SUMMARY=$t/summary PATH=$t/image-bin:$PATH bash "$here/packages/daily-check/github/image.sh" "$t/image/x.iso" >"$t/said" 2>&1
  code=$?
}
printf '%s\n' 'made-up downloading...' "note: $note" 'made-up downloading...' >"$t/log"
image 0
check "image.sh: a second try that went well is in the summary" "[[ $code == 0 && -e '$t/image/x.iso' ]] && grep -qxF -- \"- The image: \$note\" '$t/summary'"
check "and a warning of the run" "grep -qxF \"::warning title=The image::\$note\" '$t/said'"
image 1
check "image.sh: one that failed too, with the log's end" "[[ $code == 1 ]] && grep -qF \"\$note\" '$t/summary' && grep -qx 'made-up downloading...' '$t/said'"
echo 'error: something else' >"$t/log"
image 1
check "image.sh: any other failure is only that" "[[ $code == 1 && ! -s '$t/summary' ]] && grep -qx 'error: something else' '$t/said'"

echo; echo "$pass passed, $fail failed"
((fail == 0))
