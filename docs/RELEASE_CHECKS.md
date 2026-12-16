# Release checks

`scripts/release-check.sh` runs everything that can be checked without root, a VM or a network install
(`scripts/release-check.sh quick` skips the Rust tests, the install program's test and the dependency audit). It prints PASS,
WARN or FAIL per step and exits 1 if anything fails.

What it checks:

- the generated package list matches `packages.base` + `components.json` (`scripts/gen-packages.py --check`), and
  `components.json` is valid JSON;
- the shell and Python scripts in `scripts/` and `profile/airootfs/usr/local/bin` parse, and shellcheck finds no errors in the
  shell ones (when shellcheck is installed);
- every systemd unit in the profile verifies (`systemd-analyze verify`);
- every file `profiledef.sh` lists exists;
- every PKGBUILD parses (`makepkg --printsrcinfo`), here and in the Yggdrasil checkout beside this one (`YGGDRASIL_DIR`);
- every Python and shell test in `tests/` (a shell test marked `# needs: root` runs only with `LABYRINTH_ROOT_TESTS=1`);
- `cargo test` for each Rust crate in `packages/`;
- Yggdrasil's install program with Labyrinth's lists and settings (`tests/test_install_system.py TheInstallProgram`);
- `cargo audit` on each `Cargo.lock` (install: `cargo install cargo-audit --locked`).

## On GitHub

`.github/workflows/checks.yml` runs on every push and pull request, and weekly for the audit:

- **quick**: `scripts/release-check.sh quick` in an Arch Linux container, with a Yggdrasil checkout beside it.
- **rust**: for each crate, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and `cargo audit -D
  warnings`; then the Python and shell tests of labyrinth-tools' programs on the debug build, and Yggdrasil's install program
  with Labyrinth's lists and settings, from a pinned Yggdrasil commit.
- **pins** (weekly and by hand only): `labyrinth-publish-repo pins`, which fails when a recipe built from a pinned upstream
  release is behind that project's newest release ([PACKAGE_REPO.md](PACKAGE_REPO.md)).

## Known warnings (not vulnerabilities)

`cargo audit` reports some crates as "unmaintained", pulled in by the GUI and D-Bus libraries (among them `paste` through egui
and friends, and `zvariant`, `zbus_names` and `zvariant_derive` through zbus). Nothing to fix on our side. The CI audit ignores
exactly these advisories, by the RUSTSEC ids listed in `checks.yml`.

## Checks in the other repositories

- **No analysis network reaches the home connection:** Limbo's `sh scripts/netns-sinkhole.sh` (no root; Limbo's CI runs it on
  every push): a guest on `sinkhole` or `none` gets zero packets out; `internet-only` is the control that must leak.
- **Every data file has its licence and notice:** Heimdall's `NOTICE-ATTACK` (MITRE ATT&CK) is installed with it; the vendor
  lists come from Arch's hwdata.

## What it cannot check

These need a built ISO, a VM or real hardware:

- **Building the ISO:** `labyrinth-publish-repo build && sudo scripts/build.sh` (the first as a normal user, since makepkg
  refuses root; needs archiso, the CachyOS keyring, the Labyrinth signing key or `LABYRINTH_UNSIGNED=1`, and about 15 GB).
  Only the files git tracks in `profile/` go into the image; the build names each untracked one it leaves out.
  `scripts/build.sh` ends by saying how many AppArmor profiles the image has compiled for its kernel
  (`scripts/image-apparmor-cache.sh`: only when the computer that builds it runs that kernel with AppArmor on; otherwise it says
  why there are none), and stops with an error when the image has that kernel but no compiled profiles, or still has the
  build's hook. Then it writes each new ISO's SHA-256 checksum beside it, `out/labyrinth-VERSION-DATE-x86_64.iso.sha256`, in
  `sha256sum`'s format with the bare file name, so `cd out && sha256sum -c labyrinth-VERSION-DATE-x86_64.iso.sha256` checks
  the ISO (`tests/test_build_checksum.sh` runs that step on a made-up file).
