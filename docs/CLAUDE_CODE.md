# Claude Code on Labyrinth OS

## Install and start

    labyrinth-claude-code          # installs it for this user (Anthropic's installer, into ~/.local/bin)
    claude                         # in a project folder; the first run opens the browser to sign in

`labyrinth-claude-code` (from labyrinth-tools) downloads Anthropic's installer (`https://claude.ai/install.sh`) whole, runs it
only when the download succeeded, and then shows what is there. `labyrinth-claude-code status` shows the installed version and
which of `git`, `rg`, `node`, `npm`, `gh`, `jq` and `ssh` are found; `labyrinth-claude-code update` runs `claude update`.
Claude Code is not in the ISO itself: it is Anthropic's, updates itself, and signs in per user.

## What it needs, and where that comes from

| Needs | Provided by |
| --- | --- |
| a terminal and a shell | Ghostty and bash (the base system) |
| `~/.local/bin` on the PATH | `/etc/profile.d/labyrinth-path.sh`, for login shells and for the desktop session (greetd reads /etc/profile when it signs you in, so a terminal started from the dock has it) |
| `git`, `curl`, `ssh`, `tar`, `python3` | the base system |
| Node.js and npm (MCP servers are started with `npx`), `jq`, the GitHub CLI (`gh`), `pip`, `fd` | the `dev` component, on in every preset except `minimal` ([COMPONENTS.md](COMPONENTS.md)) |
| `bubblewrap` and `socat` (Claude Code's sandbox) | the `dev` component |
| `gcc`, `make` | `base-devel`, which the first build from Agora or `labyrinth-apps` installs, or `sudo pacman -S base-devel` |
| `rg` (ripgrep) | not in the base system: `sudo pacman -S ripgrep` when you want it |
| a browser, to sign in | the default browser (Vivaldi unless you chose another), through `xdg-open` |
| the network | NetworkManager; the firewall only blocks incoming connections |

Credentials are kept by Claude Code in the user's home folder (`~/.claude`); no keyring service is needed.

## Things to know

- Claude Code's own files live in `~/.claude` and `~/.local/share/claude`; they are the user's, not part of the OS image.
- The `dev` component is optional (`labyrinth-apps install dev`); with only the `minimal` preset `git` is still there but Node,
  npm and the sandbox are not.
- The top bar can show Claude's usage limits with the `agent-usage` component, which asks Anthropic with Claude Code's own
  sign-in ([PHONE_HOME.md](PHONE_HOME.md)).
