#!/usr/bin/env bash
# limine-oneshot.sh snapshot|control N: the next start takes that Limine entry once. Limine reports its entries through the Boot
# Loader Interface (each name with other characters as -, the levels joined with .), and bootctl set-oneshot takes one of those
# ids. Runs in the installed system's root shell; the entry must have been in the menu of the start that is running.
#   snapshot N  the first kernel entry of snapshot N in limine-snapper-sync's Snapshots menu
#   control N   the top-level bt-control entry that control-entry.sh wrote
set -euo pipefail
what=${1:?snapshot|control} n=${2:?snapshot number}
ids=$(bootctl list --no-pager 2>/dev/null | sed -n 's/^ *id: //p')
case $what in
  control) id=$(grep -m1 -x 'bt-control' <<<"$ids" || true) ;;
  snapshot) id=$(grep -m1 -E "\.Snapshots\.$n-" <<<"$ids" || true) ;;
  *) echo "limine-oneshot.sh: snapshot or control" >&2; exit 1 ;;
esac
[[ -n $id ]] || { echo "limine-oneshot.sh: Limine reported no entry for $what $n" >&2; exit 1; }
bootctl set-oneshot "$id"
echo "one-shot: $id"
