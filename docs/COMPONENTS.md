# Optional components

Labyrinth ships a base system and a list of **components**: software that is yours to
choose, so someone else's install need not carry what you use. The list is
`profile/airootfs/usr/share/labyrinth/components.json`. Agora installs them (`labyrinth-apps`); a component whose
software Labyrinth builds comes from Labyrinth's signed package repository ([PACKAGE_REPO.md](PACKAGE_REPO.md)), and is built on
the machine only when that cannot be reached.

| Component | What it is | Notes |
| --- | --- | --- |
| `steam` | Steam, Valve's Proton, Proton-CachyOS, umu, GameMode, MangoHud, and the 32-bit Vulkan driver for this computer's graphics chips (named with Steam in the same pacman, and `labyrinth-hardware-setup` after it; no system Wine: Proton has its own) | `proton-cachyos` is not in Arch's repos (CachyOS's) and not on the ISO: the installer offers Steam (ticked when the medium carries it) and Proton-CachyOS is downloaded at the first login. ProtonUp-Qt and Protontricks are Agora apps (Play > Games): Protontricks brings winetricks and Wine (about 600 MB), which most players never need. See [PROTON_GAMES.md](PROTON_GAMES.md) |
| `kairos` | Kairos, Labyrinth's own frame generation (preview): a Vulkan layer for 64- and 32-bit games and its launcher | Settings > Games chooses games and 2x/3x/4x |
| `frame-generation` | lsfg-vk (Lossless Scaling's frame generation), from its source in the AUR, and gamescope | Needs Lossless Scaling from Steam; CC BY-NC-ND, so not part of Labyrinth itself |
| `spotify` | `spotify-launcher`, which downloads Spotify's own client | Spotify's [Linux page](https://www.spotify.com/us/download/linux/) offers only Snap and a Debian repo and says Linux is "not a platform that we actively support". `spotify-launcher` is Arch's way to run that same official client without Snap |
| `obsidian` | Obsidian, from Arch's repo | Proprietary, free for personal use |
| `weather` | Labyrinth's multi-model weather engine and its recording and rain-nowcast timers (see [WEATHER.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/WEATHER.md)) | The bar's weather slot hides itself when it is not installed |
| `vscode` | Microsoft's official VS Code, from the AUR's `visual-studio-code-bin` (Microsoft's own release, downloaded from Microsoft; Agora's updates keep it current) | Microsoft's license does not allow passing it on, so it is not in Labyrinth's repository. Arch's `code` is the open-source build with a different marketplace; the two conflict |
| `containers` | Podman + Distrobox: Fedora/Debian/Ubuntu userlands whose apps show up in the app menu | See below |
| `flatpak` | Flatpak (Flathub) | See below |
| `proton-pass` | Proton Pass, from the AUR's `proton-pass-bin` (Proton's own release) | Agora's updates keep it current. CachyOS's own build (`proton-pass`, which conflicts with it) counts as installed when it is there (`installed_as`) |
| `proton-mail` | Proton Mail (and Calendar), from the AUR's `proton-mail-bin` | For other mail programs: the `proton-mail-bridge` component |
| `proton-mail-bridge` | Proton Mail Bridge, from Arch's repository (`protonmail-bridge`) | Proton Mail in Thunderbird and other mail programs; paid plans |
| `proton-vpn` | Proton VPN's GTK app, from Arch's `extra` repository | Split tunnelling needs systemd-resolved, which is not enabled by default. See [PROTON_AG.md](PROTON_AG.md) |
| `proton-lumo` | Lumo, Proton's AI assistant, from the AUR's `lumo-bin` (Proton's own release) | A window on Proton's service; nothing of it runs on this computer |
| `proton-meet` | Proton Meet, from the AUR's `proton-meet-bin` (Proton's own release) | Encrypted video calls |
| `proton-pass-cli` | Proton's `pass-cli`, from the AUR's `proton-pass-cli-bin` (Proton's own release) | Proton Pass from scripts and terminals |
| `proton-authenticator` | Proton Authenticator, from the AUR's `proton-authenticator-bin`, and Yggdrasil's Authenticator window | The window reads the app's local vault read-only; nothing goes over the network |
| `standard-notes` | Standard Notes, from the AUR's `standardnotes-bin` (the app's own release) | A Proton company; its own accounts |
| `creative` | Darktable and OBS Studio | Krita, GIMP, Ardour and more are in Agora one by one |
| `waydroid` | Waydroid: Android apps in their own windows | The Android image (about 1 GB) is downloaded from Waydroid's servers at setup |
| `dev` | Node.js, npm, jq, the GitHub CLI, pip, fd, bubblewrap and socat: what Claude Code and most command-line development want (git is in the base system) | See [CLAUDE_CODE.md](CLAUDE_CODE.md); in the presets `gaming`, `creative` and `everything` |
| `sarina` | Sarina, with the reverse-engineering tools (Java for Ghidra, Node for REA, bubblewrap) and eSpeak NG (the phonemes of Sarina's spoken replies, shared with the screen reader) | Optional; the installer offers Sarina |
| `reverse-engineering` | The same reverse-engineering tools without Sarina: REA and Ghidra, run by `labyrinth-rea` in a bubblewrap sandbox (`labyrinth-rea-setup` downloads them once) | Static analysis only |
| `local-ai` | Ollama for Sarina (CUDA on NVIDIA, Vulkan otherwise), with Labyrinth's settings for it (`labyrinth-ollama-tuning`) | Not in the image (~6 GB with CUDA); Sarina offers to install it on first use. Competes with games for GPU memory |
| `heimdall` | Heimdall, with ClamAV (its malware scanning) and ClamAV's signature updates | Optional; the installer offers it. It analyses held malware inside Limbo's sealed guest, not on the host. The private microphone is not part of it: `heimdall-private-mic-git` is in the base system, on every install ([LOCATION_SOUNDS.md](LOCATION_SOUNDS.md)). So is `heimdall-multilink-git`, several internet connections at once, off until switched on in Settings > Wi-Fi & network (Heimdall's `docs/MULTILINK.md`). `heimdall-yara-check-git` (YARA-X's check of rule drafts) is in the package repository only, not on the ISO: Heimdall works without it |
| `daedalus-cad` | Daedalus CAD, Artifex's SketchUp-style modeler | From the package repository |
| `icarus` | Icarus, Artifex's vehicle diagnostics and tuning app (OBD adapters, trouble codes, live data, ECU maps) | From the package repository; brings a udev rule (uaccess) for tuners with no Linux driver of their own. No emissions deletes, no immobilizer or odometer changes |
| `boreas` | Boreas, Artifex's weather app: the forecast, the northern lights tonight, and a map of them with the clouds | From the package repository. The weather pill in the top bar (`weather`) works without it |
| Top bar: `agent-usage`, `timer`, `health-mode`, `controllers`; also `browser-warm` | Yggdrasil add-ons: AI agents' usage and limits, countdown timers, rest reminders, a game controller's battery and lights; a default browser kept started in the background | Built from Yggdrasil's repository |
| Games: `game-2048`, `sudoku` | Yggdrasil's 2048 and Sudoku | Built from Yggdrasil's repository |
| Hardware: `coolercontrol`, `openrgb`, `thunderbolt` | CoolerControl (fan and pump curves, with liquidctl); OpenRGB (RGB lighting across makers); bolt (approving Thunderbolt and USB4 devices) | Agora or `labyrinth-apps`; the installer does not offer them |
| Devices: `logitech`, `gaming-mice`, `razer`, `ckb-next`, `xbox-controllers`, `xbox-wireless-adapter`, `hp-printers` | Solaar; Piper + libratbag; OpenRazer and Input Remapper; ckb-next (Corsair); xpadneo; xone; HPLIP | Not on the ISO: the installer offers them (ticked when such a USB device is plugged in) and installs them at the first login. Razer, xpadneo and xone bring dkms and both kernels' headers, which only drivers built on the machine need |
| Devices: `firmware-updates` | fwupd, from Arch's `extra` repository (CachyOS's rebuild of it where that comes first): firmware for the BIOS, Thunderbolt, docks, fingerprint readers, disks and more from the Linux Vendor Firmware Service (LVFS, no account) | Not on the ISO. Ticked on a laptop, with a Thunderbolt or USB4 controller (`/sys/bus/thunderbolt/devices/domain0`), or with a fingerprint reader fwupd 2.1.10 updates (by exact USB id). Set after the install to share no firmware with other computers on the network (`P2pPolicy=nothing`; passim, which fwupd brings, would offer it). Where the install set Secure Boot up (sbctl (`/usr/bin/sbctl`) and its keys, `/var/lib/sbctl/keys`, which the installer makes), `labyrinth-fwupd-secure-boot` signs fwupd's EFI program with them (`sbctl sign -s -o /usr/lib/fwupd/efi/fwupdx64.efi.signed ...`) and sets `DisableShimForSecureBoot` under `[uefi_capsule]` in fwupd's config, as there is no shim; a pacman hook runs it once fwupd-efi's program is installed (so a plain `pacman -S fwupd` is covered too), a second hook makes the signed copy anew before each run of sbctl's own hook, and a third takes the program out of sbctl's list when fwupd-efi is removed. Settings > General > Software update > Firmware lists and installs the updates (Yggdrasil's docs/APPS_SETTINGS.md) |
| Accessibility: `accessibility` | Orca (screen reader), Speech Dispatcher with eSpeak NG, brltty (braille displays) | On the ISO (the `light` and `everything` presets) but not in the base system: the installer offers it under "Accessibility", ticked by itself when the stick was started with its boot entry with speech (`accessibility=on` on the kernel command line, `chosen_if_cmdline`); unticked, the install removes it (eSpeak NG stays when Sarina is ticked). Super+Alt+S starts Orca; after the boot entry with speech the live desktop starts it by itself |
| Languages: `east-asian-fonts` | noto-fonts-cjk: a font for Japanese, Chinese and Korean | Not on the ISO, for its size (190 MB to download). The installer ticks it with one of these languages or keyboards (`chosen_if_language`) and it is installed at the first login; Settings > Appearance > Fonts and Agora offer it on every computer |
| This laptop: `fingerprint`, `thermald`, `on-screen-keyboard` | fprintd + libfprint; thermald; wvkbd (AUR) | Not on the ISO. Ticked by the hardware: a fingerprint reader libfprint supports (by exact USB id; offered only where the system disk is encrypted and Secure Boot set up, without which it takes no finger), an Intel laptop whose firmware does not run the cooling itself (not a ThinkPad with DYTC: thermald stops there), a tablet-mode switch. Installing fprintd changes nothing in PAM; fingerprint for sudo is a switch in Settings > Users, off until I turn it on. See [HARDWARE.md](HARDWARE.md) |

