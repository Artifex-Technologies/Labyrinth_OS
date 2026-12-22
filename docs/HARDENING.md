# Hardening defaults

What Labyrinth OS sets on every system to close known kinds of holes, at no cost you would notice. Heimdall's hardening check
reports a system where one of them is undone.

## Kernel settings

`/etc/sysctl.d/60-labyrinth-hardening.conf`:

| Setting | What it does |
| --- | --- |
| `dev.tty.ldisc_autoload = 0` | old serial-line modules are not loaded on any user's request (a recurring route to root) |
| `kernel.kptr_restrict = 1` | kernel addresses are hidden from programs without the syslog right |
| `fs.protected_fifos = 2`, `fs.protected_regular = 2` | programs cannot be tricked into writing to a planted pipe or file in shared folders such as `/tmp` |
| `net.core.bpf_jit_harden = 2` | the BPF compiler's output is hardened against smuggled code (where the kernel has the setting) |
| `net.ipv4.conf.*.send_redirects = 0` | the computer is not a router and never tells others to send their traffic another way |
| `kernel.kexec_load_disabled = 1` | no loading another kernel into the running one; even root needs a restart, which the boot checks and Heimdall see |

User namespaces stay allowed (Steam, Flatpak, browsers' sandboxes and Limbo need them), and so does nested virtualisation.

## Kernel parts that cannot be loaded

`/etc/modprobe.d/60-labyrinth-unused.conf` makes these modules fail to load, so nothing can pull them in on demand: the
kernel's SMB server (`ksmbd`), RDMA and NVMe over fabrics (`ib_core`, `rdma_cm`, `rdma_rxe`, `siw`, `nvme_rdma`, `nvmet`,
`nvmet_tcp`, `nvmet_rdma`), the VMware-only graphics driver (`vmwgfx`), rarely used network protocols (`dccp`, `sctp`, `tipc`,
`rds`), `n_hdlc`, and the old file systems `cramfs`, `freevxfs` and `jffs2`. The normal SMB client (`cifs`, for network shares
in Minos) stays available.

## Virtual machines for the kvm group only

`/dev/kvm` belongs to the `kvm` group with mode 0660 (`/etc/udev/rules.d/65-labyrinth-kvm.rules`, and
`/etc/tmpfiles.d/65-labyrinth-kvm.conf` at every start, since systemd's own rule makes it 0666). A bug in the kernel's virtual
machine code is then not a way to root for any program that runs. The installer puts every user in the group, so their virtual
machines keep working.

## The boot menu

systemd-boot's `loader.conf` says `editor no`: nobody at the keyboard can change a start's kernel command line from the menu
(`init=/bin/sh` would be a root shell without a password). Under Secure Boot the command line is inside each signed unified
kernel image, and the image's stub ignores options a menu entry passes. An older version from the menu starts with its root
read-only under a layer in memory, and `/boot` and `/efi` mounted read-only (`labyrinth-boot-generator`), so it cannot change
the system's boot files ([RESCUE.md](RESCUE.md)).

## The firewall

The installer's last step (`labyrinth-install-bootfinish`) sets ufw to block incoming connections and allow outgoing ones, and
switches it on. Settings > Firewall shows it.

## AppArmor

CachyOS's kernel has AppArmor built in but leaves it out of its list of security modules. The kernel word
`lsm=landlock,lockdown,yama,integrity,apparmor,bpf`, on every Linux entry of the USB stick's boot menu and on the installed
system's command line (`kernel_options` in `labyrinth-installer.conf`, which the installer writes into `/etc/kernel/cmdline`),
switches it on, and `apparmor.service` loads the profiles in `/etc/apparmor.d` at every start. `aa-enabled` says `Yes`.

- **Which profiles:** the ones the `apparmor` package brings (most only let an app create user namespaces). Each of them that
  would enforce (65 files, among them ping, the Avahi daemon and `unix-chkpwd`, the password check of the lock and login
  screens) is loaded in complain mode instead: it logs what it would refuse and refuses nothing. A link named like the
  profile's file in `/etc/apparmor.d/force-complain` does that (`apparmor_parser` looks there for each file it loads).
  `journalctl -k -g 'apparmor="ALLOWED"'` shows what a profile in complain mode would have refused.
- **Checking it:** `labyrinth-selfcheck` says how many profiles are loaded in enforce and in complain mode, and warns about a
  profile in enforce mode that is not on its list of enforcing profiles (empty). On a system whose command line lacks the
  word (one installed before the installer put it there), it says AppArmor is off, and `run0 labyrinth-selfcheck
  --fix-apparmor` adds it and says to restart. On systemd-boot the word goes into a file of its own,
  `/etc/cmdline.d/labyrinth-apparmor.conf` (`/etc/kernel/cmdline` is the installer's alone), `mkinitcpio -P` builds the
  images again with it (signed by mkinitcpio's sbctl hook when the Secure Boot keys are there), and it checks that each image
  carries the system's whole line. On GRUB (a system installed before systemd-boot) it goes at the end of
  `GRUB_CMDLINE_LINUX_DEFAULT`, leaving the rest of the file as it is, and GRUB's menu is written again. It changes nothing
  when the line already names another `lsm=` list or `apparmor=0`.
- **Starting once without it:** on systemd-boot the menu has no editor (above), so a single start cannot leave the word out;
  every profile is in complain mode, so none refuses anything a start needs, and the stick's rescue shell
  ([RESCUE.md](RESCUE.md)) reaches a system that does not start. On GRUB press `e` on the entry in GRUB's menu, delete the
  word from the line that starts with `linux`, and press Ctrl+X. In the stick's own menu, `e` opens an entry's line and Enter
  starts it.
- **Compiled profiles:** the stick's profiles are compiled when the ISO is built, for the kernel on it, when the computer that
  builds it runs that kernel with AppArmor on (`scripts/image-apparmor-cache.sh`; `apparmor_parser` uses them only while the
  running kernel's AppArmor features are the same, and compiles otherwise). The ones in complain mode by a link are compiled at
  each start, since the parser never keeps those. An installed system compiles its profiles at each start, as Arch does
  (`labyrinth-install-cleanup` removes the stick's compiled ones).

## How it is tested

- `tests/test_apparmor.sh`: the kernel word on every Linux entry of the stick and in the installer's settings, the package and
  its service on the image, and nothing that restricts user namespaces.
- `tests/test_apparmor_profiles.py`: reads the package's profiles and fails when one that enforces has no link in
  `force-complain`.
- `tests/test_image_apparmor_cache.sh`: the ISO build's compiled profiles.

## Known limitations

- Nothing of Labyrinth's own is confined by an AppArmor profile; the profiles loaded are the package's, in complain mode where
  they would enforce.
- Secure Boot is set up only where the computer allows it: setup mode, no other system's boot loader on the EFI partition (Windows' `Microsoft` folder is fine; a PC maker's folder such as `EFI/HP`, `EFI/Dell` or `EFI/Lenovo` counts as another system, and the install log names the folder that stopped it) ([INSTALLER.md](INSTALLER.md#secure-boot)). It is set up on encrypted and unencrypted installs alike. It checks what the firmware starts (systemd-boot, the unified kernel images with their start-up images and command lines, memtest), not the files the system reads after that: on an unencrypted disk, anyone who holds the disk can change the system's own files and read the signing keys in `/var/lib/sbctl/keys`. The kernel is not locked down under it, and module signing is not enforced.
