# Proton AG services: Proton VPN, Proton Drive and Proton Pass

Not related to Valve's Proton game layer: see [PROTON_GAMES.md](PROTON_GAMES.md).

## What Agora offers of Proton's

Every one is optional, and none is needed by the system; each is Proton's own release, from Arch's repository or through the
AUR recipe that downloads it from Proton (the recipes fetch from proton.me or the project's own GitHub releases). Each is a
component ([COMPONENTS.md](COMPONENTS.md)).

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

Proton Drive is not in Agora: it is built in, through rclone, which every install has (below).

Not offered, because Proton has no Linux program for them: Proton Wallet, Proton Docs and Sheets, a separate Calendar app (it
is part of the Mail app) and SimpleLogin (a browser extension and a website). Lumo has no open developer API, so it is its own
window only.

## Proton Drive

There is no official Proton Drive client for Linux. Labyrinth uses rclone's `protondrive` backend, which speaks to Proton
Drive and mounts it with FUSE; rclone and fuse3 are in the base system.

### Signing in and the mount

Proton Drive is added in Settings > Cloud storage (which runs `rclone config create proton protondrive --all` in a terminal, so
the password and two-factor code never pass through Settings) or from Minos: its **Cloud storage** row "Proton Drive (click to
connect)" opens a sign-in form (email, password, 2FA code if you use one, mailbox password only if you set a separate one).
Minos creates the rclone remote `proton` (type `protondrive`; passwords are scrambled with `rclone obscure` and never put on a
command line) and runs `systemctl --user enable --now proton-drive`. A wrong sign-in deletes the half-made remote. The 2FA code
only has to be fresh for this one sign-in.

The mount is the user unit `proton-drive.service`, which ships with Minos (Yggdrasil): `rclone mount proton: ~/ProtonDrive`
with a full VFS cache (at most 20 GB) and a control socket private to you (`$XDG_RUNTIME_DIR/rclone-proton.sock`). A failed
login is retried at most three times in ten minutes, so Proton does not lock the account. A copy of the unit in
`~/.config/systemd/user/` wins. Once signed in, a click on "Proton Drive (click to connect)" starts the mount.

### How it appears in Minos

The explorer does not speak any cloud protocol. A provider is a **folder kept populated by another process**, the way
OneDrive looks in Windows Explorer. Minos looks for `~/ProtonDrive` (the mount) then `~/Proton Drive` (the official Windows
client's name), or whatever `MINOS_PROTON_DRIVE` points to. It shows under **Cloud storage** in the sidebar once Proton Drive
was added, or as "Proton Drive (click to connect)" when it isn't connected (point at it to see the path).

### Status column

Inside Proton Drive, Minos's details view has a **Status** column like Windows: a blue cloud outline = only in Proton Drive
(opening it downloads it; a partly downloaded file still counts as cloud), a green ring with a check = whole file on this
computer. It is read from rclone's cache (`~/.cache/rclone/vfs` and `vfsMeta`), so it needs no network and assumes the remote
is named `proton`. Narrow panes and the grid view show the mark next to the name instead. Minos's Menu > Settings... > "Show
Proton Drive file status" switches it off.

Two more marks: blue circling arrows = uploading (or waiting to upload), red cross = the upload failed. rclone keeps retrying
by itself; right-click the file and choose **Retry sync** to try at once. These come from rclone's upload queue through the
mount's control socket.

### Folder links and verification

`minos-cloud` (and the sidebar's Cloud storage section in the explorer):

    minos-cloud link docs ~/Documents "proton:My files/Documents"
    minos-cloud verify docs

Verification is read-only and compares `rclone lsjson -R --hash` of the local folder against the remote one: missing on
either side, size differences, and content (hash) differences. It reports "Verified" only if **every** file was matched by a
hash both sides provide; if Proton Drive offers no hash rclone can use, files are matched by size only and the result says so
(amber), never green. Exit code 0 means fully verified. The explorer shows the last result as a badge next to each link
(check = verified, warning = size-only, cross = problems, `?` = not run) and "Verify now" in its context menu. It checks that
files match; it is not a sync tool and copies nothing.

Files and folders inside a linked folder get an icon from the link's **last verification** (not live transfer state): green
check = matched by hash, amber warning = matched by size only, red cross = differs (a folder shows red if anything inside
differs), grey `?` = never verified, blue arrows = a folder that contains a linked folder. Hover for the explanation. Re-run
**Verify now** to refresh them.

Tests (in Yggdrasil): the comparison logic in `packages/minos/src/cloud.rs`, and the sign-in in
`packages/minos/tests/proton_signin.rs`, with stand-ins for rclone, systemctl and mountpoint, which checks that no secret
reaches a command line or an environment and that rclone's other remotes are kept byte for byte.

## Proton Pass

Proton publishes the desktop app as `.deb` and `.rpm` ([setup page](https://proton.me/support/set-up-proton-pass-linux)).
Agora installs it from the AUR's `proton-pass-bin`, which repackages Proton's own release, and its updates keep it current.
CachyOS packages its own build as `proton-pass`, which conflicts with it: when that one is installed, the component counts as
installed and nothing is installed over it (`installed_as` in components.json). The browser extension (Firefox, Chrome,
Brave) installs from the browser's store. Proton's command-line `pass-cli` is its own component (`proton-pass-cli`).

## Proton VPN

Proton VPN is in Arch's own `extra` repository (`proton-vpn-gtk-app`, with `proton-vpn-daemon` for split tunnelling).
Proton's [Arch page](https://protonvpn.com/support/official-linux-vpn-arch) says the Arch package is community-maintained, so
nothing needs packaging here: it is the optional component `proton-vpn` (Settings > Apps > Optional software, or
`labyrinth-apps install proton-vpn`), and part of the `everything` and `full` presets.

- It stores your login in the system keyring. Labyrinth already uses gnome-keyring, which Proton lists as the supported one.
- Split tunnelling needs `systemd-resolved`, which is off here (it changes how DNS is set up), so that feature stays off until
  you enable it (`sudo systemctl enable --now systemd-resolved`).
- It connects through NetworkManager (WireGuard). Heimdall's connection log shows traffic going to the VPN server instead of
  the real destinations while it is on; per-app Block and Ask rules (Settings > Apps) still apply to each app inside the
  tunnel.

## Known limitations

- Whether a verification can go green depends on Proton Drive giving rclone a hash it can compare; without one, links show
  amber "size only".
