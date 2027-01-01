#!/usr/bin/env python3
"""The boot screen's theme (Plymouth theme labyrinth-rain, LAB-168): the password prompt, its bullets, a question and a message
stay on the screen. In Plymouth's script language a name first set inside a function belongs to that call: the engine looks a
name up in the call's own names, then in `this`, then in the globals, and otherwise makes a new name of the call's own
(src/plugins/splash/script/script-execute.c, script_evaluate_var). Those names go when the call returns, and a sprite nothing
holds any more leaves the screen (script-lib-sprite.c, sprite_free). A sprite a callback makes must therefore be kept under
`global.` (or under a name the script's top level already set), returned, or handed to such a name.
Run: python3 tests/test_plymouth_rain.py"""

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
THEME = ROOT / "profile" / "airootfs" / "usr" / "share" / "plymouth" / "themes" / "labyrinth-rain"
SCRIPT = THEME / "labyrinth-rain.script"

NAME = r"[A-Za-z_]\w*"
# an assignment's target: an optional global./local./this., the first name, then .member or [index] parts
TARGET = re.compile(r"(?<![\w.\]])(?:(global|local|this)\s*\.\s*)?(" + NAME + r")((?:\s*\.\s*" + NAME + r"|\s*\[[^\]]*\])*)"
                    r"\s*(?<![=!<>])(=(?!=)|\+=|-=|\*=|/=|%=|\|=)")


def code_only(text, keep_strings=False):
    """The script as Plymouth's scanner reads it (script-scan.c): # and // comments to the end of the line and nested /* */
    comments become spaces, the inside of "..." strings becomes x (unless keep_strings); offsets and line breaks stay."""
    out, i, n = list(text), 0, len(text)
    while i < n:
        c, nxt = text[i], text[i + 1] if i + 1 < n else ""
        if c == "#" or (c == "/" and nxt == "/"):
            while i < n and text[i] != "\n":
                out[i] = " "
                i += 1
        elif c == "/" and nxt == "*":
            depth = 0
            while i < n:
                if text[i:i + 2] == "/*":
                    depth += 1
                    out[i] = out[i + 1] = " "
                    i += 2
                elif text[i:i + 2] == "*/":
                    depth -= 1
                    out[i] = out[i + 1] = " "
                    i += 2
                    if depth == 0:
                        break
                else:
                    out[i] = " " if text[i] != "\n" else "\n"
                    i += 1
        elif c == '"':
            start = i = i + 1
            while i < n and text[i] != '"':
                i += 2 if text[i] == "\\" else 1
            if not keep_strings:
                out[start:i] = ["x" if ch != "\n" else ch for ch in text[start:i]]
            i += 1
        else:
            i += 1
    return "".join(out)


def closing(code, start, open_ch, close_ch):
    """The index just after the bracket that closes the one at start."""
    depth = 0
    for i in range(start, len(code)):
        if code[i] == open_ch:
            depth += 1
        elif code[i] == close_ch:
            depth -= 1
            if depth == 0:
                return i + 1
    raise ValueError(f"no closing {close_ch} for the {open_ch} at {start}")


def statement_end(code, start):
    """The end of the expression starting at start: the first ; outside brackets, or the bracket that closes around it."""
    depth = 0
    for i in range(start, len(code)):
        if code[i] in "([{":
            depth += 1
        elif code[i] in ")]}":
            if depth == 0:
                return i
            depth -= 1
        elif code[i] == ";" and depth == 0:
            return i
    return len(code)


