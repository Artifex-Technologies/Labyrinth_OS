# Yggdrasil

**Yggdrasil** is the desktop environment of Labyrinth OS. It lives in its own repository,
<https://github.com/Artifex-Technologies/Yggdrasil>: the compositor, the panel, Settings, Agora, Minos, the lock and login
screens, the installer and the rest are documented there ([built-in apps](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/APPS.md),
[installer](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INSTALLER.md),
[integration files](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/INTEGRATIONS.md)).

## What stays in this repository

The operating system: the ISO profile, the install steps and the first boot, what keeps the system starting after the
install (the boot menu's older versions, the rollback and the rescue; [RESCUE.md](RESCUE.md)), the boot screen's theme, the
games setup, the Sarina, Heimdall and Limbo setup, Labyrinth's own programs (`packages/tools`), the package recipes and the
package repository, and the security parts that belong to the OS rather than the desktop: the distress password's helper and
PAM module (`packages/distress`, `packages/distress-pam`; [DISTRESS_PASSWORD.md](DISTRESS_PASSWORD.md)). Settings shows the
distress password page only when that helper is installed.

## How the two fit together

- `labyrinth-publish-repo` ([PACKAGE_REPO.md](PACKAGE_REPO.md)) builds the desktop's packages from Yggdrasil's repository and
  publishes them in `[labyrinth]`; `labyrinth-publish-repo build` builds them from a checkout next to this one
  (`../Yggdrasil`, or `YGGDRASIL_DIR`).
- Labyrinth's parts plug into the desktop through the integration files in `/usr/share/yggdrasil/integrations`
  (`labyrinth-*.conf`: app rules, branding, installer, packages, recovery, report, security, update), owned by
  `labyrinth-system-files`, and `labyrinth-tools.conf`, owned by `labyrinth-tools`, which tells Agora what joined the base
  system ([CONTRACTS.md](CONTRACTS.md#integration-files-for-the-desktop)).
- **Icons:** the system's icon pack is **Liki** (`liki-icon-theme`, in the Yggdrasil repository:
  [LIKI.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/LIKI.md)).

## Process priority

Every sign-in may put its own programs back at normal priority after lowering it: nice down to 0, never below (RLIMIT_NICE
20, `/etc/security/limits.d/20-labyrinth-nice.conf`, owned by `labyrinth-system-files`). Linux's default limit, 0, lets an
account lower a program's priority but never raise it again, so the Task Manager's Efficiency mode (nice 19 and the idle disk
class) could not be switched off completely.

pam_limits applies it to the desktop's session (greetd's PAM service includes `system-login`, which includes `system-auth`)
and to the account's service manager, which starts the desktop's apps (`user@.service` has `PAMName=systemd-user`, and
`/usr/lib/pam.d/systemd-user` includes `system-auth` for its session part); `system-auth` runs `pam_limits.so` there. systemd
applies a unit's own `LimitNICE=` first and calls PAM after it, so pam_limits' value is the one that holds; a
`user@.service` drop-in would also not reach the greetd session, so there is none. A line for one user or group wins over
this one (GameMode's `@gamemode` -10). It takes effect at the next sign-in once every session of the account has ended (the
service manager starts anew).

What it opens up: a program may undo a lower priority something else gave it (a script's `nice`, a unit's `Nice=`), for
programs of the same account only and never above normal; a priority above normal still needs root. Nothing of mine relies
on an account being unable to do that: the lowered priorities in Labyrinth, Yggdrasil, Heimdall, Limbo and Sarina are their
own background jobs' (units' `Nice=` and `IOSchedulingClass=idle`, builds and scans under `nice`), courtesy to the
foreground rather than a limit on anyone. `tests/test_system_files.py` checks the file.
