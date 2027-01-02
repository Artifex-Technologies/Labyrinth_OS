#!/usr/bin/env bash
# Builds the Labyrinth OS ISO with mkarchiso. Run as root on Arch Linux (VM, bare metal or
# WSL), after `labyrinth-publish-repo build` (packages/publish-repo, as a normal user) has filled repo/x86_64/.
#
#   1. Makes the CachyOS keyring and mirrorlists available on this build host.
#   2. Copies profile/ (what git tracks) to a work directory, points [labyrinth] at the absolute repo path,
#      and creates the service symlinks (they are not kept in git: Windows checkouts turn
#      symlinks into text files).
#   3. Runs mkarchiso (a second time, with new package lists, when package files were missing on the servers), then writes each
#      new ISO's checksum beside it. The signature of an image that is released is a step of its own, by the account that has
#      the key: labyrinth-publish-repo sign ISO (docs/RELEASE_CHECKS.md).
#
# Output: out/labyrinth-VERSION-DATE-x86_64.iso (VERSION: the system version, docs/VERSIONING.md) and its SHA-256 checksum,
# out/labyrinth-VERSION-DATE-x86_64.iso.sha256, in sha256sum's format with the bare file name, so `cd out && sha256sum -c
# labyrinth-VERSION-DATE-x86_64.iso.sha256` checks it. Env: LABYRINTH_WORK_DIR, LABYRINTH_OUT_DIR override work/ and out/.
# LABYRINTH_PRESET=light (the image for everybody; or minimal, gaming, creative: see components.json) builds a lighter medium from
# the same profile: only that preset's components are on it, and the ISO is named labyrinth-PRESET-VERSION-DATE-x86_64.iso (its
# .sha256 likewise). The installer still offers the browsers and the AI
# (Sarina, Heimdall); what is not on the medium is fetched during the install or at the first login.
set -euo pipefail

# NAME.sha256 beside the ISO $1: sha256sum's line for it with the bare file name, so `sha256sum -c NAME.sha256` checks it in
# that folder. Written under another name first and renamed, so a stopped run never leaves a partial checksum file
# (tests/test_build_checksum.sh runs this function on its own).
iso_checksum() {
  local dir name
  dir=$(dirname -- "$1"); name=$(basename -- "$1")
  (cd -- "$dir" && sha256sum -- "$name" >"$name.sha256.part" && mv -f -- "$name.sha256.part" "$name.sha256")
}

# Copies the checkout's profile/ into $2 (the work copy), only the files git tracks: a file left in profile/ that git does not
# track (an old import, a stray copy, an editor's leftover) never reaches the image, and each one left out is named. Outside
# a git checkout (an unpacked release tarball) the whole folder. Root runs the build on a checkout a normal user owns, hence
# safe.directory; the copies are root's, as cp made them (tests/test_build_profile_copy.sh runs this function on its own).
copy_profile() {
  local root=$1 dest=$2 f
  local -a g=(git -c "safe.directory=$root" -C "$root/profile")
  if ! "${g[@]}" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    mkdir -p -- "$(dirname -- "$dest")"
    cp -r "$root/profile" "$dest"
    return
  fi
  while IFS= read -r -d '' f; do
    echo "note: left out of the image, not tracked by git: profile/$f" >&2
  done < <("${g[@]}" ls-files -z --others)
  mkdir -p "$dest"
  "${g[@]}" ls-files -z --cached \
    | tar -C "$root/profile" --null --no-recursion --ignore-failed-read -T - -cf - \
    | tar -C "$dest" --no-same-owner -xf -
}

# Whether the local packages in $1 have an installer that knows this system's start-up presets (tests/test_build_installer.sh runs this
# function on its own). They name a start-up image and no unified one (LAB-143). An installer from before Yggdrasil's pull request 160
# refuses them, and each install from the ISO would stop at its boot files.
installer_fits() {
  local have need=1.1.0-137
  have=$(bsdtar -tf "$1/labyrinth.db" | sed -n 's|^yggdrasil-installer-\([0-9][^/]*\)/desc$|\1|p')
  [[ -n $have ]] && (($(vercmp "$have" "$need") >= 0)) && return
  echo "error: this ISO needs yggdrasil-installer $need or newer, and repo/x86_64 has ${have:-none}: update the Yggdrasil checkout," \
    "then run labyrinth-publish-repo build again" >&2
  return 1
}

