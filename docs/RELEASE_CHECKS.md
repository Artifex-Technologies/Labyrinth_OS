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
- every Python and shell test in `tests/` (a shell test marked `# needs: root` runs only with `LABYRINTH_ROOT_TESTS=1`;
  CI runs those with `tests/root_tests.sh`, in a container on a machine of its own, and fails when a part of one is skipped);
- every ISO of this version in `out/` (`LABYRINTH_OUT_DIR`) has its checksum and a good signature by Labyrinth's key beside it;
- `cargo test` for each Rust crate in `packages/`;
- Yggdrasil's install program with Labyrinth's lists and settings (`tests/test_install_system.py TheInstallProgram`);
- `cargo audit` on each `Cargo.lock` (install: `cargo install cargo-audit --locked`).

## On GitHub

`.github/workflows/checks.yml` runs on every pull request, on `main` after each merge, and weekly for the audit:

- **quick**: `scripts/release-check.sh quick` in an Arch Linux container, with a Yggdrasil checkout beside it.
- **rust**: for each crate, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and `cargo audit -D
  warnings`; then the Python and shell tests of labyrinth-tools' programs on the debug build, and Yggdrasil's install program
  with Labyrinth's lists and settings, from a pinned Yggdrasil commit.
- **root**: every test marked `# needs: root` (`tests/root_tests.sh`), in a privileged Arch Linux container: the rollback, its undo
  and the rescue on btrfs and vfat images, and the look at a hibernated system. It fails when a part of one is skipped.
- **pins** (weekly and by hand only): `labyrinth-publish-repo pins`, which fails when a recipe built from a pinned upstream
  release is behind that project's newest release ([PACKAGE_REPO.md](PACKAGE_REPO.md)).

`.github/workflows/daily-check.yml` (every day, and by hand) takes an ordinary install in a VM through the day's updates and looks at it: login screen,
desktop, a window, the lock screen, network, sound, services, and the version from before the updates ([daily-check](../packages/daily-check/README.md)).

`.github/workflows/new-install.yml` (every pull request that changes `packages/`, `profile/` or `scripts/`, and by hand) builds an image with the pull request's
own code, installs it unattended in a VM and goes through the same looks, without updates, then starts the system a second time. On a
new system every failed service and every fault of `labyrinth-selfcheck` counts. A look that fails gets one more try from the same
install: failing twice is red, and so is an image that does not build or install, and a run that found nothing out. A pass at the second
try is green with a warning. The run keeps the pictures of the screen and the console's text for a week.

- The packages made from this repository alone (`labyrinth-tools`, `labyrinth-system-files`, `labyrinth-distress`,
  `labyrinth-keyring`) are the pull request's. The desktop, Heimdall, Limbo, Sarina and the other packages are the published ones; a
  warning names each of them whose recipe the pull request changes.
- When the image needed a second try because package files were missing on the download servers (below, "Building the ISO"), a warning
  and the run's summary say so, here and in the daily check.
- The same on a computer with KVM, QEMU and OVMF, with any image: `labyrinth-daily-check new --work DIR --image FILE.iso`.

## Known warnings (not vulnerabilities)

`cargo audit` reports some crates as "unmaintained", pulled in by the GUI and D-Bus libraries (among them `paste` through egui
and friends, and `zvariant`, `zbus_names` and `zvariant_derive` through zbus). Nothing to fix on our side. The CI audit ignores
exactly these advisories, by the RUSTSEC ids listed in `checks.yml`.

## Checks in the other repositories

- **No analysis network reaches the home connection:** Limbo's `sh scripts/netns-sinkhole.sh` (no root; Limbo's CI runs it on
  every pull request): a guest on `sinkhole` or `none` gets zero packets out; `internet-only` is the control that must leak.
- **Every data file has its licence and notice:** Heimdall's `NOTICE-ATTACK` (MITRE ATT&CK) is installed with it; the vendor
  lists come from Arch's hwdata.

## What it cannot check

These need root, a built ISO, a VM or real hardware:

