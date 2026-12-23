# Graphics card unlock (tensor rate)

An option in **Settings > Power** (Developer options) that lets a tested GeForce card run one kind of tensor-core work at
full rate for one start of the computer. GeForce cards run FP16 matrix multiplication with FP32 accumulation at half the
rate of NVIDIA's professional cards; two "speed selector" settings inside the GPU decide that. The unlock sets them to the
full rate. It does not overclock, does not raise the power limit and flashes nothing: a restart or sleep puts the card back
to half rate.

The unlock itself is [nlzy/turing-unlock](https://github.com/nlzy/turing-unlock) (GPL-2.0): a kernel module that loads
from the start-up image before the `nvidia` driver and does nothing unless `turing_unlock.targets=<PCI address>` is on the
kernel command line. Everything around it is Yggdrasil's: the helper `/usr/lib/yggdrasil/gpuunlock`
(`packages/settings-helpers/src/gpuunlock.rs`), its support table, its polkit rule, two services, a boot-menu fragment,
the correctness check and benchmark (`packages/settings/helpers/gpuunlock-bench.cu`) and the rows in Settings, all in the
`yggdrasil-settings` package.

What it speeds up is narrow. Measured on an RTX 2080 Ti by haohervchb/Turing-unlock, which flips the same settings from a
boot program: FP16-input, FP32-accumulate tensor MMA 2.0x per clock, a cuBLAS GEMM of the same maths 1.77x; FP16
accumulation and mining unchanged. Games do not use this path, so they gain nothing. Local AI work that runs FP16 matrix
multiplication on the card (a language model reading a long prompt, speech models) is what can gain.

## Supported cards

The unlock is offered only on a card that matches an entry of the support table
(`/usr/share/yggdrasil/gpu-unlock/supported.json`) exactly: PCI device, board (subsystem), VBIOS version and NVIDIA driver
series (open or proprietary), with the entry's `status` still `experimental`. Any other card gets no unlock row at all; the
reason is in `gpuunlock status` and its log.

| Card | Device | Board (subsystem) | VBIOS | Driver | Status |
| --- | --- | --- | --- | --- | --- |
| MSI GeForce RTX 2080 Ti | `10de:1e07` (TU102) | `1462:3711` | `90.02.17.00.3E` | open | experimental |

The entry's evidence is turing-unlock's compatibility reports: RTX 2080 Ti (TU102) boards with VBIOS versions of the same
`90.02.17` family, and an RTX 2080 unlocked while driving a Wayland desktop on driver 615.78.08 and a CachyOS-based kernel 7.3.

## How to use it

What it needs, once:

1. **turing-unlock**, built on the computer from the project's own Arch recipe (`turing-unlock-dkms` and
   `turing-unlock-firmware`). Its firmware is generated from NVIDIA's public 610.43.03 open-module source and
   `nvidia-utils` package and is under NVIDIA's licence, so Labyrinth does not ship it. After installing, rebuild the
   start-up images and restart: without the option the module loads and does nothing
   (`journalctl -k -b | grep turing_unlock`).
2. **The CUDA toolkit** (`pacman -S cuda`): `gpuunlock` compiles its benchmark with `nvcc` on first use.
3. **A locked baseline**, measured on the idle card at its default watts:
   `sudo /usr/lib/yggdrasil/gpuunlock bench --baseline`. The unlock is judged against it.
4. **GRUB's boot menu, shown.** The one-try entry is an entry of GRUB's menu: on a system installed with GRUB (Labyrinth OS
   1.0 and 1.1) the menu shows for 2 seconds; with `GRUB_TIMEOUT=0` or `GRUB_TIMEOUT_STYLE=hidden` arming is refused, as the
   entry could not be picked. A system that starts through systemd-boot has no GRUB menu (Known limitations).

Then:

1. Turn on Developer options. Settings > Power > Power mode shows Mode, Processor and Graphics card, and under them
   **Tensor-rate unlock** on a card in the table. Its line says what still blocks arming, if anything.
