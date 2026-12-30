//! A root shell in the guest over a virtio port. One line there: a script in base64. One line back: its output in base64, a space,
//! its exit code. The guest's side is guest/shell.service, a unit on the test disk (disk.rs).

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::R;

/// More than any script here says: a guest that talks without end is stopped at this.
const MOST: usize = 8 << 20;
const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            s.push(if i <= c.len() { char::from(DIGITS[(n >> (18 - 6 * i)) as usize & 63]) } else { '=' });
        }
    }
    s
}

pub fn decode(s: &[u8]) -> R<Vec<u8>> {
    let s = s.strip_suffix(b"==").or(s.strip_suffix(b"=")).unwrap_or(s);
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for c in s.chunks(4) {
        let mut n = 0u32;
        for i in 0..4 {
            let v = match c.get(i) {
                Some(b) => DIGITS.iter().position(|d| d == b).ok_or("the guest's answer is not base64")?,
                None => 0,
            };
            n = n << 6 | v as u32;
        }
        out.extend(&n.to_be_bytes()[1..c.len().max(1)]);
    }
    Ok(out)
}

/// What a script said, both outputs together, and its exit code.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub code: i32,
    pub text: String,
}

/// Connects to one of QEMU's sockets. When QEMU stands still nobody accepts, and a plain connect then waits without an end: the thread
/// that does it is left behind, and ends with QEMU.
pub fn connect(socket: &Path, limit: Duration) -> R<UnixStream> {
    let (tell, hear) = std::sync::mpsc::channel();
    let path = socket.to_path_buf();
    std::thread::spawn(move || tell.send(UnixStream::connect(path)));
    let s = hear.recv_timeout(limit).map_err(|_| "QEMU does not accept a connection")?.map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(limit)).map_err(|e| e.to_string())?;
    Ok(s)
}

/// Runs a script in the guest. An error: the guest did not answer in time.
pub fn ask(socket: &Path, script: &str, limit: Duration) -> R<Said> {
    static N: AtomicU64 = AtomicU64::new(1);
    // its answer begins with this: what a script that ran out of time still says is not the answer to the next one
    let name = format!("daily-check-{}\n", N.fetch_add(1, Ordering::Relaxed));
    let end = Instant::now() + limit;
    let mut s = connect(socket, limit).map_err(|e| format!("cannot reach the guest's shell: {e}"))?;
    let io = |e: std::io::Error| format!("the guest's shell: {e}");
    s.set_read_timeout(Some(Duration::from_millis(500))).map_err(io)?;
    s.write_all(format!("{}\n", encode(format!("echo {name}{script}").as_bytes())).as_bytes()).map_err(io)?;
    let mut piece = [0u8; 1 << 16];
    let mut said: Vec<u8> = Vec::new();
    while Instant::now() < end {
        match s.read(&mut piece) {
            Ok(0) => return Err("the guest's shell closed".into()),
            Ok(n) => said.extend(&piece[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => continue,
            Err(e) => return Err(io(e)),
        }
        while let Some(at) = said.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = said.drain(..=at).collect();
            if let Some(answer) = answer(&line[..at], &name) {
                return Ok(answer);
            }
        }
        if said.len() > MOST {
            return Err("the guest's answer is too long".into());
        }
    }
    Err(format!("no answer from the guest within {} s", limit.as_secs()))
}

/// A line "BASE64 CODE" that answers the script of this name.
fn answer(line: &[u8], name: &str) -> Option<Said> {
    let at = line.iter().rposition(|b| *b == b' ')?;
    let code = std::str::from_utf8(&line[at + 1..]).ok()?.parse().ok()?;
    let text = String::from_utf8_lossy(&decode(&line[..at]).ok()?).strip_prefix(name)?.to_string();
    Some(Said { code, text })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn base64_both_ways() {
        for (plain, coded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE=")] {
            assert_eq!(encode(plain.as_bytes()), coded);
            assert_eq!(decode(coded.as_bytes()).unwrap(), plain.as_bytes());
        }
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(decode(encode(&all).as_bytes()).unwrap(), all);
        assert!(decode(b"Zm9*").is_err());
    }

    /// A guest that says `before` as soon as somebody connects, then answers the script: its name and `answer` (None: never).
    fn guest(name: &str, before: &[u8], answer: Option<&'static str>) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("daily-shell-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let l = UnixListener::bind(&p).unwrap();
        let before = before.to_vec();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.write_all(&before).unwrap();
            let mut got = Vec::new();
            let mut b = [0u8; 1];
            while got.last() != Some(&b'\n') && s.read(&mut b).unwrap() > 0 {
                got.push(b[0]);
            }
            let script = String::from_utf8(decode(got.trim_ascii_end()).unwrap()).unwrap();
            let (first, rest) = script.split_once('\n').unwrap();
            assert_eq!(rest, "echo hello");
            match answer {
                Some(a) => {
                    let said = format!("{}\n{a}", first.strip_prefix("echo ").unwrap());
                    s.write_all(format!("{} 3\n", encode(said.as_bytes())).as_bytes()).unwrap();
                }
                None => std::thread::sleep(Duration::from_secs(5)),
            }
        });
        p
    }

    #[test]
    fn a_script_and_its_answer() {
        // before it: an earlier script's late answer, and half a line of something else
        let late = format!("{} 0\nold\n", encode(b"daily-check-0\nup\n"));
        let p = guest("ok", late.as_bytes(), Some("hello\n"));
        let said = ask(&p, "echo hello", Duration::from_secs(5)).unwrap();
        assert_eq!(said, Said { code: 3, text: "hello\n".into() });
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn a_guest_that_does_not_answer() {
        let p = guest("mute", b"", None);
        assert!(ask(&p, "echo hello", Duration::from_millis(700)).unwrap_err().contains("no answer"));
        std::fs::remove_file(&p).unwrap();
        assert!(ask(&p, "echo hello", Duration::from_secs(1)).unwrap_err().contains("cannot reach"));
    }

    #[test]
    fn a_qemu_that_stands_still() {
        // it listens and never accepts: connections pile up until the next one waits, and what is written is not taken
        let p = std::env::temp_dir().join(format!("daily-shell-{}-still", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let _l = UnixListener::bind(&p).unwrap();
        let long = "x".repeat(4 << 20);
        let started = Instant::now();
        assert!(ask(&p, &long, Duration::from_millis(500)).is_err());
        assert!(started.elapsed() < Duration::from_secs(10), "the limit holds while writing too");
        std::fs::remove_file(p).unwrap();
    }
}
