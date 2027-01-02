# Rescue from the USB stick

When an installed Labyrinth OS no longer starts, the Labyrinth USB stick puts it right: it repairs the boot loader, undoes the
last rollback, rolls the system back to a snapshot, or opens a shell inside it. There is no second image: the stick that installs Labyrinth is the
rescue medium. The boot loader is systemd-boot; systems installed before it (Labyrinth OS 1.0 and 1.1) start through GRUB,
and the rescue repairs each the way it was installed.

## When to use it

- **The boot loader does not come up** (a firmware update dropped its boot entry, the EFI partition was overwritten, a file of
  the boot loader or a start-up image is gone): repair the boot loader.
- **The boot loader comes up but the system does not**, and none of the older versions in the boot menu helps either (hold the
  space bar while the computer starts; on GRUB, the snapshots submenu): roll back to a snapshot.
- **A text screen says "Labyrinth OS couldn't finish starting"** (systemd's emergency mode: a disk that `/etc/fstab` names is
  gone, the root file system cannot be opened): it names what helps, in this order: put back the disk that was taken out, the
  other kernel from the start menu, an older version from it, the stick. The root account is locked, so
  nobody can sign in there; Enter tries the same start once more. The words are in
  `/usr/lib/systemd/system/emergency.service.d/10-labyrinth.conf`, a part of `labyrinth-system-files`; a start-up image has them
  from the next time it is built.
- **The desktop comes up and says that `/boot`, or the EFI partition beside it, is not mounted**: the start goes on without
  them.
  Without `/boot` no kernel can be updated (`00-labyrinth-boot-mounted.hook` stops pacman before it changes anything). Without
  the
  EFI partition beside it updates go on, but those of the boot loader do not get there. `run0 labyrinth-package-hold repair`
  tries
  to mount it. When it cannot be mounted: repair the boot loader.
- **Anything else** inside the installed system (a package to remove, a setting to undo, a file to rescue): the shell.

When the menu works, an older version from it and `labyrinth-rollback` on the installed system are quicker; the stick is for
when they cannot be reached. An older version started from the menu is the system as the snapshot holds it, read-only: what
changes in it is gone at the next start. **Restart into…** in Settings > Restore points starts one once, without the menu. The desktop says then that it
is an older version, but not in a restore point from before the update that brought this: restart to come back to the system. To keep the older version, start
normally and run `run0 labyrinth-rollback N` (or `last-update`) there, or roll back from the stick; on systemd-boot `labyrinth-rollback` does not run inside an older version, whose `/boot`
is read-only. Where `/var` or `/var/lib/pacman` is mounted from elsewhere, do not install, update or remove a package in an older version: the
package database there is today's and would keep the change for good, while the files are gone at the next start. pacman stops with that
reason, but not in a snapshot whose `labyrinth-tools` is from before this check.

## A hibernated system

While the system is hibernated, the boot menu shows no older version. They are not deleted. An older version works on the same
home folders as the system, and when the hibernated system comes back after that, it damages your files. So the older versions
leave the menu before the computer switches off, and are back as soon as the system is (`labyrinth-boot-menu-hide.service`).
To start one, start the system first and shut it down normally.

