# The engineering agent's own account (Claude) and Heimdall's maintenance window

The engineering agent (Claude Code) works on a Labyrinth system under my instructions, through an account of its own,
`claude-agent`. Its actions can be told apart from mine and Sarina's, it never needs my password, and as root it can do
only what a gate checks, each session recorded where it cannot reach. Heimdall watches it like everything else.

Four programs in `labyrinth-tools` (packages/tools) do this:

| Program | Source | What it does |
| --- | --- | --- |
| `labyrinth-agent-setup` | `src/agent_setup.rs` | makes the accounts and writes the sudo rules, `claude-sudo` and the audit rule |
| `labyrinth-agent` | `src/agent.rs` | the gate: the root actions the agent may take without me, each one checked |
| `labyrinth-agent-rec` | `src/agent_rec.rs` | the recorder of the agent's root sessions, the one program its sudo rule names |
| `labyrinth-agent-window` | `src/agent_window.rs` | opens a broader list for a few hours, with my password |

## Setting it up

```sh
sudo labyrinth-agent-setup --owner USER [--agent NAME] [--owner-login]
sudo labyrinth-agent-setup --remove
```

Run as root; running it again brings an older setup to this one. It:

- makes the agent's account (default `claude-agent`, at most 26 characters), a normal user with a locked password. An
  account below uid 1000, root or the owner's own is refused;
- makes `claude-agent-rules`, a system account with no home, no shell and a locked password, that no rule lets anyone
  become. The agent's real rules are written for it;
- writes `/etc/sudoers.d/50-labyrinth-agent` (checked by `visudo` under a name sudo skips, then renamed into place). It lets
  the agent run one program as root without a password, the recorder `/usr/bin/labyrinth-agent-rec`; the rules account may
  run the gate, `/usr/bin/labyrinth-agent`. It also lets me become the agent; with `--owner-login`, only after my password
  (once per terminal, kept 12 hours), so a program running as me cannot use the agent's rights while I have not typed it. My
  own `sudo` asks again after its usual quarter of an hour; each use of the agent starts that quarter anew in its terminal,
  because sudo keeps one record for both. A setup from before 2026-12-23 kept the 12 hours for my own `sudo` too: running
  the command again ends that;
- installs `/usr/local/bin/claude-sudo`: `claude-sudo CMD...` is `sudo -n -u claude-agent sudo -n
  /usr/bin/labyrinth-agent-rec -- CMD...` (privileged, but as the agent, and recorded);
- writes `/etc/audit/rules.d/50-labyrinth-agent.rules`, enables auditd and loads the rules (`augenrules --load`);
- adds me and the agent to Heimdall's `maintenance_actors` in `/etc/heimdall/config.json`.

`--remove` takes away the sudo rules, `claude-sudo` and the audit rule; the accounts and auditd stay.

## What the agent may do as root: the gate

`labyrinth-agent` runs the programs it starts from `/usr/bin` only, with a fixed environment (sudo's own variables, no
others), and writes every action to the journal (tag `labyrinth-agent`), where Heimdall reads it.

| Action | What is allowed |
| --- | --- |
| `pkg-install FILE...` | packages built here, with the ecosystem's names only (`yggdrasil-*`, `labyrinth-*`, `heimdall*`, `sarina*`, `limbo*`, `liki-*`, `agora*`). Each file is read as the calling account, copied into a folder only root may enter (`/var/cache/labyrinth-agent`), checked there and installed from there; a 15-minute Heimdall maintenance window opens first |
| `pkg-add NAME...` | packages from the signed official repositories; never remote-access tools, tunnels or servers (`openssh`, `tailscale`, VNC and RDP servers, `samba` and more), also not as a dependency: what pacman would install is checked |
| `service ACTION [UNIT...]` | start, stop, restart, reload, status, is-active, enable, disable, enable-now, disable-now, user-enable, user-disable, daemon-reload, for the ecosystem's units (and `ollama`). Heimdall can be started and restarted, never stopped or disabled; the window's units are mine |
| `logs ARGS...` | `journalctl` with read-only options only |
| `maintenance on\|off\|status` | Heimdall's maintenance window (below) |
| `limbo up\|down\|doctor\|status` | Limbo test runs, with manifests under `/var/lib/limbo/build-agent` or `/etc/limbo/validation` that are root's alone (the file and every folder above it owned by root and writable by root only) |
| `rollback list\|status\|dry-run N`, `firewall-status` | read-only |
| `deploy SRC DEST` | one file into a user-side place of the desktop (`/usr/bin/yggdrasil-*`, `/usr/share/yggdrasil`, `/usr/share/labyrinth`, icons, `.desktop` files, `/etc/yggdrasil/*.json` and `*.conf`), the source read as the calling account |

`deploy` never writes a program root is told to run (one named in a system unit or its drop-ins, a pacman hook, a udev rule,
a polkit action or `sudoers.d`), the graphics card unlock's support table (`/usr/share/yggdrasil/gpu-unlock`,
[GPU_UNLOCK.md](GPU_UNLOCK.md)) or the optional apps' build recipes (`/usr/share/labyrinth/pkgbuilds`), and never a setting
Settings changes only with my password: the fans and pumps, the graphics card fan, the power limits, the tuning
(`/etc/yggdrasil/case-fans.json`, `gpu-fan.json`, `power-limits.json`, `tuning.json`) and the protected accounts and packages.

## The recorder

