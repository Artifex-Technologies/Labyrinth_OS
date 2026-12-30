# labyrinth-publish-repo: the daily package publish

Labyrinth's package repository (the release **packages** of github.com/Artifex-Technologies/Labyrinth_OS, the `[labyrinth]`
repository every installed system updates from) is filled by this program: fresh copies of Labyrinth_OS, Yggdrasil, Sarina,
Heimdall and Limbo from GitHub, the changed packages built (Labyrinth's, Yggdrasil's and the store's recipes, a few at a
time; a failure is named and the others are published, except what needs the one that failed), each package and the database signed with Labyrinth's key, the
packages uploaded, the database last, and the files of the publish before last removed. `labyrinth-publish-repo build` builds
the ISO's local repository the same way. What it does and why is in [docs/PACKAGE_REPO.md](../../docs/PACKAGE_REPO.md); the versions it compares
in [docs/VERSIONING.md](../../docs/VERSIONING.md).

Options `--force` and `--dry-run`; environment `LABYRINTH_PUBLISH_DIR` and `LABYRINTH_GNUPGHOME`. The Arch tools it calls
stay what they are: git, makepkg, bsdtar, gzip, vercmp, gpg, repo-add, gh and systemd-run, each started by argv, never
through a shell. It is not a package: it runs only on the PC that holds the signing key, from my user timer.

## The builds

```
labyrinth-publish-repo                      # the publish: builds what changed in the fresh copies, then publishes
labyrinth-publish-repo build [--force] [NAME ...]   # the ISO's local repository, run inside a Labyrinth_OS checkout
labyrinth-publish-repo pins                 # the recipes built from a pinned upstream release that are behind it
labyrinth-publish-repo sign ISO...          # NAME.iso.sig beside an image that is released
```

- Pinned upstream releases (`src/pins.rs`): every recipe whose source is a GitHub tag archive or release download
  (labyrinth-sudo-rs, labyrinth-coreutils-rs, labyrinth-findutils-rs, labyrinth-diffutils-rs, yara-x, disktree, otf-opendyslexic)
  is compared with that project's newest release (no draft or pre-release; only pre-releases: the newest of them), asked
  of GitHub's API through curl (`GITHUB_TOKEN` on curl's standard input when set). A recipe with a line `_follows=PACKAGE`
  (labyrinth-boot-stub: systemd) is compared with that package's version in Arch's core repository instead, as pacman last
  synced it. `pins` prints one line each and ends with 1 when one is behind, 2 when GitHub or pacman gave no answer; CI runs it weekly. The publish asks too and shows a
  notification once for each newer release (`pins-told.json` in its working folder).

- Releases taken without me (`src/taken.rs`): a recipe with the lines `_takes_releases_after=DAYS` and `_built_by=WORKFLOW`
  (bolttorrent, whose project releases almost every day) is built with the project's newest final release that has been out,
  unchanged, for that many days. Its file must have the checksum GitHub lists, and `gh attestation verify` must prove that this
  workflow of the project built it on GitHub's computer from that version's tag. If not, the last good version stays and a
  notification says so once. What was taken is in `taken.json` in the publish's folder; the recipe is built from a copy in
  `taken/NAME`, and the recipe's own version is where this begins. `pins` leaves such a recipe out.
- Only what changed: each recipe's key (the files makepkg says it makes, the recipe as committed, the commits its git
  sources point at, `scripts/makepkg.conf`, the checkout's uncommitted changes) is compared with its last good build's in
  `repo/builds.json`; a match whose files are still in `repo/x86_64` is not built again. `--force` builds everything; a
  named recipe is always built.
- Three builds at once, the longest first, each with 4 compile jobs and at most 8 GB (`systemd-run --user --scope -p
  MemoryMax=8G -p MemorySwapMax=0`; no cap where the user's systemd cannot make one). `LABYRINTH_BUILDS_AT_ONCE`,
  `LABYRINTH_BUILD_JOBS`, `LABYRINTH_BUILD_MEMORY` (empty: no cap).
- Each build's output goes to `repo/logs/NAME.log`. A failure is said in the journal as it happens: the package, what makepkg
  was doing, and the lines of the log that say why (failing tests and their assertions, compiler and linker errors, missing
  dependencies, a kill for memory). The others go on; the failed package's last good build stays published and is tried
  again on the next run; the program ends with exit code 1 and names the failed packages. A failure that is the network's
  (a reset connection, a failed download, a git transfer under 1 KB/s for a minute) is built once more a minute later.
- A recipe source that names one of the five repositories through a variable
  (`${YGGDRASIL_SRC:-https://github.com/Artifex-Technologies/Yggdrasil.git}`, as the store's apps do) is built from the
  publish's own fresh copy of it (`YGGDRASIL_SRC=file://.../src/Yggdrasil`), so each repository is downloaded once a
  publish.
- The security bulletins (`src/bulletins.rs`), the pages in `security/`, go up as one signed list, `security.json`. A page that
  cannot be read leaves the last list online and stops nothing else.
- `sign` (`src/iso.rs`) signs an ISO only when it still has the checksum in `NAME.iso.sha256`, which `scripts/build.sh` writes with
  it, and checks the signature before the file gets its name. A good signature that is already there stays.
- makepkg runs without `-s`: nothing is installed, and a missing build dependency is a failure that names it.
- The ISO's build (`build`) leaves out what is not on the ISO unless named (`LABYRINTH_SKIP`, default
  `daedalus-cad-git icarus-git boreas-git disktree bolttorrent yara-x labyrinth-findutils-rs labyrinth-diffutils-rs`), and signs every package and the
  database (`LABYRINTH_UNSIGNED=1` without the key).

## Installing and running it

```
cd packages/publish-repo
cargo build --release --locked
install -Dm755 target/release/labyrinth-publish-repo ~/.local/bin/labyrinth-publish-repo
```

`scripts/systemd/labyrinth-publish.service` (with `labyrinth-publish.timer`) starts `%h/.local/bin/labyrinth-publish-repo`;
copy both to `~/.config/systemd/user/` and run `systemctl --user daemon-reload`. A test without uploading:
`~/.local/bin/labyrinth-publish-repo --dry-run`.

One publish at a time: a run holds a lock on `publish.lock` in the work folder, and a second run started meanwhile stops at
once with "another publish is running" (two runs in the same folder would build in the same places and break each other's
builds).

The timer runs the installed copy, not the checkout: a change here reaches the daily publish when I build and install it
again.

When it stops (a program failed, a file it needs is missing or not what it should be) it says why in one line on standard
error and exits with 1; a failed program's own error output is in that line. A notification says it too, one for each publish that
left something out or stopped, and it stays until it is closed. What GitHub answers with 5xx, or the network lets down, is asked
again three times first; an old file GitHub does not remove is left for the next publish.

## Testing

`cargo test`: the builds on made-up recipes with a stand-in makepkg (only what changed is built, a failure does not stop the
others, a network failure is built once more, the store's recipes, sources taken from the publish's own copies), the causes
read from makepkg's logs (failed tests, compile and link errors, missing dependencies), the uploads with a stand-in gh, the pins,
the notifications, package
names and versions, what is held back for a missing dependency, the options and refusals, an ISO's signature with made-up keys
in a GnuPG home of their own, and the lock that refuses a second publish. CI runs it with
`cargo fmt --check`, clippy and `cargo audit`.

## Known limitations

- A `published.json` without a list of files stops the publish after the upload: the database is online, the state is not
  written, and the next run publishes again.