2. Stop Sarina and close games: the card must be idle (no program computing on it, no language model loaded).
3. **Add to the boot menu...** opens a dialog that lists the risks and the date of Sarina's last Proton Drive backup;
   tick "I have read this and I am at the computer", then **Add to the boot menu**, and type the password.
4. Restart and pick **Labyrinth Linux, graphics card unlock (one try)** in the boot menu (press an arrow key to stop the
   countdown). Any other entry starts normally and leaves the attempt pending.
5. If the screen stays black for more than a minute, hold the power button and start again: the computer starts normally
   and the unlock switches itself off.
6. Once the desktop is up, the row says **Unlocked** with the measured ratio, or why the attempt failed. After a failure,
   **Allow another try...** re-enables arming.
7. Every power mode stays at the card's default watts until **End the hold...** on the **Power hold** row.

From a terminal:

| Command | What it does |
| --- | --- |
| `gpuunlock status [--json]` | the card, the state and why, what blocks arming, the power hold (no root needed) |
| `gpuunlock arm` | add the one-try entry to the boot menu (root: pkexec asks for the password every time) |
| `gpuunlock disarm` | cancel it (root) |
| `gpuunlock reenable` | allow arming again after a failed attempt (root) |
| `gpuunlock release` | end the power hold (root); refused while an attempt is pending |
| `gpuunlock bench [--quick]` | the correctness check and tensor benchmark on the card |
| `gpuunlock bench --baseline` | the same on the locked, idle card at its default watts, kept as the baseline (root) |
| `gpuunlock boot`, `verify` | run by `yggdrasil-gpu-unlock-boot.service` and `yggdrasil-gpu-unlock-verify.service` |

The state is one of `unsupported`, `supported`, `armed`, `unlocked`, `throttled`, `failed`, `secure-boot`, `no-nvidia`.
Its files are in `/var/lib/yggdrasil/gpu-unlock/`: `state.json`, `armed`, `trying`, `entry.cfg`, `power-hold`,
`baseline.json` and `log`.

## Safety rules

Nothing touches a graphics card's clocks, power or firmware outside these rules. Each one is in the helper's code and has
tests (below).

1. **Identity match or nothing.** The card is read from sysfs and the driver's `/proc` files. It must match a table entry
   exactly on device, subsystem, VBIOS and driver series. The table has no wildcards: an entry with a pattern, a missing
   field, an unknown method or no `https://` evidence link makes the whole table invalid, and nothing is offered. A card
   outside the table never gets an unlock row. A changed VBIOS or driver series makes the card unsupported again.
2. **One try, picked by hand, never the default.** `arm` writes `entry.cfg`, a copy of the boot menu's first entry with
   `turing_unlock.targets=` added for this card, and `/etc/grub.d/41_gpu_unlock` prints it only while it exists and has the
   shape of one entry of ours. `GRUB_DEFAULT` and `/etc/default/grub` are never changed. After `grub-mkconfig`, `arm` checks
   that the first entry is unchanged and the new one is there; otherwise it puts everything back. The fragment always exits
   0, so a kernel update never fails because of it. The entry goes away after its one try.
3. **The attempt is followed across starts.** Arming writes `armed`. Early in a start that has the option on its command
   line, `boot` turns it into `trying` with that start's boot id. Once the desktop is up, `verify` checks the card and removes
   `trying`. A `trying` left by an earlier start means that start never reached the desktop: the attempt is marked failed,
   the unlock is off, and arming stays off until `reenable`. Both services start only while a marker exists.
4. **A snapshot first.** Arming takes a snapper snapshot, "before GPU unlock"; if it fails, nothing is armed.
5. **Never from a running session.** The only thing that writes to the card is the turing-unlock module, in the start-up
   image, before the `nvidia` driver binds the card. Nothing unbinds, resets or rebinds the driver, nothing loads the module
   once the system is up, and nothing flashes a VBIOS.
6. **No extra power.** The unlock never raises the card's power limit. From arming until I end the hold, every power mode is
   held at the card's default watts (`power-hold`, read by `powerlimit`); an unreadable hold file still holds. The modes' own
   limits stay saved and apply again when the hold ends.