# Whether pacman stopped because package files or their signatures were not on the servers, by its messages in the file $1: a server
# answered 404 (or 410, gone), and then the download as a whole failed. The first alone is no such stop, since pacman asks the next
# server; the second alone is also what no network or a server's own fault ends with. A list that one server does not have is no
# package file. Everything else, above all a wrong signature or checksum, is not meant here. These are pacman's English words, so it
# has to run with LC_ALL=C.UTF-8 (tests/test_build_missing_files.sh runs this function and the tries below with a real pacman and a
# made-up server).
files_missing() {
  grep -qE "failed retrieving file '.*\.pkg\.tar.*' from .* : The requested URL returned error: (404|410)$" "$1" &&
    grep -qF 'failed to commit transaction (failed to retrieve some files)' "$1"
}

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work_dir="${LABYRINTH_WORK_DIR:-$repo_root/work}"
out_dir="${LABYRINTH_OUT_DIR:-$repo_root/out}"
profile_build_dir="$work_dir/profile"

[[ $EUID -eq 0 ]] || { echo "error: run as root (mkarchiso requires it)" >&2; exit 1; }
command -v mkarchiso >/dev/null || { echo "error: install archiso: pacman -S --needed archiso mtools libisoburn squashfs-tools dosfstools" >&2; exit 1; }

echo "==> Checking the generated package list is current"
python3 "$repo_root/scripts/gen-packages.py" --check

# The system version (docs/VERSIONING.md): VERSION, also in the medium's /etc/os-release and in the ISO's name
# (labyrinth-1.0.0-2026.11.11-x86_64.iso)
version=$(<"$repo_root/VERSION")
grep -qx "VERSION_ID=$version" "$repo_root/profile/airootfs/etc/os-release" \
  || { echo "error: profile/airootfs/etc/os-release does not say VERSION_ID=$version (scripts/release.sh writes both)" >&2; exit 1; }

echo "==> Labyrinth's package key on the build host"
# The local packages are signed (labyrinth-publish-repo build) and the build checks them (profile/pacman.conf). The key comes
# from this checkout's labyrinth-keyring package, by its full fingerprint, and is signed locally only once it matches.
LABYRINTH_FPR=C9CE784C8BD9B661042075972D3BD4B1E7CD07A5
if [[ ${LABYRINTH_UNSIGNED:-} == 1 ]]; then
  echo "    LABYRINTH_UNSIGNED=1: the local packages are trusted unsigned for this build"
elif ! pacman-key --list-keys "$LABYRINTH_FPR" >/dev/null 2>&1; then
  pacman-key --add "$repo_root/packages/pkgbuilds/labyrinth-keyring/labyrinth.gpg"
  pacman-key --finger "$LABYRINTH_FPR" 2>/dev/null | tr -d ' ' | grep -q "$LABYRINTH_FPR" \
    || { echo "error: labyrinth.gpg does not hold the key $LABYRINTH_FPR" >&2; exit 1; }
  pacman-key --lsign-key "$LABYRINTH_FPR"
else
  echo "    already present"
fi

echo "==> CachyOS keyring and mirrorlists on the build host"
if [[ ! -f /etc/pacman.d/cachyos-mirrorlist ]]; then
  # CachyOS's signing key, by its full fingerprint (a short id can be forged): the one trusted on the owner's PC, as published at
  # https://cachyos.org. The key is fetched, its fingerprint compared, and only then signed locally; pacman then checks the
  # keyring and mirrorlist packages below against it.
  CACHYOS_FPR=882DCFE48E2051D48E2562ABF3B607488DB35A47
  pacman-key --recv-keys "$CACHYOS_FPR" --keyserver keyserver.ubuntu.com
  pacman-key --finger "$CACHYOS_FPR" 2>/dev/null | tr -d ' ' | grep -q "$CACHYOS_FPR" \
    || { echo "error: the CachyOS key fetched does not have fingerprint $CACHYOS_FPR" >&2; exit 1; }
  pacman-key --lsign-key "$CACHYOS_FPR"
  base=https://mirror.cachyos.org/repo/x86_64/cachyos
  listing=$(curl -fsSL "$base/")
  urls=()
  for pkg in cachyos-keyring cachyos-mirrorlist cachyos-v3-mirrorlist; do
    f=$(grep -oE "${pkg}-[0-9][^\"']*\.pkg\.tar\.zst" <<<"$listing" | grep -v '\.sig$' | sort -V | tail -n1)
    [[ -n $f ]] || { echo "error: could not find $pkg at $base" >&2; exit 1; }
    urls+=("$base/$f")
  done
  pacman -U --noconfirm "${urls[@]}"
