# Yggdrasil

**Yggdrasil** is the desktop environment of Labyrinth OS (the OS keeps the name Labyrinth). It lives in its own repository:
<https://github.com/Artifex-Technologies/Yggdrasil>. Its README, what replaced KDE, the compositor, the lock and login screens, Settings, Minos
and the Marketplace are documented there: `docs/YGGDRASIL.md`, `docs/INDEPENDENCE.md`, `docs/COMPOSITOR.md` and the rest.

## What stays in this repository
The operating system: the ISO profile, the installer and first boot, the boot theme, the games stack, the Sarina, Heimdall and Limbo setup, the system helper scripts, the
Labyrinth package recipes, the brand icon pack, and the security parts that belong to the OS rather than the desktop: the distress password helper and its PAM module
(`packages/distress`, `packages/distress-pam`; [DISTRESS_PASSWORD.md](DISTRESS_PASSWORD.md)). Settings shows the distress password page only when that helper is installed.

## How the two fit together
- `labyrinth-publish-repo build` ([PACKAGE_REPO.md](PACKAGE_REPO.md)) builds the desktop's packages from a Yggdrasil checkout next to this repository (`../Yggdrasil`, or `YGGDRASIL_DIR`).
- LykanOS (formerly Chymaera OS; [Artifex-Technologies/LykanOS](https://github.com/Artifex-Technologies/LykanOS)) will use Labyrinth as a template (installer, boot theme, its own branding) and Yggdrasil as its desktop.
- **Process priority:** every sign-in may put its own programs back at normal priority after lowering it: nice down to 0,
  never below (RLIMIT_NICE 20, `/etc/security/limits.d/20-labyrinth-nice.conf`, owned by `labyrinth-system-files`). Linux's
  default limit, 0, lets an account lower a program's priority but never raise it again, so the Task Manager's Efficiency mode
  (nice 19 and the idle disk class) could not be switched off completely. pam_limits applies it to the desktop's session
  (greetd's PAM service includes `system-login`, which includes `system-auth`) and to the account's service manager, which
  starts the desktop's apps (`user@.service` has `PAMName=systemd-user`, and `/usr/lib/pam.d/systemd-user` includes
  `system-auth` for its session part); `system-auth` runs `pam_limits.so` there. systemd applies a unit's own `LimitNICE=`
  first and calls PAM after it, so pam_limits' value is the one that holds; a `user@.service` drop-in would also not reach the
  greetd session, so there is none. A line for one user or group wins over this one (GameMode's `@gamemode` -10). It takes
  effect at the next sign-in once every session of the account has ended (the service manager starts anew).
  What it opens up: a program may now undo a lower priority something else gave it (a script's `nice`, a unit's `Nice=`), for
  programs of the same account only and never above normal; a priority above normal still needs root. Nothing of mine relies
  on an account being unable to do that: the lowered priorities in Labyrinth, Yggdrasil, Heimdall, Limbo and Sarina are their
  own background jobs' (units' `Nice=` and `IOSchedulingClass=idle`, builds and scans under `nice`), courtesy to the foreground
  rather than a limit on anyone, and none of them lowers another program's priority as a restriction.
- **Icons:** the system's icon pack is **Liki** (`liki-icon-theme`, in the Yggdrasil repository: [LIKI.md](https://github.com/Artifex-Technologies/Yggdrasil/blob/main/docs/LIKI.md)), the same for Labyrinth and LykanOS. No KDE (Breeze) or macOS (MacTahoe) icons are used.
