# Architecture

## 1. Base: CachyOS, not Arch plus patches

- **Repositories:** CachyOS's `cachyos-v3`, `cachyos-core-v3` and `cachyos-extra-v3` first, then `cachyos`, Arch's `core`,
  `extra` and `multilib`, and Labyrinth's own `[labyrinth]` last (`profile/pacman.conf` for the ISO's build,
  `profile/airootfs/etc/pacman.conf` for the installed system). The `-v3` repositories need an x86-64-v3 processor (AVX2).
- **Kernels:** `linux-cachyos` by default and `linux-cachyos-lts` always installed as the bootable fallback, each with
  NVIDIA's open modules prebuilt for it (`-nvidia-open`), so no module is rebuilt at a kernel update. I do not build a kernel
  of my own: CachyOS tracks and patches Linux. An update deletes the modules of the version it replaces while that kernel
  still runs, and from then on no driver could load that is not loaded yet: a USB stick with another file system, a phone, a
  printer or a VPN would wait for the restart. `labyrinth-kernel-modules` keeps them until then, as hard links that take no
  room of their own. With systemd-boot it also keeps those of a kernel that an image on `/boot` still has, since an update that
  is cut short starts with that one again. Once nothing starts with that kernel any more they go (its pacman hooks and units:
  [packages/tools](../packages/tools/README.md)).
  Arch's kernel-modules-hook, which copies the whole folder instead, can stay beside it: what it puts back of a kernel that an
  image on `/boot` still has is kept as well, and its cleanup at a start waits as long as something is. But it is better
  removed. With it pacman refuses to install the running version again before the restart, which is the way back from a bad
  update.
- **Labyrinth's own packages** come from the signed `[labyrinth]` repository (`SigLevel = Required`): the desktop, Labyrinth's
  tools, the Artifex apps and a few fonts ([PACKAGE_REPO.md](PACKAGE_REPO.md)). A package of the same name in Arch's or
  CachyOS's repositories always wins, except `coreutils` and `sudo`, which `[labyrinth]` swaps for their packaged Rust
  versions ([RUST_BASE.md](RUST_BASE.md)).
- **Build:** an archiso profile (`profile/`). `profile/packages.base` is the base system; `scripts/gen-packages.py` adds the
  chosen components from `components.json` and writes `profile/packages.x86_64`. `labyrinth-publish-repo build` builds the
  local repository, then `scripts/build.sh` (as root) runs mkarchiso. `profile/joined.txt` lists what joined the base system
  since the tag `v1.0.0`, so that systems installed before get it with their updates ([PACKAGE_REPO.md](PACKAGE_REPO.md)).
- **Installer:** Yggdrasil's installer window and its install program, which copies the live image onto the disk;
  `labyrinth-installer.conf` names Labyrinth's clean-up, last checks, kernel options and lists ([INSTALLER.md](INSTALLER.md)).

## 2. Graphics

- The medium carries every driver, so it starts and installs offline on any computer. At the install, and at each start
  where the display chips differ from the last record, `labyrinth-hardware-setup` keeps only what this computer's chips need:
  Mesa always; `vulkan-intel` and `intel-media-driver` for Intel; `vulkan-radeon` for AMD; for NVIDIA the open module for each
  kernel, `nvidia-utils`, `nvidia-settings` and its sleep services; the 32-bit Vulkan driver where Steam is installed; and
  GPU switching (`nvidia-prime`, `switcheroo-control`) with two chips. What another package provides already (`mesa-git`)
  is left alone, and its own 32-bit part is taken for Steam; what cannot be installed beside it is named in
  `/var/log/labyrinth-hardware.log`. Nouveau stays as long as a kernel's module for NVIDIA is in no repository; each start looks
  again, also for a kernel beside others that have theirs while the list of a repository is missing. After a change of the chips
  the start-up images are built again. When that fails, the next start tries once more, and after that `run0 mkinitcpio -P` is
  left to do by hand.
- NVIDIA on Wayland: `nvidia_drm.modeset=1 nvidia_drm.fbdev=1` on the kernel line; video memory is kept across sleep.
- Two mkinitcpio hooks keep the start-up image small: `labyrinth-gpu-firmware` leaves out the firmware of NVIDIA generations
  the computer does not have, and `labyrinth-kms` leaves out modules blacklisted in modprobe.d (nouveau wherever nvidia-utils
  blacklists it). Details in [INSTALLER.md](INSTALLER.md).
- Gaming: Steam, Proton-CachyOS, GameMode and MangoHud come with the `steam` component ([PROTON_GAMES.md](PROTON_GAMES.md)).

## 3. Desktop: Yggdrasil

