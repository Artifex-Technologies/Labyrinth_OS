# Flashing the ISO and the first boot

How to write the ISO to a USB stick, try Labyrinth live, install it, and what to check after the first start. Yggdrasil is the
desktop, its greeter (through greetd) the login screen, and Yggdrasil's installer the installer.

## What you need

- The ISO (`labyrinth-VERSION-DATE-x86_64.iso`, for example `labyrinth-1.0.0-2026.11.11-x86_64.iso`) and its SHA-256 checksum.
- A USB stick of **8 GB or more**. Everything on it is erased.
- A screen, a keyboard and a mouse. A network helps: the parts chosen on the installer's Optional software page come from the
  internet at the first login. There is no need to connect before starting the installer: its Network page joins a Wi-Fi
  network (a USB Wi-Fi adapter works too, see [HARDWARE.md](HARDWARE.md)), and it can be skipped; with a cable already
  connected, or without any Wi-Fi adapter, the page is not shown. A network joined there is kept for the installed system.

## 1. Flash the USB stick (on Windows)

1. Download **Rufus** (rufus.ie) and open it.
2. Device: your USB stick. Boot selection: the ISO.
3. Partition scheme: **GPT**, target system: **UEFI (non CSM)**.
4. Press START. If Rufus asks, choose **"Write in DD Image mode"**. Do not choose ISO mode.
5. Wait for READY (about 5 to 15 minutes), then eject the stick.

Optional check: in PowerShell, `Get-FileHash <path to iso> -Algorithm SHA256` should match the published checksum.

Afterwards Windows may call the stick unusable or write-protected, and Rufus or diskpart refuse it.
`scripts/windows/Reset-UsbDrive.cmd` (double-click; it asks for administrator rights) lists only USB drives, clears the write
protection, wipes the stick and formats it again (exFAT by default; `-Fs none` leaves it empty for Rufus). Everything on the
chosen stick is erased. A stick with a physical lock switch, or one that has worn out, cannot be fixed this way; the script says
which.

## 2. Firmware (BIOS) settings

