//! labyrinth-sarina-rest with stand-ins for curl (Ollama) and the voice service.
mod common;
use common::*;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};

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

    /// A voice service that answers the first client: what it was told. The client is stopped for a moment while it waits (as when the
    /// computer sleeps), which ends a read that has a time limit.
    fn voiced(&self) -> std::sync::mpsc::Receiver<String> {
        let l = UnixListener::bind(self.d.p("labyrinth-sarina/voiced.sock")).unwrap();
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut line = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
            let client = peer(&s);
            for signal in [libc::SIGSTOP, libc::SIGCONT] {
                std::thread::sleep(std::time::Duration::from_millis(50));
                // SAFETY: a signal to the program that this test started
                assert_eq!(unsafe { libc::kill(client, signal) }, 0);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            s.write_all(b"{\"ok\": true}\n").expect("the program waits for the answer");
            tell.send(line).unwrap();
        });
        told
    }
}

/// The process at the other end of S.
fn peer(s: &UnixStream) -> libc::pid_t {
    let mut c = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut n = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the kernel writes at most `n` bytes, the size of `c`, into it
    let r = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut c).cast(), &raw mut n) };
    assert!(r == 0 && c.pid > 1 && c.pid != std::process::id() as libc::pid_t, "{r} {}", c.pid);
    c.pid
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
