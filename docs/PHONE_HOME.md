# What Labyrinth OS talks to

Every host an installed Labyrinth system contacts by itself, and why. Grouped by program and by the organisation behind the
address; no address, network name or account is written here.

## How the list was checked

Two ways:

- **The code.** The programs on the image were read for the addresses they name (Labyrinth's tools, Yggdrasil, Heimdall,
  Sarina) and for when they use them, and the packages' own defaults were checked where they connect (NetworkManager's
  connectivity check, the time servers, ClamAV's updates).
- **What actually happened.** A week of Heimdall's connection record on my own PC in daily use (games, coding, browsing).
  Heimdall's `connection-watch` notes each program's first connection to each destination, with the destination's
  organisation from its offline databases. Read with `sudo journalctl -u heimdall --since -7days -o cat | grep connection-watch`,
  then counted by program and organisation.

## What the system itself starts

| Program | Talks to | Why, and when |
| --- | --- | --- |
| pacman, Agora's updates, Settings > General > Software Update | Arch and CachyOS mirrors, GitHub (Labyrinth's package repository) | Updates, when they are checked or installed: Agora checks at its start and every half hour while it is open, the Software Update page when it is opened (at most every 15 minutes). Paused updates are not checked. |
| Agora | the AUR (`aur.archlinux.org`, through yay) and the makers' download sites; Flathub (`flathub.org`) | AUR apps' updates and builds. App pages' descriptions and pictures from Flathub only after the person says yes to loading them (asked once). |
| `labyrinth-first-components`, Yggdrasil's device offers | the same repositories | Only to install what was chosen in the installer, or what the person clicked Install for. |
| NetworkManager | Arch's connectivity check (`ping.archlinux.org`, Arch's default setting) | Whether the internet is reachable; the first-login installs and the device offers wait for it. |
| systemd-timesyncd | the time servers systemd is built with (Arch's NTP pool) | The clock, while Settings > General > Date & Time > "Set time automatically" is on. |
| `yggdrasil-weather` (component `weather`) | Open-Meteo, NOAA's aviationweather.gov (measured temperatures from nearby airports); beaconDB | The weather in the bar and Fylgja, recorded hourly, and every 10 minutes the rain warning, for the place chosen. beaconDB only when the place is found automatically: it gets nothing but the request itself and places the IP address it comes from (no Wi-Fi networks, no hardware IDs); nothing is asked while a VPN is on. |
| Settings > Date & Time, "Set time zone automatically" | beaconDB, the same way | Off by default; when on, every 3 hours. |
| Fylgja's speed test | Cloudflare (`speed.cloudflare.com`) | Only when "Run speed test" is pressed. |
| Settings > General > Software Update > Firmware (component `firmware-updates`) | the Linux Vendor Firmware Service (LVFS) | Only when Refresh or Update is pressed there. |
| Heimdall's `heimdall-intel-update` and `heimdall-dns-blocklist` (component `heimdall`) | the threat lists (Spamhaus, FireHOL, Emerging Threats), Arch's security tracker, Labyrinth's own security bulletins (GitHub), osv.dev's kernel records, CISA's known-exploited list, an IP database (DB-IP Lite, or IPinfo Lite with your own token), the DNS block lists (HaGeZi on GitHub, the URLhaus filter on GitLab Pages) | Downloads only, about once a day (the kernel records weekly, the IP database monthly); nothing about the computer is sent. heimdalld itself never connects off the computer. |
| ClamAV's `freshclam` (component `heimdall`) | ClamAV's signature mirrors | Signature updates, once a day. |
| Sarina (component `sarina`) | only the model server on this computer | Sarina's own connections never leave the computer; Heimdall makes any that does a critical alert. Ollama's model registry only when a model is pulled (Sarina asks first), and Sarina's voice setup downloads its pinned Piper packages and voice files when it is run. |
| Cloud Storage (Settings, Minos) | the provider of each drive added (Google, Microsoft, Dropbox, Box, Proton, a WebDAV server) | Only for a drive the person added. |
| Agent usage (component `agent-usage`) | Anthropic (`api.anthropic.com`) | Claude's usage limits for the top bar, with Claude Code's own sign-in; nothing without that component. |

Not seen in the week, and not in the code: any telemetry from the desktop's own programs.

## What programs the person starts talk to

From the connection record:

| Program | Organisations seen | Note |
| --- | --- | --- |
| Vivaldi | Google, Cloudflare, Amazon, others | Websites, plus Google's Safe Browsing and component updates. The image sets Vivaldi's privacy policies (below). |
| Steam, its web helper, games | Valve, Akamai (Valve's content network), Google, Amazon, EA | Store, downloads, game servers. |
| VS Code, GitHub Copilot, `gh`, `cargo`, `git` | Microsoft, GitHub, Fastly | Extensions, Copilot, code hosting. |
| Claude Code | Anthropic (on Amazon and Cloudflare) | The assistant I work with. |

## Vivaldi's privacy defaults

`/etc/vivaldi/policies/managed/labyrinth-privacy.json`, locked, each one only sends less: no usage metrics
(`MetricsReportingEnabled`), no URL-keyed data collection, no Google spelling service (Labyrinth's own spell check is local), no
Google error-page suggestions, none of the Privacy Sandbox ad features. `/etc/vivaldi/policies/recommended/labyrinth-privacy.json`,
defaults the person can change in Vivaldi's settings: no prefetching of pages before they are opened, and WebRTC never shows
websites the computer's local addresses. Vivaldi says "managed by your organisation" because of the locked file.
`tests/test_vivaldi_policies.py` checks that the two files hold exactly these policies and nothing else.

Not set by policy: Vivaldi's own anonymous usage ping (a Vivaldi setting, not a Chromium policy; Settings > Privacy in Vivaldi),
and Safe Browsing (a security feature; left on).

## Known limitations

- Heimdall records TCP only. DNS lookups, the clock (NTP) and QUIC (HTTP/3 over UDP, which browsers use a lot) do not appear in
  the connection record, so Vivaldi's and Google's share above is low, and a program's later connections to a place it
  already used are not counted again.
- The record is from a computer in use, not a capture of a fresh install sitting idle, so a connection made only on first
  boot or only after a long idle may be missing from it.
- DNS is not encrypted: names are looked up in plain text through the network's resolver. There is no tracker blocking;
  Heimdall's DNS block list covers malware, phishing and scam domains.
