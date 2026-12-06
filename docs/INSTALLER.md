# Installing: what Labyrinth sets

Labyrinth OS installs with Yggdrasil's installer: the window (`yggdrasil-installer`) asks, and its install program
(`yggdrasil-install-system`) copies the live image onto the disk as root. Every page, with its picture, is in Yggdrasil's
[installer walkthrough](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md#walkthrough); how to
write the stick and start it is in [FIRST_BOOT.md](FIRST_BOOT.md). This page is what Labyrinth adds.

## Labyrinth's settings for the installer

`/usr/share/yggdrasil/integrations/labyrinth-installer.conf`, on the live medium only:

| Key | What Labyrinth gives it |
| --- | --- |
| `cleanup` | `labyrinth-install-cleanup`, run inside the new system first (below) |
| `finish` | `labyrinth-install-bootfinish`, the last checks (below) |
| `kernel_options` | `quiet splash nvidia_drm.modeset=1 nvidia_drm.fbdev=1 lsm=landlock,lockdown,yama,integrity,apparmor,bpf`: the boot screen, what NVIDIA's Wayland support needs, and AppArmor on ([HARDENING.md](HARDENING.md)) |
| `groups` | the new account's groups, `kvm` among them, so virtual machines work |
| `reserved_logins` | `heimdall` and `sarina`, which cannot be chosen as account names |
| `browsers` | `installer-browsers.json`: the Browsers page |
| `extras`, `components`, `first_login` | `installer-extras.json`, `components.json` and the list `labyrinth-first-components` installs at the first sign-in: the Optional software page ([COMPONENTS.md](COMPONENTS.md)) |
| `base_packages` | `/usr/share/labyrinth/packages.base`: an optional part that is not chosen never takes one of these away |
| `prefetch` | yes: once online, what the install will download is fetched while the person chooses |
| `check_medium` | yes: the medium's system image is checked against its checksum before the disk is erased |
| `boot_files_from_medium` | `memtest86+-efi`: its `.efi` files are copied from the medium, so GRUB has a memory tester entry from the first start |

## The two steps inside the new system

**`labyrinth-install-cleanup`** removes what only the live medium needs (its passwordless account, autologin, sudo and polkit
rules; the units, helper and packages of the boot entry with speech; archiso's start-up image hooks; the AppArmor profiles
compiled for the stick's kernel), seeds `/etc/skel`, puts the kernels back in `/boot` with a stock start-up image preset for
each, adds the resume and snapshot-overlay hooks, and runs `labyrinth-hardware-setup`, which keeps only the drivers this
computer needs ([ARCHITECTURE.md](ARCHITECTURE.md#2-graphics)). The installer then builds the start-up images once.

**`labyrinth-install-bootfinish`** checks that the boot menu is usable (the one fatal check), then enables the services, sets
the firewall (incoming blocked, outgoing allowed), zram, the boot menu's settings (2 seconds, other systems found by
os-prober), hibernation, snapshots, and writes one `grub.cfg` with Labyrinth's theme. Each step after the first may fail with
a warning only.

## The installed system

| | |
| --- | --- |
| Firmware | UEFI only |
| File system | Btrfs, `compress=zstd:1,noatime`, subvolumes `@`, `@home`, `@cache` (`/var/cache`) and `@log` (`/var/log`), so a snapshot of the system leaves caches and logs out |
| Encryption | LUKS2 on the system partition, on by default ([Yggdrasil's INSTALLER.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md), "The encrypted disk's key slots") |
| Swap | zram (`min(ram / 2, 16 GiB)`, zstd), plus a swap file the size of the memory on its own `/swap` subvolume for hibernation, with `resume=` and `resume_offset=` on the kernel line; a third of the free space at most, else no hibernation |
| Boot loader | GRUB with grub-btrfs: it reads Btrfs, so the kernels live inside the snapshotted root and a rollback never leaves kernel and modules out of step |
| Snapshots | snapper on `@`: hourly, and before and after every update (snap-pac, snapper's pacman hook); listed in the boot menu by grub-btrfs ([RESCUE.md](RESCUE.md)); `labyrinth-rollback last-update` goes back to the one before the last update |
| Kernels | `linux-cachyos` and `linux-cachyos-lts`, each with its preset, image and boot entry |
| Root account | locked; the account made in the installer is in `wheel` and uses sudo |

### The start-up image

Two mkinitcpio hooks keep it small; neither runs on the live medium.

- **`labyrinth-gpu-firmware`** (added by `/etc/mkinitcpio.conf.d/labyrinth-gpu-firmware.conf`): only the NVIDIA open
  driver's firmware for the card's generation. It puts an empty file in the image in place of each other generation's GSP and
  microcode file, since mkinitcpio adds a module's firmware after the hooks and skips a file the image has. Both generations
  stay with no NVIDIA card, with cards of both kinds, or with a card older than Turing. `tests/test_gpu_firmware_hook.sh`.
- **`labyrinth-kms`** (in `kms`'s place, by `/etc/mkinitcpio.conf.d/zz-labyrinth-kms.conf`): adds what `kms` adds, without
  the modules blacklisted in modprobe.d; wherever nvidia-utils blacklists nouveau, nouveau and its firmware stay out. A
  blacklisted module never loads for a device, so nothing that starts changes. `tests/test_kms_hook.sh`.

On one computer with a Turing card, the start-up image GRUB reads at every start was 58 MB with both hooks, against 223 MB
without them.

## How it is tested

- `tests/test_install_system.py`: Labyrinth's installer settings, lists and image files; with
  `LABYRINTH_INSTALL_PROGRAM_TEST=1` it runs Yggdrasil's install program's own tests on Labyrinth's files (CI does, from a
  pinned Yggdrasil commit).
- `tests/test_install_cleanup.sh` on the built `labyrinth-install-cleanup`, against a made-up target root.
- `cargo test` in `packages/tools` (the clean-up, the last checks and the hardware setup on made-up systems).
- An unattended install in a virtual machine: `scripts/vm/run-iso.sh` with a plan (Yggdrasil's INSTALLER.md, "An unattended
  install in a virtual machine").

## Secure Boot

Labyrinth does not set up Secure Boot: turn it off in the firmware before installing.

- **NVIDIA modules.** With Secure Boot the kernel enforces module signing; the prebuilt `-nvidia-open` modules, and anything
  built by DKMS, would have to be signed with a key the firmware trusts, or the graphics driver does not load.
- **GRUB.** GRUB under Secure Boot needs shim or a self-signed GRUB with its modules built in, and the kernel is then not
  verified by GRUB. The clean route (sbctl signing one unified kernel image) needs another boot loader and gives up the
  snapshot entries.
- **Games.** Linux anti-cheat (EAC and BattlEye through Proton) does not check Secure Boot.

`sbctl` is on the ISO for anyone who sets it up by hand.

## Known limitations

- No Secure Boot (above). The fingerprint reader can only be used with Secure Boot on ([COMPONENTS.md](COMPONENTS.md)), so
  on a system as Labyrinth installs it, it cannot.
