//! labyrinth-sarina-rest with stand-ins for curl (Ollama) and the voice service.
mod common;
use common::*;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;

const REST: &str = env!("CARGO_BIN_EXE_labyrinth-sarina-rest");

struct Fixture {
    d: TempDir,
    env: Vec<(String, String)>,
}

impl Fixture {
    /// Ollama's answer to /api/ps; None when it is not running.
    fn new(ps: Option<&str>) -> Fixture {
        let d = TempDir::new();
        let dp = d.0.to_string_lossy().into_owned();
        let answer = match ps {
            Some(text) => format!("echo '{text}'"),
            None => "exit 7".into(),
        };
        // the last argument is the address, or after -d the request
        stub(&dp, "curl", &format!("for a; do l=$a; done; echo \"$l\" >> {dp}/calls; case \"$l\" in */api/ps) {answer};; esac"));
        std::fs::create_dir_all(d.p("labyrinth-sarina")).unwrap();
        let env = [("PATH", format!("{dp}:/usr/bin:/bin")), ("HOME", dp.clone()), ("XDG_RUNTIME_DIR", dp)];
        Fixture { d, env: env.map(|(k, v)| (k.to_string(), v)).to_vec() }
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.d.p("calls")).unwrap_or_default().lines().map(String::from).collect()
    }

    /// A voice service that answers the first client: what it was told.
    fn voiced(&self) -> std::sync::mpsc::Receiver<String> {
        let l = UnixListener::bind(self.d.p("labyrinth-sarina/voiced.sock")).unwrap();
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut line = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
            s.write_all(b"{\"ok\": true}\n").unwrap();
            tell.send(line).unwrap();
        });
        told
    }
}

const TWO: &str = r#"{"models":[{"name":"qwen3:8b","model":"qwen3:8b","size":7,"size_vram":7},{"name":"other:latest","model":"other:latest","size":9,"size_vram":3},{"name":"nomic-embed-text:latest","model":"nomic-embed-text:latest","size":3,"size_vram":0}]}"#;
const PS: &str = "http://127.0.0.1:11434/api/ps";

#[test]
fn everything_on_the_card_is_let_go_and_the_voice_too() {
    let f = Fixture::new(Some(TWO));
    let voiced = f.voiced();
    let r = run(REST, &[], &f.env);
    assert_eq!((code(&r), out(&r), err(&r)), (0, String::new(), String::new()));
    assert_eq!(f.calls(), [PS, r#"{"model":"qwen3:8b","keep_alive":0}"#, r#"{"model":"other:latest","keep_alive":0}"#]);
    let told = voiced.recv_timeout(std::time::Duration::from_secs(5)).expect("the voice service is told");
    assert_eq!(told, "{\"op\":\"unload\"}\n");
}

#[test]
fn nothing_loaded_or_nothing_running_is_no_error() {
    for ps in [Some(r#"{"models":[]}"#), Some("<html>"), None] {
        let f = Fixture::new(ps);
        let r = run(REST, &[], &f.env);
        assert_eq!((code(&r), out(&r), err(&r)), (0, String::new(), String::new()), "{ps:?}");
        assert_eq!(f.calls(), [PS], "{ps:?}");
    }
}