- **Boot mode: UEFI** (not Legacy or CSM). The installer needs UEFI.
- **Secure Boot: off for the stick** (it is not signed for it). The installer sets Secure Boot up when the firmware is in setup mode (clear its Secure Boot keys first) and there is no other system's boot loader on the EFI partition (Windows' `Microsoft` folder is fine; a PC maker's folder such as `EFI/HP`, `EFI/Dell` or `EFI/Lenovo` counts as another system, and the install log names the folder that stopped it) (the full list: Yggdrasil's INSTALLER.md, "Secure Boot"). Systems on other disks are not checked: those Microsoft did not sign stop starting once Secure Boot is on. It does this on encrypted and unencrypted installs alike. The installed system's `/var/log/installer.log` says whether it did: look for the line `Secure Boot: keys made and N boot files signed` (the earlier line `INFO Secure Boot is set up` alone is not enough, since signing can still fail after it). Switch Secure Boot on after the first start only when that line is there and the first start enrolled the keys (`journalctl -u yggdrasil-secure-boot-enroll` says so, and `sbctl status` shows Setup Mode disabled); otherwise leave it off, since the firmware's factory keys refuse this systemd-boot. If it was not set up after you cleared the keys (the install declined, or the enrollment failed), restore the firmware's factory keys ("restore factory keys" or "install default keys") and leave Secure Boot off. With Windows on the computer, save its BitLocker recovery key first: changing Secure Boot settings makes Windows ask for it. On some firmware, clearing the keys also empties the revocation list (dbx), which the install does not restore ([INSTALLER.md](INSTALLER.md#secure-boot)).
- **Storage: AHCI.** Some PCs (Dell's often) ship with "RAID On", under which Linux cannot see an M.2 drive. Changing it stops an
  existing Windows on that machine from booting, so only change it on a disk you will erase.

## 3. Boot the stick and try it live

Pick the stick's UEFI entry in the firmware's boot menu (F12 on Dell, F11 or F8 on many others). The boot screen shows
Labyrinth's logo, then the Yggdrasil desktop comes up by itself: the live user is signed in without a password. The stick's own
menu also has an entry "with speech": it reads the text console aloud, the live desktop starts the Orca screen reader by
itself (Super+Alt+S stops and starts it), and the installer then has the screen reader ticked. The menu's Rescue entries are
for an installed system that no longer starts ([RESCUE.md](RESCUE.md)). On a computer where Labyrinth is installed, the
stick's menu is usually hidden, as the installed system's is (section 5): the stick then starts the live desktop without
speech, with no menu and no beep. Hold the space bar while the stick starts to see its menu and choose another entry, such as
"with speech". Try it before installing:

- Does every screen come up at its full resolution and refresh rate? Is the network up (top bar)?
- Tap the **Super** (Windows) key: the start menu opens. Super+Return opens a terminal (Ghostty), Super+E opens Minos.
- If you see "ERROR: no root file system image found" and a `[rootfs ~]#` prompt, power off and boot the stick again.

## 4. Install

1. Tap Super, type "install", and open **Install Labyrinth**.
2. The pages, in order (pictures of each in
   [Yggdrasil's INSTALLER.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md)):
   - **Welcome:** the language.
   - **Appearance:** the desktop's layout (macOS-style top bar and dock, or a Windows-style taskbar) and the system font
     (Atkinson Hyperlegible by default; Lexend and OpenDyslexic are there too).
   - **Network:** join a Wi-Fi network (a secured one asks for its password; **Hidden network…** takes a name that is not
     broadcast), or **Skip**. Without a network, device software, browsers not on the stick and the latest updates wait until
     you connect in Settings > Wi-Fi & Network. With a network cable already connected, or on a computer without Wi-Fi, this
     page is not shown (the summary says when you are offline). The page shows each Wi-Fi adapter's address (MAC) with a Copy
     button, for a network that reserves addresses or lets only known ones in. Heimdall gives each network a private address,
     so the join form has **Use this computer's real address**: tick it for such a network, and on the installed system make it
     a home network with the real address in Heimdall (`sudo heimdall-wifi-guard trust --home --real-address` while connected)
     so it keeps using the real one. Heimdall's levels: plain `sudo heimdall-wifi-guard trust` makes a network **trusted** (no
     "untrusted" notices, every protection kept, a private address); `trust --home` makes it your home network (the device list
     and discovery on). A network cable gets the same private address: for a wired home network whose router reserves an
     address for this computer, run `sudo heimdall-wifi-guard trust --home --real-address` while plugged in, or use "This is my
     home network" on the wired network's page in Settings. To let others on one network find this computer (casting,
     printers, Syncthing) whatever its level: `sudo heimdall-wifi-guard discoverable on`, or the switch on the network's page in
     Settings > Wi-Fi & Network, which asks for the password.
   - Plugged in later: a cable connects by itself (the offline notes go); a USB Wi-Fi adapter brings a **Join a Wi-Fi network**
     button on the page you are on, and you come back there after joining. Once online, the installer already downloads the
     browsers and optional software you chose (the summary says how far it is), so the install is quicker.
   - **Keyboard:** first the arrangement (QWERTY, QWERTZ, AZERTY, Dvorak, Colemak or another alphabet), then the layout. Try it in
     the box.
   - **Time zone:** click your part of the world map, or pick from the list beside it (search by city, country or offset).
   - **Disk:** choose the disk, then how: beside Windows (when the disk holds it), erase all of it, or choose partitions by hand
     (for example keeping Windows' EFI partition, which then needs a boot partition of 1 GB or more at `/boot` for the start-up
     images). Encryption is on by default: type its password twice. **Next** asks once
     more before anything is written; from then on the system is copied while you answer the remaining pages, and there is no
     way back to this page.
   - **Your account:** your name, the account name, the computer's name, the password twice.
   - **Browsers:** Vivaldi is on the medium; tick others (Firefox, Brave, LibreWolf ...) and pick the default.
   - **Optional software:** Sarina and Heimdall, Steam, device software (Logitech, gaming mice, Razer, Corsair, Xbox
     controllers, HP printers, firmware updates), a laptop's fingerprint reader, cooling and on-screen keyboard, and the screen
     reader. An entry is ticked already when it fits this computer (such a device plugged in, a laptop, the medium carrying it);
     the screen reader is ticked when the stick was started with speech. See [COMPONENTS.md](COMPONENTS.md).
   - **Summary:** every choice on one page; **Install** finishes the work.
3. **Installing** shows each step. When it says it is done, press **Restart now** and remove the stick.

What it does: a 2 GiB EFI partition for the boot loader and the start-up images, and the rest for the system (beside Windows a
1 GB boot partition and the system, with the boot loader added to Windows' EFI partition; or the partitions you chose), LUKS2 if
encryption is on, btrfs with `@`, `@home`, `@cache` and `@log`, the system copied from the stick, your account (an
administrator with sudo; root stays locked), systemd-boot with a start-up image for each kernel, snapper, zram and a swap file
for hibernation, and the firewall on. Details: [INSTALLER.md](INSTALLER.md#the-installed-system) and
[Yggdrasil's INSTALLER.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md).

## 5. The first start

- The boot menu shows for 2 seconds at the first start, also when Labyrinth was installed on this computer before (the
  install removes the setting that hid it). From then on it is hidden and the computer starts straight into Labyrinth; hold
  the space bar while it starts to see the menu: the `linux-cachyos` kernel (the default), the LTS kernel, the older
  versions (section 6), memtest86+, Windows when it is on the same EFI partition, and the firmware's settings. After a start
  that did not reach the login screen (a power cut, the power button held, a crash), and after an older version, the menu
  shows for 2 seconds again at the next start: each start that reaches the login screen hides it for the next one, and early
  in every start the start-up image shows it again. A start that stopped before that early step (in the firmware, or at the
  disk password when the system can hibernate) leaves the menu hidden: hold the space bar. The setting is the firmware's,
  read by every systemd-boot on the computer, so while it hides this menu it hides the USB stick's too (section 3).
- With encryption, the start-up image asks for the disk password, once, in the keyboard layout you chose in the installer;
  that password alone opens the disk. Checking it takes about 2 seconds, on purpose: its key slot is Argon2id, measured at the
  install to take 2 seconds on this computer with up to 1 GiB of memory, so every guess at a stolen disk's password costs that
  memory and time. Details: "The encrypted disk's key slots" in
  [Yggdrasil's INSTALLER.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md).
- Then the boot screen, then Yggdrasil's login screen.

- At the first login, the parts ticked on the Optional software page that were not on the stick are installed, online. Notifications
  say what is happening, and the password box asks once. Without a network they are installed as soon as the computer comes
  online; Agora can install them at any time.

## 6. What to check

- `systemctl is-system-running` says `running`; `systemctl --failed` lists nothing. A failed `yggdrasil-secure-boot-enroll.service` means the Secure Boot keys were not enrolled: leave Secure Boot off, and restore the firmware's factory keys ("restore factory keys" or "install default keys") as section 2 says, so that the firmware is not left in setup mode.
- No live leftovers: `ls /etc/sudoers.d` has no `00-live-nopasswd`, `/etc/greetd` has no `live.toml`, and there is no `live` user.
- **sudo:** `sudo --version` says sudo-rs, `sudo -v` takes your password, and `pacman -Q sudo` names labyrinth-sudo-rs.
- **coreutils:** `ls --version` says uutils coreutils, `pacman -Q coreutils` names labyrinth-coreutils-rs, and `pkexec /usr/bin/true` takes your password and ends without an error (Settings asks for passwords that way).
- **Firewall:** `sudo ufw status` says active, incoming denied, outgoing allowed. Settings > Firewall shows the same.
- **AppArmor:** `aa-enabled` says `Yes`, and `labyrinth-selfcheck` says "AppArmor: on: 0 profiles in enforce mode" with how many
  are loaded in complain mode (the apparmor package's profiles that would enforce load in complain mode,
  `/etc/apparmor.d/force-complain`); `journalctl -k -g 'apparmor="DENIED"'` finds nothing.
- **Snapshots:** `sudo snapper list` shows "Fresh Labyrinth OS install". After the first update (or any package installed or
  removed) it also shows a `pre` and `post` pair around it, and `sudo labyrinth-rollback --dry-run last-update` names the `pre`
  one. The boot menu's older versions are the two newest snapshots from before an update (the fresh install until there
  are two): each starts the system as it was then, with its own kernel, read-only, and what it changes in the system is gone
  at the next start (home folders, `/var/log` and `/var/cache` are the real ones). Settings > Restore points lists every
  snapshot. To make an older version the system, start normally and run `sudo labyrinth-rollback N` ([RESCUE.md](RESCUE.md)).
- **Boot:** `bootctl status` names systemd-boot and whether Secure Boot is on; `bootctl list` marks
  `labyrinth-linux-cachyos.efi` as the default and lists the LTS kernel, the older versions and memtest86+.
- **Hibernate:** `swapon --show` lists `/swap/swapfile` and zram; `cat /proc/cmdline` has `resume=` and `resume_offset=`. Choose
  Hibernate in the power menu: the machine powers off, and on the next start it comes back to the same windows. An older
  version started from the menu while the system is hibernated restarts the computer into the hibernated system instead, so
  nothing of it is lost; shut it down normally first to try an older version.
- Vivaldi (or the default you chose) opens web links, Minos previews files, sound and the network work, and wireless keyboards do
  not drop keys.

If anything fails, note what is on the screen (a photo works). When the system does not start at all, the stick's Rescue
entries repair it ([RESCUE.md](RESCUE.md)).

## 7. Sarina (if you chose Sarina)

Open **Sarina** from the start menu. It installs the model server (Ollama) if it is not there, asking first, starts it if it is
not running, and if no model is installed it suggests one that fits your memory and asks before downloading it (a few
gigabytes). **Sarina Console** opens Sarina's web console in the browser. From a terminal: `labyrinth-sarina`,
`labyrinth-sarina gui`, `labyrinth-sarina model`. Super+S asks Sarina a question by voice (tap to start, tap again to send).

## 8. Monitors

Until you set them, every monitor runs at its fastest mode. Settings > Displays sets the resolution, refresh rate, scale, layout
and Night Light; it saves them in `~/.config/yggdrasil/monitors.lua`.

## 9. Coming from Windows

The Windows shortcuts work:

| Keys | Does |
|---|---|
| Super (tap) | Start menu |
| Super + E | Minos (files) |
| Super + I | Settings |
| Super + L | Lock |
| Super + V | Clipboard history |
| Super + Shift + S, Print | Screenshot (area, window or screen) |
| Ctrl + Shift + Esc | Task Manager |
| Super + arrow keys | Snap the window (left and right halves, up maximizes, down minimizes) |
| Super + T | Tile or float the window |
| Alt + Tab, Alt + F4 | Switch windows, close a window |
| Super + F | Full screen |
| Super + N, Super + C | Notifications, calendar |
| Super + A | Quick settings |
| Super + / | Every shortcut |

The full list is Yggdrasil's
[SHORTCUTS.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/SHORTCUTS.md).

**Settings** (Super + I) is Yggdrasil's own: Wi-Fi & Network, Bluetooth, displays, sound, keyboard, printers, power, appearance,
apps, games, security, the firewall, restore points, users, date and time.

In a terminal, `cls` clears the screen and `ipconfig` / `ipconfig /all` print the network setup in the Windows layout
(`/release`, `/renew` and `/flushdns` work too). `ip a` shows the Linux view.