class Script:
    """The parts of a theme script this test reads: its functions, its top level, the callbacks it hands to Plymouth."""

    def __init__(self, text):
        self.code = code_only(text)
        self.strings = code_only(text, keep_strings=True)
        self.functions = {}  # name: (parameters, body)
        self.bodies = {}  # name: where its body is in code and strings
        spans, i = [], 0
        head = re.compile(r"\bfun\s+(" + NAME + r")\s*\(([^)]*)\)\s*\{")
        while (m := head.search(self.code, i)):
            end = closing(self.code, m.end() - 1, "{", "}")
            params = [p.strip() for p in m.group(2).split(",") if p.strip()]
            self.functions[m.group(1)] = (params, self.code[m.end():end - 1])
            self.bodies[m.group(1)] = (m.end(), end - 1)
            spans.append((m.start(), end))
            i = end
        self.top = "".join(self.code[a:b] for a, b in zip([0] + [e for _, e in spans], [s for s, _ in spans] + [len(self.code)]))
        self.top_names = {m.group(2) for m in TARGET.finditer(self.top) if not m.group(1)}
        self.callbacks = dict(re.findall(r"\bPlymouth\s*\.\s*Set(\w+)Function\s*\(\s*(" + NAME + r")\s*\)", self.top))
        self.makers = self._sprite_makers()

    def with_strings(self, name):
        """A function's body with its strings as written (comments still blanked)."""
        start, end = self.bodies[name]
        return self.strings[start:end]

    def assignments(self, body):
        """(prefix, first name, the rest of the target, right-hand side) of each assignment in body."""
        for m in TARGET.finditer(body):
            rest = re.sub(r"\s+", "", m.group(3))
            yield m.group(1), m.group(2), rest, body[m.end():statement_end(body, m.end())]

    def makes_sprite(self, expression, makers):
        return any(re.search(r"(?<![\w.])" + re.escape(f) + r"\s*\(", expression) for f in makers)

    def _sprite_makers(self):
        """Sprite (Plymouth's own) and every function of the script that returns a sprite it made."""
        makers = {"Sprite"}
        while True:
            more = set()
            for name, (_, body) in self.functions.items():
                if name in makers:
                    continue
                held = {first for prefix, first, rest, rhs in self.assignments(body)
                        if not prefix and not rest and self.makes_sprite(rhs, makers)}
                for m in re.finditer(r"\breturn\b", body):
                    value = body[m.end():statement_end(body, m.end())].strip()
                    if self.makes_sprite(value, makers) or value in held:
                        more.add(name)
            if not more:
                return makers
            makers |= more

    def lost_sprites(self):
        """Each sprite a function makes and keeps only under a name of its own call, as (function, target)."""
        lost = []
        for name, (params, body) in self.functions.items():
            for prefix, first, rest, rhs in self.assignments(body):
                # this. is no keeper: Plymouth calls a callback with no object, so the call gets its own reference to the
                # top level's empty `this`, and a member set there makes a hash only that reference holds (script.c,
                # script_state_init_sub; script-execute.c, script_evaluate_hash), gone when the call returns
                if not self.makes_sprite(rhs, self.makers) or prefix == "global":
                    continue
                if prefix is None and (first in params or first in self.top_names):
                    continue
                # a name of the call's own is fine when the function returns it or hands it to a global name
                kept = re.search(r"\breturn\s+" + first + r"\s*;", body) or any(
                    p == "global" and re.fullmatch(r"\s*" + first + r"\s*", r) for p, _, _, r in self.assignments(body))
                if not kept:
                    lost.append((name, (prefix + "." if prefix else "") + first + rest))
        return lost

    def calls(self, name, seen=None):
        """name and the script's functions it calls, through any depth."""
        seen = set() if seen is None else seen
        if name in seen or name not in self.functions:
            return seen
        seen.add(name)
        for other in self.functions:
            if re.search(r"(?<![\w.])" + other + r"\s*\(", self.functions[name][1]):
                self.calls(other, seen)
        return seen

    def kept_sprites(self, callback):
        """The global places where a callback (and what it calls) keeps the sprites it makes, as global.NAME.REST."""
        out = set()
        for f in self.calls(self.callbacks[callback]):
            for prefix, first, rest, rhs in self.assignments(self.functions[f][1]):
                if self.makes_sprite(rhs, self.makers) and (prefix == "global" or (prefix is None and first in self.top_names)):
                    out.add(f"global.{first}{rest}")
        return out

    def cleared(self, callback):
        """The global places a callback (and what it calls) sets to NULL, as global.NAME.REST."""
        out = set()
        for f in self.calls(self.callbacks[callback]):
            for prefix, first, rest, rhs in self.assignments(self.functions[f][1]):
                if rhs.strip() == "NULL" and (prefix == "global" or (prefix is None and first in self.top_names)):
                    out.add(f"global.{first}{rest}")
        return out


