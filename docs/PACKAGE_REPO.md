# Labyrinth's package repository

How an installed Labyrinth system stays current without a new ISO.

## What it is

The release named **packages** of github.com/Artifex-Technologies/Labyrinth_OS is a pacman repository: Labyrinth's own
software, each package and the database signed with the Labyrinth key. Every installed system lists it last in
`/etc/pacman.conf`:

```
[labyrinth]
SigLevel = Required
Server = https://github.com/Artifex-Technologies/Labyrinth_OS/releases/download/packages
```

So `pacman -Syu` and Agora's updates bring the desktop (Yggdrasil), Sarina, Heimdall, Limbo and the store's apps up to
date, from any ISO. Last on purpose: a package of the same name in Arch's or CachyOS's repositories always wins, so this
repository can add Labyrinth's software but never replace the base system.

Every package in it is installed by something: the ISO's list, a component (what the installer and Agora install), Agora's
catalog, or another package's `depends` or `optdepends`. `tests/test_installed_by.py` (run by `scripts/release-check.sh`)
fails on a recipe nothing installs, here or in Yggdrasil; the few installed another way (`yara-x` in Limbo's analysis image,
findutils and diffutils in Rust, which are swapped in by hand) are listed in it with the reason.

| In the repository | Not in it, and why |
|---|---|
| Everything built from Yggdrasil (compositor, panel, Settings, Agora, Minos, spell check, Liki, ...), Sarina, Heimdall (with its private microphone, multilink and YARA-X rule check), Limbo, Saga, labyrinth-tools (Labyrinth's own programs), labyrinth-keyring, labyrinth-distress, labyrinth-system-files (the ISO's own files: see below), labyrinth-boot-stub (systemd's EFI stub with my patch: see below), labyrinth-coreutils-rs and labyrinth-sudo-rs (they replace coreutils and sudo with their Rust versions: [RUST_BASE.md](RUST_BASE.md)), labyrinth-findutils-rs and labyrinth-diffutils-rs (find, xargs, diff and cmp in Rust, built from uutils' pinned releases; they replace nothing and are swapped in by hand: [RUST_BASE.md](RUST_BASE.md)), labyrinth-ollama-tuning, Kairos (frame generation), Daedalus CAD, Icarus, the store's apps (Timer, 2048, Sudoku, Authenticator, Health, controllers, agent usage, browser warm-up), **yara-x** (YARA-X's `yr`, built from VirusTotal's source: see below) and the reading fonts (Atkinson Hyperlegible Next and Mono, Lexend, OpenDyslexic and OpenDyslexic Mono: see below) | **Proton Pass, Proton Mail, VS Code** and the other AUR `-bin` apps: their licences do not let Labyrinth pass them on. Agora installs them from the AUR (`proton-pass-bin`, `proton-mail-bin`, `visual-studio-code-bin`, ...), downloaded from their makers, and its updates keep them current (`aur_updates_ok` in the catalog). |

## What joins the base system later

An update brings newer versions of the packages a system has. It brings no package that is new to the system, unless an
installed one needs it or it takes an installed one's place. So an app that joins `profile/packages.base` is on every install
from that day on, and `pacman -Syu` alone never brings it to a system installed before. `profile/joined.txt` says what those
systems still get: one line for each package that joined the base list since the tag `v1.0.0` (2026-11-11), with the date, the
name and its earlier names (the packages it replaced). The image I gave out as 1.0.0 is of 2026-12-06 and has what joined by
then. `tests/test_joined.py` fails when a package joins the base list without a line there.

- **What you see.** Agora's Updates page lists what this system lacks under "New in Labyrinth OS", and **Update all** installs
  it right after the update, with the same password. On a system from before this list, the first update brings the list and
  the Agora that reads it: open Agora again after it, and the page shows what is new. In a terminal `labyrinth-apps joined`
  prints the names, and `sudo pacman -Syu --needed $(labyrinth-apps joined)` updates the system and installs them with it. A name
  the repositories do not have is left out, with a line on standard error, so it cannot stop that command.