sudo-rs records no session ([RUST_BASE.md](RUST_BASE.md)), so `labyrinth-agent-rec` does. For each command it looks the
program up on sudo's path (`/usr/local/sbin`, `/usr/local/bin`, `/usr/bin`) and asks sudo itself whether the rules account
may run exactly that command line (`sudo -n -l -U claude-agent-rules -- /ABS/CMD ARGS...`). Refused: one line to the agent,
one in the journal, nothing runs. Allowed: it runs the command with no shell, in a session of its own, and copies its input,
output and errors through to the agent and into the record as they flow. SIGINT, SIGTERM and SIGHUP are passed on, and the
exit code is the command's.

What a session leaves, all written by root where only root may read:

- `/var/log/labyrinth-agent/ID.jsonl` (the folder 0700, the file 0600; ID is the start in UTC to the millisecond and the
  recorder's pid). JSON lines: a header (start, invoker, uid, folder, the command as typed and as found, the login uid, the
  audit session), the data (`{"t": ms since the start, "s": "in"|"out"|"err", "b64": ...}`, byte for byte), and a footer
  (end, exit code, the bytes of each stream, whether it was cut). At most 64 MiB of data is recorded per session; what
  comes after still passes through and the footer says `truncated`.
- Two journal lines, tag `labyrinth-agent-rec`, facility auth: the session and its command at the start, and at the end the
  exit code and the SHA-256 of the finished record. A record changed afterwards no longer matches its line.
- The kernel audit log: the recorder sets each session's login uid to the agent's, and the audit rule logs every `execve`
  and `execveat` (64- and 32-bit) with that login uid under the key `labyrinth-agent`: everything the session starts, also
  what those programs start in turn.

How I read them (as myself, with my password; the agent is refused):

```sh
sudo labyrinth-agent-rec list [N]              # the last N sessions, newest first: id, start, who, exit code, command
sudo labyrinth-agent-rec replay ID             # the output and errors again, with their timing (--fast: at once; --input: what was typed too)
journalctl -t labyrinth-agent-rec              # the start and end lines (the record's SHA-256: sudo sha256sum /var/log/labyrinth-agent/ID.jsonl)
journalctl -t sudo                             # every sudo use, with the user, the command and the folder
sudo ausearch -k labyrinth-agent -i            # every program the agent's root sessions started
```

## The window

```sh
sudo labyrinth-agent-window HOURS    # 1 to 12
sudo labyrinth-agent-window --status
sudo labyrinth-agent-window --close
```

Anything beyond the gate needs me. The window writes `/etc/sudoers.d/51-labyrinth-agent-window` for the rules account:
`pacman`, `systemctl`, `journalctl`, `loginctl`, `systemd-run`, `heimdalld maintenance`, `limbo`, `ufw`, `labyrinth-*`,
`install`, `mkdir`, `chown` and `chmod` as root. A timer (`labyrinth-agent-window-close`) removes it when the hours are up;
if the timer cannot be set, the window is not opened. Opening and closing are journal lines (tag `labyrinth-agent`,
priority warning).

## Heimdall's maintenance window

`sudo heimdalld maintenance on --for 2h --reason "why"`, `off`, `status` (or the gate's `maintenance`). At most 4 hours, a
reason is required, root only, and only the users in `maintenance_actors` (empty: any root user). While a window is open,
findings from file-integrity, resource-pressure, baseline-drift, network-exposure and connection-watch are written as info
with "[maintenance: reason]" in front (`maintenance_soften` in `/etc/heimdall/config.json`). Never softened: firm findings,
prompt injection, credentials, hidden characters, escalation, session bursts, and everything about Limbo guests. Opening a
window is itself a warning-level alert (who, why, until when), so I always see it.

Heimdall's file-integrity check is package-aware: a changed watched file that matches what its package shipped (the SHA-256
in the package's mtree) is info, "a package update"; a package-owned file that differs, or a file no package owns, is
critical.

## Why this design

- Not an exemption: Heimdall's content checks apply to the agent as to everyone, and the log keeps every softened alert.
- A window ends by itself, is capped, needs a reason, and announces itself.
- A separate account: sudo's log says who did what, and my password is never shared with the agent.

## How it is tested

`cargo test` in `packages/tools`, which CI's `checks` workflow runs on every pull request:

- `src/agent/tests.rs`: the gate's decisions (`decide`) on a made-up system, for every action and its refusals; each
  result is checked against an allow-list of its own (`src/agent/audit.rs`). The fuzz target `fuzz/fuzz_targets/agent_args.rs`
  sends any command line through the same check.
- `src/agent_rec/tests.rs`: the recorder's sessions on stand-ins (the record, the journal lines, the refusals, signals,
  the size limit).
- `agent_setup.rs` and `agent_window.rs`: the sudoers text, name checks, Heimdall's `maintenance_actors`, the window's
  hours and timer.
- `tests/agent.rs` and `tests/agent_rec.rs`: the programs run for real where that is harmless (the help, the refusal when
  not root, the refusals before anything is recorded).

## Known limitations

- With the window open the agent can run `pacman`, `install` and `systemd-run` as root, which is root in effect; it could
  then reach the records and the audit log too. The journal lines and the audit log make that visible after the fact; they
  do not make it impossible. With the gate alone, the agent cannot reach either.
- Installing a package the agent built runs that package's code as root: the gate makes it deliberate and visible, not
  impossible.
- A recorded command never has a terminal, also when the agent's input is one (it runs in a session of its own with pipes):
  programs that ask on `/dev/tty` cannot, and colours and progress bars are off. The record holds the output as the command
  wrote it, not a terminal's screen.
