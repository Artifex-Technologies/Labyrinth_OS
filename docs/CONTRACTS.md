# Labyrinth OS's contracts with the other repositories

What other projects rely on from this repository, one section each: what it is, who uses it, and where it is defined. A
change to any of these is a cross-repository change: update this file in the same commit, flag the commit `CONTRACT:`, and
tell the other side.

## The `[labyrinth]` package repository

- **What:** a signed pacman repository on the GitHub release named `packages`
  (`https://github.com/Artifex-Technologies/Labyrinth_OS/releases/download/packages`), listed last in `pacman.conf` with
  `SigLevel = Required`; every package and the database are signed with the Labyrinth key (`labyrinth-keyring`). A package of
  the same name in Arch's or CachyOS's repositories always wins. It holds replacements for two base packages, for LykanOS
  too: `coreutils` (`labyrinth-coreutils-rs`) and `sudo` (`labyrinth-sudo-rs`), their packaged Rust versions; no others.
  Because those names win, an update never makes the swap: an image's package list names a replacement (Labyrinth's names
  both), or a system takes it by an explicit `pacman -Syu` ([RUST_BASE.md](RUST_BASE.md)).
- **Who uses it:** every installed Labyrinth system and Agora's updates; LykanOS (its ISO and installs take Sarina, Heimdall,
  Limbo and the desktop from it); Limbo's analysis image (`yara-x`, fetched on the host).
- **Where:** `docs/PACKAGE_REPO.md`; `packages/publish-repo` (`labyrinth-publish-repo`); `packages/pkgbuilds/labyrinth-keyring`;
  `profile/pacman.conf`.

## The security bulletins (`security.json`)

- **What:** holes in our own packages that are fixed, as one list beside the package lists in the release `packages`:
  `security.json`, and `security.json.sig`, a detached signature by the Labyrinth key that is made anew at each publish. The
  list has the format of Arch's security tracker (`name`, `packages`, `status`, `severity`, `type`, `affected`, `fixed`,
  `issues`), with `published` (a day) added. `name` is the bulletin's (`LSB-2027-001`), `type` its sentence, `status` always
  `Fixed`, and `fixed` the first version with the fix as `pacman -Q` shows it. `[]` when there is no bulletin. A reader checks the signature first, and does
  not take a list whose signature is older than the one it has.
- **Who uses it:** Heimdall's package audit; Agora, for updates that close a hole.
- **Where:** `security/` (the pages, and how to write one), `packages/publish-repo/src/bulletins.rs`.

## The graphics drivers, named (`labyrinth-hardware-setup --named`)

- **What:** a line for each vendor's graphics chips with the driver they get here (`NVIDIA, driver nvidia-open`), and a line that
  begins with `NOTE: ` when a card has none. It only looks at `/sys`, needs no root, and prints nothing where no such chip is (most
  virtual machines).
- **Who uses it:** Yggdrasil's installer, on its Summary page (`graphics` in `labyrinth-installer.conf`).
- **Where:** `packages/tools/src/gpu.rs`, `hardware.rs`.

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
  `daedalus-cad-git`, `saga-git`, `icarus-git`, `boreas-git`; the paths, binaries and run-time dependencies each recipe expects are that
  project's packaging contract (Sarina's is in its `docs/CONTRACTS.md`). The store's copies are in
  `profile/airootfs/usr/share/labyrinth/pkgbuilds`.
- **Who uses it:** Sarina, Heimdall, Limbo, Kairos, Daedalus_CAD, Saga, Icarus and Boreas (their layouts must keep building);
  LykanOS (installs the results).
- **Where:** `packages/pkgbuilds/`; `docs/PACKAGE_REPO.md` "Publishing".

## Versions (`scripts/package-version.sh`)

