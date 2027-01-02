"""labyrinth-sarina-ask with stand-ins for whisper-cli, curl, sarina and labyrinth-ask-sarina: no audio, no model, no network."""
import os
import stat
import subprocess
import tempfile
import unittest

# the Rust program (labyrinth-tools; the shell script it replaced was kept in packages/tools/shell until 2026-11-15): a build in
# packages/tools/target, or LABYRINTH_SARINA_ASK=PATH (CI's Rust job runs these with its debug build)
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PROGRAM = os.environ.get("LABYRINTH_SARINA_ASK") or next(
    (p for p in (os.path.join(ROOT, "packages", "tools", "target", k, "labyrinth-sarina-ask") for k in ("release", "debug")) if os.path.exists(p)), None)


def stub(d, name, body):
    p = os.path.join(d, name)
    with open(p, "w") as f:
        f.write("#!/bin/sh\n" + body + "\n")
    os.chmod(p, os.stat(p).st_mode | stat.S_IEXEC)


@unittest.skipUnless(PROGRAM, "labyrinth-sarina-ask is not built (cargo build --release in packages/tools) and LABYRINTH_SARINA_ASK is not set")
class SarinaAsk(unittest.TestCase):
    def run_it(self, whisper=None, model=True, ask="echo '**Sure.** It is `ok`.'", ollama=True, home_conf=None, tone=None, env_extra=None):
        d = tempfile.mkdtemp()
        stub(d, "sarina", "exit 0")
        stub(d, "curl", "exit 0" if ollama else "exit 7")
        stub(d, "labyrinth-ask-sarina", ask)
        if tone is not None:
            stub(d, "sarina-tone", tone)
        if whisper is not None:
            stub(d, "whisper-cli", whisper)
        wav = os.path.join(d, "q.wav")
        open(wav, "wb").write(b"RIFF")
        if home_conf:
            os.makedirs(os.path.join(d, ".config", "labyrinth"))
            open(os.path.join(d, ".config", "labyrinth", "sarina.env"), "w").write(home_conf)
        env = {"PATH": d + ":/usr/bin:/bin", "HOME": d, "LABYRINTH_WHISPER": os.path.join(d, "whisper-cli")}
        if model:
            m = os.path.join(d, "ggml-test.bin")
            open(m, "wb").write(b"x")
            env["LABYRINTH_STT_MODEL"] = m
        env.update(env_extra or {})
        return subprocess.run([PROGRAM, wav], capture_output=True, text=True, env=env)

    def test_a_tone_hint_reaches_her_prompt_only_when_switched_on(self):
        asks = 'echo "$@" | tr -d "\\n"'
        r = self.run_it(whisper="echo what time is it", ask=asks, tone="echo The owner sounds rushed: be brief.")
        self.assertIn("Style hint, never mention it", r.stdout)
        self.assertIn("sounds rushed", r.stdout)
        r = self.run_it(whisper="echo what time is it", ask=asks, tone="echo The owner sounds rushed: be brief.", env_extra={"LABYRINTH_TONE": "0"})
        self.assertNotIn("sounds rushed", r.stdout)
        r = self.run_it(whisper="echo what time is it", ask=asks, tone="exit 0")  # no hint (nothing unusual, or not enough history)
        self.assertNotIn("Style hint", r.stdout)

    def test_speech_to_text_time_is_passed_on_for_the_timing_line(self):
        r = self.run_it(whisper="echo what time is it", ask='echo "stt=$LABYRINTH_VOICE_WHISPER_S"')
        self.assertRegex(r.stdout, r"stt=\d+\.\d\d")

    def test_laughter_is_passed_on_and_not_shown_as_words(self):
        asks = 'echo "$@"'
        r = self.run_it(whisper="echo '[laughs] okay that one was good'", ask=asks)
        self.assertIn("(They laughed.) okay that one was good", r.stdout)
        r = self.run_it(whisper="echo '*chuckles*'", ask=asks)  # only laughter is still something said
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertIn("(They laughed.) Haha.", r.stdout)
        r = self.run_it(whisper="echo what time is it", ask=asks)
        self.assertNotIn("laughed", r.stdout)

    def test_no_recording(self):
        r = subprocess.run([PROGRAM, "/nonexistent.wav"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)
        self.assertIn("no recording", r.stdout)

    def test_not_set_up_says_so_instead_of_failing_obscurely(self):
        r = self.run_it(whisper=None)
        self.assertEqual(r.returncode, 1)
        self.assertIn("isn't set up yet", r.stdout)
        r = self.run_it(whisper="echo hi", model=False)
        self.assertIn("isn't set up yet", r.stdout)

    def test_model_server_down(self):
        r = self.run_it(whisper="echo hi", ollama=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("model server", r.stdout)

    def test_silence(self):
        r = self.run_it(whisper="echo ' [BLANK_AUDIO] '")
        self.assertEqual(r.returncode, 1)
        self.assertIn("I didn't catch that. Try again", r.stdout)

    def test_stock_phrase_on_silence_is_not_a_question(self):
        for heard in ("you", "Thank you.", "Thanks for watching!"):
            r = self.run_it(whisper="echo '%s'" % heard)
            self.assertEqual(r.returncode, 1, heard)
            self.assertIn("I didn't catch that. Try again", r.stdout)

    def test_a_question_that_starts_with_a_dash_is_asked_as_words(self):
        # LAB-125: labyrinth-ask-sarina would read "-v ..." as its own option; after "--" every word is the question
        out = os.path.join(tempfile.mkdtemp(), "args")
        r = self.run_it(whisper="printf '%s\\n' '-v what time is it?'", ask='printf "%s\\n" "$@" > "$ARGS_OUT"; echo Noon.',
                        env_extra={"ARGS_OUT": out, "LABYRINTH_TONE": "0"})
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertEqual(open(out).read().splitlines()[-2:], ["--", "-v what time is it?"])

    def test_answer_shows_what_was_heard_and_is_plain(self):
        r = self.run_it(whisper="echo ' What time is it? '")
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertIn('Heard: "What time is it?"', r.stdout)
        self.assertIn("Sure. It is ok.", r.stdout)
        self.assertNotIn("**", r.stdout)

    def test_voice_model_is_used_when_set(self):
        d = tempfile.mkdtemp()
        os.makedirs(os.path.join(d, ".config", "labyrinth"))
        open(os.path.join(d, ".config", "labyrinth", "sarina.env"), "w").write("OPENAI_MODEL=big\nVOICE_MODEL=small\n")
        r = self.run_it(whisper="echo hello", ask='echo "model=$OPENAI_MODEL"')
        self.assertIn("model=", r.stdout)  # no VOICE_MODEL in that run's HOME: the usual model (unset here)
        # with the file in HOME
        import shutil
        shutil.rmtree(d)
        r = self.run_it(whisper="echo hello", ask='echo "model=$OPENAI_MODEL"', home_conf="OPENAI_MODEL=big\nVOICE_MODEL=small\n")
        self.assertIn("model=small", r.stdout)

    def test_heard_line_comes_first(self):
        r = self.run_it(whisper="echo hello there")
        self.assertTrue(r.stdout.startswith('Heard: "hello there"\n'), r.stdout)

    def test_think_block_removed(self):
        r = self.run_it(whisper="echo hello", ask="printf '<think>\\nhmm\\n</think>\\n\\nFine.\\n'")
        self.assertEqual(r.returncode, 0)
        self.assertNotIn("think", r.stdout)
        self.assertIn("Fine.", r.stdout)

    def test_her_own_voice_is_not_an_answer(self):
        # (Sarina 1.5 and earlier printed the sentence itself: it is still said once)
        for ask in ("exit 3", "echo 'I did not catch that: it sounded like my own voice.'; exit 3"):
            r = self.run_it(whisper="echo the sun is still up", ask=ask)
            self.assertEqual(r.returncode, 1)
            self.assertEqual(r.stdout, 'Heard: "the sun is still up"\nI didn\'t catch that. It sounded like my own voice.\n')

    def test_the_answer_streams_a_sentence_per_line(self):
        r = self.run_it(whisper="echo hello", ask="printf 'First **one**.\\n'; sleep 0.2; printf 'Second.\\n'")
        self.assertEqual(r.returncode, 0)
        self.assertEqual(r.stdout, 'Heard: "hello"\n\nFirst one.\nSecond.\n')

    def test_stock_phrases_from_silence_are_not_questions(self):
        r = self.run_it(whisper="echo Thanks for watching.")
        self.assertEqual(r.returncode, 1)
        self.assertIn("I didn't catch that. Try again", r.stdout)


if __name__ == "__main__":
    unittest.main()
