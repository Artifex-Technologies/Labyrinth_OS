#!/usr/bin/env bash
# Everything that can be checked before a release WITHOUT root, a VM or a network install. Prints PASS / WARN / FAIL per step and
# exits 1 if anything FAILed. What it cannot do (build the ISO with mkarchiso; install it in a VM; sign it) is listed at the end.
#
#   scripts/release-check.sh          all checks
#   scripts/release-check.sh quick    skip the Rust tests and the dependency audit
set -u
export PATH="$HOME/.cargo/bin:$PATH"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
quick=0; [[ ${1:-} == quick ]] && quick=1
fails=0; warns=0
pass() { echo "PASS  $*"; }
warn() { echo "WARN  $*"; warns=$((warns + 1)); }
fail() { echo "FAIL  $*"; fails=$((fails + 1)); }
step() { local name=$1; shift; local out; if out=$("$@" 2>&1); then pass "$name"; else fail "$name"; echo "$out" | tail -15 | sed 's/^/      /'; fi; }

# Whether the ISO $1 has its checksum and a good signature (NAME.iso.sig) beside it, made with the key whose fingerprint is $3. gpgv
# knows only the keys in $2, the keyring people check with, and its status line names the key (tests/test_iso_signature.sh runs this
# function on its own).
iso_signed() {
  local dir name said
  dir=$(dirname -- "$1"); name=$(basename -- "$1")
  [[ -f $1.sha256 ]] || { echo "$name.sha256 is missing: scripts/build.sh writes it"; return 1; }
  [[ $(<"$1.sha256") == "$(cd -- "$dir" && sha256sum -- "$name")" ]] || { echo "$name does not have the checksum in $name.sha256"; return 1; }
  [[ -f $1.sig ]] || { echo "$name has no signature: labyrinth-publish-repo sign $1 (or take a test image out of the folder)"; return 1; }
  # both count: gpgv also names the key of a good signature when it refuses the file for something else in it
  said=$(gpgv --status-fd 1 --keyring "$(realpath -- "$2")" "$1.sig" "$1") && grep -q "^\[GNUPG:\] VALIDSIG .* $3\$" <<<"$said" ||
    { echo "$name.sig is not a good signature of it by $3"; return 1; }
}

step "package list is generated from packages.base + components" python3 scripts/gen-packages.py --check
step "components.json is valid" python3 -c 'import json,sys; json.load(open("profile/airootfs/usr/share/labyrinth/components.json"))'

# shell and python syntax of everything we ship
bad=0
while IFS= read -r f; do
  head -1 "$f" | grep -q '^#!.*\(ba\)\?sh' && { bash -n "$f" 2>/dev/null || { fail "shell syntax: $f"; bad=1; }; }
  head -1 "$f" | grep -q '^#!.*python' && { python3 -m py_compile "$f" 2>/dev/null || { fail "python syntax: $f"; bad=1; }; }
done < <(find profile/airootfs/usr/local/bin scripts -type f ! -name '*.md')
((bad)) || pass "shell and python scripts parse"
find . -name __pycache__ -prune -exec rm -rf {} + 2>/dev/null

if command -v shellcheck >/dev/null; then
  step "shellcheck (errors only)" bash -c 'find profile/airootfs/usr/local/bin scripts -type f -exec grep -l "^#!.*\(ba\)\?sh" {} + | xargs shellcheck -S error'
else warn "shellcheck is not installed (sudo pacman -S shellcheck)"; fi

