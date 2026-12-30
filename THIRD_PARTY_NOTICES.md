# Third-party notices

Labyrinth OS's own files (build scripts, settings, helpers, artwork made for it) are under the Mozilla Public License 2.0
([LICENSE](LICENSE)) unless a file or folder says otherwise. The packages it installs keep their own licences. What it includes or
builds on from others is listed here.


- **EdenExplorer** (MIT, mtucciarone): feature set and UX are the specification for
  `packages/minos`. No code is copied yet; if any is, retain its MIT
  copyright notice here.
- **Omarchy** (MIT, David Heinemeier Hansson): desktop model; consumed as upstream
  where possible. Add attribution for any copied configuration.
- **YARA-X** (BSD-3-Clause, VirusTotal): built unmodified from its release source into the `yara-x` package
  (`packages/pkgbuilds/yara-x`); the package installs its licence at `/usr/share/licenses/yara-x/LICENSE`.
- **disktree** (MIT, Tobi Lütke): built unmodified from its release source into the `disktree` package
  (`packages/pkgbuilds/disktree`); the package installs its licence at `/usr/share/licenses/disktree/LICENSE`.
- **BoltTorrent** (GPL-3.0-or-later, Piwqust): the project's own release archive, unmodified, in the `bolttorrent` package
  (`packages/pkgbuilds/bolttorrent`); its source is at https://github.com/Piwqust/BoltTorrent under the version's tag, and the
  package installs its licence, NOTICE and third-party notices in `/usr/share/licenses/bolttorrent/`.
- **systemd** (LGPL-2.1-or-later, the systemd authors): its EFI stub, built from its release source with my patch into the
  `labyrinth-boot-stub` package and part of every unified kernel image an install builds. The recipe names the source and holds
  the patch (`packages/pkgbuilds/labyrinth-boot-stub`); the package installs the licence at
  `/usr/share/licenses/labyrinth-boot-stub/LICENSE.LGPL2.1`.
- **Atkinson Hyperlegible Next and Atkinson Hyperlegible Mono** (SIL OFL 1.1, Braille Institute of America), **Lexend** (SIL OFL
  1.1, The Lexend Project Authors) and **OpenDyslexic** (SIL OFL 1.1, Abbie Gonzalez): packaged unmodified from Google Fonts and
  the OpenDyslexic release (`packages/pkgbuilds/ttf-atkinson-hyperlegible-next`, `ttf-atkinson-hyperlegible-mono`, `ttf-lexend`,
  `otf-opendyslexic`); each package installs its OFL.txt under `/usr/share/licenses/<package>/`.
- **OpenDyslexic Mono** (Bitstream Vera licence; OpenDyslexic is derived from Bitstream Vera Sans), the 2016 release: packaged
  unmodified (`packages/pkgbuilds/otf-opendyslexic-mono`); the licence text, from that release's README, is installed at
  `/usr/share/licenses/otf-opendyslexic-mono/LICENSE`.
- **CachyOS** (GPL-2.0 for linux-cachyos packaging): repos and kernels consumed as
  packages, not forked.
- **archiso** (GPL-3.0-or-later, the archiso authors, Arch Linux): the live medium's boot entry with speech uses its releng
  profile's (archiso 92) `livecd-sound` helper and `asound.conf.in` unchanged, its `livecd-alsa-unmuter.service` changed to
  wait for udev itself instead of pulling in `systemd-udev-settle.service` on every start-up, and its `livecd-talk.service`
  changed to go back to the desktop's console (each unit says what changed at its top):
  `profile/airootfs/usr/local/bin/livecd-sound`, `profile/airootfs/usr/local/share/livecd-sound/`, where the licence text is
  (`LICENSE`), and `profile/airootfs/etc/systemd/system/livecd-*.service`. They stay on the live medium:
  `labyrinth-install-cleanup` removes them from an installed system.
