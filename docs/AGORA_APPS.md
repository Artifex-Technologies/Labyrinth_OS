# Apps in Agora

Agora is the app store of Labyrinth OS ([Yggdrasil's MARKETPLACE.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/MARKETPLACE.md)).
This page lists everything it offers on Labyrinth, grouped as Agora groups it, from its catalog
(`profile/airootfs/usr/share/labyrinth/agora/catalog.json`) and the optional components (`components.json`,
[COMPONENTS.md](COMPONENTS.md)). The apps that come with the desktop are on Yggdrasil's
[built-in apps](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/APPS.md) page.

<img src="https://raw.githubusercontent.com/Artifex-Technologies/Yggdrasil/main/assets/screenshots/marketplace.png" width="640" alt="Agora">

**Install** is the name Agora installs: a package from Arch's or CachyOS's repositories (`sudo pacman -S NAME` does the
same), a package from the AUR (`yay -S NAME`), or a Labyrinth component (`labyrinth-apps install ID`, which also sets the
component up). Many apps also have a Flathub version, which Agora offers once the Flatpak component is installed. Every app
is in exactly one place below; `tests/test_agora_apps_doc.py` fails when this page and the catalog disagree.

## Artifex apps

Made by Artifex, the makers of Labyrinth OS, and built from their own repositories.

| App | What it is | Install | Picture |
| --- | --- | --- | --- |
| **Daedalus CAD** | SketchUp-style 3D modeling and CAD, with sheet metal; opens SketchUp files, saves STEP ([repository](https://github.com/Artifex-Technologies/Daedalus_CAD)) | `daedalus-cad` (component) | <img src="https://raw.githubusercontent.com/Artifex-Technologies/Daedalus_CAD/main/docs/images/house.png" width="320" alt="A house drawn in Daedalus CAD"> |
| **Icarus** | Vehicle diagnostics and tuning ([repository](https://github.com/Artifex-Technologies/Icarus)) | `icarus` (component) | <img src="https://raw.githubusercontent.com/Artifex-Technologies/Icarus/main/docs/screenshots/vehicle.png" width="320" alt="Icarus, the vehicle page"> |
| **Boreas** | The weather, the northern lights tonight, and a map of them with the clouds; "Weather" in the menus ([repository](https://github.com/Artifex-Technologies/Boreas)) | `boreas` (component) | <img src="https://raw.githubusercontent.com/Artifex-Technologies/Boreas/main/docs/screenshots/aurora.png" width="320" alt="Boreas, the Aurora page"> |
| **Kairos frame generation** | More frames in your games: a Vulkan layer, chosen per game in Settings > Games (a preview; [repository](https://github.com/Artifex-Technologies/Kairos)) | `kairos` (component) | <img src="https://raw.githubusercontent.com/Artifex-Technologies/Yggdrasil/main/assets/screenshots/settings-games.png" width="320" alt="Settings > Games: frame generation per game at the bottom"> |
| **Sarina** | A local AI assistant that runs on your computer; nothing leaves it ([repository](https://github.com/Artifex-Technologies/Sarina)) | `sarina` (component) | <img src="https://raw.githubusercontent.com/Artifex-Technologies/Yggdrasil/main/assets/screenshots/settings-assistant.png" width="320" alt="Settings > Sarina"> |
| **Heimdall** | Watches your computer for threats, with or without Sarina ([repository](https://github.com/Artifex-Technologies/Heimdall)) | `heimdall` (component) | <img src="https://raw.githubusercontent.com/Artifex-Technologies/Yggdrasil/main/assets/screenshots/settings-security.png" width="320" alt="Settings > Security: Heimdall's state at the top, Limbo under Sandboxes"> |
| **Limbo** | Disposable virtual machines for untrusted apps and files; on every install, so Agora shows it as included ([repository](https://github.com/Artifex-Technologies/Limbo)) | `limbo-git` | <img src="https://raw.githubusercontent.com/Artifex-Technologies/Yggdrasil/main/assets/screenshots/settings-security.png" width="320" alt="Settings > Security: Heimdall's state at the top, Limbo under Sandboxes"> |
| **Notes** | Saga: plain text and Markdown in tabs, kept as you type; Markdown files formatted, Ctrl+E for the source | `saga-git` | <img src="https://raw.githubusercontent.com/Artifex-Technologies/Saga/main/docs/screenshots/notes.png" width="320" alt="Notes"> |
| **2048** | Slide and merge tiles to reach 2048 | `game-2048` (component) |  |
| **Sudoku** | Classic puzzles and a survival challenge | `sudoku` (component) |  |

## Create

| App | What it is | Install |
| --- | --- | --- |
| **Krita** | Digital painting and illustration | `krita` |
| **GIMP** | Photo editing and image manipulation | `gimp` |
| **Inkscape** | Vector graphics | `inkscape` |
| **Blender** | 3D modeling, animation, and rendering | `blender` |
| **darktable** | Raw photo editing | `darktable` |
| **OBS Studio** | Recording and streaming | `obs-studio` |
| **HandBrake** | Video converter | `handbrake` |
| **Audacity** | Audio recording and editing | `audacity` |
| **Ardour** | Digital audio workstation | `ardour` |
| **LMMS** | Music production | `lmms` |
| **FreeCAD** | Parametric 3D CAD | `freecad` |
| **KiCad** | Electronics design | `kicad` |
| **Godot Engine** | Game engine | `godot` |
| **ArtCraft** | AI pictures and video; records how you use it, and Agora says so and asks before it installs it (ArtCraft) | `artcraft-bin` (AUR) |
| **DesignCraft** | Page layout and publishing (ArtCraft) | `designcraft-bin` (AUR) |
| **VectorCraft** | Vector illustration (ArtCraft) | `vectorcraft-bin` (AUR) |
| **PhotoCraft** | Photo editing (ArtCraft) | `photocraft-bin` (AUR) |
| **LightCraft** | Photo library and raw development (ArtCraft) | `lightcraft-bin` (AUR) |
| **FilmCraft** | Video editing (ArtCraft) | `filmcraft-bin` (AUR) |
| **EffectCraft** | Motion graphics and effects (ArtCraft) | `effectcraft-bin` (AUR) |
| **SoundCraft** | Audio production (ArtCraft) | `soundcraft-bin` (AUR) |
| **CADCraft** | CAD (ArtCraft) | `cadcraft-bin` (AUR) |
| **TextureCraft** | 3D texture painting (ArtCraft) | `texturecraft-bin` (AUR) |
| **MaterialCraft** | 3D material design (ArtCraft) | `materialcraft-bin` (AUR) |
| **FigCraft** | Interface design (ArtCraft) | `figcraft` (AUR) |
| **AniCraft** | 2D animation (ArtCraft) | `anicraft-bin` (AUR) |
| **FontCraft** | Font manager (ArtCraft) | `fontcraft-bin` (AUR) |
| **ArtCraft Launcher** | All ArtCraft apps in one place | `artcraft-launcher-bin` (AUR) |

## Work

| App | What it is | Install |
| --- | --- | --- |
| **LibreOffice** | Office suite | `libreoffice-fresh` |
| **PdfCraft** | PDF editing (ArtCraft) | `pdfcraft-bin` (AUR) |
| **WordCraft** | Word processing (ArtCraft) | `wordcraft-bin` (AUR) |
| **GridCraft** | Spreadsheets (ArtCraft) | `gridcraft-bin` (AUR) |
| **DeckCraft** | Presentations (ArtCraft) | `deckcraft-bin` (AUR) |
| **Obsidian** | Notes that link together | `obsidian` (component) |
| **Thunderbird** | Email, calendar, and contacts | `thunderbird` |
| **Proton Mail Bridge** | Use Proton Mail in Thunderbird and other mail apps | `proton-mail-bridge` (component) |
| **Proton Pass command line** | Vaults and secrets in the terminal | `proton-pass-cli` (component) |
| **Standard Notes** | Encrypted notes, part of Proton | `standard-notes` (component) |
| **Proton Mail** | Encrypted email and calendar | `proton-mail` (component) |
| **Proton Pass** | Password manager | `proton-pass` (component) |
| **KeePassXC** | Offline password manager | `keepassxc` |
| **Proton VPN** | VPN | `proton-vpn` (component) |
| **Tor** | Anonymous network service | `tor` `torsocks` |
| **Joplin** | Notes and to-dos | `joplin-desktop` (AUR) |

## Develop

| App | What it is | Install |
| --- | --- | --- |
| **Lumo** | Proton's private AI assistant | `proton-lumo` (component) |
| **Visual Studio Code** | Code editor | `vscode` (component) |
| **Grok Build** | Code editor with AI agents, formerly Cursor | `cursor-bin` |
| **Neovim** | Modal text editor | `neovim` |
| **lazygit** | Git in the terminal | `lazygit` |
| **GitHub CLI** | GitHub in the terminal | `github-cli` |
| **Docker** | Containers | `docker` `docker-compose` |
| **Podman** | Containers without a daemon | `podman` |
| **Virtual Machine Manager** | Virtual machines | `virt-manager` |
| **Local AI models** | Run AI on your computer | `local-ai` (component) |
| **Claude** | Anthropic's assistant: Chat, Cowork, and Code | `claude-desktop` (AUR) |
| **Craft Anything** | Build your own version of an app with AI (ArtCraft) | `craft-anything-bin` (AUR) |

## Internet

| App | What it is | Install |
| --- | --- | --- |
| **Proton Meet** | Encrypted video calls | `proton-meet` (component) |
| **Vivaldi** | Web browser | `vivaldi` |
| **Firefox** | Web browser | `firefox` |
| **Brave** | Blocks ads and trackers | `brave-bin` |
| **LibreWolf** | Firefox, hardened for privacy | `librewolf` |
| **Mullvad Browser** | Tor Browser's privacy, without Tor | `mullvad-browser-bin` |
| **Waterfox** | An independent Firefox-based browser | `waterfox-bin` |
| **Tor Browser** | Private web browser | `torbrowser-launcher` |
| **Discord** | Chat | `discord` |
| **Element** | Matrix chat | `element-desktop` |
| **qBittorrent** | Torrent client | `qbittorrent` |
| **Deluge** | Torrent client | `deluge-gtk` |
| **BoltTorrent** | Torrent client | `bolttorrent` |

## Play

| App | What it is | Install |
| --- | --- | --- |
| **Steam and Proton** | Games from Steam | `steam` (component) |
| **Lossless Scaling frame generation** | Lossless Scaling for Linux games (lsfg-vk) | `frame-generation` (component) |
| **Lutris** | All your games in one place | `lutris` |
| **ProtonUp-Qt** | More Proton versions for Steam and Lutris | `protonup-qt` |
| **Protontricks** | Fixes for Steam games that use Proton | `protontricks` |
| **Heroic Games Launcher** | Epic, GOG, and Amazon games | `heroic-games-launcher-bin` (AUR) |
| **RetroArch** | Classic console games | `retroarch` |
| **Prism Launcher** | Minecraft launcher | `prismlauncher` |
| **SuperTuxKart** | Kart racing | `supertuxkart` |
| **0 A.D.** | Ancient warfare strategy | `0ad` |
| **Spotify** | Music streaming | `spotify` (component) |
| **VLC** | Media player | `vlc` |
| **mpv** | Minimal video player | `mpv` |
| **CoolerControl** | Fan curves and AIO coolers | `coolercontrol` (component) |
| **OpenRGB** | RGB lighting for many brands | `openrgb` (component) |
| **Corsair keyboards and mice** | Lighting and macros (ckb-next) | `ckb-next` (component) |
| **Gaming mice** | Buttons, DPI, and lights (Piper) | `gaming-mice` (component) |
| **Razer keyboards and mice** | Lighting, DPI, and extra buttons | `razer` (component) |
| **Xbox and 8BitDo controllers** | Xbox-mode controllers over Bluetooth (xpadneo) | `xbox-controllers` (component) |
| **Xbox Wireless Adapter** | Controllers and headsets on Microsoft's USB adapter (xone; its firmware is not free software) | `xbox-wireless-adapter` (component) |

## Security

| App | What it is | Install |
| --- | --- | --- |
| **ClamAV** | Malware scanner | `clamav` |

## Utilities

| App | What it is | Install |
| --- | --- | --- |
| **btop** | Resource monitor | `btop` |
| **GParted** | Partition editor | `gparted` |
| **disktree** | See what's using your disk space | `disktree` |
| **Flatpak apps** | Apps from Flathub | `flatpak` (component) |
| **Accessibility tools** | Screen reader, speech, and braille | `accessibility` (component) |
| **Japanese, Chinese, and Korean fonts** | Noto CJK fonts for these languages | `east-asian-fonts` (component) |
| **Text recognition** | Copy text from anywhere on the screen (Win + Shift + T) | `tesseract`, `tesseract-data-eng` |
| **Logitech devices** | Receivers, battery levels, and settings (Solaar) | `logitech` (component) |
| **Fingerprint reader** | Use your fingerprint for sudo | `fingerprint` (component) |
| **Firmware updates** | Updates for your BIOS, docks, and devices | `firmware-updates` (component) |
| **Thunderbolt docks** | Docks and devices over Thunderbolt and USB4 | `thunderbolt` (component) |
| **Intel laptop cooling** | Keeps Intel laptops cool (thermald) | `thermald` (component) |
| **On-screen keyboard** | A keyboard for tablet mode (wvkbd) | `on-screen-keyboard` (component) |
| **HP printers and scanners** | HP's own drivers (HPLIP) | `hp-printers` (component) |
| **Waydroid** | Android apps on Labyrinth | `waydroid` (component) |

## Plugins

Add-ons for the desktop, most of them items in the top bar.

| Add-on | What it does | Install | Picture |
| --- | --- | --- | --- |
| **Weather** | Forecast and rain alerts in the top bar | `weather` (component) |  |
| **Agents** | AI agents and Claude's limits in the top bar | `agent-usage` (component) | <img src="https://raw.githubusercontent.com/Artifex-Technologies/Yggdrasil/main/assets/screenshots/agents.png" width="320" alt="The Agents card in the top bar, with made-up agents"> |
| **Authenticator** | Copy your Proton 2FA codes | `proton-authenticator` (component) |  |
| **Timer** | Countdowns in the top bar | `timer` (component) |  |
| **Health Mode** | Breaks for your eyes and body | `health-mode` (component) |  |
| **Browser warm start** | Open browser windows faster | `browser-warm` (component) |  |
| **Controller support** | Battery, lights, and alerts for game controllers | `controllers` (component) |  |

## Components without their own Agora entry

Installed with `labyrinth-apps install ID`, or through the installer's presets ([COMPONENTS.md](COMPONENTS.md)).

| Component | What it is | Install |
| --- | --- | --- |
| **Creative apps** | Darktable (photo) and OBS Studio (video recording and streaming) | `creative` (component) |
| **Fedora / Debian containers (Distrobox)** | Podman and Distrobox: run a Fedora, Debian or Ubuntu userland inside your desktop, with its apps appearing in the app menu, sharing your home folder | `containers` (component) |
| **Developer tools** | What Claude Code and most command-line development want on the PATH: Node.js and npm (MCP servers run with npx), jq, the GitHub CLI, pip, and bubblewrap and socat (Claude Code's sandbox) | `dev` (component) |
