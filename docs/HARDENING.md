# Hardening defaults

What Labyrinth OS sets on every system to close known kinds of holes, at no cost you would notice. Heimdall's hardening check
reports a system where one of them is undone.

## Kernel settings

`/etc/sysctl.d/60-labyrinth-hardening.conf`:

| Setting | What it does |
| --- | --- |
| `dev.tty.ldisc_autoload = 0` | old serial-line modules are not loaded on any user's request (a recurring route to root) |
| `kernel.kptr_restrict = 1` | kernel addresses are hidden from programs without the syslog right |
| `fs.protected_fifos = 2`, `fs.protected_regular = 2` | programs cannot be tricked into writing to a planted pipe or file in shared folders such as `/tmp` |
| `net.core.bpf_jit_harden = 2` | the BPF compiler's output is hardened against smuggled code (where the kernel has the setting) |
| `net.ipv4.conf.*.send_redirects = 0` | the computer is not a router and never tells others to send their traffic another way |
| `kernel.kexec_load_disabled = 1` | no loading another kernel into the running one; even root needs a restart, which the boot checks and Heimdall see |

User namespaces stay allowed (Steam, Flatpak, browsers' sandboxes and Limbo need them), and so does nested virtualisation.

## Kernel parts that cannot be loaded

`/etc/modprobe.d/60-labyrinth-unused.conf` makes these modules fail to load, so nothing can pull them in on demand: the
kernel's SMB server (`ksmbd`), RDMA and NVMe over fabrics (`ib_core`, `rdma_cm`, `rdma_rxe`, `siw`, `nvme_rdma`, `nvmet`,
`nvmet_tcp`, `nvmet_rdma`), the VMware-only graphics driver (`vmwgfx`), rarely used network protocols (`dccp`, `sctp`, `tipc`,
`rds`), `n_hdlc`, and the old file systems `cramfs`, `freevxfs` and `jffs2`. The normal SMB client (`cifs`, for network shares
in Minos) stays available.

## Virtual machines for the kvm group only

