#!/usr/bin/env bash
# Builds an image from what is public, and nothing else: this checkout and the packages of the release `packages`, whose signatures
# scripts/build.sh checks. In Arch's container, with a Docker that runs as root (scripts/build.sh mounts). For the checks only:
# it is not signed, and never leaves the computer it was built on.
#
#   image.sh [--own] FILE.iso  GH_TOKEN: a token that may read (without one GitHub counts the requests of all who share an address)
#
# --own: this checkout's own packages are built too and take the place of the published ones, so that a pull request's image has the
# pull request's code. Those are the image's packages whose recipe fetches nothing: all they are made from is here. The others (the
# desktop, Heimdall, Limbo, Sarina, Saga, fonts, sudo-rs) come as they are published, and a warning names each whose recipe the pull
# request changes.
set -euo pipefail
own=''
if [ "$1" = --own ]; then own=yes; shift; fi
iso=$(realpath "$1") repo=$(realpath "$(dirname "$0")/../../..")
work=$(mktemp -d "$(dirname "$iso")/image.XXXXXX")
trap 'sudo rm -rf -- "${work:?}"' EXIT
mkdir -p "$work/packages" "$work/own" "$work/out"
gh release download packages --repo Artifex-Technologies/Labyrinth_OS --dir "$work/packages"
# (a copy: the build links the packages into it, and the compression is turned down: 19 takes a runner a quarter of an hour)
git -c advice.detachedHead=false clone --quiet "$repo" "$work/src"
sed -i "s/'-Xcompression-level' '19'/'-Xcompression-level' '3'/" "$work/src/profile/profiledef.sh"
grep -q "'-Xcompression-level' '3'" "$work/src/profile/profiledef.sh"
names=()
if [ -n "$own" ]; then
  while read -r n; do
    recipe=$work/src/packages/pkgbuilds/$n/PKGBUILD
    if [ ! -e "$recipe" ]; then continue; fi
    if ! grep -qE '^source=.*(::|://)' "$recipe"; then
      names+=("$n")
    # (HEAD^1: what the pull request goes into)
    elif ! git -C "$repo" diff --quiet HEAD^1 HEAD -- "packages/pkgbuilds/$n" 2>/dev/null; then
      echo "::warning title=New install::$n is in the image as it is published, not as it is changed here"
    fi
  # (labyrinth-tools brings the boot stub along, which the list does not name)
  done < <(grep -v '^ *#' "$repo/profile/packages.x86_64"; echo labyrinth-boot-stub)
  echo "from this checkout: ${names[*]:?no package of its own}"
  # pacman takes a package from the first repository that has it. The published ones keep their own, with its signatures
  sed -i "s|^\[labyrinth\]$|[own]\nSigLevel = Optional TrustAll\nServer = file:///w/own\n\n&|" "$work/src/profile/pacman.conf"
  grep -q '^\[own\]$' "$work/src/profile/pacman.conf"
fi
failed=''
docker run --rm --privileged -v "$work:/w" docker.io/library/archlinux:latest bash -euc '
  pacman-key --init && pacman-key --populate archlinux
  pacman -Syu --noconfirm --needed git python archiso mtools libisoburn squashfs-tools dosfstools curl
  git config --system --add safe.directory "*"
  if [ $# -gt 0 ]; then
    pacman -S --noconfirm --needed base-devel rust
    useradd -m builder
    # (in a folder of its own: /w is closed to it)
    mkdir /home/builder/own
    cp -r /w/src /home/builder/src
    chown -R builder: /home/builder
    for n in "$@"; do
      # (-d: what the package needs to run is not needed here; --nocheck: the checks workflow runs the tests)
      su builder -c "cd ~/src/packages/pkgbuilds/$n && PKGDEST=~/own makepkg --nodeps --nocheck --config ~/src/scripts/makepkg.conf"
    done
    cp /home/builder/own/*.pkg.tar.zst /w/own/
    repo-add --quiet /w/own/own.db.tar.gz /w/own/*.pkg.tar.zst
  fi
  mkdir -p /w/src/repo && ln -s /w/packages /w/src/repo/x86_64
  LABYRINTH_WORK_DIR=/w/work LABYRINTH_OUT_DIR=/w/out bash /w/src/scripts/build.sh
  # whether they are the ones that went in
  for n in "$@"; do
    f=$(basename /w/own/"$n"-[0-9]*.pkg.tar.zst)
    [ -d "/w/work/iso/x86_64/airootfs/var/lib/pacman/local/${f%-*}" ] || { echo "error: the image does not have $f"; exit 1; }
  done' image "${names[@]}" >"$work/log" 2>&1 || failed=yes
# a build that needed its second try says so, also when it went well
if again=$(grep -aom1 'package files were missing on the download servers.*' "$work/log"); then
  echo "::warning title=The image::$again"
  echo "- The image: $again" >>"${GITHUB_STEP_SUMMARY:-/dev/null}"
fi
if [ -n "$failed" ]; then
  tail -n 60 "$work/log"
  exit 1
fi
sudo chown "$(id -u):$(id -g)" "$work"/out/*.iso
mv "$work"/out/*.iso "$iso"
