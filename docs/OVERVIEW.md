# Labyrinth OS in full

The short version is the [README](../README.md).

**Labyrinth OS** is a privacy- and security-first Linux distribution based on CachyOS, made for everyday use and for games. Its
desktop is **[Yggdrasil](https://github.com/Artifex-Technologies/Yggdrasil)**, written in Rust on its own compositor (on
Smithay), and it comes with the Artifex apps: Heimdall watches the computer, Limbo runs untrusted things in disposable virtual
machines, and Sarina is an optional local AI assistant. Labyrinth is a distribution profile, not a kernel rewrite: CachyOS's
`x86-64-v3` repositories, the `linux-cachyos` kernel with `linux-cachyos-lts` as the fallback, and its own packages from a
signed repository. This repository holds the ISO profile (`profile/`), Labyrinth's own Rust programs (`packages/`), the
build and release scripts and the tests.

## Installing

Write the ISO to a USB stick of 8 GB or more, start the computer from it in UEFI mode with Secure Boot off, and try Labyrinth
live; the installer is on the desktop. [docs/FIRST_BOOT.md](FIRST_BOOT.md) has every step, from flashing the stick on
Windows to what to check after the first start.

After the first sign-in, update once in a terminal with `run0 pacman -Syu` and restart. The image is older than the packages,
and on it Settings and Agora can say that everything is up to date when it is not; the update repairs that.

Labyrinth installs with Yggdrasil's installer: language, appearance, network, keyboard, time zone, disk (erase it, or install
beside Windows), account, browsers and optional software. The system partition is encrypted by default. Every page, with its
picture, is in Yggdrasil's [installer walkthrough](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md#walkthrough);
what Labyrinth sets in it (the disk layout, the drivers, the boot menu) is in [docs/INSTALLER.md](INSTALLER.md). The apps
that come with the desktop are on Yggdrasil's [built-in apps](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/APPS.md)
page.

## Software and updates

The ISO stays small (4.1 GB): the base system, the desktop, Vivaldi as the browser, and the drivers a computer needs to start.
The rest comes from the internet when it is wanted:

- the installer's **Browsers** and **Optional software** pages (Sarina, Heimdall, device software), installed at the first login;
- **Agora**, the app store: [docs/AGORA_APPS.md](AGORA_APPS.md) lists every app and add-on it offers on Labyrinth;
- **updates** for every installed system, whatever ISO it came from: Labyrinth's own software is published, signed, to the
  `[labyrinth]` package repository ([docs/PACKAGE_REPO.md](PACKAGE_REPO.md)), so `pacman -Syu` and Agora's updates keep
  the desktop and the apps current alongside Arch and CachyOS. Agora's updates also bring what has become
  part of Labyrinth OS in the meantime. Versions: [docs/VERSIONING.md](VERSIONING.md).

## Security and privacy

- **[Heimdall](https://github.com/Artifex-Technologies/Heimdall)** watches the computer from outside the programs it watches:
  connections against offline threat lists, changed system files, packages with known holes, settings that could be safer, and
  Sarina's behaviour. Suspicious files go to quarantine, and you decide what happens to them.
- **Hardened defaults** at no cost you would notice: kernel settings that close known kinds of holes, unused kernel parts that
  cannot be loaded, the firewall blocking incoming connections, and AppArmor on ([docs/HARDENING.md](HARDENING.md)).
- **The private microphone** removes aircraft tones and mains hum, which can place or date a recording
  ([docs/LOCATION_SOUNDS.md](LOCATION_SOUNDS.md)).
- **The privacy pack**: files that would contact a server when opened are pointed out, Minos copies a file without its hidden
  information, viewer apps ask before they first go online, and look-alike names are marked
  ([docs/PRIVACY_PACK.md](PRIVACY_PACK.md)).
- **Limbo** runs untrusted apps and files in disposable virtual machines.
- **Sarina**, optional and local (nothing leaves the computer), reviews Heimdall's findings and proposes fixes you approve.
- **The distress password**: a second password that quietly does something else when it is typed where your real one is asked
  for ([docs/DISTRESS_PASSWORD.md](DISTRESS_PASSWORD.md)).
- What an installed system talks to, and why: [docs/PHONE_HOME.md](PHONE_HOME.md).
- Holes found and fixed in Labyrinth's own programs: [security bulletins](../security/README.md).

## Every page

- [ARCHITECTURE.md](ARCHITECTURE.md): the base, the kernels, the graphics drivers and how the desktop plugs in
- [COMPONENTS.md](COMPONENTS.md): the optional components and the installer's presets
- [AGORA_APPS.md](AGORA_APPS.md): the apps in Agora
- [INSTALLER.md](INSTALLER.md) and [FIRST_BOOT.md](FIRST_BOOT.md): installing; [RESCUE.md](RESCUE.md): the USB
  stick as the rescue medium
- [HARDWARE.md](HARDWARE.md): the machines it is tested on
- [PACKAGE_REPO.md](PACKAGE_REPO.md), [VERSIONING.md](VERSIONING.md), [RELEASE_CHECKS.md](RELEASE_CHECKS.md):
  publishing, versions, and how it is tested (every pull request runs the quick release check and every Rust crate's format, lints,
  tests and audit)
- [HARDENING.md](HARDENING.md), [PRIVACY_PACK.md](PRIVACY_PACK.md), [LOCATION_SOUNDS.md](LOCATION_SOUNDS.md),
  [DISTRESS_PASSWORD.md](DISTRESS_PASSWORD.md), [PHONE_HOME.md](PHONE_HOME.md): security and privacy
- [AGENT_ACCOUNT.md](AGENT_ACCOUNT.md), [REA.md](REA.md), [SARINA_VOICE.md](SARINA_VOICE.md),
  [CLAUDE_CODE.md](CLAUDE_CODE.md): Sarina and AI tools on Labyrinth
- [GPU_UNLOCK.md](GPU_UNLOCK.md): the graphics card unlock in Settings and its safety rules
- [PROTON_GAMES.md](PROTON_GAMES.md): Valve's Proton; [PROTON_AG.md](PROTON_AG.md): Proton AG's services
- [RUST_BASE.md](RUST_BASE.md), [RUST_PORT_REMAINING.md](RUST_PORT_REMAINING.md): Rust in the base system, and what
  of ours is not Rust and why
- [CONTRACTS.md](CONTRACTS.md): what the other repositories rely on from this one
- Yggdrasil: [installer walkthrough](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md#walkthrough),
  [built-in apps](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/APPS.md),
  [Agora](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/MARKETPLACE.md)
- The other Artifex repositories: [Yggdrasil](https://github.com/Artifex-Technologies/Yggdrasil) (the desktop),
  [Heimdall](https://github.com/Artifex-Technologies/Heimdall) (the security agent),
  [Limbo](https://github.com/Artifex-Technologies/Limbo) (disposable sandboxes),
  [Sarina](https://github.com/Artifex-Technologies/Sarina) (the local AI assistant),
  [Kairos](https://github.com/Artifex-Technologies/Kairos) (frame generation for games),
  [Daedalus_CAD](https://github.com/Artifex-Technologies/Daedalus_CAD) (3D modelling and CAD),
  [Icarus](https://github.com/Artifex-Technologies/Icarus) (vehicle diagnostics and tuning)
