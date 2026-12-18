# Rust in the base system: coreutils and sudo, findutils and diffutils

Labyrinth's own programs are Rust. Two base packages have Rust replacements too, packaged for Labyrinth and LykanOS alike:
GNU coreutils (`ls`, `cp`, `mv`, `rm`, `sort`, `head`, `wc` and the rest) and sudo. Neither is my own rewrite: coreutils
comes from uutils, sudo from sudo-rs, each built here from its release. These are the only
base packages the `[labyrinth]` repository replaces (CLAUDE.md, "The base system is not ours"). Nothing in either comes
from CachyOS, so LykanOS, which takes no CachyOS packages, can take the same ones. Two more, findutils and diffutils, have
Rust packages too, which replace nothing: a machine takes them only when someone swaps them in by hand
([below](#findutils-and-diffutils-swapped-in-by-hand)).

| Package | Replaces | What it is |
| --- | --- | --- |
| `labyrinth-coreutils-rs` | `coreutils` | uutils 0.13.0 built from the release's source: one program in `/usr/bin` under each of GNU coreutils 9.12's 102 names (hard links, so each name started by its path runs its own tool), with GNU's set of manual pages |
| `labyrinth-sudo-rs` | `sudo`, `sudo-rs` | sudo-rs 0.2.16 built from the release tag's source (`sudo`, setuid root, `sudoedit`, `visudo`), with `/etc/sudoers`, `/etc/pam.d/sudo`, `/etc/sudoers.d` and the time-stamp folder (`/run/sudo/ts`) |

Both declare `replaces`, but an update does not make the swap by itself. `[labyrinth]` is the last repository, and
`pacman -Syu` takes each installed package from the first repository that has a replacement for it or the package by name;
Arch's and CachyOS's have `coreutils` and `sudo`, so `[labyrinth]`'s replacements are never reached. A new install has
both from the image's package list (`profile/packages.base`), so `sudo` works from its first start and its coreutils are
the Rust ones, as I decided on 2026-12-02. Any other system takes a package by one explicit install, which asks to remove
the one it replaces (`run0` in place of `sudo` on a system that has none). It goes with a full update (`-Syu`), as any install on Arch should: a package taken alone
after a refresh can arrive built against newer libraries than the system has:

```bash
sudo pacman -Syu labyrinth-sudo-rs labyrinth-coreutils-rs
```

## Why

Both are memory-safe rewrites of programs that read untrusted input. sudo matters most: it runs as root and parses what
any user gives it, so a memory bug in it is a way to root; a memory bug in `ls` or `sort` is not one by itself. GNU's
programs do get such bugs now and then (a `sort` buffer over-read in 2025, for one).

What the swap does not buy: the Rust versions have their own bugs, of behaviour rather than memory. Ubuntu, which made
both its default in 25.10, found a `date` difference that broke its automatic updates. On Arch the coreutils run under
pacman's hooks, mkinitcpio and makepkg, which is what the checks below exercise.

## Why sudo-rs is built here

Arch's `sudo-rs` installs beside GNU sudo, as `sudo-rs` and `visudo-rs`, and replaces nothing. CachyOS's replaces sudo
and ships its own `/etc/sudoers` and `/etc/pam.d/sudo`, but it is CachyOS's, and LykanOS takes nothing from CachyOS; a
package that relied on it made `pacman -Syu` fail outright on a system without CachyOS's repositories (I tried it). So
`labyrinth-sudo-rs` builds sudo-rs itself, pinned like `yara-x`: the release tarball with its checksum, the release's own
`Cargo.lock`. The `v0.2.16` tag is signed by an upstream maintainer. It replaces GNU sudo and either distribution's
sudo-rs.

The cost: sudo-rs's security releases reach installed systems only when the recipe is moved to them, not through Arch or
CachyOS. A new upstream release is noticed without my looking: the daily publish shows a notification once for each new
release of a pinned recipe, and CI's weekly run of `labyrinth-publish-repo pins` fails while one is behind.

## The sudoers in the swap

During the swap pacman removes the old sudo first, moves an edited `/etc/sudoers` (or `/etc/pam.d/sudo`) aside as
`.pacsave`, and installs the package's defaults. The install script puts the system's own files back (the defaults go to
`.pacnew`), taking only a `.pacsave` made in that transaction. It then checks the sudoers with sudo-rs's `visudo -c`. If
sudo-rs cannot read it (an option it does not support), it writes `/etc/sudoers-rs`, which sudo-rs reads instead, so the
wheel group keeps sudo, and says so; the rules in `/etc/sudoers` and `/etc/sudoers.d` then are not in use until the file
is fixed.

sudo-rs does not support every option: it has no `requiretty`, no input/output recording (`log_input`, `log_output`,
`iolog_dir`) and no `timestamp_type=global` (it keeps one time stamp per terminal). The engineering agent's root sessions are
recorded by `labyrinth-agent-rec` (labyrinth-tools) instead, the one program the agent's sudo rule names, together with a
kernel audit rule for every program those sessions start; every command is also in sudo's journal lines with the user, the
command and the folder. [AGENT_ACCOUNT.md](AGENT_ACCOUNT.md) has the details.

## Why coreutils is built here

The first `labyrinth-coreutils-rs` was 102 symlinks to Arch's `uutils-coreutils` (`/usr/bin/uu-coreutils`). Two things
were wrong with that, both found on 2026-12-17 by comparing it with GNU's (every coreutils call in the image's build and
the install, traced, and the installed system's uses through test scripts):

- **pkexec ran the wrong tool.** uutils picks the tool from the path it was started from, and pkexec starts the file a
  symlink points to, so `pkexec /usr/bin/true` ran `uu-coreutils` with no tool named and failed ("coreutils: missing
  argument"), as did every other coreutils name through pkexec (Settings > Apps > Clear data among them). sudo, run0 and
  systemd keep the path they were given, so only pkexec showed it. Hard links have no target to resolve: each name is the
  program itself.
- **Every coreutils program depended on OpenSSL.** Arch builds uutils with its `openssl` feature (OpenSSL's digests for
  the `*sum` tools) and declares `openssl` without a version, so a partial update could leave `ls`, `cp` and the rest
  unable to start, and with them every pacman hook and boot-image build. This build leaves that feature off: the digests
  are the pure-Rust ones. They give the same sums and are a little slower: `sha256sum` takes about 1.5 times as long as
  OpenSSL's on a processor without SHA instructions (`sha1sum`, `sha224sum` and `sha256sum` use them where it has them).
  It keeps Arch's other feature, systemd-logind, for `who`, `users` and `pinky`.

It is pinned like sudo-rs: the release tarball with its checksum, the release's own `Cargo.lock`. The `0.13.0` tag is not
signed; the checksum pins the tarball I checked. Its version carries an epoch (`1:0.13.0`), since the symlink package
was 1.1.0, so an update takes it. A system that had the symlink package finishes the swap by removing Arch's
`uutils-coreutils`, which nothing needs any more:

```bash
sudo pacman -Rns uutils-coreutils
```

Until then the new program reads that package's translations in `/usr/share/locales` (uutils looks there before its own
English): under French, Spanish, Brazilian Portuguese and some other languages, a few messages come out in 0.12.0's
wording, with `{$error}` where a value belongs. `pacman -Qdt` lists the package only where it came in for the symlink
package; where it was installed by name, it stays until removed.

## How it was checked

- **Every coreutils program is there.** All 102 names of GNU coreutils 9.12 (`pacman -Ql coreutils`), and nothing else,
  are in the package, one file with 102 links; 101 answer `--version` as uutils 0.13.0 (`test --version` prints nothing,
  as GNU's does).
- **The packages are the real ones.** uutils' source from the 0.13.0 release tarball and sudo-rs's from the signed
  release tag, each with its checksum in the recipe.
- **The swap, in throwaway Arch containers** (with the first, symlink package: uutils 0.12.0), each with GNU coreutils
  and sudo installed, a user in wheel with a password, the wheel line enabled in `/etc/sudoers`, and a no-password rule in
  `/etc/sudoers.d`; `pacman -Syu --noconfirm` with a test repository holding the two packages, and no CachyOS repository.
  They check the swap itself; the update made it only because the test repository came before Arch's (with `[labyrinth]`
  last, as shipped, `pacman -Syu` swaps nothing, as the 2026-12-17 runs below found):
  - **GNU sudo**: both replaced; `ls` and `sort` are uutils 0.12.0; the edited `/etc/sudoers` is byte for byte the one
    from before (the default as `.pacnew`); sudo with the user's password, `sudo -i` and the no-password rule work;
    `sort`, `date -d` and `-r`, `touch -d`, `stdbuf`, `wc`, `seq`, `tac`, `env -i`, `cp -a`, `mv`, `rm`, `mkdir -p`,
    `timeout`, `stat` and `test` give GNU's answers.
  - **A sudoers sudo-rs cannot read** (a `requiretty` line added): the install script says so and writes
    `/etc/sudoers-rs`; the wheel user's sudo with a password works, the no-password rule is (as it says) not in use.
  - **CachyOS's sudo-rs installed before**: `pacman -Syu` replaces it with `labyrinth-sudo-rs`; the sudoers
    kept, sudo and the no-password rule work.
- The first container run, before the install script put the sudoers back, showed why it must: the wheel user lost sudo.
- **A new install** (2026-12-17, throwaway `archlinux:base` containers with `[labyrinth]` from the published repository,
  listed last): one transaction (the image's build installs its whole list in one) naming `labyrinth-sudo-rs` and a
  test package that depends on `sudo` installed `labyrinth-sudo-rs` 0.2.16 and not Arch's sudo, and `base-devel` (the
  first build's tools) is met by it too. With the installer's rule (`%wheel ALL=(ALL:ALL) ALL` in
  `/etc/sudoers.d`) `visudo -c` passed, a wheel user's sudo took the password and refused a wrong one, and a user outside
  wheel was refused; with the live medium's rule (`NOPASSWD`) a wheel user's `sudo -n` worked. A system with Arch's sudo
  kept it through `pacman -Syu`, and a package depending on `labyrinth-sudo-rs` by name made that update fail on the
  conflict under `--noconfirm`: so the image's list names it, and nothing depends on it.
- **The coreutils built here** (uutils 0.13.0, 2026-12-17, throwaway containers, each result against GNU coreutils 9.12):
  - **pkexec**: as root, each of the 102 names through pkexec gave the same exit code and first line as started directly,
    and as a user a polkit rule allows (the way Settings uses it), `tee`, `true`, `id` and `ls` worked; with the symlink
    package, no name ran through pkexec. sudo, sudo-rs, run0 and systemd-run work too.
  - **The image's build**: a traced build of the image's root (its package list, then the live medium's steps) made
    12,690 coreutils calls, each with the same arguments, folder and exit code as GNU's. The boot images, both kernels'
    and the microcode, are GNU's byte for byte; the symlink package's were not (its `cp -l --parents` failed, and the copy
    mkinitcpio fell back to gave folders other modes). mkarchiso, run on a small root, made the same ISO with the build
    machine's own coreutils swapped.
  - **The install**: the installer's steps (the live medium's clean-up, the users, `chown -R LOGIN:`, three boot images,
    grub-mkconfig with grub-btrfs and os-prober, sbctl's signing) gave the same 34 exit codes, and the same files apart
    from random keys, names and times. `mktemp` with an empty `TMPDIR` and `chown LOGIN:`, both different at 0.12.0, give
    GNU's results.
  - **Updating and going back**: in a container running systemd and polkit, `pacman -Syu --noconfirm` took 1:0.13.0-1
    over the published 1.1.0-1 in one transaction (the test repository listed before `[labyrinth]`).
    `pacman -Rns uutils-coreutils` then removed Arch's package and nothing else, and `pacman -S coreutils` went back to
    GNU's.
  - **Digests**: `md5sum` to `sha512sum`, `b2sum` and every `cksum -a` gave GNU's sums, and each reads the others' check
    files.
  - **Speed**: `mkinitcpio -P` for both kernels took 66 s, GNU's 60 s, the symlink package's 77 s. A short coreutils
    call such as `ln -sfn` takes about 0.85 ms, GNU's about 0.45 ms: one 13 MB program serves every name.

## Going back

`pacman -S coreutils` takes coreutils back in one step. For sudo, the same `.pacsave` move happens in reverse, and GNU
sudo puts nothing back, so run both steps in one root command:

```bash
sudo sh -c 'pacman -S sudo && if [ -e /etc/sudoers.pacsave ]; then mv -f /etc/sudoers.pacsave /etc/sudoers; fi'
```

If sudo itself no longer works, `run0` (systemd's, through polkit, not sudo) runs the same command as root for a member
of wheel, and the boot menu's older versions (hold the space bar while the computer starts) are the system as it was before
the last updates (Settings > Restore points lists every snapshot).

## findutils and diffutils: swapped in by hand

uutils also rewrote GNU findutils and diffutils, but Arch's repositories have neither, so both are built here from the
release tag's source, pinned like sudo-rs: the tarball's SHA-256 in the recipe, the release's own `Cargo.lock`,
`cargo build --release --locked`, a `check()` that runs the programs just built on a few files. A newer release shows
up in the same daily notification and weekly `labyrinth-publish-repo pins` run as sudo-rs's. Neither tag is signed; the
checksums pin the tarballs I checked.

| Package | Conflicts with | What it is |
| --- | --- | --- |
| `labyrinth-findutils-rs` | `findutils` | uutils findutils 0.11.0: `find` and `xargs`, the two programs of Arch's findutils (Arch's `locate` comes from plocate, so uutils' `locate` and `updatedb` are left out) |
| `labyrinth-diffutils-rs` | `diffutils` | uutils diffutils 0.6.0: `diff` and `cmp`, links to its one program (`uu-diffutils`, which picks the tool by the name it was started as); GNU's `diff3` and `sdiff` have no uutils version and are not in it |

Unlike coreutils and sudo, neither declares `replaces`: the `[labyrinth]` repository replaces only coreutils and sudo
(CLAUDE.md), so `pacman -Syu` leaves GNU's in place. Each provides the GNU package's name, so what depends on findutils or
diffutils (base, base-devel, mkinitcpio, autoconf, Steam) stays installed after the swap. The swap is a choice made on one
machine, answering yes when pacman asks to remove GNU's package (`--noconfirm` answers no, and pacman stops):

```bash
sudo pacman -S labyrinth-findutils-rs      # "Remove findutils? [y/N]" y
sudo pacman -S findutils                   # back to GNU's (the same for diffutils)
```

Neither is on the ISO, and the ISO's local build leaves both out unless named.

### How they were checked

In a throwaway `archlinux:base` container (rootless podman) with GNU findutils 4.11.0 and diffutils 3.12, mkinitcpio, the
`linux` kernel, makepkg's tools and pacman-contrib, and a test repository holding the two packages, listed last:

- `pacman -Syu` swapped nothing. `pacman -S` of the two asked to remove findutils and diffutils and, answered yes, swapped
  them; `pacman -Dk` then found every dependency met. `pacman -S findutils diffutils` went back the same way.
- **What uses them gave GNU's results.** mkinitcpio built an image with the same 1835 files (`lsinitcpio`); makepkg built a
  test package (a program to strip, a hard link, a libtool file, a static library, a man page and a link to it, an info
  folder file, a file name with a space) with the same 18 entries; `update-ca-trust` wrote the same 119 files (all but the
  Java keystore, which differs between any two runs: it records when it was written); `pacdiff --find` listed the same
  files; a pacman transaction ran its hooks.
- **The same 81 command lines run with GNU's programs (copies kept aside) and with the installed ones**, standard output
  and exit code compared:
  - `find`: all 28 the same. Among them `find / -xdev -name`, every form makepkg's tidy steps use (`-perm -u+w -links 1
    -print0`, `-links +1`, `-follow`, `! -type d -name -exec {} +`, `-depth -type d -exec rmdir {} +`), `-printf`, `-prune`,
    `-regex`, `-newer`, `-newermt`, `-mtime`, `-size`, `-L`, `-delete`, `-samefile`, `-quit` and a missing path's exit code
    (`-ls` differed only in the inode, the two copies of the test files being different files; on one file it is the same).
  - `xargs`: all 13 the same (`-0`, `-n`, `-I{}`, `-r`, `-d`, `-P`, `-L`, `-s`, `-a`, quotes, exit codes 123 and 124).
  - `cmp`: all 11 the same, among them `cmp -s --` (mkinitcpio's) and `cmp` of a `/dev/fd` file (mkinitcpio's pacman script).
  - `diff`: 10 the same (the normal format, `-u`, `-c`, `-U1`, `-q`, `-s`, exit codes 0, 1 and 2, standard input, a
    `diff -u` applied with `patch`); 18 not, below.

### What uutils diffutils 0.6.0 lacks

It passes 7 of GNU diffutils' 33 tests (its release notes); uutils findutils 0.11.0 passes 437 of GNU findutils' 495. What
the container showed for `diff`:

- It refuses, with "unrecognized option" and exit code 2: `-r` (so `diff -r`, `diff -ru`, `diff -Naur` and `diff -qr`),
  `-N`, `-a`, `-b`, `-w`, `-B`, `-i`, `--strip-trailing-cr`, `--label`, `--color` and `-W` (it takes `--width=N`).
- Two binary files get a line-by-line diff instead of "Binary files ... differ".
- `-e` writes its ed script from the first change to the last, with the line numbers moved to match; GNU writes it from
  the last to the first. Both describe the same change.
- `-y` (side by side, tried with the built program) shows a changed line as removed and added, and ends with 0 although
  the files differ.
- No `diff3` or `sdiff`. GNU's cannot be kept beside it: GNU's `diff3` runs `diff --horizon-lines=100`, which uutils' diff
  refuses, and GNU's `sdiff` runs `diff -y` (tried, both).

So swapping findutils gave GNU's answers wherever I looked; swapping diffutils loses `diff -r`, patch making with
`diff -Naur`, `diff3` and `sdiff`.

## Known limitations

- `su` stays util-linux's: it is part of that package, which is not swapped.
- An update never swaps either package in ([above](#rust-in-the-base-system-coreutils-and-sudo-findutils-and-diffutils)):
  a system installed from an image that did not list them takes them by the explicit `pacman -Syu` above.
- A coreutils program starts in about twice GNU's time, which adds one to three seconds to each boot image mkinitcpio
  makes ([above](#how-it-was-checked)).
- Where uutils 0.13.0 still behaves differently from GNU (none of it breaks a Labyrinth step): `mv` to another filesystem
  sets each file's modification time to now and drops the setuid bit of files inside a moved folder; `df` shows a btrfs
  filesystem once, not once for each subvolume mounted; `stdbuf` needs a `TMPDIR` it can write and run programs from, and
  stays the parent of the program it starts, so killing it leaves that program running; `sort -f` orders differently
  under `en_US.UTF-8`; `date` takes short month names from ICU (French `janv` and `avr`, GNU's `janv.` and `avril`);
  `wc -w` counts some bytes that are not UTF-8 differently; and some messages are worded differently.
- `labyrinth-findutils-rs` and `labyrinth-diffutils-rs` have no manual pages or translations (uutils ships none):
  `man find` and `man diff` find nothing while they are installed. `labyrinth-coreutils-rs` has manual pages (made by
  uutils' own `uudoc`, shorter than GNU's) but no translations: its messages are in English (once `uutils-coreutils` is
  gone, [above](#why-coreutils-is-built-here)).
