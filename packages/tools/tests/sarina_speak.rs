//! labyrinth-sarina-speak is stopped while it speaks, with stand-ins for the voice service's client, Piper and the player. A
//! pkill, a pgrep and a ps that hang come first in the PATH: the real ones read the command line of every process and wait for as
//! long as one of them holds its memory, and Sarina went on speaking meanwhile (LAB-217).
mod common;
use common::*;
use std::io::Write;
use std::os::unix::net::UnixListener;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const SPEAK: &str = env!("CARGO_BIN_EXE_labyrinth-sarina-speak");
/// Far less than the stand-ins hang, far more than a busy computer needs.
const SOON: Duration = Duration::from_secs(20);

fn soon(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < SOON, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// One of the three goes on for two minutes (`stage`: client, piper or player), the others do their part at once.
struct Speech {
    d: TempDir,
    env: Vec<(String, String)>,
    speaker: Child,
    stage: &'static str,
    _service: Option<UnixListener>,
}

impl Speech {
    /// It speaks: two lines from its standard input, or one text.
    fn new(stage: &'static str, lines: bool) -> Speech {
        let d = TempDir::new();
        let dp = d.0.to_string_lossy().into_owned();
        for dir in ["bin", "tts/voices", "labyrinth-sarina"] {
            std::fs::create_dir_all(d.p(dir)).unwrap();
        }
        write(&d.p("tts/voices/en_US-amy-medium.onnx"), "x");
        for name in ["pkill", "pgrep", "ps", "killall"] {
            stub(&d.p("bin"), name, "sleep 60; :");
        }
        let program = |name: &str, does: &str| {
            let goes_on = format!("echo $$ > {dp}/new && mv {dp}/new {dp}/pid && exec sleep 120");
            stub(&dp, name, &format!("echo {name} >> {dp}/calls\n{}", if name == stage { &goes_on } else { does }))
        };
        let env = [
            ("PATH", format!("{dp}/bin:/usr/bin:/bin")),
            ("HOME", dp.clone()),
            ("XDG_RUNTIME_DIR", dp.clone()),
            ("LABYRINTH_TTS_DIR", d.p("tts")),
            ("LABYRINTH_NO_ENVELOPE", "1".into()),
            ("LABYRINTH_SARINA_VOICE_PROGRAM", program("client", "exit 1")),
            // "python -P -m piper -m MODEL -f WAV"
            ("LABYRINTH_TTS_PYTHON", program("piper", "cat > /dev/null; echo wav > \"$7\"")),
            ("LABYRINTH_PLAYER", program("player", "exit 0")),
        ];
        let env = env.map(|(k, v)| (k.to_string(), v)).to_vec();
        // (the client is asked only when the service's socket is there)
        let service = (stage == "client").then(|| UnixListener::bind(d.p("labyrinth-sarina/voiced.sock")).unwrap());
        let mut c = Command::new(SPEAK);
        c.arg(if lines { "--lines" } else { "One." }).env_clear().envs(env.iter().cloned()).stdin(Stdio::piped());
        let mut speaker = c.spawn().unwrap();
        if lines {
            // (its standard input stays open: it would go on with what comes next)
            speaker.stdin.as_mut().unwrap().write_all(b"One.\nTwo.\n").unwrap();
        }
        let s = Speech { d, env, speaker, stage, _service: service };
        soon(&format!("{stage}: it never speaks"), || exists(&s.d.p("pid")));
        s
    }

    /// The speaker is gone, and soon what spoke is too; nothing was begun after it.
    fn comes_to_its_end(mut self) {
        let what = self.stage;
        soon(&format!("{what}: the speaker goes on"), || self.speaker.try_wait().unwrap().is_some());
        let pid = read(&self.d.p("pid"));
        // (nobody may collect it here, then it stays as a zombie)
        let stat = format!("/proc/{}/stat", pid.trim());
        soon(&format!("{what} goes on after the speaker"), || !read(&stat).contains("(sleep) ") || read(&stat).contains("(sleep) Z"));
        let calls = if what == "player" { "piper\nplayer\n" } else { &format!("{what}\n") };
        assert_eq!(read(&self.d.p("calls")), *calls, "{what}: what was begun");
    }
}

#[test]
fn a_stop_ends_what_speaks_whatever_else_hangs() {
    std::thread::scope(|s| {
        for (stage, lines) in [("client", true), ("client", false), ("piper", true), ("player", true), ("player", false)] {
            s.spawn(move || {
                let speech = Speech::new(stage, lines);
                let start = Instant::now();
                let r = run(SPEAK, &["--stop"], &speech.env);
                assert_eq!((code(&r), out(&r), err(&r)), (0, String::new(), String::new()), "{stage}");
                assert!(start.elapsed() < SOON, "{stage}: the stop took {:?}", start.elapsed());
                let left = || -> Vec<String> {
                    let names = std::fs::read_dir(speech.d.p("labyrinth-sarina")).unwrap();
                    names.map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n != "voiced.sock").collect()
                };
                soon(&format!("{stage}: the recording and the pid file go"), || left().is_empty());
                speech.comes_to_its_end();
            });
        }
    });
}

#[test]
fn a_speaker_that_is_killed_takes_what_speaks_with_it() {
    std::thread::scope(|s| {
        for stage in ["client", "piper", "player"] {
            s.spawn(move || {
                let mut speech = Speech::new(stage, true);
                speech.speaker.kill().unwrap();
                speech.comes_to_its_end();
            });
        }
    });
}
