# What the updates will bring, "name version" on each line. When they do not fit together, only -Qu can still say it.
list=$(LC_ALL=C pacman -Su --print-format '%n %v' --noconfirm 2>/dev/null) || list=$(LC_ALL=C pacman -Qu | awk '$3 == "->" { print $1, $4 }')
echo "$list" | grep -E '^[^ :]+ [^ ]+$' || true
