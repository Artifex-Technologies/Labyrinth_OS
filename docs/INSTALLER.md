# Installing: what Labyrinth sets

Labyrinth OS installs with Yggdrasil's installer: the window (`yggdrasil-installer`) asks, and its install program
(`yggdrasil-install-system`) copies the live image onto the disk as root. Every page, with its picture, is in Yggdrasil's
[installer walkthrough](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md#walkthrough); how to
write the stick and start it is in [FIRST_BOOT.md](FIRST_BOOT.md). This page is what Labyrinth adds.

## Labyrinth's settings for the installer

`/usr/share/yggdrasil/integrations/labyrinth-installer.conf`, on the live medium only:

| Key | What Labyrinth gives it |
| --- | --- |
| `boot_loader` | `systemd-boot`: the system starts through systemd-boot and unified kernel images (Yggdrasil's [INSTALLER.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md), "On systemd-boot") |
| `on_root` | `/var /opt`: these stay part of /, since the snapshots of / have to hold pacman's database and the start-up images (`/var/lib`), and the files of packages in `/opt`; "Choose partitions" offers them no partition of their own |
| `cleanup` | `labyrinth-install-cleanup`, run inside the new system first (below) |
| `finish` | `labyrinth-install-bootfinish`, the last checks (below) |
| `kernel_options` | `quiet nvidia_drm.modeset=1 nvidia_drm.fbdev=1 lsm=landlock,lockdown,yama,integrity,apparmor,bpf systemd.import_credentials=no systemd.imds=no systemd.gpt_auto=no`: the kernel's messages kept off the screen, what NVIDIA's Wayland support needs, AppArmor on, and no credentials or partitions taken from beside the start-up image ([HARDENING.md](HARDENING.md#the-kernel-command-line)). No `splash`: the boot screen owns that word and puts it in its own drop-in ([The installed system](#the-installed-system), "Kernel command line"), since a drop-in cannot take a word out of this line |
| `secure_boot` | `yes`: the install sets Secure Boot up where the computer allows it ([Secure Boot](#secure-boot), below) |
| `groups` | the new account's groups, `kvm` among them, so virtual machines work |
| `reserved_logins` | `heimdall` and `sarina`, which cannot be chosen as account names |
| `browsers` | `installer-browsers.json`: the Browsers page |
| `extras`, `components`, `first_login` | `installer-extras.json`, `components.json` and the list `labyrinth-first-components` installs at the first sign-in: the Optional software page ([COMPONENTS.md](COMPONENTS.md)) |
| `base_packages` | `/usr/share/labyrinth/packages.base`: an optional part that is not chosen never takes one of these away |
| `prefetch` | yes: once online, what the install will download is fetched while the person chooses |
| `check_medium` | yes: the medium's system image is checked against its checksum before the disk is erased |
| `graphics` | `labyrinth-hardware-setup --named`: the Summary names the driver each graphics chip gets, and says before the install when there is none (an NVIDIA card older than GeForce GTX 16 and RTX 20) |
| `boot_files_from_medium` | `memtest86+-efi`: its `.efi` files are copied from the medium, so the boot menu has a memory tester from the first start (not after an install from the "run from memory" entry: [Known limitations](#known-limitations)) |

## The two steps inside the new system

**`labyrinth-install-cleanup`** removes what only the live medium needs (its passwordless account, autologin, sudo and polkit
rules; the units, helper and packages of the boot entry with speech; archiso's start-up image hooks; the AppArmor profiles
compiled for the stick's kernel), seeds `/etc/skel`, gives each kernel its preset, and runs `labyrinth-hardware-setup`, which
keeps only the drivers this computer needs ([ARCHITECTURE.md](ARCHITECTURE.md#2-graphics)). By the preset mkinitcpio makes the
start-up image in `/var/lib/labyrinth/boot`, where the kernel's copy lies too: inside the system's subvolume, so every snapshot
holds its own. `labyrinth-boot-keeper`, which mkinitcpio runs after that (`/etc/initcpio/post/sbctl`), makes the unified kernel
image `/boot/EFI/Linux/labyrinth-<kernel>.efi` of it. The installer then has all of them built once.

**`labyrinth-install-bootfinish`** checks that the system can start (systemd-boot and its `loader.conf` on the EFI
partition, a unified kernel image for every kernel), then enables the services (among them the clock set over the network),
sets the firewall (incoming blocked, outgoing allowed) and zram, and sets the boot menu: `loader.conf` starts the
`linux-cachyos` image by default, memtest86+ gets an entry when the installer copied it, and USB power saving goes off on
the kernel command line (`/etc/cmdline.d/labyrinth-usb.conf`, for wireless keyboards and mice). Then hibernation
(`/etc/cmdline.d/labyrinth-resume.conf`, which says `noresume` when it was not set up), one `mkinitcpio -P`, so every image
carries those words, a check that each image's command line is the system's and that `loader.conf`'s default is there, the
fresh-install snapshot, and `labyrinth-boot-keeper sync`,
which gives that snapshot its entry in the menu.
`loader.conf` hides the menu (`timeout menu-hidden`). The install enables `labyrinth-boot-menu.service`, which with a unit in
the start-up image shows the menu for 2 seconds after a start that did not reach the login screen
([below](#the-start-up-image)), and sets systemd-boot's one-shot timeout to 2 seconds (`bootctl set-timeout-oneshot 2`), so
the first start shows the menu too. The first check, `loader.conf`, the rebuild and its check stop the install when they
fail; every other step may fail with a warning only.

## The installed system

| | |
| --- | --- |
| Firmware | UEFI only |
| Partitions | On a whole disk: a 2 GiB EFI partition (FAT) at `/boot`, which holds systemd-boot and every unified kernel image, and the rest for the system. Beside Windows: Windows' EFI partition kept as it is, at `/efi`, with systemd-boot's program added beside Windows' own, a new 1 GiB boot partition (XBOOTLDR, FAT) at `/boot` for the unified kernel images, and the system after it. Both are outside the encryption, mounted with `umask=0077` |
| File system | Btrfs, `compress=zstd:1,noatime`, subvolumes `@`, `@home`, `@cache` (`/var/cache`) and `@log` (`/var/log`), so a snapshot of the system leaves caches and logs out |
| Encryption | LUKS2 on the system partition, on by default. The start-up image opens it (`sd-encrypt`, from `/etc/crypttab`) with the password, typed once at its prompt in the keyboard layout chosen in the installer; that password's key slot (Argon2id) is the disk's only one, and there is no key file ([Yggdrasil's INSTALLER.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md), "The encrypted disk's key slots") |
| Swap | zram (`min(ram / 2, 16 GiB)`, zstd), plus a swap file the size of the memory on its own `/swap` subvolume for hibernation, with `resume=` (the system's own disk, `/dev/mapper/labyrinth-root` when it is encrypted) and `resume_offset=` on the kernel's command line; a third of the free space at most, else there is none, and `noresume` is on the line ([below](#hibernation-later)). A swap partition is used only when the installer was given it, never because one is on the disk. Without the swap file an unencrypted system hibernates into that partition (`resume=` names it); an encrypted one does not, since its memory would lie there unencrypted |
| Boot loader | systemd-boot, with one unified kernel image per kernel, `/boot/EFI/Linux/labyrinth-<kernel>.efi`: the kernel, its start-up image and its command line in one EFI program, signed when Secure Boot is set up. `loader.conf` (on the EFI partition) hides the menu (`timeout menu-hidden`), starts `labyrinth-linux-cachyos.efi` by default and has no editor (`editor no`). Hold the space bar while the computer starts to see the menu; after a start that did not reach the login screen it shows for 2 seconds ([below](#the-start-up-image)). It lists both kernels, the older versions, memtest86+, and Windows when its boot manager is on the same EFI partition |
| Kernel command line | `/etc/kernel/cmdline`, the installer's (`kernel_options`, the root, `rw`), and the drop-ins in `/etc/cmdline.d` (Labyrinth's own: `labyrinth-usb.conf`, `labyrinth-resume.conf`; Yggdrasil's: `yggdrasil-bootscreen.conf`, which holds `splash plymouth.ignore-serial-consoles` for the animation and the picture (so a firmware serial console, which systemd-stub adds to the line, does not switch Plymouth to its text view) and `splash` for the messages, and is written when the boot screen is switched on in Settings > Appearance > Boot screen); `labyrinth-boot-keeper` puts them together into each image |
| Snapshots | snapper on `@`: hourly, and before and after every update (`labyrinth-snapshot`, by two pacman hooks). The two newest from before an update are the boot menu's older versions (the fresh-install snapshot fills in until there are two), each with its own kernel and start-up image (`labyrinth-boot-keeper`); one starts with the system as the snapshot holds it, read-only, and what it changes there is gone at the next start ([RESCUE.md](RESCUE.md)). `labyrinth-rollback last-update` makes the one before the last update the system |
| Kernels | `linux-cachyos` (the default) and `linux-cachyos-lts`, each with its preset and unified kernel image |
| Root account | locked; the account made in the installer is in `wheel` and uses sudo |

Systems installed before systemd-boot (Labyrinth OS 1.0 and 1.1) keep GRUB with grub-btrfs, their kernels inside the root:
updates leave their boot loader as it is, and `labyrinth-rescue`, `labyrinth-rollback` and `labyrinth-selfcheck`
with `--fix-apparmor` or `--fix-kernel-line` still repair, roll back and change them the GRUB way. Their snapshots
start from GRUB's menu with a layer in memory over them, as the older versions do here, when they are from after the update that
brought `labyrinth-grub-snapshots` ([RESCUE.md](RESCUE.md#older-versions-on-grub)).

### Hibernation later

The install decides once whether the system can hibernate, by the free space, and Settings does not change it. Both ways below
are for a system that starts through systemd-boot; one that keeps GRUB has its command line in `/etc/default/grub`, which
neither of them changes.

To set it up where the install did not (`/` on btrfs; no swap file is made on another file system), free three times the
memory's size, then:

```
run0 labyrinth-install-bootfinish hibernation
```

It makes the swap file with its line in `/etc/fstab`, writes `resume=` and `resume_offset=` in the place of `noresume` and
builds the images again. It changes nothing else, and nothing at all on a system that hibernates into its swap file already.
A swap file that is there is taken as it is: when you made it anew by hand, for example after adding memory, run the command
again, since the new one lies elsewhere on the disk. A system that hibernates into the swap partition picked in the installer
gets the swap file in its place; restart it before you hibernate it again.

It stops, and says why, where hibernation cannot work or something is in the way:

- **There is a `/swap` without a swap file that can be used.** Delete it first: `sudo swapoff /swap/swapfile` (it may say that
  the file is not in use), then `sudo btrfs subvolume delete /swap`.
- **`/etc/kernel/cmdline` or another file in `/etc/cmdline.d` has `resume=`, `noresume` or `nohibernate`.** These words are
  yours and stay as they are.
- **`root=` on the command line is neither `UUID=` nor `/dev/mapper/`**, the two forms the installer writes.
- **An older version is running, or a rollback waits for the restart.** Start the system itself first.

To switch it off by hand:

```
sudo swapoff /swap/swapfile
sudo sed -i '\|^/swap/swapfile |d' /etc/fstab
sudo btrfs subvolume delete /swap
echo noresume | sudo tee /etc/cmdline.d/labyrinth-resume.conf
sudo mkinitcpio -P
```

Both ways the images are signed again when the Secure Boot keys are there, and the change counts from the next start.

### The start-up image

Two mkinitcpio hooks keep it small; neither runs on the live medium.

- **`labyrinth-gpu-firmware`** (added by `/etc/mkinitcpio.conf.d/labyrinth-gpu-firmware.conf`): only the NVIDIA open
  driver's firmware for the card's generation. It puts an empty file in the image in place of each other generation's GSP and
  microcode file, since mkinitcpio adds a module's firmware after the hooks and skips a file the image has. Both generations
  stay with no NVIDIA card, with cards of both kinds, or with a card older than Turing. `tests/test_gpu_firmware_hook.sh`.
- **`labyrinth-kms`** (in `kms`'s place, by `/etc/mkinitcpio.conf.d/zz-labyrinth-kms.conf`): adds what `kms` adds, without
  the modules blacklisted in modprobe.d; wherever nvidia-utils blacklists nouveau, nouveau and its firmware stay out. A
  blacklisted module never loads for a device, so nothing that starts changes. `tests/test_kms_hook.sh`.

On one computer with a Turing card, the start-up image was 58 MB with both hooks, against 223 MB without them. Each unified
kernel image on `/boot` holds one: once per kernel, and once per kernel of each older version in the menu.

A third drop-in, `/etc/mkinitcpio.conf.d/labyrinth-snapshot-volatile.conf`, adds systemd's `sd-volatile` hook to every image
built with the `systemd` hook, after the others, and leaves any other image (the live medium's, a busybox one) as it is. An
older version from the menu (`systemd.volatile=overlay` on its line) needs it: its root is the snapshot, read-only, under a
layer in memory that is gone at the next start. `tests/test_install_system.py` reads it with mkinitcpio's own settings, with
and without the installer's encryption drop-in, and checks that every other hook stays, `systemd` and `sd-encrypt`
included.

A fourth, `/etc/mkinitcpio.conf.d/labyrinth-boot-menu.conf`, appends the hook **`labyrinth-boot-menu`** (after `systemd`) to
every image built with the `systemd` hook on a system that starts through systemd-boot (where `/etc/kernel/cmdline` exists);
a system on GRUB, the live medium's image and a busybox one stay as they are. The hook puts `bootctl` and
`labyrinth-boot-menu-initrd.service` in the image, wanted by its `initrd.target`. The unit is the hook's own: both come from
`labyrinth-system-files`, the unit kept in `/usr/lib/initcpio/labyrinth` and nowhere among the system's units, so that a new
version of it makes mkinitcpio's pacman hook (which watches `/usr/lib/initcpio`) build every image again. Nothing requires
the unit: it waits for no device of its own (systemd mounts the firmware's variables before any unit), its failure is
ignored and its time is capped at 10 seconds.

`loader.conf` hides the menu (`timeout menu-hidden`). Early in every start, once a resume from hibernation has been tried,
that unit sets systemd-boot's one-shot timeout to 2 seconds (`bootctl set-timeout-oneshot 2`, the firmware variable
`LoaderConfigTimeoutOneShot`), and `labyrinth-boot-menu.service` removes it again (`bootctl set-timeout-oneshot ""`) once the
start reaches the login screen. systemd-boot reads the one-shot when it starts, removes it at once, and shows its menu with a
countdown from it: in systemd 262.2's `src/boot/boot.c`, `config_load_defaults` sets `force_menu` for it, and `menu_run`
counts a timeout above 0 down a second at a time, then starts the default entry. So:

- a start that reaches the login screen makes two firmware variable writes of Labyrinth's (systemd-boot adds a third when it
  removes a pending one-shot at the start), and the next start hides the menu;
- a start that fails or is switched off after the early unit makes one of Labyrinth's, and the next start shows the menu for
  2 seconds;
- a start that stops before the early unit (in the firmware, in the boot menu, or a crash in the first moments of the
  start-up image) writes nothing, and the next start hides the menu: hold the space bar. On an encrypted disk without
  hibernation the early unit runs before the password prompt, so a start stopped at the password shows the menu at the next
  one; with hibernation the resume attempt it follows waits for the swap file's disk, which the password opens, so a start
  stopped there leaves the menu hidden;
- an older version from the menu runs the early unit but not the late one, so the one-shot stays and the start after it
  shows the menu;
- a resume from hibernation never reaches the early unit and writes nothing: the menu stays hidden;
- after a firmware reset that clears its variables the menu is hidden, as `loader.conf` says;
- the first start shows the menu: the install sets the one-shot itself.

Nothing of Labyrinth's writes the persistent `LoaderConfigTimeout`, which every systemd-boot on the computer reads: the USB
stick's menu (its entries with speech, its 15 seconds and its beep) and another system's systemd-boot keep their own
settings. The one-shot is a firmware variable too, though, and whichever systemd-boot starts next takes it: after a start that
did not reach the login screen, or right after the install, a stick or another system's systemd-boot started next shows its
menu with a 2-second countdown in place of its own timeout, and the installed system's next start then hides the menu. A
timeout changed in the menu itself (its `+` and `-` keys) is systemd-boot's own write to the persistent variable: it holds at
every later start over `loader.conf`, in every systemd-boot on the computer, until `sudo bootctl set-timeout ""` removes it.
`tests/test_boot_menu_hook.sh` (the hook and the drop-in), `tests/test_boot_keeper.py` (both units, their packages,
mkinitcpio's pacman hook, the install's one-shot, and that nothing writes the persistent variable) and
`tests/test_install_system.py` (the drop-in with mkinitcpio's own settings).

A fifth, `/etc/mkinitcpio.conf.d/labyrinth-plymouth-font.conf`, appends the hook **`labyrinth-plymouth-font`** to every
image's list, after plymouth's wherever that is (Settings' boot screen places plymouth after `kms`). The boot screen draws its
text (the password prompt, its dots at every key, a message) with Plymouth's label-freetype, the only text plugin plymouth's
own hook puts in the image, and label-freetype asks `/usr/bin/fc-match` for a font through the image's shell, twice per
text, before it takes the font that hook copied to `/usr/share/fonts/Plymouth.ttf`. The image has no fontconfig, so each ask
logged `sh: /usr/bin/fc-match: not found`. The hook writes an `fc-match` there that answers nothing: label-freetype takes the
same font, the text looks the same, and the journal stays clean. It adds one 190-byte script and only to an image that has
label-freetype and neither label-pango nor another fc-match; an image without Plymouth, the live medium's among them, stays
as it is. The two short-lived shells per text stay: only label-pango asks no shell, and it needs pango, cairo, glib and
fontconfig, about 6 MB more in every compressed image. `tests/test_plymouth_font_hook.sh` (the hook, its `fc-match` asked
as label-freetype asks, and the drop-in) and `tests/test_install_system.py` (the drop-in with mkinitcpio's own settings).

A sixth, `/etc/mkinitcpio.conf.d/labyrinth-boot-fat.conf`, puts the module `vfat` in the images of a system that starts through
systemd-boot, where `/boot` is a FAT file system. `/etc/fstab` asks for `/boot`, and a start that cannot mount it stops there. That
is so when the kernel that starts is not the one whose modules are on the disk, after a power cut early in a kernel update for one.
(A drop-in of a person's own that is read after it and sets `MODULES` anew leaves `vfat` out again.)
`tests/test_install_system.py`.

A seventh, `/etc/mkinitcpio.conf.d/labyrinth-disk-link.conf`, appends the hook **`labyrinth-disk-link`** to every image's
list. It is for an encrypted system, with GRUB and with systemd-boot. When a USB stick holds a copy of the system's disk, both
file systems have the same UUID, but `/dev/disk/by-uuid` has only one link for them, and a stick with a RAID gets it every
time. The installer used to write that UUID into `/etc/fstab`, so such a system started with `/home` and the logs of the
stick. Now `/usr/lib/udev/rules.d/66-labyrinth-disk-link.rules` takes the link from every disk but the opened
`labyrinth-root`, and nobody's `/etc/fstab` has to change. The hook puts the rule in the image and tells it the UUID: the name
of an empty folder in `/var/lib/labyrinth/own-uuid`, read from the opened disk itself each time an image is made; when it
cannot be read, mkinitcpio's output says so. A btrfs that you have extended over several disks is left alone, since all of
them have its UUID. After a change of the UUID (`btrfstune -u`) the rule does nothing until `sudo mkinitcpio -P`, or the next
kernel update, has made the images again. If you plug in a copy of your own disk on purpose, you find it by its other names,
such as `/dev/sdb2` or those in `/dev/disk/by-id`, and not in `/dev/disk/by-uuid`. `tests/test_disk_link_hook.sh` (the hook,
the drop-in and the rule) and `tests/test_install_system.py`.

An eighth, `/etc/mkinitcpio.conf.d/labyrinth-num-lock.conf`, appends the hook **`labyrinth-num-lock`** to every image built
with the `systemd` hook. Linux starts with Num Lock off on a computer that starts through UEFI, whatever the firmware's own
setting is, so digits typed on the number pad were missing from the disk's password, while the login screen and the desktop
have Num Lock on. The hook puts `setleds` and `labyrinth-num-lock.service` in the image, and the unit switches Num Lock on
for the console before the password is asked for. The boot screen (Plymouth) does not ask the console: it reads the keyboards
itself, with the layout from the image's `/etc/vconsole.conf`, and starts with Num Lock off. For it the unit puts a copy of
that file in its place, made by the hook, with the option `numpad:mac`: the number pad then types digits whether Num Lock is on
or off. The system's own `/etc/vconsole.conf` stays as it is. Two kinds of computer stay as they were:

- a laptop, or any other portable computer, as its firmware describes it, and one whose firmware says "unknown": on some
  laptops the letters in the middle of the keyboard type digits while Num Lock is on. The Num Lock key works at the prompt as
  before;
- one whose login screen has Num Lock off: the choice in Settings > Peripherals > Keyboard > Num Lock at sign-in
  (`/var/lib/yggdrasil/greeter/numlock.conf`), and without one `numlock = off` in `/etc/yggdrasil/greeter.conf`. The image
  holds the choice from when it was made, so after a change the password prompt follows at the next kernel update, or after
  `sudo mkinitcpio -P`.

On a system that starts through GRUB with an encrypted `/boot`, GRUB asks for the password first, and this changes nothing
there. `tests/test_num_lock_hook.sh` (the hook, the drop-in and the unit) and `tests/test_install_system.py`.

A ninth, `/etc/mkinitcpio.conf.d/labyrinth-plymouth-card.conf`, appends the hook **`labyrinth-plymouth-card`** to every image's
list, after plymouth's. With the graphical boot screen on, some starts of an encrypted system showed nothing for 8 seconds, and a
password typed in that time was lost. Plymouth looks at a graphics card the moment its driver adds it, but it may not search the
card for screens itself. The kernel does that a few milliseconds later, for its own console, so a boot screen that was faster
found no screen, and nothing told it to look again before its timeout (`DeviceTimeout`, 8 seconds). The hook puts
`90-labyrinth-plymouth-card.rules` in the image. When the console's frame buffer appears, which is right after the kernel's
search, this udev rule sends a change event for the graphics cards, and Plymouth looks again. A boot screen that is already
there stays as it is while its screens are the same, and a screen that it missed the first time is added. Only an image with
Plymouth gets the rule, and the installed system's own udev never reads it.
`tests/test_plymouth_card_hook.sh` (the hook, the drop-in and the rule) and `tests/test_install_system.py`.

## How it is tested

- `tests/test_install_system.py`: Labyrinth's installer settings, lists and image files; with
  `LABYRINTH_INSTALL_PROGRAM_TEST=1` it runs Yggdrasil's install program's own tests on Labyrinth's files (CI does, with
  Yggdrasil's main).
- `tests/test_install_cleanup.sh` on the built `labyrinth-install-cleanup`, against a made-up target root.
- `cargo test` in `packages/tools`, on made-up systems: the clean-up, the last checks (with unified kernel images built from
  a test stub: the drop-ins, the one rebuild and its check, the default), the keeper, the rollback's boot files, the rescue's
  repair and the hardware setup. `tests/test_boot_keeper.py` checks the units of the keeper and of the boot menu, the pacman
  hook, the package's lines and the keeper's link in snapper's plugin folder.
- An unattended install in a virtual machine: `scripts/vm/run-iso.sh` with a plan (Yggdrasil's INSTALLER.md, "An unattended
  install in a virtual machine").

## Secure Boot

**To have it set up**, clear the firmware's Secure Boot keys before the install ("clear the Secure Boot keys", "reset to setup
mode" or the like in its settings; with Windows on the computer, save its BitLocker recovery key first). After the install,
let the new system start once, then switch Secure Boot on in the firmware's settings if it is not on already. Without cleared
keys the system installs and starts as before: leave Secure Boot off then, since the firmware's factory keys refuse this
systemd-boot. Encryption works the same without it: a computer that is lost or stolen while switched off keeps its data.
What Secure Boot adds is against somebody who changes the boot partition and gives the computer back, and so would catch the
password at the next start ([HARDENING.md](HARDENING.md#known-limitations)).

The switch is one line in `labyrinth-installer.conf`, `secure_boot = yes`. With `no` the installer's window and its log say
nothing of a set-up, and no key is made; the fingerprint reader's entry leaves `installer-extras.json` with it.

The install sets Secure Boot up where the computer allows it (what the install program does is in Yggdrasil's INSTALLER.md,
"Secure Boot"): its own keys made with sbctl, Microsoft's kept in the firmware, and everything the firmware starts signed with
those keys: systemd-boot's program on the EFI partition (and the firmware's fallback copy, `EFI/BOOT/BOOTX64.EFI`, on an EFI
partition the install formatted), the system's own signed copy of it
(`/usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed`, which bootctl copies at systemd's updates), every unified kernel
image and memtest. A bare kernel is never signed, and none lies on `/boot`: it would start with any start-up image and command
line. The keys are enrolled at the new system's first start, and Secure Boot checks from the start after that, once the
firmware's Secure Boot option is on.

- **Only where the computer allows it.** The install sets it up when the firmware is in setup mode (no platform key enrolled;
  the firmware's "clear the Secure Boot keys" or "reset to setup mode") and there is no other system's boot loader on the EFI
  partition (Windows' `Microsoft` folder is fine; a PC maker's folder such as `EFI/HP`, `EFI/Dell` or `EFI/Lenovo` counts as
  another system, and so do an `EFI/systemd` or `EFI/Linux` already there and the `EFI/Labyrinth` folder of an earlier install
  on GRUB; the install log names the folder that stopped it). A boot loader of another system is not signed with these keys
  and may stop starting. Systems on other disks are not checked: those Microsoft did not sign stop starting once Secure Boot is
  on. Clearing the firmware's keys can also empty its revocation list (dbx) on some computers, which the install does not
  restore. Yggdrasil's INSTALLER.md, "Secure Boot", has the full list. Otherwise the log says why it was not set up and the
  system installs and starts as before. The Labyrinth stick itself is not signed with these keys: it starts only with Secure
  Boot off, so install with it off, or with the keys cleared.
- **No TPM needed.** The firmware checks each unified kernel image's file: the kernel, its start-up image and its command line
  under one signature, so a changed byte in any of them does not start. Under Secure Boot the image's stub
  (`labyrinth-boot-stub`) ignores options a menu entry passes, and the menu has no editor to pass them; it never takes a
  start-up image, credentials or add-ons from outside the image ([HARDENING.md](HARDENING.md#the-start)).
- **Updates keep it signed.** The keeper signs every image that it makes, the system's own and the older versions', with
  `sbctl sign -o` once the keys exist. While Secure Boot is on it puts no unsigned one on `/boot`: without the keys the old one
  stays, and the update says so. It also signs systemd-boot's program and the memory tester when their packages have changed them,
  both on the root, and `systemd-boot-update.service` puts the first one on the EFI partition at the next start, once the keeper
  has found it whole and signed ([HARDENING.md](HARDENING.md#the-start)). The first start's enrollment checks every file in
  sbctl's list and every image under `/boot/EFI/Linux` and `/boot/snapshots` first, and enrolls nothing when one is unsigned.
- **No snapshot has the keys.** `/var/lib/sbctl` is a subvolume of its own, which `labyrinth-install-cleanup` makes before the keys
  are made, and a rollback takes the present ones along ([HARDENING.md](HARDENING.md#the-secure-boot-keys)).
- **Other keys later, or the first ones:** `labyrinth-boot-keeper new-keys` ([RESCUE.md](RESCUE.md#new-secure-boot-keys)).
- **Only its own disk.** On an encrypted install every signed image knows the disk that the system is on, and starts no other one
  ([HARDENING.md](HARDENING.md#the-computers-own-disk)). That needs btrfs for `/`: with ext4 or XFS on an encrypted disk
  Secure Boot is not set up, and the install's log says why.
- **Kernel and modules.** linux-cachyos does not lock the kernel down under Secure Boot, and module signing is not enforced, so
  modules load as before. The prebuilt `-nvidia-open` modules are signed by the kernel build's own key; modules built by DKMS
  load as before. Settings' GPU unlock refuses to arm under Secure Boot: its module is signed only with DKMS's key, which
  nothing enrolled trusts ([GPU_UNLOCK.md](GPU_UNLOCK.md)).
- **fwupd.** A UEFI capsule update (the computer's own firmware) starts fwupd's EFI program once, at the next start. When the
  keys are there, that program is signed with them (`labyrinth-fwupd-secure-boot`, run by a pacman hook once
  fwupd-efi's program is installed, so a plain `pacman -S fwupd` is covered too) and fwupd is told to start it without shim.
  Removing fwupd-efi takes it out of sbctl's list (a second hook). A third one makes the signed copy anew, at an upgrade of
  fwupd-efi and right before every other run of sbctl's hook: sbctl reads the copy that is there first, and one that a power cut has
  damaged made it fail at every update, or crash before it had signed the rest of its list.
- **Rescue and rollback.** The stick needs Secure Boot off ([why it is not signed](HARDENING.md#the-secure-boot-keys)), and the keys
  stay in the firmware. A repair from it, and a rollback
  from it or from the installed system, sign inside the installed system with its own keys ([RESCUE.md](RESCUE.md)), so it
  starts again once Secure Boot is back on. The rescue says when it can be, and while it is set up and off `labyrinth-selfcheck` warns
  and, as root with `--secure-boot`, says the same (both on systemd-boot only). Where the install did not set it up, leave it off.
- **Games.** Whether Linux anti-cheat (EAC and BattlEye through Proton) accepts a game with Secure Boot on has not been tried.

Secure Boot is set up on encrypted and unencrypted installs alike. It checks what the firmware starts, not the files the
system reads after that: on an unencrypted disk, anyone who holds the disk can change the system's own files and read the
signing keys in `/var/lib/sbctl/keys`; encryption covers both.

The image carries `sbctl` and no keys of its own: every install makes its own. `tests/test_install_system.py` checks that
`profile/airootfs` holds none; the built image is checked in [RELEASE_CHECKS.md](RELEASE_CHECKS.md).

## Known limitations

- The stick itself starts only with Secure Boot off or with the firmware's keys cleared ([above](#secure-boot)).
- systemd-boot lists Windows only when Windows' boot manager is on its EFI partition. A Windows on another disk starts from
  the firmware's own boot menu (F12 on Dell, F11 or F8 on many others).
- When the firmware has lost Windows' own boot entry (after a reset of its settings, for one), Windows makes it again the next
  time it runs and puts itself first: from then on the computer starts Windows. Choose `Labyrinth` in the firmware's boot menu
  once, and put it first again in its settings or with `efibootmgr` (`sudo efibootmgr` lists the entries, `sudo efibootmgr -o
  0003,0000` sets their order). While its entry is there, Windows leaves the order as it is.
- The fingerprint reader can be used only with Secure Boot on and the system disk encrypted ([HARDWARE.md](HARDWARE.md)).
- After an install from the stick's "run from memory" entry the boot menu has no memory tester yet: that medium is not mounted,
  so memtest86+'s files are not copied from it. The package's next update (or `sudo pacman -S memtest86+-efi`) brings them, and
  the menu then lists it.
