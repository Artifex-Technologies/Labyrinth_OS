#!/usr/bin/env python3
"""Screenshot the VM's screen over QMP and save a PNG (no window, no host focus involved).

  qmp-shot.py OUT.png                  take a screenshot
  qmp-shot.py OUT.png --key ctrl-t     send keys first (QEMU key names, e.g. meta_l-ret), wait, then shoot
  qmp-shot.py OUT.png --type "text"    type text first
  qmp-shot.py OUT.png --click X Y      left-click at screen pixel X,Y (needs the usb-tablet device), wait, then shoot
  qmp-shot.py OUT.png --layout de --type "text"
                                       type as on a German keyboard (y and z swapped), for a prompt that uses that layout
  qmp-shot.py OUT.png --save-ppm REF.ppm [--require-text x,y,w,h]
                                       also keep the raw screen dump (a reference for --wait-match); with --require-text the
                                       region must hold a line of text (at least 500 pixels unlike its background), else
                                       the dump is deleted and the exit status is 3
  qmp-shot.py OUT.png --wait-match REF.ppm [--region x,y,w,h] [--threshold T] [--timeout S] [--interval S] [--cont]
                                       poll the screen until it looks like REF.ppm (mean absolute difference per byte <= T,
                                       default 4, over the region or the whole screen); prints matched_ms=N and exits 0, or
                                       exits 1 on timeout. A dump of another size counts as no match, the region too. With
                                       --cont QMP `cont` is sent first (a qemu started stopped, PAUSED=1 of run-iso.sh) and the
                                       clock starts there.
Exit status 2: a usage error or a failure (no QMP socket, QMP closed, an unreadable reference), never a timeout.

QEMU's screendump writes PPM; this converts it to PNG with the standard library only.
"""
import json
import os
import re
import socket
import struct
import sys
import time
import zlib

SOCK = os.environ.get("QMP_SOCK", "/root/vm/qmp.sock")


def qmp(sock_file, cmd, **args):
    sock_file.write(json.dumps({"execute": cmd, "arguments": args}) + "\n")
    sock_file.flush()
    while True:
        line = sock_file.readline()
        if not line:
            raise RuntimeError("QMP closed")
        msg = json.loads(line)
        if "return" in msg or "error" in msg:
            if "error" in msg:
                raise RuntimeError(msg["error"])
            return msg["return"]


def connect():
    s = socket.socket(socket.AF_UNIX)
    s.connect(SOCK)
    f = s.makefile("rw")
    f.readline()  # greeting
    qmp(f, "qmp_capabilities")
    return f


KEYMAP = {" ": "spc", "\n": "ret", "/": "slash", ".": "dot", "-": "minus", "_": "shift-minus", ",": "comma", ":": "shift-semicolon",
          "+": "shift-equal", "=": "equal", "*": "shift-8", "(": "shift-9", ")": "shift-0", "%": "shift-5", "^": "shift-6", "!": "shift-1"}


LAYOUT_SWAPS = {"de": {"y": "z", "z": "y"}}


def layout_char(ch, layout):
    """The character whose key (on a US keyboard) gives ch on the layout: German keyboards swap y and z."""
    swaps = LAYOUT_SWAPS.get(layout or "us", {})
    return swaps.get(ch.lower(), ch.lower()) if ch.isalpha() and ch.lower() in swaps else ch


def read_ppm(data):
    """(width, height, pixel bytes) of a binary PPM (P6, maxval 255), or None when it is not one."""
    m = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", data)
    if not m:
        return None
    w, h = int(m.group(1)), int(m.group(2))
    pixels = data[m.end():]
    if len(pixels) < w * h * 3:
        return None
    return w, h, pixels[:w * h * 3]


def crop(img, x, y, cw, ch):
    """The rectangle x,y,cw,ch of an (w, h, pixels) image, clipped to it, as an (w, h, pixels) image."""
    w, h, pix = img
    x0, y0 = max(0, min(x, w)), max(0, min(y, h))
    x1, y1 = max(x0, min(x + cw, w)), max(y0, min(y + ch, h))
    rows = [pix[(r * w + x0) * 3:(r * w + x1) * 3] for r in range(y0, y1)]
    return x1 - x0, y1 - y0, b"".join(rows)


def image_diff(a, b):
    """Mean absolute difference per byte of two (w, h, pixels) images; None when their sizes differ."""
    if a[0] != b[0] or a[1] != b[1] or not a[2]:
        return None
    pa, pb = a[2], b[2]
    return sum(abs(x - y) for x, y in zip(pa, pb)) / len(pa)


def screen_matches(ref, cur, region, threshold):
    """True when screen dump cur looks like ref: the same screen size (the firmware's mode before the guest's own is no match,
    also when the region fits in both), then a mean difference per byte <= threshold over the region or the whole screen."""
    if ref[:2] != cur[:2]:
        return False
    if region:
        ref, cur = crop(ref, *region), crop(cur, *region)
    d = image_diff(ref, cur)
    return d is not None and d <= threshold


def region_has_text(img, region, least=500):
    """True when at least `least` pixels of the region differ clearly (by more than 64 in a channel) from its most common
    colour: a line of text, not a blank or black screen or a lone cursor."""
    w, h, px = crop(img, *region)
    pixels = [px[i:i + 3] for i in range(0, len(px), 3)]
    if not pixels:
        return False
    counts = {}
    for p in pixels:
        counts[p] = counts.get(p, 0) + 1
    bg = max(counts, key=counts.get)
    return sum(1 for p in pixels if max(abs(a - b) for a, b in zip(p, bg)) > 64) >= least


