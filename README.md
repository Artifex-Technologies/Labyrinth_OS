<p align="center"><img src="assets/logo/labyrinth-tile.png" width="128" alt="Labyrinth OS icon"></p>

# Labyrinth OS

[![checks](https://github.com/Artifex-Technologies/Labyrinth_OS/actions/workflows/checks.yml/badge.svg)](https://github.com/Artifex-Technologies/Labyrinth_OS/actions/workflows/checks.yml)

**Labyrinth OS** is a privacy- and security-first Linux distribution (CachyOS-based) with the Artifex ecosystem built in. Its desktop
is **Yggdrasil**, developed in its own repository and built to be reused: [LykanOS](https://github.com/Artifex-Technologies/LykanOS) (formerly
Chymaera OS) will use it too. The aim is the most secure Linux desktop that is still a normal, fun computer to use: games, music,
photo and video work, CAD, everyday browsing.

**How it is tested.** Every push runs the `checks` workflow: the quick part of `scripts/release-check.sh` (the package list,
every script parsed and shellchecked, every systemd unit verified, every PKGBUILD parsed, the Python and shell tests, the
installer's tests) and, for every Rust crate, formatting, clippy, the tests and a dependency audit. The full release check
runs before each release ([docs/RELEASE_CHECKS.md](docs/RELEASE_CHECKS.md)). Building the ISO and installing it are done by
hand on real machines; [docs/HARDWARE.md](docs/HARDWARE.md) says what was seen working on each.

![The desktop: the top bar, the dock, and notification pop-ups at the bottom right](assets/screenshots/desktop.png)

*The desktop: the top bar (start button, workspaces, the open app's name, the status icons, the notification count, date and
time), the dock, and notification pop-ups at the bottom right. The black tab at the top middle is Fylgja, the notch. This picture,
the installer's and the distress password's below are made with Yggdrasil's `scripts/screenshots.sh` on its headless compositor,
with a made-up computer and account.*

![fastfetch on Labyrinth](assets/screenshots/fastfetch.png)

*`fastfetch` shows Labyrinth's emblem in Labyrinth's purple (`/etc/xdg/fastfetch/config.jsonc`; your own
`~/.config/fastfetch/config.jsonc` still wins). The local IP address is left out, since these get shared. The picture leaves out the
user and computer name line.*

## The desktop: Yggdrasil

Yggdrasil runs on its own compositor: top bar and dock, Fylgja, Settings, Agora (the app store), Minos (the file manager),
the lock and login screens (greetd), the password box, the screenshot tool, the video player, the Task Manager (with a page for
every graphics card) and the installer. No KDE. Its programs are Rust, as are Labyrinth's own tools; so is its compositor (on
Smithay), which replaced Hyprland on 2026-11-29. Its README,
screenshots and docs are in [Yggdrasil](https://github.com/Artifex-Technologies/Yggdrasil). Labyrinth builds its packages from a
checkout next to this repository (`labyrinth-publish-repo build`, [docs/PACKAGE_REPO.md](docs/PACKAGE_REPO.md)); what Labyrinth adds to the desktop (Heimdall, Sarina, the
installer's steps, the distress password) plugs in through integration files in `/usr/share/yggdrasil/integrations`.

## Installing

Labyrinth installs with Yggdrasil's installer (the window and its `yggdrasil-install-system`, with Labyrinth's own clean-up and boot menu steps). It asks
for the language, the network (Wi-Fi, Ethernet or a USB adapter, hidden networks too, or skip; the install's downloads are fetched
while you choose the rest), the keyboard (by type: QWERTY, QWERTZ, AZERTY, Dvorak, Colemak), the time zone, the disk and the account. The disk
can be erased, or partitions chosen by hand, for example beside Windows, keeping its EFI partition. The system partition is
encrypted by default. See [Yggdrasil's docs/INSTALLER.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md).

| | |
| --- | --- |
| ![Installer welcome](assets/screenshots/installer-welcome.png) | ![Installer, keyboard](assets/screenshots/installer-keyboard.png) |
| *Welcome: the language.* | *Keyboards by type; try one in the box.* |
| ![Installer, partitions](assets/screenshots/installer-disk-manual.png) | ![Installer, account](assets/screenshots/installer-account.png) |
| *Choosing partitions beside Windows: the free space becomes the system, the EFI partition is kept.* | *The account and the computer's name.* |

*(The installer pictures show sample disks and a sample name: `yggdrasil-installer --demo`.)*

![The boot menu](assets/screenshots/boot-menu.png)

*The boot menu: Labyrinth's emblem, the UEFI firmware setting, and any other system found on the disks (Windows, another Linux).
Theme: [grub-evodevo](https://github.com/ftonneau/grub-evodevo), MIT. (A picture from a virtual machine.)*

**The USB stick afterwards, on Windows:** once a Linux ISO is written to it, Windows often sees the stick as unusable or
write-protected, and Rufus or diskpart refuse it. `scripts/windows/Reset-UsbDrive.cmd` (double-click; it asks for administrator
rights) lists only USB drives, clears the write protection, wipes the stick and formats it again (exFAT by default; `-Fs none`
leaves it empty for Rufus). Everything on the chosen stick is erased. A stick with a physical lock switch, or one that has worn
out, cannot be fixed this way; the script says which.

## Software and updates

The ISO is kept small (under 4 GB): the base system, the Yggdrasil desktop, Vivaldi as the browser, and the drivers a computer
needs to start. Everything else comes from the internet when it is wanted:

- **The installer's Optional software page** offers Sarina and Heimdall, and device software (Logitech, gaming mice, Razer,
  Corsair, Xbox controllers, HP printers), each ticked when such a device is plugged in. They are installed at the first login.
  Its Browsers page installs other browsers (Firefox, Brave, LibreWolf ...).
- **Agora**, the app store, has the rest: Labyrinth's own apps, Steam, Proton's apps, VS Code, ArtCraft, Daedalus CAD, Icarus
  and more.
- **Updates** reach every installed system, whatever ISO it came from: Labyrinth's own software is published, signed, to its
  package repository ([docs/PACKAGE_REPO.md](docs/PACKAGE_REPO.md)), so `pacman -Syu` and Agora's updates keep the desktop, Sarina,
  Heimdall and the apps current alongside Arch and CachyOS.

For games, Settings > Games (Yggdrasil) has frame generation per game (Labyrinth's own, a preview), fixes for particular games
(for example Dead Space 2 and Fallout 4 at ultrawide sizes), and running a game on a chosen graphics card.

## Security and privacy

- **Heimdall** watches the computer from outside the programs it watches. It alerts on:
  - which program connects where (against offline threat lists), with the Wi-Fi guard and the DNS block list;
  - changed system files, and packages and kernels with known holes (it also checks the kernel's own CVE records, weekly);
  - settings that could be safer;
  - the AI assistant's behaviour.

  Suspicious files are moved to quarantine, ClamAV is consulted at once, and you decide what happens to them. Heimdall learns
  malware ClamAV does not know. If the AI assistant is ever compromised, Heimdall can contain it. See
  [Heimdall](https://github.com/Artifex-Technologies/Heimdall).
- **Hardened by default, at no cost you would notice**:
  - only the `kvm` group may run virtual machines, and the installer puts every user in it;
  - old serial-line modules are not loaded on request;
  - kernel addresses are hidden;
  - planted files and pipes in shared folders are refused;
  - BPF output is hardened;
  - AppArmor is on. CachyOS's kernel has it built in but leaves it out of its list of security modules; the kernel word
    `lsm=landlock,lockdown,yama,integrity,apparmor,bpf`, on every Linux entry of the stick's boot menu and in the installed
    system's GRUB line, switches it on, and `apparmor.service` loads the profiles in `/etc/apparmor.d` at every start.
    `aa-enabled` says `Yes`. To start once without it, press `e` on the entry in GRUB's menu, delete the word from the line
    that starts with `linux`, and press Ctrl+X (in the stick's menu, `e` opens the entry's line and Enter starts it).
    - Nothing of Labyrinth's own is confined yet: the profiles loaded are the ones the `apparmor` package brings (most only
      let an app create user namespaces), and each of them that would enforce (65 files in apparmor 4.1.8, among them ping,
      the Avahi daemon and `unix-chkpwd`, the password check of the lock and login screens) is loaded in complain mode
      instead: it logs what it would refuse and refuses nothing. A link named like the profile's file in
      `/etc/apparmor.d/force-complain` does that (`apparmor_parser` looks there for each file it loads);
      `tests/test_apparmor_profiles.py` reads the package's profiles and fails when one that enforces has no link.
      `labyrinth-selfcheck` says how many profiles are loaded in enforce and in complain mode, and warns about a profile in
      enforce mode that is not on its list of enforcing profiles (empty). `journalctl -k -g 'apparmor="ALLOWED"'` shows what
      a profile in complain mode would have refused.
    - An install made before the installer had the word keeps its old GRUB line (updates leave `/etc/default/grub` alone),
      and `labyrinth-selfcheck` says AppArmor is off: `sudo labyrinth-selfcheck --fix-apparmor` adds the word at the end of
      `GRUB_CMDLINE_LINUX_DEFAULT`, leaving the rest of the file as it is, writes GRUB's menu and says to restart; it changes
      nothing when the line already names another `lsm=` list.
    - The stick's profiles are compiled when the ISO is built, for the kernel on it, when the computer that builds it runs
      that kernel with AppArmor on (`scripts/image-apparmor-cache.sh`; `apparmor_parser` takes them only while the running
      kernel's AppArmor features are the same, and compiles otherwise); the ones in complain mode by a link are compiled at
      each start, since the parser never keeps those. An installed system compiles its profiles at each start, as Arch does
      (`labyrinth-install-cleanup` removes the stick's compiled ones).

  User namespaces stay on, since Steam, Flatpak and browsers need them, and so does nested virtualisation; AppArmor does not
  restrict them.
- **The private microphone**, on by default and on every install: "Microphone (private)" is the real microphone with aircraft
  tones and mains hum removed, which can place or date a recording; Minos scrubs them from files too. See
  [docs/LOCATION_SOUNDS.md](docs/LOCATION_SOUNDS.md).
- **The privacy pack**, on by default: downloaded files that would contact a server when opened are pointed out (never
  changed); Minos makes a copy of a file without its hidden information (GPS, camera, author); PDF viewers, office suites,
  image viewers and media players ask before they first go online; names that imitate others with look-alike letters are
  marked. One switch each in Settings > Security > Privacy. See [docs/PRIVACY_PACK.md](docs/PRIVACY_PACK.md).
- **Limbo** runs untrusted things in disposable virtual machines.
- **Sarina**, the local AI assistant (optional, nothing leaves the computer), helps:
  - reviews Heimdall's findings every day and proposes fixes, which you approve and run;
  - analyses quarantined files for you.
- **Distress password**: a second password that quietly does something else when it is typed where your real one is asked for. The
  page opens only after you type your account password, and nothing is saved until you press Save. See
  [docs/DISTRESS_PASSWORD.md](docs/DISTRESS_PASSWORD.md).

| | |
| --- | --- |
| ![Distress password, opening the page](assets/screenshots/settings-distress-open.png) | ![Distress password, the settings](assets/screenshots/settings-distress.png) |
| *Opening the page asks for your account password.* | *Turn it on, set the password, and how many times it must be typed within how long.* |
| ![Distress password, the two sections](assets/screenshots/settings-distress-sections.png) | ![Distress password, saving the second section](assets/screenshots/settings-distress-warning.png) |
| *Section 1 (no extra password to save) and Section 2 (asks for your password again).* | *Saving Section 2 shows a warning and asks for your password once more.* |

*(These pictures show sample settings.)* More: [docs/PRIVACY_PACK.md](docs/PRIVACY_PACK.md) and Heimdall's documentation.

## What it is built from

Labyrinth is a **distribution profile, not a kernel rewrite**. It assembles upstream projects and the Artifex ecosystem:

| Upstream | Role in Labyrinth |
| --- | --- |
| [CachyOS](https://github.com/CachyOS/linux-cachyos) | Base: optimized `x86-64-v3` repositories, the `linux-cachyos` kernel (and an LTS one as a fallback), NVIDIA modules, the gaming stack |
| [Smithay](https://github.com/Smithay/smithay) | The library Yggdrasil's compositor is built on |
| [Omarchy](https://github.com/omacom/omarchy) | Ideas: keyboard-first shortcuts, fast start-up |
| [EdenExplorer](https://github.com/mtucciarone/EdenExplorer) (MIT, Rust/egui) | The model for Minos, the file manager |
| Artifex ecosystem | Yggdrasil, Heimdall, Limbo, Sarina, Kairos, Daedalus_CAD, Icarus; shared with LykanOS |

It is built and tested first on one machine (Intel i9-9900K, 64 GB, NVIDIA RTX 2080 Ti, 1 TB), where it replaces Windows, and since
2026-11-12 on a laptop, a ThinkPad X1 Yoga Gen 8 ([docs/HARDWARE.md](docs/HARDWARE.md)).

## Status

Working: the ISO builds and boots, the installer completes (also beside Windows, encrypted), and the desktop runs on the author's
machine every day. Young: several parts are new, and it is built for one machine first. [docs/STATUS.md](docs/STATUS.md) says what
is built and what is not.

## Documents

- [ARCHITECTURE.md](docs/ARCHITECTURE.md): decisions and rationale
- [STATUS.md](docs/STATUS.md): what is built and what is not
- [COMPONENTS.md](docs/COMPONENTS.md): optional software (Spotify, Obsidian, Steam, Proton Pass ...)
- [PACKAGE_REPO.md](docs/PACKAGE_REPO.md): the signed package repository that keeps installed systems up to date
- [RUST_PORT_REMAINING.md](docs/RUST_PORT_REMAINING.md): what of ours is not Rust yet, and why
- [HARDWARE.md](docs/HARDWARE.md): the machines it is tested on
- [RESCUE.md](docs/RESCUE.md): the USB stick as the rescue medium: repair GRUB, roll back to a snapshot, a shell inside the system
- [RELEASE_CHECKS.md](docs/RELEASE_CHECKS.md): what `scripts/release-check.sh` checks before a release
- [VERSIONING.md](docs/VERSIONING.md): versions (Labyrinth OS 1.0 and each app's own), build numbers, and how to make a release
- [DISTRESS_PASSWORD.md](docs/DISTRESS_PASSWORD.md), [PHONE_HOME.md](docs/PHONE_HOME.md): security, and what the system talks to
- [PRIVACY_PACK.md](docs/PRIVACY_PACK.md), [LOCATION_SOUNDS.md](docs/LOCATION_SOUNDS.md): privacy
- [GPU_UNLOCK.md](docs/GPU_UNLOCK.md): the gated Settings option for a GeForce tensor-rate unlock (facts, risks, phases; Phase 0 changes nothing on the GPU)
- [PROTON_GAMES.md](docs/PROTON_GAMES.md): Valve's Proton (Windows games in Steam); [PROTON_AG.md](docs/PROTON_AG.md): Proton AG's services
- Yggdrasil's [DESKTOP.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/DESKTOP.md),
  [INSTALLER.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md) and
  [WEATHER.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/WEATHER.md)

## Artifex Ecosystem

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

## License

Labyrinth OS's own files are under the [Mozilla Public License 2.0](LICENSE): use, change and share them, and changes to these
files stay open. The packages it installs (from Arch, CachyOS, the AUR and Flathub) keep their own licences; Yggdrasil, Heimdall,
Sarina and Limbo are MPL-2.0 too. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). The licence covers the files, not the names
and logos: "Labyrinth OS" and its emblem are not licensed for use by other projects.
