#!/usr/bin/env bash
# AppArmor's profiles compiled when the ISO is built, so the stick does not compile them at each start (LAB-95).
#
# apparmor_parser files compiled profiles under /var/cache/apparmor/ID.N, ID a hash of the kernel's AppArmor features
# (/sys/kernel/security/apparmor/features), with the features themselves in that folder's .features. At a start,
# apparmor.service (which writes no cache) reads a profile from there only when the running kernel's features are exactly
# those, the file's header matches the parser's version and no file the profile reads is newer; else, and when the kernel
# refuses a cached profile, the parser compiles it as it would without a cache (AppArmor 4.1.8: parser_main.c and
# policy_cache.c, libapparmor's policy_cache.c). A profile in complain mode by a force-complain link is never cached.
#
# A kernel's features can only be read while it runs: the computer that builds the ISO gives its own when it runs, with
# AppArmor on, the very kernel the image gets (the same name in /usr/lib/modules); otherwise the image has no cache.
#
#   image-apparmor-cache.sh prepare AIROOTFS  (scripts/build.sh, as root) this kernel's features, this script and a pacman
#                                             hook into the build's copy of airootfs; nothing when AppArmor is off here
#   image-apparmor-cache.sh compile           (that hook, inside the image while mkarchiso installs its packages) the
#                                             profiles compiled into /var/cache/apparmor when the image has this kernel;
#                                             then the hook, the features and this script are removed
#   image-apparmor-cache.sh check ROOT        (scripts/build.sh, after mkarchiso, on its finished root) says what the image
#                                             has; exit 1 when the hook's files are left or the image has this kernel but
#                                             no cache
# For tests: LABYRINTH_AA_FEATURES (the features folder), LABYRINTH_KERNEL (the running kernel's name), LABYRINTH_ROOT (a
# folder in front of the image's paths when compiling), APPARMOR_PARSER (the parser).
set -u
shopt -s nullglob

BUILD=/usr/share/labyrinth/build-apparmor-cache
HOOK=/etc/pacman.d/hooks/zz-labyrinth-apparmor-cache.hook
FEATURES=${LABYRINTH_AA_FEATURES:-/sys/kernel/security/apparmor/features}
KERNEL=${LABYRINTH_KERNEL:-$(uname -r)}

# the features folder copied file by file (securityfs gives its files no size, so each is read to its end)
copy() {
  local e
  mkdir -p "$2" || return 1
  for e in "$1"/*; do
    if [[ -d $e ]]; then copy "$e" "$2/${e##*/}" || return 1
    elif [[ -f $e ]]; then cat -- "$e" >"$2/${e##*/}" || return 1; fi
  done
}

# the compiled profiles under a cache folder ($1/var/cache/apparmor/ID.N/NAME, not .features)
count() {
  local f n=0
  for f in "$1"/var/cache/apparmor/*/*; do [[ -f $f ]] && n=$((n + 1)); done
  echo "$n"
}

prepare() {
  local air=$1
  if [[ ! -d $FEATURES ]]; then
    echo "    none: AppArmor is off on this computer, so no kernel's features are known; the stick compiles its profiles at each start"
    return 0
  fi
  rm -rf -- "${air:?}$BUILD"
  copy "$FEATURES" "$air$BUILD/features" || { echo "error: cannot copy $FEATURES" >&2; return 1; }
  printf '%s\n' "$KERNEL" >"$air$BUILD/kernel"
  cp -- "${BASH_SOURCE[0]}" "$air$BUILD/image-apparmor-cache.sh"
  mkdir -p "$air${HOOK%/*}"
  cat >"$air$HOOK" <<EOF
# Written by scripts/build.sh for one ISO build (LAB-95); the script it runs removes it again.
[Trigger]
Operation = Install
Type = Package
Target = apparmor

[Action]
Description = Compiling AppArmor's profiles for the medium's kernel...
When = PostTransaction
Exec = /bin/bash $BUILD/image-apparmor-cache.sh compile
EOF
  echo "    with the AppArmor features of this computer's kernel, $KERNEL: used if the image gets that kernel"
}

compile() {
  local root=${LABYRINTH_ROOT:-} kernel
  kernel=$(<"$root$BUILD/kernel")
  if [[ -n $kernel && -d $root/usr/lib/modules/$kernel ]]; then
    # as apparmor.service runs it (the same profiles, parser.conf and cache folder), but with the features given and nothing
    # loaded into this kernel
    "${APPARMOR_PARSER:-apparmor_parser}" --skip-kernel-load --write-cache --kernel-features "$BUILD/features" -- /etc/apparmor.d \
      || echo "warning: apparmor_parser could not compile every profile; those compile at each start"
    echo "AppArmor: $(count "$root") profiles compiled for kernel $kernel into /var/cache/apparmor (those in complain mode by a" \
      "force-complain link compile at each start)"
  else
    echo "AppArmor: no compiled profiles: the image's kernel is not $kernel, the one the computer that built it runs"
  fi
  rm -rf -- "${root}$BUILD" "$root$HOOK"
}

check() {
  local root=$1 n bad=0
  if [[ -e $root$BUILD || -e $root$HOOK ]]; then
    echo "error: the image still has $BUILD or $HOOK: the hook did not run" >&2
    bad=1
  fi
  n=$(count "$root")
  if ((n > 0)); then
    echo "    AppArmor: $n profiles compiled in the image, for kernel $KERNEL"
  elif [[ -d $FEATURES && -d $root/usr/lib/modules/$KERNEL ]]; then
    echo "error: the image has this computer's kernel, $KERNEL, but no compiled AppArmor profiles" >&2
    bad=1
  else
    echo "    AppArmor: no compiled profiles in the image (this computer does not run its kernel with AppArmor on); the stick" \
      "compiles them at each start"
  fi
  return "$bad"
}

case ${1:-}:$# in
  prepare:2) prepare "$2" ;;
  compile:1) compile ;;
  check:2) check "$2" ;;
  *)
    echo "usage: $0 prepare AIROOTFS | compile | check ROOT" >&2
    exit 2
    ;;
esac