else
  echo "    already present"
fi

compgen -G "$repo_root/repo/x86_64/labyrinth.db*" >/dev/null \
  || { echo "error: no local repo at repo/x86_64; run labyrinth-publish-repo build as a regular user first (docs/PACKAGE_REPO.md)" >&2; exit 1; }
installer_fits "$repo_root/repo/x86_64" || exit 1

echo "==> Stale copies of the local packages in pacman's cache"
# A build can make a package again under the same version (a -git recipe, or --force), so a file of the same name can sit in this host's
# pacman cache with other contents. mkarchiso uses that cache, finds the old file first and stops on its checksum (2026-11-12:
# labyrinth-keyring). Such a copy is only an older build of one of these packages: it goes, its signature with it.
while read -r cache; do
  for f in "$repo_root"/repo/x86_64/*.pkg.tar.zst; do
    c="$cache/${f##*/}"
    if [[ -f $c ]] && ! cmp -s "$f" "$c"; then
      rm -f -- "$c" "$c.sig"
      echo "    removed the older $c"
    fi
  done
done < <(pacman-conf CacheDir)

echo "==> Preparing the work copy of profile/"
rm -rf --one-file-system "${profile_build_dir:?}"
mkdir -p "$work_dir"
copy_profile "$repo_root" "$profile_build_dir"
# junk never reaches the image: Python caches (they held compiled copies of removed programs) and editor leftovers, should
# any be tracked or the checkout not be a git one.
find "$profile_build_dir" \( -name __pycache__ -o -name '*.pyc' -o -name '*~' -o -name '*.orig' -o -name '*.rej' -o -name '.*.swp' \) \
  -prune -exec rm -rf {} +
sed -i "s|@@LABYRINTH_REPO_DIR@@|$repo_root/repo/x86_64|g" "$profile_build_dir/pacman.conf"
[[ ${LABYRINTH_UNSIGNED:-} == 1 ]] && sed -i '/^\[labyrinth\]/,/^Server/ s/^SigLevel = Required$/SigLevel = Optional TrustAll/' "$profile_build_dir/pacman.conf"
if [[ -n ${LABYRINTH_PRESET:-} ]]; then
  echo "==> A lighter medium: the $LABYRINTH_PRESET preset"
  python3 "$repo_root/scripts/gen-packages.py" --preset "$LABYRINTH_PRESET" --out "$profile_build_dir/packages.x86_64"
  sed -i "s|^iso_name=\"labyrinth\"|iso_name=\"labyrinth-$LABYRINTH_PRESET\"|" "$profile_build_dir/profiledef.sh"
fi

sed -i "s|^iso_version=\"|iso_version=\"$version-|" "$profile_build_dir/profiledef.sh"

# What labyrinth-system-files (and another of our recipes) brings leaves the ISO's copy of airootfs: mkarchiso copies airootfs
# before it installs the packages, and a file in both stops pacstrap ("exists in filesystem"). The image gets them from the
# packages, so an installed system's updates refresh them (scripts/system-files.sh, profile/not-packaged.txt).
echo "==> Leaving the packaged files to their packages"
{ "$repo_root/scripts/system-files.sh"; "$repo_root/scripts/system-files.sh" recipes; } | while IFS= read -r f; do
  rm -f -- "$profile_build_dir/airootfs$f"
done
find "$profile_build_dir/airootfs" -mindepth 1 -type d -empty -delete