Yggdrasil, the desktop, is developed in its own repository
([Artifex-Technologies/Yggdrasil](https://github.com/Artifex-Technologies/Yggdrasil)) and runs on its own compositor (on
Smithay). The login screen is Yggdrasil's greeter in greetd: the greeter account runs under its own PAM service
(`/etc/pam.d/greetd-greeter`, no keyring and no password), a sign-in under greetd's (`/etc/pam.d/greetd`), which unlocks the
login keyring with the password. Labyrinth installs the desktop's packages from `[labyrinth]`
and plugs its own parts (Heimdall, Sarina, the installer's steps, the distress password, the report a problem form) in
through integration files in `/usr/share/yggdrasil/integrations` ([YGGDRASIL.md](YGGDRASIL.md)).

## 4. Disk, boot and snapshots

Btrfs with zstd compression and the subvolumes `@`, `@home`, `@cache` and `@log`, so a snapshot of the system leaves logs and
caches out; snapper takes snapshots of `@`, hourly and, through `labyrinth-snapshot`'s pacman hooks, before and after every update. The
system partition is encrypted with LUKS2 by default. Swap is zram, plus a swap file on its own subvolume (`/swap`) for
hibernation.

The boot loader is systemd-boot, with unified kernel images: each kernel, its start-up image and the kernel's command line in
one EFI program. mkinitcpio builds the start-up image, on the system's own disk, and `labyrinth-boot-keeper` makes the unified
image of it, signed when Secure Boot is set up. The images live on `/boot`, outside the encryption: the EFI partition (2 GiB on
a whole disk), or beside Windows a 1 GiB boot partition next to Windows' EFI partition. That is a FAT file system, where a power
cut can take a file that is just being written, so the old image stays until the new one is whole and on the disk. At each start
the keeper compares what lies there with what it has put there, and makes again what is not so
([HARDENING.md](HARDENING.md#a-power-cut-while-boot-is-written-to)). The start-up image opens the encrypted disk with the
password, typed once at its prompt. I chose systemd-boot after trying it in virtual machines against GRUB and Limine: under
Secure Boot the firmware checks each image's file, with the kernel, start-up image and command line inside it, where GRUB
checked the kernel only, and it needs no TPM; the image's stub takes no start-up image, credentials or add-ons from outside it
([HARDENING.md](HARDENING.md#the-start)); the menu has no editor; the start times were within a second of each other. The menu
is hidden (hold the space bar while the computer starts), and shows for 2 seconds after a start that did not reach the login
screen: early in every start the start-up image asks systemd-boot, once, for the menu at the next start, and a start that
reaches the login screen takes that back ([INSTALLER.md](INSTALLER.md#the-start-up-image)).

With the kernels outside the snapshotted root, a snapshot needs its own kernel beside it: started with the newer kernel, its
modules would not match. `labyrinth-boot-keeper` gives the two newest snapshots from before an update an entry each in the
menu, with a unified kernel image per kernel built from the snapshot's own kernel, start-up image and command line, signed
with the system's keys. Such an older version starts read-only, with what it changes in memory only, so trying one changes
nothing in the system (home folders, `/var/log` and `/var/cache` are the real ones). `labyrinth-rollback` makes a snapshot
the system: it makes the boot files of the system that starts next from that system's own kernels while it still has a name of
its own, then the two systems change places, and then the boot files. Its `undo` does the same the other way
([RESCUE.md](RESCUE.md)). Package installs and updates wait for the restart. A snapshot leaves the `/swap`
subvolume out, so a rollback moves it into the system it puts back, as it does the snapshot collection; the swap file keeps
its place on the disk, and so its resume offset. When the swap file was made anew after that snapshot, the offset on the older
command line does not fit any more: `labyrinth-install-bootfinish hibernation` writes it again.

Systems installed before systemd-boot (Labyrinth OS 1.0 and 1.1) keep GRUB with grub-btrfs, their kernels inside the
snapshotted root; the rescue, the rollback and `labyrinth-selfcheck` with `--fix-apparmor` or `--fix-kernel-line` still handle them the GRUB way.

## 5. Artifex apps

| App | Packaging | What it is |
| --- | --- | --- |
| Sarina | `sarina-git` | the optional local AI assistant; its model shares the graphics card with games and leaves it when idle |
| Heimdall | `heimdall-git`, plus `heimdall-private-mic-git` and `heimdall-multilink-git` on every install | the security watcher |
| Limbo | `limbo-git` (needs libvirt, QEMU and KVM) | disposable virtual machines and sandboxes |
| Kairos | `kairos-git` | frame generation for games (a Vulkan layer, a preview) |
| Daedalus CAD | `daedalus-cad-git` (wgpu on Vulkan) | 3D modeling and CAD |
| Icarus | `icarus-git` | vehicle diagnostics and tuning |
| Boreas | `boreas-git` | the weather and the northern lights |

Each is a component ([COMPONENTS.md](COMPONENTS.md)) and an entry in Agora ([AGORA_APPS.md](AGORA_APPS.md)).