`/dev/kvm` belongs to the `kvm` group with mode 0660 (`/etc/udev/rules.d/65-labyrinth-kvm.rules`, and
`/etc/tmpfiles.d/65-labyrinth-kvm.conf` at every start, since systemd's own rule makes it 0666). A bug in the kernel's virtual
machine code is then not a way to root for any program that runs. The installer puts every user in the group, so their virtual
machines keep working.

## The boot menu

systemd-boot's `loader.conf` says `editor no`: nobody at the keyboard can change a start's kernel command line from the menu
(`init=/bin/sh` would be a root shell without a password). Under Secure Boot the command line is inside each signed unified
kernel image, and the image's stub ignores options a menu entry passes, and takes no start-up image, credentials or add-ons
from the boot partition (next section). An older version from the menu starts with its root read-only under a layer in
memory, and `/boot` and `/efi` mounted read-only (`labyrinth-boot-generator`), so it cannot change the system's boot files
([RESCUE.md](RESCUE.md)).

## The start

`/boot` is not encrypted, so anyone who holds the disk can change what is on it. Under Secure Boot the firmware checks the
signature of each unified kernel image, and so of the kernel, the start-up image and the command line inside it. systemd's stub,
the small program at the start of such an image, then also takes things from outside the image that no signature covers: a
start-up image that a menu entry names, credentials and extension images from the boot partition, a command line word from the
board's SMBIOS strings, and add-ons signed with any key the firmware trusts, Microsoft's too, or with none at all when the image
allows that (its "trust on first use", since systemd 263; none of mine does). With them someone could run a program of their own
behind my signature, before the disk is unlocked.

So the images here are built with a stub of my own, `labyrinth-boot-stub`: systemd's, with a small patch that leaves all of
that out (the SMBIOS word only while Secure Boot is on; with Secure Boot off nothing is checked anyway). `bootctl status`
names it under `Current Stub` (`...-labyrinth`). It is built from the systemd release Arch ships, and
`scripts/vm/boot-stub.sh` shows in a virtual machine that systemd's stub takes each of these and mine none. When the stub is
updated, the images are built again in the same update, and the older versions' images the next time the keeper runs, one after
the other: each one starts with the earlier stub until its new image has taken its place. Where `/boot` has no room for both, the
old one goes first, and it leaves the menu when there is no room for a new one even then. One that can't be made or signed for
another reason leaves it too, but not in the middle of an update.

A signature should be for what was made a moment ago from files on the root, never for a file that was read from `/boot`, where
somebody may have changed it. So every unified kernel image, the system's own, an older version's or one that a rollback makes, is
built, signed and looked at in a folder on the root or in memory, and the signed file is then copied to `/boot`. An older
version's is made of the kernel and the start-up image that its snapshot holds. mkinitcpio's own sbctl hook, which signed what it
found on `/boot`, does not run any more. (mkinitcpio itself reads one thing there: a processor's microcode, when no package has put
it on the root. The processor checks its maker's signature on that.)

What is signed once starts on this computer for as long as the key is in its firmware, also when it was deleted long ago and
somebody puts it back. So the keeper signs only images of installed kernels and of the older versions that are kept, each with
the system's own command line (`/etc/kernel/cmdline` and `/etc/cmdline.d`, an older version's with its snapshot's options), and
other words in a kernel's preset change nothing. An image for a test or for finding a fault, with a debug shell for one, must
never be signed with these keys, not even for one start: switch Secure Boot off for it.

Two more programs can start from there:

- **systemd-boot.** Its package puts the program on the root, the signed copy lies beside it, and at the next start
  `systemd-boot-update.service` copies that one onto the EFI partition. sbctl signs whatever its list names, a program that a power
  cut has cut short too: it would have a good signature and start nothing. So the unit asks `labyrinth-boot-keeper loader` first,
  and the rescue does. The program has to be whole, and the signed copy has to be whole, of this program, and signed with the
  system's own keys. When it is not, it is signed again. When the program itself is damaged, a whole signed copy still counts,
  though nobody can tell then whether it is of the same version. When nothing can be signed, what is on the EFI partition stays.
  bootctl copies nothing over a systemd-boot of the same version. So after a change of keys the one on the EFI partition keeps
  its old signature. `labyrinth-selfcheck` says so, with the command: `run0 bootctl install --variables=no`.
- **The memory tester.** Its package puts the program straight onto `/boot`. The keeper takes it from there only when it has the
  SHA-256 that pacman has written down for it, keeps it on the root (`/var/lib/labyrinth/boot/memtest86x64.efi`), signs it
  there and puts it in its place. When something else lies there at a start, the kept one comes back.

None of this protects from somebody who can write on the root. Whether systemd-boot's program is the right one is not checked, only
that it is whole, and what pacman has written down is a file on the root like any other. Who can change those can also read
the keys. The encryption of the disk is there for that. sbctl's own pacman hook stays as well and signs all files in sbctl's
list at every update of a kernel, and a repair with the stick does (`sbctl sign-all`), each file where it lies. So nothing on
`/boot` or `/efi` belongs into that list. Yggdrasil's installer has put its own there until now (systemd-boot and the memory
tester), and somebody can have added one on purpose, so nothing here takes an entry out by itself. `labyrinth-selfcheck` names
each, with the command that does.

That closes the way through the stub, not every way past the start. What the system in the start-up image could still take
from outside is kept out by [the kernel command line](#the-kernel-command-line), and another disk by [the next
section](#the-computers-own-disk). The stub itself still adds a `console=` word when the firmware has a serial or VirtIO
console, from a fixed list.

A test install from before this package has to be installed again, with new keys: an update gives its images this stub as well,
but one that was signed before, with systemd's, stays startable while its key is in the firmware.

A system with systemd-boot that goes back from this version of `labyrinth-tools` to an older one needs `labyrinth-boot-keeper
leave` first. Its presets have `labyrinth-boot-keeper` make the image on `/boot`, an older one does not know how to, and
`mkinitcpio` would end with an error each time.

### The computer's own disk

The start-up image finds the encrypted disk by its UUID, which anybody can give to another disk. Put in the place of mine, that one
would be opened by a password or a key of its own, and somebody else's system would start behind my signature, or a hibernated
memory of theirs would be taken up. systemd can compare the key of the opened disk with a noted one, but it leaves that out for a
disk whose head says that its key has no length.

So the encrypted disk has a secret in it: 32 random bytes, in a place that btrfs leaves alone (the block at 512 KiB of the opened
disk). Every image that is signed for an encrypted system has the secret's SHA-256 inside, and a small program that compares
the two, after the disk is opened and before a hibernated memory is taken up from it or its root is mounted: both of them
require `labyrinth-own-disk.service` in the image. The program also asks the kernel whether one single key covers the whole of
the disk, since a disk's head is not encrypted and could name a second area beside mine. When something of that is not so, a
text says it, and the computer switches off after a minute, without a shell. It switches off at once when the program cannot
run. The next good start writes the refused one into the journal.

- `labyrinth-boot-keeper` puts it into the images, behind the start-up image, whatever that one is made of. So an older version
  that is from before all this has it too. A rollback and the rescue sign with the same code. An image that cannot have it is not
  signed: the system's old one stays, and the update says why. An older version that cannot have it leaves the menu.
- The secret is made by the first program that signs an image, once. A password that is changed or added, a rollback and a snapshot
  do not touch it, and a copy of the whole disk takes it along. A whole one is never replaced. When it is lost
  (`btrfs replace` onto another disk leaves it behind), the computer starts only with Secure Boot off, and the keeper makes a
  new one then and all images with it ([RESCUE.md](RESCUE.md#the-computer-says-that-this-is-not-its-disk)).
- While a disk is being encrypted anew (`cryptsetup reencrypt`) it has two keys, and is refused until that is finished.
- It needs btrfs right on the encrypted disk, as every install has it that does not choose something else for `/`. There is no
  place for the secret on ext4 or XFS. The file system has to be on that disk alone: after `btrfs device add` no new image is
  signed, since the kernel would read the system from whichever of its disks says that it is the newest. The system's own
  images that were signed before go on starting it, and say nothing about the added disk. The older versions leave the menu.
- It needs systemd in the start-up image (mkinitcpio's hooks `systemd` and `sd-encrypt`, as every install has them): one that
  starts with busybox (`udev`, `encrypt`) runs no units, and is not signed for an encrypted disk.
- The image's command line has to have `noresume`, or `resume=` with the same disk as `root=`. Without either, systemd would take
  the place of the hibernated memory from a variable of the firmware's, which anybody can write.
- With Secure Boot off it only writes a line into the journal: nothing is protected then, and whoever has changed the disk
  needs a way in. Without Secure Boot keys the images do not have it at all.

What it proves is that the disk is mine, not that nobody has changed it. Without the password nobody can write something of their
choice into an encrypted disk, but they can damage it, or put an earlier state of it back.

## The Secure Boot keys

What the computer starts is signed with keys in `/var/lib/sbctl`, on the root. The folder is a btrfs subvolume of its own
there, and a snapshot leaves out a subvolume that is inside what it is made of. With a copy of the keys in each snapshot, a
key that was changed would still be on the disk for as long as the oldest one, and a rollback would sign with it. On an
install from before that the next start makes a subvolume of the folder. Until those snapshots go, the ones that were made
earlier keep the copy that they have.

A rollback and its undo give the system that starts next the present keys before the two systems change places, so that a power cut
leaves none without them. The system that was set aside has them too until the restart. So the key is on the disk twice in that
time. The first start after that takes it out of the system that was set aside, but only when the running system's own keys
are whole and belong to its certificate. Others than its own stay there, unless the firmware is known to have its own: a rollback
by an earlier version can have brought old keys back, and those in the system set aside are the right ones then. If the running
system has none, it takes those of the system that was set aside last.

When there are no keys anywhere, it depends on the firmware. With Secure Boot on, no image is made that would not start: the old
one stays, and the update says why. With Secure Boot off, the images are made without a signature, and the update, the start and
`labyrinth-selfcheck` say that Secure Boot has to stay off until it is set up anew, since the firmware may still have the old
certificate. With systemd-boot `labyrinth-boot-keeper new-keys` does that ([RESCUE.md](RESCUE.md#new-secure-boot-keys)), with
GRUB only the installer. The installer's copy of that certificate, by which Settings knows that Secure Boot is set up, is called
`/var/lib/yggdrasil-install/secure-boot.pem.no-keys` then. When the keys come back it gets its name back too.

`labyrinth-boot-keeper new-keys` changes the keys ([RESCUE.md](RESCUE.md#new-secure-boot-keys)). The firmware is without any first, so
that every moment of it is one from which the computer starts. The price is that it starts anything until the restart after that.
The old certificate is not in the firmware's list afterwards: what has only the old signature is refused.

The USB stick, which installs and [rescues](RESCUE.md#the-stick), is not signed with a key that the firmware of an install knows, so it
starts only with Secure Boot off. That is on purpose. What starts from it takes another start-up image, any words on its command line and
a file system that nobody checks. A signed stick would be a way around everything above, for whoever has it in their hands:

- **One key of mine in the firmware of every install** would start each stick that I have ever signed on each of these computers. A stick
  with a fault in it could be taken back only by a change in the firmware of every one of them, and the key would be worth stealing.
- **A stick that the computer signs with its own keys** has the same hole on that one computer, and is the image with a shell that
  [these keys must never sign](#the-start).

So somebody has to go into the firmware's settings for the stick, where a password of the firmware's can stand before them. Afterwards
nothing would say that Secure Boot has stayed off. On a system that starts through systemd-boot the rescue therefore says before its
last question when it can be on again, and `labyrinth-selfcheck` warns as long as Secure Boot is set up and off.

## A power cut while /boot is written to

`/boot` is a FAT file system, since firmware reads no other. FAT has no journal, and one change of it is several writes to the
disk. I cut the power after each of them, on images of such a file system whose free space was full of old files and folders, and
looked at what was left:

- **A file renamed over another one**, which is how a file is replaced as a whole elsewhere: in up to half of the cases the name
  led to a file that cannot be read.
- **Two names exchanged** (`renameat2` with `RENAME_EXCHANGE`): the name always led to the whole old file or the whole new one.
  In the middle of it both names lead to the same content. The file check at the next start then empties the one that comes
  second in the folder.
- **A file deleted while another name leads to the same content:** that one cannot be read afterwards.
- **A long name** takes several entries in its folder. When these lie in two sectors, a cut can leave half of the name. The file
  check does not repair that, and Linux 7.3 stops all writing to `/boot` when it comes upon one at the end of a folder.
- **A name in a sector that its folder had not reached yet** can be on the disk before the sector in front of it. A folder ends at
  its first entry that was never used, so nobody sees the new file then, the file check included, and its room is lost.
- **A folder that is made, or that gets longer:** its new part can be reached before it is on the disk. What lay in that place
  before is then taken for names. The file check at the next start goes by them, and so it can cut a file off that is whole, even
  one that the system starts with.

So `labyrinth-boot-keeper` writes the system's own images and those of the older versions like this, and `labyrinth-rollback` and
`labyrinth-rescue` their files on `/boot` (`packages/tools/src/boot/fat.rs`):

1. The file check has to find the file system sound (`fsck.fat -n`, which changes nothing). While another program writes, it finds
   faults that are none, so it is asked up to three times, a second apart. With a fault that stays nothing is written or deleted.
   The keeper says which one it is, and `labyrinth-boot-keeper --help` how it is repaired. What the check at a start leaves as it
   is, and what is about no file (the label, for one), does not count. A fault that the check cannot repair is one for the
   rescue on the USB stick, which [makes the file system new](RESCUE.md#a-boot-that-the-file-check-cannot-repair). So is one that
   the check does not get past: it is ended after a minute, the run does not make it again, and nothing is written. A sound file
   system takes less than a second, but where a folder's name is on the disk and its content is not, the check is busy for hours.
2. The new file is made beside the old one under a hidden name, written to the disk and read back from there. An image that has to
   be signed is made and signed in `/var/cache/labyrinth-boot` first (by the rollback in memory), and only the signed one is copied
   to `/boot`.
3. Each new name goes where all of its entries lie in one sector, which a disk writes whole or not at all. The kernel puts a name
   into the first gap that is long enough. So files without content (`FILL0000.TMP` and so on) fill the gaps before that place,
   and go again right after. A sector that is full is on the disk before the next one gets a name.
4. The two names are exchanged. All that was written before is on the disk by then, and the exchange itself is before anything
   else happens. The hidden name stands behind the other one in the folder, so the file check would empty the hidden one.
5. The old file is deleted, but no file whose content another name leads to as well. The image of a kernel that only the system
   set aside has goes too. The start menu finds it by its name, so that is off the disk before its content is: a power cut
   leaves it whole or not there, and never cut short.
6. The system's own images are in `/boot/EFI/Linux`, which is there before the first start. Those of the older versions are all in
   one folder, `/boot/snapshots`, which the first run makes: that is at the end of the installation, when a power cut costs
   nothing but another try. A new folder stands behind everything else that is in `/boot`, because the file check
   leaves a content that two names lead to with the first of them. About 30 of the keeper's names fit into a folder before it gets
   longer, more than it ever has there. A folder is deleted only when the system is gone whose boot files an earlier version
   of the rollback has kept in it. Its name is off the disk then before its place is free, or the file check would need up to
   three starts to repair what a cut leaves.
7. A rollback has several files to replace. It makes all of them first, then exchanges one after the other, and deletes the old
   ones when the last one is in its place. The two systems change places by an exchange as well, so there is a whole one called
   `@` at every moment.

The system's own images need one thing more. A new kernel starts with its modules, which are on the root, and pacman does not wait
until they are on the disk. So all of the root is written out before the two names are exchanged, and with it a list of what
lies on `/boot` then (`/var/lib/labyrinth/boot/images.list`: each image's SHA-256, and which start-up image it is made of). At
each start `labyrinth-boot-check.service` compares `/boot` with that list and with the start-up images. What is not so it
makes again from the root: when the power went right before the exchange, when a file check has cut an image off, or when
another system on the computer has changed one. For that it needs the new start-up image whole on the disk, and it does not run
mkinitcpio. An update that was cut short earlier than that leaves the old image as it is, and the computer goes on starting
with the old kernel, which has kept its modules. Once the new kernel is there the journal says why the image stays (`journalctl
-b -u labyrinth-boot-check`), and the note on the desktop has the command that finishes the update, `labyrinth-package-hold
repair`.

The next run takes away what one that was cut short has left: hidden files, `FILL0000.TMP` and its like, and the pieces of files
that the check at a start saves as `/boot/FSCK0000.REC` and so on, each of which can be as large as an image. The pieces go only
when each installed kernel has its whole image there, signed if it has to be, and what there is of systemd-boot is whole, so that
nothing is lost that is missing elsewhere. They stay where another system has a folder, an image or a menu entry on the same
partition, since they can be its files. The keeper names them when `/boot` has no room.

What does not go this way yet is under [Known limitations](#known-limitations).

## The kernel command line

The installed system's command line is inside each unified kernel image, so under Secure Boot the image's signature covers it,
and [the stub](#the-start) takes no other word from outside. These words keep three things out that the system in the start-up
image would take from beside it: systemd credentials, partitions, and a memory image on another drive.

| Word | What it does |
| --- | --- |
| `systemd.import_credentials=no` and `systemd.imds=no` | the start takes no systemd credentials from the board's SMBIOS strings or a virtual machine's host, and asks no cloud's metadata service for them. A credential can add a service, and so run a program, before the disk's password and after it |
| `systemd.gpt_auto=no` | no partition is mounted or used as swap only because its type says so. `/etc/fstab`, which the installer writes, names every partition the system uses, a swap partition picked in the installer included. Without the word, a system that does not hibernate takes any swap partition on its disk, unencrypted ones and another Linux system's too: that system's hibernated memory would be overwritten |
| `resume=` and `resume_offset=`, or `noresume` | where a hibernated system's memory is taken from. On an encrypted install that is `/dev/mapper/labyrinth-root`, the opened disk, so a drive that only carries the same file system UUID is not taken for it. Where hibernation is not set up, `noresume`: without either word the start would look where the firmware variable `HibernateLocation` says, which any system on the computer can write |

The words of the first two rows are in `kernel_options` (`labyrinth-installer.conf`), those of the third in
`/etc/cmdline.d/labyrinth-resume.conf` (`labyrinth-install-bootfinish`). An older version from the menu has the first ones from
its own copy of the line, and always `noresume`.

A system installed before the installer wrote these words keeps the line it was installed with: updates do not touch it.
`labyrinth-selfcheck` says so, and `run0 labyrinth-selfcheck --fix-kernel-line` adds what is missing and says to restart:

- **On systemd-boot** the words of the first two rows go into a file of their own, `/etc/cmdline.d/labyrinth-start.conf`, and
  `mkinitcpio -P` builds the images once (signed when the Secure Boot keys are there). Each image has to carry the whole line.
  **On GRUB** they go at the end of `GRUB_CMDLINE_LINUX_DEFAULT`, and GRUB's menu is written again.
- **`resume=`** is changed only on an encrypted system, where it has the UUID of the system's own file system: it then names the
  opened disk, and `resume_offset=` stays. `noresume` is added only where neither word is there and no swap is on a disk. With such
  a swap and neither word nothing is changed about it, and the check says that the firmware's variable counts there:
  `labyrinth-install-bootfinish hibernation` (on systemd-boot) sets hibernation up, and a `resume=` or `noresume` of your own
  settles it too.
- **A word that says otherwise**, `systemd.gpt_auto=yes` for one, is somebody's own choice and stays.
- **It refuses** where the system would lose something: a file system or swap that is in use only because of its partition's type
  (it names each; a line in `/etc/fstab` keeps it), and a root found that way. When this start took credentials, it names them
  and goes on only after a yes; to keep them, put `systemd.import_credentials=yes` on the line yourself. It also refuses without
  room on `/boot` for the new image beside the old one, in an older version from the menu, and while a rollback waits for the
  restart.
- **When the build fails**, the old line is put back, and images that were already built with the new one are built again. Only
  when every image has the new line and `mkinitcpio` still ends with an error, as for an image of your own that nothing signs,
  the line stays, and the message says what to put right. A run that was cut short, by a power cut for one, is finished by the
  next.

On systemd-boot, older versions in the menu keep the line they were made with, so these words are missing in them until newer
ones take their place. On GRUB their entries are written again with the menu, and have the new words too.

## The firewall

The installer's last step (`labyrinth-install-bootfinish`) sets ufw to block incoming connections and allow outgoing ones, and
switches it on. Settings > Firewall shows it.

## AppArmor

CachyOS's kernel has AppArmor built in but leaves it out of its list of security modules. The kernel word
`lsm=landlock,lockdown,yama,integrity,apparmor,bpf`, on every Linux entry of the USB stick's boot menu and on the installed
system's command line (`kernel_options` in `labyrinth-installer.conf`, which the installer writes into `/etc/kernel/cmdline`),
switches it on, and `apparmor.service` loads the profiles in `/etc/apparmor.d` at every start. `aa-enabled` says `Yes`.

- **Which profiles:** the `apparmor` package brings 198 files (5.0.2). 77 of them refuse nothing by themselves (nearly all only
  let an app create user namespaces) and are loaded as they come. The other 121 would enforce:
  - 28 are loaded in complain mode instead: they log what they would refuse and refuse nothing. They are the ones for programs
    Labyrinth brings, among them ping, the Avahi daemon and `unix-chkpwd`, the password check of the lock and login screens, and
    five that name no program (another program or profile changes into them). A link named like the profile's file in
    `/etc/apparmor.d/force-complain` does that (`apparmor_parser` looks there for each file it loads).
    `journalctl -k -g 'apparmor="ALLOWED"'` shows what a profile in complain mode would have refused.
  - 93 are switched off, by the same kind of link in `/etc/apparmor.d/disable`: they are for programs Labyrinth does not bring
    (Samba, Dovecot, Apache and others), and so is the package's profile for the X server, which would only complain. In complain
    mode they would protect nothing, but `apparmor.service` compiles them at every start, and the start waits for it.
- **What the start costs:** with all 121 in complain mode the profiles took 3.9 seconds of one processor core (2.1 seconds with
  four at a time) on a desktop PC; as it is now, 0.8 (0.3 with four at a time). Keeping compiled profiles in a cache makes no
  difference: `apparmor_parser` never keeps one that a link puts in complain mode, and those are what takes the time.
- **Using a profile that is switched off** (after installing its program, Samba for example): copy it under a name of your own,
  `run0 cp /etc/apparmor.d/usr.sbin.smbd /etc/apparmor.d/my.usr.sbin.smbd`, and load it with `run0 systemctl reload apparmor`.
  The links go by a file's name, so the copy enforces, and an update leaves it alone. `labyrinth-selfcheck` then names it as
  one that enforces without being on Labyrinth's list.
- **Checking it:** `labyrinth-selfcheck` says how many profiles are loaded in enforce and in complain mode, and warns about a
  profile in enforce mode that is not on its list of enforcing profiles (empty). On a system whose command line lacks the
  word (one installed before the installer put it there), it says AppArmor is off, and `run0 labyrinth-selfcheck
  --fix-apparmor` adds it and says to restart. On systemd-boot the word goes into a file of its own,
  `/etc/cmdline.d/labyrinth-apparmor.conf` (`/etc/kernel/cmdline` is the installer's), `mkinitcpio -P` builds the
  images again with it (signed when the Secure Boot keys are there), and it checks that each image carries the system's whole
  line. On GRUB (a system installed before systemd-boot) it goes at the end of
  `GRUB_CMDLINE_LINUX_DEFAULT`, leaving the rest of the file as it is, and GRUB's menu is written again. In an older version
  from the boot menu, and while a rollback or an undo waits for the restart, it changes nothing and says why. When the
  command line has `apparmor=0` or another `lsm=` list (in `GRUB_CMDLINE_LINUX` or `GRUB_CMDLINE_LINUX_DEFAULT`; on
  systemd-boot in `/etc/kernel/cmdline` or a drop-in), it names each such word and its place, and takes them out only after a
  yes. A list with a module that Labyrinth's leaves out stays as it is: `apparmor` can be added to it by hand, except beside
  SELinux or Smack, since the kernel runs only one of the three.
- **Starting once without it:** on systemd-boot the menu has no editor (above), so a single start cannot leave the word out;
  every profile is in complain mode, so none refuses anything a start needs, and the stick's rescue shell
  ([RESCUE.md](RESCUE.md)) reaches a system that does not start. On GRUB press `e` on the entry in GRUB's menu, delete the
  word from the line that starts with `linux`, and press Ctrl+X. In the stick's own menu, `e` opens an entry's line and Enter
  starts it.

## How it is tested

- `tests/test_apparmor.sh`: the kernel word on every Linux entry of the stick and in the installer's settings, the package and
  its service on the image, and nothing that restricts user namespaces.
- `tests/test_apparmor_profiles.py`: reads the package's profiles and fails when one that enforces has no link in
  `force-complain` or `disable`. The ISO build runs its `OnTheImage` part on the finished image and stops when a profile is
  switched off whose program is there.

## Known limitations

- Nothing of Labyrinth's own is confined by an AppArmor profile; the profiles loaded are the package's, in complain mode where
  they would enforce.
- While Secure Boot is off, the words on [the kernel command line](#the-kernel-command-line) do not hold against somebody who can
  set the board's SMBIOS strings (in its firmware, or as a virtual machine's host): the stub adds such a string to the line
  then, and the last word of a kind counts. Only `noresume` cannot be taken back.
- A power cut can still leave a system that does not start by itself: systemd replaces systemd-boot by a rename, at the first start
  after an update of it, and not [as above](#a-power-cut-while-boot-is-written-to). A cut there can take the menu away, with the
  older versions in it. The rescue on the USB stick repairs that ([RESCUE.md](RESCUE.md)).
- A rollback and its undo exchange two systems on one partition and their boot files on another. No disk does both at once, so a
  power cut in the second or so between them leaves the one system with the kernel of the other. Its modules are not those of that
  kernel then, and many devices do not work, or it does not start. When that start gets as far as the comparison of `/boot`,
  it makes the system's own images again, and the next start is a normal one. When it does not, the rescue makes them; after a
  rollback, `labyrinth-rollback undo` can put the other system back instead.
- A power cut in the few milliseconds in which a folder on `/boot` is made or gets longer can cost a file that is whole: an older
  version's image, or one that the system starts with. The next start makes such a one again, or the rescue. After the
  installation the keeper makes no folder, unless somebody has deleted `/boot/snapshots`, and `/boot/loader/entries` gets
  longer only with many entries that are not its own. Such a cut can also leave files with made-up names, `FSCK0000.003` for
  one. In `/boot/loader/entries` nothing takes them away; they do no harm.
- Without Secure Boot the start knows the system's disk by its UUID only. Another encrypted disk with the same UUID in its
  place opens under the same name, without asking when it brings a key for this computer's TPM, and is then taken for the
  system's, a hibernated memory on it included ([with Secure Boot it is refused](#the-computers-own-disk)). On an unencrypted
  install any drive with the file system's UUID can take the system's place, for `resume=` too.
- Secure Boot is set up only on a computer whose firmware is in setup mode at the install, and on an encrypted disk only with
  btrfs for `/` ([INSTALLER.md](INSTALLER.md#secure-boot)). Without it, whoever can write to the boot partition, which is not
  encrypted, can change what starts, and so catch the disk's password. With it, the program files the firmware starts are
  checked (systemd-boot, the unified kernel images with the start-up image and command line inside them, memtest), and an
  encrypted disk has to be [the computer's own](#the-computers-own-disk). What the system reads after that is not checked. On
  an unencrypted disk, anyone who holds the disk can change the system's own files and read the signing keys in
  `/var/lib/sbctl/keys`. The kernel is not locked down under it, and module signing is not enforced.
