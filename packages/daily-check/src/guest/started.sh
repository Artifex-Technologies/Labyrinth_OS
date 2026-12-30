# Waits until the start is over and the login screen's own session is there. Then: which version of the system runs, and on
# which kernel (when the usual one does not start, the boot menu can go on with another by itself).
for _ in $(seq 180); do
  case $(systemctl is-system-running) in starting | initializing) ;; *) loginctl list-sessions --no-legend | grep -qw greeter && break ;; esac
  sleep 1
done
loginctl list-sessions --no-legend | grep -w greeter || { echo "no login screen"; exit 1; }
case $(findmnt -no OPTIONS /) in *.snapshots* | *lowerdir*) echo "an older version runs" ;; *) echo "the system itself runs" ;; esac
if pacman -Qlq linux-cachyos | grep -qxF "/usr/lib/modules/$(uname -r)/"; then echo "on its usual kernel"; else echo "on the kernel $(uname -r)"; fi
