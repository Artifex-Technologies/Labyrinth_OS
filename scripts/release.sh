#!/usr/bin/env bash
# Versions and releases (docs/VERSIONING.md). The repositories sit side by side: this one, Yggdrasil, Heimdall, ...
#
#   scripts/release.sh                       every project's version, and the version each package would be built as now,
#                                            next to the one installed on this computer (read only: builds and changes nothing)
#   scripts/release.sh changes [PROJECT]     how much changed in each project since its last release (of PROJECT every change
#                                            by its title); read only
#   scripts/release.sh PROJECT NEW           a release: NEW is X.Y.Z, or patch / minor / major (raises that part of the
#                                            current version). Writes the VERSION file (for the system also the
#                                            medium's /etc/os-release; for Sarina also its tarball recipe; the Rust
#                                            programs read VERSION when they are built, so nothing else names the number),
#                                            commits only those, tags the commit vX.Y.Z and says how to push.
#                                            Pushes nothing; every build number starts again at 1.
#
# PROJECT: system (Labyrinth OS: this repository), yggdrasil, heimdall, limbo, sarina, kairos, argus (the app; the firmware
# keeps its own ARG-... names), daedalus, saga, icarus, boreas, apollo; and private projects named in scripts/release.local
# (git-ignored, one `name=folder` per line, the folder beside this repository's or absolute), listed after these.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
parent="$(dirname "$root")"
ygg="${YGGDRASIL_DIR:-$parent/Yggdrasil}"
declare -A dirs=([system]="$root" [yggdrasil]="$ygg" [heimdall]="$parent/Heimdall" [limbo]="$parent/Limbo" [sarina]="$parent/Sarina"
                 [kairos]="$parent/Kairos" [argus]="$parent/Argus_App" [daedalus]="$parent/Daedalus_CAD"
                 [saga]="$parent/Saga" [icarus]="$parent/Icarus"
                 [boreas]="$parent/Boreas" [apollo]="$parent/Apollo")