- **What you removed stays away.** pacman's log (`/var/log/pacman.log`) tells, under any of a package's names. A package of the
  two lists (`joined.txt` and `packages-1.0.0.txt`) is a part of the system, so its removal counts, named or not. Any other
  package counts when you had installed it by its name and named it again in the removal. It counts until you install the package
  by its name. The log of a system installed from the ISO starts with the installation (the image carries none), and that is
  enough: what the image brought is there, and removing it writes its line. When the log is missing or cannot be read, nothing is
  listed and the command says why, because then nobody can tell what was removed.
- **What only went along was not refused.** An app brings libraries and takes them with it when it goes, and something that joins
  later can need the same ones: whoever tried Krita still gets QEMU. A clean-up of what nothing needs any more
  (`pacman -Rns $(pacman -Qdtq)`) names such libraries by the dozen, and nobody chose those either. The log shows the difference:
  the command that brought them did not name them, or yay marked them afterwards (`pacman -D --asdeps`), as it does with what an
  AUR app needs. What came with the image has no such line, and does not count unless the lists name it. A package of the lists is
  treated the same way when it had come along with an app that is no part of the system and went with that app without being named
  (virt-manager brings libvirt), also when the app came in one command with an update (`pacman -Syu virt-manager`). One that a
  removal names counts, also in a list of what nothing needs any more.
- **Other programs.** One that uses pacman's library, as graphical package managers do, leaves no command line in the log. Its
  removals count for the packages of the two lists only.
- **It does not come back through another package either.** Before it lists anything, the command asks pacman (without root)
  what installing it would really bring. When that holds something you removed, the package is left out, and a line on standard
  error names the reason. It is also left out when it needs something that pacman itself put in the place of what you removed: with
  `yggdrasil-session` gone, an update still swaps the `yggdrasil-xmove` beside it for `yggdrasil-session-base`, and the compositor
  stays away. The same goes for a part of the base that every install has had since 1.0.0
  (`profile/packages-1.0.0.txt`) and this system does without: an Arch system made into Labyrinth OS by hand that kept Plasma is
  offered the fonts and the tools, and no compositor, bar, idle watch or lock screen. If you want such a package after all,
  install it by its name.
- **A no beforehand counts too.** What `IgnorePkg` or `IgnoreGroup` in `/etc/pacman.conf` names is left out.
- **An emptied log forgets.** Nothing in Labyrinth OS empties or rotates pacman's log. If you do, the removals in it are
  forgotten: something that joined later and that you had removed is listed again, and removing it once more writes a new line.
  The parts of the base since 1.0.0 stay away even then, because for them it counts that they are not there.
- **A rollback is not a removal.** The log is on a subvolume of its own that a rollback leaves alone, so a package that came
  with the update I went back from still has "installed" as its last line, and it is listed again.
- **What starts by itself.** Of my own packages in the list, three do: the private microphone from the next sign-in, the lighting
  service with Yggdrasil's session (in another desktop it stays off), and Limbo's weekly check of its images, which does nothing
  until there is one.
- **What does not come by itself** has its reason in its line. `yggdrasil-safe` (Safe Mode) comes with the compositor, which needs
  it, and would be of no use alone. AppArmor does nothing without its service and a word on the
  kernel's command line ([HARDENING.md](HARDENING.md)). `labyrinth-sudo-rs` and `labyrinth-coreutils-rs` take another package's
  place, by an install that names them ([RUST_BASE.md](RUST_BASE.md)). espeakup, livecd-sounds and alsa-utils are for the
  install medium's start with speech. `labyrinth-system-files` takes over files that an older image holds without the package
  (below).
