# Hardware: what Labyrinth OS does with particular machines

One section per kind of machine I test on: which parts of the system and which optional components cover it, and the
firmware (BIOS) settings it needs.

Device software is never on the ISO (it stays small): the installer's **Optional software** page ticks what fits the machine and
installs it at the first login, online; Agora has the same components afterwards. See [COMPONENTS.md](COMPONENTS.md).

## Desktop: Intel Core i9-9900K with an NVIDIA GeForce RTX 2080 Ti

A desktop with a 9th-gen Intel processor, an RTX 2080 Ti (Turing) driving the screens, and a Corsair Commander Pro for the
case fans and pump.

| Part | How | Where |
| --- | --- | --- |
| Graphics | NVIDIA's open kernel modules, prebuilt for both kernels (`linux-cachyos-nvidia-open`, `linux-cachyos-lts-nvidia-open`: no headers or DKMS), `nvidia-utils` | on the ISO |
| Sleep | With an NVIDIA card, `labyrinth-hardware-setup` enables NVIDIA's suspend, hibernate and resume services and keeps the card's memory across a suspend (`NVreg_PreserveVideoMemoryAllocations=1`); a swapped card is noticed at the next start | labyrinth-tools |
| Card power | Settings > Power, with Developer options on: each power mode's power limit for the card, within what it allows (nothing raises it above the card's maximum) | Yggdrasil |
| Tensor-rate unlock | Settings > Power, with Developer options on, on a card in the support table: [GPU_UNLOCK.md](GPU_UNLOCK.md) | Yggdrasil |
| Fans and pump | Settings > Power > Cooling: each port of the Commander Pro is a pump (one speed) or a fan that follows the processor's and the card's temperatures | Yggdrasil |

## ThinkPad X1 Yoga Gen 8 (2-in-1)

13th-gen Intel Core with Iris Xe graphics, 14-inch touchscreen with a Wacom pen, TrackPoint and touchpad, fingerprint reader in
the power button, Intel AX211 Wi-Fi 6E and Bluetooth, accelerometer for tablet mode.

### Firmware (BIOS) settings

