# Asking Sarina by voice

Tap **Super+S** (or **Ctrl+Alt+S**) and talk. The notch (Fylgja) grows a black pill with a glowing wave that follows the
microphone. Sarina listens until you stop talking (about a second of quiet), thinks, answers aloud, and listens again, so
a conversation goes back and forth without touching the keyboard. A question asked within 3 minutes of the last one
continues the same conversation, so "and what about the other one?" works; after that a new one begins.

- **Tap again** while Sarina listens, thinks or talks, and the conversation ends: a recording is dropped, an answer on its
  way is dropped, the speech stops. **Esc** stops the speech too.
- Listening gives up after 20 seconds without speech; one question is at most a minute long.
- With **Say answers aloud** off (Settings > Sarina), the answer is a notification instead. A failure ("Sarina couldn't
  answer") is a notification, and is also said aloud when answers are.
- When nothing was understood, or only Sarina's own voice was heard, a conversation listens once more without a word, and
  ends after the second time in a row with a notification. A question outside a conversation says "I didn't catch that".

The desktop side (the key, the recording, the pill and its wave, the end-of-speech detector) is Yggdrasil's panel
(`packages/panel/src/convo.rs`, `voicewave.rs`, `fylgja.rs`). Sarina plugs into it through
`/usr/share/yggdrasil/integrations/sarina.conf`, which the `sarina-git` package installs
(`packages/pkgbuilds/sarina-git/sarina.integration.conf`; the format is Yggdrasil's docs/INTEGRATIONS.md): which programs
ask, speak, warm and rest, Sarina's runtime folder, the key, and the controls on Sarina's Settings page. Yggdrasil names no assistant itself;
without the file there is no talk key and no Sarina page. The same file's `question` and `crash_question` give Yggdrasil's
crash watch (`yggdrasil-crashwatch`) its "Ask Sarina" button on crash notices.

## What happens to a question

1. The panel records with `pw-record` (PipeWire): mono, 16 kHz, 16-bit, into `$XDG_RUNTIME_DIR/labyrinth-sarina/` (mode
   0700, in memory). When you start to talk it runs `labyrinth-sarina-warm`, which asks Ollama to load Sarina's model (kept
   10 minutes) and her embedding model (`SARINA_EMBED_MODEL`, else nomic-embed-text, kept 30 minutes, which the question's
   routing needs first), and the voice service to load the voice, so all three are ready when the question ends.
2. The panel hands the recording to `labyrinth-sarina-ask FILE.wav` and deletes it afterwards. It needs Sarina installed
   and Sarina's model server (Ollama) already running; it starts nothing and downloads nothing, and says so when either is
   missing.
3. **Speech to text** with whisper.cpp: `whisper-cli -m MODEL -f recording.wav`, in English unless `LABYRINTH_STT_LANG`
   says otherwise. The model is `$LABYRINTH_STT_MODEL`, else the first `ggml-*.bin` in `~/.local/share/labyrinth/stt/` or
   `/usr/share/labyrinth/stt/`. whisper is given the names to expect (the owner's name from `SARINA_OWNER_NAME`, Sarina,
   Heimdall, Fylgja, Limbo and others, plus one comma-separated line of your own in `~/.config/labyrinth/stt-words`).
   whisper's notes in brackets and the stock phrases it "hears" in silence are dropped; nothing left means "I didn't
   catch that"; laughter alone counts as something said.
4. It prints `Heard: "..."` at once, which the pill shows while Sarina works, so a misheard question is obvious.
5. **How it was said**, as a private hint: `sarina-tone` compares the pace, loudness, pitch and pauses with how you
   usually sound (only a few averages are kept, never recordings or words). Off with Settings > Sarina > "Notice how I
   sound", or `LABYRINTH_TONE=0`.
6. **Sarina answers** through `labyrinth-ask-sarina --voice` (Sarina's `sarina-voice`): Sarina's session is in the folder
   Heimdall watches; a spoken question gets a fixed set of tools (files, Sarina's vault, the computer's state, and Sarina's
   analysis tools), never a path taken from the spoken words; the rules for spoken answers
   (`/usr/share/labyrinth/sarina-voice-rules.txt`) go into Sarina's system prompt once per conversation; the answer is one or two
   short sentences, without Markdown or thinking blocks. `VOICE_MODEL=` in `~/.config/labyrinth/sarina.env` (or
   `LABYRINTH_VOICE_MODEL`) picks another model for spoken questions, with Sarina's usual model as the fallback.
7. Each sentence is printed as it is written, and the panel has it said at once, so Sarina starts talking before the answer
   is finished.

A spoken question skips the model's hidden thinking (`LABYRINTH_VOICE_THINK=off`, the default; `computer` or `on` in
`sarina.env` bring it back). Measured with qwen3:8b (median of 5): a simple question 2.46 s with thinking, 0.66 s without;
one that needs a tool 15.3 s with, 6.8 s without. `LABYRINTH_VOICE_TIMING=1` makes `labyrinth-ask-sarina` append one line per
turn to `$XDG_RUNTIME_DIR/labyrinth-sarina/timing.log`: the seconds to whisper's text, the routing, the prefetch, the first
token, the first sentence and the end.

## During a game

A game gets the graphics card. `labyrinth-sarina-rest` makes Ollama let go of every model it has on the card, whoever loaded it
(an answer that is being given is finished first, and Ollama loads a model again by itself at the next question), and tells the
voice service to unload. The integration file names it (`rest`), for a desktop that runs it when a game begins and when a
question asked during one is over.

## Speaking the answer

`labyrinth-sarina-speak [TEXT]` says it:

- With the **voice service** running (its socket `$XDG_RUNTIME_DIR/labyrinth-sarina/voiced.sock` is there), through its
  client, `sarina-voice speak-voiced`: Chatterbox Turbo, one sentence at a time (next section). If the client fails, Piper
  says it instead; if it was stopped (it ends with 129, 130 or 143), nothing more is said.
- Otherwise with **Piper**, a local neural voice: a wav in the private runtime folder, played with `pw-play` and deleted.
  The voice is the one chosen in Settings > Sarina > Voice (one line in `~/.config/labyrinth/sarina-voice`, or
  `LABYRINTH_SARINA_VOICE`; `en_US-amy-medium` by default). `LABYRINTH_SARINA_ENGINE=piper` uses Piper even when the service
  runs.
- `--lines` says one sentence per line of standard input (the panel's streamed answer), `--to FILE.wav` writes instead of
  playing, `--stop` stops the speech. The client, Piper and the player end with `labyrinth-sarina-speak`, however it ends.
- Names are said as spelled in `~/.config/labyrinth/sarina-say.json` (`{"Siobhan": "Shivawn"}`; whole words, any case) for
  Piper. The voice service has its own list: a few built-in names (Sarina, Fylgja, Heimdall) and `word = spelling` lines in
  `~/.config/labyrinth/pronunciations`.
- Just before playing, it writes the speech's loudness (one number per 50 ms) to
  `$XDG_RUNTIME_DIR/labyrinth-sarina/speech.env`, which the pill's wave follows.

## The Rust programs

Everything on the way from the key to Sarina's voice is Rust.

| Program | Package | What it is |
| --- | --- | --- |
| `/usr/bin/labyrinth-sarina-ask` | labyrinth-tools (`packages/tools/src/sarina_voice.rs`) | a spoken question: the recording to Sarina's answer |
| `/usr/bin/labyrinth-sarina-speak` | labyrinth-tools (`sarina_voice.rs`) | Sarina's answer said aloud |
| `/usr/bin/labyrinth-sarina-warm` | labyrinth-tools (`sarina_small.rs`) | Sarina's model and voice loaded while you talk |
| `/usr/bin/labyrinth-sarina-rest` | labyrinth-tools (`sarina_small.rs`) | the graphics card given back to a game |
| `/usr/bin/labyrinth-sarina-voice-setup` | labyrinth-tools (`sarina_small.rs`) | Piper and its voices installed |
| `/usr/bin/labyrinth-sarina-setting` | labyrinth-tools (`sarina_setting.rs`) | the controls on Settings > Sarina |
| `/usr/bin/sarina-voice` | sarina-git (Sarina's `packaging/voice`) | `labyrinth-ask-sarina`, `labyrinth-sarina-checkup` and `labyrinth-sarina-speak-voiced` in `/usr/local/bin` are links to it; started as `sarina-voice speak-voiced`, it is the voice service's client |
| `/usr/bin/sarina-voiced` | sarina-git (Sarina's `packaging/voiced`) | the voice service (next section) |

Sarina's integration file names the first four. Sarina's `docs/VOICE_RUST_PORT.md` describes `sarina-voice`.

## The voice service in Rust

Sarina's voice service is `sarina-voiced`, in Sarina's repository (`packaging/voiced`; its README has the design, the
checks and the numbers). The image's user unit `labyrinth-voiced.service` starts it; it is off until turned on:

```sh
systemctl --user enable --now labyrinth-voiced
```

- It speaks with **Chatterbox Turbo** (MIT; Resemble AI's ONNX export), copying a voice from about 10 seconds of clean
  speech that never leaves the computer. The models go in `~/.local/share/labyrinth/tts/chatterbox/onnx` (fp16 by default,
  `LABYRINTH_VOICE_DTYPE`), the voice to copy in `~/.local/share/labyrinth/tts/chatterbox/voice/sarina.wav`
  (`LABYRINTH_VOICE_REFERENCE`).
- It loads ONNX Runtime at run time. With the graphics card, from the **voice venv**, `~/.local/share/labyrinth/tts/gpu-venv`
  (`LABYRINTH_VOICE_VENV`): `onnxruntime-gpu`'s `libonnxruntime.so` and the NVIDIA packages with the CUDA and cuDNN
  libraries (`nvidia-cublas`, `-cuda-nvrtc`, `-cuda-runtime`, `-cudnn-cu13`, `-cufft`, `-curand`, `-nvjitlink`). Without the
  venv it runs on the processor with the system's `onnxruntime-cpu`.
- It talks JSON lines on `$XDG_RUNTIME_DIR/labyrinth-sarina/voiced.sock` (mode 0600 in a 0700 folder): `speak` returns
  one wav per sentence, `warm` loads the models in the background, `unload` frees the card. The models load on the first
  request (a few seconds) and are freed after 10 minutes without one (`LABYRINTH_VOICE_IDLE`), so the card is free for
  games and for Sarina's language model.
- With the card, the next sentence's tokens are written while one is decoded; the first sentence is sent as soon as it is
  ready. On the processor the sentences are made one after the other (`LABYRINTH_VOICE_PIPELINE=1` or `=0` decides).
- `sarina-voiced check [TEXT]` asks the running service to say TEXT, plays nothing, and prints when each sentence arrived,
  the time to the first one and the gaps a listener would hear.

## Setting it up

- **Listening:** `pacman -S whisper-cpp`, then put `ggml-base.en.bin` (or `ggml-small.en.bin`, more accurate and slower)
  from whisper.cpp's model list in `~/.local/share/labyrinth/stt/`. Until then a question says "Listening isn't set up
  yet".
- **Piper:** `labyrinth-sarina-voice-setup [VOICE...]` makes a venv in `~/.local/share/labyrinth/tts/venv` (no root) and
  installs exactly the files pinned with their hashes in `/usr/share/labyrinth/voice/piper-requirements.txt` (wheels only, no
  package's own build code, no dependencies resolved on its own), then downloads the voices into
  `~/.local/share/labyrinth/tts/voices` (by default `en_US-amy-medium`, `en_GB-jenny_dioco-medium`, `en_US-lessac-medium`).
  Arch's `piper` package is a gaming-mouse tool, not this. eSpeak NG (in the `sarina` component) gives a Piper voice its
  phonemes.
- **Chatterbox:** the models, the voice to copy and, for the card, the voice venv go where the previous section says; then
  turn on `labyrinth-voiced`.

## Settings > Sarina

Yggdrasil's own part: **Say answers aloud** (on by default) and **Wave colors** (Copper, Siri, Accent). Then the controls
Sarina's integration file declares, run by `labyrinth-sarina-setting`: **Voice** (the Piper voices installed; picking one
plays a short sentence), **Hear Sarina's voice**, **Notice how I sound**, **Forget how I sound** (`sarina-tone --forget`),
**Agent Forge**, **Daily check-up**, **Learn from our conversations** and **Sarina's agents** (the labels as the file words them).

## Graphics-card memory

Sarina's model and the voice share the card with games. The `local-ai` component's `labyrinth-ollama-tuning` gives Ollama
16k of context with flash attention and an 8-bit key/value cache, which halves the memory a conversation takes (about
2.2 GB at 16k becomes about 1.1 GB) with no noticeable change in the answers. The warm-up keeps Sarina's model for 10 minutes;
the voice service frees the card after 10 idle minutes.

## How it is tested

- `tests/test_labyrinth_sarina_ask.py`: `labyrinth-sarina-ask` with stand-ins for whisper-cli, curl, sarina, sarina-tone
  and labyrinth-ask-sarina (no audio, no model, no network): the heard line first, then the answer a sentence per line,
  plain and without thinking blocks; the tone hint and its switch; laughter, silence and whisper's stock phrases; a missing
  recording, whisper, model or model server; the voice model.
- `tests/test_sarina_speak.py`: `labyrinth-sarina-speak` with a stand-in Piper and player: the text cleaned and played, the
  chosen voice, bad and missing voices refused, empty and long text, `--to`, `--stop`, `--lines`, names as spelled, and
  a stopped voice service's line not said again by Piper.
- CI's `checks` workflow runs both against the debug build of `packages/tools`, after its `cargo test` (which has
  `sarina_voice.rs`'s own tests: whisper's output, the answer's lines, names, loudness, `--stop`; and
  `packages/tools/tests/sarina_speak.rs`: a stop ends the client, Piper or the player at once, also while other programs on the
  computer hang, and they end with a speaker that is killed).
- In Yggdrasil, the panel's tests cover the tap (start and end a conversation), the 3-minute continuation, the end-of-speech
  detector on synthetic levels (a pause, a click, a noisy room, 20 seconds of silence), the recording's arguments and the
  wave.

## Known limitations

- English only by default; another language needs `LABYRINTH_STT_LANG` and a multilingual whisper model.
- Nothing in Labyrinth downloads the Chatterbox models or makes the voice venv; without them the voice is Piper's.
- The Voice choice in Settings lists Piper voices; the voice service always copies its one reference recording.
- A joking sentence that ends in `[chuckle]` fails on the processor in the voice service (Sarina's `packaging/voiced`
  README).
