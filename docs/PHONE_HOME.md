# What Labyrinth OS talks to

Every host an installed Labyrinth system contacts by itself, and why. Grouped by program and by the organisation behind the
address; no address, network name or account is written here.

## How the list was checked

Three ways:

- **The code.** The programs on the image were read for the addresses they name (Labyrinth's tools, Yggdrasil, Heimdall,
  Sarina) and for when they use them, and the packages' own defaults were checked where they connect (NetworkManager's
  connectivity check, the time servers, ClamAV's updates).
- **What actually happened.** A week of Heimdall's connection record on my own PC in daily use (games, coding, browsing).
  Heimdall's `connection-watch` notes each program's first connection to each destination, with the destination's
  organisation from its offline databases. Read with `sudo journalctl -u heimdall --since -7days -o cat | grep connection-watch`,
  then counted by program and organisation.
- **A fresh install that nobody touches.** A build of 2026-12-25 (1.1.0 and what came after it) with Sarina, Heimdall and Steam,
  installed in a VM. Everything its network card sent and received was recorded from the power-on: ten minutes at the login screen
  and ten on the desktop, twice. A trace in the kernel named the program and service behind each packet.

## What the system itself starts

| Program | Talks to | Why, and when |
| --- | --- | --- |
| pacman, Agora's updates, Settings > General > Software update | Arch and CachyOS mirrors, GitHub (Labyrinth's package repository) | Updates, when they are checked or installed: Agora checks at its start and every half hour while it is open, the Software update page when it is opened (at most every 15 minutes). Paused updates are not checked. |
| Agora | the AUR (`aur.archlinux.org`, through yay) and the makers' download sites; Flathub (`flathub.org`) | AUR apps' updates and builds. App pages' descriptions and pictures from Flathub only after the person says yes to loading them (asked once). |
| `labyrinth-first-components`, `labyrinth-stable-driver`, Yggdrasil's device offers | the same repositories | Only to install what was chosen in the installer, or what the person clicked for. |
| NetworkManager | Arch's connectivity check (`ping.archlinux.org`, Arch's default setting) | Whether the internet is reachable, asked at the start and every five minutes, over IPv4 and IPv6 (with Heimdall, on a Wi-Fi network that is not marked as home, only when connecting); the first-login installs and the device offers wait for it. |
| systemd-timesyncd | the time servers systemd is built with (Arch's NTP pool) | The clock, while Settings > General > Date & time > "Set time automatically" is on. New installs have it on; it was off on those up to 1.1.0, where `labyrinth-selfcheck` says so. |
| avahi | the local network only (multicast DNS) | Finds printers and other devices on the network. It also tells that network the computer's name and addresses, at the start and when either changes. |
| Heimdall's `heimdall-lan-scan` (component `heimdall`) | the devices on the local network | Every 5 minutes, only on a network marked as home: which devices are there. |
| `archlinux-keyring-wkd-sync` (Arch's) | `archlinux.org` | Once a week: renewed keys of the people who sign Arch's packages. |
| `yggdrasil-weather` (component `weather`) | Open-Meteo, NOAA's aviationweather.gov (measured temperatures from nearby airports); beaconDB; NOAA's Space Weather Prediction Center; one national weather service for official warnings: the National Weather Service (api.weather.gov), Environment Canada (api.weather.gc.ca), Deutscher Wetterdienst (maps.dwd.de) or GeoSphere Austria (warnungen.zamg.at) | The weather in the bar and Fylgja, recorded hourly, and every 10 minutes the rain warning, for the place chosen. beaconDB only when the place is found automatically: it gets nothing but the request itself and places the IP address it comes from (no Wi-Fi networks, no hardware IDs); nothing is asked while a VPN is on. The Space Weather Prediction Center only while the Kp index is switched on (off by default): one file that is the same for everybody, no place is sent. For official warnings, every 10 minutes, the service of the country that the place is in: the United States, Canada, Germany or Austria. It gets the place, rounded to about a kilometer. Near the border between the United States and Canada both may be asked; close to Germany's and Austria's borders, and elsewhere, none is. Settings > General > Weather turns the warnings off, and then none is asked. |
| Settings > General > Date & time, "Set time zone automatically" | beaconDB, the same way | Off by default; when on, every 3 hours. |
| Fylgja's speed test | Cloudflare (`speed.cloudflare.com`) | Only when "Run speed test" is pressed. |
| Settings > General > Software update > Firmware (component `firmware-updates`) | the Linux Vendor Firmware Service (LVFS) | Only when Refresh or Update is pressed there. |
| Heimdall's `heimdall-intel-update` and `heimdall-dns-blocklist` (component `heimdall`) | the threat lists (Spamhaus, FireHOL, Emerging Threats), Arch's security tracker, Labyrinth's own security bulletins (GitHub), osv.dev's kernel records, CISA's known-exploited list, an IP database (DB-IP Lite, or IPinfo Lite with your own token), the DNS block lists (HaGeZi on GitHub, the URLhaus filter on GitLab Pages) | Downloads only, about once a day (the kernel records weekly, the IP database monthly); nothing about the computer is sent. heimdalld itself never connects off the computer. |
| ClamAV's `freshclam` (component `heimdall`) | ClamAV's signature mirrors | Signature updates, once a day. |
| Sarina (component `sarina`) | only the model server on this computer | Sarina's own connections never leave the computer; Heimdall makes any that does a critical alert. Ollama's model registry only when a model is pulled (Sarina asks first), and Sarina's voice setup downloads its pinned Piper packages and voice files when it is run. |
| Cloud storage (Settings, Minos) | the provider of each drive added (Google, Microsoft, Dropbox, Box, Proton, a WebDAV server) | Only for a drive the person added. |
| Agent usage (component `agent-usage`) | Anthropic (`api.anthropic.com`) | Claude's usage limits for the top bar, with Claude Code's own sign-in; nothing without that component. |

**The idle install.** In the first twenty minutes there was only: the network's own housekeeping (DHCP and IPv6's), avahi's
announcements, and NetworkManager's connectivity check with the DNS lookup of its address. After the second start the same, and
Heimdall's DNS block list from its two sources, with a lookup of `archlinux.org` to see that names still resolve after it. Nothing else
left the computer.

The rest of the table comes later or not by itself: the signatures and threat lists within the first hours, the keys within two
weeks, the weather once a place is chosen.

Not seen in the week or in the recordings, and not in the code: any telemetry from the desktop's own programs.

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

- The week's record has TCP connections only, each program's first one to a place. QUIC (HTTP/3 over UDP, which browsers use a lot)
  is not in it, so Vivaldi's and Google's share above is low.
- The recordings are of a VM: no Wi-Fi, no Bluetooth, no graphics card of a maker's, and twenty minutes each.
- Without Heimdall, each connection tells the network's router the computer's name (in the DHCP request). Heimdall holds the name back,
  since its version of 2026-12-30 from the first connection on (read when NetworkManager starts the next time). A network trusted with
  `--real-address` gets it.
- DNS is not encrypted: names are looked up in plain text through the network's resolver. There is no tracker blocking;
  Heimdall's DNS block list covers malware, phishing and scam domains.