# Service wiring as symlinks (mkarchiso copies airootfs over the pacstrapped root as-is).
sysd="$profile_build_dir/airootfs/etc/systemd/system"
mkdir -p "$sysd/multi-user.target.wants" "$sysd/bluetooth.target.wants"
ln -sf /usr/lib/systemd/system/graphical.target "$sysd/default.target"
# the login screen: greetd with Yggdrasil's greeter (on the live medium it signs the live user in, see greetd.service.d/live.conf)
ln -sf /usr/lib/systemd/system/greetd.service "$sysd/display-manager.service"
ln -sf /usr/lib/systemd/system/NetworkManager.service "$sysd/multi-user.target.wants/NetworkManager.service"
# what network-online.target waits for (an installed system has it from `systemctl enable NetworkManager`); networkd and its own wait
# stay off through the preset in profile/airootfs/usr/lib/systemd/system-preset/50-labyrinth.preset
mkdir -p "$sysd/network-online.target.wants"
ln -sf /usr/lib/systemd/system/NetworkManager-wait-online.service "$sysd/network-online.target.wants/NetworkManager-wait-online.service"
# AppArmor's profiles, loaded at every start (the unit's own WantedBy; it skips itself when the kernel word is missing)
ln -sf /usr/lib/systemd/system/apparmor.service "$sysd/multi-user.target.wants/apparmor.service"
ln -sf /usr/lib/systemd/system/bluetooth.service "$sysd/bluetooth.target.wants/bluetooth.service"
ln -sf /dev/null "$sysd/systemd-firstboot.service"
ln -sf /etc/systemd/system/pacman-init.service "$sysd/multi-user.target.wants/pacman-init.service"
mkdir -p "$sysd/getty.target.wants"
ln -sf /usr/lib/systemd/system/serial-getty@.service "$sysd/getty.target.wants/serial-getty@ttyS0.service"
# the boot entry with speech (accessibility=on, which both units check for): archiso's console speech, live medium only
# (labyrinth-install-cleanup removes the units and these links from the installed system)
mkdir -p "$sysd/sound.target.wants"
ln -sf /etc/systemd/system/livecd-alsa-unmuter.service "$sysd/sound.target.wants/livecd-alsa-unmuter.service"
ln -sf /etc/systemd/system/livecd-talk.service "$sysd/multi-user.target.wants/livecd-talk.service"
# and the live desktop's screen reader after it (the session's autostart starts it; it checks the word too)
userd="$profile_build_dir/airootfs/etc/systemd/user"
mkdir -p "$userd/xdg-desktop-autostart.target.wants"
ln -sf /etc/systemd/user/labyrinth-live-screen-reader.service \
  "$userd/xdg-desktop-autostart.target.wants/labyrinth-live-screen-reader.service"
# Printing is built in (Settings > Printers): CUPS starts when something prints, Avahi finds the printers on the network
mkdir -p "$sysd/sockets.target.wants"
ln -sf /usr/lib/systemd/system/cups.socket "$sysd/sockets.target.wants/cups.socket"
ln -sf /usr/lib/systemd/system/avahi-daemon.service "$sysd/multi-user.target.wants/avahi-daemon.service"
# Hybrid graphics: lets the desktop start an app on the dedicated GPU (harmless on a computer with one)
ln -sf /usr/lib/systemd/system/switcheroo-control.service "$sysd/multi-user.target.wants/switcheroo-control.service"
# Services the components in the image ask for (components.json "enable_global"), enabled as labyrinth-apps would on an installed system
python3 - "$repo_root/profile/airootfs/usr/share/labyrinth/components.json" "$profile_build_dir/packages.x86_64" <<'PY' | while read -r unit; do
import json, re, sys
comps = json.load(open(sys.argv[1]))["components"]
present = set(re.findall(r"^# component: (\S+)", open(sys.argv[2]).read(), re.M))
for c in comps:
    if c["id"] in present:
        for u in c.get("enable_system", []):
            print("system", u)
        for u in c.get("enable_global", []):
            print("user", u)
