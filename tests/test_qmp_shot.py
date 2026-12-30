#!/usr/bin/env python3
"""qmp-shot.py's pure parts: PPM parse, crop, diff, region text and the keys for a text. No VM."""
import importlib.util
import os
import unittest
import unittest.mock

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("qmp_shot", os.path.join(HERE, "..", "scripts", "vm", "qmp-shot.py"))
qs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(qs)


def ppm(w, h, fill):
    return b"P6\n%d %d\n255\n" % (w, h) + bytes(fill) * (w * h)


class Ppm(unittest.TestCase):
    def test_parse(self):
        img = qs.read_ppm(ppm(3, 2, [10, 20, 30]))
        self.assertEqual((img[0], img[1], len(img[2])), (3, 2, 18))

    def test_not_a_ppm(self):
        self.assertIsNone(qs.read_ppm(b"P5\n1 1\n255\nx"))
        self.assertIsNone(qs.read_ppm(b"P6\n4 4\n255\nabc"))

    def test_crop(self):
        w, h = 4, 3
        pix = bytes(range(w * h)) * 3
        img = (w, h, pix)
        c = qs.crop(img, 1, 1, 2, 2)
        self.assertEqual((c[0], c[1], len(c[2])), (2, 2, 12))
        self.assertEqual(c[2][:3], pix[(1 * w + 1) * 3:(1 * w + 1) * 3 + 3])

    def test_crop_is_clipped(self):
        c = qs.crop((4, 3, bytes(36)), 3, 2, 10, 10)
        self.assertEqual((c[0], c[1]), (1, 1))

    def test_region(self):
        self.assertEqual(qs.parse_region("10,20,30,40"), (10, 20, 30, 40))


class Diff(unittest.TestCase):
    def test_equal_images(self):
        a = qs.read_ppm(ppm(4, 4, [9, 9, 9]))
        self.assertEqual(qs.image_diff(a, a), 0)

    def test_threshold(self):
        a = qs.read_ppm(ppm(4, 4, [0, 0, 0]))
        b = qs.read_ppm(ppm(4, 4, [10, 10, 10]))
        self.assertEqual(qs.image_diff(a, b), 10)

    def test_size_mismatch_is_no_match(self):
        a = qs.read_ppm(ppm(4, 4, [0, 0, 0]))
        b = qs.read_ppm(ppm(5, 4, [0, 0, 0]))
        self.assertIsNone(qs.image_diff(a, b))


class Screen(unittest.TestCase):
    def test_screen_match_needs_the_same_screen_size(self):
        small = (4, 3, bytes(36))
        big = (8, 6, bytes(144))
        self.assertTrue(qs.screen_matches(small, small, (0, 0, 2, 2), 4))
        # the region is black in both, but the firmware's smaller screen is not the guest's
        self.assertFalse(qs.screen_matches(small, big, (0, 0, 2, 2), 4))
        self.assertFalse(qs.screen_matches(small, big, None, 4))

    def test_screen_match_over_the_region_only(self):
        ref = (4, 3, bytes(36))
        cur = (4, 3, bytes(6) + bytes([255] * 30))
        self.assertTrue(qs.screen_matches(ref, cur, (0, 0, 2, 1), 4))
        self.assertFalse(qs.screen_matches(ref, cur, None, 4))

    def test_text_in_a_region(self):
        w, h = 80, 20
        px = bytearray(w * h * 3)
        for y in range(2, 18):           # 30 columns of light "glyph" pixels on black, a minority of the region as text is
            for x in range(5, 35):
                i = (y * w + x) * 3
                px[i:i + 3] = b"\xc0\xc0\xc0"
        img = (w, h, bytes(px))
        self.assertTrue(qs.region_has_text(img, (0, 0, 80, 20), least=400))
        # a lone cursor block is not a line of text
        self.assertFalse(qs.region_has_text(img, (0, 0, 12, 20), least=400))
        self.assertFalse(qs.region_has_text((w, h, bytes(w * h * 3)), (0, 0, 80, 20), least=1))


# A keyboard's keys row by row, and what they give alone, with Shift and with AltGr (a space: nothing in ASCII, or a dead key).
KEYS = [*"1234567890", "minus", "equal", *"qwertyuiop", "bracket_left", "bracket_right", *"asdfghjkl", "semicolon", "apostrophe", "backslash",
        "less", *"zxcvbnm", "comma", "dot", "slash", "grave_accent"]
US = {"": "1234567890-=qwertyuiop[]asdfghjkl;'\\ zxcvbnm,./`", "shift-": "!@#$%^&*()_+QWERTYUIOP{}ASDFGHJKL:\"| ZXCVBNM<>?~"}
DE = {"": "1234567890  qwertzuiop +asdfghjkl  #<yxcvbnm,.- ", "shift-": "!\" $%&/()=? QWERTZUIOP *ASDFGHJKL  '>YXCVBNM;:_ ",
      "alt_r-": "      {[]}\\ @          ~            |           "}
DEAD = {"^": ["grave_accent", "spc"], "`": ["shift-equal", "spc"]}
CONSOLE = {"\\": ["minus"], "^": ["grave_accent"], "`": ["shift-equal"]}


class Typing(unittest.TestCase):
    def test_every_printable_character(self):
        for layout, rows, others in (("us", US, {}), ("de", DE, DEAD), ("de-console", DE, CONSOLE)):
            want = {" ": ["spc"], "\n": ["ret"], "\t": ["tab"]}
            for held, row in rows.items():
                self.assertEqual(len(row), len(KEYS))
                want.update({ch: [held + key] for key, ch in zip(KEYS, row) if ch != " "})
            want.update(others)
            self.assertEqual(sorted(want), sorted(["\t", "\n", *map(chr, range(32, 127))]))
            self.assertEqual({ch: qs.keys_for(ch, layout) for ch in want}, want, layout)

    def test_what_cannot_be_typed_touches_nothing(self):
        with unittest.mock.patch.object(qs, "connect") as connect:
            for text, layout in (("abc\u00e9", "us"), ("abc", "fr"), ("a\u00df", "de"), ("a\u00a7", "de-console")):
                with self.assertRaises(ValueError):
                    qs.main(["out.png", "--cont", "--key", "ret", "--type", text, "--layout", layout])
        connect.assert_not_called()

    def test_the_keys_go_out_in_order(self):
        with unittest.mock.patch.object(qs, "send_keys") as send, unittest.mock.patch.object(qs.time, "sleep"):
            qs.press_all(None, qs.keys_for("a^\n", "de"))
        self.assertEqual([c.args[1] for c in send.call_args_list], ["a", "grave_accent", "spc", "ret"])


if __name__ == "__main__":
    unittest.main()