- **What:** the helper every recipe sources for `_version` (the project's `VERSION` plus the build number in `pkgrel`);
  copies of it live in the other repositories' recipes and must stay the same.
- **Who uses it:** Yggdrasil (`scripts/package-version.sh`), Heimdall's and Limbo's `packaging/arch`, the store's recipes.
- **Where:** `scripts/package-version.sh`; `docs/VERSIONING.md`; `tests/test_package_version.py` keeps the copies equal.

## Integration files for the desktop

- **What:** `/usr/share/yggdrasil/integrations/labyrinth-*.conf` (app rules, branding, installer, packages, recovery, report,
  security, update):
  how Yggdrasil's panel, Settings, Agora and installer show and drive Labyrinth's parts, in the format Yggdrasil defines. The
  report file names where Settings > About > Report a problem sends a report (support@artifextech.sh, or a GitHub issue on
  this repository for someone with an account) and adds Labyrinth's self-check, its package list and Heimdall's `heimdalld report`
  (the network and security, with no address or name in it) to it.
- **Who uses it:** Yggdrasil (Settings, Agora, the installer, the panel).
- **Where:** `profile/airootfs/usr/share/yggdrasil/integrations/`; on a system, owned by `labyrinth-system-files`, so updates
  bring a changed file. The installer's file stays on the live medium only. It names `memtest86+-efi` in
  `boot_files_from_medium` (the package's .efi files copied from the medium's /boot into the installed system's, checked
  against its record), which needs Yggdrasil `803a087` or later. It says `boot_loader = systemd-boot`:
  the install starts the system through systemd-boot and unified kernel images, keeping Yggdrasil's contract "systemd-boot
  installs", so the medium carries a Yggdrasil whose installer knows the key; one that installs GRUB instead fails at
  `labyrinth-install-bootfinish`'s first check, which wants systemd-boot. It says `secure_boot = yes`, so the install sets
  Secure Boot up where the computer allows it ([INSTALLER.md](INSTALLER.md#secure-boot)). It says `on_root = /var /opt`
  (Yggdrasil's YGG-808): the installer gives neither a partition of its own, as the snapshots of / have to hold both. An older
  Yggdrasil does not know the key and offers the partitions as before. Where `/var` is apart, `labyrinth-rollback` refuses
  ([RESCUE.md](RESCUE.md#the-steps)); where only `/opt` is, it goes ahead, and `/opt` stays as it is today. One file is `labyrinth-tools`' own,
  `labyrinth-tools.conf` (`packages/tools/integrations`): a second file of kind `packages` with the one key `joined` (below),
  named to sort after `labyrinth-packages.conf`, from which Yggdrasil reads the other keys of that kind.

## The base system's package list (`/usr/share/labyrinth/packages.base`)

- **What:** `profile/packages.base` as it is in the repository (one package name a line, `#` comment lines), installed by
  `labyrinth-system-files` as `/usr/share/labyrinth/packages.base`; `labyrinth-installer.conf` names it in `base_packages`,
  `labyrinth-packages.conf` in `base`.
  An optional part or component that is not chosen or is removed never takes one of these packages away.
- **Who uses it:** Yggdrasil's installer (`yggdrasil-install-system`'s optional parts); Labyrinth's own
  `labyrinth-apps remove`; Yggdrasil's Agora, whose list of installed apps for another computer leaves these packages out.
- **Where:** `profile/packages.base`; the recipe `packages/pkgbuilds/labyrinth-system-files`.

## What joined the base system (`labyrinth-apps joined`)

- **What:** `labyrinth-apps joined` prints the packages that joined the base list since the tag `v1.0.0`, that this system
  lacks and that are fit to be installed here, all together: one name a line, exit code 0, no line when there are none.
  Installing them brings nothing that its owner removed on this system, and no part of the base that every install has had
  since 1.0.0 and this one lacks. pacman's log says what he removed: a package of the command's two lists, or another one that
  he had installed by its name and named in the removal; a library that only came and went along with something does not
  count. A package that would bring one, or that needs what pacman itself put in the place of one, is left out, and so is one
  that `IgnorePkg` or `IgnoreGroup` in `/etc/pacman.conf` names, that the repositories do not have or that an update must not
  bring by itself. For what is left out because of something else than its own removal, or than a reason in its line of the list,
  there is a line on standard error; that is for people, and the exit code stays 0. When it cannot tell (its lists or pacman's log cannot be read, pacman does not
  answer), it prints no name, says why on standard error and ends with exit code 2. It runs as any user, needs no network (it
  goes by the package lists of the last refresh) and changes nothing. `labyrinth-tools.conf` names it to Agora (`joined =
  /usr/bin/labyrinth-apps joined`).
- **Who uses it:** Yggdrasil's Agora, whose Updates page lists the packages and whose full update installs them last
  (Yggdrasil's `docs/CONTRACTS.md`, "Integration files"). An Agora from before the key ignores it.
- **Where:** `profile/joined.txt` and `profile/packages-1.0.0.txt` (on a system `/usr/share/labyrinth/joined` and
  `packages-1.0.0`), `packages/tools/src/apps/joined.rs` and `packages/tools/integrations/labyrinth-tools.conf`, all installed by
  `labyrinth-tools`; [PACKAGE_REPO.md](PACKAGE_REPO.md), "What joins the base system later".

## Undo the last update (`labyrinth-rollback last-update`)

- **What:** `labyrinth-recovery.conf` names it as `undo_update`. It goes back to the newest snapshot of snapper's kind `pre` whose
  description is an update of the whole system: `labyrinth-snapshot` writes pacman's command line there, cut to 72 characters, and it counts
  when that is `pacman -S` with `-u` in any spelling. yay writes its options in any order, one `--ignore NAME` for each package
  that is held back, so the cut can hide the `-u`: a cut `pacman -S` that has only options so far counts too, and is said to be
  uncertain. Only when there is none it takes the newest `pre` of any kind. It says which of the three it is, then the snapshot's
  date and description, and asks. When the last update has no snapshot, it says that first, with that update's date and the
  date of the snapshot it found: an earlier one undoes more than was asked for, and with one from after that update the update
  stays. With `--yes` it ends there with an error that names the command for that snapshot.
- **What it relies on:** whoever updates the system and then installs something that belongs to the same update keeps
  `labyrinth-snapshot` from taking snapshots for the second part (`SNAP_PAC_SKIP`), as Yggdrasil's Agora does (its
  `docs/CONTRACTS.md`).
- **Who uses it:** Yggdrasil's Safe Mode.
- **Where:** `packages/tools/src/rollback.rs` (`last_pre`, `missing`).

## A snapshot around each change (`labyrinth-snapshot`)

- **What:** two pacman hooks of labyrinth-tools. `05-labyrinth-snapshot.hook` has snapper take one of the kind `pre` before
  any package changes, described with pacman's command line, and `zz-snapshot-labyrinth.hook` one of the kind `post` that
  belongs to it, described with the names of the packages, once the start-up images are built and signed. Each description is
  one line of 72 characters at most, and the clean-up is snapper's by `number`. Only snapper's configuration `root` is taken;
  a system without one gets none. `SNAP_PAC_SKIP` with `y`, `yes`, `true` or `1` in pacman's environment: none for this change.
- **When none can be taken** the change goes on, for it can be what repairs snapper. The terminal says so, the note for the
  desktop does (below, "How it ended": `may_restart`, with `run0 labyrinth-snapshot now` as its `command`), and for an update of
  the whole system `/var/lib/labyrinth/update-without-snapshot.json` has its time, by which `labyrinth-rollback last-update`
  knows. The end of the next update that has its snapshot takes that file away. The note goes with the next change that has
  one, with `now`, which takes one of the system as it is, and with a restart. A pacman that ends before its first change
  (Ctrl+C, another hook, a power cut) leaves neither, and what was to be said before it still is: `labyrinth-package-hold`
  settles that when the pacman is over, or at the next start. What a pacman in a chroot does is never told on the running
  system's desktop. A snapshot whose number snapper has said is there, also when snapper ends with an error, as it does after a plugin of somebody's fails.
- **snap-pac**, which took these snapshots before, stays installed on a system that has it, switched off: a conflict would
  stop every update that runs without questions. The package's scriptlet links its two hooks to `/dev/null` in
  `/etc/pacman.d/hooks` (the last `HookDir` of pacman.conf, where that names others), once, and writes down in
  `/var/lib/labyrinth/snap-pac-switched-off` which links it made. They go when labyrinth-tools is removed. snap-pac can be
  removed (`run0 pacman -Rns snap-pac`), and what is left of the links does nothing. `/etc/snap-pac.ini` is not read: the
  update that switches it off says so when somebody has settings there. Whoever wants snap-pac instead takes the two links
  away, or installs it on a system that came without it; where its first hook runs, also from a file of one's own in
  `/etc/pacman.d/hooks`, `labyrinth-snapshot` takes none.
- **To have none at all:** links to `/dev/null` with the names of the two hooks above in `/etc/pacman.d/hooks`. Links that somebody
  made for snap-pac's two do not count for these; the update that brings them says so.
- **Before going back by hand** to a labyrinth-tools from before this program: `run0 labyrinth-snapshot leave`. That version knows
  nothing of the links, and there would be no snapshots.
- **Where:** `packages/tools/src/snapshot.rs`.

## Optional parts and component ids the desktop names

- **What:** `profile/airootfs/usr/share/labyrinth/installer-extras.json`, the installer's optional parts and the installed
  system's device list (Yggdrasil's installer and its device offers read it, through `labyrinth-installer.conf`'s `extras` and
  `labyrinth-packages.conf`'s `devices`), in the shape Yggdrasil's docs/INSTALLER.md defines. The `firmware-updates` entry
  uses a list of `chosen_if_machine` rules and `present` (a laptop, or a Thunderbolt controller; Yggdrasil `be69006` or
  later). The `accessibility` entry (the screen reader) uses `chosen_if_cmdline` with `accessibility=on`, the word the live
  medium's boot entry with speech puts on the kernel command line (Yggdrasil `19a37bc` or later). The `east-asian-fonts` entry uses `chosen_if_language`, language codes
  that tick it with the language or the keyboard chosen (YGG-678; an older Yggdrasil lists it and ticks nothing). The `fingerprint` entry
  `needs` `secure-boot` and `encryption` (YGG-724): an older Yggdrasil does not know the key and would offer the reader on every
  computer that has one, so `labyrinth-system-files` conflicts with
  `yggdrasil-agora` before 1.1.0-170 and `yggdrasil-installer` before 1.1.0-243. And the component and Agora
  entry ids that Yggdrasil's
  Settings names: `firmware-updates` (Software update > Firmware opens Agora at it, and installs it through the device offers
  when this computer's offers list it), `kairos` and `frame-generation` (Games), `east-asian-fonts` (Appearance > Fonts installs it with the component
  command, under the name and description it has here). `yggdrasil-shot --text` opens Agora at `text-recognition` while no
  tesseract is installed (YGG-61).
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

## polkit starts again after a crash (`polkit.service.d/10-labyrinth.conf`)

- **What:** `Restart=on-failure` for `polkit.service`, whose own unit has no `Restart=`. Without it polkit is away until somebody
  asks it something; the bus starts it then, but the desktop's password box signs up with the new polkit a moment too late, and
  a service that asks polkit itself (systemd, NetworkManager) refuses that first question without a box. With it the password
  box is back within half a second. A question that is open when polkit crashes is lost either way: its box closes, and the
  program that asked gets an error. A polkit that cannot start is tried five times and then again at the next question from ten
  seconds later on.
- **Who uses it:** every agent that signs up again when polkit's name has a new owner: Yggdrasil's password box
  (`yggdrasil-polkit`), and polkit's own for the terminal.
- **Where:** `profile/airootfs/usr/lib/systemd/system/polkit.service.d/10-labyrinth.conf`, owned by `labyrinth-system-files`;
  `tests/test_polkit_restart.py`. Tried in a container with polkit 128 and a headless session, crashed with SIGSEGV.

## Sarina's voice unit and settings

- **What:** the user unit `labyrinth-voiced.service` starts `/usr/bin/sarina-voiced` (Sarina's voice service); the image's
  `/usr/local/bin` names (`labyrinth-ask-sarina`, `labyrinth-sarina-checkup`, `labyrinth-sarina-speak-voiced`) link to
  `/usr/bin/sarina-voice`; the switches in Settings > Sarina are written to `~/.config/labyrinth/sarina.env`
  (`labyrinth-sarina-setting`).
- **Who uses it:** Sarina (Sarina's programs read the unit's environment and `sarina.env`), Yggdrasil's talk key.
- **Where:** `profile/airootfs/usr/lib/systemd/user/labyrinth-voiced.service`, `profile/airootfs/usr/local/bin/`,
  `packages/tools/src/sarina_setting.rs`; `docs/SARINA_VOICE.md`.

## The gaming check's output (`labyrinth-gaming check`)

- **What:** one line an item, `  [PASS] ...`, `  [WARN] ...` or `  [FAIL] ...`, under plain headings, and a last line that begins
  with `Result:` once every item was looked at; exit code 1 when an item failed. Without Steam one line is exactly
  `  [FAIL] steam missing` (the program is part of labyrinth-tools, so it is there on computers without games too). A warning about
  something that is only not set up has the word `optional` or `yet` in it. The program is read-only, and asks `nvidia-smi` and
  `vulkaninfo`, which can wake a graphics card that sleeps.
- **Who uses it:** Sarina (the check-up's weekly line in the day's note is made of the FAIL lines and of the WARN lines without these
  two words, and only when the `Result:` line is there and Steam is not missing; the gaming topic of Sarina's system status shows the
  output as it is).
- **Where:** `packages/tools/src/gaming.rs`, held by `packages/tools/tests/gaming.rs`; [PROTON_GAMES.md](PROTON_GAMES.md),
  "Setup and checking".

## Heimdall's configuration template

- **What:** the default `/etc/heimdall/config.json` Labyrinth installs, including the file-integrity list (`fim_paths`: the
  Sarina (`/usr/bin/sarina`, Sarina's ML and voice helper `/usr/lib/sarina/sarina-helpers`), Limbo and Heimdall binaries and
  units) and the agent session folder (`/var/lib/sarina/sessions`). `labyrinth-ecosystem-setup` writes it only where there is
  no `/etc/heimdall/config.json` yet, so an existing one keeps its own list.
- **Who uses it:** Heimdall (reads it); Sarina (Sarina's session folder must match).
- **Where:** `packages/tools/src/text/heimdall-config.json`.

## The engineering agent's account (`labyrinth-agent`)

- **What:** `/usr/bin/labyrinth-agent`, the one program the agent's rules allow as root, with its fixed verbs
  (`pkg-install`, `pkg-add`, `service`, `logs`, `maintenance`, `limbo`, `rollback`, `firewall-status`, `deploy`), each logged
  for Heimdall. The `claude-agent` account itself may run only the recorder,
  `/usr/bin/labyrinth-agent-rec`, as root; its rules (the gate, the window's list) are written for `claude-agent-rules`, which
  nobody can become, and `claude-sudo CMD...` is `sudo -n -u claude-agent sudo -n /usr/bin/labyrinth-agent-rec -- CMD...`.
  The gate still sees the caller in `SUDO_USER`/`SUDO_UID` (the recorder passes sudo's environment on). Each session is
  recorded in `/var/log/labyrinth-agent` (journal tag `labyrinth-agent-rec`), and every program in it is in the kernel audit
  log under the agent's login uid (key `labyrinth-agent`).
- **Who uses it:** Claude Code sessions on a Labyrinth system (through `claude-sudo`); Heimdall (reads the log, attributes the
  actions).
- **Where:** `packages/tools/src/agent.rs`, `agent_rec.rs`, `agent_setup.rs`, `agent_window.rs`; `docs/AGENT_ACCOUNT.md`.

## A restart wanted because the kernel was replaced (`/run/labyrinth-kernel-replaced`)

- **What:** the file exists while the running kernel is not installed any more and another one is there to start: from the
  end of the package transaction that updated, downgraded or removed it until the restart, which empties `/run`. Whether it
  exists is the whole question (no root, no package list, nothing to compare); its one line is the running kernel's version,
  as `uname -r` gives it. A pacman hook writes it after the start-up images are built and signed. It does not say that this
  went well: while `/run/labyrinth-update-problem.json` is there too, without `may_restart` (below, "How it ended"; it comes
  a moment later, before the hold goes), the new kernel may not start, and nobody should propose the restart. A later update
  can still be running while it is there (pacman holds `/var/lib/pacman/db.lck` as long), which it says nothing about. It
  goes when the running version is installed again before the restart. It is not written for any other update, in a chroot,
  on the live medium or in an older version started from the boot menu, whose changes go with the restart; after a
  transaction that was cut short, the next one with a kernel in it writes it. One case is missed: with Arch's
  kernel-modules-hook installed, a kernel that another package replaces in the same transaction still counts as installed.
  Until the restart the running kernel's modules stay usable: `/usr/lib/modules/<version>/labyrinth-kept` holds them, with
  modprobe's index in the version's folder. On a system that starts through systemd-boot the same is kept of a kernel that an
  image in `/boot/EFI/Linux` has, whether it runs or not, until another image is in that place. What is kept goes at the end of
  a transaction, or at the next start, once that kernel neither runs nor is in such an image. Such a folder has no `pkgbase` and
  no `vmlinuz`, so it is no installed kernel: whoever lists those goes by these two files, never by a folder's name, and of two
  versions of one package takes the one whose `vmlinuz` is in pacman's file lists (Arch's kernel-modules-hook, where it is
  installed, puts the old folder back whole).
- **Who uses it:** Yggdrasil's notice "Restart to finish the update" and the same in Agora, from the Yggdrasil that has
  them on. With an older one only the update's last line in the terminal says it.
- **Where:** `packages/tools/src/kernel_modules.rs` (`REPLACED`); on a system, from `labyrinth-tools`:
  `/usr/bin/labyrinth-kernel-modules`, `/usr/share/libalpm/hooks/15-labyrinth-kernel-modules-save.hook`,
  `15-labyrinth-kernel-modules-restore.hook`, `65-labyrinth-kernel-modules-index.hook` and
  `zzz-labyrinth-kernel-modules-sign.hook` (which writes the file), `labyrinth-kernel-modules.service` (in
  `multi-user.target.wants`) and `labyrinth-kernel-modules-restore.service` (in `sysinit.target.wants`: the modules given back
  first thing at a start with the old kernel, after an update that was cut short); `tests/test_kernel_modules.py`.

## The boot menu's older versions on systemd-boot (`labyrinth-boot-keeper`)

- **What:** on a system that starts through systemd-boot (`/etc/kernel/cmdline` exists; Yggdrasil's "systemd-boot installs"),
  `labyrinth-boot-keeper sync` gives each kernel of the two newest snapshots from before an update (snapper's kind `pre`; the
  fresh-install snapshot fills in while there are fewer) an entry `/boot/loader/entries/snapshot-N-<pkgbase>.conf` with four
  lines: `title`, `sort-key <id>-snapshot-older` (`<id>` is os-release's `ID`), `version N` and `uki /snapshots/N-<pkgbase>.efi`.
  For any kernel but `linux-cachyos` the version is `N~<the kernel's version>`: systemd-boot lists the entries of one
  `sort-key` by their versions, the highest first, so the newest snapshot comes first, and of its kernels `linux-cachyos`.
  (Earlier builds of 1.1.0 had the `sort-key` `<id>-snapshot-N`; the keeper writes such an entry over.) The system's own
  images do the same with `~<the kernel's version>` in their `.osrel` section (`IMAGE_VERSION`), whose `PRETTY_NAME` ends
  with such a kernel's name in brackets. A kernel whose start-up image lacks what a start needs (as the update's note has it, below) gets no entry. An entry's unified
  kernel image is `/boot/snapshots/N-<pkgbase>.efi`, built from the snapshot's own kernel, start-up image, os-release and
  command line, with `rootflags=subvol=@/.snapshots/N/snapshot`, `ro` in place of `rw`, `systemd.volatile=overlay`,
  `noresume` and `systemd.swap=no` (no swap on a disk, which would erase a hibernated system's image; zram stays), and without
  the `resume` words. At its end `labyrinth.taken=YYYY-MM-DDThh:mm:ssZ` says when the snapshot was taken (snapper's date; no word when
  that is no date), for Yggdrasil to say in such a session: `taken` in `labyrinth-recovery.conf` names the word. An image that
  lacks only this word, from an earlier keeper, is made anew once, one after the other, and stays as it is where that cannot be done. When `/boot` has less room than the next update or a rollback needs, the older one of the two snapshots
  leaves the menu, but not while packages change or a game runs, and never the newer one. Entries whose `sort-key`
  starts with `<id>-snapshot-` are the keeper's own: it removes those it no longer wants, and those whose image is not the
  one their snapshot gives now (it then builds them again), with the files their `uki` lines name. An image that only has an
  earlier stub or an earlier check of the disk in it, and is otherwise as it was signed, keeps its entry until the new image has
  taken its place under the same name; where `/boot` has no room for both, it goes first, and before the newer snapshot's as many
  of the older one's as it takes (also while packages change or a game runs: it is away only while its new image is made; if the
  computer is turned off just then, it comes back once the next update's room is there as well), and
  where no new one can be made, it goes too, and comes back once one can be made and the next update's room is there. No other
  one leaves the menu for an image that can't be made and signed: that is tried first. The next update's room has to be left beside the older one's new images, not beside
  the newer one's, which take the place of its old ones. While the stub or that check is missing on the root, as for a moment in
  an update, or the Secure Boot keys can't be used (`/var/lib/sbctl` isn't mounted, or Secure Boot is on and there are no keys),
  such an entry stays as it is until the next run, and the journal says why; so it does when its new image can't be made or
  signed while packages change. While Secure Boot is on and the firmware has the present keys, an entry whose image the firmware
  refuses (it has no signature, or one of keys that aren't in the firmware's list) goes before a new one is made, and comes back
  with that one. The keeper also removes any file
  in `/boot/snapshots/` that no entry names by a `linux`, `initrd`, `efi`, `devicetree`, `devicetree-overlay`, `uki` or `extra`
  line (read as systemd-boot reads them, names compared without case); it makes no folder there and looks into none. A folder
  `/boot/rollback/<subvolume>/`, which earlier versions of the rollback made, goes once that subvolume is gone.
  A new file is made in the same folder under a hidden name,
  `.<file>.<8 hex digits>`, while files without content, `FILL<4 digits>.TMP`, may stand there for a moment, and nothing is
  changed on a `/boot` that `fsck.fat -n` finds damaged
  ([HARDENING.md](HARDENING.md#a-power-cut-while-boot-is-written-to)). A session
  started from such an entry has `systemd.volatile` on its kernel command line, and so has one from GRUB's snapshot menu that
  `labyrinth-grub-snapshots` has gone through (below); there `/boot`, `/efi` and `/boot/efi` are mounted
  read-only and the keeper changes nothing. While the system is hibernated its entries have names that end with
  `.conf.hibernated`, which systemd-boot does not show (`labyrinth-boot-keeper hide` and `show`,
  `labyrinth-boot-menu-hide.service`). Their images stay, and `sync` leaves `/boot` alone until they are back; when the system
  is not taken up again, the next normal start brings them back (`check`). Those that an earlier install of the same system left
  on a `/boot` that was kept go with that install's other entries at the first `sync`; another system's stay, with their images.
  On a system that starts through GRUB only `mounted`, `hold` (both below) and `look` do anything, and `guard` and the generator
  in an older version. At every start systemd asks `look`
  before its file check of the
  FAT partitions that fstab mounts at `/boot`, `/efi` and `/boot/efi`, and leaves the check out when it would not come to its end
  ([RESCUE.md](RESCUE.md)).
- **Who uses it:** Yggdrasil's installer, which on an EFI partition kept as it is removes an earlier install's snapshot entries
  by their `sort-key` and the files their `uki` lines name. The rescue on the USB stick, of whatever version, runs the installed
  system's own `labyrinth-boot-keeper sync`.
- **Where:** `packages/tools/src/boot_keeper.rs`, `packages/tools/src/boot.rs`; on a system, from `labyrinth-tools`:
  `/usr/bin/labyrinth-boot-keeper`, `labyrinth-boot-keeper.service` (`sync`) started by
  `/usr/lib/snapper/plugins/50-labyrinth-boot-keeper` (a link to the program: snapper runs it after every snapshot it makes,
  changes or deletes, and under that name it only makes the mark `/run/labyrinth-boot-keeper.changed` and starts the service,
  without waiting, and exits 0) and by `/usr/lib/systemd/system/labyrinth-boot-keeper.path` (`PathChanged=/.snapshots` and
  `PathExists=` that mark, which `check` makes at each start too and the service takes away before each run; in
  `paths.target.wants`),
  `labyrinth-boot-guard.service` (`guard`, in `sysinit.target.wants`, only with `systemd.volatile=overlay`),
  `/usr/lib/systemd/system-generators/labyrinth-boot-generator` and
  `/usr/share/libalpm/hooks/00-labyrinth-rollback-hold.hook` (`hold`, before every package transaction) and
  `00-labyrinth-boot-mounted.hook` (`mounted`, before one with a kernel or with files for `/boot`: it ends with exit code 75,
  and
  pacman with nothing changed, while `/etc/fstab` names `/boot`, or cannot be read, and nothing is mounted there); their sources in
  `packages/tools/units/system/` and `packages/tools/hooks/`. `tests/test_boot_keeper.py`. Yggdrasil's side: its
  docs/CONTRACTS.md, "systemd-boot installs".

## The older versions in GRUB's menu (`labyrinth-grub-snapshots`)

- **What:** on a system that starts through GRUB, an entry of grub-btrfs' menu (`/boot/grub/grub-btrfs.cfg`) for a snapshot of the
  running system has the line of an older version on systemd-boot (`ro systemd.volatile=overlay noresume systemd.swap=no`, without
  the words for a resume, and `labyrinth.taken=` at the end) when the snapshot is read-only and can start with it. So `systemd.volatile=overlay` on the kernel's command
  line tells an older version with either boot loader. Any other entry is as grub-btrfs wrote it: its session has no such word, and
  its root is read-only unless the snapshot can be written to ([RESCUE.md](RESCUE.md#older-versions-on-grub)).
  - `labyrinth-grub-snapshots FILE` changes the menu FILE and ends as `grub-script-check FILE` does. What keeps it from changing
    something is in the journal and no error. A second run changes nothing.
  - `/etc/grub.d/42_labyrinth-snapshots` runs `labyrinth-grub-snapshots --menu` after grub-btrfs' own script, and always ends with 0.
  - A snapshot is asked for its own `/usr/lib/systemd/system/labyrinth-boot-guard.service`: without that file, or with the line
    `ConditionPathExists=/etc/kernel/cmdline` in it, the snapshot has no guard on GRUB, and its entry stays as it is. So that line
    must not come back into the unit. The same when the unit is masked, replaced or changed in the snapshot's `/etc/systemd/system`,
    or when `/usr/bin/labyrinth-boot-keeper` is not there.
  - Over each `linux` line that it has changed stands a comment, `# labyrinth-grub-snapshots:`, with the kernel's version and for each
    start-up image in the snapshot its number, size and times (no comment where the images are on a `/boot` of its own: those are read
    each time). The next run takes an entry of the old menu only when all of that is the same. Nobody else reads it.
- **Who uses it:** grub-btrfs, which runs the program that `GRUB_BTRFS_SCRIPT_CHECK` names (its name in `/usr/bin`) over its new menu
  before that takes the old one's place; `grub-mkconfig`; and the scriptlet of `labyrinth-tools`, which restarts
  `grub-btrfsd.service` and has grub-btrfs write the menu once more.
- **Where:** `packages/tools/src/grub_snapshots.rs`; on a system, from `labyrinth-tools`: `/usr/bin/labyrinth-grub-snapshots`, the script
  `/etc/grub.d/42_labyrinth-snapshots` and `/usr/lib/systemd/system/grub-btrfsd.service.d/10-labyrinth.conf`. The tests are in that file
  and in `tests/test_boot_keeper.py`.

## One restore point at the next start (`labyrinth-start-once`)

- **What:** `pkexec /usr/bin/labyrinth-start-once list`, which answers with one line of JSON: `points`, snapper's numbers of the
  restore points that can be started once, the newest first (those with an older version in the boot menu whose image is there);
  `why`, null or a sentence for the person that says why none can be started now (the system is hibernated, an update or a rollback
  waits for its restart, or packages are being changed), and null too when there are no points, as in an older version; `chosen`, the number that is set for
  the next start, or null; and `password`, true when the older version may ask for the disk's password where the system itself
  does not (the TPM opens the disk, by a PCR that has the started image: 4 or 8 to 13; or that cannot be read). `labyrinth-start-once set N` sets the choice
  and `labyrinth-start-once cancel` takes it back; both print nothing and end with 0, or with 1 and a sentence on standard error.
  None of them restarts anything. The choice holds for the next start, also after a shutdown, and for that one only: it is
  systemd-boot's `LoaderEntryOneShot`, which systemd-boot deletes before it starts the entry. With the entry gone by then the
  system itself starts. A package change before the restart can do that: it makes a new snapshot, and the older of the two in the menu
  leaves it. On systemd-boot `chosen` is null from the moment that the entry is gone (that of the chosen kernel: another kernel's of the
  same snapshot does not count) or the snapshot is, so whoever restarts for a choice asks for `list` once more right before.
  `labyrinth-boot-keeper sync`, also as a part of `check` and `new-keys`, takes the choice out of the firmware after it has changed the
  menu, and that of a deleted snapshot also when it cannot change `/boot`. It brings back what was set before, unless that is an older
  version that has left the menu too, and says so in the journal. It leaves the choice alone while the system hibernates, while a rollback
  waits for its restart, and while the snapshot still belongs in the menu and only its entry could not be made (as in the middle of an
  update of labyrinth-tools itself; too little room on `/boot` doesn't count): `chosen` is null until a later run has made the entry, and
  the same number again then. So null right after a package change can be for the moment only: whoever would give up a restart because of it
  asks again once `labyrinth-boot-keeper.service` is no longer active, or after a few seconds, and runs `cancel` only when it is null still.
  `cancel` leaves a choice alone that another program set since, and brings back what was set before.
  polkit lets the session in front run `list` and `cancel` without a question, and one behind it `cancel`; `set` asks for an administrator.
  Each of the three words is a polkit action of its own, and every new one has to be: pkexec takes the first action that fits the program,
  in no order, and an action that names no word fits them all.
- **Two at once** come one after the other: `set`, `cancel`, the end of a rollback on systemd-boot and the look after a change of the menu
  lock `/run/labyrinth-start-once.lock` (flock; only root can open it). Who locks `/boot` too does that first. `list` does not wait, and in
  the middle of a change it can say that nothing is chosen. `list` and `set` look for a hibernated system in a mount namespace of their own.
  Where that is refused, as in a container, they end with 1. `cancel` and `--grub` need none. But for `--grub`, no key in the terminal and
  no timer that was set before the start ends or stops the program.
- **A rollback or its undo** (`labyrinth-rollback`, also from the USB stick) takes a choice back when it has come to its end, and says so in
  one line; one that fails leaves it. On systemd-boot it goes by the firmware: when `LoaderEntryOneShot` names an entry
  `snapshot-N-<pkgbase>.conf`, whoever set it, that goes, and what `set` found there before comes back. Any other value stays. On GRUB it
  removes `/boot/grub/labyrinth-start-once.cfg` from the system that starts next and from the one that is set aside.
- **On GRUB** `points` are the snapshots whose entry has the layer (above) and whose kernel is in the snapshot itself: by that GRUB sees
  whether the snapshot is still there. With a `/boot` of its own no snapshot has one. `points` are all of them then, and `why` says that
  none can be started once. The number is in `/EFI/Labyrinth/start-once-<the root's UUID>.env` on the EFI partition, as
  `labyrinth_once` in a file of GRUB's own form. The block that `/etc/grub.d/43_labyrinth-start-once`
  puts into `grub.cfg` reads it, clears it, and reads it again; only when it is cleared, and the number is the one in
  `/boot/grub/labyrinth-start-once.cfg`, does that file's entry start. Whoever can write to the EFI partition can choose no more than
  that one restore point. A computer that is switched off right while GRUB clears the number can start the older version once more.
  The entry is the one of grub-btrfs' menu when the choice was made. While grub-btrfs writes that menu anew, the old one counts, which it
  has put aside as `grub-btrfs.cfg.bkp`. A `grub.cfg` without the block gets it with the first choice, at its
  end, and nothing else in it changes; the new file is checked by `grub-script-check` and takes the old one's place whole. That is done only
  to a plain file that `grub-mkconfig` wrote and that has nothing of the block yet. For any other, `why` names the file and what is wrong,
  and it stays as it is; `run0 grub-mkconfig -o /boot/grub/grub.cfg` writes a new one with the block. With a signature beside it
  (`grub.cfg.sig`) `why` says so, whether the block is there or not: a GRUB that checks signatures would not open the entry's own file.
  There are no points when that script is switched off or there is no EFI partition. `chosen` is what GRUB will start, also when that is
  not in the menu any more.
  When grub-btrfs has written its menu anew, `labyrinth-grub-snapshots` takes a choice back whose snapshot was deleted, and one that waits
  while the script is switched off. Where the file on the EFI partition, or the entry's own, is missing, the block does nothing: that is also so
  after `labyrinth-tools` was removed.
- **Who uses it:** Yggdrasil's Settings (Restore points) and its `yggdrasil-logout`, by the key `start_once` of
  `labyrinth-recovery.conf`. An older Yggdrasil ignores the key; without the program Settings offers nothing.
- **Where:** `packages/tools/src/boot_keeper/once.rs` and `once/grub.rs`, `packages/tools/polkit/org.labyrinth.start-once.policy`, its help
  `packages/tools/src/doc/labyrinth-start-once.txt`. On systemd-boot, what was chosen is in `/run/labyrinth-start-once.json`.
  `packages/tools/tests/start_once.rs`, `tests/test_start_once.py`.

## The images a system starts with on systemd-boot (`labyrinth-boot-keeper`)

- **What:** on a system that starts through systemd-boot each installed kernel has three files. Two are on the root, in
  `/var/lib/labyrinth/boot`, a folder only root reads: the kernel's copy `vmlinuz-<pkgbase>`, which mkinitcpio reads the
  version from, and the start-up image `initramfs-<pkgbase>.img`, which mkinitcpio makes. The third is the unified kernel image
  `/boot/EFI/Linux/<id>-<pkgbase>.efi` (`<id>` is os-release's `ID`), which the computer starts with. The keeper makes it of the
  start-up image, the kernel in its package, os-release and the merged command line, with labyrinth-boot-stub's stub, and signs
  it when the system has sbctl's keys. It is in its place when `mkinitcpio -p` ends, and until then the old one is
  ([HARDENING.md](HARDENING.md#a-power-cut-while-boot-is-written-to)).
  - **The preset.** `labyrinth-boot-keeper preset` writes `/etc/mkinitcpio.d/<pkgbase>.preset` for each kernel that has none:
    `ALL_kver="/var/lib/labyrinth/boot/vmlinuz-<pkgbase>"`, `PRESETS=('default')` and
    `default_image="/var/lib/labyrinth/boot/initramfs-<pkgbase>.img"`. When mkinitcpio's remove hook has saved a kernel's preset
    as `<pkgbase>.preset.pacsave` (its version changed, or it was removed and is installed again), that comes back in its place
    first, and no `.pacsave` is left. A preset that an earlier version wrote, letter for letter, is written anew; one that
    somebody has changed stays as it is. mkinitcpio's options for a unified image (`--cmdline`, `--splash`, `--osrelease` and the
    like) do nothing in a preset without a `default_uki`: the keeper names them in one warning, and mkinitcpio ends well.
  - **mkinitcpio runs the keeper** after each image that it has made, through `/etc/initcpio/post/sbctl`, a script of two lines
    that `preset` writes too. It has the name of sbctl's own program in `/usr/lib/initcpio/post`, which mkinitcpio does not run
    then: that one would sign what lies on `/boot`. When the image cannot be made (no room, no signing key while Secure Boot is
    on, a start-up image that lacks what a start needs, a rollback that waits for the restart), the old one stays, the reason
    is on standard error, and mkinitcpio ends with an error. Another program in `/etc/initcpio/post` or
    `/usr/lib/initcpio/post` gets the kernel and the start-up image of such a preset, and no unified image, as mkinitcpio made
    none.
  - **What a preset names counts**, and not where a file usually is: the kernel's copy is where `default_kver`, else `ALL_kver`
    has it, and the unified image where `default_uki` has it. The keeper makes the one of a preset with the `default_image`
    above and without a `default_uki`, also when somebody has changed something else in it. An image that mkinitcpio makes by a
    `default_uki` of somebody's own is not signed by anything here: while Secure Boot is on, or the firmware has the system's
    keys, mkinitcpio ends with an error then, and that says how to sign it by hand. Only when mkinitcpio runs
    somebody else's program after this one (in `/etc/initcpio/post` or `/usr/lib/initcpio/post`) is that a warning, and it goes
    on: that program may be the one that signs the image, and mkinitcpio runs none after an error. Nor is the kernel signed
    that a menu entry of somebody's own starts: `sbctl sign PATH` after each update does it. (Without `-s`, since sbctl's
    list may name files on the root only. A kernel that somebody has saved there all the same is signed by sbctl's own
    pacman hook at a kernel update, and nothing is said of it here. A unified image in that list is still named, since many
    other updates make it anew and that hook does not run then.) Presets with a `default_uki` are also what earlier versions
    wrote, what `preset` writes where somebody has another program at `/etc/initcpio/post/sbctl`, and what
    `labyrinth-boot-keeper leave` writes before `labyrinth-tools` is removed.
  - **At each start** `labyrinth-boot-keeper check` compares each of these images with what was put there last, and makes it again
    when it is another one, is gone, is not made of the present start-up image, is not signed with the present keys, or knows
    another disk than the one that the system is on. It does not
    run mkinitcpio: when the start-up image itself is missing or not whole, the image on `/boot` stays as it is. What was put
    there is in `/var/lib/labyrinth/boot/images.list`, for each image its SHA-256, the size and date of its start-up image,
    and its path. The memory tester has a line as well once it is signed, with the SHA-256 of the certificate in the second
    place. Only the keeper and the rollback write that file, and a snapshot has its own inside. An image that is made
    by hand, or with another program, is replaced at the next start: words for the command line go into a drop-in (below), and
    `mkinitcpio -P` puts them into the images.
  - **A kernel that is removed** loses its image after that transaction, once the image of another one is as it should be, or at
    a later start when that transaction was cut short.
  - Files with a hidden name, `.<file>.<8 hex digits>`, in `/boot/EFI/Linux` are what a run that was cut short has left, and the
    next run takes them away.

  In an older version from the boot menu none of this changes anything, and on a system that starts through GRUB nothing is
  written at all.
- **Who uses it:** Yggdrasil's installer, which checks the presets before the first build and the images after it, and lets
  nothing else write to `/boot` meanwhile. The look at an update's end and at each start, the rollback, the rescue and the
  self-check go by what the presets name. The rescue on the USB stick, of whatever version, runs the installed system's own
  `labyrinth-boot-keeper preset`, and then its `mkinitcpio -P`.
- **Where:** `packages/tools/src/boot_keeper.rs`, `packages/tools/src/boot_keeper/images.rs`, `packages/tools/src/boot.rs`,
  `packages/tools/src/boot/placed.rs`; on a system, from `labyrinth-tools`: `/usr/bin/labyrinth-boot-keeper`,
  `labyrinth-boot-check.service` (`check`, in `multi-user.target.wants`, before `labyrinth-update-look.service`, which goes by
  what the check has left in `/run/labyrinth-boot-checked` and takes that away),
  `/usr/share/libalpm/hooks/80-labyrinth-uki-preset.hook` (`preset`, before mkinitcpio's own hook, and the package's scriptlet
  runs it too) and `/usr/share/libalpm/hooks/95-labyrinth-boot-removed.hook` (`removed`, after it). `tests/test_boot_keeper.py`,
  `tests/test_install_cleanup.sh`. Yggdrasil's side: its docs/CONTRACTS.md, "systemd-boot installs".

## The Secure Boot keys (`/var/lib/sbctl`) and what is signed with them

- **What:** on a system that starts through systemd-boot, from btrfs, sbctl's folder is a subvolume inside the system's own, so no
  snapshot has the keys ([HARDENING.md](HARDENING.md#the-secure-boot-keys)). `labyrinth-install-cleanup` makes it in the new
  system, before Yggdrasil's installer runs `sbctl create-keys`, and `labyrinth-boot-keeper check` makes one of a plain folder
  at the next start. `btrfs subvolume delete` refuses a system that still has one in it: whoever deletes a system deletes that
  one first. `labyrinth-rollback` gives the system that starts next a copy, and the first start after that takes it out of the
  one that was set aside. The names of those are `@broken-*` and `@rolled-back-*`: under another one nothing looks for keys.
  - **The installer's copy of the certificate**, `/var/lib/yggdrasil-install/secure-boot.pem`, is called `secure-boot.pem.no-keys`
    while the system has no keys, so Yggdrasil's Settings finds Secure Boot not set up then. It gets its name back when the keys
    that belong to it are there again.
  - **New keys** (`labyrinth-boot-keeper new-keys`, `src/boot_keeper/new_keys.rs`) go to the firmware by Yggdrasil's unit for an
    install's first start, `yggdrasil-secure-boot-enroll.service`, which `new-keys` enables, and its marker
    `/var/lib/yggdrasil-install/secure-boot-pending` (mode 0600), which it writes last: the two lines `loader=systemd-boot` and
    `esp=/boot` (or `esp=/efi`), as Yggdrasil's `secure_boot::marker_text` has them. An empty marker means GRUB there. That
    program takes the marker away before it tries, once, and enrolls nothing when a file is not signed. `new-keys` looks at the
    same files before: systemd-boot on the EFI partition, its fallback copy there and its signed copy on the root, each `.efi`
    under `/boot/EFI/Linux` and `/boot/snapshots`, the memory tester, and what sbctl's list has. The installer's copy of the
    certificate becomes the new one. Until the firmware has the new keys the old ones are in `/var/lib/sbctl/old`, or
    the certificate of the new ones, `first.pem`, where the system had none before. The
    self-check warns when the firmware is in its setup mode, the system has keys and there is no marker, or one from before this
    start whose unit has no job any more, and when that folder is there and the firmware has other keys. At a start with the
    marker `check` brings `/boot/snapshots` up to date itself, and `labyrinth-boot-generator` orders
    `labyrinth-boot-keeper.service` after Yggdrasil's unit: no image is half written while that looks at them.
  - **systemd-boot's program** is signed from `/usr/lib/systemd/boot/efi/systemd-bootx64.efi` to the file beside it with
    `.signed` at its end, by sbctl's hook or by the keeper, whichever finds it unsigned. `systemd-boot-update.service` runs
    only when `labyrinth-boot-keeper loader` ends with 0: the file that bootctl would copy is whole, and signed with the
    system's own keys where it has some. Otherwise systemd skips it, and the journal says why.
  - **The memory tester**, `/boot/memtest86+/memtest86x64.efi`, is signed from a copy on the root, `labyrinth-boot-keeper programs`
    after its package has changed and `check` at each start.
  - **sbctl's list** (`/var/lib/sbctl/files.json`) may name files on the root only, since sbctl's pacman hook signs all that
    it names, at every update of a kernel. The self-check warns of an entry with a file under `/boot` or `/efi`. Nothing takes
    one out by itself.
  - **What tells an encrypted system's own disk from others** ([HARDENING.md](HARDENING.md#the-computers-own-disk)): one block
    of 4096 bytes at 512 KiB of the opened disk (`src/own_disk.rs`: a mark, 32 random bytes, their SHA-256, zeros), which the
    first program that signs an image writes when it sees a btrfs on the disk, and nothing replaces. Every signed image of a
    system on an encrypted disk ends its start-up image with a cpio archive of its own: `/usr/lib/labyrinth/own-disk` as
    `/usr/lib/labyrinth-own-disk/check`, the block's SHA-256, `labyrinth-own-disk.service`, and the drop-ins with which
    `sysroot.mount` and `systemd-hibernate-resume.service` require it. That program is linked without any library. For an
    encrypted `/` that is not on btrfs, a `root=` that does not name the opened disk, or a line with neither `noresume` nor
    `resume=` on the same disk, no image is signed. A refused start leaves the variable
    `LabyrinthOtherDisk-7d0c4c0e-2f0b-4a53-9f7e-5b1c1d6f8a27` in the firmware, which the next good one reads and removes.
- **Who uses it:** Yggdrasil's installer, which makes the keys, its enrollment at the first start, and its Settings.
- **Where:** `packages/tools/src/sbctl/keys.rs`, `packages/tools/src/boot_keeper/new_keys.rs`, `packages/tools/src/boot_keeper/programs.rs`; on a system, from `labyrinth-tools`:
  `/usr/lib/systemd/system/systemd-boot-update.service.d/10-labyrinth.conf`,
  `/usr/share/libalpm/hooks/96-labyrinth-boot-programs.hook` (before sbctl's `zz-sbctl.hook`). `tests/test_boot_keeper.py`.

## The hold while packages change (`labyrinth-package-hold`)

- **What:** from before pacman changes the first package until its process has ended (also killed), logind refuses a restart, a
  shutdown and sleep. For another program that uses pacman's library and goes on running, until it has let go of pacman's
  lock. The hold is a logind inhibitor of root's, however pacman was started, as `ListInhibitors` gives it: what
  `shutdown:sleep:handle-lid-switch`, mode `block`, who `Software update`, why
  `Apps are being installed, updated, or removed. If you shut down now, your computer might not start again.` logind
  answers `Reboot`, `PowerOff`, `Suspend` and `Hibernate` with `org.freedesktop.login1.BlockedByInhibitorLock`, for root too;
  the skip-inhibitors flag of the `...WithFlags` calls passes it: for `systemctl reboot -i` with an administrator's password
  (as the user: root is refused where no program can ask for one, as on a text console), and for UPower without one when the
  battery is empty (its own polkit rule). The service of a UPS that calls `shutdown` is refused like anybody; one that has
  to switch off in time calls `systemctl start poweroff.target --job-mode=replace-irreversibly`, which does not ask logind.
  A restart that was planned before (`shutdown -r 23:00`) is cancelled when the hold begins, since logind would not ask the
  hold when its time comes; logind plans no new one meanwhile. A restart or shutdown that is already under way when pacman
  begins cannot be held: there the hook stops pacman before it changes anything. When the `systemd-inhibit` of a hold ends
  early (killed), the hold is taken again within a second or two; when the program that keeps it, `labyrinth-package-hold
  wait`, is killed itself, pacman goes on without one. Without logind pacman goes on without one and says so. When
  logind hangs, pacman goes on after about 20 seconds and says so too. The hold is there as soon as logind answers, so a
  restart asked for after that is refused as always, and how the update ended is looked at in any case. Ctrl+Alt+Del on a
  text screen asks logind too (`ctrl-alt-del.target` of `labyrinth-system-files`; systemd's own restarts at once), except
  seven times within two seconds, which systemd takes for an emergency.
  logind does not hold a sign-out. It ends a pacman started in the session, and in the middle of an update of the graphics
  libraries the login screen cannot start (when the hold ends it is started again if systemd gave it up): a desktop looks for
  the hold before it signs out, also when a restart comes after that.
  Meanwhile `/run/labyrinth-update/state.json` says how far pacman is: a JSON object with `packages` (how many this
  transaction changes) and `done` (how many of them it has; missing when that is not known), both whole numbers, and with the
  other keys of a bar item's file (Yggdrasil's docs/INTEGRATIONS.md, `bar-item`). Only logind says whether there is a hold: the
  file may be missing for a moment between two transactions, and it is there without a hold, without `packages`, while the
  first sign-in's update downloads.
- **How it ended:** `/run/labyrinth-update-problem.json` is there, before the hold goes and again some seconds after each
  start (`labyrinth-update-look.service`; a desktop that looks at it once may be too early), when this computer may not start
  again, when pacman was cut short, when the update could not make a start-up file that this computer does not start with
  by itself, when the EFI partition beside `/boot` is not mounted, or when no snapshot could be taken from before the last
  change. In the last three cases, and only then, it has the key
  `may_restart` with the value `true`: this computer starts all the same. It says nothing about what is left to repair.
  Nothing is held back for such a note, and a desktop only tells about
  it. In the others a desktop shows it, and asks before it restarts, shuts down,
  hibernates or signs out; what sleeps by itself (idle, a closed lid) only suspends, since a hibernated computer has to
  start again too. A reader that does not know the key, that finds another value in it or that cannot read the file takes
  every note for one of those. A JSON object, always with these four: `title` and `text` are the words for the person, to be
  shown as they are and not to be read by a program, `command` is what repairs it in a terminal (`run0
  labyrinth-package-hold repair`, or `run0 labyrinth-snapshot now` when only the snapshot is missing), and `packages`, a list that can be empty, is for that command: the packages of
  transactions that were cut short. The hooks for them have not run, or they have not come at all, and another update runs
  the hooks for its own packages only, so each stays named until a later transaction has had it. An ordinary update is not
  the repair, and its snapshot would be one of the unfinished system: no program starts one by itself beside a note without
  `may_restart`, or installs anything (the first sign-in shows the note in its place, and a driver for another graphics card
  waits), and one that offers an update beside it says so. A service that does it at a start comes after the look
  (`After=labyrinth-update-look.service`). The file is replaced whole, and anybody may read it. It stays while the repair or
  another update runs, which the hold shows, and is judged anew when that ends. It goes, and what a desktop shows of it goes
  with it, when all is well and nothing is named any more (the repair, a later transaction or the look at a start found it
  so), and with a rollback that ended well: the restart is right then, and none is written until it comes (an undo brings it
  back). A restart empties `/run` and repairs nothing. So what is still to be installed again is in
  `/var/lib/labyrinth/update.json` as well, which only labyrinth-tools' programs read, and each start looks once more. The
  calm note (`may_restart`) comes some seconds after a start as well, in three cases: the EFI partition at `/efi` or
  `/boot/efi` is not
  mounted (at each start for as long as it is so, and after each transaction); this computer still starts with the old
  kernel's image, since the new one could not get to its place (below; at each start for as long as it is so), or an update
  was cut short before its first change, and a start-up file of one of its kernels is missing (once). What else is only spare
  is not said again at a start. A snapshot has that file inside, so after a rollback to one from between the cut update and
  its repair the note comes too. Inside the system from the USB stick only
  `labyrinth-package-hold repair` takes a name off it, and pacman alone does not. The note is there when
  - `/etc/fstab` cannot be read (never a calm note: the next start may not find `/boot` and the other partitions);
  - an installed kernel misses something it starts with: its modules' list, which `depmod` makes (`modules.dep` with every
    module of the package, and `modules.devname`, the last file it writes); the partition for `/boot`, when `/etc/fstab` names
    one and it is not mounted (the update wrote into the folder below, and the repair mounts it first); and by its mkinitcpio
    preset the copy that the version is read from, on GRUB in `/boot`, which has to be the kernel itself, signed or not; its
    start-up image, not older than both the package and that copy, and finished; its unified image, whole, with that kernel
    in it, and signed when Secure Boot is on and sbctl's keys are there. Where the keeper makes that image, it has to be the one
    that the keeper has put there, made of the start-up image that is there now.
    What mkinitcpio said in pacman's log tells whether an image was finished; one that pacman was killed in is opened, and
    is finished when its last archive has its end. An image that lacks what a start needs is no finished one either: by the
    log it got no modules, `depmod` had something to say about those in it (a full `/tmp` is enough), or mkinitcpio met an error
    as it built it (a `depmod` that was killed says nothing), and it has not the lists of this kernel's modules
    (`modules.dep.bin`, `modules.alias.bin`, and `modules.softdep`, which `depmod` writes right after them; for a root on
    btrfs, where that is a module, also `modules.devname`, the last one), not the module of the root's file system, or,
    where the root is encrypted, not what opens it (`systemd-cryptsetup`, `dm_crypt`, the crypttab). An image with all of
    that is good, whatever mkinitcpio warned of: some computers start with such an image all the time. A computer whose
    images another program makes, or with an own `90-mkinitcpio-install.hook` in `/etc/pacman.d/hooks`, is judged by the
    kernel and its modules' list only;
  - `labyrinth-snapshot` could take no snapshot from before the last change of the packages (by itself a calm note, until the
    restart at the latest);
  - `/etc/fstab` has the EFI partition at `/efi` or `/boot/efi`, mounted at a start, and it is not mounted (by itself a calm
    note);
  - no kernel is installed at all, where mkinitcpio makes the start-up images. It names the last one that pacman's log tells
    of, else `linux-cachyos`;
  - pacman was killed while it unpacked a package, or what it writes down about one (`desc` and `files` in its database) was
    cut short by a full disk or a power cut. pacman itself calls that package up to date from then on, and refuses to
    install it again or to bring a newer one ("invalid or corrupted package"): only the repair does;
  - pacman had begun to change packages and ended before its last hook began, killed for instance, and packages of that
    transaction are to be installed again. One that is gone is one of them, unless pacman's log says that it was removed:
    pacman takes the old version out of its database before it writes the new one. (After a removal there may be none.)

  What a computer starts by itself is one kernel with the first image of its preset: the kernel of loader.conf's `default` on
  systemd-boot, unless another one was chosen in its menu, and of the first menu entry on GRUB, unless `GRUB_DEFAULT` names
  another. Where that cannot be told, it can be any installed kernel. The rest is spare: a fallback image, a second kernel,
  and on GRUB a unified image. When only that is unfinished, the note has the calm words, and only after the transaction that
  tried to make it or that had its kernel; the next one takes the note away, and so does a repair that could not make it
  either. A fallback image that `/boot` has no room for would keep it there for ever otherwise.

  The words are calm as well when an update could not get the new unified image to its place and the old one is still what the
  next start takes: the keeper has put it there, its kernel's modules are where that start looks for them, with an NVIDIA driver
  among them only when that is of the version of the installed libraries, and with Secure Boot on it is signed with the
  present key. The text says then that the computer goes on starting with the old kernel, and that is said at each start for
  as long as it is so. When one of these cannot be told, the note is the serious one.

  The lock of a pacman that was killed (`/var/lib/pacman/db.lck`) is taken away before the hold goes, so a missing lock does
  not say that pacman ended by itself: of one that was killed in its last hooks, after `transaction completed` in its log,
  this note is the only sign.

  A power cut ends pacman and the hold together, and the next start finds it out: before pacman changes the first package, the
  hold has written into `update.json` which ones it is about to change and what pacman's database had of each. When that is
  another now, when one of their files is missing or when pacman's log says that it had begun, all of them have to be
  installed again, as if pacman had been killed. The last look takes the record away once everything that the update wrote is
  on the disk. The record is about one btrfs subvolume: the snapshot from before the update has it inside, and there it
  counts for nothing.

  A hook that failed in another way is not in it. No note is written in a chroot, on the live medium and in an older
  version started from the boot menu. `labyrinth-package-hold end` looks by hand (root; exit code 0: the computer can be
  restarted; what is spare and unfinished it says all the same). It ends with 1 as well when it cannot look, and says why on
  standard error: while packages are being changed, in a system that a rollback has set aside, and in an older version
  started from the boot menu.
- **The repair:** `labyrinth-package-hold repair` (root, in a terminal: pacman asks before it goes on, a second time when a
  package had not come that no other needs) mounts the boot partitions first that are not mounted, and runs no pacman when
  only the EFI
  partition beside `/boot` was missing. Then it is the same update once more: `pacman -Su` with the lists of packages as they
  are, which also installs again what the note is about. It needs the network only for what is not in pacman's cache. When
  that fails, or the person says no to pacman, it asks whether to fetch new lists and try once more. While `/etc/fstab` cannot be
  read it ends with 1, and repairs nothing when nothing is mounted at `/boot`: a person has to put that file right first. It takes no snapshot of
  its own (`SNAP_PAC_SKIP`): the newest one from before an update stays the one from before this update, for "Undo the last
  update" and the boot menu. A half unpacked package is taken out of pacman's database for that (until it is there again it
  is kept in `/var/lib/pacman/labyrinth-repair`), and so is one with a file that another package gave it and still lists,
  whether the note names it or not; pacman installs them as new ones over their files (`--overwrite`, with just the files that
  are in the way of the packages the note names: the repair has these packages brought into pacman's cache first and reads
  their lists). For those a settings
  file stays as it is, also one that nobody changed, with the new one beside it as `.pacnew`, and they count as installed by
  the person, as do the ones that had not come, unless another package brings them. So do those that were lost between two
  versions: nobody knows any more whether the person had asked for them, and as a dependency they would go with the package
  that needs them one day. (`update.json` has their names for that.) It goes by the packages' names: in place of a version
  from a file (`pacman -U`) comes the one of the repositories, which pacman says before it asks (of one that was left half
  unpacked it shows only the version that comes). A file of the person's own that lies where one of those
  packages has one is overwritten too; the repair says so before pacman asks. (Settings files that a package lists as such are safe.)
  Where any other package of this update has one, pacman stops and names it, as always. Where a package was left half unpacked
  and no note says what else belonged to that update (one in a chroot, for example), all packages that come now count as cut short. Files that only
  the version cut short had stay. Hooks that run only for a first installation do not run for a package that had come before
  pacman was cut short, since the repair installs that one again: Heimdall's, for example. What no repository has is named,
  for the person to install; one of those that is not there at all is named once and leaves the note, because pacman does not
  know it. Exit
  code 0: everything that the note named is installed, the computer can be restarted, and the note is gone. Not in an older
  version started from the boot menu, where nothing lasts, nor in a system that a rollback has set aside.
- **Who uses it:** Yggdrasil: its power menu, sign-out and idle programs know the hold by its who, and the top bar shows
  `state.json` through `labyrinth-update.conf`. The notice about `/run/labyrinth-update-problem.json` and the question
  before a restart are Yggdrasil's as well; an older one lacks the notice, and the terminal and the self-check say it then.
- **Where:** `packages/tools/src/package_hold.rs`; on a system, from `labyrinth-tools`: `/usr/bin/labyrinth-package-hold`,
  `/usr/share/libalpm/hooks/01-labyrinth-package-hold.hook` (`begin`; it stops pacman only when the computer is already
  going down, and does nothing where systemd is not running), `/usr/share/libalpm/hooks/zzzz-labyrinth-package-hold.hook`
  (`end`: the last hook, which writes the note, `packages/tools/src/update_end.rs`),
  `labyrinth-package-hold@PID-COUNT.service` (`wait`, which writes it when pacman ended before that hook or in it) and
  `labyrinth-update-look.service` (`start`, once at each start; `packages/tools/src/unfinished.rs` is what it knows); from
  `labyrinth-system-files`: `/usr/share/yggdrasil/integrations/labyrinth-update.conf`,
  `/usr/local/lib/systemd/system/ctrl-alt-del.target`, `/usr/lib/systemd/system/labyrinth-ctrl-alt-del.service` and
  `/usr/lib/systemd/system-preset/50-labyrinth.preset` (keeps systemd's link of that name out of `/etc`).

## Whether a disk belongs to a hibernated system (`labyrinth-hibernated`)

- **What:** `pkexec /usr/bin/labyrinth-hibernated DEVICE`, before a disk is mounted. A hibernated system comes back with its file
  systems as its memory knew them, and damages one whose files were changed in between; mounting for writing is enough. DEVICE is
  a disk, a partition or an opened encrypted one, by its path in `/dev` or a link there (`/dev/disk/by-uuid/...`); any other
  path is refused, since the answer would tell what is in a folder that is closed to whoever asks. The person at the computer needs no
  password (`allow_active` of the polkit action `org.labyrinth.hibernated`, which names this program and no other); nobody else may.
- **The answer:** with exit code 0, one word on the first line of the output, and for `image` and `unknown` the reason, in English,
  on the second.
  - `none`: a Labyrinth system is on it, and that is not hibernated. No other system was found that is hibernated and has it open.
  - `image`: a hibernated system has it open. That is the system on it, whoever's it is, or one on another disk whose `/etc/fstab`
    names it (a `/home` or `/boot` of its own). It must not be mounted: start that system and shut it down first. A read-only
    mount is not harmless either: with a plain `ro` the kernel still writes the log of a btrfs, an xfs or an ext4 into it, and on
    an ext4 it deletes, with `ro,noload` too, the files that were open when they were deleted.
  - `unknown`: it cannot be said. Ask the person before it is mounted, with Cancel as the default. Among others:
    - an encrypted disk (LUKS) and a part of an LVM or a RAID: open it, and ask about the device it opens as;
    - while one of these on the same disk is not open, or a file system there cannot be mounted or read for the look: a system in it
      may have DEVICE open. The same for an ext4 or xfs on any disk, when no loop device can be had to look at it through;
    - where a hibernated system has a name in its `/etc/fstab` that holds only there or for one start (`/dev/mapper/home`, `/dev/sdb1`),
      no disk has it now, and DEVICE may be meant;
    - where a system is on DEVICE, or names it in its `/etc/fstab`, whose swap cannot be read, whoever's system it is;
    - a whole disk that has partitions: ask about those.
  - `other`: no Labyrinth system is on it (another distribution, Windows, only files), and no hibernated system was found that has
    it open.

  Any other exit code is no answer, and counts as `unknown`: 2 for something that is no disk, 126 and 127 from pkexec, 127 also
  where `labyrinth-tools` is older than this program.
- **How long:** nine seconds at most; `unknown` when a disk has not answered by then. Several may run at once. While one runs, it
  has a btrfs mounted read-only at times, also one that is not DEVICE: the kernel may refuse another mount of that one then, which
  works a moment later. Once the answer is there, nothing of it is mounted any more, but for a disk that did not answer. (Whoever
  starts it can also halt it on purpose, and that disk is busy for as long.)
- **A disk that is mounted already** is not mounted a second time for this, and the answer is `unknown`. So ask before the mount.
  Where it is mounted for writing, that has changed it already. Where it is mounted read-only, unmount it and ask again before it
  is mounted for writing.
- **What it does not see**, so that `none` and `other` are no promise:
  - a hibernated system in something that is not open (encrypted, LVM, RAID), or one that cannot be read, when that is on another
    disk than DEVICE's;
  - a hibernated system on another disk than DEVICE's when DEVICE can be unplugged: a USB stick wakes no other disk. A card in a
    reader that is built in may not count as one that can be unplugged;
  - a disk that the hibernated system had mounted without its fstab naming it, as a desktop does with a stick;
  - a disk whose name in that fstab holds only in that system or for one start, when another disk has the name now: that one gets the
    answer in its place;
  - a hibernated system whose own file system is mounted for writing now: it counts as the running one;
  - an image in a swap area that the system's fstab does not name;
  - on an xfs, what the system wrote in the last half minute before it was hibernated, such as a line in its fstab: that is only in
    the log then, which is not replayed;
  - a system on another file system than btrfs, ext4 and xfs, one on btrfs that is in no subvolume `@`, and one on an ext4 or xfs that is
    not at its top (OSTree);
  - Windows, hibernated or shut down with its fast startup.
- **What it does to a disk:** nothing. The file systems are mounted read-only without their log, an ext4 or xfs through a loop
  device that takes no writes, where no other program sees it (a mount namespace of its own, so the mounts go when it ends, also
  when it is killed). Of the system on it only its os-release, its fstab, its crypttab, its kernel command line
  (`/etc/kernel/cmdline`, `/usr/lib/kernel/cmdline`, `/etc/cmdline.d`, `/etc/default/grub`, `/boot/grub/grub.cfg`), mkinitcpio's presets and the first page of
  its swap areas are read, and which program makes its start-up images.
- **Encrypted partitions:** what the other system's fstab calls `/dev/mapper/NAME` is what its own crypttab opens under this name,
  not what is open under it here ([below](#encrypted-partitions-beside-the-system-etccrypttab)).
- **Who uses it:** Yggdrasil's Minos, before it mounts a disk.
- **Where:** `packages/tools/src/hibernated.rs`, `packages/tools/src/hibernation.rs` and
  `packages/tools/polkit/org.labyrinth.hibernated.policy`, all in `labyrinth-tools`; `tests/test_hibernated.py`, and
  `tests/test_hibernated.sh` with real file systems (it needs root).

## Encrypted partitions beside the system (`/etc/crypttab`)

- **What:** `/`, encrypted, is `labyrinth-root` in the crypttab of a system on systemd-boot, with `x-initrd.attach`: the
  start-up image opens it. (With GRUB the kernel's command line says so, and the crypttab has no line for it.) Any other
  partition of the system that is encrypted has these three things:
  - a line in `/etc/crypttab` without `x-initrd.attach`, whose key is a file right in `/etc/cryptsetup-keys.d/` (on `/`, for root
    alone), and whose partition is named by `UUID=`;
  - `/dev/mapper/NAME`, the name in that line, in `/etc/fstab`;
  - a LUKS label that ends in `-home-crypt`, `-var-crypt`, `-srv-crypt`, `-opt-crypt` or `-swap-crypt` (`-swap2-crypt` for a second
    one). The label of `/` ends in `-crypt` with none of these words before it.

  One that was there before the system and was kept at its install (`/home`, `/var`, `/srv` or `/opt`) can differ in two of them: its
  label may be one of its owner's, or there is none (LUKS1 has no labels); and in a system whose `/` is not encrypted the crypttab
  has `none` in place of the key file, so that each start asks for the password.
- **What Labyrinth does by it:** the rescue takes no partition with such a label for the system, and opens the others with their
  keys (`cryptsetup open` with the key file, else with the password after a yes). One without such a label is in its list beside `/`,
  and the person chooses; the list says what it may be. A line may also be written by hand: without a key
  the file is `/etc/cryptsetup-keys.d/NAME.key`, where systemd looks too, and `keyfile-size=` and `keyfile-offset=` count. The key
  has to be a plain file inside that system, and links are followed inside it. A swap like that which is not open counts as
  one without a hibernated system in it for `labyrinth-rescue`, `labyrinth-rollback`, `labyrinth-boot-keeper guard` and
  `labyrinth-hibernated`: no system comes back from what the start-up image does not open. They go by it only where the name
  ends in `-swap` or `-swap2` and the key file has the same name, `/etc/mkinitcpio.conf` is there and neither
  `/etc/crypttab.initramfs` nor `/etc/dracut.conf` is, no line for the partition has `x-initrd.attach` (however it writes the
  UUID; one that names its partition otherwise may be for any), no preset in `/etc/mkinitcpio.d` has a command line of its own, and
  neither the partition's UUID nor the name nor a `resume=` other than that of `/` is in `/etc/kernel/cmdline`,
  `/usr/lib/kernel/cmdline`, `/etc/cmdline.d`, `/boot/grub/grub.cfg` or `/etc/default/grub`. Otherwise they ask, as before, and
  also when none of the first four is there (GRUB's package leaves the last one behind): the command line is then in files on the
  boot partition, which they do not read. An image in a swap that is open under that name counts always, also with a copy of the
  disk in the computer. That there is none in it counts only when the line can mean no other partition that is not open;
  `labyrinth-hibernated` also finds one that is open under another. (Asked about a partition, that program still answers
  `unknown` while any encrypted partition on the same disk is not open: whatever is in there may have it open.)
- **Where:** `packages/tools/src/crypttab.rs`, and who uses it: `rescue.rs`, `hibernation.rs`, `hibernated.rs`.

## Labyrinth's boot files on systemd-boot (`labyrinth-install-bootfinish`, `labyrinth-rollback`, `labyrinth-rescue`)

- **What:** on a system that starts through systemd-boot, besides the keeper's files above:
  - **loader.conf.** `labyrinth-install-bootfinish` writes `loader/loader.conf` (on the EFI partition:
    `/boot/loader/loader.conf`, or `/efi/loader/loader.conf` beside a boot partition) anew: the installer's
    `default <id>-*.efi` narrowed to `default labyrinth-linux-cachyos.efi`, `timeout menu-hidden` in place of its `timeout 2`,
    and `editor no`; `labyrinth-rescue` writes the same three lines when the file is missing or empty
    (`boot::loader_conf`, one text for both).
  - **The command line's drop-ins** in `/etc/cmdline.d`, each read by mkinitcpio after `/etc/kernel/cmdline`:
    `labyrinth-usb.conf` (`usbcore.autosuspend=-1`) and `labyrinth-resume.conf` (`resume=`, the device of the line's
    `root=`, and `resume_offset=` for the swap file, which it also adds to `/etc/fstab`; without that file, on an unencrypted system, `resume=` for the swap
    partition in `/etc/fstab`; else `noresume`), both from `labyrinth-install-bootfinish`, which then runs `mkinitcpio -P`
    once and checks that every image's `.cmdline` is the merged line. `labyrinth-install-bootfinish hibernation` writes the
    second alone on a system in use, and leaves `resume=` or `noresume` in any other file as it is: beside another file's
    `resume=` it removes its own.
    `labyrinth-apparmor.conf` is from `labyrinth-selfcheck --fix-apparmor`, which after a yes also takes `apparmor=0` and any
    other `lsm=` list out of `/etc/kernel/cmdline` and the drop-ins. `labyrinth-start.conf` is from
    `labyrinth-selfcheck --fix-kernel-line`, on a system installed before `kernel_options` had `systemd.import_credentials=no`,
    `systemd.imds=no` and `systemd.gpt_auto=no`: those of the three that no file has. It also writes `noresume` into
    `labyrinth-resume.conf`, and the opened disk in the place of its UUID into the file that has the `resume=`. Another program that adds words writes a drop-in
    of its own name, then runs `mkinitcpio -P`.
  - **memtest86+'s entry**, `/boot/loader/entries/memtest86+.conf` (`efi /memtest86+/memtest86x64.efi`), written when the
    installer copied memtest86+'s program from the medium, and otherwise by `labyrinth-boot-keeper programs` or `check` once the
    package `memtest86+-efi` has brought it, no other entry names it, and the firmware would start it (not while Secure Boot is
    on without keys that it takes). It goes when the package does. An entry that somebody has changed is left alone.
  - **The hidden menu.** `loader.conf`'s `timeout menu-hidden` hides it, and systemd-boot's one-shot timeout
    (`LoaderConfigTimeoutOneShot`, which the loader removes when it reads it, then counts its menu down from it) shows it for 2
    seconds at the start after one that did not reach the login screen: two firmware variable writes of Labyrinth's per start
    that reaches the login screen, one per start that does not (systemd-boot's removal of a pending one-shot is its own). `labyrinth-boot-menu-initrd.service` runs in the start-up image
    only: the mkinitcpio hook `labyrinth-boot-menu` (appended by `/etc/mkinitcpio.conf.d/labyrinth-boot-menu.conf` to `HOOKS`
    that have `systemd`, where `/etc/kernel/cmdline` exists; like sd-volatile's below, that drop-in never sets `HOOKS` anew)
    copies it from `/usr/lib/initcpio/labyrinth/` to the image's `/usr/lib/systemd/system/`, links it into the image's
    `initrd.target` and adds `bootctl`. All three are `labyrinth-system-files`'; the unit is nowhere among the system's own, and
    since mkinitcpio's pacman hook watches `/usr/lib/initcpio`, a new version of it builds every image again. Early in every
    start, after `systemd-hibernate-resume.service` and before `initrd.target`, it runs `bootctl set-timeout-oneshot 2`;
    nothing requires it, its failure is ignored and its time is capped. `/usr/lib/systemd/system/labyrinth-boot-menu.service`
    (from `labyrinth-tools`, enabled by `labyrinth-install-bootfinish`, wanted by `graphical.target` and ordered after it) runs
    `bootctl set-timeout-oneshot ""` once a start reaches the login screen, only where `/etc/kernel/cmdline` exists and never
    in an older version (`systemd.volatile=overlay` on the line), so the start after an older version shows the menu too.
    `labyrinth-install-bootfinish` runs `bootctl set-timeout-oneshot 2` for the first start. Nothing writes the persistent
    `LoaderConfigTimeout`, which every systemd-boot on the computer reads; a timeout changed in the menu with `+` or `-` is
    systemd-boot's own write to it. A one-shot left by a start that did not reach the login screen is taken by whichever
    systemd-boot starts next, the USB stick's included (INSTALLER.md, "The start-up image").
  - **sd-volatile.** `/etc/mkinitcpio.conf.d/labyrinth-snapshot-volatile.conf` (from `labyrinth-system-files`) adds the
    `sd-volatile` hook, after the others, to an image whose `HOOKS` has `systemd`, and leaves every other image as it is; it
    never sets `HOOKS` anew, so `systemd` and `sd-encrypt` stay, as Yggdrasil's contract asks of the OS's drop-ins.
  - **A rollback's boot files.** `labyrinth-rollback` (and its `undo`) makes, for each kernel of the system that starts next,
    `/boot/EFI/Linux/<id>-<pkgbase>.efi`, or the file in that folder that its preset names, built from that system's own files and
    signed inside it with `sbctl sign -o` and the present system's keys, which it gets first, and writes down in that system's
    list (above) what it has put there for its keeper. Where the copy that its preset names is `/boot/vmlinuz-<pkgbase>`, as
    with an earlier version's preset, it makes that too, from its `/usr/lib/modules/<version>/vmlinuz`. Before anything
    changes it looks whether that system has all of it: a kernel, for the one that starts by itself a whole program and a
    whole start-up image that has what a start needs, as the update's note has it, a command line with `rootflags=subvol=`, a
    stub, the keys where Secure Boot is on, and room on `/boot` for the new files beside the old ones. When something is
    missing it says what, and nothing is changed. Another kernel that is not whole, or without such a start-up image, gets no
    unified image, and so no entry in the menu. The new files get hidden names (`.<file>.<8 hex digits>`) first, while the
    system that starts next still has a name of its own (`@labyrinth-rollback-next`, the copy of the snapshot; on an undo its
    `@broken-DATE`), with `/boot` locked as the keeper locks it. Once the two systems have changed places and the btrfs is
    written out, each new file changes places with the old one of its name, and the old ones go, with those of kernels that
    only the system set aside has. Any other file in `/boot/EFI/Linux` stays, also one called `<id>-*.efi` that is no kernel's
    of that system. Nothing on `/boot` is kept for the system set aside: an undo makes its files again. An undo that is
    refused names the folder `/boot/rollback/<subvolume>/` when an earlier version of the rollback has left that system's boot
    files there.
  - **The wait for the restart.** After a rollback or an undo on the running system, when it starts through systemd-boot,
    `/run/labyrinth-rollback-pending` says which; while it is there, `00-labyrinth-rollback-hold.hook` (`labyrinth-boot-keeper
    hold`) refuses every package transaction, since the running system and the one that starts next share `/boot` until the
    restart, and `labyrinth-install-bootfinish hibernation` and `labyrinth-selfcheck` with `--fix-apparmor` or `--fix-kernel-line`, which build the start-up
    images again, refuse as well. (The same hook refuses in an older version started from the boot menu where pacman's
    database is mounted from elsewhere: the database would keep the change, and the files would be gone at the restart. A snapshot whose
    `labyrinth-tools` is from before this does not refuse.) A program that writes boot files has to look for it first. It is there from before the two systems
    change places, so that no package transaction comes in between, and a rollback that finds one at work then changes nothing.
    A run that fails takes the mark away, but not when the systems could not be put back or `/boot` has part of the new files:
    then something else than the system that runs may start next. An undo that puts back the system that runs takes it away too.
- **Who uses it:** Yggdrasil's installer (its `loader.conf`, which the finishing step writes anew with the menu hidden and
  one default; the presets and hooks it checks before the first build) and Settings > Restore points (which tells how to start an
  older version and how to keep it).
- **Where:** `packages/tools/src/bootfinish.rs`, `packages/tools/src/boot.rs`, `packages/tools/src/boot_keeper/programs.rs`,
  `packages/tools/src/rollback.rs` with `packages/tools/src/rollback/boot_files.rs`, `packages/tools/src/rescue.rs`, `packages/tools/src/selfcheck/apparmor.rs`,
  `packages/tools/units/system/labyrinth-boot-menu.service`, `profile/airootfs/usr/lib/initcpio/install/labyrinth-boot-menu`,
  `profile/airootfs/usr/lib/initcpio/labyrinth/labyrinth-boot-menu-initrd.service`,
  `profile/airootfs/etc/mkinitcpio.conf.d/labyrinth-boot-menu.conf`,
  `profile/airootfs/etc/mkinitcpio.conf.d/labyrinth-snapshot-volatile.conf`; `tests/test_boot_keeper.py`,
  `tests/test_boot_menu_hook.sh`, `tests/test_install_system.py`. Yggdrasil's side: its docs/CONTRACTS.md, "systemd-boot
  installs".
