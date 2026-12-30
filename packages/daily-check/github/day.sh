#!/usr/bin/env bash
# One day of .github/workflows/daily-check.yml, without what only GitHub has: its cache, and Docker (image.sh).
#
#   day.sh DIR        DIR/base and DIR/kept are what the cache gave back, or are not there
#
#   1. Yesterday's disk takes the day's updates. That is the day's result.
#   2. Once a week, and whenever there is nothing to go on from, a new base: today's image is built, installed and checked. The base
#      that is there takes the whole week's updates at once first, as a computer does that is seldom updated. A new base waits for a
#      day whose updates pass: a bad update that is part of the new install would never be tried as an update again.
#
# It ends with 0 unless something is wrong with this script. What it found is in DIR/result.json (day.json, week.json and new.json are
# the single checks; there is no result.json when none of them speaks for the day), what is to be shown as an error, a line each, in
# DIR/errors, and in $GITHUB_OUTPUT what goes into the cache. Each is written as soon as it is known: the second part takes long, and
# the day's result is not lost when it is cut off.
# In the environment: CHECK (labyrinth-daily-check), IMAGE (a program that is given a file name and builds an image there),
# NEW_BASE=true (a new base although the one there is young), EXTRA (a script for the VM, to try the check: nothing is kept then).
set -euo pipefail
dir=$(realpath "$1") check=${CHECK:-labyrinth-daily-check}
cd "$dir"
mkdir -p base kept
rm -f ./*.json errors
: >errors
summary=${GITHUB_STEP_SUMMARY:-/dev/null} output=${GITHUB_OUTPUT:-/dev/null}
say() { echo "- $*" | tee -a "$summary"; }
fails() { say "**$***"; echo "$*" >>errors; }
# "passed", "failed login-screen", "not-checked computer"; "none" when there was no check
of() { if [ -e "$1.json" ]; then jq -r '[.result, .step // empty] | join(" ")' "$1.json"; else echo none; fi; }
# the size of a file in MB
size() { echo "$(($(stat -c %s "$1") / 1000000)) MB"; }

# check_it NAME KEPT [arguments]: one check, its result in NAME.json, its pictures and console files in shown/NAME
check_it() {
  local name=$1 kept=$2 last from=$SECONDS
  shift 2
  for last in kept/last.json base/last.json; do
    # (one that cannot be read, from an older program perhaps, is as good as none)
    if [ -e "$last" ] && "$check" read "$last" >/dev/null; then set -- "$@" --last "$last"; break; fi
  done
  echo "::group::$name"
  "$check" run --work work --base base --kept "$kept" --out "$name.json" "$@"
  echo "::endgroup::"
  mkdir -p "shown/$name"
  mv work/pictures work/console-*.log "shown/$name" 2>/dev/null || true
  rm -rf work
  took="$(((SECONDS - from + 30) / 60)) minutes"
}

# A disk that the cache gave back in pieces is none.
whole() { [ -s "$1/labyrinth.id" ] && [ -s "$1/labyrinth.vars" ] && qemu-img check -q "$1/labyrinth.qcow2" >/dev/null 2>&1; }
gone() { rm -f "$1/labyrinth.qcow2" "$1/labyrinth.vars" "$1/labyrinth.id"; }
if ! whole base; then gone base; fi
if ! whole kept || ! cmp -s base/labyrinth.id kept/labyrinth.id; then gone kept; fi

# keeps_layer NAME: the layer of that check goes into the cache, with its result
keeps_layer() {
  if cmp -s base/labyrinth.id kept/labyrinth.id; then
    cp "$1.json" kept/last.json
    echo "layer=$(cat kept/labyrinth.id)" >>"$output"
    say "The layer: $(size kept/labyrinth.qcow2)"
  else
    # (takes back what was said of the old one)
    echo "layer=" >>"$output"
  fi
}
base_id() { cat base/labyrinth.id 2>/dev/null || echo none; }

age=none alone=''
if [ -e base/labyrinth.id ]; then
  age=$((($(date +%s) - $(base_id)) / 3600))
  what="yesterday's disk"
  [ -e kept/labyrinth.id ] || alone=yes what="the base alone"
  extra=()
  if [ -n "${EXTRA:-}" ]; then extra=(--extra "$EXTRA") what="$what, with a package that is broken on purpose"; fi
  check_it day kept "${extra[@]}"
  say "The day's updates on $what, from an install $((age / 24)) days old: **$(of day)** ($took)"
  # (the cache did not give the layer back: that was a jump over all days since the install, and does not speak for the day's updates)
  if [ -n "$alone" ] && [ -z "${EXTRA:-}" ] && [[ $(of day) == "failed "* ]]; then mv day.json week.json; fi
fi

week_failed() { fails "All updates since the install, at once, failed at $(jq -r .step week.json), twice."; }
day=$(of day)
[ ! -e day.json ] || cp day.json result.json
case $day in "failed "*) fails "The day's updates failed at $(jq -r .step day.json), twice." ;; esac
[ ! -e week.json ] || week_failed
if [ "$day" = passed ] && [ -z "${EXTRA:-}" ]; then keeps_layer day; fi

new=''
if [ -n "${EXTRA:-}" ]; then
  [ "$age" != none ] || say "There is no base to try it on."
elif [ "$day" = "not-checked computer" ]; then
  : # nothing else would run here either
elif [ "$age" = none ]; then
  new="there is none"
elif [ "$day" = "not-checked install" ]; then
  # (a disk that twice did not start, or not as it should, is not the updates' fault, and will not do better tomorrow)
  new="the one there is not in order any more"
elif [ -e week.json ]; then
  new="yesterday's disk is not there, and the one there does not take all updates at once"
elif [ "${NEW_BASE:-}" = true ]; then
  new="it was asked for"
# (a week less some hours: GitHub does not start a workflow on the minute)
elif [ "$age" -ge 156 ]; then
  if [ "$day" = passed ]; then
    new="the one there is a week old"
  else
    say "The base is a week old. A new one waits until the day's updates pass"
    # (three days more, and nothing is known on any of them: that does not go away by itself)
    [ "$age" -lt 228 ] || [[ $day == "failed "* ]] || fails "The day's updates could not be checked again: $day. The base has been waiting for days."
  fi
fi

if [ -n "$new" ]; then
  # (not when it would only say the same again)
  if [ -z "$alone" ] && [ "$day" = passed ]; then
    check_it week week
    say "The same install with all updates since it was made, at once: **$(of week)** ($took)"
    rm -rf week
    case $(of week) in "failed "*) week_failed ;; esac
  fi
  say "A new base, because $new"
  from=$SECONDS was=$(base_id)
  if "$IMAGE" "$dir/labyrinth.iso"; then
    say "Today's image, built from main and the published packages: $(size labyrinth.iso) in $(((SECONDS - from + 30) / 60)) minutes"
    check_it new kept --anew --image labyrinth.iso
    rm -f labyrinth.iso
    say "Installed anew from it, with what was newer than the image: **$(of new)** ($took)"
    # The day's result is that of the disk that is updated every day. Only when there was none to go on from it is the new install's.
    case $day in none | "not-checked install") cp new.json result.json ;; esac
    case $(of new) in
      "failed "*) fails "The new install failed at $(jq -r .step new.json), twice." ;;
      "not-checked install") fails "Today's image does not install, or what it installs does not start. That says nothing about the day's updates." ;;
    esac
    # (when there was no room for it, the old base and its layer are still there)
    if [ "$(base_id)" != "$was" ]; then
      cp new.json base/last.json
      echo "base=$(base_id)" >>"$output"
      say "The new base: $(size base/labyrinth.qcow2)"
      keeps_layer new
    fi
  else
    fails "Today's image could not be built. That says nothing about the day's updates."
  fi
fi

if [ -e result.json ]; then
  say "The result: $(jq -r '"\(.result) \(.step // "") (\(.from)), \(.packages | length) packages, \(.new | length) of them new"' result.json)"
fi