PY
  read -r kind name <<<"$unit"
  case "$name" in
    *.socket) want=sockets.target.wants ;;
    *.timer) want=timers.target.wants ;;
    *) want=$([[ $kind == user ]] && echo default.target.wants || echo multi-user.target.wants) ;;
  esac
  if [[ $kind == user ]]; then dir="$profile_build_dir/airootfs/etc/systemd/user/$want"; src="/usr/lib/systemd/user/$name"
  else dir="$sysd/$want"; src="/usr/lib/systemd/system/$name"; fi
  mkdir -p "$dir"
  ln -sf "$src" "$dir/$name"
  echo "    enabled $kind unit $name"
done

# a folder made here belongs to the checkout's owner: the signature is written into it with their key, not by root
[[ -d $out_dir ]] || {
  mkdir -p "$out_dir"
  chown -- "$(stat -c %u:%g "$repo_root")" "$out_dir" || echo "note: $out_dir stays root's, and signing needs a folder you can write to" >&2
}
started="$work_dir/mkarchiso-started"
messages="$work_dir/mkarchiso-messages"
sync="$profile_build_dir/airootfs/usr/share/labyrinth/sync"

# The servers can be out of step with their own lists for some minutes: a list names a new build that is not there yet (2027-01-01:
# glibc, gcc). Then, and only then, all of this is done a second time, after a pause.
for try in 1 2; do
  # mkarchiso remembers the steps it finished in the work directory and skips them next time, so a second build in the same folder
  # would reuse the first build's packages and ignore everything changed since. Every build and every try starts from nothing.
  echo "==> Clearing the previous mkarchiso work directory"
  rm -rf --one-file-system "${work_dir:?}/iso"

  # The package lists the image is built from (mkarchiso removes its own after pacstrap). The live system copies them into
  # /var/lib/pacman/sync at start (etc/tmpfiles.d/labyrinth-live-sync.conf), so the installer's pacman can install a chosen
  # browser from them without a full upgrade; the installed system drops them (labyrinth-install-cleanup). Fetched just before
  # mkarchiso's own pacstrap, with the same pacman.conf.
  echo "==> Saving the package lists for the installer"
  lists=$(mktemp -d)
  pacman -Sy --config "$profile_build_dir/pacman.conf" --dbpath "$lists" --logfile /dev/null >/dev/null
  rm -rf -- "$sync"
  install -d -m 755 "$sync"
  find "$lists/sync" -maxdepth 1 -type f \( -name '*.db' -o -name '*.db.sig' \) -exec install -m 644 -t "$sync" {} +
  rm -rf --one-file-system "${lists:?}"

  echo "==> Running mkarchiso"
  # the ISOs this run makes are the ones in out/ newer than this mark (mkarchiso names them; an older one of the same name is
  # overwritten, so it is new again)
  touch -- "$started"
  # (its error output is kept as well as shown; the normal output stays as it is, with pacman's progress on a terminal)
  status=0
  { LC_ALL=C.UTF-8 mkarchiso -v -w "$work_dir/iso" -o "$out_dir" "$profile_build_dir" 2>&1 >&3 3>&- | tee -- "$messages" >&2; } 3>&1 || status=$?
  ((status)) || break
  if ((try == 2)) || ! files_missing "$messages"; then exit "$status"; fi
  # (packages/daily-check/github/image.sh looks for this line)
  echo "note: package files were missing on the download servers (404): a second try after 5 minutes, with new package lists"
  sleep 300
done
# a profile may only be switched off for a program the image does not have (/etc/apparmor.d/disable, docs/HARDENING.md)
echo "==> AppArmor's switched-off profiles and the image's programs"
LABYRINTH_IMAGE_ROOT="$work_dir/iso/x86_64/airootfs" python3 "$repo_root/tests/test_apparmor_profiles.py" OnTheImage
echo "==> SHA-256 checksums beside the ISOs"
made=0
while IFS= read -r -d '' iso; do
  iso_checksum "$iso"
  echo "    $iso.sha256"
  made=$((made + 1))
done < <(find "$out_dir" -maxdepth 1 -type f -name '*.iso' -newer "$started" -print0)
((made)) || { echo "error: mkarchiso made no ISO in $out_dir" >&2; exit 1; }
echo "==> Done: $out_dir"
echo "    An image to release also gets a signature, as the normal user who has the key: labyrinth-publish-repo sign ISO"
