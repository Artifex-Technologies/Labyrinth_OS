//! QEMU's own socket (QMP): keys and pictures.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::shell::connect;
use crate::R;

pub struct Qmp {
    from: BufReader<UnixStream>,
    to: UnixStream,
}

impl Qmp {
    pub fn open(socket: &Path) -> R<Qmp> {
        let e = |e: std::io::Error| format!("QEMU's socket: {e}");
        let to = connect(socket, Duration::from_secs(20)).map_err(|e| format!("QEMU's socket: {e}"))?;
        to.set_read_timeout(Some(Duration::from_secs(20))).map_err(e)?;
        let mut q = Qmp { from: BufReader::new(to.try_clone().map_err(e)?), to };
        q.line()?; // the greeting
        q.ask("qmp_capabilities", json!({}))?;
        Ok(q)
    }

    fn line(&mut self) -> R<Value> {
        let mut l = String::new();
        match self.from.read_line(&mut l) {
            Ok(n) if n > 0 => serde_json::from_str(&l).map_err(|e| format!("QEMU's socket: {e}")),
            Ok(_) => Err("QEMU closed its socket".into()),
            Err(e) => Err(format!("QEMU's socket: {e}")),
        }
    }

    pub fn ask(&mut self, what: &str, with: Value) -> R<Value> {
        let line = json!({"execute": what, "arguments": with}).to_string() + "\n";
        self.to.write_all(line.as_bytes()).map_err(|e| format!("QEMU's socket: {e}"))?;
        // events come in between
        loop {
            let mut answer = self.line()?;
            if let Some(e) = answer.get("error") {
                return Err(format!("QEMU refuses {what}: {e}"));
            }
            if let Some(r) = answer.get_mut("return") {
                return Ok(r.take());
            }
        }
    }

    pub fn type_text(&mut self, text: &str) -> R<()> {
        for c in text.chars() {
            let keys: Vec<Value> = keys_of(c)?.iter().map(|k| json!({"type": "qcode", "data": k})).collect();
            self.ask("send-key", json!({"keys": keys, "hold-time": 40}))?;
            std::thread::sleep(Duration::from_millis(90));
        }
        Ok(())
    }
}

/// The keys of a US keyboard for what is typed here: small letters, digits, the minus and Enter.
fn keys_of(c: char) -> R<Vec<String>> {
    Ok(vec![match c {
        'a'..='z' | '0'..='9' => c.to_string(),
        '-' => "minus".into(),
        '\n' => "ret".into(),
        _ => return Err(format!("no key for {c:?}")),
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn keys_and_answers_between_events() {
        let p = std::env::temp_dir().join(format!("daily-qmp-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let l = UnixListener::bind(&p).unwrap();
        let qemu = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let (mut to, from) = (s.try_clone().unwrap(), BufReader::new(s));
            to.write_all(b"{\"QMP\": {}}\n").unwrap();
            let mut got = Vec::new();
            for line in from.lines() {
                let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
                to.write_all(b"{\"event\": \"RESET\"}\n").unwrap();
                let bad = v["execute"] == "screendump";
                to.write_all(if bad { b"{\"error\": {\"desc\": \"no\"}}\n" } else { b"{\"return\": {}}\n" }).unwrap();
                got.push(v);
            }
            got
        });
        let mut q = Qmp::open(&p).unwrap();
        q.type_text("a-\n").unwrap();
        assert!(q.type_text("é").is_err());
        assert!(q.ask("screendump", json!({})).unwrap_err().contains("refuses screendump"));
        drop(q);
        let got = qemu.join().unwrap();
        let keys: Vec<&str> =
            got.iter().filter(|v| v["execute"] == "send-key").map(|v| v["arguments"]["keys"][0]["data"].as_str().unwrap()).collect();
        assert_eq!(keys, ["a", "minus", "ret"]);
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn the_passwords_can_be_typed() {
        for p in [crate::disk::PASSWORD, crate::disk::WRONG_PASSWORD] {
            assert!(p.chars().all(|c| keys_of(c).is_ok()));
        }
    }
}
