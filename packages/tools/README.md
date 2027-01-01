# labyrinth-tools: Labyrinth's own programs

One Rust crate that builds every program of Labyrinth OS's own: each is a small binary in `src/bin` (its name is the program's
name) calling the module that does the work in `src`. The package `labyrinth-tools` (`packages/pkgbuilds/labyrinth-tools`)
installs them in `/usr/bin` with their units, hooks and scriptlet; it is in the base system.

| Program | What it does | Module |
| --- | --- | --- |
| `labyrinth-scan-downloads` | looks for malware where files arrive from outside (Heimdall's scanner, ClamAV) and deals with what is certain; a file it is not certain of can be taken apart in Limbo from its notice; user services `labyrinth-scan-watch`, `labyrinth-scan` and `labyrinth-scan-full`, in people's accounts only, not in system accounts such as the login screen's | `scan.rs` |
| `labyrinth-quarantine` | the quarantine of files the scan is confident about, and the way back; Settings > Security | `quarantine.rs` |
| `labyrinth-appnet` | per-app network rules (nftables) for Settings > Apps > Network | `appnet.rs` |
| `labyrinth-appnet-ask`, `labyrinth-appnet-ask-agent` | the "ask" mode of those rules: the root service that asks, and the user service that shows the questions as notifications (in people's accounts only) | `appnet_ask.rs`, `ask_agent.rs` |
| `labyrinth-launch` | starts an app in its own scope and slice (the dock, the start menu, Settings), sandboxed when it is set to be | `launch.rs` |
| `labyrinth-apps` | installs and removes Labyrinth's optional components ([COMPONENTS.md](../../docs/COMPONENTS.md)); Agora's component installer; `joined` prints what joined the base system and this one still lacks ([PACKAGE_REPO.md](../../docs/PACKAGE_REPO.md)) | `apps.rs`, `apps/joined.rs` |
| `labyrinth-first-components` | at the first sign-in, the optional parts chosen in the installer that the medium did not carry: the session's part asks and tells, `labyrinth-first-install.service` does the work | `first_components.rs` |
| `labyrinth-stable-driver` | asks once whether the stable 32-bit graphics driver shall take the place of a development version that came with Steam, and changes it after a yes ([COMPONENTS.md](../../docs/COMPONENTS.md)) | `stable_driver.rs` |
| `labyrinth-package-hold` | no restart, shutdown or sleep while pacman changes packages, how far it is for the top bar, and a note when a kernel cannot start afterwards (`update_end.rs`), again after each start until it is repaired, also after a power cut (`unfinished.rs`); a pacman hook starts `labyrinth-package-hold@.service`, each start `labyrinth-update-look.service` ([CONTRACTS.md](../../docs/CONTRACTS.md)) | `package_hold.rs` |
| `labyrinth-selfcheck` | is the system in a sane state (after an upgrade, or when something looks off); `--fix-apparmor` and `--fix-kernel-line` ([HARDENING.md](../../docs/HARDENING.md)) | `selfcheck.rs` |
| `labyrinth-install`, `labyrinth-install-cleanup`, `labyrinth-install-bootfinish` | the installer from the live desktop, and the two steps Yggdrasil's installer runs inside the new system ([INSTALLER.md](../../docs/INSTALLER.md)); the last also sets hibernation up later (`labyrinth-install-bootfinish hibernation`), and at the install it enables `units/system/labyrinth-boot-menu.service`, which removes systemd-boot's one-shot timeout once a start reaches the login screen, so the next start hides the menu as `loader.conf` says (labyrinth-system-files' `labyrinth-boot-menu-initrd.service`, in the start-up image, sets it to 2 s early in every start), and sets that one-shot timeout for the first start | `small.rs`, `install_cleanup.rs`, `bootfinish.rs` |
| `labyrinth-hardware-setup` | only the drivers and device tools this computer needs; `--named` prints each graphics chip with its driver, for the installer | `hardware.rs` |
| `labyrinth-rollback` | the whole system back to a snapshot in one command, and undone if needed; on systemd-boot with boot files made from the kernels of the system that starts next; the swap file and the snapshots that a rollback left in another system moved back, by a command or at a start (`units/system/labyrinth-rollback-finish.service`) ([RESCUE.md](../../docs/RESCUE.md)) | `rollback.rs`, `rollback/boot_files.rs`, `rollback/left.rs`, `rollback/swap.rs` |
| `labyrinth-rescue` | the rescue from the USB stick: the boot loader repaired (systemd-boot, or GRUB on a system installed before it), the last rollback undone, a rollback, a shell ([RESCUE.md](../../docs/RESCUE.md)) | `rescue.rs` |
| `labyrinth-agent`, `labyrinth-agent-rec`, `labyrinth-agent-setup`, `labyrinth-agent-window` | the engineering agent's account: the gate, the recorder, the setup and the owner's window ([AGENT_ACCOUNT.md](../../docs/AGENT_ACCOUNT.md)) | `agent.rs`, `agent_rec.rs`, `agent_setup.rs`, `agent_window.rs` |
| `labyrinth-ecosystem-setup` | wires Ollama, Sarina, Heimdall and Limbo together (as root) | `ecosystem.rs` |
| `labyrinth-security-setting`, `labyrinth-sarina-setting` | the settings Settings > Security and Settings > Sarina ask for | `security_setting.rs`, `sarina_setting.rs` |
| `labyrinth-sarina`, `labyrinth-sarina-reflect`, `labyrinth-sarina-warm`, `labyrinth-sarina-rest`, `labyrinth-sarina-voice-setup` | Sarina with a model server behind Sarina, Sarina's daily look at the talks, the models loaded before a spoken question ends, the graphics card given back to a game, Sarina's voice installed | `sarina.rs`, `sarina_small.rs` |
| `labyrinth-sarina-ask`, `labyrinth-sarina-speak` | a spoken question from the recording to the answer, and the answer said aloud ([SARINA_VOICE.md](../../docs/SARINA_VOICE.md)) | `sarina_voice.rs` |
| `labyrinth-rea`, `labyrinth-rea-setup` | REA and Ghidra in a sandbox, and their setup ([REA.md](../../docs/REA.md)) | `rea.rs` |
| `labyrinth-claude-code` | Claude Code installed, updated and checked ([CLAUDE_CODE.md](../../docs/CLAUDE_CODE.md)) | `small.rs` |
| `labyrinth-gaming`, `steam_playall` | are Steam and Proton installed and working; Steam Play for all titles ([PROTON_GAMES.md](../../docs/PROTON_GAMES.md)) | `gaming.rs`, `playall.rs` |
| `labyrinth-bluetooth-privacy` | `Privacy = device` in BlueZ's `main.conf`, from the scriptlet and `hooks/labyrinth-bluetooth-privacy.hook` | `bt_privacy.rs` |
| `labyrinth-snapshot` | snapper's snapshots from before and after each change of the packages, by `hooks/05-labyrinth-snapshot.hook` and `hooks/zz-snapshot-labyrinth.hook`; it takes the place of snap-pac, whose hooks the scriptlet switches off ([CONTRACTS.md](../../docs/CONTRACTS.md#a-snapshot-around-each-change-labyrinth-snapshot)) | `snapshot.rs` |
| `labyrinth-etc-refresh` | a file in `/etc` that our image writes over another package's (the login screen's `greetd/config.toml`), brought up to date by an update while it is still as an earlier image wrote it; run by `hooks/labyrinth-etc-refresh.hook` ([PACKAGE_REPO.md](../../docs/PACKAGE_REPO.md#the-isos-own-files-labyrinth-system-files)) | `etc_refresh.rs` |
| `labyrinth-fwupd-secure-boot` | fwupd's EFI program signed with the Secure Boot keys, with fwupd told to start it without shim, when the keys are there; run by three pacman hooks: once fwupd-efi's program is installed (`hooks/labyrinth-fwupd-secure-boot.hook`); with `--again`, the signed copy made anew before sbctl's own hook reads it, as sbctl fails on a damaged one (`hooks/97-labyrinth-fwupd-signed-copy.hook`); and, with `--remove`, before it is removed (`hooks/labyrinth-fwupd-secure-boot-remove.hook`) ([INSTALLER.md](../../docs/INSTALLER.md#secure-boot)) | `fwupd_secure_boot.rs` |
| `labyrinth-boot-keeper`, `labyrinth-boot-generator` | on a system that starts through systemd-boot: the system's own unified kernel images on `/boot`, each made of its start-up image (`image`, run by mkinitcpio after each image that it has made), compared at each start with what was put there and made again when it is something else (`check`, `units/system/labyrinth-boot-check.service`), and gone with their kernel (`removed`, `hooks/95-labyrinth-boot-removed.hook`); systemd-boot's program, looked at and signed before bootctl copies it (`loader`, `units/system/systemd-boot-update.service.d/10-labyrinth.conf`), and the memory tester (`programs`, `hooks/96-labyrinth-boot-programs.hook`); each new kernel's preset (`preset`, run by `hooks/80-labyrinth-uki-preset.hook` before mkinitcpio's own hook, and by the scriptlet); an entry in the boot menu, with its own unified kernel image per kernel, for each of the two newest snapshots from before an update (`sync`, started once at each start of the computer, by snapper after every snapshot it makes, changes or deletes, through the program's link in its plugin folder, and by `units/system/labyrinth-boot-keeper.path` when `/.snapshots` changes); no older version in the menu while the system is hibernated (`hide` and `show`, `labyrinth-boot-menu-hide.service`), and in one that starts all the same, the restart of the hibernated system instead (`guard`, `labyrinth-boot-guard.service`) and `/boot`, `/efi` and `/boot/efi` mounted read-only (the generator), both also in an older version that GRUB started; no package transaction while a rollback waits for the restart (`hold`, run by `hooks/00-labyrinth-rollback-hold.hook`). On every boot loader, a file check of `/boot` or the EFI partition that would not come to its end is left out at a start (the generator, which has systemd ask `look` first), a start goes on to the login when one of the two cannot be mounted (the generator), and no kernel is updated while `/boot` is not mounted (`mounted`, run by `hooks/00-labyrinth-boot-mounted.hook`), and no package is changed in an older version whose package database is mounted from elsewhere (`hold`). Otherwise they do nothing on GRUB ([CONTRACTS.md](../../docs/CONTRACTS.md)) | `boot_keeper.rs`, `boot_keeper/hidden.rs`, `boot_keeper/images.rs`, `boot_keeper/programs.rs`, `boot.rs` |
| `labyrinth-grub-snapshots` | on a system that starts through GRUB: the snapshots in its menu start as older versions with a layer in memory, where they can; grub-btrfs runs it over each new menu in the place of GRUB's own check (`units/system/grub-btrfsd.service.d/10-labyrinth.conf`), and grub-mkconfig as `/etc/grub.d/42_labyrinth-snapshots` ([RESCUE.md](../../docs/RESCUE.md#older-versions-on-grub)) | `grub_snapshots.rs` |
| `labyrinth-kernel-modules` | an update that replaces the running kernel leaves its modules usable until the restart, so a USB stick, a phone, a printer or a VPN still gets its driver, and with systemd-boot those of a kernel that an image on `/boot` still has, for a start after an update that was cut short; run by four pacman hooks, before a kernel's transaction (`hooks/15-labyrinth-kernel-modules-save.hook`: put aside as hard links, which take no room) and after it (`hooks/15-labyrinth-kernel-modules-restore.hook`, `hooks/65-labyrinth-kernel-modules-index.hook`: given back in `/usr/lib/modules/<version>/labyrinth-kept`, with modprobe's index; `hooks/zzz-labyrinth-kernel-modules-sign.hook`, once the new start-up images are made: `/run/labyrinth-kernel-replaced` tells the desktop that a restart is wanted, [CONTRACTS.md](../../docs/CONTRACTS.md)), and at the next start by `units/system/labyrinth-kernel-modules.service`, which removes them. After an update that was cut short the old kernel can start once more: `units/system/labyrinth-kernel-modules-restore.service` gives it its modules back before anything asks for a driver | `kernel_modules.rs` |
| `labyrinth-start-once` | a restore point started at the next start and only then, as an older version, to look at it before a rollback: on systemd-boot as the one-time entry of the firmware, on GRUB through a small file on the EFI partition that `grub.cfg` clears before it starts anything (`grub.d/43_labyrinth-start-once`); run by the desktop through pkexec, where the person at the computer may have the list and take the choice back without a password (`polkit/org.labyrinth.start-once.policy`) ([CONTRACTS.md](../../docs/CONTRACTS.md)) | `boot_keeper/once.rs`, `boot_keeper/once/grub.rs` |
| `labyrinth-hibernated` | whether writing to a disk would damage a hibernated system, for the desktop to ask before it mounts one; run through pkexec, without a password for the person at the computer (`polkit/org.labyrinth.hibernated.policy`) ([CONTRACTS.md](../../docs/CONTRACTS.md)) | `hibernated.rs` |
| `labyrinth-notify-activate` | starts the panel when a notification arrives before it is up | `small.rs` |
| `labyrinth-os-release` | the system version in `/etc/os-release`, from the scriptlet ([VERSIONING.md](../../docs/VERSIONING.md)) | `os_release.rs` |
| `ipconfig` | Windows' `ipconfig`, from `ip` and NetworkManager | `ipconfig.rs` |

Programs that take options print them with `--help` (the texts are in `src/doc`). `src/sh.rs` holds what the programs that
run other programs share: every program is started by argv, never through a shell, and files are written whole. `src/py.rs`,
`src/pyre.rs` and `src/pycompat` keep a few behaviours the programs' file formats depend on (JSON's exact bytes, string
stripping and splitting, the regular expressions' `\w`, `\d` and `\s`); `src/pycompat` is a copy of Yggdrasil's
`packages/pycompat`.

`src/boot.rs` holds what the boot programs (the keeper, the finishing step, the rollback, the rescue, `--fix-apparmor` and
`--fix-kernel-line`) share on a system that starts through systemd-boot: which boot loader a system uses, the kernel command line merged as
mkinitcpio merges it and the drop-ins in `/etc/cmdline.d`, `loader.conf`'s lines, the kernels' presets, and unified
kernel images built by its own PE writer (`src/boot/pe.rs`: labyrinth-boot-stub's stub with the sections after it, laid out as ukify
lays them out, so no binutils at run time), signed with `sbctl sign -o` when the Secure Boot keys are there, away from `/boot`.
`src/boot/initramfs.rs` looks into a start-up image: whether it is whole, and has what a start needs.
`src/boot/fat.rs` holds how the keeper, the rollback and the rescue write to `/boot`, so that a power cut at any moment leaves the
whole old file or the whole new one ([HARDENING.md](../../docs/HARDENING.md#a-power-cut-while-boot-is-written-to)).
`src/boot/placed.rs` is the list of the system's own images that were put there.
`src/sbctl/keys.rs` keeps the Secure Boot keys in a btrfs subvolume of their own, so that no snapshot has them, and gives them to the
system that a rollback makes ([HARDENING.md](../../docs/HARDENING.md#the-secure-boot-keys)).

`src/own_disk.rs` is what tells an encrypted system's own disk from others: the secret on it, what a signed image gets, and
the program `labyrinth-own-disk` that compares the two in the start-up image. That program is built without any library.

`src/hibernation.rs` is what the rescue, the rollback, the keeper's guard and `labyrinth-hibernated` share: whether a hibernated
system's image waits in its swap, looked for before anything has the system mounted read-write, and the image discarded on purpose.

`integrations/` holds the integration file that names `labyrinth-apps joined` to Agora.
`units/` holds the services, timers and path units the package installs (user and system), `hooks/` the pacman hooks, `polkit/`
the polkit action (`tests/test_hibernated.py`; `tests/test_hibernated.sh` asks its program about real file systems, as root);
the repository's `tests/test_boot_keeper.py` checks the boot keeper's units and the boot menu's two (the early one is
labyrinth-system-files', beside its mkinitcpio hook), the hook and the package lines; `tests/test_boot_menu_hook.sh` the
mkinitcpio hook that puts the boot menu's early unit in the start-up image; `tests/test_hibernate_rng.py` the unit that takes
the TPM out of the kernel's random number sources before a hibernation, which runs no program of this package.
`tests/test_kernel_modules.py` checks the four hooks of `labyrinth-kernel-modules`, their places among the other packages'
hooks, its two units and the desktop's sign.

## Building and testing

```bash
CAP="systemd-run --user --scope -q -p MemoryMax=8G -p MemorySwapMax=0"
$CAP env CARGO_BUILD_JOBS=4 nice -n 19 cargo test
cargo fmt --check && $CAP env CARGO_BUILD_JOBS=4 nice -n 19 cargo clippy --all-targets -- -D warnings
```

`cargo test` (which needs `dosfstools`) runs the unit tests in each module and the tests in `tests/` (the agent's gate and
recorder, the components, the hardware setup, the quarantine and the scan, each on made-up systems). `tests/boot_fat.rs` needs
root, for a FAT file system in an image, and does nothing without: `cargo test --test boot_fat --no-run` names its program, which
is then run as root. The repository's Python and shell tests of these programs run against the debug build, as CI does:

```bash
d=packages/tools/target/debug
LABYRINTH_CLEANUP=$d/labyrinth-install-cleanup bash tests/test_install_cleanup.sh
LABYRINTH_SARINA_ASK=$d/labyrinth-sarina-ask python3 tests/test_labyrinth_sarina_ask.py
LABYRINTH_SARINA_SPEAK=$d/labyrinth-sarina-speak python3 tests/test_sarina_speak.py
```

Formatting is `cargo fmt` with `rustfmt.toml` (140 columns); `cargo clippy --all-targets -- -D warnings` is clean, and CI
checks both.

### The gate's fuzz target

`fuzz/` (cargo-fuzz's layout, not part of the package or of `cargo test`): `fuzz_targets/agent_args.rs` gives any command line
(words split at 0 bytes) to the gate's `decide` on a made-up system and panics when anything it would do as root is outside
`src/agent/audit.rs`'s allow-list (written apart from the checks; it models journalctl's and heimdalld's option parsing). With
cargo-fuzz: `cargo fuzz run agent_args -- -dict=fuzz/agent_args.dict`. On stable Rust without cargo-fuzz:

    RUSTFLAGS="--cfg fuzzing -Cpasses=sancov-module -Cllvm-args=-sanitizer-coverage-level=4 \
      -Cllvm-args=-sanitizer-coverage-inline-8bit-counters -Cllvm-args=-sanitizer-coverage-pc-table \
      -Cllvm-args=-sanitizer-coverage-trace-compares" \
      cargo build --release --manifest-path fuzz/Cargo.toml --target x86_64-unknown-linux-gnu --target-dir target/fuzz
    mkdir -p target/fuzz/corpus
    target/fuzz/x86_64-unknown-linux-gnu/release/agent_args target/fuzz/corpus -dict=fuzz/agent_args.dict -max_len=512 -max_total_time=600

A ten-minute run gives the gate about a hundred million command lines.
