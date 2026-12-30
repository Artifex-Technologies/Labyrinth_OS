#!/usr/bin/env bash
# The ISO's signature (LAB-256): the release check fails for an image without a good one by Labyrinth's key. Runs release-check.sh's
# iso_signed on its own, on a made-up file with made-up keys in a GnuPG home of their own, and reads that the key's fingerprint is
# the same one everywhere it stands. No root, and never the real key.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
r=$here/scripts/release-check.sh
pass=0; fail=0
check() { if eval "$2"; then echo "PASS $1"; pass=$((pass + 1)); else echo "FAIL $1"; fail=$((fail + 1)); fi; }
t=$(mktemp -d)
export GNUPGHOME=$t/g   # every gpg below
mkdir -m 700 "$GNUPGHOME"
trap 'gpgconf --kill all; cd /; rm -rf "$t"' EXIT

fn=$(sed -n '/^iso_signed() {$/,/^}$/p' "$r")
check "release-check.sh has the function" "[[ -n \$fn ]]"
eval "$fn"

for who in ours other; do gpg --batch --quiet --passphrase '' --quick-generate-key "$who" ed25519 sign never 2>/dev/null; done
fpr() { gpg --batch --with-colons --list-keys "$1" 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }'; }
ours=$(fpr ours); other=$(fpr other)
gpg --batch --export "$ours" >"$t/ours.gpg"
gpg --batch --export "$ours" "$other" >"$t/both.gpg"
iso=$t/labyrinth-9.9.9-2099.01.01-x86_64.iso; name=$(basename "$iso")
head -c 100000 /dev/urandom >"$iso"
sum() { (cd "$t" && sha256sum "$name" >"$name.sha256"); }
sign() { rm -f "$iso.sig"; gpg --batch --quiet --local-user "$1" --detach-sign --no-armor --output "$iso.sig" "$iso" 2>/dev/null; }
good() { said=$(iso_signed "$iso" "${1:-$t/ours.gpg}" "$ours" 2>&1); }

check "no checksum: refused" "! good && [[ \$said == *'.sha256 is missing'* ]]"
sum
check "no signature: refused, with the command that makes it" "! good && [[ \$said == *\"labyrinth-publish-repo sign \$iso\"* ]]"
sign "$ours"
check "signed with our key: good" "good"
cd "$t" || exit 1
check "also with paths relative to the folder it runs in" "iso_signed '$name' ours.gpg '$ours' >/dev/null 2>&1"
cd "$here" || exit 1
sign "$other"
check "signed with a key that is not in the keyring: refused" "! good && [[ \$said == *'not a good signature'* ]]"
check "signed with another key that is in the keyring: refused" "! good '$t/both.gpg' && [[ \$said == *'not a good signature'* ]]"
sign "$ours"; printf x >>"$iso"
check "a changed image: refused for its checksum" "! good && [[ \$said == *'does not have the checksum'* ]]"
sum
check "a changed image with a new checksum: refused for its signature" "! good && [[ \$said == *'not a good signature'* ]]"
# (a good signature and more in the same file: gpgv refuses it, and so does whoever follows the README)
sign "$ours"; echo other >"$t/other"
gpg --batch --quiet --local-user "$ours" --detach-sign --no-armor --output - "$t/other" >>"$iso.sig" 2>/dev/null
check "a good signature followed by a bad one: refused" "! good && [[ \$said == *'not a good signature'* ]]"
sign "$ours"
check "(the image as it is now is good)" "good"
(cd "$t" && sha256sum other >"$name.sha256")
check "a checksum of another file in the folder: refused" "! good && [[ \$said == *'does not have the checksum'* ]]"

# one fingerprint everywhere it stands
k=$here/packages/pkgbuilds/labyrinth-keyring
key=$(cut -d: -f1 "$k/labyrinth-trusted")
check "the keyring people check with holds that key, and only it" \
  "[[ \$(gpg --batch --with-colons --show-keys '$k/labyrinth.gpg' 2>/dev/null | awk -F: '\$1 == \"fpr\" { print \$10 }') == '$key' ]]"
check "the README names it" "grep -qx '$key' '$here/README.md'"
check "so does docs/PACKAGE_REPO.md" "grep -qF '$key' '$here/docs/PACKAGE_REPO.md'"
check "the signing program uses it" "grep -qxF 'pub const KEY: &str = \"$key\";' '$here/packages/publish-repo/src/publish.rs'"
check "build.sh trusts it" "grep -qx 'LABYRINTH_FPR=$key' '$here/scripts/build.sh'"

# release-check.sh as a whole looks at the images of this version in the output folder
check "the release check looks at each image of this version" \
  "grep -qF 'step \"signature of \$(basename \"\$iso\")\" iso_signed \"\$iso\"' '$r' && grep -qF '/labyrinth-{,*-}\"\$(<VERSION)\"-*.iso; do' '$r'"

echo; echo "$pass passed, $fail failed"
((fail == 0))