class TheChecker(unittest.TestCase):
    """The rule on small scripts, so that the theme's test below cannot pass by reading nothing."""

    def lost(self, text):
        return Script(text).lost_sprites()

    def test_a_sprite_kept_under_a_name_of_the_call_is_lost(self):
        # the theme before LAB-168: question.sprite inside the callback, no top-level name and no global.
        self.assertEqual(self.lost("fun ask (p, b) {\n  question.sprite = Sprite(Image.Text(p));\n}\n"),
                         [("ask", "question.sprite")])
        self.assertEqual(self.lost("fun ask () { s = Sprite(); }"), [("ask", "s")])
        self.assertEqual(self.lost("fun ask () { local.s = Sprite(); }"), [("ask", "local.s")])
        self.assertEqual(self.lost("fun mk () { sp = Sprite(); return sp; }\nfun ask () { m[0].sprite = mk(); }"),
                         [("ask", "m[0].sprite")])
        self.assertEqual(self.lost("fun ask () { this.s = Sprite(); }"), [("ask", "this.s")])

    def test_global_top_level_returned_and_handed_on_sprites_are_kept(self):
        self.assertEqual(self.lost("fun ask () { global.question.sprite = Sprite(); }"), [])
        self.assertEqual(self.lost("question.sprite = NULL;\nfun ask () { question.sprite = Sprite(); }"), [])
        self.assertEqual(self.lost("fun mk () { sp = Sprite(); return sp; }\nfun ask () { global.a = mk(); }"), [])
        # the stock script theme's dialog: locals filled, then kept as global.dialog
        self.assertEqual(self.lost("fun setup () { local.box; box.sprite = Sprite(); global.dialog.box = box; }"), [])
        self.assertEqual(self.lost("fun ask (o) { o.sprite = Sprite(); }"), [])

    def test_comments_and_strings_are_not_code(self):
        self.assertEqual(self.lost('fun ask () {\n  # question.sprite = Sprite();\n  /* a = Sprite(); */ t = "b = Sprite();";\n}'), [])
        self.assertEqual(self.lost("fun ask () { if (a == Sprite()) global.b = 1; }"), [])


