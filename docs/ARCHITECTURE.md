# Architecture

## 1. Base: CachyOS, not Arch plus patches

- **Repositories:** CachyOS's `cachyos-v3`, `cachyos-core-v3` and `cachyos-extra-v3` first, then `cachyos`, Arch's `core`,
  `extra` and `multilib`, and Labyrinth's own `[labyrinth]` last (`profile/pacman.conf` for the ISO's build,
  `profile/airootfs/etc/pacman.conf` for the installed system). The `-v3` repositories need an x86-64-v3 processor (AVX2).
- **Kernels:** `linux-cachyos` by default and `linux-cachyos-lts` always installed as the bootable fallback, each with
  NVIDIA's open modules prebuilt for it (`-nvidia-open`), so no module is rebuilt at a kernel update. I do not build a kernel
  of my own: CachyOS tracks and patches Linux.
- **Labyrinth's own packages** come from the signed `[labyrinth]` repository (`SigLevel = Required`): the desktop, Labyrinth's
  tools, the Artifex apps and a few fonts ([PACKAGE_REPO.md](PACKAGE_REPO.md)). A package of the same name in Arch's or
  CachyOS's repositories always wins, except `coreutils` and `sudo`, which `[labyrinth]` swaps for their packaged Rust
  versions ([RUST_BASE.md](RUST_BASE.md)).
- **Build:** an archiso profile (`profile/`). `profile/packages.base` is the base system; `scripts/gen-packages.py` adds the
  chosen components from `components.json` and writes `profile/packages.x86_64`. `labyrinth-publish-repo build` builds the
  local repository, then `scripts/build.sh` (as root) runs mkarchiso.
- **Installer:** Yggdrasil's installer window and its install program, which copies the live image onto the disk;
  `labyrinth-installer.conf` names Labyrinth's clean-up, last checks, kernel options and lists ([INSTALLER.md](INSTALLER.md)).

## 2. Graphics

- The medium carries every driver, so it starts and installs offline on any computer. At the install, and at each start
  where the display chips differ from the last record, `labyrinth-hardware-setup` keeps only what this computer's chips need:
  Mesa always; `vulkan-intel` and `intel-media-driver` for Intel; `vulkan-radeon` for AMD; for NVIDIA the open module for each
  kernel, `nvidia-utils`, `nvidia-settings` and its sleep services; the 32-bit Vulkan driver where Steam is installed; and
  GPU switching (`nvidia-prime`, `switcheroo-control`) with two chips.
- NVIDIA on Wayland: `nvidia_drm.modeset=1 nvidia_drm.fbdev=1` on the kernel line; video memory is kept across sleep.
- Two mkinitcpio hooks keep the start-up image small: `labyrinth-gpu-firmware` leaves out the firmware of NVIDIA generations
  the computer does not have, and `labyrinth-kms` leaves out modules blacklisted in modprobe.d (nouveau wherever nvidia-utils
  blacklists it). Details in [INSTALLER.md](INSTALLER.md).
- Gaming: Steam, Proton-CachyOS, GameMode and MangoHud come with the `steam` component ([PROTON_GAMES.md](PROTON_GAMES.md)).

## 3. Desktop: Yggdrasil

Yggdrasil, the desktop, is developed in its own repository
([Artifex-Technologies/Yggdrasil](https://github.com/Artifex-Technologies/Yggdrasil)) and runs on its own compositor (on
Smithay). The login screen is Yggdrasil's greeter in greetd. Labyrinth installs the desktop's packages from `[labyrinth]`
and plugs its own parts (Heimdall, Sarina, the installer's steps, the distress password, the report a problem form) in
through integration files in `/usr/share/yggdrasil/integrations` ([YGGDRASIL.md](YGGDRASIL.md)).

## 4. Disk and snapshots

Btrfs with zstd compression and the subvolumes `@`, `@home`, `@cache` and `@log`, so a snapshot of the system leaves logs and
caches out; snapper takes snapshots of `@`, hourly and, through its pacman hook snap-pac, before and after every update, and
grub-btrfs lists them in the boot menu, so a bad update rolls back from there (or with `labyrinth-rollback last-update`,
[RESCUE.md](RESCUE.md)). GRUB is the boot loader because it reads Btrfs: the kernels live inside the snapshotted root, so a
rollback never leaves kernel and modules out of step. Swap is zram, plus a swap file on its own subvolume (`/swap`) for
hibernation. A snapshot leaves that subvolume out, so a rollback moves it into the system it puts back, as it does the snapshot
collection. The swap file keeps its place on the disk, and so its resume offset. The system partition is encrypted with LUKS2
by default.

## 5. Artifex apps

| App | Packaging | What it is |
| --- | --- | --- |
| Sarina | `sarina-git` | the optional local AI assistant; its model shares the graphics card with games and leaves it when idle |
| Heimdall | `heimdall-git`, plus `heimdall-private-mic-git` and `heimdall-multilink-git` on every install | the security watcher |
| Limbo | `limbo-git` (needs libvirt, QEMU and KVM) | disposable virtual machines and sandboxes |
| Kairos | `kairos-git` | frame generation for games (a Vulkan layer, a preview) |
| Daedalus CAD | `daedalus-cad-git` (wgpu on Vulkan) | 3D modelling and CAD |
| Icarus | `icarus-git` | vehicle diagnostics and tuning |

Each is a component ([COMPONENTS.md](COMPONENTS.md)) and an entry in Agora ([AGORA_APPS.md](AGORA_APPS.md)).