order=(system yggdrasil heimdall limbo sarina kairos argus daedalus saga icarus boreas apollo)
# private projects: from a local file that is never committed, so this script names no private repository
if [[ -f "$root/scripts/release.local" ]]; then
  while IFS='=' read -r name folder; do
    [[ $name =~ ^[a-z][a-z0-9-]*$ && -n $folder && -z ${dirs[$name]+x} ]] || continue
    [[ $folder == /* ]] || folder="$parent/$folder"
    dirs[$name]=$folder
    order+=("$name")
  done < "$root/scripts/release.local"
fi
die() { echo "error: $*" >&2; exit 1; }

# --- the list ------------------------------------------------------------------------------------------------------------

# recipe_version DIR: the version the recipe in DIR would get if it were built now, from the checkouts next to this one (a
# -git recipe's clone is stood in for by the checkout of the same repository)
# shellcheck disable=SC2034,SC2154  # makepkg's variables, set here for the recipe and set by it
recipe_version() {
  local d=$1 fake
  fake=$(mktemp -d)
  (
    set +eu
    cd "$d" || exit 1
    startdir=$d BUILDDIR=$d srcdir=$fake
    # shellcheck disable=SC1091
    source ./PKGBUILD >/dev/null 2>&1
    for s in "${source[@]}"; do
      [[ $s == *::git+* && $s != *'#'* ]] || continue
      local name=${s%%::*} url=${s#*::git+} repo
      if [[ $url == file://* ]]; then repo=${url#file://}; else repo=$parent/$(basename "$url" .git); fi
      [[ -d $repo/.git ]] && ln -s "$repo" "$fake/$name"
    done
    source ./PKGBUILD >/dev/null 2>&1
    echo "$pkgname ${epoch:+$epoch:}$pkgver-$pkgrel"
  )
  rm -rf "$fake"
}

list() {
  printf '%-10s %-8s %-9s %s\n' PROJECT VERSION RELEASED FOLDER
  for p in "${order[@]}"; do
    local d=${dirs[$p]} v base
    [[ -d $d ]] || continue
    v=$(git -C "$d" show HEAD:VERSION 2>/dev/null || echo -)
    base=$(git -C "$d" log -1 --format=%h -- VERSION 2>/dev/null)
    printf '%-10s %-8s %-9s %s\n' "$p" "$v" "${base:--}" "$d"
  done
  echo
  printf '%-30s %-28s %-16s %s\n' PACKAGE INSTALLED "WOULD BE BUILT" ""
  local d line name new old c verdict
  for d in "$root"/packages/pkgbuilds/*/ "$root"/profile/airootfs/usr/share/labyrinth/pkgbuilds/*/ "$ygg"/packages/pkgbuilds/*/; do
    [[ -f $d/PKGBUILD ]] || continue
    line=$(recipe_version "${d%/}")
    name=${line%% *} new=${line#* }
    old=$(pacman -Q "$name" 2>/dev/null | cut -d' ' -f2 || true)
    if [[ -z $old ]]; then verdict="(not installed)"
    else
      c=$(vercmp "$new" "$old")
      if ((c > 0)); then verdict="newer"; elif ((c == 0)); then verdict="the same"; else verdict="OLDER: would not be installed as an update"; fi
    fi
    printf '%-30s %-28s %-16s %s\n' "$name" "${old:--}" "$new" "$verdict"
  done
}

# --- what changed --------------------------------------------------------------------------------------------------------

# since_release DIR [FORMAT]: the commits since the release that touch more than texts, pictures and checks
since_release() {
  local base
  base=$(git -C "$1" log -1 --format=%H -- VERSION)
  git -C "$1" log --no-merges --format="${2:-%h}" "$base..HEAD" -- . ':!*.md' ':!docs' ':!.github' ':!tests' ':!assets/screenshots'
}

changes() {
  local p d base
  if [[ -n ${1:-} ]]; then
    d=${dirs[$1]:-}
    [[ -n $d ]] || die "unknown project '$1' (one of: ${order[*]})"
    since_release "$d" '%cs  %s'
    return
  fi
  printf '%-10s %-8s %-11s %s\n' PROJECT VERSION SINCE CHANGES
  for p in "${order[@]}"; do
    d=${dirs[$p]}
    git -C "$d" cat-file -e HEAD:VERSION 2>/dev/null || continue
    base=$(git -C "$d" log -1 --format=%cs -- VERSION)
    printf '%-10s %-8s %-11s %s\n' "$p" "$(git -C "$d" show HEAD:VERSION)" "$base" "$(since_release "$d" | wc -l)"
  done
}

# --- a release -------------------------------------------------------------------------------------------------------------

release() {
  local project=$1 want=$2 d=${dirs[$1]:-} cur new tag
  [[ -n $d ]] || die "unknown project '$project' (one of: ${order[*]})"
  [[ -e $d/.git ]] || die "$d is not a git checkout"
  cur=$(git -C "$d" show HEAD:VERSION 2>/dev/null) || die "$d has no committed VERSION file"
  [[ $cur =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] || die "$d/VERSION is '$cur', not MAJOR.MINOR.PATCH"
  case $want in
    patch) new="${BASH_REMATCH[1]}.${BASH_REMATCH[2]}.$((BASH_REMATCH[3] + 1))" ;;
    minor) new="${BASH_REMATCH[1]}.$((BASH_REMATCH[2] + 1)).0" ;;
    major) new="$((BASH_REMATCH[1] + 1)).0.0" ;;
    *) new=$want ;;
  esac
  [[ $new =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "'$new' is not MAJOR.MINOR.PATCH"
  (($(vercmp "$new" "$cur") > 0)) || die "$new is not newer than $cur"
  tag=v$new

  # every file first, then the changes: nothing is half done
  git -C "$d" symbolic-ref -q HEAD >/dev/null || die "$d is not on a branch"
  git -C "$d" rev-parse -q --verify "refs/tags/$tag" >/dev/null && die "$d already has the tag $tag"
  [[ -z $(git -C "$d" status --porcelain -- VERSION) ]] || die "$d/VERSION has changes that are not committed"
  local osr=profile/airootfs/etc/os-release
  if [[ $project == system ]]; then
    [[ -z $(git -C "$root" status --porcelain -- "$osr") ]] || die "$osr has changes that are not committed"
  fi

  local files=(VERSION) show=${new%.0}   # 1.1.0 is shown as 1.1, 1.1.1 as it is
  echo "$new" > "$d/VERSION"
  if [[ $project == system ]]; then
    sed -i -e "s/^VERSION=.*/VERSION=\"$show\"/" -e "s/^VERSION_ID=.*/VERSION_ID=$new/" "$root/$osr"
    files+=("$osr")
  fi
  # a recipe for a released tarball (Sarina's packaging/arch, for the AUR) names the version itself
  local pb=packaging/arch/PKGBUILD
  if [[ -f $d/$pb ]] && ! grep -q '_version' "$d/$pb" && grep -q '^pkgver=' "$d/$pb"; then
    sed -i -e "s/^pkgver=.*/pkgver=$new/" -e "s/^pkgrel=.*/pkgrel=1/" "$d/$pb"
    files+=("$pb")
  fi
  local name
  name=$(basename "$d")
  git -C "$d" commit -q -m "Release $new" -m "$name $cur -> $new (docs/VERSIONING.md in Labyrinth_OS)." -- "${files[@]}"
  git -C "$d" tag -a "$tag" -m "$name $new"
  echo "==> $name: $cur -> $new, committed and tagged $tag"
  echo "    push: git -C $d push origin HEAD $tag"
}

if (($# == 0)); then list
elif [[ $1 == changes && $# -le 2 ]]; then changes "${2:-}"
elif (($# == 2)); then release "$1" "$2"
else sed -n '2,18p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 2
fi
