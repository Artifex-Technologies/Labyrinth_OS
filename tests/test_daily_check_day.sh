#!/usr/bin/env bash
# The day of the daily update check (packages/daily-check/github/day.sh) with a check, an image and a qemu-img that are made up: which
# checks are made in which order, whose result is the day's, what goes into the cache, and what somebody has to look at.
set -euo pipefail
day=$(realpath "$(dirname "$0")/../packages/daily-check/github/day.sh")
top=$(mktemp -d)
trap 'rm -rf -- "${top:?}"' EXIT
mkdir "$top/bin"
# a disk is whole unless "torn" is written in it
printf '#!/bin/sh\n! grep -q torn "$3"\n' >"$top/bin/qemu-img"
cat >"$top/bin/check" <<'EOF'
#!/usr/bin/env bash
# read FILE, or run as the program does it. The answers are in $ANSWERS: "day=failed window" (not named: passed)
set -euo pipefail
if [ "$1" = read ]; then exec grep -q '"result"' "$2"; fi
echo "$*" >>"$SEEN"
shift
from=kept
while [ $# -gt 0 ]; do
  case $1 in
    --anew) from=new-image; shift ;;
    --work | --base | --kept | --out | --image | --last | --extra) declare "${1#--}=$2"; shift 2 ;;
    *) exit 1 ;;
  esac
done
mkdir -p "$work/pictures" "$kept"
echo text >"$work/console-1.log"
name=${out%.json}
answer=$(sed -n "s/^$name=//p" "$ANSWERS")
read -r result step <<<"${answer:-passed}"
jq -n --arg r "$result" --arg s "${step:-}" --arg f "$from" \
  '{result: $r, from: $f, packages: {a: "1-1"}, new: ["a"]} + if $s == "" then {} else {step: $s} end' >"$out"
[ "$result" = passed ] && [ -z "${extra:-}" ] || exit 0
if [ "$from" = new-image ]; then
  [ -s "$image" ]
  [ ! -e "$FULL" ] || exit 0
  for f in qcow2 vars; do echo new >"$base/labyrinth.$f"; done
  date +%s >"$base/labyrinth.id"