| Setting | Value | Why |
| --- | --- | --- |
| Secure Boot | **Off** for the stick, its keys cleared (setup mode); on after the first start | The stick is not signed with a key the firmware knows. With the keys cleared the installer sets Secure Boot up with its own ([INSTALLER.md](INSTALLER.md#secure-boot)); the fingerprint reader needs it. |
| Intel AMT | **Disabled** | Remote management in the chipset that works below the operating system; nothing here uses it, and it is attack surface. |
| Sleep state | Linux / s2idle (the default on this generation) | `cat /sys/power/mem_sleep` shows `[s2idle]`. |

### What the system has for it

| Part | How | Where |
| --- | --- | --- |
| Graphics | Mesa (`vulkan-intel`, `intel-media-driver` for video decoding) | on the ISO |
| Wi-Fi and Bluetooth (AX211) | `iwlwifi` firmware in `linux-firmware`, NetworkManager, BlueZ | on the ISO |
| Sound | `sof-firmware` and `alsa-ucm-conf` (Intel's audio DSP) | on the ISO |
| Battery | Top bar battery; Settings > Battery: charge, history, health and the charge limit (60, 80, 90 or 100 %) | Yggdrasil |
| Power modes | power-profiles-daemon switches the ThinkPad's platform profile (DYTC: the firmware's own cooling and power limits) and the processor's energy preference | on the ISO |
| Fans and temperature | Run by the firmware; Settings > Power > Cooling shows the fan speed, the processor's temperature and the firmware's profile, read only | Yggdrasil |
| thermald | **Not used on this laptop.** Its own code refuses to run on ThinkPads with `/sys/devices/platform/thinkpad_acpi/dytc_lapmode` ("Some Lenovo machines have in-firmware thermal management, avoid having two entities trying to manage things"), so the installer does not tick it here. On other Intel laptops it is the `thermald` component, ticked automatically; it reads power-profiles-daemon's mode as its "power slider", so the two work together. | component `thermald` |
| TrackPoint and touchpad | The TrackPoint scrolls while its middle button is held; touchpads tap to click and scroll naturally | Yggdrasil (compositor) |
| Lid | Closed with another screen on, the panel is switched off and its windows move over; closed with no other screen, the laptop suspends | Yggdrasil (compositor) |
| Screen scale | A laptop's own screen (eDP) gets a default scale for its size and resolution unless Settings > Displays sets one | Yggdrasil (compositor) |
| Touchscreen and pen | Mapped to the built-in screen (Wacom HID digitiser), so an external monitor does not stretch them | Yggdrasil (compositor) |
| Tablet mode and rotation | Folding the screen back flips the tablet-mode switch (thinkpad_acpi's "ThinkPad Extra Buttons"); `/usr/lib/yggdrasil/tablet` then turns the screen with the accelerometer (iio-sensor-proxy, on the ISO), the touchscreen and pen with it, and shows the on-screen keyboard while no keyboard is plugged in. Settings > Displays > Tablet mode: Lock rotation, On-screen keyboard. | Yggdrasil |
| On-screen keyboard | wvkbd from the AUR | component `on-screen-keyboard`, ticked when the computer has a tablet-mode switch |
| Fingerprint reader | fprintd + libfprint; Settings > Users > Fingerprint: add a finger, remove them, **Use for sudo** (below) | component `fingerprint`, ticked when a reader libfprint supports is plugged in; offered only with an encrypted disk and Secure Boot set up |
| Firmware updates | fwupd, not on the ISO: the installer offers it under Devices, ticked on a laptop, with a Thunderbolt controller, or with a fingerprint reader fwupd updates; Agora has it too. ThinkPads get BIOS, Thunderbolt and fingerprint-reader firmware from LVFS. Settings > General > Software Update > Firmware lists the updates and installs one at a time (no restart by itself); Refresh fetches LVFS's list, only when pressed. | component `firmware-updates` |

### The fingerprint reader

The X1 Yoga Gen 8's reader is a USB device from Synaptics (`06cb`) or Goodix (`27c6`). Both vendors also make readers
libfprint cannot drive, so the installer ticks the component by the exact device: the list in `installer-extras.json` is
every USB reader libfprint 1.94.100 supports (its udev hwdb, the "Known unsupported devices" section left out). Readers on
SPI (some Elan ones) are not in that list; they are added from Agora.

A fingerprint is only as safe as the system that checks it, so Settings > Users > Fingerprint lets a finger be added, and
sudo take one, only while Secure Boot is on and the system disk is encrypted; until then the row says which is missing. The
installer sets both up ([INSTALLER.md](INSTALLER.md#secure-boot)); `tests/test_install_system.py` keeps its offer of the
component together with its Secure Boot switch. Removing fingers and turning sudo's use off always work.

Installing fprintd changes nothing in PAM. **Use for sudo** (off until I turn it on, an administrator's password to change)
adds exactly two lines at the top of `/etc/pam.d/sudo` (a marker and `auth sufficient pam_fprintd.so`) through a root
helper; turning it off removes exactly those two lines. "sufficient" means a finger lets sudo in and no finger falls through
to the password, so it cannot lock anyone out. `/etc/pam.d/sudo` is a backup file of the sudo package, so an update keeps
the change (a `.pacnew` appears if the package's own copy changes).

### Rotation directions

The screen's turn follows iio-sensor-proxy's reading the way GNOME does: `normal` upright, `left-up` turned 90°, `bottom-up` 180°,
`right-up` 270° (the screen's transforms 0 to 3).

## USB Wi-Fi adapters

For the installer's Network step (Yggdrasil's docs/INSTALLER.md) and everyday use. The common chipsets in USB Wi-Fi
adapters (ALFA Network's and others) have drivers in the kernel (both of ours, linux-cachyos and linux-cachyos-lts) and
their firmware in the linux-firmware parts the ISO carries; the installed system is a copy of the ISO, so it has them too.
Nothing is built on the machine (no DKMS, no headers) and nothing was added to the ISO for them: `linux-firmware` already
pulls every part.

| Chipset (examples) | Kernel driver | Firmware package |
| --- | --- | --- |
| MediaTek MT7612U, MT7610U, MT7921AU | `mt76x2u`, `mt76x0u`, `mt7921u` (mt76) | `linux-firmware-mediatek` |
| Realtek RTL8812AU, RTL8821AU, RTL8814AU, RTL8812BU | `rtw88_8812au`, `rtw88_8821au`, `rtw88_8814au`, `rtw88_8822bu` (rtw88) | `linux-firmware-realtek` |
| Realtek RTL8188/8192 family | `rtl8xxxu` | `linux-firmware-realtek` |
| Atheros AR9271 | `ath9k_htc` | `linux-firmware-atheros` |

An adapter plugged in while the installer's Network page is open shows up within a few seconds with its networks; with two
Wi-Fi adapters the page lists the networks both see and joins on the one that hears the chosen network best. Settings >
Wi-Fi & Network does the same afterwards. `tests/test_install_system.py` checks that the firmware stays on the ISO.

## Hibernation on a computer with a TPM

The kernel keeps a key of the TPM's in memory, so it is in a hibernated system's memory image too. When the chip is reset
before that system comes back (another system started and shut down in between, or an older version chosen in the boot menu),
the kernel takes the chip's new key for a forgery and uses the TPM no more until the next normal start. systemd's last
measurement then fails at the power-off (`systemd-pcrphase.service`), and the computer restarts instead of switching off.

Only one part of the kernel asks the TPM by itself: its random number generator, where the TPM is its hardware source.
`labyrinth-hibernate-rng.service` takes the TPM out of it before each hibernation (`none` in
`/sys/class/misc/hw_random/rng_current`), on a computer where that file names a TPM (`tpm-rng-0`) and on no other. When it
fails, the computer hibernates all the same and the journal has a line about it. The generator then has no hardware source until
the next normal start. It is seeded long before, and the processor's own instruction still feeds it. Nothing puts the TPM back
after the resume, since nothing can tell there whether the chip was reset.

`cat /sys/class/misc/hw_random/rng_current` says `none` in a system that came back from hibernation, and `tpm-rng-0` after the
next normal start. `tests/test_hibernate_rng.py` checks the unit, its order and what it writes with made-up files.

## Known limitations

- The laptop's fingerprint reader can be used only on a system installed with an encrypted disk and Secure Boot set up.
- The lock screen and password dialogs take the password only; a fingerprint works for sudo.
- After a resume with the TPM reset in between, anything else that has the kernel itself talk to the chip still ends its use
  until the next normal start. A key of the kernel's `trusted` type that the TPM seals does that (the `trusted` module). Nothing
  of Labyrinth's makes one, and both kernels come without IMA and EVM, which would.
