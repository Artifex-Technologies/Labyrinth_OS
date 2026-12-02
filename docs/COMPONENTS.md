# Optional components

Labyrinth ships a base system and a list of **components**: software that is yours to
choose, so someone else's install need not carry what you use. The list is
`profile/airootfs/usr/share/labyrinth/components.json`. Agora installs them (`labyrinth-apps`); a component whose
software Labyrinth builds comes from Labyrinth's signed package repository ([PACKAGE_REPO.md](PACKAGE_REPO.md)), and is built on
the machine only when that cannot be reached.

| Component | What it is | Notes |
| --- | --- | --- |
| `steam` | Steam, Valve's Proton, Proton-CachyOS, umu, GameMode, MangoHud, and the 32-bit Vulkan driver for this computer's graphics chips (`labyrinth-hardware-setup` after the install; no system Wine: Proton has its own) | `proton-cachyos` is not in Arch's repos (CachyOS's) and not on the ISO: the installer offers Steam (ticked when the medium carries it) and Proton-CachyOS is downloaded at the first login. ProtonUp-Qt and Protontricks are Agora apps (Play > Games): Protontricks brings winetricks and Wine (about 600 MB), which most players never need |
| `spotify` | `spotify-launcher`, which downloads Spotify's own client | Spotify's [Linux page](https://www.spotify.com/us/download/linux/) offers only Snap and a Debian repo and says Linux is "not a platform that we actively support". `spotify-launcher` is Arch's way to run that same official client without Snap |
| `obsidian` | Obsidian, from Arch's repo | Proprietary, free for personal use |
| `weather` | Labyrinth's multi-model weather engine and its hourly recording timer (see [WEATHER.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/WEATHER.md)) | Optional: the bar's weather slot hides itself when it is not installed |
| `vscode` | Microsoft's official VS Code, from the AUR's `visual-studio-code-bin` (Microsoft's own release, downloaded from Microsoft; Agora's updates keep it current) | Microsoft's licence does not allow passing it on, so it is not in Labyrinth's repository. Arch's `code` is the open-source build with a different marketplace; the two conflict |
| `containers` | Podman + Distrobox: Fedora/Debian/Ubuntu userlands whose apps show up in the app menu | See below |
| `flatpak` | Flatpak (Flathub) | See below |
| `proton-drive` | rclone + FUSE, mount service, `minos-cloud` links | No official Linux client exists |
| `proton-pass` | Proton Pass, from the AUR's `proton-pass-bin` (Proton's own release) | Agora's updates keep it current. CachyOS's own build (`proton-pass`, which conflicts with it) counts as installed when it is there (`installed_as`) |
| `proton-mail` | Proton Mail (and Calendar), from the AUR's `proton-mail-bin` | Bridge for other mail programs: `protonmail-bridge` (Arch) |
| `proton-mail-bridge` | Proton Mail Bridge, from Arch's repository (`protonmail-bridge`) | Proton Mail in Thunderbird and other mail programs; paid plans |
| `proton-lumo` | Lumo, Proton's AI assistant, from the AUR's `lumo-bin` (Proton's own release) | A window on Proton's service; nothing of it runs on this computer |
| `proton-meet` | Proton Meet, from the AUR's `proton-meet-bin` (Proton's own release) | Encrypted video calls |
| `proton-pass-cli` | Proton's `pass-cli`, from the AUR's `proton-pass-cli-bin` (Proton's own release) | Proton Pass from scripts and terminals |
| `standard-notes` | Standard Notes, from the AUR's `standardnotes-bin` (the app's own release) | A Proton company since 2024; its own accounts |
| `creative` | Darktable and OBS Studio | Krita, GIMP, Ardour and more are in Agora one by one |
| `virtualization` | QEMU, libvirt, UEFI firmware, dnsmasq, nftables (for Limbo) | |
| `dev` | Node.js, npm, jq, the GitHub CLI, pip, fd, bubblewrap and socat: what Claude Code and most command-line development want (git is in the base system) | See [CLAUDE_CODE.md](CLAUDE_CODE.md); on in every preset except `minimal` |
| `sarina` | Sarina, with her reverse-engineering tools (Java for Ghidra, Node for REA, bubblewrap, binutils) | Optional; the installer offers her |
| `heimdall` | Heimdall, with ClamAV (its malware scanning) and ClamAV's signature updates | Optional; the installer offers it. It dissects malware inside Limbo's sealed guest, not on the host. The private microphone is not part of it: `heimdall-private-mic-git` is in the base system, on every install ([LOCATION_SOUNDS.md](LOCATION_SOUNDS.md)). So is `heimdall-multilink-git`, several internet connections at once, off until switched on in Settings > Wi-Fi & Network (Heimdall's `docs/MULTILINK.md`). `heimdall-yara-check-git` (YARA-X's check of rule drafts) is in the package repository only, not on the ISO: Heimdall works without it |
| `kairos` | Kairos, Labyrinth's own frame generation (preview; `labyrinth-framegen` until 2026-11-07): a Vulkan layer for 64- and 32-bit games and its launcher | Settings > Games chooses games and 2x/3x/4x |
| `frame-generation` | lsfg-vk (Lossless Scaling's frame generation), from its source in the AUR | Needs Lossless Scaling from Steam; CC BY-NC-ND, so not part of Labyrinth itself |
| `daedalus-cad` | Daedalus CAD, Artifex's SketchUp-style modeler | From the package repository |
| `icarus` | Icarus, Artifex's vehicle diagnostics and tuning app (OBD adapters, trouble codes, live data, ECU maps) | From the package repository; brings a udev rule (uaccess) for tuners with no Linux driver of their own. No emissions deletes, no immobilizer or odometer changes |
| Devices: `logitech`, `gaming-mice`, `razer`, `ckb-next`, `xbox-controllers`, `hp-printers` | Solaar; Piper + libratbag; OpenRazer; ckb-next (Corsair); xpadneo; HPLIP | Not on the ISO: the installer offers them (ticked when such a USB device is plugged in) and installs them at the first login. Razer and xpadneo bring dkms and both kernels' headers, which only drivers built on the machine need |
| This laptop: `fingerprint`, `thermald`, `on-screen-keyboard` | fprintd + libfprint; thermald; wvkbd (AUR) | Not on the ISO. Ticked by the hardware: a fingerprint reader libfprint supports (by exact USB id), an Intel laptop whose firmware does not run the cooling itself (not a ThinkPad with DYTC: thermald stops there), a tablet-mode switch. Installing fprintd changes nothing in PAM; fingerprint for sudo is a switch in Settings > Users, off until I turn it on. See HARDWARE.md |
| `local-ai` | Ollama for Sarina (CUDA on NVIDIA, Vulkan otherwise), with Labyrinth's settings for it (`labyrinth-ollama-tuning`) | Not in the image (~6 GB with CUDA); Sarina offers to install it on first use. Competes with games for GPU memory |

**Not a component: the reading fonts.** Atkinson Hyperlegible, Atkinson Hyperlegible Next and Mono, Lexend, OpenDyslexic and
OpenDyslexic Mono are in the base system on every install (about 1.5 MB together), so the installer's Font page and Settings >
Appearance > Font can offer them offline; Yggdrasil's Settings and theme packages depend on them, so updates bring them to
older installs too. Atkinson Hyperlegible and its Mono are the default. Five of them are built in this repository ([PACKAGE_REPO.md](PACKAGE_REPO.md)).

**Presets:** `minimal` (nothing extra), `gaming` (steam), `creative` (creative +
obsidian), `full` (everything but Sarina: the release ISO for other people, where Sarina, the reverse-engineering tools and
the local AI stay downloads), `everything` (all of the above including weather and Sarina; your own setup). No preset carries
`base-devel`: the first build (an AUR app in Agora, or a component built from its recipe by `labyrinth-apps`) installs it. Spotify is in no preset and Obsidian only in
`creative` (2026-11-13): neither is part of the OS, and Agora installs both.

## Software that only lists Fedora or Debian

Most of that is a packaging format, not a real incompatibility: a `.rpm` or `.deb` is an
archive around binaries that usually run fine on Arch. Options, best first:

1. **Arch's own repo or the AUR.** Check there first; for example `code`, `obsidian`,
   `spotify-launcher` and `steam` are in Arch's repo.
2. **Repackage the vendor's official file with a pinned PKGBUILD.** Download the vendor's
   file, check its published hash, install its contents. Works when the app is a
   self-contained binary. (Proton Pass and VS Code were done this way; the AUR's `-bin`
   packages now do the same, with updates through Agora.)
3. **Flatpak** (component `flatpak`): a distro-neutral format; many apps publish on Flathub.
4. **Distrobox** (component `containers`): a real Fedora or Debian environment running
   inside your desktop. Apps from it can be exported to the app menu and share your home
   folder. `--nvidia` passes the GPU driver in. This is the closest thing to "running Fedora
   apps in Arch": it is not Fedora's package system on the host, it is a container.
   Not tested here; GPU-heavy apps (games, CAD) belong on the host, not in a container.

Not recommended: converting packages with tools like `alien` (not in Arch's repos),
installing `rpm` or `dpkg` to unpack and scatter files over the system, or mixing Fedora's
repos into pacman. They tend to break on library versions, and uninstalling leaves a mess.

## Two ways to use them

- **On an installed system:** Agora, or `labyrinth-apps list | info ID | install ID... | remove ID...`
  (add `--dry-run` to see the commands). It uses pacman (Labyrinth's signed repository for its own
  software), yay for the AUR packages (Proton Pass, Proton Mail, VS Code: yay shows each build file
  and asks first), and makepkg for a recipe only when the repository cannot be reached. It needs the
  network and the administrator password.
- **The same program under another name** (`installed_as` in components.json: a package name mapped to the names that stand
  in for it): when the component's package is missing and one of them is installed, the component counts as installed,
  nothing is installed over it, and removing the component removes the one that is there. Proton Pass has it since
  2026-12-01: CachyOS packages `proton-pass`, which conflicts with the AUR's `proton-pass-bin`, so the install failed on a
  computer that had the CachyOS one.
- **When building an ISO:** `scripts/gen-packages.py --preset everything` (or
  `--preset minimal`, or `--components steam,obsidian`) writes `profile/packages.x86_64`
  from `profile/packages.base` plus the chosen components. Choosing at build time puts
  the software on the ISO, so the install works offline. The committed file is the
  `everything` preset, which is what your ISO would be; `python tests/test_labyrinth_apps.py`
  fails if the committed file goes stale.

## Choosing at install time

The installer's **Optional software** page (`/usr/share/labyrinth/installer-extras.json`) offers Sarina and Heimdall under "AI
and security", the device components under "Devices", each ticked when such a USB device is plugged in, and a laptop's under
"This laptop", ticked by what the computer is (`chosen_if_machine`: processor maker, battery, tablet-mode switch) or by the
exact reader (`chosen_if_usb` with vendor:product). Where a maker also makes other things, its id counts only for its kind of device
(`usb_kind`, read from the device's USB interfaces): Logitech and Corsair for keyboards and mice, the gaming-mouse makers for mice
(plus the exact mice libratbag supports from smaller makers), HP for printers, Microsoft for Xbox controllers. So a Corsair fan
controller does not tick ckb-next, and a HyperX mouse (HP's vendor id) does not tick HPLIP. HP scanners without a printer part are
not ticked; Agora has HPLIP for them. What the medium
does not carry is installed at the first login, online (`labyrinth-first-components`). Its **Browsers** page
(`installer-browsers.json`) does the same for browsers.

An install with no internet at all works from the medium alone. A browser that is not on it is left for Agora with a warning, and
chosen parts wait in the first-login list. `labyrinth-first-components` (a user unit since 2026-11-13, was an autostart entry) runs
at sign-in and again whenever the computer comes online (Yggdrasil's `yggdrasil-online.target`, which NetworkManager's dispatcher
starts). So an offline install gets them as soon as there is a connection, not only at the next login. After a failed install it
waits for the next login, so a reconnect does not bring up the password box again.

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

## Known limitations

- Sizes are not listed: none has been measured.
