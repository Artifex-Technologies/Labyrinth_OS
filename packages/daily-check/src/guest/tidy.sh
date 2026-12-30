# Before the disk is kept for tomorrow: what only takes room goes.
# (pacman -Scc takes "no" for an answer with --noconfirm)
find /var/cache/pacman/pkg -mindepth 1 -delete
# (daily-check-pre stays: the start of the older version needs it, and the next update writes it anew)
rm -f /var/log/daily-check-update /run/daily-check-download
journalctl --rotate --vacuum-size=20M >/dev/null 2>&1
rm -rf /home/test/.cache/* 2>/dev/null
fstrim -a
exit 0