Systems that start through GRUB leave the snapshots in the menu. One that starts as an older version
([below](#older-versions-on-grub)) looks for the hibernated system itself, and starts the computer again instead. Any other snapshot
looks for nothing: never start one of those while the system is hibernated.

When the hibernated system does not come back and does not start normally either, start the stick: the rescue finds the memory
image and discards it after a yes ([step 3](#the-steps)). What was open and not saved is lost then. The older versions are in
the menu again after the next normal start, and also after a boot loader repair or a rollback from the stick (step 4 and
step 5).

## Older versions on GRUB

A system installed before systemd-boot (Labyrinth OS 1.0 and 1.1) has its snapshots in GRUB's menu, under "Labyrinth OS
snapshots", each with an entry per kernel. A snapshot is read-only, and no login screen comes up on a root that nothing can be
written to (the first thing that fails is systemd-logind, which cannot make its folder in `/var/lib`): the screen stays black.
`labyrinth-grub-snapshots` gives an entry what an older version has on systemd-boot, a layer in memory over the snapshot. The
desktop comes up, what is changed in the system there is gone at the next start, and the home folders are the real ones.

An entry gets it when the snapshot can start that way: its start-up image has systemd's `sd-volatile` hook, its kernel has its
modules in the snapshot, and the snapshot has a `labyrinth-tools` that looks for a hibernated system on GRUB too (and nobody has
switched that look off there). So it is for
snapshots from after the update that brought this, and an older one stays as it was. Such a snapshot can still be put back with
`labyrinth-rollback`, from the running system or from the stick. The journal says which ones they are, and why:

    journalctl -t labyrinth-grub-snapshots

- grub-btrfs' service runs the program over each new menu, in the place of GRUB's own check, and the program runs that check too. Only
  when that check fails does the old menu stay. `grub-mkconfig` runs it as well. After `/etc/grub.d/41_snapshots-btrfs` was run by
  hand, run `grub-mkconfig -o /boot/grub/grub.cfg`, or no entry has the layer until the next snapshot.
- To switch this off, set `GRUB_BTRFS_SCRIPT_CHECK=grub-script-check` (or another check) in `/etc/default/grub-btrfs/config`. Ours then
  leaves the menu alone, and a read-only snapshot has no desktop.
- **Restart into…** in Settings > Restore points is there for those that come up with a desktop. GRUB clears the choice before it starts
  the older version, so the start after it is the normal one. Only when the computer is switched off in that very moment can the
  older version start once more. Restart the computer then, and the normal system starts. With `/boot` on a partition of its own, or a
  `grub.cfg` that you have signed for GRUB, nothing can be started once, and Settings says why. To switch this off:
  `chmod -x /etc/grub.d/43_labyrinth-start-once`, until the next update of `labyrinth-tools`. A `grub.cfg` that you wrote yourself is
  never changed for this: Settings then says why nothing can be started once.
- A snapshot that can be written to (`snapper create --read-write`) starts as it is, and keeps what is changed in it.
- With `/boot` on a partition of its own (the installer never made one) all snapshots start with the kernels that are there now.
  One that lacks the modules of such a kernel stays as it was. After you have made a start-up image by hand there, run
  `grub-mkconfig -o /boot/grub/grub.cfg`, so that the entries are looked at again. I have only tested this case with made-up files,
  not with a computer's start.
- A kernel line with signs that GRUB reads in its own way (`\`, `'`, `;`, or an odd name of the root's subvolume) stays as it was.
- After you have put back an older `labyrinth-tools`, restart `grub-btrfsd.service` or the computer. Until then the service asks for
  a program that is not there any more, and the menu stays as it is.

## When an update was cut short

pacman was killed in the middle of an update, or a kernel's start-up image could not be made, and the computer still runs:
do not restart it, and do not let it hibernate. `/run/labyrinth-update-problem.json` says what is wrong, as far as it was
noticed ([CONTRACTS.md](CONTRACTS.md), "How it ended", has what is looked at). When it says "Your computer
still starts normally", only a fallback image or a second kernel is unfinished, and a restart is fine. After a power cut in the
middle of an update, and after a restart in spite of that file, the next start writes it again when the computer still starts
(not the one that says a restart is fine). This installs the packages again and makes their images:

    run0 labyrinth-package-hold repair

It also works in the shell inside the system that the stick opens (step 6 below), there without `run0`. Another update does
not do that: pacman takes a package that is only half there for installed, and leaves it out. When pacman
stops all the same, or the computer no longer starts, roll back to the snapshot from before the update: with `run0
labyrinth-rollback last-update`, or from the stick (below); on GRUB an older version from the boot menu can do that too. Where the
package database was already mounted from elsewhere when that snapshot was made (step 5), no rollback to it is possible: finish the
update in the stick's shell (step 6).

## The stick

The Labyrinth ISO, written as [FIRST_BOOT.md](FIRST_BOOT.md#1-flash-the-usb-stick-on-windows) says. Start it through UEFI
from the firmware's boot menu (F12 on Dell, F11 or F8 on many others), with Secure Boot off: the stick is not signed for it, since a
signed one would start anything on a computer that is to start only its own system
([HARDENING.md](HARDENING.md#the-secure-boot-keys)).
The installed system's keys stay in the firmware. On systemd-boot a repair or a rollback from the stick signs inside the
installed system with its own keys, so it starts under Secure Boot again. The rescue looks at that and says when Secure Boot can be on
again ([step 7](#the-steps)). When it does not say so, run `run0 labyrinth-selfcheck --secure-boot` in the installed system:
while Secure Boot is set up and off, it says whether to switch it on. Otherwise leave it off. On GRUB neither says anything
about it, and a repair signs nothing (step 4): with keys of your own there, switch it on again once GRUB's files are signed
again.
The stick's menu counts down from 15 seconds, with a beep. It starts at 2 seconds instead, once, when the installed system
left systemd-boot a request for a 2-second menu at the next start: right after the install, or after a start that ran the
early step of its start-up image (INSTALLER.md, "The hidden menu") but did not reach the login screen. The stick's
systemd-boot takes that request, and the installed system's next start then hides its menu. Any key stops the countdown. Then pick one of the stick's menu entries:

- **Labyrinth OS rescue**: the live system without its desktop; the rescue starts by itself on the first text console.
- **Labyrinth OS rescue with speech**: the same, read aloud: archiso's console speech asks which sound card to speak on when
  there are several, then espeakup reads the console. The rescue writes plain lines only (nothing drawn on the screen), so
  every question is read as it comes.

The entries add `labyrinth.rescue=1 systemd.unit=multi-user.target systemd.wants=labyrinth-rescue.service` to the kernel's
command line; `labyrinth-rescue.service` (on the stick only) runs the rescue on the first console in place of its login
prompt. When a session ends it waits for Enter, then starts again; Ctrl+Alt+Delete restarts the computer.

From the live desktop (the stick's normal entries) the same rescue runs in a terminal (Super+Return):

    run0 labyrinth-rescue

`run0 labyrinth-rescue --dry-run` prints the commands of every step and runs none of them (it only lists the disks with
`lsblk`); it shows the repair for both boot loaders, since it mounts nothing and cannot tell which the system has.
`--device DEV` names the installed system's partition when the rescue should not look for it.

## The steps

Every step is shown before it runs and asked with yes or no; Enter alone is no. Nothing on a disk changes without a yes.

1. **Find the installed system.** `lsblk` lists the disks; the rescue looks for a btrfs or encrypted (LUKS) partition on a disk
   other than the stick. With one, it says which; with several, it lists them and asks for a number. An encrypted partition
   whose label says that it holds something else of a system (`Labyrinth-home-crypt`) is not among them.
2. **Open it**, when it is encrypted: `cryptsetup open PARTITION labyrinth-root`, the name the installed system gives it
   itself. cryptsetup asks for the disk password (the one typed at each start) on the console; a wrong one can be tried
   again. A partition that is open already is used as it is and left open.
3. **Look for a hibernated system.** Changing the files of a hibernated system damages its file system when it comes back, so
   before any other step the rescue looks for the image hibernation leaves in the swap: in each swap file and partition that
   the system's `/etc/fstab` names, and nowhere else (the installer's swap file is in it). It reads only, and it mounts the
   disk read-only without replaying btrfs' log, which a plain read-only mount would write.
   - **An image waits:** nothing else runs. Start the computer normally once, shut it down (not hibernate) and come back; or,
     when it does not start, discard the image after a yes of its own. What was open and not saved is then lost, and the next
     start is a normal one. Discarding puts the swap signature back, the ten bytes the kernel itself puts back when it
     resumes, and writes nothing else.
   - **It cannot be checked** (an encrypted swap that is not open, a swap file that is not there): the rescue says why,
     and goes on only after a yes that the system was shut down. An encrypted swap partition that the installer made needs no
     answer: the running system opens it with a key file on its own disk, the start-up image does not, so nothing comes back
     from it. That is so as long as `/etc/crypttab` and the kernel's command line are as the installer wrote them.

   `labyrinth-rollback` makes the same check before a rollback and an undo, on the installed system too, and refuses the same
   way: `labyrinth-rollback discard-hibernation` discards the image, and `--swap-unchecked` goes on when the swap cannot be
   checked. On the running system, whose file system is in use already, a swap that cannot be checked is only said.

   **Then for a repair of `/boot` that was cut short**, at the top of the btrfs, read-only. When there is one, the rescue
   [goes on with it](#a-boot-that-the-file-check-cannot-repair) or stops: no other step runs before the files are back.

   **Then the snapshots, read-only**: `labyrinth-rollback --device DEV list` shows the snapshots (number, date, kind, description).
   When it cannot read them (not Labyrinth's layout, no snapshots), the session offers no rollback.
4. **Repair the boot loader.** The rescue mounts the system (`@`) at `/run/labyrinth-rescue/root`, with its boot partitions
   as the system's `/etc/fstab` names them: `/boot`, and the EFI partition at `/boot`, at `/efi` beside a boot partition, or
   on GRUB at `/boot/efi`. When the fstab names no EFI partition there, this disk's EFI partition is used. The system's own
   files say how it starts: systemd-boot when it has `/etc/kernel/cmdline`, else GRUB. Every program then runs inside the
   system (`arch-chroot`), so its own programs, settings and Secure Boot keys are used; the files the rescue writes itself
   are made beside the old ones, written to the disk, and change places with them
   ([HARDENING.md](HARDENING.md#a-power-cut-while-boot-is-written-to)). Before "Run them?" the rescue lists the steps, with
   what it found decided; which kernel's copy has to be written it finds out when it comes to that. Each of these partitions
   gets the file check of a start before it is mounted (`fsck.fat -a`), which repairs what a power cut left there. It runs again
   while it finds something, three times at most. Before each run the same check looks without changing anything (`fsck.fat -n`),
   and when that has not come to its end after a minute, the one that repairs is not started. When damage is left that it cannot
   repair, the rescue offers to [make the file system new](#a-boot-that-the-file-check-cannot-repair), and without a yes it does
   not repair the boot loader.

   A system on systemd-boot with `/var` on a partition of its own keeps its start-up images and its Secure Boot keys there. The
   rescue mounts it before all this, also from a second disk when `/etc/fstab` names it by its UUID. An encrypted one, which
   `/etc/fstab` has to name as `/dev/mapper/NAME`, it opens with the key file that the system's `/etc/crypttab` has for that
   name (without one in the line, `/etc/cryptsetup-keys.d/NAME.key`), or, when that is not there or does not open it, with its
   password after a yes. Two cases it leaves alone, and says so: a `/var` that is named like `/dev/sdb3`, since the disks may be
   counted in another order today, and a `/var` on a second disk while the system's own disk has a copy in the computer. The
   `/var` may belong to the other one, which may be hibernated: take the copy out first. Without that partition nothing is
   repaired. (GRUB, whose start-up images are in `/boot`, is written all the same; the rescue then says that it could
   look neither for Secure Boot keys nor for what a kernel misses.) The same goes for `/var/lib` and its folders `pacman`,
   `sbctl` and `labyrinth`; what else is mounted below `/var/lib`, such as Docker's folder, does not matter for the repair. A line with `noauto` counts as
   well, since the folder on `/` is not what the system has there.

   **On systemd-boot**, as the installer left it:

       bootctl install --esp-path=/boot --variables=no --random-seed=no --make-entry-directory=no
       efibootmgr -q -c -d DISK -p N -w -L Labyrinth -l '\EFI\systemd\systemd-bootx64.efi'
       labyrinth-boot-keeper preset
       depmod VERSION
       mkinitcpio -P
       sbctl sign-all
       labyrinth-boot-keeper sync

   - **The boot loader.** `bootctl install` (with `--esp-path=/efi --boot-path=/boot` when the EFI partition is at `/efi`)
     only when the EFI partition holds no other system: no folder under `EFI` but `BOOT`, `systemd` and `Linux`. Otherwise
     (Windows' EFI partition, say) bootctl would also replace the firmware's fallback copy, `EFI/BOOT/BOOTX64.EFI`, which is
     the other system's; the rescue then copies systemd-boot's program to `EFI/systemd/systemd-bootx64.efi` itself, as bootctl
     copies it (the system's signed copy, `systemd-bootx64.efi.signed`, when it has one), and writes `loader/entries.srel`
     when it is missing. Either way it checks that the program on the EFI partition is the system's: in a chroot bootctl may
     exit 0 having done nothing. Before that it looks whether what would be copied is whole and, when the system has Secure Boot
     keys, signed with them; when it is not signed it signs it, inside the system. If the system has none that would start the
     computer (an update of systemd was cut short), the one on the EFI partition stays, the rest is repaired, and the end says so:
     `pacman -S systemd` in the shell step brings a whole one, and then this step once more.
   - **The firmware's boot entry**, right after the program is in place, so that a later step that fails does not leave the
     firmware without it: efibootmgr writes it when the firmware has none that starts `\EFI\systemd\systemd-bootx64.efi`
     from this EFI partition (its PARTUUID); another disk's systemd-boot does not count. `DISK` and `N` are the EFI
     partition's disk and number. When it fails, the rescue says so and goes on; the shell step can run the line again.
   - **What the menu needs.** `loader/loader.conf` on the EFI partition when it is missing or empty, with the lines the
     install leaves: `timeout menu-hidden`, `editor no`, `default labyrinth-linux-cachyos.efi`.
   - **What mkinitcpio needs.** `labyrinth-boot-keeper preset` puts back the preset of a kernel that has none (an update cut
     short leaves it as `.pacsave`): mkinitcpio makes nothing for such a kernel, and says nothing. When that program does not
     run, the rescue says so and goes on with the presets that are there. `depmod` runs for each kernel whose modules are not
     listed: `modules.dep` or `modules.devname` is missing or empty (an update was cut short after the kernel was unpacked), or
     `modules.dep` lacks a module of the package (a full disk). Without the lists mkinitcpio puts not one module into the image
     that starts by itself. So when they are still not whole after `depmod`, which on a disk that takes nothing more says so
     and ends as if all were well, the repair stops, and every image stays as it is. Then each kernel's copy, where its preset
     names it (`/var/lib/labyrinth/boot/vmlinuz-<kernel>`, or on a system with an earlier version's preset
     `/boot/vmlinuz-<kernel>`; mkinitcpio reads the version from it), from the system's own
     `/usr/lib/modules/<version>/vmlinuz` when it is missing or is another kernel's (a rollback cut short leaves the newer
     kernel's copy over the older modules).
   - **The images.** `mkinitcpio -P` builds every start-up image again and has `labyrinth-boot-keeper` make its unified kernel
     image of it (by an earlier version's preset it makes that itself), signed when the system has its Secure Boot keys
     (`/var/lib/sbctl/keys`). With those keys `sbctl sign-all` signs the rest of sbctl's list again, fwupd's program for one.
     Before that, each signed copy that sbctl keeps beside a program (`fwupdx64.efi.signed`) is made anew: a damaged one makes
     sbctl fail, and one that is cut in half makes it crash before it has signed the rest. When a copy cannot be made anew, the
     rescue says why and has the files of the list signed one by one.
     sbctl would also sign a file that is cut short: while one of the list is, the rescue names it and has `sbctl sign FILE` sign
     each of the others. `sbctl sign-all` exits 1 when a file in its list is gone (of a package that was removed): the rescue goes
     on, says that not every file was signed, and does not end with "systemd-boot is repaired"; `sbctl remove-file FILE` in the
     shell step takes a gone file out of the list. The memory tester is left to the system's next start. When `mkinitcpio` ends
     with an error the rescue goes on to that all the same. It does not end with "systemd-boot is repaired" either: what mkinitcpio said stands above, and the look
     at the end names what the computer lacks to start by itself. Of the other kernels it names only an image of
     `default_uki` that is cut short or, on a system with sbctl's keys, not signed; for the rest what mkinitcpio said
     counts. mkinitcpio also ends with an error when a preset that is not Labyrinth's makes an image that nothing signs, and
     Secure Boot is on or the firmware has the system's keys. `sbctl sign FILE` in the shell step signs it. One that is cut
     short must not be signed: `mkinitcpio -P` makes it again.
   - **The older versions.** `labyrinth-boot-keeper sync` makes the menu's older versions again, signed with the system's
     keys. When it fails, on a damaged `/boot` for one, the rescue says so and goes on: they follow at the next snapshot, or
     `labyrinth-boot-keeper sync` in the shell step.

   Any other step that fails (the boot loader, `loader.conf`, `depmod`, a kernel copy) stops the repair: what follows it is not
   run, and the shell step can look into it. A system whose `/etc/fstab` names its EFI partition at `/efi`
   but no boot partition at `/boot` is not repaired, since the unified kernel images would land on the system's own partition.

   **On GRUB** (a system installed before systemd-boot), as the installer did it:

       grub-install --target=x86_64-efi --efi-directory=/boot/efi --bootloader-id=Labyrinth --recheck
       grub-install --target=x86_64-efi --efi-directory=/boot/efi --removable
       grub-mkconfig -o /boot/grub/grub.cfg

   The second line, the firmware's fallback copy (`EFI/BOOT/BOOTX64.EFI`), only when the EFI partition holds no other system
   (Windows keeps its own there); when it fails, the rescue goes on, as GRUB's own copy is in place. The first grub-install
   also writes GRUB's firmware boot entry again. GRUB is written for a start with Secure Boot off, as those systems were
   installed, and nothing is signed. When such a system has sbctl's keys all the same (Secure Boot set up on it by hand),
   the rescue says so before "Run them?": leave Secure Boot off, or sign GRUB's files in the shell step (`sbctl sign-all`,
   after any grub-install options that set-up used) before switching it on. When sbctl crashes there, a signed copy beside a
   program is damaged: delete it (for fwupd `/usr/lib/fwupd/efi/fwupdx64.efi.signed`) and run `sbctl sign-all` again, which
   makes it anew. An encrypted disk needs nothing more: grub-install finds the system's `GRUB_ENABLE_CRYPTODISK=y` and builds the disk's decryption into GRUB.

   **At the end**, with either loader, the rescue looks at what the system starts with, as the look after an update does: the
   installed kernel, the list of its modules, and the files that its preset names. When something is missing all the same, it
   says what, and does not call the system repaired: mkinitcpio makes nothing for a kernel that an update left half unpacked,
   and says nothing either. The next step can take the system back to a snapshot from before that update, unless the package database was
   already mounted from elsewhere when that snapshot was made (step 5): then finish the update in the shell (step 6).
5. **Undo the last rollback, or roll back to a snapshot** (`labyrinth-rollback` calls it a restore point, as Settings does). When the system was rolled back and the one from before that is
   still kept, the rescue names it and offers to undo the rollback: `labyrinth-rollback --device DEV --dry-run undo` shows what
   it will do, and after a yes `labyrinth-rollback --device DEV --yes undo` does it. It needs no snapshot, so it is offered also
   when the snapshots cannot be read. A rollback made in the same session is not offered: say no to the restart and start the
   rescue again. When only an older system is kept, `labyrinth-rollback undo` by hand takes that one, and says so.

   Then the rollback: the list again, then the number to roll back to; `labyrinth-rollback --device DEV --dry-run N`
   shows what it will do, and after a yes `labyrinth-rollback --device DEV --yes N` does it: the current system is kept as
   `@broken-DATE`, a copy of the snapshot becomes the system, and `labyrinth-rollback undo` (on the installed system, or with
   `--device` from the stick) puts the previous one back, keeping the copy as `@rolled-back-DATE`. Home folders,
   `/var/cache` and `/var/log` are not touched, but for the lines about it in `/var/log/labyrinth-rollback.log`. From the stick
   too they go into the log of the installed system, with the stick's time zone.
   The copy leaves out pacman's lock (`/var/lib/pacman/db.lck`): the snapshots around an update are taken while pacman holds it, so a
   system made from one would refuse every package install and update. The snapshot keeps its lock; when the copy's cannot be
   removed, nothing changes.
   A snapshot leaves out the subvolumes nested in the system: the snapshot collection, `/swap`, which holds the swap file
   for hibernation, and on systemd-boot the [Secure Boot keys](HARDENING.md#the-secure-boot-keys), of which the new system gets a
   copy. The first two move into the new system, and back again on undo. A move keeps the swap file in its place on the
   disk, so the resume offset on the kernel line still fits (unless the swap file was made anew after the snapshot: then run
   `run0 labyrinth-install-bootfinish hibernation` once in the new system, [INSTALLER.md](INSTALLER.md#hibernation-later)). When `/swap` cannot move, the rollback still finishes: it says
   where the swap file stays, and `labyrinth-rollback status` says it again, with the
   [command that moves it](#the-swap-file-or-the-snapshots-in-another-system). Until it is moved, the system starts without it
   and cannot hibernate. Deleting the kept system before that would delete the swap file too.

   The swap file is on while it moves, and the running system has no path to it any more. So that the shutdown can still end
   cleanly, the rollback switches it off as its last step; the swap in memory (zram) stays on. Until the restart the computer
   cannot hibernate. An `undo` before the restart switches it on again. When it holds more than the free memory has room for, or
   reading it back takes longer than a minute, it stays on: `/var/log/labyrinth-rollback.log` says so, and the shutdown then says
   that it cannot switch off a swap. The systems are not harmed by that.

   The copy of the snapshot is made as `@labyrinth-rollback-next` first and made ready under that name: pacman's lock out of
   it, and on GRUB the current GRUB modules into it when GRUB was reinstalled after the snapshot. When one of these steps
   fails, or Ctrl+C stops the run, nothing has changed. Only then does the copy get the name `@broken-DATE` and, right after,
   change places with `@` in a single step: the copy is `@` now, and the system from before is `@broken-DATE`. So there is a
   whole system called `@` at every moment, the old one or the new one, also when the power goes. Then the snapshot collection
   moves in. When one of these fails, the previous system is put back as it was. `undo` does the same, the system it puts back
   keeping its `@broken-DATE` name until the two change places. When the note that `labyrinth-rollback status` reads cannot be
   written, the run still finishes and says so; `undo` goes by that note too, and without one it takes the newest
   `@broken-DATE`. When the system that the note names was deleted, `undo` says so, and that it takes an older one.
   Only one rollback or undo runs at a time: a second one is refused. When putting the previous system back fails too, see
   [below](#when-the-previous-system-could-not-be-put-back).

   On systemd-boot the unified kernel images are on `/boot`, outside the subvolumes, so a rollback also makes the boot files
   of the system that starts next, from that system's own files: for each kernel it holds, its unified kernel image, out of
   its own kernel, start-up image, os-release and command line, and its kernel's copy in `/boot`, where its preset names
   that. Before the question it looks whether all of this is there and whole. These are refused with the reason, and nothing
   is changed (another snapshot can be whole):

   - a system without a kernel, or from before systemd-boot;
   - one whose command line does not say where the system is;
   - one whose kernel could not start, the one that starts by itself: the kernel or its start-up image was cut short, the image
     lacks what opens the disk, or its preset has the unified image in another folder than `/boot/EFI/Linux`, or names it in a
     way that only a shell can read. A second kernel like that has no entry in the menu until this is put right;
   - with Secure Boot on, any, when there are no keys to sign its images with.

   The old boot files go, so an `undo` has to make them again. When the present system could not be put back like that, since it
   is the one that lacks something, the rollback says so before the question, and why.

   Making the files runs inside the copy (`arch-chroot`, with the boot partition its `/etc/fstab` names mounted at its
   `/boot`). A boot partition that is not mounted anywhere, as when this runs from the stick, gets the file check of a start
   first, as in step 4. The Secure Boot keys are those of the present system, not the ones that a snapshot may still have from
   earlier: the firmware may not take those any more. The copy gets them first
   ([HARDENING.md](HARDENING.md#the-secure-boot-keys)), and when the present system has none, the ones of the system that was set
   aside last. Then each image is made in memory, signed there inside the copy (`sbctl sign -o`), from the stick too, never with
   the keys of the stick, and only then copied to `/boot`. `/boot` is locked
   against `labyrinth-boot-keeper` meanwhile (when the keeper is changing the menu, the rollback says so and waits for it),
   the file check has to find it sound (`fsck.fat -n`), and it needs room for all the new files beside the old ones. The new
   files have hidden names until all of them are on the disk. Only then do the two systems change places as above, then each
   new file with the old one of its name, and the old ones go, with those of kernels that the snapshot does not hold.
   `labyrinth-boot-keeper sync`, in the same chroot, then makes the menu's older versions match the snapshots. `undo` does all
   of this the same way for the system it puts back. Nothing is kept on `/boot` for the system set aside. What an earlier run
   that was cut short left there is removed first, and before a rollback a `@labyrinth-rollback-next` that it left, too. Another
   image that somebody has a preset make, a fallback image, stays in the menu with the other system's kernel: start it only
   once `run0 mkinitcpio -P` has made it again after the restart.

   When making or signing the boot files fails, nothing has changed (the copy is deleted) and the command says so. When putting
   them in place fails, those that are in place go back and so does the previous system. When `/boot` itself cannot be put back
   then, it holds part of the new files: the systems stay as they are, the other steps are done (the keeper alone does not run),
   and the command says so and ends with exit code 1. After a rollback, `labyrinth-rollback undo` before the restart makes the
   boot files fit again; after the restart, and after an undo, the repair (step 4) does. After the "yes", Ctrl+C, a closed
   terminal or a kill does not end it midway: before the systems change places it stops with nothing changed, and from then on
   the run finishes. A power cut in the moment between the systems and their boot files leaves the new system with the previous
   one's kernel: the repair (step 4) makes its own again. After a rollback `labyrinth-rollback undo` puts the previous system back
   with its own instead. After an undo it does not: the other system is `@rolled-back-DATE` then, and goes back only
   [by hand](#when-the-previous-system-could-not-be-put-back), with the repair after it. One in the switch itself can leave
   the rollback's copy under the name `@broken-DATE`: `labyrinth-rollback status` says so then, and `undo` does not take it
   for an earlier system.

   On systemd-boot the system that runs and the one that starts next share `/boot` until the computer restarts: a kernel or
   package update in between would write the running system's kernel and images over the new ones. So after a rollback or an
   undo on the installed system, every package install, update or removal waits for the restart (pacman's hook
   `00-labyrinth-rollback-hold.hook` refuses it and says why), and so does what builds the start-up images again
   (`labyrinth-install-bootfinish hibernation`, `labyrinth-selfcheck` with `--fix-apparmor` or `--fix-kernel-line`). Nothing waits after a rollback from the
   stick, or after an undo that puts back the very system that runs. While pacman is at work on the installed system, a
   rollback there is refused.

   **A snapshot without a package database is refused.** When `/var`, `/var/lib` or `/var/lib/pacman` is mounted from elsewhere (a
   partition of its own, or another subvolume), pacman's database is there and not in the snapshots: the older system would run beside
   today's database, and the next update would go by what that says. `labyrinth-rollback N` refuses before it asks, with the reason, on
   the installed system and from the stick, and nothing is changed. The snapshot's own `/etc/fstab` and mount units (`/etc/systemd/system`)
   decide, and whether it has packages in `/var/lib/pacman/local`; a partition or a tmpfs for `/var/lib/pacman/sync` is no hindrance. What can be done instead: go back
   with single packages from pacman's cache (`run0 pacman -U /var/cache/pacman/pkg/...`), or repair the system in the shell (step 6).

   - A snapshot from before `/var` moved has its database in it and can be rolled back to. With GRUB, `undo` then puts back the system with
     `/var` apart; whether that one has all it starts with cannot be checked then, and it says so. With systemd-boot it cannot, since that system's start-up images are on the `/var` partition (`/var/lib/labyrinth`); the
     rollback says so before it asks.
   - With systemd-boot and Secure Boot on, such a rollback is refused until the keys are where it looks for them: it takes those of the
     system (`@`) or of one that was set aside, and they are on the `/var` partition. Copy them there right before the rollback (DEVICE is
     the btrfs of `/`, as in `findmnt -no SOURCE /`, without the `[...]`):

         run0 mount --mkdir -o subvolid=5 DEVICE /run/btrfs-top
         run0 mkdir -p /run/btrfs-top/@/var/lib
         run0 cp -a /var/lib/sbctl /run/btrfs-top/@/var/lib/
         run0 umount /run/btrfs-top

     Under `/var` this copy is not seen. The rollback gives the older system the keys, and its first start takes the copy out of the system that was
     set aside. When no rollback follows, take it out yourself, since every snapshot would have the keys: mount the btrfs again as above, then
     `run0 rm -r /run/btrfs-top/@/var/lib/sbctl`.

     From the stick, where Secure Boot is off, the rollback goes ahead without the keys: the question says "not signed, since there are no Secure
     Boot keys", and the older system does not start once Secure Boot is on again. Answer no, run the same four commands without `run0` in the shell
     (step 6), leave it with `exit`, say no to the restart and start the rescue again: its rollback step then says "signed with the Secure
     Boot keys".
   - A snapshot made while `/var` is apart gets no entry in the boot menu, since its start-up image is not in it. Entries from before the
     move stay until their turn to go.
   - When both systems mount the same package database from elsewhere, `undo` says that both use the same one:
     what was installed, updated, or removed since the rollback has to be done again.
   - When only `/opt`, or something in it, is mounted from elsewhere, the rollback goes ahead, and what is there stays as it is today. What does not
     run afterwards has to be installed again. For a package that came after the snapshot pacman finds its files there and stops with "exists in
     filesystem"; this overwrites them:

         run0 pacman -S --overwrite '/opt/*' PACKAGE

     The same goes for `undo`: what was installed again or updated in `/opt` since the rollback has to be installed once more after it.

   The installer offers `/var` and `/opt` no partition of their own any more ([INSTALLER.md](INSTALLER.md)).
6. **A shell inside the installed system**: the system and all of its file systems on the same disk mounted as its
   `/etc/fstab` says (home, cache, log, the boot and EFI partitions), then `arch-chroot`, as its root user. `exit` comes
   back to the rescue. Encrypted ones and a `/var` on a second disk are opened and mounted as in step 4. When `/var` could not
   be, the rescue says so before the shell starts: run neither `pacman` nor `mkinitcpio` nor `sbctl` there.

   A stick from before this could open them does not know them: it says "`/var` (`/dev/mapper/labyrinth-var`) is not on this
   computer". Do not repair the boot loader with it. In its shell, open and mount them by hand first; `lsblk -f` shows the
   encrypted partition:

       cryptsetup open --key-file /etc/cryptsetup-keys.d/labyrinth-var.key /dev/PARTITION labyrinth-var
       mount /var
7. **Restart.** Everything the rescue mounted is unmounted (`umount -R`; lazily when something still uses it) and the
   partitions it opened are closed (`cryptsetup close labyrinth-root`) first.

   Before it asks, after a repair, a rollback, its undo or the shell, and while Secure Boot is off, the rescue mounts the system
   once more, read-only, and looks whether it starts with Secure Boot on. It says so only when all of this is known: the system
   starts through systemd-boot, it has its keys and the firmware has their certificate, systemd-boot, each start-up image (those of
   the older versions too), what any entry in the menu starts, and the memory tester are signed with them and have not changed by
   one byte since, no image was made for [another disk](HARDENING.md#the-computers-own-disk), and the system misses nothing that it
   needs to start by itself. When one of these is not so, or cannot be told, it says nothing about Secure Boot. It does not look at
   other systems' boot loaders and unified images: they start with Secure Boot on when the firmware has the key that signed them. A
   bare kernel does not say whose it is. When an entry in the menu starts one that is not signed with this system's keys, another
   Linux's too, the rescue says nothing, and `run0 labyrinth-selfcheck --secure-boot` names it.

Each step unmounts what it mounted when it ends. On every way out of the session (a no, an error, the end of input, Ctrl+C at
a question or while a program runs) the rescue unmounts and closes everything it mounted and opened before it stops; Ctrl+C
ends it with exit code 130. Ctrl+C inside the shell belongs to the shell.

## The swap file or the snapshots in another system

The swap file and the snapshot collection belong in the system that starts. They can be left in one that a rollback or an undo
set aside: the `labyrinth-rollback` of version 1.1.0, on its USB stick or in a system that is itself back at that version, does
not move the swap file, and a power cut between two steps of any rollback can leave both behind. The system then cannot
hibernate, and each start says that `/swap/swapfile` could not be turned on; or it has no snapshots. `labyrinth-rollback
status` and `labyrinth-selfcheck` say so. One command moves them back, after a yes:

    run0 labyrinth-rollback finish

It renames a subvolume, so nothing is copied and the swap file keeps its place on the disk. When more than one system has a
swap file, it moves what only one has, names the systems and wants the name of the right one:
`run0 labyrinth-rollback finish @broken-DATE`. The right swap file is the one whose place on the disk the system's command line
names: with the partition mounted at `/mnt` as below, `run0 btrfs inspect-internal map-swapfile -r /mnt/@broken-DATE/swap/swapfile`
prints the number that `resume_offset=` has in `/mnt/@/etc/cmdline.d/labyrinth-resume.conf`. When no system has one any more, it
says how to make a new one. It refuses when something else is in the place, and while the swap file holds the image of a
hibernated system. When `/etc/fstab` does not name the swap file, `run0 labyrinth-install-bootfinish hibernation` in that system
turns it on afterwards.

A system that is itself back at version 1.1.0 does not have this command. Update it and restart: the update brings the command
and the service below. Without an update, [move them by hand](#when-the-previous-system-could-not-be-put-back).

A start does the same by itself, before the swap is turned on (`labyrinth-rollback-finish.service`), when nothing about it is in
doubt: this system's `/etc/fstab` names a file in `/swap`, or snapper is set up for it; exactly one other system has the missing
one, and nothing is in its place; no rollback or undo waits for the restart or was cut short; the kernel that runs is this
system's own; and the swap file is one, is not in use and holds no image. Else it moves nothing and says why in the journal
(`journalctl -b -u labyrinth-rollback-finish`). It does not run at all, and says nothing, when the swap file is there and
`/.snapshots` is a plain folder with something in it. A rollback that was cut short after the systems changed places, to one with
the same kernel, cannot be told from one of version 1.1.0 that ended: the start finishes that one too.

## Deleting a kept system

A rollback keeps the system it replaced as `@broken-DATE`, and an undo keeps the copy it took back as `@rolled-back-DATE`:
each is the way back until it is deleted. On the installed system, started normally:

    run0 labyrinth-rollback status

It names the partition (`Partition: ...`) and the systems kept. With that partition and a kept system's name:

    run0 mount -o subvolid=5 PARTITION /mnt
    run0 btrfs subvolume delete /mnt/@broken-DATE
    run0 umount /mnt

Restart once between the rollback and this: that start takes out of the kept system what it has of the
[Secure Boot keys](HARDENING.md#the-secure-boot-keys), a subvolume of its own that nothing can be deleted around.

When `labyrinth-rollback status` says the swap file or the snapshot collection stayed in the kept system,
[move it out first](#the-swap-file-or-the-snapshots-in-another-system): deleting the kept system would delete it too.

When btrfs says `Directory not empty` and neither of the two is in there, that subvolume still is. It stays when the system that
runs has no whole keys of its own, or others than the kept one: the start says so (`journalctl -b -u labyrinth-boot-check`). When
those keys are not needed any more, delete it first:

    run0 btrfs subvolume delete /mnt/@broken-DATE/var/lib/sbctl

### Boot files that an earlier rollback kept

On systemd-boot earlier versions of `labyrinth-rollback` put the boot files they replaced into a folder on `/boot`,
`/boot/rollback/@broken-DATE`, up to about 75 MB per kernel. `labyrinth-boot-keeper` deletes that folder at its next run once
the system it belongs to is deleted. Nothing reads it any more. But when `labyrinth-rollback undo` refuses to put that system
back, because it lacks something of its own to start with, the files in the folder may still start it. Copy them to their places
first, since the keeper deletes the folder once the system has another name:

    run0 sh -c 'cp /boot/rollback/@broken-DATE/labyrinth-*.efi /boot/EFI/Linux/'
    run0 sh -c 'cp /boot/rollback/@broken-DATE/vmlinuz-* /boot/'

(`cp` says so when there is no `vmlinuz-*`, and that is fine.) Then put the system back by hand, as
[below](#when-the-previous-system-could-not-be-put-back), with its name for `SYSTEM`, and restart. Do not install, update or
remove any package before the restart: nothing holds pacman back here, and it would write over these files. From the stick, type
all of this in the shell inside the installed system (step 6), whose `/boot` is the right one, and without `run0`. Once the system
has started, `run0 mkinitcpio -P` makes the start-up images that it lacks.

## A /boot that the file check cannot repair

`fsck.fat` gives up on some damage of a FAT file system: it says `Internal error: next_cluster on bad cluster`, for one, and
changes nothing, at every start again. On other damage it does not come to its end for hours: the name of a new folder is on the
disk, its content is not, and what stood there before is taken for thousands of names. The rescue ends the check after a
minute. With the first kind the computer may start all the same, but nothing can be written to `/boot` any more, so no update
gives it a new kernel. The second kind is the same for updates, and each start takes a minute longer: it looks first, leaves the
file check out, and says so in the journal (`journalctl -b -u 'systemd-fsck@*'`). In both cases the rescue offers to make the file system new,
in step 4, for `/boot` and for the EFI partition at `/efi` or `/boot/efi`:

1. It copies all files of the partition to the system's own disk, into the folder `labyrinth-boot-copy` at the top of the btrfs
   (outside `@`, so that no rollback takes it along; on an encrypted system it is encrypted), and reads the copy again.
2. It says what could not be read, and asks once more when there is something like that. Until then nothing on the partition has
   changed, and a no or Ctrl+C deletes the copy.
3. `mkfs.fat`, with the same ID, name, sizes and number of tables. The partition stays as it is, and so `/etc/fstab` and the
   firmware's boot entries still fit.
4. It writes the files back with their dates and reads each one again. The folder `EFI` gets its name last, when everything else
   is on the disk: so nothing starts from a partition that is only half filled.
5. The file check looks at the new file system. Then the copy is deleted, and the repair of the boot loader goes on.

From step 3 on Ctrl+C waits until the files are back. When the power goes, start the stick again: before its first question the
rescue finds the copy and goes on from it. Until then please delete neither that folder nor the partition's files. It cannot
help with a disk that loses what it has confirmed as written; such a disk may lose the copy as well.

**Other systems' files** on the partition, Windows' for one, are copied and put back like all others. What is not kept: the
date a file was made, its hidden, system and read-only marks, and its short name of the `NAME~1` kind.

**Files that cannot be read**, or cannot be what they say, are named, and they are gone afterwards. The repair makes what
Labyrinth OS itself starts with again; it cannot make another system's files. When a **folder** is damaged, nobody can say which
files were in it: the rescue says that, and how much of the partition no file names any more. A file with a length that the
partition has no room for is left out. A folder whose files are still more than it can hold is left out as a whole, and is empty
afterwards. When that folder is Windows', answer no and first try Windows' own check: from Windows, or from the command prompt of
its installation medium, `mountvol S: /S` and `chkdsk S: /F`. I have not tried that on a partition like this. Windows'
installation medium can also make its boot files again.

The rescue does not make a file system new

- when the partition is in use, as it is on the installed system while `/boot` is mounted there. Start the stick for this;
- when it cannot be mounted: then its files cannot be kept. For a damaged first sector see
  [below](#a-boot-whose-first-sector-is-damaged);
- when it is FAT12 or FAT16, has no PARTUUID, or has a name that `mkfs.fat` does not take;
- when the system's disk has less room than the files need and 256 MiB more.

It says which one it is, and nothing is changed.

## A /boot whose first sector is damaged

The first sector of a FAT32 says how the file system is laid out. Without it the partition cannot be mounted, and it has no ID
any more by which `/etc/fstab` could name it, although all files are still there. The file system has a second copy of that
sector. In step 4 the rescue looks for it, on the system's own disk only:

1. A partition that `/etc/fstab` names by its ID or its name counts only when the copy has the same. The copy also has to name
   its own place,
   to fit into the partition, and to say truly where the file system's tables begin.
2. The rescue says what differs between the two, and asks. Until then nothing has changed.
3. It keeps the damaged sector as `/var/lib/labyrinth/boot-first-sector-` with the date and time in the installed system, writes
   the copy in its place, and nothing else.
4. The file check and the repair of the boot loader go on as with any other partition.

A first sector that says by itself how the file system is laid out is never replaced: then the damage is somewhere else, or the
copy is the rest of an earlier file system. When the copy is gone too, or the disk does not give the sector back, the
rescue says so and changes nothing.

## When the previous system could not be put back

A rollback or an undo that fails puts the previous system back. Should that fail too (a damaged disk, say), it says which
subvolume is the previous system and which parts stayed where, and after a rollback `labyrinth-rollback status` says that `@`
was made by it. On GRUB the system that is `@` then starts as it is; on systemd-boot `/boot` still holds the previous system's
boot files, so put that system back by hand, or repair the boot loader (step 4) for the one that is `@`, and package installs
wait for the restart after it.

When the command said that the disk can't be written to anymore, restart first, from the stick when the system does not come up: until
then the names below are in memory only. Go on when it is not the system from before that starts.

By hand, from the stick or the running system, with the partition and the names the command gave (`SYSTEM`: the previous
system):

    run0 mount -o subvolid=5 PARTITION /mnt
    ls /mnt

When `SYSTEM` is not among the names, the disk never got the change, and `@` is the system from before: move nothing, and
restart. Else:

    run0 mv -T /mnt/@ /mnt/@rolled-back-by-hand
    run0 mv -T /mnt/SYSTEM /mnt/@

A rollback by version 1.1.0 or an earlier one can leave no `@` at all when a power cut stopped it. Leave out the first `mv` then;
`SYSTEM` is the newest `@broken-DATE`, and after an undo the newest `@rolled-back-DATE`.

The snapshot collection and the swap file belong in the `@` that starts: when `/mnt/@/.snapshots` or `/mnt/@/swap` is missing or
an empty folder, move the real one there, never a copy of it. After the lines above it is in `@rolled-back-by-hand`. When the
previous system was put back but one of the two could not go with it, it is in `@labyrinth-rollback-next`, the rollback's own copy
(after an undo, in the `@broken-DATE` it tried to put back). The command says which, and `labyrinth-rollback status` says it again.
`labyrinth-rollback finish` [moves them](#the-swap-file-or-the-snapshots-in-another-system). By hand, as with a stick of version
1.1.0, which does not have that command, and with that name for `PLACE` (leave out the first line when `/mnt` is still mounted from
the lines above):

    run0 mount -o subvolid=5 PARTITION /mnt
    run0 rmdir /mnt/@/.snapshots
    run0 mv -T /mnt/PLACE/.snapshots /mnt/@/.snapshots
    run0 rmdir /mnt/@/swap
    run0 mv -T /mnt/PLACE/swap /mnt/@/swap
    run0 umount /mnt

`rmdir` says so when there is no folder, and that is fine. When it or `mv` says that a folder is not empty, look at it first.
Until both are in `@`, do not delete that subvolume, `@labyrinth-rollback-next` neither: every snapshot, or the swap file,
would go with it. Once they are out of `@labyrinth-rollback-next`, the next rollback deletes it.

## What it never does

- Write to any disk but the installed system's in its own steps: an EFI partition or file system on another disk is left
  alone and said so, and the stick is never a candidate. The one exception is the system's own `/var` (step 4), and only when
  its UUID (or the disk's own name in `/dev/disk/by-id`) names it: not by a name like `/dev/sdb1` that another disk may have today, not when
  a disk and its copy both have it, and not when the system's own disk has a copy in the computer.
- Change anything before a yes, or close a partition it did not open.
- Run a file check on anything but `/boot` and the EFI partition: another FAT partition of the system is mounted as it is.
- Make a file system new without a yes of its own, or before the copy of its files was read again from the disk.
- Delete a system: a rollback keeps the previous one, and the repair writes only the boot loader's own files, the start-up
  images and their entries, and what the images are made with: a kernel's preset, its copy and the lists of its modules.
- Use the network.

## When pacman stops at every package

(When it stops only at a kernel, `memtest86+` or another package with files for `/boot`, and says that `/boot` is not mounted:
`run0 mount /boot`. When that fails, repair the boot loader from the stick.)

Two hooks of Labyrinth's may stop pacman before it changes anything: `00-labyrinth-rollback-hold.hook` while a rollback waits
for the restart (or in an older version that has this check and whose package database is mounted from elsewhere), and `01-labyrinth-package-hold.hook` when the computer is already switching off. Both say so. When pacman ends
with `failed to run transaction hooks` right after `Checking that no rollback waits for a restart...` or `Holding back a restart
until this is done...` and neither of them gave a reason, the shell they run in is broken: `/usr/bin/bash` or a library of its
was cut short by a power cut, for instance. The line before says `command terminated by signal 11` then, `command failed to
execute correctly`, or `error while loading shared libraries`. (Any other hook that stops pacman has a reason
of its own.) The shell and its libraries have to be installed again without the two and without a snapshot, for which older
versions start a shell too. From the stick, with the system's partition (an encrypted one opened first, step 2) mounted:

    run0 mount -o subvol=@ PARTITION /mnt
    run0 ln -s /dev/null /mnt/etc/pacman.d/hooks/00-labyrinth-rollback-hold.hook
    run0 ln -s /dev/null /mnt/etc/pacman.d/hooks/01-labyrinth-package-hold.hook
    run0 arch-chroot /mnt env SNAP_PAC_SKIP=y pacman -S bash readline ncurses
    run0 rm /mnt/etc/pacman.d/hooks/00-labyrinth-rollback-hold.hook /mnt/etc/pacman.d/hooks/01-labyrinth-package-hold.hook
    run0 umount /mnt

Do not leave the links there: without the first hook an update can overwrite the kernel of a system that a rollback has made
ready.

## Known limitations

- UEFI only, like the installer: a computer that started the stick without UEFI, or a disk without an EFI partition, gets no
  repair of the boot loader (the shell still works).
- A hibernated system's image is not found in a swap area that the system's `/etc/fstab` does not name, also when `resume=` on
  its kernel's command line names that area: the rescue and `labyrinth-rollback` then take the system for shut down. systemd
  notes the place in the firmware (the `HibernateLocation` variable), but every start of a system with the same `ID` clears that
  note, the stick's too. Nor is an image found that a hibernation outside the kernel's own way (TuxOnIce) wrote. When
  `/etc/fstab` mounts something on the folder of its swap file (the installer never does), the file is looked for in the subvolume
  that this line names with `subvol=`. When it names none, or its disk in other words than the line for `/` does, the rescue says
  that it cannot be checked, unless an image is in the file of that name in the system's own subvolume. A swap file that a rollback
  left in another system is looked at there.
- On systemd-boot, an older version that starts although the system is hibernated ([above](#a-hibernated-system)) says so for
  ten seconds and restarts the computer into the hibernated system, but not before a little was written to its disk: the
  start-up image has mounted the file system by then, read-only and still with btrfs' log replayed, and only after that does
  `labyrinth-boot-keeper guard` look for the image, without writing anything itself. It goes by systemd's note in the firmware
  first, which names the place whatever `/etc/fstab` says, and restarts the computer also when that place cannot be read. When
  the disk with that place is gone for good and a `resume=` on the system's kernel line names it, the system itself waits for
  it without end: start the USB stick once, which clears the note, and an older version starts again; when the menu shows
  none, the stick's boot loader repair (step 4) puts them back. There may be no note: a start of the stick in between clears
  it, and firmware without room for it does not take it. The guard then looks in the swap areas that the system's `/etc/fstab`
  names. When one of them cannot be read (an encrypted swap that is not open, a disk that is not there), the older version
  goes on, twenty seconds after the screen said so and what to do; when the image is in an area that `/etc/fstab` does not
  name, it goes on without a word. A default for the menu that was written into `loader.conf` by hand and names an older
  version starts that one again after each restart, until you choose the system itself in the menu. To be safe, start the
  hibernated system and shut it down before you try an older version.
- On GRUB an older version looks for a hibernated system in the same way. That is a net for a mistake and no reason to start one on
  purpose while the system is hibernated: its disk is mounted for a moment before the look. When you have set one of the snapshots as GRUB's default,
  it starts again after the restart: then choose the system itself in the menu.
- It looks for btrfs: a system installed by hand on ext4 or XFS has no snapshots, and the rescue does not find it by itself
  (`--device` neither, as it is not btrfs).
- The repair never enrolls keys or turns Secure Boot on; the keys the installer enrolled stay in the firmware.
- On GRUB the repair signs nothing: a system whose Secure Boot was set up by hand with sbctl starts again only with Secure
  Boot off, until GRUB's files are signed again in the shell step.
- On GRUB, when the system has os-prober on (it does after an install beside Windows), `grub-mkconfig` looks at the other disks
  read-only for their systems, as it does at every update.
- A rollback from the stick writes its log line into the stick's own log (gone at the next start); the system's
  `/.labyrinth-rollback` note says what was done, and `labyrinth-rollback status` shows it.

## The computer says that this is not its disk

> This isn't the disk that your computer was set up with. Nothing on the disk was started.

An encrypted system that starts with Secure Boot on knows its own disk ([HARDENING.md](HARDENING.md#the-computers-own-disk)).
When you have not changed anything, take it seriously: somebody may have put another disk into the computer. Do not type your
password again, and look at the disk first.

When you know why, turn off Secure Boot in the firmware's settings and start the system. It writes into the journal why the
start was refused (`journalctl -b -u labyrinth-own-disk`), and then:

- **A disk that was replaced with `btrfs replace`**, or whose first megabyte was damaged: `labyrinth-boot-keeper check`, which
  runs at each start, gives it a new secret and makes the system's images again, and those of the older versions follow.
  Restart once more, and turn Secure Boot back on.
- **A disk that is being re-encrypted** (`cryptsetup reencrypt`): the text says so. Let it finish (`cryptsetup reencrypt
  --resume-only DEVICE`), then turn Secure Boot back on.
- **A copy of the whole disk** starts as the disk itself does.

## New Secure Boot keys

For when somebody else may have had the signing key (`/var/lib/sbctl/keys`): with it anything can be signed that this computer
starts. On a system that starts through systemd-boot:

    run0 labyrinth-boot-keeper new-keys

It looks first whether it can be done, says what it means, and asks. Then it restarts nothing by itself: restart the computer
twice, right after it.

1. The firmware gives up its keys, by the signature of the old one, and is in its setup mode. **From here until the first restart is
   done it starts anything**, also what somebody else has changed. So the power may go at any moment of what follows, and the
   computer still starts.
2. New keys are made, and everything that the computer starts is signed with them: systemd-boot and its copies on the EFI
   partition, the image of each kernel, those of the older versions in the boot menu, the memory tester, and what is in sbctl's
   list (fwupd's program for one). An older version that cannot be signed leaves the menu.
   When `/boot` has no room for the new images beside the old ones, the old ones go first, and there may be fewer older versions.
3. The first restart starts with what was signed. Once it is up, each file is checked again and the firmware gets the new keys,
   and Microsoft's as before.
4. From the second restart on the firmware checks, when Secure Boot is on in its settings, and what has only the old signature
   does not start any more. The old keys are deleted then.

**Where the system has no keys** the same command makes its first ones: they were lost, or the install set no Secure Boot up.
Nothing here can clear the firmware's keys then. So the command looks first whether Secure Boot can be had on this system, and
says when it is time to clear them in the firmware's settings ("clear the Secure Boot keys", "reset to setup mode"), to start
the system and to run it again. The rest is as above, and Secure Boot is switched on in the firmware's settings after the first
restart. It names the boot loaders of other systems on the EFI partition, which start with Secure Boot on only when Microsoft
has signed them. sbctl's list stays when it is whole, with fwupd's program added, and has systemd-boot and that one otherwise: a
program of your own goes into it with `run0 sbctl sign -s FILE`, after the command and before the restart. It refuses when

- the next start still looks for the keys in the systems that a rollback has set aside: restart first;
- there are keys that are damaged: move them away as `labyrinth-selfcheck` says;
- the disk is encrypted and `/` is not a btrfs on that one disk ([INSTALLER.md](INSTALLER.md)): Secure Boot is not possible there.

`labyrinth-selfcheck` says when the firmware has no keys and nothing is on the way to change that, after a power cut for example,
and when it has others than the new ones (`journalctl -u yggdrasil-secure-boot-enroll` has the reason). The same command goes on
from there.

- **The firmware does not give up its keys:** nothing was changed. Clear them in its settings ("clear the Secure Boot keys", "reset
  to setup mode"), start the system and run the command again. A disk that the TPM opens may ask for its password or recovery key
  at that start already.
- **Without `yggdrasil-installer`** the command refuses: that package has the program which gives the firmware the keys.
- **The computer does not start after the first restart:** some firmware puts its maker's keys back when it has none. Switch Secure
  Boot off in its settings. When the system is up, clear the keys there as above, and look for a setting that puts the factory's
  keys back by itself.
- **A disk that the TPM opens:** where that goes by the firmware's keys, the start asks for the password or the recovery key once
  they are others. The command says so, and refuses when nothing but the TPM opens the disk. After the second restart
  `run0 systemd-cryptenroll --wipe-slot=tpm2 --tpm2-device=auto --tpm2-pcrs=7 DEVICE` has the TPM open it again. Without
  `--tpm2-pcrs` it would open the disk for any system that is started on this computer. Name what you had besides too: other PCRs,
  a PIN (`--tpm2-with-pin=yes`), a signed policy.
- **Windows with BitLocker** on the same computer asks for its recovery key. Have it at hand before.
- **What you have signed yourself** and sbctl does not have in its list needs the new signature: `run0 sbctl sign FILE`. An image
  of your own in `/boot/EFI/Linux` is named before the question. Sign it when the command stops and names it (`run0 sbctl sign -s
  FILE`, when sbctl shall have it in its list from then on), and then **run `new-keys` again**: signing it alone is not enough,
  since the firmware gets the keys only after a run that found everything signed. Take such an image away only when you know that
  the computer starts without it.
- **An update that was cut short** has to be finished first (`run0 labyrinth-package-hold repair`): until then the computer starts
  with an image that cannot be made again, and the command refuses.
- **Nothing can be signed:** the command signs something with the present keys before it asks, and refuses when that does not
  work. After a power cut sbctl's list (`/var/lib/sbctl/files.json`) can be damaged, and sbctl signs nothing then. To make it
  again, delete the signed copy of systemd-boot with it, since sbctl lists no program whose signed copy is good:

      run0 rm -f /var/lib/sbctl/files.json /usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed
      run0 sbctl sign -s -o /usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed /usr/lib/systemd/boot/efi/systemd-bootx64.efi
      run0 labyrinth-fwupd-secure-boot

  An image in `/boot/EFI/Linux` that was in the list goes back into it when `new-keys` names it, as said above. Other programs of your
  own go back after `new-keys` has run and before the first restart, with
  `run0 sbctl sign -s FILE` (delete a signed copy first, and name it with `-o COPY`). Before that they have the present signature,
  and sbctl lists none that has. `run0 sbctl list-files` shows what is in the list.
- **The firmware shows only after a restart that its keys are gone:** the command says so and stops. Restart and run it again at
  once.
- **Copies of the old key** in a backup, or in a snapshot from before `/var/lib/sbctl` was a subvolume of its own, stay there. The
  firmware does not take what is signed with it.
- **Not `sbctl rotate-keys`:** it puts new keys into the firmware at once and signs only its own list, in which none of the images
  are. With Secure Boot on nothing starts after it. When that has happened, switch Secure Boot off in the firmware's settings,
  start the system and run `new-keys`.

## A crash that leaves nothing in the journal

When the kernel itself stops, its last lines never reach the disk, so `journalctl -b -1` ends before the reason. A kernel can write
them into the firmware's memory instead, where they wait for the next start. The two kernels here can, and do not by themselves:
one crash takes about 19 KB, the boot entries live in the same small memory, and firmware does not always give the room back at
once. A computer that crashes again and again could fill it and no longer start.

To find the reason for a crash that comes back, switch it on for that long:

    echo efi_pstore.pstore_disable=0 | run0 tee /etc/cmdline.d/crash-records.conf
    run0 mkinitcpio -P

Restart. At the start after the next crash `systemd-pstore.service` puts the lines into a folder under `/var/lib/systemd/pstore`
(`dmesg.txt` in it has them in one piece) and takes them out of the firmware. Copy what you need: after two weeks the folder is
tidied up. Then delete `/etc/cmdline.d/crash-records.conf`, run `run0 mkinitcpio -P` again and restart. (On GRUB the word goes
into `GRUB_CMDLINE_LINUX` in `/etc/default/grub`, and the command is `run0 grub-mkconfig -o /boot/grub/grub.cfg`.)

## The proof

`cargo test` in `packages/tools` runs the whole session against a stand-in for the computer (`rescue.rs`'s tests): finding the
system and an encrypted partition in `lsblk` output, the exact command lines of every step on systemd-boot and on GRUB
(encrypted or not, with and without Secure Boot keys, with and without another system on the EFI partition, the firmware's
entry on this EFI partition or on another, each step failing, without UEFI or an EFI partition, an EFI partition on another
disk), the dry run running nothing but `lsblk`, the file check before a boot partition is mounted, and the clean-up on every way
out. The rollback's boot files (`rollback/boot_files.rs`'s tests) are built from a test stub, signed by a stand-in signer, made
beside the old ones and put in place on a made-up `/boot`: a rollback and its undo, each thing that a system can lack to start,
a failed signing, too little room, what a run cut short left, a stop while the files are made, and an exchange that fails,
undone or left when it cannot be undone. `rollback.rs`'s tests run its systemd-boot half on plain folders with a stand-in for
btrfs, mount, sbctl and `/boot`'s disk. In them each step of the switch fails in turn, alone and together with a later one, and
so does each thing that is asked of `/boot`'s disk: the file check, the flush, the reading back and the exchange. After each
step there is a whole system called `@`, and at the end it has its own boot files, or the message says that it has not. Others
show nothing changed after a stop at each point before the switch, GRUB's modules that cannot be copied, a swap file that
stays behind, a note that cannot be written, the copy left by a run cut short, a btrfs that says it failed when it did not,
the keeper's lock waited for, the refusals, what an earlier rollback left in another system (moved by the command and by a start,
and left alone by a start in each case of doubt), and on both loaders a snapshot's pacman lock left out of the new system (nothing
changed when it cannot be removed). The keeper's tests remove a `/boot/rollback` folder whose subvolume is gone, and refuse
every package transaction while a rollback waits for the restart. `tests/test_labyrinth_rollback.sh` (root only: release-check
runs it with `LABYRINTH_ROOT_TESTS=1`) runs `labyrinth-rollback` on a btrfs image, a snapshot collection that cannot move
included, and on systemd-boot with a FAT `/boot` image: at a terminal, with Ctrl+C at the question, two at once, and with that
image as a power cut leaves it, or mounted elsewhere. `tests/test_boot_entries.sh` checks the Rescue entries, their unit and
that the program is built and installed. What only a built ISO in a VM shows is in [RELEASE_CHECKS.md](RELEASE_CHECKS.md).

A `/boot` made new runs in the same tests on made-up disks that forget what was not flushed: the power goes at every step, and at
every step of the runs after that, and at the end all files are back. With a flush left out the test fails. `tests/boot_fat.rs`
(root only) does it on real FAT file systems with damage that `fsck.fat` gives up on, and `scripts/vm/damage-fat.py` makes such
damage for a VM.

Encrypted partitions beside the system are in `rescue.rs`'s tests too: opened with the system's keys and closed in the right
order, also after Ctrl+C, a key that does not fit, `/var` on another disk, on none, on two, on one whose name is not certain, and
beside a copy of the system's disk.

`hibernation.rs`'s tests look for the image on made-up swap files and partitions: found in each, with pages of 4 to 64 KiB, a
true reason for each swap that cannot be read, and a discard that changes the signature's ten bytes and no other. `rescue.rs`'s
and `rollback.rs`'s tests show that nothing runs and nothing is mounted read-write before the check. The root test above does
the same on a btrfs image: no byte of it changes while a rollback is refused.
