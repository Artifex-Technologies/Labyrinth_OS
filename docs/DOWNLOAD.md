# Downloading Labyrinth OS, and checking the image

The short version is the [README](../README.md).

Labyrinth OS 1.1.0 (the full image, 4.1 GB): [download from Proton Drive](https://drive.proton.me/urls/QEY6J9VJX0#PoFXlgaU8eqY).
Take `labyrinth-full-1.1.0-2026.12.16-x86_64.iso` and check it before writing it to a stick. Its SHA-256 is

```
ff910760c1009a270794c1d489b08d436e577a3edd7645ffa61e2220dfd9fd7d
```

In the folder you saved it to, this prints the file's own, and the two must be the same (capital letters do not matter). If your
file has another name, write that one instead; only the number counts:

- **Windows** (PowerShell): `Get-FileHash labyrinth-full-1.1.0-2026.12.16-x86_64.iso`
- **macOS**: `shasum -a 256 labyrinth-full-1.1.0-2026.12.16-x86_64.iso`
- **Linux**: `sha256sum labyrinth-full-1.1.0-2026.12.16-x86_64.iso`

## The signature

The checksum shows that the download is whole. A signature also shows that the image was made with my key: it is a small file
beside the image, `NAME.iso.sig`, made with the key that signs Labyrinth's packages. The 1.1.0 image has none yet.

To check one, put the image, its `.sig` and the key, [labyrinth.gpg](https://github.com/Artifex-Technologies/Labyrinth_OS/raw/main/packages/pkgbuilds/labyrinth-keyring/labyrinth.gpg),
in one folder. The program is `gpgv`, part of GnuPG: Linux usually has it, on Windows it comes with
[Gpg4win](https://www.gpg4win.org), and on macOS with `brew install gnupg`. In that folder the command is the same on all three
(on Windows in PowerShell), with the image's own name:

```
gpgv --keyring ./labyrinth.gpg NAME.iso.sig NAME.iso
```

It must say `Good signature from "Labyrinth OS packages"`, and the key it names must be this one:

```
C9CE784C8BD9B661042075972D3BD4B1E7CD07A5
```

With `BAD signature`, or another key, do not use the image. The key and its number here come from the same place as this page, so
for a first download the check is only as good as the page. If you already have a Labyrinth system, compare the number there:
`gpg --show-keys /usr/share/pacman/keyrings/labyrinth.gpg`.