- **Writing to `/boot` on a real FAT file system** (root; a loop device and a mount of its own that nobody else sees): after a
  change of `packages/tools/src/boot/fat.rs`, `cargo test --test boot_fat --no-run` in `packages/tools` names a program, which is
  run as root. Without root its tests say that they were skipped.
- **Building the ISO:** `labyrinth-publish-repo build && sudo LABYRINTH_PRESET=light scripts/build.sh` (the image for
  everybody, [COMPONENTS.md](COMPONENTS.md); the first as a normal user, since makepkg refuses root; needs archiso, the
  CachyOS keyring, the Labyrinth signing key or `LABYRINTH_UNSIGNED=1`, and about 15 GB). Only the files git tracks in
  `profile/` go into the image; the build names each untracked one it leaves out. When a download server does not have a
  package file or signature that its own list names (404 or 410: it is out of step for some minutes), the build waits 5
  minutes, gets the lists anew and runs mkarchiso a second time, from an empty work folder. Every other error, and a
  second failure, ends it (`tests/test_build_missing_files.sh`, with a real pacman and a made-up server).
  `scripts/build.sh` ends by comparing AppArmor's switched-off profiles with the image's programs, and stops with an error
  that names them when the image has the program of one (`tests/test_apparmor_profiles.py OnTheImage`,
  [HARDENING.md](HARDENING.md#apparmor)). Then it writes each new ISO's SHA-256 checksum beside it,
  `out/labyrinth-VERSION-DATE-x86_64.iso.sha256`, in `sha256sum`'s format with the bare file name, so `cd out && sha256sum
  -c labyrinth-VERSION-DATE-x86_64.iso.sha256` checks the ISO (`tests/test_build_checksum.sh` runs that step on a made-up
  file).
- **Signing the image to release** (needs the signing key): `labyrinth-publish-repo sign out/labyrinth-VERSION-DATE-x86_64.iso`,
  as the normal user who has the key, writes `labyrinth-VERSION-DATE-x86_64.iso.sig` beside it. It refuses an ISO that no
  longer has the checksum the build wrote. Then `scripts/release-check.sh` again, which fails while an ISO of this version in
  `out/` is not signed: a test image is never signed, it goes out of the folder first. The image, its `.sha256` and its `.sig`
  go online together, and the README's checksum and file name are the new image's.
- **Updating from the released image**, before each release and after a change of what starts the system: the daily check builds its own
  image and never tries that jump. `labyrinth-daily-check run --image RELEASED.iso` with empty `--base` and `--kept` folders installs it
  and takes all updates at once ([daily-check](../packages/daily-check/README.md)); the answer must be `passed`. For an install that
  starts with GRUB, an image from before systemd-boot.
- **Booting it in a VM** (`scripts/vm`), **installing** (`yggdrasil-installer` with `yggdrasil-install-system`), and after the
  reboot `labyrinth-selfcheck` and the checks in [FIRST_BOOT.md](FIRST_BOOT.md#6-what-to-check), among them AppArmor on
  (`aa-enabled`) with no profile in enforce mode (`labyrinth-selfcheck`) after each entry of the stick's menu and on the
  installed system. On the stick, `systemd-analyze blame | grep apparmor` shows how long loading the profiles took.
- **The "run from memory" entry** (`copytoram=y`; the other entries start the desktop straight from the stick, `copytoram=n`):
  the installer copies `/run/archiso/copytoram/airootfs.sfs` and keeps the stick off its disk list. After such an install, the
  installer's last page notes that memtest86+-efi's next update (or `sudo pacman -S memtest86+-efi`) brings its files, and the
  boot menu has no memory tester ([INSTALLER.md](INSTALLER.md#known-limitations)). After that command it has one, and it starts,
  also with Secure Boot on; after an install from a normal entry, the
  boot menu (hold the space bar) has "Memory test (memtest86+)", it starts, and `pacman -Qk memtest86+-efi` finds no missing
  files.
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
  on the first console (read aloud after the entry with speech); on a VM installed with an encrypted disk whose `EFI/systemd`
  folder and one unified kernel image were deleted, it opens the disk, repairs systemd-boot and rolls back to a snapshot, and
  the VM then starts the snapshot's system with the snapshot's own kernel (`uname -r`); the installed system has no
  `labyrinth-rescue.service`.
- **A `/boot` that the file check cannot repair** ([RESCUE.md](RESCUE.md#a-boot-that-the-file-check-cannot-repair)), on a VM
  installed with an encrypted disk. In the live system, as root, mark the middle of `EFI/Linux/labyrinth-linux-cachyos.efi` on
  the EFI partition as bad (`scripts/vm/damage-fat.py`, copied there), then start the Rescue entry with `CACHE=directsync`.
  The repair names that image as not readable and makes the file system new; the VM starts again and `fsck.fat -n` finds
  nothing. Once more with QEMU killed while the files are put back: the next session goes on from the copy before its first
  question.
- **A really hibernated system met by the stick** ([RESCUE.md](RESCUE.md#the-steps), step 3), in a VM installed with its swap
  file for hibernation, once with an encrypted disk and once without. `scripts/vm/run-iso.sh` switches off the restart by the
  virtual chipset's watchdog; any other QEMU `q35` machine that hibernates needs the same `-global ICH9-LPC.noreboot=true`, or
  it is reset within half a minute of coming back:
  1. With a text not saved in an open editor, `systemctl hibernate`, then start the stick's Rescue entry. Once the disk is open
     the rescue says that the system is hibernated and names `/swap/swapfile`; a no ends it with nothing changed. From the live
     desktop, with the disk open, `run0 labyrinth-rollback --device DEV last-update --yes` is refused too, and
     `run0 labyrinth-hibernated DEV` answers `image`; about the EFI partition it answers `unknown` while an encrypted disk is not
     open. Then start the disk: the editor is back with its text, and `journalctl -k -b` shows no btrfs error. From its desktop
     `pkexec labyrinth-hibernated DEV` with a stick's partition answers without asking for a password (the live system asks for
     none anyway).
  2. Hibernate again, start the stick again and discard the image with a yes: the rescue goes on to its steps, and a rollback
     from it works. The next start is a normal one, of the snapshot's system, with nothing open from before; `swapon --show`
     lists the swap file, `sudo btrfs scrub start -B /` finds no error, and hibernating and coming back work again.
- **systemd-boot**, in a VM, after an install on the whole disk, encrypted and not:
  1. The layout: a 2 GiB EFI partition at `/boot`, `/etc/kernel/cmdline`, and one unified kernel image per kernel in
     `/boot/EFI/Linux`, whose command line (its `.cmdline` section) is `/etc/kernel/cmdline` with the drop-ins of
     `/etc/cmdline.d`, with no `archiso` word. `efibootmgr` lists one entry for `\EFI\systemd\systemd-bootx64.efi`, on this
     EFI partition. `pacman -Q grub grub-btrfs os-prober` finds none of them, and there is no `/etc/default/grub`. No bare
     kernel lies on `/boot` (`sudo find /boot -maxdepth 1 -name 'vmlinuz-*'` prints nothing), and `/var/lib/labyrinth/boot`
     holds one for each kernel, its start-up image and `images.list`, which names both unified images.
  2. The first start shows the menu for 2 seconds, counting down; `bootctl list` marks `labyrinth-linux-cachyos.efi` as the
     default and first, then the LTS kernel as "Labyrinth OS (linux-cachyos-lts)", the older versions, each with its date and what
     changed after it, and memtest86+. On the desktop,
     `ls /sys/firmware/efi/efivars | grep LoaderConfigTimeout` lists nothing. The next start goes straight to the system, and
     so does a restart with nothing pressed; holding the space bar shows the menu. A start switched off before the login
     screen, once the start-up image has handed over, shows the menu for 2 seconds at the next start, once, and a start that
     reaches the login screen hides it for the one after. With encryption, switched off at the password prompt: without
     hibernation the next start shows the menu, with hibernation it stays hidden, as INSTALLER.md says. A resume from
     hibernation leaves it hidden, at the start that resumes and at the one after; after an older version the next start
     shows it. `lsinitcpio -l /var/lib/labyrinth/boot/initramfs-linux-cachyos.img` lists
     `usr/lib/systemd/system/labyrinth-boot-menu-initrd.service`, its link in `initrd.target.wants` and `usr/bin/bootctl`;
     on a system installed with GRUB, updated to these packages, its image lists none of them. The stick started on the VM
     after a start that reached the login screen shows its own menu, its 15-second countdown and the beep; started after a
     start switched off before the login screen, it counts down from 2 seconds, and the installed system's next start hides
     the menu.
  3. On an encrypted disk the start-up image asks for the password once, in the keyboard layout chosen in the installer;
     `cryptsetup luksDump` lists one key slot, and `lsinitcpio -l /var/lib/labyrinth/boot/initramfs-linux-cachyos.img`
     (the start-up image inside the unified one) lists `etc/crypttab` and no key file. The login screen takes the same
     layout: with one other than US, a password with y, z or '-' typed at that layout's keys signs in.
  4. A kernel update rebuilds both images (signed, with Secure Boot set up), and its `pre` snapshot gets an entry per
     kernel; after a second update the menu lists the newer snapshot's entries before the older one's, of each
     `linux-cachyos` first; a third update drops the oldest entry, and `/boot` keeps room for the next. `sudo snapper -c root delete` of the
     newest pre/post pair removes its entries and its images (`/boot/snapshots/<n>-*.efi`) with no other step. An older version
     starts with its own kernel and modules, its root read-only under an overlay, and `systemctl --failed` lists nothing
     there. Between the kernel update and the restart a driver that was not loaded still loads (`sudo modprobe ntfs3`) and
     `/run/labyrinth-kernel-replaced` holds the running kernel's version; after the restart neither that file nor the old
     version's folder in `/usr/lib/modules` is there. The same with two kernel updates and no restart between them. After an
     update of `linux-cachyos` while the LTS kernel runs there is no such file, since the running kernel is still installed,
     and the next start has the new kernel with its modules.
  5. `labyrinth-rollback` to the older snapshot, then a normal start runs its kernel; `mkinitcpio -P` works after the rollback
     and again after `labyrinth-rollback undo`, `/var/lib/labyrinth/boot/vmlinuz-<kernel>` is each time the running system's
     kernel, and `undo` brings the newer system back. Between each of them and the restart, `swapon --show` lists zram
     only, and the shutdown says nothing of a swap it cannot switch off or a file system that is busy (`journalctl` has no line of
     that time: use a serial console); after the restart it lists the swap file too. After an `undo` with no restart since the
     rollback it lists the file at once. Before that restart, `sudo pacman -Syu` stops at once with "restart first" and changes
     nothing; after the restart it runs. After each of them `/boot/EFI/Linux` and `/boot` have the files of the system's own kernels only, and no hidden ones.
  6. Hibernate and hold the space bar: the menu lists no older version. Start the system: it comes back, and `bootctl list` has
     the older versions again. Hibernate once more, and switch the VM off hard while the memory is read back: the start after
     that is a normal one, and a minute later `bootctl list` has them. Then one that starts all the same: `sudo systemctl mask
     --runtime labyrinth-boot-menu-hide.service`, hibernate, and start an older version: it says on the screen that the system
     is hibernated, and after ten seconds the computer restarts into it. The same with the boot screen on (Settings >
     Appearance) and an older version from after the switch: install a package first, so that its `pre` snapshot has the boot
     screen.
     `cat /proc/cmdline` has `systemd.import_credentials=no`, `systemd.imds=no`, `systemd.gpt_auto=no` and, encrypted,
     `resume=/dev/mapper/labyrinth-root`; an older version has the first three words and `noresume`. Then on an install with too
     little space for the swap file: `noresume` in the place of `resume=`, no Hibernate in the power menu, and a swap partition
     added to the system's disk, which its fstab does not name, is not in `swapon --show` at the next start (on an install with
     the swap file this shows nothing: systemd looks for no other swap when fstab names one). With one of Labyrinth's services
     switched off and three times the memory free there, `run0 labyrinth-install-bootfinish hibernation` and a restart: it
     hibernates and comes back, and the service is still off. On an unencrypted install on ext4 with a swap partition picked
     in the installer, `resume=UUID=` names the partition, and the system hibernates into it and comes back.
  7. Beside a made-up Windows (a GPT disk with a 100 MB EFI partition holding `EFI/Microsoft/Boot/bootmgfw.efi` and an
     `EFI/BOOT/BOOTX64.EFI`, and an NTFS partition), encrypted and not: a 1 GiB boot partition at `/boot`, the EFI partition at
     `/efi`, every file there that was Windows' unchanged (SHA-256), also after `systemctl start systemd-boot-update` with a
     newer program, and `bootctl list` shows Windows' boot manager. Real Windows with BitLocker is a check on hardware.
  8. The system's own images: change a byte in the one of the second kernel
     (`printf x | sudo dd of=/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi bs=1 seek=9000000 conv=notrunc`) and restart.
     `journalctl -b -u labyrinth-boot-check` says that it was made again, and after another restart it says nothing. Then switch
     the VM off hard in a kernel update: while pacman unpacks, while mkinitcpio builds, and while it builds in the second of two
     updates with no restart between them. Each time the next start reaches the desktop with the kernel from before (`uname -r`)
     and its modules (`sudo modprobe ntfs3`), without a wait of 90 seconds and without a failed unit (`systemctl --failed`). The
     note says "An update didn't finish", and where the new kernel was unpacked already (while mkinitcpio builds) the journal of
     `labyrinth-boot-check` says which image stays as it was and why.
     Once its command, `run0 labyrinth-package-hold repair`, is done, the start after it has the new kernel.

- **An update that must not be cut**, in a VM, after an install with a part ticked that the stick does not carry and a stick
  older than the repositories, so that the first sign-in updates the whole system:
  1. At the first sign-in a notification says what is coming and the password box asks. Once the top bar counts packages,
     `systemd-inhibit --list` shows "Software update" with mode `block`; `systemctl reboot` and `sudo systemctl reboot` are
     refused, and so is a restart from the start menu.
  2. Sign out and in again during the download: `systemctl is-active labyrinth-first-install` still says `active`, no second
     password box comes, and the notification comes when it is done. Then `systemd-inhibit --list` has no "Software update",
     the computer restarts and starts, and the next sign-in asks for nothing
     (`/var/lib/labyrinth/first-login-components.json` is gone).
  3. In another such VM, `sudo loginctl terminate-user` of the account once packages change (the desktop does not sign out then):
     the update goes on, and the login screen is there at the latest when it is done. Ctrl+Alt+Del on a text screen (Ctrl+Alt+F3)
     restarts nothing meanwhile, and restarts the computer afterwards.
  4. In another, a restart during the download: after it `/var/lib/pacman/db.lck` is not there, and the next sign-in's password
     box updates the whole system.
  5. `sudo pacman -S --noconfirm` of a larger package, and `sudo kill -9` of that pacman while it runs: the hold and the top bar's
     item are gone within two seconds.
  6. In another, switch the VM off hard (`quit` in QEMU's monitor) in an update that brings `labyrinth-tools` and a kernel, half
     a minute or more after the first package was changed. After the next start (with the second kernel when the first one does
     not start) `/run/labyrinth-update-problem.json` is there, and `journalctl -b -u labyrinth-update-look` says what is wrong.
     After `run0 labyrinth-package-hold repair` and a restart neither says anything any more.

- **The images' stub**, after a new `labyrinth-boot-stub`: `scripts/vm/boot-stub.sh STUB` with the built stub says
  `all as expected` (Secure Boot on: systemd's stub takes a start-up image, credentials, extension images, three kinds of
  add-on and an SMBIOS word from outside the signed image, this one none of them).

- **Hibernation on a computer with a TPM** ([HARDWARE.md](HARDWARE.md#hibernation-on-a-computer-with-a-tpm)), on one whose
  `/sys/class/misc/hw_random/rng_current` names it (`tpm-rng-0`), or in a VM whose software TPM keeps its state from one start
  to the next, installed with its swap file for hibernation:
  1. Hibernate, start another system on the same computer (a stick's), shut that down, and start the disk: the session is back,
     and `rng_current` says `none`. Two minutes later `journalctl -k -b | grep -E 'NULL Seed|null key'` still lists nothing.
  2. Shut it down: the computer switches off and stays off. A restart in its place is the fault this unit is there for.
  3. At the next start `rng_current` names the TPM again, and `systemctl --failed` lists nothing of `systemd-pcrphase`.

- **Secure Boot set-up**, in a VM, once with an encrypted disk and once without. Not while a build runs, and never with a
  real TPM. systemd-boot needs no TPM for it, so one run is without `TPM=1`. Every start of the VM, in this order, with
  `SECBOOT=1` (and `TPM=1` or not, the same each time).
  1. `scripts/vm/run-iso.sh new` makes fresh variables (setup mode) and a fresh software TPM.
  2. `scripts/vm/run-iso.sh iso` for the install. On the live system before the install, none of `/var/lib/sbctl/keys`,
     `/etc/sbctl/sbctl.conf` and `/usr/share/secureboot` exists (the repository test checks `profile/airootfs`;
     `/var/lib/sbctl` itself is there with sbctl's empty lists, from its pacman hook, and does not count). After the install, its
     log says `Secure Boot: keys made and N boot files signed` and no `WARN Secure Boot isn't set up` follows it.
  3. `scripts/vm/run-iso.sh disk` for every start of the installed system. At the first start
     `yggdrasil-secure-boot-enroll.service` enrolls the keys; `sbctl status` then shows them enrolled, and `sudo sbctl verify`
     shows systemd-boot's program, the fallback copy, every image in `/boot/EFI/Linux` and `/boot/snapshots` and memtest
     signed, and `sudo find /boot -maxdepth 1 -name 'vmlinuz-*'` prints nothing.
     `sudo btrfs subvolume show /var/lib/sbctl` calls it a subvolume, and `sudo ls -A /.snapshots/1/snapshot/var/lib/sbctl` lists
     nothing. `journalctl -b -u labyrinth-boot-check` says nothing of the memory tester. From the start after it Secure Boot is on
     (OVMF turns it on once a platform key exists; `bootctl status` says so, and names the stub with `-labyrinth` at the end),
     and systemd-boot, the image and the desktop start. A main image with one byte changed does not start, and neither does a
     hand-written entry that names a kernel copied to `/boot` by hand; an older version still starts, and in the next start of
     the other kernel `labyrinth-boot-check` makes the changed image again, signed. With a boot partition (the systemd-boot
     check's item 7: the EFI partition at `/efi`, the boot partition at `/boot`) the check, here and in steps 4 and 5, is
     `sudo env ESP_PATH=/boot sbctl verify`, and its first line must read `Verifying file database and EFI images in
     /boot...`: sudo drops a variable set in front of it, and `ESP_PATH=/boot sudo sbctl verify` then walks `/efi` without a
     warning (sbctl exits 0 when files are unsigned, too). sbctl 0.18's `verify` checks the files in its own list
     (`/var/lib/sbctl/files.json`) and every program on the EFI partition it is given (`ESP_PATH`) or finds, and the images,
     signed without `-s`, are not in that list: there a plain `sbctl verify` shows the list and `/efi` (Windows' programs
     unsigned: sbctl checks against its own keys only) and no image, and naming the images does not help, since its sandbox
     (Landlock) reads only that EFI partition and the list's files ("permission denied. Can't read file"). `ESP_PATH=/boot
     sbctl verify` shows the list (only systemd-boot's signed copy in `/usr/lib/systemd/boot/efi`) and every program on `/boot`:
     every image and memtest signed. systemd-boot's program on the EFI partition is in neither, so run the same there with
     `ESP_PATH=/efi` too: it must show `/efi/EFI/systemd/systemd-bootx64.efi` signed. On either layout memtest's 32-bit
     `memtest86ia32.efi`, which no entry starts, shows unsigned.
  4. The rescue: start the stick (`iso`) with Secure Boot switched off in OVMF's menu (the VM waits 5 s at the start with `SECBOOT=1`: `QMP_SOCK="$OUT/qmp.sock"
     scripts/vm/qmp-shot.py shot.png --key esc` in that time opens its boot device menu, `--key ret` on EFI Firmware Setup the
     setup, then Device Manager > Secure Boot Configuration), delete `EFI/systemd` and a unified kernel image and repair them
     with `labyrinth-rescue`, which says before its last question that Secure Boot can be on again. OVMF keeps that switch in
     `$OUT/OVMF_VARS.fd`, so a `disk` start now would also run with Secure Boot off and pass whether or not the repaired files
     are signed. Switch Secure Boot on again in the same menu, start the installed system again (`disk`, as before), and check
     that systemd-boot, the image and the desktop start and that `sbctl verify` (step 3's command for the layout) shows what
     step 3 lists, signed and unsigned.
  5. The same with a rollback from the stick in place of the repair: after Secure Boot is back on, the system starts with the
     snapshot's kernel and `sbctl verify` shows what step 3 lists. Then the undo that `labyrinth-rescue` offers from the stick, with
     the same result for the system that it puts back. `/var/log/labyrinth-rollback.log` of the installed system has the lines of
     both. After the start that follows each of the two,
     `journalctl -b -u labyrinth-boot-check` says that the copy of the keys is gone from the system that was set aside.
  6. systemd-boot and the memory tester. Cut the signed copy short and restart:
     `sudo truncate -s 50000 /usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed`. After that
     `journalctl -b -u systemd-boot-update` says that it was signed again. Then the same with that file and the one without
     `.signed`:

     ```sh
     sudo truncate -s 50000 /usr/lib/systemd/boot/efi/systemd-bootx64.efi /usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed
     ```

     The unit is skipped and says which one is damaged, the computer starts all the same, and `sudo pacman -S systemd` puts both
     right. Last `sudo truncate -s 50000 /boot/memtest86+/memtest86x64.efi`: the next start puts it back, and it starts from the
     menu. (On an install by an installer that still signed that file on `/boot`, run `sudo pacman -S memtest86+-efi` first.)
  7. A rollback on the installed system with Secure Boot on (`sudo labyrinth-rollback 1`, restart): it starts, and
     `sudo ls /var/lib/sbctl/keys/db` lists `db.key` and `db.pem`. After that start the kept system can be deleted as
     [RESCUE.md](RESCUE.md#deleting-a-kept-system) says. The same on an install without the set-up, whose kept system has the
     folder too, without keys.
  8. No keys: `sudo mv /var/lib/sbctl/keys /root/`, restart. The journal of `labyrinth-boot-check` and `labyrinth-selfcheck` say
     that the keys are gone, and Yggdrasil's Settings call Secure Boot not set up. With Secure Boot on `sudo mkinitcpio -P` says
     that it cannot sign, and the images from before stay and start. With Secure Boot off it makes them without a signature.
     `sudo mv /root/keys /var/lib/sbctl/` and a restart: the keys are back, and all is signed again.
  9. The computer's own disk ([HARDENING.md](HARDENING.md#the-computers-own-disk)), encrypted, Secure Boot on. After each start
     `journalctl -b -u labyrinth-own-disk` says that the disk is this computer's own. The rest is for copies of the VM's disk
     only, changed from the stick with the encrypted disk opened (`cryptsetup open /dev/vda2 own`):
     - The secret taken away: `dd if=/dev/zero of=/dev/mapper/own bs=4096 seek=128 count=1`. The start says that this is not the
       computer's disk and switches off after a minute, whatever key is pressed. With Secure Boot off the same disk starts,
       `labyrinth-boot-check` makes a new secret and the images again, and with Secure Boot on it starts once more.
     - Another encrypted disk in its place, with the same UUIDs (`cryptsetup luksFormat --uuid`, `mkfs.btrfs -U`), the same
       password and a system of its own on it: the same text, and nothing of it starts.
     - Hibernated before the secret was taken away: the memory is not taken up. With the secret back (`dd` it into a file first)
       the session is there again.
     - `/usr/lib/labyrinth/own-disk` cut short (`truncate -s 1M`), then `labyrinth-boot-keeper check`: it says that the program is
       not whole, and the images stay as they are. Replaced with `/usr/bin/false`, and the same again: the computer switches off
       at once. `pacman -S labyrinth-tools` from the rescue's shell puts it right.

The encrypted-disk install with GRUB (Labyrinth OS 1.0 and 1.1) has been run on real hardware, beside Windows.

The systemd-boot install has been run in a QEMU/OVMF virtual machine from two Labyrinth OS test images of 2026-12-18, the
firmware in setup mode: Erase, unencrypted (with a TPM and without) and encrypted (one password prompt, the start-up image's,
in the keyboard layout chosen; the password's slot the disk's only one; no key file in any image), each with Secure Boot set
up, its keys enrolled at the first start and Secure Boot on from the second; and beside a made-up Windows (its EFI partition
kept at `/efi`, a boot partition at `/boot`), encrypted and not, with Windows' files unchanged and its boot manager in
systemd-boot's menu. On the unencrypted install, with Secure Boot on: an added kernel's install and two updates of it built
and signed its image and gave the snapshot before each its entries, and the third dropped the oldest; an older version started with its own kernel, and one
chosen after a hibernation resumed the hibernated system instead; `labyrinth-rollback` and its undo each started the system
they named; an image with one byte changed and an entry naming a bare kernel did not start; and after the rescue's repair
and a rollback from the stick (Secure Boot off for the stick) the system started under Secure Boot again. On the second
image the menu stayed hidden at every start after one that reached the login screen, showed for 2 seconds after a start
switched off before it, and showed with no countdown while the space bar was held, on both layouts, encrypted and not;
Secure Boot was set up beside Windows, encrypted and not; and after `labyrinth-rollback` and after its undo `pacman -Sy` ran
with no hand step.

On the test image of 2026-12-25 (1.1.0), again in QEMU/OVMF, it was run beside a real Windows 11 without BitLocker, encrypted:
none of the files Windows has on the EFI partition changed, Secure Boot was on from the second start, and Windows started from
systemd-boot's menu with it on, also after the rescue had made the EFI partition's file system anew. On an encrypted disk with
Secure Boot on: the default LTS kernel went to an older version and back with pacman, systemd was installed again over a
damaged boot program, and every image was built and signed; an older version started (with a newer `labyrinth-tools` than the
image's); the rescue repaired the boot partition, a whole disk's and one beside Windows, and with the power cut at seven
points of that repair the next run had every file as before; and after a rollback from the stick, and after its undo, the
system started and `pacman -Sy` ran with no hand step. On the unencrypted install with Secure Boot on: a changed image and an
entry naming a bare kernel did not start, an older version did, and boot files cut short were made again at the next start.
With an unsigned systemd-boot on the boot partition the keys stayed out of the firmware, and the log said why.

## Known limitations

- The systemd-boot install has not run on real hardware, beside a Windows with BitLocker, or with a firmware that has keys of
  its own to enroll (OVMF has none: the enrollment's first try, with `--firmware-builtin`, always failed there, and only the
  second, without it, enrolled).
- An update to a newer systemd (sbctl's hook signing the new `.efi.signed` copy, `systemd-boot-update.service` putting it on
  the EFI partition at the next start) has not run, only the same version installed again and the update unit with a newer
  copy signed by hand; nor has a firmware (capsule) update through fwupd: OVMF has no capsule device.
