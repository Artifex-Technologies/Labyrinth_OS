#!/usr/bin/env python3
"""qmp-shot.py's pure parts: PPM parse, crop, diff, region text and the keyboard-layout map. No VM."""
import importlib.util
import os
import unittest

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


class Layout(unittest.TestCase):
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

    def test_german_swaps_y_and_z(self):
        self.assertEqual("".join(qs.layout_char(c, "de") for c in "yxzy2025zxyz"), "zxyz2025yxzy")

    def test_digits_unchanged(self):
        self.assertEqual("".join(qs.layout_char(c, "de") for c in "0123456789"), "0123456789")

    def test_us_is_untouched(self):
        self.assertEqual("".join(qs.layout_char(c, "us") for c in "zyx"), "zyx")


if __name__ == "__main__":
    unittest.main()
