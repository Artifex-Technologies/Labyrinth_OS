# Labyrinth OS's contracts with the other repositories

What other projects rely on from this repository, one section each: what it is, who uses it, and where it is defined. A
change to any of these is a cross-repository change: update this file in the same commit, flag the commit `CONTRACT:`, and
tell the other side.

## The `[labyrinth]` package repository

- **What:** a signed pacman repository on the GitHub release named `packages`
  (`https://github.com/Artifex-Technologies/Labyrinth_OS/releases/download/packages`), listed last in `pacman.conf` with
  `SigLevel = Required`; every package and the database are signed with the Labyrinth key (`labyrinth-keyring`). A package of
  the same name in Arch's or CachyOS's repositories always wins. It replaces two base packages, on every system that
  uses it (LykanOS too): `coreutils` with `labyrinth-coreutils-rs` and `sudo` with `labyrinth-sudo-rs`, their packaged Rust
  versions ([RUST_BASE.md](RUST_BASE.md)); no others.
- **Who uses it:** every installed Labyrinth system and Agora's updates; LykanOS (its ISO and installs take Sarina, Heimdall,
  Limbo and the desktop from it); Limbo's analysis image (`yara-x`, fetched on the host).
- **Where:** `docs/PACKAGE_REPO.md`; `packages/publish-repo` (`labyrinth-publish-repo`); `packages/pkgbuilds/labyrinth-keyring`;
  `profile/pacman.conf`.

## The reading fonts (`ttf-atkinson-hyperlegible-next`, `-mono`, `ttf-lexend`, `otf-opendyslexic`, `-mono`)

- **What:** five font packages built in this repository and published in `[labyrinth]`, by these names, with their files where
  Yggdrasil's `packages/yggdrasil-conf/src/fonts.rs` looks for them (`/usr/share/fonts/TTF/...`, `/usr/share/fonts/OTF/...`).
  The sixth, `ttf-atkinson-hyperlegible`, is Arch's.
- **Who uses it:** Yggdrasil: `yggdrasil-theme` depends on `ttf-atkinson-hyperlegible` and `ttf-atkinson-hyperlegible-mono`
  (the default system font, its `58-yggdrasil-default-font.conf`), `yggdrasil-settings` on all six (Appearance > Fonts), so
  an update brings them to every installed system; LykanOS through the same packages.
- **Where:** `packages/pkgbuilds/<name>`; `docs/PACKAGE_REPO.md`, "the reading fonts".

## The recipes built from the sibling repositories

- **What:** `packages/pkgbuilds/<name>` builds each project from its own repository's `main` (never a working tree):
  `sarina-git`, `heimdall-git` (and `-multilink-git`, `-private-mic-git`, `-yara-check-git`), `limbo-git`, `kairos-git`,
  `argus-git`, `daedalus-cad-git`, `icarus-git`; the paths, binaries and run-time dependencies each recipe expects are that
  project's packaging contract (Sarina's is in its `docs/CONTRACTS.md`). The store's copies are in
  `profile/airootfs/usr/share/labyrinth/pkgbuilds`.
- **Who uses it:** Sarina, Heimdall, Limbo, Kairos, Argus_App, Daedalus_CAD and Icarus (their layouts must keep building);
  LykanOS (installs the results).
- **Where:** `packages/pkgbuilds/`; `docs/PACKAGE_REPO.md` "Publishing".

## Versions (`scripts/package-version.sh`)

- **What:** the helper every recipe sources for `_version` (the project's `VERSION` plus the build number in `pkgrel`);
  copies of it live in the other repositories' recipes and must stay the same.
- **Who uses it:** Yggdrasil (`scripts/package-version.sh`), Heimdall's and Limbo's `packaging/arch`, the store's recipes.
- **Where:** `scripts/package-version.sh`; `docs/VERSIONING.md`; `tests/test_package_version.py` keeps the copies equal.

## Integration files for the desktop

- **What:** `/usr/share/yggdrasil/integrations/labyrinth-*.conf` (app rules, branding, installer, packages, report, security):
  how Yggdrasil's panel, Settings, Agora and installer show and drive Labyrinth's parts, in the format Yggdrasil defines. The
  report file names where Settings > About > Report a problem sends a report (support@artifextech.sh, or a GitHub issue on
  this repository for someone with an account) and adds Labyrinth's self-check and package list to it.
- **Who uses it:** Yggdrasil (Settings, Agora, the installer, the panel).
- **Where:** `profile/airootfs/usr/share/yggdrasil/integrations/`; on a system, owned by `labyrinth-system-files` (since
  2026-11-26), so updates bring a changed file. The installer's file stays on the live medium only. It names `memtest86+-efi`
  in `boot_files_from_medium` (the package's .efi files copied from the medium's /boot into the installed system's, checked
  against its record): Yggdrasil `803a087` and later; an older one ignores the key, and an installed system then has no
  memory tester entry in GRUB until the package's next update.

## The base system's package list (`/usr/share/labyrinth/packages.base`)

- **What:** `profile/packages.base` as it is in the repository (one package name a line, `#` comment lines), installed by
  `labyrinth-system-files` as `/usr/share/labyrinth/packages.base`; `labyrinth-installer.conf` names it in `base_packages`.
  An optional part or component that is not chosen or is removed never takes one of these packages away (LAB-91).
- **Who uses it:** Yggdrasil's installer (`yggdrasil-install-system`'s optional parts, YGG-256); Labyrinth's own
  `labyrinth-apps remove`. An older installer ignores the key; a system whose `labyrinth-system-files` predates the list holds
  back only what another component keeps.
- **Where:** `profile/packages.base`; the recipe `packages/pkgbuilds/labyrinth-system-files`.

