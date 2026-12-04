# Release checks

`scripts/release-check.sh` runs everything that can be checked without root, a VM or a network install (about 8 minutes;
`scripts/release-check.sh quick` skips the Rust tests and dependency audit). It exits 1 if anything fails.

What it checks: the generated package list matches `packages.base` + `components.json`; shell and Python scripts parse; shellcheck (when
installed); every systemd unit verifies; every file `profiledef.sh` lists exists; every PKGBUILD parses; all Python and shell tests;
`cargo test` for each Rust crate; `cargo audit` on each `Cargo.lock` (install: `cargo install cargo-audit --locked`).

## Found and fixed by it (2026-10-16)

- The generated `packages.x86_64` had lost five base packages (yggdrasil-idle, yggdrasil-keyring-sync, gnome-keyring, clamav, python-dbus):
  they had been added to the generated file instead of `profile/packages.base`, so the next regeneration would have dropped them from the ISO.
- `labyrinth-appnet-ask.service` had an invalid `ProtectControlGroups=` value (systemd ignored it).
- `yggdrasil-weather` used `rustls` 0.23.45 (RUSTSEC-2026-0346, TLS secrets visible in Debug output): updated to 0.23.46.

## Known warnings (not vulnerabilities)

`cargo audit` reports "unmaintained" for `paste` and `ttf-parser`, pulled in by the GUI libraries (egui and friends). Nothing to fix on our
side; they go away when those libraries move on. Re-run the audit before each release.

## Checks from the reference plan (in my private plans)

- **No analysis network reaches the home connection (R8):** Limbo's `sh scripts/netns-sinkhole.sh` (no root; Limbo's CI runs
  it on every push): a guest on `sinkhole` or `none` gets zero packets out; `internet-only` is the control that must leak.
- **Every data file has its licence and notice (R1, R3):** Heimdall's `NOTICE-ATTACK` (MITRE ATT&CK) is installed; the vendor
  lists come from Arch's hwdata.
- **Nothing observed is sent off the machine unless its switch is on (R11):** no check yet; R5 and R6 were dropped.

## What it cannot check

Building the ISO (`labyrinth-publish-repo build && sudo scripts/build.sh`: the first as a normal user, since makepkg refuses
root; needs archiso, the CachyOS keyring, the Labyrinth signing key or `LABYRINTH_UNSIGNED=1`, and about 15 GB), booting it in a
VM (`scripts/vm`), installing (`yggdrasil-installer` with `yggdrasil-install-system`), and after the reboot `labyrinth-selfcheck`
and the checks in [FIRST_BOOT.md](FIRST_BOOT.md) §6, among them AppArmor on (`aa-enabled`) with no profile in enforce mode
(`labyrinth-selfcheck`) after each entry of the stick's menu and on the installed system. `scripts/build.sh` ends by saying how
many AppArmor profiles the image has compiled for its kernel (`scripts/image-apparmor-cache.sh`: only when the computer that
builds it runs that kernel with AppArmor on; otherwise it says why there are none), and stops with an error when the image
has that kernel but no compiled profiles, or still has the build's hook; on the stick, `systemd-analyze blame | grep
apparmor` shows how long loading the profiles took. The encrypted-disk install has been run on real hardware, beside
Windows; Secure Boot enrolment has not been exercised. Two install paths only a VM run shows: an install with the image copied into
memory at boot (the boot menu's "run from memory" entry, `copytoram=y`; the other entries start the desktop straight from
the stick, `copytoram=n`, rather than wait for archiso to read the whole image into memory; the installer then copies `/run/archiso/copytoram/airootfs.sfs` and keeps the
stick off its disk list), and an install with a browser ticked that the medium lacks (Firefox): the new system's pacman takes
the lists the ISO was built from (`/usr/share/labyrinth/sync`, copied into the live system's `/var/lib/pacman/sync` at start)
and the live keyring, and installs it without a full upgrade. And the boot menu's entry with speech (`accessibility=on`):
archiso's `livecd-alsa-unmuter` and `livecd-talk` units start espeakup, which reads the text console aloud, the screen comes back
to the live desktop, the live session starts Orca by itself (`labyrinth-live-screen-reader.service`, a user unit that runs
the Super+Alt+S switch) and reads the installer, and the installer finds the screen reader ticked; after the other entries
Orca does not start. The installed system has none of the entry's units, helper or packages (espeakup, livecd-sounds,
alsa-utils), nor the live screen reader's unit, nor archiso's start-up image hooks (mkinitcpio-archiso), and its images still
build and start. After an install from a normal entry, GRUB's menu has "Memory Tester (memtest86+)" and it starts, and
`pacman -Qk memtest86+-efi` finds no missing files; after an install from the "run from memory" entry, the installer's last
page notes that memtest86+-efi's next update (or `sudo pacman -S memtest86+-efi`) brings its files. The entries without speech start no `systemd-udev-settle.service` (`systemd-analyze blame` does not list
it): the unmuter waits for udev itself, only when its condition holds. And the Rescue entries ([RESCUE.md](RESCUE.md)): the
live system starts without its desktop and `labyrinth-rescue` comes up on the first console (read aloud after the entry with
speech); on a VM installed with an encrypted disk whose GRUB files were deleted from the EFI partition, it opens the disk,
repairs GRUB and rolls back to a snapshot, and the VM then starts the snapshot's system; the installed system has no
`labyrinth-rescue.service`.

## Done

- shellcheck is installed on the build PC, so the local run checks shell scripts too.
- `.github/workflows/checks.yml` runs `release-check.sh quick` and the Rust tests on every push and pull request.
