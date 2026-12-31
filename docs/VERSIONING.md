# Versions

Every project with a repository of its own has a version of its own, and it says how much changed in that project. Labyrinth OS
has one (1.0, 1.1, 1.1.1), Yggdrasil has another, and so has each app that stands on its own.

| What | Its version | Where the number lives |
| --- | --- | --- |
| Labyrinth OS, the system | the system version | `VERSION` in this repository |
| Labyrinth's own packages (labyrinth-tools, labyrinth-distress, labyrinth-system-files, labyrinth-ollama-tuning) | the system version | the same file |
| Yggdrasil, the desktop: every package in its `packages/pkgbuilds`, and its apps in the store (2048, Sudoku, Timer, ...) | Yggdrasil's own, one for all of them (until the end of 2026 it was the system's) | `VERSION` in Yggdrasil |
| Heimdall, Limbo, Sarina, Kairos, Daedalus CAD, Saga, Icarus, Argus (the app), Boreas, Apollo | each its own | `VERSION` in each one's repository |
| labyrinth-keyring, yggdrasil-spell-packs | the date of the data they carry (the keys, the dictionaries' snapshot), as Arch's keyring does | their PKGBUILDs |
| Someone else's program built from its release source (yara-x, disktree, BoltTorrent as its own release archive, labyrinth-sudo-rs, labyrinth-coreutils-rs, labyrinth-findutils-rs, labyrinth-diffutils-rs, labyrinth-boot-stub from systemd's, the reading fonts) | the upstream release's version; `pkgrel` counts my rebuilds of that release | its PKGBUILD |

## The numbers

`MAJOR.MINOR.PATCH`. A project's number goes up when a piece of work in it is finished, whenever that is:

- **PATCH** (1.0.0 to 1.0.1): a set of fixes.
- **MINOR** (1.0.1 to 1.1.0): a new feature.
- **MAJOR** (1.1.0 to 2.0.0): a big release. I decide each one by itself.

A project that nobody worked on keeps its number, and changes to texts, pictures and checks alone raise nothing. **Labyrinth OS's
own number** goes up when I make a release of the system, with a new image.

Everything in between raises only the **build number**, which is pacman's `pkgrel`: `1.0.0-37` is the 37th build of 1.0.0. So the
daily publish still reaches every installed system, and pacman always sees the newer build as an update. A release starts the
build number again at 1 (`1.1.0-1`). The store's Yggdrasil apps carry `epoch=1`, so pacman shows them as `1:1.0.0-37`.
`labyrinth-coreutils-rs` carries one too (`1:0.13.0-1`), since the package before it was 1.1.0.

## Where it shows

- **Settings > About**: "Labyrinth OS 1.0", from `PRETTY_NAME` and `VERSION` in `/etc/os-release`.
- **`/etc/os-release`**: `VERSION="1.0"` (the patch only when there is one: "1.1", "1.1.1") and `VERSION_ID=1.0.0`; ID and the
  rest stay. The medium has them from `profile/airootfs/etc/os-release`; an installed system gets them from **labyrinth-tools**,
  whose install script runs `labyrinth-os-release` on every update (only where `ID=labyrinth`; a system that links its
  os-release to the distribution's is left alone). So an update to 1.1 shows 1.1.
- **The ISO's name**: `labyrinth-VERSION-DATE-x86_64.iso`, for example `labyrinth-1.0.0-2026.11.11-x86_64.iso` (version, then
  the day it was built); `scripts/build.sh` stops if the medium's os-release does not say the same `VERSION_ID` as `VERSION`.
- **pacman**: `pacman -Q yggdrasil-settings` says, for example, `1.0.0-12`.

## How a package gets its numbers

Every recipe works its version out itself, so a plain `makepkg` in its folder gives the same numbers as the ISO's local build
and the publish (both `labyrinth-publish-repo`). The helper is `scripts/package-version.sh` (`_version CHECKOUT [PATH...]`):

