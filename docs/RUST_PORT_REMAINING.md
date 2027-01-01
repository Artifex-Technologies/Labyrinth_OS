# What of ours is not Rust, and why

My rule: everything of ours that can be Rust is Rust, in the order security, stability, speed. Labyrinth's own programs are
Rust (`packages/tools`, `packages/distress`, `packages/distress-pam`, `packages/publish-repo`), and so is Yggdrasil. Something
stays in another language only where the platform needs it, or where it is tooling run by hand and never shipped. Pacman, the
AUR, the Arch and CachyOS repositories and their tooling (makepkg, mkarchiso, repo-add, pacman-key) are not ours and stay as
they are. Heimdall, Limbo and Sarina say the same for themselves in their own repositories.

This list covers this repository: every file with a `#!` line or a `.sh`/`.py` name, every `install` line of the recipes,
everything under `profile/airootfs`, every `ExecStart`/`Exec=` of the units and D-Bus files, and the pacman hooks and
scriptlets.

## Must stay (the platform needs it)

| What | Language | Why |
| --- | --- | --- |
| Every `PKGBUILD`, `scripts/makepkg.conf`, `scripts/package-version.sh` (sourced by every recipe) | bash | makepkg's format |
| `.install` scriptlets: labyrinth-keyring, labyrinth-sudo-rs, labyrinth-tools, limbo-git and the fonts | sh | pacman runs scriptlets with bash; they call pacman-key, fc-cache, systemctl, visudo (sudo-rs: keeps a system's sudoers readable) and, in labyrinth-tools, `labyrinth-os-release`, `labyrinth-bluetooth-privacy` and `labyrinth-boot-keeper` (`preset`, and `leave` before the package is removed), and on GRUB grub-btrfs' own script once |
| `packages/tools/grub.d/42_labyrinth-snapshots` | sh | one line for grub-mkconfig, which runs the scripts in `/etc/grub.d`; a link to the program could not be switched off alone |
| `packages/tools/grub.d/43_labyrinth-start-once` | sh | the same, for `labyrinth-start-once --grub` |
| `profile/profiledef.sh` | bash | archiso's format |
| `profile/airootfs/etc/profile.d/labyrinth-path.sh` | sh | read by every login shell |
| Pacman hooks (`60-labyrinth-nosuid-*.hook`, `61-labyrinth-proton-perms.hook`, labyrinth-tools' `labyrinth-bluetooth-privacy.hook`, `labyrinth-etc-refresh.hook`, `labyrinth-fwupd-secure-boot.hook`, `labyrinth-fwupd-secure-boot-remove.hook`, `80-labyrinth-uki-preset.hook`, `95-labyrinth-boot-removed.hook`, `96-labyrinth-boot-programs.hook`, `97-labyrinth-fwupd-signed-copy.hook`, `00-labyrinth-boot-mounted.hook`, `00-labyrinth-rollback-hold.hook`, `01-labyrinth-package-hold.hook`, `zzzz-labyrinth-package-hold.hook`, `05-labyrinth-snapshot.hook`, `zz-snapshot-labyrinth.hook` and the four `*-labyrinth-kernel-modules-*.hook`) | pacman's format | each names one program by argv (`chmod`, `labyrinth-bluetooth-privacy`, `labyrinth-etc-refresh`, `labyrinth-fwupd-secure-boot --remove`, `labyrinth-boot-keeper preset`, `labyrinth-package-hold end`, `labyrinth-snapshot pre`, `labyrinth-kernel-modules save`), without a shell; only `labyrinth-boot-keeper hold`, `labyrinth-boot-keeper mounted` and `labyrinth-package-hold begin` run in `sh -c`, so that no other end of them than their exit code 75 stops pacman |
| `/etc/initcpio/post/sbctl`, which `labyrinth-boot-keeper preset` writes | sh (a comment and one command) | mkinitcpio runs what lies in that folder, and a file with the name of sbctl's own keeps that one from running; the comment says so, which a link could not |
| The mkinitcpio hooks (`profile/airootfs/usr/lib/initcpio/install/labyrinth-gpu-firmware`, `labyrinth-kms`, `labyrinth-boot-menu`, `labyrinth-plymouth-font`, `labyrinth-disk-link`, `labyrinth-num-lock`, `labyrinth-plymouth-card`) | bash | mkinitcpio sources its hooks |
| The quiet `fc-match` that `labyrinth-plymouth-font` writes into the start-up image | sh (a shebang and two comment lines) | Plymouth's label-freetype runs it through the image's busybox shell (`popen`); a program of our own would add a binary to every image for no gain |
| The mkinitcpio settings that add or swap a hook, or add a module (`profile/airootfs/etc/mkinitcpio.conf.d/labyrinth-gpu-firmware.conf`, `zz-labyrinth-kms.conf`, `labyrinth-snapshot-volatile.conf`, `labyrinth-boot-menu.conf`, `labyrinth-plymouth-font.conf`, `labyrinth-boot-fat.conf`, `labyrinth-disk-link.conf`, `labyrinth-num-lock.conf`, `labyrinth-plymouth-card.conf`) | bash | mkinitcpio sources its settings; each looks at `HOOKS` or `MODULES` first |
| Command lines a person writes: the distress password's "Run commands" | sh | the shell is the feature; everything the computer itself supplies goes by argv |
| `scripts/windows/Reset-UsbDrive.ps1` and `.cmd` | PowerShell | runs on Windows, to reset a USB stick |

## Not Rust, with no platform reason

None of these runs as a service.

- `profile/airootfs/usr/local/bin/livecd-sound`: archiso's sound helper for the boot entry with speech (vendored,
  GPL-3.0-or-later, bash), run as root by archiso's two units on the live medium only, when it was started with that entry.
- The build and release tooling, run by hand: `scripts/build.sh`, `release.sh`, `release-check.sh`, `system-files.sh`,
  `gen-packages.py`, `gen-wallpaper.py`, `gen-plymouth-rain.py`, `gen-logo.sh`, `logo-to-braille.py`, `vm/*`, and
  `packages/tools/src/pycompat/gen_unicode.py` (writes `unicode_tables.rs`); the Arch tools they call stay.
- The tests in Python and shell (`tests/*.py`, `tests/*.sh`, `tests/appnet_ask/kernel_log_check.sh`).