**Not a component: the reading fonts.** Atkinson Hyperlegible, Atkinson Hyperlegible Next and Mono, Lexend, OpenDyslexic and
OpenDyslexic Mono are in the base system on every install (about 1.5 MB together), so the installer's Font page and Settings >
Appearance > Fonts can offer them offline; Yggdrasil's Settings package depends on all of them and its theme on the two
defaults, so updates bring them to older installs too. Atkinson Hyperlegible and its Mono are the default. Five of them are built in this repository ([PACKAGE_REPO.md](PACKAGE_REPO.md)).

**Not a component: cloud drives.** rclone and fuse3 are in the base system on every install, so Settings > Cloud storage and
Minos's Cloud sign in to Google Drive, OneDrive, Dropbox, Box, WebDAV and Proton Drive and mount them with nothing else to
install. Minos and Settings depend on both, so an older install gets them with its next update.

**Not a component: what the base system has.** No component names a package of the base list (`tests/test_labyrinth_apps.py`),
and removing one never takes a base package: `labyrinth-apps remove` and the installer's optional parts hold back every name in
`/usr/share/labyrinth/packages.base`, the base list `labyrinth-system-files` puts on every system.
`labyrinth-apps remove` names what it held back, before anything else (`kept: asusctl (on every install)`), and then says
`nothing to do` when that was all the component had. asusctl and ROG Control Center are base packages: the installer keeps
them on ASUS computers and removes them on others (`labyrinth-hardware-setup`); `sudo pacman -S asusctl rog-control-center`
brings them back. A package that joins the base list later also reaches the systems installed before, with Agora's updates,
unless it or something it needs was removed there ([PACKAGE_REPO.md](PACKAGE_REPO.md), "What joins the base system later").