# systemd units
unit_bad=0
for u in $(find profile \( -name '*.service' -o -name '*.timer' \) -not -path '*/dbus-1/*'); do
  case "$u" in */user/*) mode=--user;; *) mode=--system;; esac
  out=$(systemd-analyze verify $mode "$u" 2>&1 | grep -v -E "Can.t show|'\(man\)'|Failed to (create|load)|not-found|No such file|Unit .* not found|Cannot find|manager.*not|Transport|Failed to connect|is not executable|Command .* (is not|not found)|Failed to prepare|Failed to lookup|Failed to initialize") || true
  [[ -z $out ]] || { fail "unit $u"; unit_bad=1; echo "$out" | head -5 | sed 's/^/      /'; }
done
((unit_bad)) || pass "systemd units verify"

# the packaged scripts all exist where profiledef.sh says they are
miss=0
for p in $(grep -o '\["[^"]*"\]' profile/profiledef.sh | tr -d '[]"' ); do
  case "$p" in /etc/shadow|/etc/gshadow|/root) continue;; esac  # made by mkarchiso itself
  [[ -e "profile/airootfs$p" ]] || { echo "      listed in profiledef.sh but missing: $p"; miss=1; }
done
((miss)) && fail "profiledef.sh lists files that are not in airootfs" || pass "every file listed in profiledef.sh exists"

# PKGBUILDs: they parse, and say what they build
for d in packages/pkgbuilds/*/ ${YGGDRASIL_DIR:-../Yggdrasil}/packages/pkgbuilds/*/; do
  [[ -d $d ]] || continue
  if (cd "$d" && bash -n PKGBUILD 2>/dev/null && makepkg --printsrcinfo >/dev/null 2>&1); then :; else fail "PKGBUILD does not parse: $d"; fi
done
pass "PKGBUILDs parse"

# python tests
for t in tests/test_*.py; do step "python $t" python3 -W ignore "$t"; done
for t in tests/test_*.sh; do
  # a test marked "# needs: root" (a loop device, sudo) runs only when asked: LABYRINTH_ROOT_TESTS=1
  if grep -q '^# needs: root' "$t" && [[ ${LABYRINTH_ROOT_TESTS:-} != 1 ]]; then warn "skipped $t (needs root; LABYRINTH_ROOT_TESTS=1 runs it)"; continue; fi
  step "shell $t" bash "$t"
done

# the images of this version that were built here: none may go out without its signature
keyring=packages/pkgbuilds/labyrinth-keyring
isos=0
for iso in "${LABYRINTH_OUT_DIR:-out}"/labyrinth-{,*-}"$(<VERSION)"-*.iso; do
  [[ -f $iso ]] || continue
  isos=$((isos + 1))
  step "signature of $(basename "$iso")" iso_signed "$iso" "$keyring/labyrinth.gpg" "$(cut -d: -f1 "$keyring/labyrinth-trusted")"
done

if ((quick)); then warn "quick mode: Rust tests and the dependency audit were skipped"; else
  # (each such test ends well and says so in its output, which cargo does not show)
  bwrap --unshare-all --uid 0 --gid 0 --ro-bind / / --proc /proc true 2>/dev/null ||
    warn "bubblewrap cannot make a sandbox here: the Rust tests that run a program in one do nothing"
  for c in packages/*/Cargo.toml; do
    d=$(dirname "$c"); n=$(basename "$d")
    [[ $n == pkgbuilds ]] && continue
    step "cargo test $n" bash -c "cd '$d' && CARGO_TARGET_DIR=\${CARGO_TARGET_DIR:-/tmp/labyrinth-release-target/$n} cargo test --quiet"
  done
  # Yggdrasil's install program on Labyrinth's lists and settings (LAB-92, LAB-97), built outside Yggdrasil's own target
  step "install program with Labyrinth's lists and settings" env LABYRINTH_INSTALL_PROGRAM_TEST=1 \
    CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/labyrinth-release-target/install-system}" \
    python3 -W ignore tests/test_install_system.py TheInstallProgram
  if command -v cargo-audit >/dev/null; then
    for l in packages/*/Cargo.lock; do
      n=$(basename "$(dirname "$l")")
      out=$(cargo audit -f "$l" 2>&1); rc=$?
      if ((rc)); then fail "cargo audit $n (known vulnerable dependency)"; echo "$out" | grep -E "^(Crate|Version|Title|ID|Solution)" | head -12 | sed 's/^/      /'
      elif echo "$out" | grep -q "^warning"; then warn "cargo audit $n: $(echo "$out" | grep -c '^Crate:') unmaintained or yanked crate(s); run: cargo audit -f $l"
      else pass "cargo audit $n"; fi
    done
  else warn "cargo-audit is not installed (cargo install cargo-audit --locked)"; fi
fi

echo
echo "Not done here (need root or a VM): 1) labyrinth-publish-repo build && sudo LABYRINTH_PRESET=light scripts/build.sh  (builds the ISO)"
echo "                                   2) boot the ISO in a VM (scripts/vm), run the installer, then run labyrinth-selfcheck"
((isos)) ||
  echo "                                   3) no ISO of this version here: sign the one to release, then run this again (docs/RELEASE_CHECKS.md)"
echo "Result: $fails failed, $warns warning(s)."
exit $((fails > 0))
