# REA and Ghidra: reverse engineering in a sandbox

REA (`rea-agents` on npm, [morluto/rea](https://github.com/morluto/rea), MIT) is a reverse-engineering toolkit for AI
agents: a command-line program that drives a decompiler (the NSA's Ghidra) and inspectors for ELF, PE and Mach-O files,
Go and Rust programs, firmware images, APKs and packet captures. Labyrinth runs it only inside `labyrinth-rea`'s sandbox,
for files that may be hostile: malware samples, drivers, firmware. Two users rely on it:

- **Sarina's `reverse_engineer` tool**, which reads a file when I ask Sarina what it does.
- **Heimdall's immunity analysis**, which lends Sarina a held file and keeps Sarina's reading of it with the file (Heimdall's
  `docs/IMMUNITY.md`, "Sarina's analysis"). Drivers and new malware have no write-ups; reading what they do is how a
  signature, a detection rule or a block gets written.

Both programs are in `labyrinth-tools` (`packages/tools/src/rea.rs`).

## Setting it up

The packages it needs come with Sarina (the `sarina` component: `jdk21-openjdk`, `nodejs`, `npm`, `bubblewrap`; `objdump`
comes with every install, in `binutils`); without Sarina, the `reverse-engineering` component installs the same ones. Then,
once, as yourself (no root):

```sh
labyrinth-rea-setup            # REA and Ghidra into ~/.local/share/labyrinth/apps (about 700 MB)
labyrinth-rea-setup --check    # what is installed: REA, Ghidra, Java
```

- **REA** 6.5.0, pinned, from npm into `~/.local/share/labyrinth/apps/rea`, with `--ignore-scripts` (none of its packages'
  install code runs) and without its optional native add-ons. REA's own `rea setup`, which edits other AI tools'
  configuration files, is never run.
- **Ghidra** 12.1.4 from its GitHub release into `~/.local/share/labyrinth/apps/ghidra`. The download's SHA-256 is checked
  against the pinned one before anything is unpacked; a mismatch installs nothing.
- `REA_VERSION`, `GHIDRA_TAG`, `GHIDRA_ZIP` and `GHIDRA_SHA256` override the pins. Each is checked first: a version must be
  `1.2.3` (not a URL or a file), the tag and file name plain names, the hash 64 hex digits.

## The sandbox: `labyrinth-rea`

```sh
labyrinth-rea analyze /samples/driver.sys      # any REA command, on a file in ~/Documents/Samples
labyrinth-rea --exec sh                        # a shell inside the same sandbox, to look around when something fails
```

| Option | What it does |
| --- | --- |
| `--samples DIR` | the files to analyse, seen read-only as `/samples` (default `~/Documents/Samples`, made if missing) |
| `--work DIR` | the only writable place (REA's results, Ghidra's cache), seen as `/work` (default `~/.local/share/labyrinth/rea-work`) |
| `--exec CMD...` | run CMD in the sandbox instead of REA |
| `--net` | allow the network (off by default; analysing a file never needs it) |

What the sandbox (bubblewrap) is: every namespace unshared, so no network; no access to the home folder, other files or the
desktop; a read-only `/usr`; a private `/tmp` and an empty home inside `/work`; its own session; killed with its parent.
REA and Ghidra are mounted read-only at `/opt/rea` and `/opt/ghidra`. The malware scan's quarantine
(`~/.local/share/labyrinth/quarantine`) is visible read-only as `/quarantine`, so what was caught can be examined in place.

What it is not: a virtual machine. REA's runtime features (running a program under a debugger) would run the sample on this
kernel. A sample that might attack the kernel belongs in a disposable Limbo guest.

## Sarina's `reverse_engineer` tool

On when `SARINA_REVERSE=on` is in `~/.config/labyrinth/sarina.env` (for Sarina's service account, in `/etc/sarina/service.env`)
and `labyrinth-rea` is installed. It runs REA through `labyrinth-rea`, so everything above applies.

- **Static commands only:** `analyze`, `functions`, `function`, `decompile`, `xrefs`, `search`, `search-bytes`,
  `network-map` (addresses and host names inside the program, offline), `similar` (below) and the `inspect-*` family
  (binary layout, firmware regions, Go and Rust build data, PE resources, signatures, objdump). The debugger, capture and
  device commands are not offered.
- **Only two folders:** a path outside the analysis folder (`~/Documents/Samples`) and the quarantine is refused.
  `stage_binary` copies an installed program into the analysis folder, read-only, when Sarina needs to look at one.
- **Evidence only:** every result ends with a reminder to say nothing about the program that is not in the output, and to
  decompile a function before explaining what it checks.
- **Rules are drafts:** a YARA rule Sarina writes (`draft_yara_rule`) goes to Heimdall as a draft, inactive until I test and
  approve it.
- An analysis may take up to 6 minutes; Ghidra needs a few seconds for a tiny program and minutes for a large driver.

## Similar programs (Ghidra BSim)

Every program Sarina analyses with `similar` goes into a similarity library, so a new file can be matched against the ones
before it: "shares three functions with sample X at 1.000". The library is a local BSim database (H2: one file, no server,
nothing on the network) at `~/.local/share/labyrinth/rea-work/bsim/library.mv.db`, seen in the sandbox as
`/work/bsim/library.mv.db`; Sarina's service account has its own under `/var/lib/sarina/.local/share/labyrinth/rea-work/bsim`.
It is made once, with Ghidra's own command, inside the sandbox (run as the account whose library it is):

```sh
labyrinth-rea --exec sh -c 'mkdir -p /work/bsim && GHIDRA_MAXMEM=1G /opt/ghidra/support/bsim createdatabase file:/work/bsim/library medium_nosize'
```

`medium_nosize` lets 32-bit code match 64-bit code. Without the library, `similar` runs nothing. With it, `similar` runs
Ghidra's headless analyzer in the same sandbox: the file is imported read-only into a throwaway project and analysed (never
run), and Sarina's Ghidra script (`LabyrinthBSim.java`, on Ghidra's BSim API) compares its functions with the library before
adding them. The report lists the closest programs (how many of this file's functions match, the best similarity, the
total significance) and the closest function pairs, bounded; start-up code every C program has (`_start`, the constructor
and destructor stubs) is not compared. Names in the report come from earlier files and are untrusted, and a match says code
is shared (a common library matches too), not that two files are one family. When Sarina's service account has a library,
Heimdall's request asks for `similar` too (Heimdall's `docs/IMMUNITY.md`, "Similar programs").

Tested on made-up programs: two that share three functions matched at 1.000, an unrelated one matched nothing, a stripped
copy matched by its code alone, and an `-O2` rebuild matched at 0.70 to 0.78, in about 9 seconds each.

## Known limitations

- No Hopper, IDA or JEB providers (they are commercial).
- `functions` needs a symbol table: for a stripped program use `search` and `xrefs`.
- The sandbox is not a virtual machine (above).
