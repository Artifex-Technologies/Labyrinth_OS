# Security bulletins

When a security hole in one of my own programs is fixed, it gets a page here: what was wrong, who is affected, and which version fixes
it. A computer with Heimdall says so by itself while it still has an affected version, and is quiet again after the update.
Agora marks the updates that close a hole, with the page's first sentence, also on a computer without Heimdall.

There is no bulletin yet.

Holes in the packages of Arch Linux and CachyOS are not listed here; for those there is
[Arch's security tracker](https://security.archlinux.org), which Heimdall reads too.

## How bad is it?

| Word | What it means |
| --- | --- |
| critical | Somebody can take over the computer over the network, without anything being opened or clicked |
| high | A file, a page or a program you open can take over your account, or any program can become the administrator |
| medium | Something private can be read, or a protection can be passed, under conditions that are not usual |
| low | It is hard to use and does little |

## Writing one

One file per hole, `LSB-YEAR-NUMBER.md`, published with the fix or after it, never before. The first lines are read by a program:

```
# LSB-2027-001: One sentence that says what was wrong

- Fixed in: heimdall-git 1.1.0-251, limbo-git 1.1.0-90
- Severity: high
- Published: 2027-01-12

What somebody could do, and what they needed for it. Who is affected. What to do.
```

`Fixed in` names each package with the first version that has the fix, as `pacman -Q` shows it. The daily publish puts all of them into
`security.json`, signs it with the key of the packages, and uploads it beside the package lists. It is in the format of Arch's
tracker, with the sentence as `type`. A page that cannot be read as above stops that file, not the packages: the one from
before stays online, and the log names the page. CI reads every page too. Whoever reported a hole is named only if they want that.