**Presets:** what an image carries besides the base system.

| Preset | Components | For |
| --- | --- | --- |
| `light` | weather, accessibility, heimdall | The image for everybody. Whoever only clicks Next in the installer has the desktop, a browser, Minos, Saga, the player, the picture viewer and the security tools; everything else is in Agora |
| `minimal` | none | The base system alone |
| `gaming` | steam, dev | |
| `creative` | creative, obsidian, dev | |
| `everything` | steam, weather, proton-pass, proton-vpn, accessibility, creative, vscode, containers, flatpak, sarina, heimdall, dev | My own setup |

An install keeps what its image carries, but for what stands on the installer's Optional software page without a tick. So
the preset decides what comes with Next alone. Of the `light` ones, Heimdall is on that page with its tick, and the screen
reader without one: it is on the image for the boot entry with speech, which ticks it. The weather in the top bar is on
every system and isn't asked about. Steam and Sarina are on the page without a tick, since this image doesn't carry them;
ticked, they are downloaded at the first login.

No preset carries `base-devel`: the first build (an AUR app in Agora, or a component built from its recipe by
`labyrinth-apps`) installs it. Spotify is in no preset and Obsidian only in `creative`: neither is part of the OS, and
Agora installs both.

Limbo is not a component: it and its runtime (QEMU, libvirt, UEFI firmware, a TPM for Windows guests, dnsmasq, nftables,
libisoburn, waypipe; about 242 MiB) are in the base system, on every install and in every preset, since the quarantine, risky files and apps,
Settings > Security > Limbo and Heimdall's held-malware analysis depend on it. `limbo doctor` says what is missing. Only on
other distributions is Limbo optional.

