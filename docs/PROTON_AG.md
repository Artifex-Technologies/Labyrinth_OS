# Proton AG services: Proton VPN, Proton Drive and Proton Pass

Not related to Valve's Proton game layer: see [PROTON_GAMES.md](PROTON_GAMES.md).

## What Agora offers of Proton's (2026-11-28)

Every one is optional, and none is needed by the system; each is Proton's own release, from Arch's repository or through the
AUR recipe that downloads it from Proton (checked: the recipes fetch from proton.me or the project's own GitHub releases).

| In Agora | What it is | From |
| --- | --- | --- |
| Proton Mail | mail and calendar, Proton's desktop app | AUR `proton-mail-bin` |
| Proton Mail Bridge | Proton Mail in Thunderbird and other mail programs (paid plans) | Arch `protonmail-bridge` |
| Proton Pass | passwords, Proton's desktop app | AUR `proton-pass-bin` |
| Proton Pass command line | `pass-cli`, for scripts and terminals | AUR `proton-pass-cli-bin` |
| Proton VPN | Proton's Linux VPN app | Arch `proton-vpn-gtk-app` |
| Authenticator | Proton Authenticator and Yggdrasil's window on its codes | AUR `proton-authenticator-bin` |
| Lumo | Proton's AI assistant, its desktop app (a window on Proton's service) | AUR `lumo-bin` |
| Proton Meet | encrypted video calls, Proton's desktop app | AUR `proton-meet-bin` |
| Standard Notes | encrypted notes; part of Proton since 2024, with its own accounts | AUR `standardnotes-bin` |

Proton Drive is not in Agora: it is built in, through rclone, which every install has (LAB-87, below).

Not offered, because Proton has no Linux program for them: Proton Wallet, Proton Docs and Sheets, a separate Calendar app (it
is part of the Mail app) and SimpleLogin (a browser extension and a website). Lumo's developer API is announced and not open;
until it is, Lumo is its own window and not part of the assistant tools.

## Proton Drive

There is no official Proton Drive client for Linux. What exists:

| Option | How it works | Verdict |
| --- | --- | --- |
| `donniedice/protondrive-linux` | Tauri window around Proton's web app; AGPL-3.0; experimental folder sync, no mount | Not a file-manager integration, and AGPL; rejected |
| rclone `protondrive` backend | rclone speaks to Proton Drive and can FUSE-mount it | **Chosen for now**: in the base system (with fuse3) since 2026-12-04, mounts at `~/ProtonDrive` |
| The `proton-drive` CLI in your `Documents\Github` folder | A single Bun-compiled executable (Linux ELF + Windows exe). Embeds `@protontech/drive-sdk`, Proton's own SDK. Not signed | Promising; blocked on provenance and its command list (see below) |

### How it appears in minos

