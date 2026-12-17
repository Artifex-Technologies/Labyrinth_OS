# Rescue from the USB stick

When an installed Labyrinth OS no longer starts, the Labyrinth USB stick puts it right: it repairs GRUB, rolls the system back
to a snapshot, or opens a shell inside it. There is no second image: the stick that installs Labyrinth is the rescue medium.

## When to use it

- **GRUB does not come up** (a firmware update dropped its boot entry, the EFI partition was overwritten, GRUB's file is gone):
  repair GRUB.
- **GRUB comes up but the system does not**, and the snapshots submenu does not help either: roll back to a snapshot.
- **Anything else** inside the installed system (a package to remove, a setting to undo, a file to rescue): the shell.

When GRUB works, its snapshots submenu and `labyrinth-rollback` on the installed system are quicker; the stick is for when
they cannot be reached.

## The stick

The Labyrinth ISO, written as [FIRST_BOOT.md](FIRST_BOOT.md#1-flash-the-usb-stick-on-windows) says. Start it through UEFI from the firmware's boot menu
(F12 on Dell, F11 or F8 on many others), with Secure Boot off (the stick is not signed for it; the installed system's keys stay
in the firmware; switch Secure Boot back on after a repair only if the install set it up, its keys enrolled (`sbctl status` says so), otherwise leave it off), and pick one of the stick's menu entries:

- **Labyrinth OS rescue**: the live system without its desktop; the rescue starts by itself on the first text console.
- **Labyrinth OS rescue with speech**: the same, read aloud: archiso's console speech asks which sound card to speak on when
  there are several, then espeakup reads the console. The rescue writes plain lines only (nothing drawn on the screen), so
  every question is read as it comes.

The entries add `labyrinth.rescue=1 systemd.unit=multi-user.target systemd.wants=labyrinth-rescue.service` to the kernel's
command line; `labyrinth-rescue.service` (on the stick only) runs the rescue on the first console in place of its login
prompt. When a session ends it waits for Enter, then starts again; Ctrl+Alt+Delete restarts the computer.

From the live desktop (the stick's normal entries) the same rescue runs in a terminal (Super+Return):

    sudo labyrinth-rescue

`sudo labyrinth-rescue --dry-run` prints the commands of every step and runs none of them (it only lists the disks with
`lsblk`). `--device DEV` names the installed system's partition when the rescue should not look for it.

## The steps

Every step is shown before it runs and asked with yes or no; Enter alone is no. Nothing on a disk changes without a yes.

1. **Find the installed system.** `lsblk` lists the disks; the rescue looks for a btrfs or encrypted (LUKS) partition on a disk
   other than the stick. With one, it says which; with several, it lists them and asks for a number.
2. **Open it**, when it is encrypted: `cryptsetup open PARTITION labyrinth-root`, the name the installed system gives it
   itself. cryptsetup asks for the disk password (the one GRUB asks for at each start) on the console; a wrong one can be tried
   again. A partition that is open already is used as it is and left open.
3. **Look at it, read-only**: `labyrinth-rollback --device DEV list` shows the snapshots (number, date, kind, description).
   When it cannot read them (not Labyrinth's layout, no snapshots), the session offers no rollback.
4. **Repair GRUB.** The rescue mounts the system (`@`) at `/run/labyrinth-rescue/root`, and the EFI partition (and `/boot`,
   if the system has one of its own) as the system's `/etc/fstab` names them. Then, inside the system (`arch-chroot`, so the
   system's own GRUB and settings are used), as the installer did it:

       grub-install --target=x86_64-efi --efi-directory=/boot/efi --bootloader-id=Labyrinth --recheck
       grub-install --target=x86_64-efi --efi-directory=/boot/efi --removable
       sbctl sign-all
       grub-mkconfig -o /boot/grub/grub.cfg

   The second line, the firmware's fallback copy (`EFI/BOOT/BOOTX64.EFI`), only when the EFI partition holds no other
   system (Windows keeps its own there). When the system has sbctl (`/usr/bin/sbctl`) and its keys (`/var/lib/sbctl/keys`), which the
   installer makes when it sets Secure Boot up, both grub-install lines end with
   `--disable-shim-lock --modules=tpm` (under Secure Boot GRUB refuses its modules and the kernel unless its `tpm` module takes
   them, so it needs the TPM switched on), the fallback copy is written only when sbctl's list (`/var/lib/sbctl/files.json`)
   names it (the installer's own record of having written it), and the third line runs, signing what sbctl's list names, GRUB's
   new files included. `sbctl sign-all` exits 1 when a file in its list is gone (a removed kernel or memtest): the rescue then
   still writes the menu, says that not every file was signed, and does not end with "GRUB is repaired"; `sbctl remove-file FILE`
   in the shell step takes a gone file out of the list. Without the keys, none of this is done. Before "Run them?" the rescue
   lists the exact commands, with these decided. The first grub-install also writes GRUB's firmware boot entry again. An encrypted disk needs nothing more: grub-install finds
   the system's `GRUB_ENABLE_CRYPTODISK=y` and builds the disk's decryption into GRUB.
5. **Roll back to a snapshot.** The list again, then the number to roll back to; `labyrinth-rollback --device DEV --dry-run N`
   shows what it will do, and after a yes `labyrinth-rollback --device DEV --yes N` does it: the current system is kept as
   `@broken-DATE`, a copy of the snapshot becomes the system, and `labyrinth-rollback undo` (on the installed system, or with
   `--device` from the stick) puts the previous one back. Home folders, `/var/cache` and `/var/log` are not touched.
   A snapshot leaves out the subvolumes nested in the system: the snapshot collection and `/swap`, which holds the swap file
   for hibernation. So both move into the new system, and back again on undo. A move keeps the swap file in its place on the
   disk, so the resume offset on the kernel line still fits. When `/swap` cannot move, the rollback still finishes: it says
   where the swap file stays and how to move it by hand, and `labyrinth-rollback status` says it again. Until it is moved,
   the system starts without it and cannot hibernate. Deleting the kept system before that would delete the swap file too.
6. **A shell inside the installed system**: the system and all of its file systems on the same disk mounted as its
   `/etc/fstab` says (home, cache, log, EFI partition), then `arch-chroot`, as its root user. `exit` comes back to the rescue.
7. **Restart.** Everything the rescue mounted is unmounted (`umount -R`; lazily when something still uses it) and the
   partition it opened is closed (`cryptsetup close labyrinth-root`) first.

Each step unmounts what it mounted when it ends. On every way out of the session (a no, an error, the end of input, Ctrl+C at
a question or while a program runs) the rescue unmounts and closes everything it mounted and opened before it stops; Ctrl+C
ends it with exit code 130. Ctrl+C inside the shell belongs to the shell.

## What it never does

- Write to any disk but the installed system's in its own steps: an EFI partition or file system on another disk is left
  alone and said so, and the stick is never a candidate.
- Change anything before a yes, or close a partition it did not open.
- Delete anything: a rollback keeps the previous system, and the GRUB repair only writes GRUB's own files.
- Use the network.

## Known limitations

- UEFI only, like the installer: a computer that started the stick without UEFI, or a disk without an EFI partition, gets no
  GRUB repair (the shell still works).
- It looks for btrfs: a system installed by hand on ext4 or XFS has no snapshots, and the rescue does not find it by itself
  (`--device` neither, as it is not btrfs).
- A Secure Boot set-up made by hand with other grub-install options than the installer's is not reproduced: run that
  grub-install in the shell step, then `sbctl sign-all`. The repair never enrolls keys or turns Secure Boot on; the keys the
  installer enrolled stay in the firmware.
- When the system has os-prober on (it does after an install beside Windows), `grub-mkconfig` looks at the other disks
  read-only for their systems, as it does at every update.
- A rollback from the stick writes its log line into the stick's own log (gone at the next start); the system's
  `/.labyrinth-rollback` note says what was done, and `labyrinth-rollback status` shows it.

## The proof

`cargo test` in `packages/tools` runs the whole session against a stand-in for the computer (`rescue.rs`'s tests): finding the
system and an encrypted partition in `lsblk` output, the exact command lines of every step (encrypted or not, with and without
sbctl, with and without another system on the EFI partition, without UEFI or an EFI partition, an EFI partition on another
disk), the dry run running nothing but `lsblk`, and the clean-up on every way out. `tests/test_boot_entries.sh` checks the
Rescue entries, their unit and that the program is built and installed. What only a built ISO in a VM shows is in
[RELEASE_CHECKS.md](RELEASE_CHECKS.md).