- **Booting it in a VM** (`scripts/vm`), **installing** (`yggdrasil-installer` with `yggdrasil-install-system`), and after the
  reboot `labyrinth-selfcheck` and the checks in [FIRST_BOOT.md](FIRST_BOOT.md#6-what-to-check), among them AppArmor on
  (`aa-enabled`) with no profile in enforce mode (`labyrinth-selfcheck`) after each entry of the stick's menu and on the
  installed system. On the stick, `systemd-analyze blame | grep apparmor` shows how long loading the profiles took.
- **The "run from memory" entry** (`copytoram=y`; the other entries start the desktop straight from the stick, `copytoram=n`):
  the installer copies `/run/archiso/copytoram/airootfs.sfs` and keeps the stick off its disk list. After such an install, the
  installer's last page notes that memtest86+-efi's next update (or `sudo pacman -S memtest86+-efi`) brings its files; after an
  install from a normal entry, GRUB's menu has "Memory Tester (memtest86+)", it starts, and `pacman -Qk memtest86+-efi` finds
  no missing files.
- **A browser ticked that the medium lacks** (Firefox): the new system's pacman takes the lists the ISO was built from
  (`/usr/share/labyrinth/sync`, copied into the live system's `/var/lib/pacman/sync` at start) and the live keyring, and installs
  it without a full upgrade.
- **The entry with speech** (`accessibility=on`): archiso's `livecd-alsa-unmuter` and `livecd-talk` units start espeakup, which
  reads the text console aloud, the screen comes back to the live desktop, the live session starts Orca by itself
  (`labyrinth-live-screen-reader.service`, a user unit that runs the Super+Alt+S switch) and reads the installer, and the
  installer finds the screen reader ticked; after the other entries Orca does not start. The installed system has none of the
  entry's units, helper or packages (espeakup, livecd-sounds, alsa-utils), nor the live screen reader's unit, nor archiso's
  start-up image hooks (mkinitcpio-archiso), and its images still build and start. The entries without speech start no
  `systemd-udev-settle.service` (`systemd-analyze blame` does not list it): the unmuter waits for udev itself, only when its
  condition holds.
- **The Rescue entries** ([RESCUE.md](RESCUE.md)): the live system starts without its desktop and `labyrinth-rescue` comes up
  on the first console (read aloud after the entry with speech); on a VM installed with an encrypted disk whose GRUB files were
  deleted from the EFI partition, it opens the disk, repairs GRUB and rolls back to a snapshot, and the VM then starts the
  snapshot's system; the installed system has no `labyrinth-rescue.service`.

- **Secure Boot set-up**, in a VM, once with an encrypted disk and once without (their GRUB images differ). Not while a build
  runs, and never with a real TPM. Every start of the VM, in this order, with `SECBOOT=1 TPM=1`:
  1. `scripts/vm/run-iso.sh new` makes fresh variables (setup mode) and a fresh software TPM.
  2. `scripts/vm/run-iso.sh iso` for the install. On the live system before the install, none of `/var/lib/sbctl/keys`,
     `/etc/sbctl/sbctl.conf` and `/usr/share/secureboot` exists (the repository test checks `profile/airootfs`;
     `/var/lib/sbctl` itself is there with sbctl's empty lists, from its pacman hook, and does not count). After the install, its
     log says `Secure Boot: keys made and N boot files signed` and no `WARN Secure Boot is not set up` follows it.
  3. `scripts/vm/run-iso.sh disk` for every start of the installed system, with the same `SECBOOT=1 TPM=1`: a start without a TPM
     uses up the first start's one try at enrolling the keys. At that first start `yggdrasil-secure-boot-enroll.service`
     enrolls the keys; `sbctl status` and `sbctl verify` then show the keys enrolled and every file signed. From the start after
     it Secure Boot is on (OVMF turns it on once a platform key exists), and GRUB, the kernel and the desktop start.
  4. The rescue: start the stick (`iso`) with Secure Boot switched off in OVMF's menu (the VM waits 5 s at the start with `SECBOOT=1`: `QMP_SOCK="$OUT/qmp.sock"
     scripts/vm/qmp-shot.py shot.png --key esc` in that time opens its boot device menu, `--key ret` on EFI Firmware Setup the
     setup, then Device Manager > Secure Boot Configuration), break GRUB and repair it with `labyrinth-rescue`. OVMF keeps that switch in `$OUT/OVMF_VARS.fd`, so a `disk` start now would also run with Secure
     Boot off and pass whether or not the repaired GRUB is signed. Switch Secure Boot on again in the same menu, start with
     `SECBOOT=1 TPM=1 scripts/vm/run-iso.sh disk`, and check that GRUB, the kernel and the desktop start and that `sbctl status`
     shows Secure Boot enabled.

The encrypted-disk install has been run on real hardware, beside Windows.

## Known limitations

- Secure Boot set-up and enrolment have not been run on a built image.