- **the version** is the `VERSION` file in the source's repository, as committed;
- **the release** is the commit that last changed that file (the one `scripts/release.sh` makes and tags `vX.Y.Z`);
- **the build number** is 1 + the commits since the release that touch what the package is built from: the folders its recipe
  names, the Rust crates those use from the same repository (their path dependencies, found in each `Cargo.toml`), and the
  recipe's own folder. A recipe that names no folder counts the whole repository (Heimdall, Sarina, ...). Commits elsewhere in
  the repository do not make a new build of a package they do not touch.

Recipes inside a repository source the helper (Yggdrasil's `packages/pkgbuilds/*`, this repository's `packages/pkgbuilds/*`);
the store's recipes (`profile/airootfs/usr/share/labyrinth/pkgbuilds`, copied onto every system and built from there) and the
apps' own recipes (Heimdall's and Limbo's `packaging/arch*`) carry a copy of it. `tests/test_package_version.py` keeps the
copies here and in Yggdrasil the same.

A `-git` recipe builds from makepkg's clone of the app's repository, so its numbers come from that clone: at the top of the
recipe (makepkg reads the recipe again for the packaging step, when the clone is there), in `prepare()` (for the rest of the
build, once the clone is up to date) and in `pkgver()`. Its own folder is in another repository (here), so the recipe's commits
since the app's release count by date.

The publish (`labyrinth-publish-repo`, `packages/publish-repo`) publishes the newest build of each package unless the published
one is the same program at the same version; a release is always published, so every system shows the new version. If a build
differs from the published one but its version is not newer, the publish keeps the published one, and says why. Built with
another toolchain (the compilers, the linker or the C library in its .BUILDINFO differ) it lists them on one line, and nothing
is wrong. Built with the same toolchain it warns: the recipe's `_version` line is missing a folder the package is built from.

## Making a release

```
scripts/release.sh                      # every project's version, and what each package would be built as now,
                                        # next to what is installed (changes nothing)
scripts/release.sh changes              # how many changes each project has since its last release (changes nothing)
scripts/release.sh changes heimdall     # their titles: something new, or only fixes?
scripts/release.sh heimdall patch       # 1.0.0 -> 1.0.1: a fix release of Heimdall
scripts/release.sh sarina minor         # 1.0.1 -> 1.1.0
scripts/release.sh yggdrasil minor      # the desktop and the apps in its repository
scripts/release.sh system 1.1.0         # Labyrinth OS 1.1: this repository and the medium's os-release
```

PROJECT is `system` or one of the apps `scripts/release.sh` lists (`yggdrasil`, `heimdall`, `limbo`, `sarina`,
`kairos`, `argus`, `daedalus`, `saga`, `icarus`, `boreas`, `apollo`); the version is `patch`, `minor`, `major` or an exact `X.Y.Z`. The script checks the new version is newer and
that `VERSION` has no uncommitted change, writes `VERSION` (for the system also `profile/airootfs/etc/os-release`;
for Sarina also the version in `packaging/arch/PKGBUILD`, its recipe for a released tarball), commits only those files
("Release X.Y.Z"), tags the commit `vX.Y.Z` and prints the `git push` that publishes it. It pushes nothing and builds nothing:
the next publish after the push builds every package of that project as `X.Y.Z-1`, and installed systems update to it. For
the system, build a new ISO after the push; its name carries the version.

## What the programs say

Wherever a program names its version (`heimdalld version`, `limbo version`, `sarina version`, About, a User-Agent, an MCP
`serverInfo`, a JSON `version` field), it is its project's `VERSION`: the system's for Labyrinth's programs, Yggdrasil's
for those of the desktop, its own for an app. The Rust programs read the file when they are built, with `include_str!` of the repository's `VERSION` (for
example `include_str!("../../../VERSION").trim_ascii()`), so a release changes nothing else. The `version` in each
`Cargo.toml` is not used for it and is left as it is.
