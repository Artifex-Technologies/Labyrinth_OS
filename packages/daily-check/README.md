# labyrinth-daily-check

A VM with an ordinary install takes the day's updates and is looked at: does the system start, can somebody sign in, is the desktop
there, do the network and the sound work, and does the version from before the updates still start? The answer is a small file.

```bash
cargo build --release
target/release/labyrinth-daily-check run --work /var/tmp/dc --base ~/dc/base --kept ~/dc/kept --image labyrinth.iso --out daily-check.json
target/release/labyrinth-daily-check read daily-check.json      # reads a result as data from a stranger
target/release/labyrinth-daily-check new --work /var/tmp/dc --image labyrinth.iso      # a new install, looked at without updates
```

It needs KVM, a processor with x86-64-v3, QEMU, OVMF, about 25 GB of disk and 6 GB of memory; no root. The first run installs the
image. That install stays in `--base` as it was new. What a good check left is kept in `--kept`, a layer on the base with only what
changed since, and the next check goes on from there, as a computer does that is updated every day. With an empty `--kept` the base
takes all updates since it was made, at once.

On GitHub `.github/workflows/daily-check.yml` runs it, every day at 14:17 UTC (GitHub may start it later) and by hand. `github/day.sh` is its day: the kept disk takes the day's
updates; once a week the base takes the week's, and then a new base is made from an image built that day (`github/image.sh`), unless the
day's updates failed: in a new install a bad update would be there from the start and never be tried again. Base and layer are kept in
the repository's cache. When it gives nothing back, a new base is made too.

## What it does

1. **Before.** The kept disk starts and goes through every look below. When something is wrong already, the updates are not to blame:
   not checked. It gets a second look before that is said. Then the updates are downloaded.
2. **The update** (`pacman -Su`, from what was downloaded), a restart, and the looks: the login screen, of the system itself on its
   usual kernel; a typed password brings the desktop up, and it stays; a window opens; the lock screen
   covers it, stays for a wrong password and opens for the right one; a page loads over HTTPS; a tone played on the
   desktop reaches the sound card; and no service and no line of `labyrinth-selfcheck` has failed that was in order before.
3. **The version from before the update** is started once, on a copy of the disk.

What fails is tried a second time from the same disk with the same packages. Only the same step failing twice is a failure. A second
try that passes, or fails elsewhere, says nothing about the updates: not checked.

## The result

```json
{ "format": 1, "checked": "2026-12-30T14:40:00Z", "from": "kept", "result": "failed", "step": "login-screen",
  "packages": { "greetd": "0.10.3-3" }, "new": ["greetd"] }
```

- `from`: the install that was checked. `kept`: one that was there before and took the updates since. `new-image`: one made from an image
  that day. On GitHub that image is built from the day's own packages, so such a check says that a new install works, and little about
  updating an older one. The released image is not tried there.
- `result`: `passed`, `failed` or `not-checked`.
- `step`, when it failed: `update`, `restart`, `login-screen`, `services`, `self-check`, `desktop`, `window`, `lock-screen`, `network`, `sound` or
  `older-version`. When it was not checked: `computer` (it cannot run the VM), `install` (no install, or one that was not in order
  before the updates), `download` or `unsteady` (the two tries ended differently).
- `packages`: what was installed after the update. `new`: those that differ from the last check that passed (`--last`).

Nothing else is in it, and no text that comes from the VM: what went wrong is in the program's own output. The work folder
has the pictures of the screen (`pictures`) and what the system wrote on its console, a file for each start of the VM (`console-N.log`).
They are the last check's: the next one removes them.

## Rules

- **Nothing on the kept disk that is not public.** Where it is kept, others may read it. The account, its password and the unit of the
  shell are fixed in `src/disk.rs`, and the VM gets no folder and no environment of the computer it runs on. Tests hold this.
- The VM answers through a root shell on a virtio port (`src/guest/shell.service`), which only the computer running QEMU can reach.

## Known limitations

- A VM has none of the hardware a computer has: graphics cards, Wi-Fi, a battery and Secure Boot are not looked at. Neither are AUR
  packages, or programs that are not in an ordinary install.
- QEMU 10.2 and later can stand still while it waits through io_uring (its issue 4581). Where that happens, switch io_uring off for
  it: `systemd-run --user --scope` cannot, `systemd-run --user --pipe -p SystemCallFilter=~io_uring_setup
  -p SystemCallErrorNumber=EPERM` can.