fi
for f in qcow2 vars; do echo "$name" >"$kept/labyrinth.$f"; done
cp "$base/labyrinth.id" "$kept/labyrinth.id"
EOF
printf '#!/bin/sh\necho image >>"$SEEN"\ncat result.json errors "$GITHUB_OUTPUT" >"$SEEN.then" 2>/dev/null\n[ ! -e "$NO_IMAGE" ] || exit 1\necho iso >"$1"\n' >"$top/bin/image"
chmod +x "$top"/bin/*

bad=0
is() { # WHAT IS SHOULD-BE
  if [ "$2" = "$3" ]; then echo "ok    $1"; else printf 'FAIL  %s\n      is        %s\n      should be %s\n' "$1" "$2" "$3"; bad=1; fi
}
disks() { # AGE-IN-DAYS: a base this old and a layer on it
  rm -rf "$top/d"
  mkdir -p "$top/d/base" "$top/d/kept"
  local id=$(($(date +%s) - $1 * 86400)) d
  for d in base kept; do
    echo "$id" >"$top/d/$d/labyrinth.id"
    echo disk | tee "$top/d/$d/labyrinth.qcow2" >"$top/d/$d/labyrinth.vars"
  done
}
none() { rm -rf "$top/d"; mkdir "$top/d"; }
# run "ANSWERS" [VARIABLE=...]: the day; `made` are the checks and the image in their order, `kept` the names of what is to be kept
run() {
  tr ',' '\n' <<<"$1" >"$top/answers"
  shift
  : >"$top/seen"
  : >"$top/output"
  : >"$top/summary"
  env PATH="$top/bin:$PATH" CHECK=check IMAGE=image SEEN="$top/seen" ANSWERS="$top/answers" NO_IMAGE="$top/no-image" FULL="$top/full" \
    GITHUB_OUTPUT="$top/output" GITHUB_STEP_SUMMARY="$top/summary" "$@" "$day" "$top/d" >"$top/said" 2>&1 || { cat "$top/said"; exit 1; }
  made=$(sed -E 's/.*--out ([a-z]+)\.json.*/\1/' "$top/seen" | xargs)
  # (as GitHub reads it: the last word counts, and an empty one is none)
  kept=$(for w in base layer; do [ -z "$(sed -n "s/^$w=//p" "$top/output" | tail -n 1)" ] || echo $w; done | xargs)
  result=$(jq -r '[.result, .step // empty, .from] | join(" ")' "$top/d/result.json" 2>/dev/null || echo none)
  errors=$(wc -l <"$top/d/errors")
}

none
run ""
is "the first day: an image and an install" "$made, $result, $kept, $errors" "image new, passed new-image, base layer, 0"
is "the image is gone afterwards" "$(ls "$top"/d/*.iso 2>/dev/null)" ""
disks 2
run ""
is "a usual day" "$made, $result, $kept, $errors" "day, passed kept, layer, 0"
grep -q -- "--last" "$top/seen" && is "the first check has no last one" x y
run ""
is "the next one hears of the last that passed" "$(grep -o -- '--last [^ ]*' "$top/seen")" "--last kept/last.json"
run "day=failed window"
is "updates that are bad" "$made, $result, $kept, $errors" "day, failed window kept, , 1"
is "keep the last good result" "$(jq -r .result "$top/d/kept/last.json")" passed
run "day=not-checked download"
is "a day of which nothing is known" "$made, $result, $kept, $errors" "day, not-checked download kept, , 0"

disks 7
run ""
is "after a week: all updates at once, and a new base" "$made, $result, $kept, $errors" "day week image new, passed kept, base layer, 0"
is "the week is tried on the base alone" "$(grep -c -- '--kept week' "$top/seen")" 1
disks 7
run "day=failed window"
is "a bad day after a week: no new base with the bad update in it" "$made, $result, $kept, $errors" "day, failed window kept, , 1"
for how in unsteady download; do
  disks 7
  run "day=not-checked $how"
  is "nor on a day of which nothing is known ($how)" "$made, $result, $kept, $errors" "day, not-checked $how kept, , 0"
  disks 10
  run "day=not-checked $how"
  is "after days of that somebody has to look ($how)" "$made, $result, $kept, $errors" "day, not-checked $how kept, , 1"
done
disks 7
run "day=failed window" NEW_BASE=true
is "but when it is asked for" "$made, $result, $kept, $errors" "day image new, failed window kept, base layer, 1"
disks 7
run "week=failed restart"
is "the day's result, the error and the layer are there before the long part" "$(grep -c '"passed"\|failed at restart\|^layer=.' "$top/seen.then")" 3
is "a bad week is told, and is not the day's result" "$made, $result, $kept, $errors" "day week image new, passed kept, base layer, 1"
disks 7
run "new=failed desktop"
is "a new install that fails: the old base goes on" "$made, $result, $kept, $errors" "day week image new, passed kept, layer, 1"
disks 7
: >"$top/no-image"
run ""
is "an image that is not built: the old base goes on" "$made, $result, $kept, $errors" "day week image, passed kept, layer, 1"
rm "$top/no-image"
disks 7
: >"$top/full"
run ""
is "no room for the new base: the old one goes on" "$made, $result, $kept, $(cat "$top/d/base/labyrinth.qcow2")" "day week image new, passed kept, layer, disk"
is "with the day's own result" "$(jq -r .from "$top/d/kept/last.json")" kept
rm "$top/full"
disks 1
run "" NEW_BASE=true
is "a new base that was asked for" "$made, $result, $kept" "day week image new, passed kept, base layer"

# what the cache gives back, or does not
for what in "no base" "a torn base" "a base without its id"; do
  disks 2
  case $what in
    "no base") rm -r "$top/d/base" ;;
    "a torn base") echo torn >"$top/d/base/labyrinth.qcow2" ;;
    *) rm "$top/d/base/labyrinth.id" ;;
  esac
  run ""
  is "$what: a new one" "$made, $result, $kept, $errors" "image new, passed new-image, base layer, 0"
done
for what in "no layer" "a torn layer" "a layer on another base"; do
  disks 2
  case $what in
    "no layer") rm -r "$top/d/kept" ;;
    "a torn layer") echo torn >"$top/d/kept/labyrinth.qcow2" ;;
    *) echo 5 >"$top/d/kept/labyrinth.id" ;;
  esac
  run ""
  is "$what: the base alone" "$made, $result, $kept, $errors, $(grep -c "the base alone" "$top/summary")" "day, passed kept, layer, 0, 1"
done
disks 5
rm -r "$top/d/kept"
run "day=failed services"
is "the base alone fails: not the day's updates, and a new base" "$made, $result, $kept, $errors" "day image new, passed new-image, base layer, 1"
is "nor does it say so" "$(cat "$top/d/errors")" "All updates since the install, at once, failed at services, twice."
disks 7
rm -r "$top/d/kept"
run ""
is "a week old, and no layer: once is enough" "$made, $result, $kept, $errors" "day image new, passed kept, base layer, 0"
disks 2
run "day=not-checked install"
is "a disk that no longer starts: a new one, no bad update" "$made, $result, $kept, $errors" "day image new, passed new-image, base layer, 0"
disks 2
run "day=not-checked install,new=not-checked install"
is "nor does today's image" "$made, $result, $kept, $errors" "day image new, not-checked install new-image, , 1"
grep -q "says nothing about the day's updates" "$top/d/errors" || is "it is said so" no yes
disks 7
run "day=not-checked computer"
is "a computer that cannot do it does nothing more" "$made, $result, $kept, $errors" "day, not-checked computer kept, , 0"

disks 7
run "day=failed login-screen" EXTRA=broken.sh
is "trying the check itself: nothing else, and nothing is kept" "$made, $result, $kept" "day, failed login-screen kept, "
none
run "" EXTRA=broken.sh
is "without a base there is nothing to try it on" "$made, $result, $kept, $errors" ", none, , 0"
exit $bad