class LabyrinthRain(unittest.TestCase):
    def setUp(self):
        self.script = Script(SCRIPT.read_text(encoding="utf-8"))

    def test_the_theme_runs_this_script(self):
        conf = (THEME / "labyrinth-rain.plymouth").read_text(encoding="utf-8")
        self.assertIn("\nModuleName=script\n", conf)
        self.assertIn("\nScriptFile=/usr/share/plymouth/themes/labyrinth-rain/labyrinth-rain.script\n", conf)

    def test_every_callback_names_a_function_of_the_script(self):
        names = set(self.script.callbacks)
        for want in ("Refresh", "DisplayPassword", "DisplayQuestion", "DisplayNormal", "HideMessage"):
            self.assertIn(want, names)
        self.assertTrue({"DisplayMessage", "Message"} & names, "a message function")
        for callback, function in self.script.callbacks.items():
            self.assertIn(function, self.script.functions, f"Plymouth.Set{callback}Function({function})")

    def test_no_sprite_is_kept_only_by_the_call_that_made_it(self):
        self.assertIn("text_sprite", self.script.makers)
        self.assertEqual(self.script.lost_sprites(), [])

    def test_the_prompt_stays_until_plymouth_goes_back_to_normal(self):
        shown = self.script.kept_sprites("DisplayPassword") | self.script.kept_sprites("DisplayQuestion")
        self.assertEqual(shown, {"global.question.sprite", "global.answer.sprite"})
        self.assertLessEqual(shown, self.script.cleared("DisplayNormal"), "back to normal takes the prompt away")

    def test_the_screen_is_laid_out_again_when_a_screen_is_added_or_goes(self):
        # LAB-282: with a second screen added after the theme had read the size, the logo and the prompt stood off center, on a
        # smaller screen half outside it. So the size is read, and what hangs on it placed, in the function Plymouth calls then.
        self.assertIn("DisplayHotplug", self.script.callbacks)
        name = self.script.callbacks["DisplayHotplug"]
        body = self.script.functions[name][1]
        for side in ("Width", "Height"):
            self.assertRegex(body, r"(?<![\w.])" + side[0] + r"\s*=\s*Window\s*\.\s*Get" + side + r"\s*\(\s*\)\s*;")
            self.assertIn(side[0], self.script.top_names, "a name of the whole script, not of the call")
            self.assertNotIn("Get" + side, self.script.top, "the size is not read once and for all")
            self.assertEqual(len(re.findall(r"(?<![\w.])" + side[0] + r"(?!\w)", self.script.top)), 1, "nor is anything placed by it")
        self.assertRegex(self.script.top, r"(?<![\w.])" + name + r"\s*\(\s*\)\s*;", "the first time by the script itself")
        # between the last screen that goes and the next that comes there is none, and the size is 0
        self.assertRegex(body, r"^\s*if\s*\(\s*!\s*Window\s*\.\s*GetWidth\s*\(\s*\)\s*\)\s*return\s*;")
        for callback in ("DisplayPassword", "DisplayQuestion", "DisplayMessage"):
            for kept in self.script.kept_sprites(callback):
                self.assertRegex(body, r"(?<![\w.])place_text\s*\(\s*" + re.escape(kept) + r"\s*,", "what is on the screen moves along")
        # by the new size, so it is read before anything is placed
        placed = re.search(r"(?<![\w.])(?:add_column|place_text)\s*\(|\.Set[XY]\s*\(", body).start()
        for read in (r"W\s*=\s*Window", r"H\s*=\s*Window", r"bottom\s*=\s*\(\s*H\s*\+\s*low\s*\)\s*/\s*2\s*;"):
            self.assertLess(re.search(r"(?<![\w.])" + read, body).start(), placed)
        self.assertRegex(body, r"while\s*\(\s*ncols\s*\*\s*COLW\s*<=\s*W\s*\)\s*add_column\s*\(\s*\)\s*;", "the rain as wide as the screens")
        for axis, size in (("X", "W"), ("Y", "H")):
            self.assertRegex(body, r"(?<![\w.])logo\.sprite\.Set" + axis + r"\s*\([^;]*(?<![\w.])" + size + r"(?!\w)[^;]*;")
        (sprite, y), place = self.script.functions["place_text"]
        self.assertRegex(place, r"(?<![\w.])" + sprite + r"\.SetX\s*\([^;]*(?<![\w.])W(?!\w)[^;]*;")
        self.assertRegex(place, r"(?<![\w.])" + sprite + r"\.SetY\s*\(\s*" + y + r"\s*\)\s*;")

    def test_a_message_stands_where_the_shortest_screen_shows_it_too(self):
        # the screens lie centered over each other: 60 pixels above the bottom of the tallest one is below the end of a shorter one
        layout = self.script.functions[self.script.callbacks["DisplayHotplug"]][1]
        self.assertRegex(layout, r"low\s*=\s*H\s*;\s*for\s*\(\s*n\s*=\s*0\s*;\s*Window\.GetHeight\s*\(\s*n\s*\)\s*;\s*n\s*\+\+\s*\)\s*"
                                 r"if\s*\(\s*Window\.GetHeight\s*\(\s*n\s*\)\s*<\s*low\s*\)\s*low\s*=\s*Window\.GetHeight\s*\(\s*n\s*\)\s*;")
        message = self.script.functions[self.script.callbacks["DisplayMessage"]][1]
        self.assertRegex(message, r"text_sprite\s*\(\s*\w+\s*,\s*bottom\s*-\s*60\s*\)")
        self.assertRegex(layout, r"place_text\s*\(\s*global\.msg\.sprite\s*,\s*bottom\s*-\s*60\s*\)")

    def test_a_password_shows_one_bullet_per_typed_key(self):
        # the answer line starts empty, gets one "*" for each key Plymouth counts, and is handed on to be drawn
        name = self.script.callbacks["DisplayPassword"]
        bullets = self.script.functions[name][0][1]
        body = self.script.with_strings(name)
        loop = re.search(r"\bfor\s*\(\s*(" + NAME + r")\s*=\s*0\s*;\s*\1\s*<\s*" + bullets + r"\s*;\s*\1\s*\+\+\s*\)\s*\{?\s*("
                         + NAME + r')\s*\+=\s*"\*"\s*;', body)
        self.assertTrue(loop, "a loop adds one * per bullet")
        stars = loop.group(2)
        self.assertRegex(body[:loop.start()], r"(?<![\w.])" + stars + r'\s*=\s*""\s*;', "the bullets start from none")
        self.assertRegex(body[loop.end():], NAME + r"\s*\([^;]*(?<![\w.])" + stars + r"(?!\w)[^;]*\)\s*;",
                         "the bullets are handed on to be drawn")

    def test_a_message_replaces_the_last_and_goes_when_hidden(self):
        message = "DisplayMessage" if "DisplayMessage" in self.script.callbacks else "Message"
        shown = self.script.kept_sprites(message)
        self.assertEqual(shown, {"global.msg.sprite"}, "one place, so a new message replaces the last")
        self.assertLessEqual(shown, self.script.cleared("HideMessage"))

    def test_hiding_a_message_takes_away_only_that_one(self):
        # plymouthd hides one text at a time (daemon/plymouthd-messages.c), so the hide callback compares it with the text
        # on the screen
        message = "DisplayMessage" if "DisplayMessage" in self.script.callbacks else "Message"
        (text,), body = self.script.functions[self.script.callbacks[message]]
        kept = [first + rest for prefix, first, rest, rhs in self.script.assignments(body) if rhs.strip() == text
                and (prefix == "global" or (prefix is None and first in self.script.top_names))]
        self.assertEqual(len(kept), 1, "the message callback keeps the text it shows")
        place = r"(?:global\s*\.\s*)?" + r"\s*\.\s*".join(map(re.escape, kept[0].split(".")))
        (hidden,), body = self.script.functions[self.script.callbacks["HideMessage"]]
        self.assertRegex(body, r"\bif\s*\(\s*(?:" + place + r"\s*==\s*" + hidden + "|" + hidden + r"\s*==\s*" + place
                         + r")\s*\)", "the hide callback compares the text with the one shown")


if __name__ == "__main__":
    unittest.main()