## Optional parts and component ids the desktop names

- **What:** `profile/airootfs/usr/share/labyrinth/installer-extras.json`, the installer's optional parts and the installed
  system's device list (Yggdrasil's installer and its device offers read it, through `labyrinth-installer.conf`'s `extras` and
  `labyrinth-packages.conf`'s `devices`), in the shape Yggdrasil's docs/INSTALLER.md defines. The `firmware-updates` entry
  uses a list of `chosen_if_machine` rules and `present` (a laptop, or a Thunderbolt controller): Yggdrasil `be69006` and
  later; an older one ticks it only by its fingerprint readers. The `accessibility` entry (the screen reader) uses
  `chosen_if_cmdline` with `accessibility=on`, the word the live medium's boot entry with speech puts on the kernel command
  line: Yggdrasil `19a37bc` and later; an older one never ticks it by itself. And the component and Agora entry ids that Yggdrasil's
  Settings names: `firmware-updates` (Software Update > Firmware opens Agora at it, and installs it through the device offers
  when this computer's offers list it), `kairos` and `frame-generation` (Games).
- **Who uses it:** Yggdrasil (the installer, `yggdrasil-device-offers`, Settings).
- **Where:** components.json, installer-extras.json and agora/catalog.json under `profile/airootfs/usr/share/labyrinth/`.
  Renaming one of those ids changes Yggdrasil's Settings in the same push.

## Every session's nice limit (`/etc/security/limits.d/20-labyrinth-nice.conf`)

- **What:** every sign-in gets RLIMIT_NICE 20, soft and hard (`* - nice 0`): an account's programs may go back down to nice
  0 after being lowered, never below. pam_limits sets it for the desktop's session (greetd's PAM service) and for the account's
  service manager (`user@.service`, PAM service `systemd-user`), so the desktop's apps have it whichever of the two starts
  them. A line for one user or group still wins (GameMode's `@gamemode` -10).
- **Who uses it:** Yggdrasil's Task Manager: turning Efficiency mode off puts a program back at its earlier priority (normal,
  nice 0, for most; a higher one than normal comes back to normal); where the limit is lower it says the priority stays low
  until the program restarts. Set priority > Normal after Low or Below normal works without a password too.
- **Where:** `profile/airootfs/etc/security/limits.d/20-labyrinth-nice.conf`, owned by `labyrinth-system-files`;
  `tests/test_system_files.py`; [YGGDRASIL.md](YGGDRASIL.md), "Process priority". Yggdrasil's side: its docs/CONTRACTS.md
  and `packages/taskmanager/README.md`.

## Sarina's voice unit and settings

- **What:** the user unit `labyrinth-voiced.service` starts `/usr/bin/sarina-voiced` (Sarina's voice service); the image's
  `/usr/local/bin` names (`labyrinth-ask-sarina`, `labyrinth-sarina-checkup`, `labyrinth-sarina-speak-voiced`) link to
  `/usr/bin/sarina-voice`; Settings > Assistant's switches are written to `~/.config/labyrinth/sarina.env`
  (`labyrinth-sarina-setting`).
- **Who uses it:** Sarina (her programs read the unit's environment and `sarina.env`), Yggdrasil's talk key.
- **Where:** `profile/airootfs/usr/lib/systemd/user/labyrinth-voiced.service`, `profile/airootfs/usr/local/bin/`,
  `packages/tools/src/sarina_setting.rs`; `docs/SARINA_VOICE.md`.

## Heimdall's configuration template

- **What:** the default `/etc/heimdall/config.json` Labyrinth installs, including the file-integrity list (`fim_paths`: the
  Sarina (`/usr/bin/sarina`, her ML and voice helper `/usr/lib/sarina/sarina-helpers`), Limbo and Heimdall binaries and
  units) and the agent session folder (`/var/lib/sarina/sessions`). `labyrinth-ecosystem-setup` writes it only where there is
  no `/etc/heimdall/config.json` yet, so an existing one keeps its own list: one written while Sarina still had a Go build
  names `/usr/lib/sarina/sarina`, which is gone; replace it there by hand (as root) with `/usr/lib/sarina/sarina-helpers`.
- **Who uses it:** Heimdall (reads it); Sarina (her session folder must match).
- **Where:** `packages/tools/src/text/heimdall-config.json`.

## The engineering agent's account (`labyrinth-agent`)

- **What:** `/usr/bin/labyrinth-agent`, the one program the agent's rules allow as root, with its fixed verbs
  (`pkg-install`, `pkg-add`, `service`, `logs`, `maintenance`, `limbo`, `rollback`, `firewall-status`, `deploy`), each logged
  for Heimdall. Since 2026-11-19 the `claude-agent` account itself may run only the recorder,
  `/usr/bin/labyrinth-agent-rec`, as root; its rules (the gate, the window's list) are written for `claude-agent-rules`, which
  nobody can become, and `claude-sudo CMD...` is `sudo -n -u claude-agent sudo -n /usr/bin/labyrinth-agent-rec -- CMD...`.
  The gate still sees the caller in `SUDO_USER`/`SUDO_UID` (the recorder passes sudo's environment on). Each session is
  recorded in `/var/log/labyrinth-agent` (journal tag `labyrinth-agent-rec`), and every program in it is in the kernel audit
  log under the agent's login uid (key `labyrinth-agent`).
- **Who uses it:** Claude Code sessions on a Labyrinth system (through `claude-sudo`); Heimdall (reads the log, attributes the
  actions).
- **Where:** `packages/tools/src/agent.rs`, `agent_rec.rs`, `agent_setup.rs`, `agent_window.rs`; `docs/AGENT_ACCOUNT.md`.