def parse_region(text):
    x, y, w, h = (int(v) for v in text.split(","))
    return x, y, w, h


def send_keys(f, keys):
    parts = keys.split("-")
    qmp(f, "send-key", keys=[{"type": "qcode", "data": p} for p in parts])


def type_text(f, text, layout="us"):
    for ch in text:
        mapped = layout_char(ch, layout)
        key = KEYMAP.get(ch) or (mapped.lower() if ch.isalnum() else None)
        if key is None:
            continue
        if ch.isupper():
            key = "shift-" + key
        send_keys(f, key)
        time.sleep(0.05)


def ppm_to_png(ppm, png):
    with open(ppm, "rb") as fh:
        data = fh.read()
    parts = data.split(None, 4)
    w, h = int(parts[1]), int(parts[2])
    pixels = data[len(data) - w * h * 3:]
    raw = b"".join(b"\x00" + pixels[y * w * 3:(y + 1) * w * 3] for y in range(h))

    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    with open(png, "wb") as out:
        out.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                  + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))
    return w, h


def opt(argv, name, default=None):
    return argv[argv.index(name) + 1] if name in argv else default


def dump(f, path):
    """One screen dump to path (QEMU writes it after the command returns): its bytes, or None."""
    qmp(f, "screendump", filename=path)
    for _ in range(40):
        if os.path.exists(path) and os.path.getsize(path) > 100:
            time.sleep(0.05)
            with open(path, "rb") as fh:
                return fh.read()
        time.sleep(0.05)
    return None


def wait_match(f, argv, t0):
    ref = read_ppm(open(argv[argv.index("--wait-match") + 1], "rb").read())
    if ref is None:
        print("error: the reference is not a binary PPM (--save-ppm makes one)", file=sys.stderr)
        return 2
    region = parse_region(opt(argv, "--region")) if "--region" in argv else None
    threshold = float(opt(argv, "--threshold", 4))
    timeout = float(opt(argv, "--timeout", 60))
    interval = float(opt(argv, "--interval", 0.1))
    tmp = os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), f"qmp-shot-{os.getpid()}.ppm")
    try:
        while time.monotonic() - t0 < timeout:
            seen = time.monotonic()
            data = dump(f, tmp)
            os.remove(tmp) if os.path.exists(tmp) else None
            cur = read_ppm(data) if data else None
            if cur is not None and screen_matches(ref, cur, region, threshold):
                print(f"matched_ms={round((seen - t0) * 1000)}")
                return 0
            time.sleep(interval)
    finally:
        if os.path.exists(tmp):
            os.remove(tmp)
    print("timeout", file=sys.stderr)
    return 1


def main(argv):
    if not argv:
        print(__doc__)
        return 2
    out = argv[0]
    # the region is read before anything is written, so a bad one leaves no unchecked dump behind
    text_region = parse_region(opt(argv, "--require-text")) if "--require-text" in argv else None
    f = connect()
    t0 = time.monotonic()
    if "--cont" in argv:
        qmp(f, "cont")
        t0 = time.monotonic()
    if "--wait-match" in argv:
        rc = wait_match(f, argv, t0)
        if rc != 0:
            return rc
    if "--key" in argv:
        send_keys(f, argv[argv.index("--key") + 1])
        time.sleep(1.5)
    if "--type" in argv:
        type_text(f, argv[argv.index("--type") + 1], opt(argv, "--layout", "us"))
        time.sleep(1.0)
    if "--click" in argv:
        i = argv.index("--click")
        x, y = int(argv[i + 1]), int(argv[i + 2])
        # Absolute pointer axes run 0..32767 across the guest screen; find its size from a first dump.
        tmp = out + ".size.ppm"
        qmp(f, "screendump", filename=tmp)
        time.sleep(0.8)
        with open(tmp, "rb") as fh:
            head = fh.read(32).split(None, 3)
        os.remove(tmp)
        w, h = int(head[1]), int(head[2])
        ax, ay = round(x * 32767 / (w - 1)), round(y * 32767 / (h - 1))
        qmp(f, "input-send-event", events=[{"type": "abs", "data": {"axis": "x", "value": ax}}, {"type": "abs", "data": {"axis": "y", "value": ay}}])
        time.sleep(0.4)
        qmp(f, "input-send-event", events=[{"type": "btn", "data": {"down": True, "button": "left"}}])
        time.sleep(0.1)
        qmp(f, "input-send-event", events=[{"type": "btn", "data": {"down": False, "button": "left"}}])
        time.sleep(2.0)
    ppm = opt(argv, "--save-ppm", out + ".ppm")
    qmp(f, "screendump", filename=ppm)
    for _ in range(40):
        if os.path.exists(ppm) and os.path.getsize(ppm) > 100:
            time.sleep(0.2)
            break
        time.sleep(0.25)
    w, h = ppm_to_png(ppm, out)
    if "--save-ppm" not in argv:
        os.remove(ppm)
    elif text_region:
        img = read_ppm(open(ppm, "rb").read())
        if img is None or not region_has_text(img, text_region):
            os.remove(ppm)
            print(f"error: no text in the region of {out}: no reference kept", file=sys.stderr)
            return 3
    print(f"saved {out} ({w}x{h})")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except (OSError, RuntimeError, ValueError, IndexError) as e:
        print(f"error: {e}", file=sys.stderr)
        sys.exit(2)
