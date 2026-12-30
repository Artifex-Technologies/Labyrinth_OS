#!/usr/bin/env bash
# Builds an image from what is public, and nothing else: this checkout and the packages of the release `packages`, whose signatures
# scripts/build.sh checks. In Arch's container, with a Docker that runs as root (scripts/build.sh mounts). For the daily check only:
# it is not signed, and never leaves the computer it was built on.
#
#   image.sh FILE.iso          GH_TOKEN: a token that may read (without one GitHub counts the requests of all who share an address)
set -euo pipefail
iso=$(realpath "$1") repo=$(realpath "$(dirname "$0")/../../..")
work=$(mktemp -d "$(dirname "$iso")/image.XXXXXX")
trap 'sudo rm -rf -- "${work:?}"' EXIT
mkdir -p "$work/packages" "$work/out"
gh release download packages --repo Artifex-Technologies/Labyrinth_OS --dir "$work/packages"
# (a copy: the build links the packages into it, and the compression is turned down: 19 takes a runner a quarter of an hour)
git clone --quiet "$repo" "$work/src"
sed -i "s/'-Xcompression-level' '19'/'-Xcompression-level' '3'/" "$work/src/profile/profiledef.sh"
grep -q "'-Xcompression-level' '3'" "$work/src/profile/profiledef.sh"
docker run --rm --privileged -v "$work:/w" docker.io/library/archlinux:latest bash -euc '
  pacman-key --init && pacman-key --populate archlinux
  pacman -Syu --noconfirm --needed git python archiso mtools libisoburn squashfs-tools dosfstools curl
  git config --global --add safe.directory "*"
  mkdir -p /w/src/repo && ln -s /w/packages /w/src/repo/x86_64
  LABYRINTH_WORK_DIR=/w/work LABYRINTH_OUT_DIR=/w/out bash /w/src/scripts/build.sh' >"$work/log" 2>&1 || {
  tail -n 60 "$work/log"
  exit 1
}
sudo chown "$(id -u):$(id -g)" "$work"/out/*.iso
mv "$work"/out/*.iso "$iso"