- **Where it is.** `labyrinth-tools` brings the two lists (`/usr/share/labyrinth/joined` and `packages-1.0.0` beside it), the
  command and the integration file that names it to Agora (`labyrinth-tools.conf`), because every install has had that package
  since the tag `v1.0.0`; the base list itself comes with `labyrinth-system-files`, which a system installed before 2026-11-26
  lacks.

## Built from someone else's source: yara-x

Arch's official repositories do not have YARA-X's command-line scanner `yr` (only the AUR does), and Limbo's analysis guest
image needs it (Sarina's `packaging/limbo/decompile/README.md` has how the image gets it). So `packages/pkgbuilds/yara-x`
builds it here, my own recipe:

- VirusTotal's release tarball at the tag (`v1.25.0`), its SHA-256 pinned in the recipe; `cargo build --release --locked`
  with the release's own `Cargo.lock`, only the `yr` program. BSD-3-Clause, the licence installed with it.
- Its `check()` scans a one-rule file with the program just built (one file must match, one must not), not the library's
  whole test suite (minutes more for little).
- A clean build takes about 3 minutes and 1.4 GB of build files; the package is 8.5 MB (`yr` 30 MB, glibc and gcc-libs only).
- Pinned like any recipe not built from our own repositories: built once per version and skipped while that version is in
  the repository. Not on the ISO (nothing there needs it), so an ISO build leaves it out unless named.
- A new YARA-X release is my choice: `pkgver` and the checksum in the recipe, `pkgrel` back to 1. The daily publish and a
  weekly CI run (`labyrinth-publish-repo pins`) say when one is out, for every recipe pinned this way. If Arch ever packages
  `yara-x`, theirs wins (this repository is listed last).

## Somebody else's own build, taken as it comes out: bolttorrent

BoltTorrent releases almost every day, so its recipe takes the releases by itself (two lines in it,
`packages/publish-repo/src/taken.rs`), and Agora offers them with the other updates. Four things stand between a release and this
repository:

- It has been out for three days, and its file has not changed since. A bad release is usually noticed by then.
- The file has the checksum GitHub lists for it.
- GitHub's build record (`gh attestation verify`) proves that the project's own release workflow built the file on GitHub's
  computer from that version's tag. A release the project started by hand from its main branch has no such proof and is left out
  (2.8.0 and 2.9.0 were), the next one is taken.
- makepkg checks the file against the checksum of the file that passed.

If one of them fails, the last good version stays and a notification says so once. None of this helps against a project
that turns bad itself: whoever adds such a recipe reads the project first and lets it run in a sealed machine.
To stop at a version, take the line `_takes_releases_after` out and set `pkgver` and the checksum. That works forwards only: pacman
does not go back to a lower version by itself.

The archive is taken unmodified, because the project's name and logo belong to unmodified copies only. Nothing in the recipe or the
publish starts the program.

## Built from someone else's source: labyrinth-boot-stub

systemd's EFI stub with a small patch, so that the stub of a signed unified kernel image takes no start-up image, credentials
or add-ons from outside it ([HARDENING.md](HARDENING.md#the-start)). `labyrinth-tools` depends on it: the keeper makes every image
with it. The dependency is declared in the recipe's `package()`, so building labyrinth-tools does not need it installed. It is
installed under `/usr/lib/initcpio`, which mkinitcpio's pacman hook watches, so an update of it builds the images again.

- systemd's release tarball at the tag, its SHA-256 pinned, and `only-the-signed-image.patch`. The patch is applied without fuzz:
  when the code around it changed, the build stops instead of guessing. It stops as well when systemd's stub names a feature
  that the recipe does not know, since a new way in can stand beside the lines that the patch changes.
- Its `check()` looks for the names of the places the patch cuts off, which must be in the installed systemd's stub and not in
  this one. The menu entry's start-up image and the SMBIOS word have no such name: only `scripts/vm/boot-stub.sh` shows those two.
- It follows Arch's systemd, not systemd's newest release: the recipe's `_follows=systemd` makes `labyrinth-publish-repo pins`
  compare `pkgver` with Arch's package. A new one: what changed in `src/boot/stub.c`, `pkgver`, the checksum, `pkgrel` back to 1,
  then `scripts/vm/boot-stub.sh` with the built stub (about 15 seconds, no root). It also starts systemd's own stub and fails
  when that one no longer takes what the patch leaves out, so a change upstream is noticed.
- The computer that publishes needs `meson`, `gperf` and `python-pyelftools`, which nothing else here uses. A clean build takes
  under a minute; the package is 87 KB.

## Built from someone else's source: the reading fonts

The fonts to choose from in the installer and in Settings > Appearance > Fonts (Yggdrasil's `docs/APPS_SETTINGS.md`): Arch
has only the original Atkinson Hyperlegible (`ttf-atkinson-hyperlegible`, taken from Arch), and OpenDyslexic only as a 41 MB
Nerd Font. So five small recipes here, my own, pinned like yara-x (the upstream version as `pkgver`, `pkgrel` counting my
rebuilds, every source's SHA-256 in the recipe, files from a repository at a fixed commit, never a branch:
`tests/test_package_version.py` checks all of it):

| Package | From | Licence | Package size |
| --- | --- | --- | --- |
| `ttf-atkinson-hyperlegible-next` 2.001 | Google Fonts (`google/fonts`, `ofl/atkinsonhyperlegiblenext`): one variable file and its italic | SIL OFL 1.1 | 128 KB |
| `ttf-atkinson-hyperlegible-mono` 2.001 | Google Fonts (`ofl/atkinsonhyperlegiblemono`), the same | SIL OFL 1.1 | 75 KB |
| `ttf-lexend` 1.007 | Google Fonts (`ofl/lexend`): one variable file | SIL OFL 1.1 | 103 KB |
| `otf-opendyslexic` 0.91.12 | the upstream release zip (regular, bold, italic, bold italic; not its web fonts) | SIL OFL 1.1 | 484 KB |
| `otf-opendyslexic-mono` 1.001 | the 2016 release of the older repository (`antijingoist/open-dyslexic`, tag 20160623-Stable): the only monospaced OpenDyslexic | Bitstream Vera (redistribution allowed, not to be sold on its own) | 52 KB |

All six are in the base system (about 1.5 MB installed together), and Yggdrasil's packages depend on them, so every install
gets them with its updates: `yggdrasil-settings` on all six (Appearance > Fonts), `yggdrasil-theme` on Atkinson Hyperlegible
and Atkinson Hyperlegible Mono, the default system fonts. Each recipe's `check()` makes sure the files are the family they
claim to be (`fc-scan`). OpenDyslexic's sources moved from GitHub to forge.hackers.town in 2025; the release files are the
same. A new version is my choice: the commit or release, `pkgver` and the checksums, `pkgrel` back to 1. If Arch packages one
of them, its package wins (this repository is listed last).

Each of the five has a small scriptlet (`<name>.install`): after installing or updating, when fontconfig does not list its
family (`fc-list -q`), it makes the system's font caches again (`fc-cache -fs /usr/share/fonts`, about two seconds);
otherwise it runs nothing. The reason: fontconfig keeps a folder's cache while the folder's modification time is the same,
and Arch's fontconfig records that time in whole seconds, so two pacman transactions in the same second (Arch's
`ttf-atkinson-hyperlegible`, then these five) can leave caches that do not list the new fonts. Settings > Appearance > Fonts
also checks for this on its own (Yggdrasil's `docs/APPS_SETTINGS.md`, "a stale font cache"). `tests/test_package_version.py`
runs the scriptlets with stand-ins for fc-list and fc-cache.

## The key

`C9CE784C8BD9B661042075972D3BD4B1E7CD07A5`, "Labyrinth OS packages", ed25519, signing only. Installed systems trust it
through the **labyrinth-keyring** package (on the ISO; `pacman-init.service` populates it on first boot).

- On the build PC: its own keyring, `~/.local/share/labyrinth-signing/gnupg` (mode 700, `LABYRINTH_GNUPGHOME` points
  elsewhere), so no other key is ever used and my own GnuPG is not touched. No passphrase, so the daily publish can run
  unattended.
- It also signs the ISO images I release (`labyrinth-publish-repo sign`, [RELEASE_CHECKS.md](RELEASE_CHECKS.md#what-it-cannot-check));
  how to check one is in the [Downloading](DOWNLOAD.md#the-signature).
- Backup: off the machine, encrypted (the secret key, the public key, the revocation certificate and how to restore). Never in
  a git repository.
- If it is ever stolen: publish a new labyrinth-keyring with a new key and the old one listed in `labyrinth-revoked`, sign
  that with the old key one last time, then revoke the old key. The fingerprint in the README changes with it, and the images
  still offered are signed again.

## Versions

Every package has a version and a build number: the system version (Labyrinth OS 1.0) for Labyrinth's own, Yggdrasil's for
the desktop, each app's own for Sarina, Heimdall, Limbo, Kairos, Daedalus, Saga, Icarus and Boreas, and as `pkgrel` the count of commits since that
release which touch the package's source (`1.0.0-37`). Each recipe works them out itself; the whole scheme, and how to make a
release, is in [VERSIONING.md](VERSIONING.md). A new build whose files and dependencies are the same as the published one, at
the same version, is not published again; a release always is.

The store's Yggdrasil apps (`yggdrasil-2048-git` and the other plugins) have `epoch=1`. makepkg then puts a colon in the file
name, `name-1:ver`, which GitHub does not keep: the publish names those files with a dot instead, `name-1.ver`, and the
database lists that name.

## Build settings

Everything here is built for any 64-bit PC: every build gives makepkg `scripts/makepkg.conf`, which takes the build
machine's settings and replaces only the compiler's CPU target (`-march=x86-64`, Rust's default CPU). A plain `makepkg` on
CachyOS builds for the machine's own CPU (`-march=native`, `target-cpu=native`), and the program then stops with "illegal
instruction" on other processors.

No account name in the packages: a program records the source paths it was built from (Rust and C++ panic and assertion
messages), and each package's `.BUILDINFO` records the folder it was built in. `scripts/makepkg.conf` writes the home folder
as `/build` inside programs (`--remap-path-prefix`, `-ffile-prefix-map`), and the publish builds in
`/var/lib/labyrinth-publish`, outside the home folder. The publish keeps an unchanged program's published file only when that
file was not built under `/home` or `/root`.

## Publishing

`labyrinth-publish-repo` (the Rust program in `packages/publish-repo`) builds from fresh copies of each repository's `main` on
GitHub (never a working tree), in `/var/lib/labyrinth-publish` (made once with
`sudo install -d -o $USER -g $USER /var/lib/labyrinth-publish`, or set `LABYRINTH_PUBLISH_DIR`), then signs, uploads the
packages, uploads the database last, together with the signed list of [security bulletins](../security/README.md), and removes the
files of the publish before last. It uploads nothing when no repository
changed and nothing was built (`--force` to build everything and publish anyway, `--dry-run` to build and sign without
uploading). Builds run with `makepkg -c`, so no build files are left behind, and the store's apps build in a fixed folder, so
an unchanged app is recognised as unchanged and not uploaded again. The source repositories are reset with `git clean`;
anything a recipe keeps next to itself (the clone of a `-git` recipe) must be in `.gitignore` or it is wiped.

### The builds

The publish and the ISO's local build (below) build the same way (`packages/publish-repo/src/build.rs`):

- **Only what changed.** Each recipe has a key: the files makepkg says it makes (version and build number), the recipe as
  committed, the commit each of its git sources points at now (a sibling copy's `main`, or GitHub's for the store's apps),
  `scripts/makepkg.conf` (its settings, not its comments), and the checkout's uncommitted changes (none in the publish's
  fresh copies; in a working tree, any change rebuilds that checkout's recipes, since which recipe it feeds cannot be told).
  A recipe whose key matches its last good build, with that build's files still in `repo/x86_64`, is not built again. The
  keys are in `repo/builds.json`. The builds run even when none of the five repositories changed: the store's apps come from
  other repositories.
- **A few at a time.** Three builds at once, each with 4 compile jobs and at most 8 GB (its own `systemd-run --user --scope`,
  no swap), the longest first. `LABYRINTH_BUILDS_AT_ONCE`, `LABYRINTH_BUILD_JOBS` and `LABYRINTH_BUILD_MEMORY` (empty: no cap)
  change them.
- **A failure is named, and the rest go on.** The journal says which package failed, what makepkg was doing ("A failure
  occurred in check()."), and the lines of its log that say why (the failing tests and their assertions, the compiler's or
  linker's errors, a missing dependency, a kill for memory); each build's whole log is `repo/logs/NAME.log`. The other
  packages are published; the failed one keeps its last good build online and is built again on the next run. A failure
  that is the network's (a connection GitHub reset, a download that failed, a transfer stalled under 1 KB/s for a minute)
  is built once more a minute later first. The program then ends with exit code 1, so the unit shows as failed.
- **Nothing goes out without what it needs.** pacman refuses a whole update when one package in it depends on something no
  repository has. So a new build that needs one of my own packages which is neither built nor published is held back: its
  last published build stays online (one never published stays out), and it is named with the failed ones and the reason
  ("labyrinth-tools: held back, needs labyrinth-boot-stub, which was not built"). It goes through chains, provided names and
  version bounds, as pacman reads them.
- **makepkg installs nothing** (no `-s`): a missing build dependency is a failure that names it.
- **A build has settings, data, state and cache folders of its own** (`XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME` and
  `XDG_CACHE_HOME`, below `repo/homes`), empty when it begins and removed when it ends. The recipes run my apps' tests, and one
  that writes where a person has their files must not reach the files of the account that publishes. `HOME` stays, and with it
  cargo's store, which the builds share.
- **Each repository is downloaded once.** The store's apps name Yggdrasil as
  `${YGGDRASIL_SRC:-https://github.com/Artifex-Technologies/Yggdrasil.git}`; a user's system clones it from GitHub, the
  publish sets the variable to its own fresh copy (`file:///var/lib/labyrinth-publish/src/Yggdrasil`), the commit it
  builds everything else of Yggdrasil from. Any recipe source written that way for one of the five repositories is built
  from the copy.

### When it does not go as it should

- **One notification, when the publish is over** (since 2026-12-25, LAB-226): it names what did not build, with the cause, and what
  is held back; or why the publish stopped, and what did not build besides. It stays until it is closed. All went well: none. The
  unit's `ExecStopPost=` tells of a publish that was ended before it could say anything (after 4 hours, or for its memory).
- **GitHub is asked again.** An answer 5xx or a network failure counts only when it comes a fourth time, after 20 seconds, one
  minute and three more. When it is not known what is online, nothing is uploaded and no new release is made.
- **What is online is written down at once** (`published/`, `published.json`), before the old files are removed. An old file that
  GitHub does not remove stays until the next publish and does not make this one a failed one. On 2026-12-24 such an answer ended a
  publish that was online already, and the next one would have compared against the one before it.

Recipes that build from the publish copy itself (`git+file://`: heimdall-git, heimdall-private-mic-git, heimdall-multilink-git,
heimdall-yara-check-git, sarina-git, limbo-git) take its `main` branch, so each copy's `main` is moved to GitHub's on every
publish.

On the build PC a user timer runs it daily at 05:30, after Sarina's night training, so the builds never compete with the model
for the machine. The timer runs the installed program, `~/.local/bin/labyrinth-publish-repo`, so it is built and installed
first, and again after every change to it:

```
(cd packages/publish-repo && cargo build --release --locked && install -Dm755 target/release/labyrinth-publish-repo ~/.local/bin/)
cp scripts/systemd/labyrinth-publish.{service,timer} ~/.config/systemd/user/
systemctl --user daemon-reload && systemctl --user enable --now labyrinth-publish.timer
journalctl --user -u labyrinth-publish     # what the last publish did
```

## The ISO build's own packages

The ISO takes Labyrinth's software from packages built on the build PC from the same recipes: `labyrinth-publish-repo build`,
run as a normal user inside this checkout, builds its recipes and those of the Yggdrasil checkout next to it (`../Yggdrasil`,
or `YGGDRASIL_DIR`) into `repo/x86_64`, the way the publish builds (above). Without names it builds what changed and leaves
out what is not on the ISO (Daedalus CAD, Icarus, disktree, BoltTorrent, yara-x, findutils and diffutils in Rust;
`LABYRINTH_SKIP` replaces the list); named recipes are always built (`labyrinth-publish-repo build yggdrasil-panel`), `--force` builds everything. Not
installed? From the checkout: `cargo run --release --manifest-path packages/publish-repo/Cargo.toml -- build`. The packages
are signed, and checked like any repository:

- The build signs every package and the database with the Labyrinth key, from the same keyring as above
  (`LABYRINTH_GNUPGHOME` points elsewhere). Without the key it stops and says so.
- `scripts/build.sh` adds the key to the build host's pacman from this checkout's `labyrinth-keyring` package, checks its full
  fingerprint, and only then signs it locally.
- `profile/pacman.conf` has `SigLevel = Required` for the local `[labyrinth]` repository.
- `LABYRINTH_UNSIGNED=1` (for the build and for `build.sh`) builds once without signatures on a host that does not have the
  key; `build.sh` then trusts the local packages unsigned for that build, and says so.

## The ISO's own files: labyrinth-system-files

The files the ISO adds in `profile/airootfs` (Agora's catalog and recipes, the optional components, the installer's extras,
the desktop's integration files, icons, the boot animation, wallpapers, policies, pacman hooks, defaults in /etc) are owned
by `labyrinth-system-files`, so `pacman -Syu` brings a changed catalog or integration file to an installed system. Left out,
in `profile/not-packaged.txt`: what only the live medium needs, what each machine writes for itself (hostname, locale,
os-release, the kernel preset) and the files other packages own (pacman.conf, the mirror list, PAM, greetd, ClamAV), which
the image overrides at build. `scripts/system-files.sh` lists the package's files for the recipe and for `scripts/build.sh`,
which takes them out of the ISO's copy of airootfs (a file both there and in a package stops mkarchiso's pacstrap); the image
gets them from the package. Files in /etc are kept when a machine changed them (the dock and the default browser, written
by the installer): the new version arrives beside them as `.pacnew`. A file of the image's that another package owns gets
nothing by itself: when such a file has to change on installed systems too, `labyrinth-etc-refresh` (labyrinth-tools,
`packages/tools/src/etc_refresh.rs`) puts today's version in its place, if it is still byte for byte what a released image
wrote. It does so for the login screen's `greetd/config.toml`. `tests/test_system_files.py` fails on a rule that
matches nothing and on a file another recipe also ships.

A system whose files predate the package has them unowned, so its first install of the package takes them over once:
`sudo pacman -S --overwrite '*' labyrinth-system-files` would take every path; the narrower form names each of the package's
files (`pacman -Qlp` of the package file lists them).

## Agora

- Components with their own recipe (Limbo, Sarina, Heimdall, the store's apps): `labyrinth-apps` installs the
  repository's signed build when pacman has it (`pacman -S --needed`, which also updates an older one), and builds the
  recipe on the machine only when the repository cannot be reached.
- Agora shows an Update button on a component when any of its packages has an update (repository or AUR).