7. **A heat watch.** For 15 minutes after a confirmed unlock the card is sampled every 10 seconds. Above 85 °C, or when it
   reports a hardware slowdown, the rest of that start is held at 200 W and the state becomes `throttled`.
8. **Correct results before "Unlocked".** First the module's own kernel log line must report the unlock. Then the benchmark
   runs on the card: 4,096 outputs of a GEMM compared with the processor's sums of the same inputs, the FP16-accumulate rate
   (never halved) within 15 % of the baseline's, and the FP32-accumulate rate at least 1.5x the baseline's. The baseline must
   be a full, correct run on this card and VBIOS, measured locked, idle and at the default watts. Anything else is a failed
   attempt.
9. **Secure Boot.** With Secure Boot on, arming is refused: the module is signed only with DKMS's own key, which the enrolled Secure Boot keys do not cover, and no signing hook is installed.
10. **Every event is recorded.** Each step is a line in `/var/lib/yggdrasil/gpu-unlock/log` (with the start's boot id) and in
    the journal (tag `yggdrasil-gpu-unlock`).
11. **Nobody but me.** Arming, cancelling, re-enabling and ending the hold go through polkit with `auth_admin`: a password
    every time, never kept. The helper is not a Sarina tool, and the engineering agent's account cannot reach it: never
    through `claude-sudo`, and its gate refuses to write into `/usr/share/yggdrasil/gpu-unlock`
    ([AGENT_ACCOUNT.md](AGENT_ACCOUNT.md)). An attempt is armed only on an idle card.
12. **A normal start always remains.** The default entry, the LTS kernel's entries and a text login stay as they are; the
    failure path never removes a normal entry.

## How it is tested

In Yggdrasil, every pull request runs `cargo test` for each crate (the `checks` workflow), and the `yggdrasil-settings` package runs
the same tests in its `check()`:

- `packages/settings-helpers/src/gpuunlock_tests.rs` (51 tests): `gpuunlock` on a pretend `/sys`, `/proc` and boot menu, with
  every program it runs faked. They cover the identity match and the table's refusals, Secure Boot, the module and hidden-menu
  blockers, the one-try entry and its checks, arming with its snapshot and power hold and putting everything back when a step
  fails, a busy card, the markers across starts, the module's result, rule 8's judgement and the baseline's conditions, the
  heat watch, links in the state folder, and the fragment's output.
- `packages/power-helpers/src/powerlimit/tests.rs`: the power hold caps every mode at the default (or the heat cap), and a
  broken hold file still holds.
- `packages/settings/src/sys.rs`: the status JSON is parsed for each state, and no row is drawn for `unsupported` or
  `no-nvidia`. A debug build of Settings reads the status from `$YGGDRASIL_GPUUNLOCK_FIXTURE`, to show and screenshot the
  other states.

On the locked RTX 2080 Ti, a quick run of `gpuunlock bench` gave 49.9 TFLOPS with FP32 accumulation and 99.6 TFLOPS with FP16
accumulation (the 1:2 rate the unlock removes), with all 4,096 outputs correct.

## Known limitations

- The table's one entry is experimental: turing-unlock's reports cover other RTX 2080 Ti boards, and an MSI board is not
  among them.
- Only Turing cards (TU102, TU104, TU106) can be unlocked this way; the table names one board.
- The unlock lasts one start: a restart or sleep locks the card again, and each attempt goes through the boot menu by hand.
- turing-unlock is not a Labyrinth package: it is built on the computer, and its recipe downloads pinned NVIDIA files.
- Arming needs GRUB's menu: on a system that starts through systemd-boot it is refused ("not armed: the boot menu's first
  entry is not one plain Linux entry to copy").
- Heimdall does not watch the helper, the support table or `/etc/grub.d/41_gpu_unlock` (they are not in its default
  `fim_paths`), and its Monitor page does not list the unlock's events; those are in the journal and the log.
