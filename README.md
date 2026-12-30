<p align="center"><img src="assets/logo/labyrinth-tile.png" width="112" alt="Labyrinth OS icon"></p>

<h1 align="center">Labyrinth OS</h1>

<p align="center">A Linux system for every day and for games, with privacy and security built in.</p>

<p align="center">
  <a href="#download">Download</a> ·
  <a href="docs/FIRST_BOOT.md">Install it</a> ·
  <a href="docs/OVERVIEW.md">Everything in it</a> ·
  <a href="https://artifextech.sh">Website</a>
</p>

<p align="center">
  <a href="https://github.com/Artifex-Technologies/Labyrinth_OS/actions/workflows/checks.yml"><img src="https://github.com/Artifex-Technologies/Labyrinth_OS/actions/workflows/checks.yml/badge.svg" alt="checks"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MPL--2.0-blue.svg" alt="License"></a>
  <a href="https://drive.proton.me/urls/QEY6J9VJX0#PoFXlgaU8eqY"><img src="https://img.shields.io/badge/Download-ISO%201.1.0%20%C2%B7%204.1%20GB-6d4aff?logo=protondrive&logoColor=white" alt="Download ISO 1.1.0"></a>
</p>

<p align="center"><img src="assets/screenshots/desktop.png" width="860" alt="The desktop: the top bar, the dock, notification pop-ups at the bottom right, and Fylgja, the notch, at the top middle"></p>

Labyrinth OS is built on [CachyOS](https://cachyos.org), an Arch Linux made for speed. Its desktop,
[Yggdrasil](https://github.com/Artifex-Technologies/Yggdrasil), is our own and written in Rust. **It asks for no online account, and
[every connection it makes by itself](docs/PHONE_HOME.md) is written down, with the reason.**

## What you get

- **A desktop that is yours:** a dock or a taskbar, light or dark, your colors, and an app store.
- **Security that explains itself:** [Heimdall](https://github.com/Artifex-Technologies/Heimdall) watches the computer and says in plain words what is wrong. The disk is encrypted unless you choose otherwise.
- **Privacy:** hidden information in your files is pointed out and can be taken off, and sounds that give away a place are taken out of recordings.
- **A place for things you do not trust:** [Limbo](https://github.com/Artifex-Technologies/Limbo) opens apps and files in a virtual machine that is thrown away afterward.
- **Games:** Steam and Proton are a click away, and updates wait while you play.
- **An assistant, if you want one:** [Sarina](https://github.com/Artifex-Technologies/Sarina) runs on your computer, not in a cloud.

## What it looks like

<p align="center"><img src="docs/pictures/start-menu.png" width="860" alt="The start menu: pinned apps, every app, search, and your name with the power choices"></p>
<p align="center"><sub>The start menu, with pinned apps, every app, and search.</sub></p>

<p align="center"><img src="docs/pictures/agora.png" width="860" alt="Agora, the app store"></p>
<p align="center"><sub>Agora, the app store. It brings the updates too.</sub></p>

## Download

1. Get **`labyrinth-full-1.1.0-2026.12.16-x86_64.iso`** (4.1 GB) [from Proton Drive](https://drive.proton.me/urls/QEY6J9VJX0#PoFXlgaU8eqY).
2. Compare its SHA-256 with this one. [How to do that](docs/DOWNLOAD.md) on Windows, macOS, and Linux:

   ```
   ff910760c1009a270794c1d489b08d436e577a3edd7645ffa61e2220dfd9fd7d
   ```

3. Write it to a USB stick of 8 GB or more, and start the computer from it in UEFI mode, with Secure Boot off.
4. Try it live. The installer is on the desktop. [First boot](docs/FIRST_BOOT.md) shows every step.

After the first sign-in, update once in a terminal and restart. The image is older than the packages, and on it Settings and Agora can say
that everything is up to date when it is not.

```sh
run0 pacman -Syu
```

Images signed with my key come with a `.sig` file; the 1.1.0 image has none yet. [Checking a signature](docs/DOWNLOAD.md#the-signature)
must name this key:

```
C9CE784C8BD9B661042075972D3BD4B1E7CD07A5
```

## Good to know

- It needs a processor with `x86-64-v3`, which most have since about 2013. [Tested computers](docs/HARDWARE.md).
- Installing beside Windows works. [The installer, page by page](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md#walkthrough).
- The image stays small. Sarina, Heimdall, and software for your devices come from the internet when you choose them.

## More

| | |
| --- | --- |
| Everything in it, and every page about it | [Labyrinth OS in full](docs/OVERVIEW.md) |
| The apps that come with it | [Built-in apps](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/APPS.md), and [the ones in Agora](docs/AGORA_APPS.md) |
| Holes found and fixed | [Security bulletins](security/README.md) |
| How it is put together | [Architecture](docs/ARCHITECTURE.md) |
| How it is tested | [Release checks](docs/RELEASE_CHECKS.md) |

<details>
<summary><b>The Artifex Ecosystem</b></summary>

| Repository | What it is |
| --- | --- |
| [Labyrinth_OS](https://github.com/Artifex-Technologies/Labyrinth_OS) | **this repository**: privacy- and security-first Linux distribution (CachyOS-based), made for gaming too |
| [LykanOS](https://github.com/Artifex-Technologies/LykanOS) | the security edition, built on the same desktop and tools |
| [Yggdrasil](https://github.com/Artifex-Technologies/Yggdrasil) | the desktop environment both systems use (panel, Settings, Agora, Minos, the compositor) |
| [Sarina](https://github.com/Artifex-Technologies/Sarina) | optional local AI assistant that runs on this computer |
| [Heimdall](https://github.com/Artifex-Technologies/Heimdall) | the security agent: watches the computer, its network and Sarina |
| [Limbo](https://github.com/Artifex-Technologies/Limbo) | disposable sandboxes for apps, Windows programs and untrusted files |
| [Kairos](https://github.com/Artifex-Technologies/Kairos) | frame generation for games (a Vulkan layer) |
| [Argus_App](https://github.com/Artifex-Technologies/Argus_App) | desktop console for the Flipper Zero (a qFlipper fork) |
| [Argus_Firmware](https://github.com/Artifex-Technologies/Argus_Firmware) | Flipper Zero firmware fork |
| [Daedalus_CAD](https://github.com/Artifex-Technologies/Daedalus_CAD) | 3D modelling and CAD (SketchUp-style) |
| [Icarus](https://github.com/Artifex-Technologies/Icarus) | vehicle diagnostics and tuning |

How they fit together: Sarina's [ECOSYSTEM.md](https://github.com/Artifex-Technologies/Sarina/blob/main/docs/ECOSYSTEM.md).

</details>

## Notices

The packages Labyrinth OS installs (from Arch, CachyOS, the AUR and Flathub) keep their own licenses. See
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). The license covers the files, not the names and logos: "Labyrinth OS" and its
emblem are not licensed for use by other projects.