The explorer does not speak any cloud protocol. A provider is a **folder kept
populated by another process**, exactly how OneDrive looks in Windows Explorer.
`places::proton_drive()` looks for `~/ProtonDrive` (our mount) then
`~/Proton Drive` (the official Windows client's name), or whatever
`MINOS_PROTON_DRIVE` points to. It shows under **Cloud** in the sidebar, or
greyed out as "not mounted" with the expected path. The mount unit ships with Minos
(Yggdrasil) as the user unit `/usr/lib/systemd/user/proton-drive.service`.

### The official `proton-drive` CLI

Downloaded by the owner from Proton's own website. It is not needed: the plan
is rclone plus the folder links below. It is unsigned and was not run here. It
stays an option if it turns out to offer hashes or a mount that rclone lacks.

The `Documents/Github` folder also holds a recovery-codes text file; it was not
opened. Those codes belong in a password manager, not a synced file.

## Folder links and verification (built)

`minos-cloud` (and the sidebar's **Cloud** section in the explorer):

    minos-cloud link docs ~/Documents/Github "proton:My files/Documents/Github"
    minos-cloud verify docs

Verification is read-only and compares `rclone lsjson -R --hash` of the local
folder against the remote one: missing on either side, size differences, and
content (hash) differences. It reports "Verified" only if **every** file was
matched by a hash both sides provide; if Proton Drive offers no hash rclone can
use, files are matched by size only and the result says so (amber), never green.
Exit code 0 means fully verified. The explorer shows the last result as a badge
next to each link (check = verified, warning = size-only, cross = problems,
`?` = not run) and "Verify now" in its context menu.

Tested: the comparison logic (5 unit tests) and, with rclone 1.75.1 on Windows,
the whole CLI flow against two local folders: it flagged a file missing on one
side and a same-size file with different content (exit 1), then reported
"Verified: 3 files match by hash" once fixed (exit 0). **Not tested:** against a
real Proton Drive remote. Whether Proton Drive exposes hashes through rclone is
still unknown; if it doesn't, results will show amber "size only". Note this
checks that files match; it is not a sync tool and does not copy anything.

## Proton Pass

Proton publishes the desktop app only as `.deb` and `.rpm`
([setup page](https://proton.me/support/set-up-proton-pass-linux)); there is no
official Arch package, and the community AUR package (`proton-pass-bin`) has had
reported launch problems on CachyOS. Labyrinth builds its own package instead:
`packages/pkgbuilds/proton-pass` repackages Proton's **official RPM**, pinned to
one version with its SHA-512 (taken from Proton's `version.json`, and re-hashed
independently here: it matched). It is listed in `packages.x86_64`.

- The RPM is an Electron app (`/usr/lib/proton-pass`), so the PKGBUILD lists the
  usual Chromium runtime libraries and sets `chrome-sandbox` setuid, as Arch's
  Electron packages do.
- Updating is manual: bump `pkgver` and the hash from `version.json`. Pinned on
  purpose, so nothing changes under you without a visible commit.
- **Not built or run on Linux.** Unknowns: whether the dependency list is
  complete, and whether the desktop app's browser-extension unlock works.
- The browser extension (Firefox/Chrome/Brave) installs from the browser's store,
  not from us. Proton also has a separate `proton-pass-cli` (AUR); not packaged.

## Sync badges in the explorer

Files and folders inside a linked folder get an icon from the link's **last
verification** (not live transfer state; Proton's client exposes none):
green check = matched by hash, amber warning = matched by size only, red cross =
differs (a folder shows red if anything inside differs), grey `?` = never
verified, blue arrows = a folder that contains a linked folder. Hover for the
explanation. Re-run **Verify now** (sidebar, Cloud) to refresh them. Seen working
on the real `.obsidian` folder of the book vault (Windows). Note that folder holds
three `workspace (# Edit conflict …).json` files: Proton Drive's conflict copies
from Obsidian's constantly-rewritten workspace file.

## Connecting from Minos (built)

In Minos, **Cloud → Proton Drive (click to connect)** opens a sign-in form (email, password,
2FA code if you use one, mailbox password only if you set a separate one). It creates the rclone
remote `proton` (type `protondrive`; passwords are scrambled with `rclone obscure`, read from
stdin) and runs `systemctl --user enable --now proton-drive` (the user unit that comes with
Minos; a copy in `~/.config/systemd/user/` wins). Once signed in, a click on a not-mounted entry just
starts the mount. A wrong sign-in deletes the half-made remote. The 2FA code only has to be fresh
for this one sign-in. **Not yet tested against a real Proton account.**

## Status column in Minos (built)

Inside Proton Drive, Minos's details view has a **Status** column like Windows: a blue cloud outline = only in Proton Drive
(opening it downloads it; a partly downloaded file still counts as cloud), a green ring with a check = whole file on this computer.
It is read from rclone's cache (`~/.cache/rclone/vfs` and `vfsMeta`), so it needs no network and assumes the remote is named `proton`.
Narrow panes and the grid view show the mark next to the name instead. Minos's Menu > Settings... > "Show Proton Drive file status" switches it off.

Two more marks: blue circling arrows = uploading (or waiting to upload), red cross = the upload failed. rclone keeps retrying by itself;
right-click the file and choose **Retry sync** to try at once. These come from rclone's upload queue through a control socket
(`$XDG_RUNTIME_DIR/rclone-proton.sock`, readable only by you), which the mount unit now starts with `--rc`. An older unit without it
still shows a changed, not yet uploaded file as syncing but cannot show failures or retry: copy the new unit and
`systemctl --user restart proton-drive`.

## Proton VPN

Unlike Drive and Pass, Proton VPN is in Arch's own `extra` repository (checked 2026-10-16: `proton-vpn-gtk-app` 4.18.6, plus
`proton-vpn-daemon` for split tunnelling and a command-line `proton-vpn-cli`). Proton's [Arch page](https://protonvpn.com/support/official-linux-vpn-arch)
says the Arch package is community-maintained while they work towards official support, so nothing needs packaging here: it is the
optional software component `proton-vpn` (Settings > Apps > Optional software, or `labyrinth-apps install proton-vpn`), and part of the
"everything" preset.

- It stores your login in the system keyring. Labyrinth already uses gnome-keyring, which Proton lists as the supported one.
- Split tunnelling needs `systemd-resolved`, which is off here (it changes how DNS is set up), so that feature stays off until you enable it.
- It connects through NetworkManager (WireGuard). Heimdall's connection log will show traffic going to the VPN server instead of the real
  destinations while it is on; per-app Block and Ask rules (Settings > Apps) still apply to each app inside the tunnel.
- Not installed or tried on this machine yet (it needs `pacman`, so your password): run the install, open Proton VPN and sign in.
  One report (a forum post, not Proton) mentions a kill-switch problem with the AUR build; the kill switch should be tested once after
  installing: connect, then pull the network and check nothing leaks.