## Software that only lists Fedora or Debian

Most of that is a packaging format, not a real incompatibility: a `.rpm` or `.deb` is an
archive around binaries that usually run fine on Arch. Options, best first:

1. **Arch's own repo or the AUR.** Check there first; for example `code`, `obsidian`,
   `spotify-launcher` and `steam` are in Arch's repo.
2. **Repackage the vendor's official file with a pinned PKGBUILD.** Download the vendor's
   file, check its published hash, install its contents. Works when the app is a
   self-contained binary. The AUR's `-bin` packages for Proton Pass and VS Code do exactly
   this, and Agora keeps them updated.
3. **Flatpak** (component `flatpak`): a distro-neutral format; many apps publish on Flathub.
4. **Distrobox** (component `containers`): a real Fedora or Debian environment running
   inside your desktop. Apps from it can be exported to the app menu and share your home
   folder. `--nvidia` passes the GPU driver in. This is the closest thing to "running Fedora
   apps in Arch": it is not Fedora's package system on the host, it is a container.
   GPU-heavy apps (games, CAD) belong on the host, not in a container.

Not recommended: converting packages with tools like `alien` (not in Arch's repos),
installing `rpm` or `dpkg` to unpack and scatter files over the system, or mixing Fedora's
repos into pacman. They tend to break on library versions, and uninstalling leaves a mess.

## Two ways to use them

- **On an installed system:** Agora, or `labyrinth-apps list | info ID | install ID... | remove ID...`
  (add `--dry-run` to see the commands). It uses pacman (Labyrinth's signed repository for its own
  software), yay for the AUR packages (Proton Pass, Proton Mail, VS Code: yay shows each build file
  and asks first), and makepkg for a recipe only when the repository cannot be reached. It needs the
  network and the administrator password. Removing takes a component's packages except those another installed component
  lists and those of the base system.
- **The same program under another name** (`installed_as` in components.json: a package name mapped to the names that stand
  in for it): when the component's package is missing and one of them is installed, the component counts as installed,
  nothing is installed over it, and removing the component removes the one that is there. Proton Pass uses it: CachyOS
  packages `proton-pass`, which conflicts with the AUR's `proton-pass-bin`. So does Steam: `proton-cachyos` is only a name now
  that `proton-cachyos-native` and `proton-cachyos-slr` provide, and pacman lists an installed package by its own name.
- **The right graphics driver at once** (`vulkan_driver_for` in components.json: the package that needs one). Steam asks pacman
  for any 32-bit Vulkan driver, and pacman takes the first in its lists, `lib32-mesa-git`, a development version. So
  `labyrinth-apps` names the drivers for this computer's chips with it: `lib32-nvidia-utils`, `lib32-vulkan-radeon`,
  `lib32-vulkan-intel`; nouveau's where NVIDIA's own driver is not installed; `vulkan-swrast`, where the processor draws, without
  such a chip, as in a virtual machine. Where another package stands in for the 64-bit driver (`mesa-git`,
  `nvidia-580xx-utils`), it is that one's own 32-bit part. A system that got Steam before that has `lib32-mesa-git`: its user is
  asked once, in a notification, whether the stable driver shall take its place (`labyrinth-stable-driver`). After a yes and the
  password the system is updated and the driver changed, in one transaction of pacman's. Nobody is asked where `mesa-git` is the
  64-bit driver too, or where `lib32-mesa-git` was installed by its name.
- **And that driver gone with it.** Removing Steam takes the 32-bit graphics drivers along, whichever chips they are for: they were
  installed by their names, and pacman would refuse the whole removal, since most of them need the Vulkan loader that goes with
  Steam. `labyrinth-apps` first asks pacman what would go. All the 32-bit graphics stay when another program needs 32-bit Vulkan
  or lists any of them as optional (Lutris); with one that needs only 32-bit OpenGL, the parts for Vulkan alone go. The 64-bit
  drivers always stay. What stays of the component is named (`kept: lib32-vulkan-icd-loader (other software here uses it)`).
  Where pacman would take something that is to stay, as a dependency nobody needs any more, it is told each package that goes
  (`pacman -R` in place of `-Rs`). When something needs Steam itself, nothing is removed and pacman says what it is.
- **A package two components list** stays while one of them is installed: removing the screen reader (`accessibility`) keeps
  eSpeak NG when Sarina is there, as the installer does when the screen reader is unticked and Sarina ticked.
- **When building an ISO:** `scripts/gen-packages.py --preset everything` (or
  `--preset light`, or `--components steam,obsidian`) writes `profile/packages.x86_64`
  from `profile/packages.base` plus the chosen components. Choosing at build time puts
  the software on the ISO, so the install works offline. The committed file is the
  `everything` preset, which is what your ISO would be; `python tests/test_labyrinth_apps.py`
  fails if the committed file goes stale. `LABYRINTH_PRESET=light scripts/build.sh` builds the image for everybody from
  the same profile, and puts the preset into its name.

## Choosing at install time

The installer's **Optional software** page (`/usr/share/labyrinth/installer-extras.json`) offers Sarina and Heimdall under "AI
and security", Steam under "Games", the device components under "Devices", each ticked when such a USB device is plugged in,
and a laptop's under "This laptop", ticked by what the computer is (`chosen_if_machine`: processor maker, battery, tablet-mode
switch, a path that must not or must exist) or by the exact reader (`chosen_if_usb` with vendor:product). `chosen_if_machine`
may be a list of rules of which any one will do: Firmware updates (fwupd) is ticked on a laptop or with a Thunderbolt
controller, and by the fingerprint readers whose firmware fwupd updates. The screen reader, under "Accessibility", is ticked
when the stick was started with its boot entry with speech (`chosen_if_cmdline`: `accessibility=on` on the live system's
kernel command line). The font for Japanese, Chinese and Korean, under "Languages", is ticked while the language or the
keyboard chosen in the installer is one of theirs (`chosen_if_language`). Where a maker also makes other things, its id counts only for its kind of device (`usb_kind`, read from
the device's USB interfaces): Logitech and Corsair for keyboards and mice, the gaming-mouse makers for mice (plus the exact
mice libratbag supports from smaller makers), HP for printers, Microsoft for Xbox controllers. So a Corsair fan controller
does not tick ckb-next, and a HyperX mouse (HP's vendor id) does not tick HPLIP. HP scanners without a printer part are not
ticked; Agora has HPLIP for them. What the medium does not carry is installed at the first login, online
(`labyrinth-first-components`). Its **Browsers** page (`installer-browsers.json`) does the same for browsers.

An install with no internet at all works from the medium alone. A browser that is not on it is left for Agora with a warning, and
chosen parts wait in the first-login list. `labyrinth-first-components` is a user unit that runs at sign-in and again whenever
the computer comes online (Yggdrasil's `yggdrasil-online.target`, which NetworkManager's dispatcher starts). So an offline
install gets them as soon as there is a connection, not only at the next login. After a failed install it waits for the next
login, so a reconnect does not bring up the password box again. A session that does not start `graphical-session.target`
(`startx`, a window manager by itself) is not asked: there `labyrinth-apps install ID` installs them.

It asks for the password and says when it is done; the work itself is a system service (`labyrinth-first-install.service`),
because a new system's first install updates the whole system, and a sign-out must not end that half-way. The top bar shows
the download and then how many packages are done. A restart, a shutdown and sleep are held back while pacman changes
packages, in this update and in every other (`labyrinth-package-hold`, [CONTRACTS.md](CONTRACTS.md)). What has to be built
from the AUR (`razer`, `on-screen-keyboard`) follows in the session, on the updated system, and asks for the password once
more, also when another component could not be installed. The list goes when everything is in. A component whose packages are
there and whose set-up may be missing (the update was cut, or the set-up failed) still counts as open; what `labyrinth-apps
setup` has finished meanwhile, for instance through Agora, goes off the list. Nobody is asked without end, though: at the
third sign-in that ends without a password or with a failure, also one that comes after the sign-out (a sign-out with a
password box still open is one too, and a restart while a part is being built; a sign-out or a restart while the others are
being installed is not, nor is a password given when the shutdown has begun), the last notifications name what is missing: Agora for
what is not installed, and `run0 labyrinth-apps setup ID` for each set-up. Then the list goes as well. When nobody can have
seen them, because the desktop ended first or did not show them, they come at the next sign-in instead. A session in which
nothing can ask for a password (no polkit agent runs, also not a little later) is none of the three: a notification names the
command for a terminal, and the next sign-in asks again. When the number of sign-ins cannot be written down, nobody is asked, and the last notifications say that too. The set-up is never
finished without the password: the list is the user's own file, which any of their programs can write.

## Device software later, by itself

A computer installed offline, or with a device's software switched off, is offered it later. Yggdrasil's
`yggdrasil-device-offers` reads the same `installer-extras.json` (`devices` in `labyrinth-packages.conf`), so the device list
stays in one place. It looks at sign-in, when a USB device is plugged in, and when the computer comes online, and only offers
when online. One notification names what is missing for this computer's devices:

- **Install**: `labyrinth-apps install ...` through Agora's password box, which asks once: a component's setup commands,
  groups and services are one step (`labyrinth-apps setup ID...`, run by Agora's root helper), and the whole install runs
  under the password box's broker, so labyrinth-apps and the yay it starts ask as one program;
- **Don't ask again**;
- closing it means not now (asked again next session).

Nothing installs without the click. Nothing polls or keeps running: udev, the dispatcher and the session start a short user
service. See Yggdrasil's `packages/device-offers/README.md`.

## How much each adds

What each component adds to a computer installed with the base system (`profile/packages.base`, without the live medium's
own packages, which the install removes): the installed size of its packages and of their dependencies that the base system
does not already have, from the repositories' own figures (pacman's installed size in the sync databases of CachyOS, Arch and
Labyrinth, in pacman.conf's order; a dependency that several packages provide counts as the first one). The figures are from
December 2026; packages change size with their updates. Components share dependencies (`sarina` and `reverse-engineering`
are nearly the same list), so two together add less than their sum. A component that only builds from the AUR shows its
size once it is built.

| Component | Adds | Packages |
| --- | --- | --- |
| `steam` | 2.3 GiB | 126 |
| `kairos` | 995 KiB | 1 |
| `frame-generation` | 235 MiB | 17 |
| `spotify` | 21 MiB | 10 |
| `obsidian` | 363 MiB | 5 |
| `vscode` | built from the AUR (visual-studio-code-bin) | |
| `weather` | 3.0 MiB | 1 |
| `proton-pass` | built from the AUR (proton-pass-bin) | |
| `proton-mail` | 342 MiB | 5 |
| `proton-vpn` | 802 MiB | 72 |
| `accessibility` | 133 MiB | 34 |
| `creative` | 815 MiB | 59 |
| `reverse-engineering` | 596 MiB | 13 |
| `local-ai` | 6.1 GiB | 6 |
| `containers` | 281 MiB | 14 |
| `flatpak` | 103 MiB | 24 |
| `sarina` | 634 MiB | 17 |
| `daedalus-cad` | 48 MiB | 1 |
| `icarus` | 39 MiB | 1 |
| `heimdall` | 193 MiB | 6 |
| `dev` | 162 MiB | 23 |
| `coolercontrol` | 567 MiB | 32 |
| `openrgb` | 96 MiB | 10 |
| `ckb-next` | 98 MiB | 13 |
| `logitech` | 14 MiB | 9 |
| `gaming-mice` | 15 MiB | 5 |
| `hp-printers` | 49 MiB | 3 |
| `east-asian-fonts` | 299 MiB | 1 |
| `fingerprint` | 3.6 MiB | 3 |
| `firmware-updates` | 21 MiB | 4 |
| `thunderbolt` | 487 KiB | 1 |
| `thermald` | 1.5 MiB | 2 |
| `on-screen-keyboard` | built from the AUR (wvkbd) | |
| `razer` | 1.3 GiB (and input-remapper-bin from the AUR) | 28 |
| `waydroid` | 12 MiB | 8 |
| `agent-usage` | 535 KiB | 1 |
| `proton-lumo` | built from the AUR (lumo-bin) | |
| `proton-meet` | built from the AUR (proton-meet-bin) | |
| `proton-mail-bridge` | 291 MiB | 19 |
| `proton-pass-cli` | built from the AUR (proton-pass-cli-bin) | |
| `standard-notes` | built from the AUR (standardnotes-bin) | |
| `proton-authenticator` | 14 MiB (and proton-authenticator-bin from the AUR) | 1 |
| `timer` | 455 KiB | 1 |
| `health-mode` | 528 KiB | 1 |
| `browser-warm` | 463 KiB | 1 |
| `controllers` | 524 KiB | 1 |
| `xbox-controllers` | 1.3 GiB | 18 |
| `xbox-wireless-adapter` | 1.3 GiB | 19 |
| `game-2048` | 20 MiB | 1 |
| `sudoku` | 19 MiB | 1 |

## Known limitations

- The sizes are worked out from the repositories' figures, not read from an installed computer, and the AUR-only components
  have none until they are built.
- Distrobox containers are not tested on Labyrinth.
