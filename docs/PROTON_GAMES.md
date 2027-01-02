# Proton (Valve's game compatibility layer)

Not related to Proton AG (Proton Drive, Proton Pass, Proton VPN): see [PROTON_AG.md](PROTON_AG.md).

## What it is

- Valve's Proton ([ValveSoftware/proton](https://github.com/valvesoftware/proton), BSD-3-Clause) is delivered **by the Steam
  client**; its own README says most users should use that. Building it yourself needs Docker or Podman, so Labyrinth does
  not build it.
- The `steam` component ([COMPONENTS.md](COMPONENTS.md)) brings Steam, `proton-cachyos` (CachyOS's tuned build, downloaded at
  the first login), `umu-launcher` (Proton outside Steam), `gamemode`, `mangohud` and the 32-bit Vulkan loader. The ISO
  carries every vendor's 32-bit Vulkan driver (multilib); `labyrinth-hardware-setup` keeps the ones for this computer's
  graphics chips.
- ProtonUp-Qt (Proton-GE and other versions) and Protontricks are separate apps in Agora (Play > Games).
- Anti-cheat: support is per game; see [ARCHITECTURE.md](ARCHITECTURE.md) ("Replacing Windows: practical constraints").

## Setup and checking

`labyrinth-gaming` (`/usr/bin/labyrinth-gaming`, from the labyrinth-tools package):

- `labyrinth-gaming check` is read-only. It reports PASS/WARN/FAIL for: Steam, GameMode, MangoHud and the 32-bit Vulkan
  packages for this computer's chips (Proton-CachyOS and umu-launcher as optional), the multilib repository, each graphics
  chip's own driver and Vulkan device, the kernel limits some games need (`vm.max_map_count`, the open-file limit), Valve's
  Proton, extra compatibility tools, and whether "Steam Play for all titles" is on. It warns about a development version of the
  32-bit driver, with the command that brings the stable one ([COMPONENTS.md](COMPONENTS.md)). It ends with exit code 1 when
  anything failed. With Sarina's daily check-up on and Steam installed, Sarina runs it once a week, never while a game runs or
  a graphics card sleeps, and writes what needs a look into the day's note.
- The graphics part looks at every display controller on the PCI bus, by maker, and checks each one present: NVIDIA's driver
  answers `nvidia-smi` and Vulkan lists an NVIDIA device (and `nvidia_drm.modeset` is on); an AMD chip runs on `amdgpu` and
  Vulkan lists an AMD device (Mesa's RADV); an Intel chip runs on `i915` or `xe` and Vulkan lists an Intel device. A laptop
  with Intel or AMD graphics beside an NVIDIA chip gets both checked. A computer without an NVIDIA, AMD or Intel graphics
  chip fails the check.
- `labyrinth-gaming setup` installs what of that set is missing (`sudo pacman -S --needed`), then turns on Steam Play for all
  titles with `steam_playall`, which adds a default tool to Steam's `config.vdf` (Proton-CachyOS if present, else Proton
  Experimental). It never overrides a tool you already chose, backs the file up first (`config.vdf.labyrinth-EPOCH.bak`),
  and refuses if Steam is running or the file is not shaped as expected. Steam must have been started once so that file
  exists. Then it runs the check.

Tests: the `config.vdf` editor (`packages/tools/src/playall.rs`), the Steam Play detection and the graphics part
(`packages/tools/src/gaming.rs`: made-up `/sys` trees and `vulkaninfo --summary` output for NVIDIA only, AMD only, Intel only,
Intel beside NVIDIA and no graphics chip) have unit tests, run with `cargo test` in `packages/tools`.
