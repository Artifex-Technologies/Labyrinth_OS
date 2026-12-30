//! What the guest played: QEMU writes its sound card's output to a WAV file. The test plays one tone and looks for that tone, so a
//! chime of the desktop's own does not count.

/// The tone the guest plays, in Hz, and for how long.
pub const TONE: f64 = 1000.0;
pub const SECONDS: usize = 2;

/// A WAV file with the tone: 16 bits, one channel, 48000 a second.
pub fn tone() -> Vec<u8> {
    let rate = 48_000u32;
    let mut data = Vec::new();
    for i in 0..rate as usize * SECONDS {
        let v = (i as f64 / f64::from(rate) * TONE * std::f64::consts::TAU).sin() * 16_000.0;
        data.extend((v as i16).to_le_bytes());
    }
    let mut w = b"RIFF".to_vec();
    w.extend((36 + data.len() as u32).to_le_bytes());
    w.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    w.extend(rate.to_le_bytes());
    w.extend((rate * 2).to_le_bytes());
    w.extend(b"\x02\0\x10\0data");
    w.extend((data.len() as u32).to_le_bytes());
    w.extend(data);
    w
}

/// Whether half a second in a row of a recording (16 bits, two channels, `rate` a second, after a 44-byte header) is the tone.
pub fn has_tone(wav: &[u8], rate: f64) -> bool {
    let left: Vec<f64> =
        wav.get(44..).unwrap_or_default().as_chunks::<4>().0.iter().map(|f| f64::from(i16::from_le_bytes([f[0], f[1]]))).collect();
    let mut row = 0;
    // a tenth of a second at a time: the tone's share of all there is to hear in it (Goertzel's way of asking for one frequency)
    for part in left.chunks_exact((rate / 10.0) as usize) {
        let power: f64 = part.iter().map(|v| v * v).sum();
        let k = 2.0 * (std::f64::consts::TAU * TONE / rate).cos();
        let (mut a, mut b) = (0.0, 0.0);
        for v in part {
            (a, b) = (v + k * a - b, a);
        }
        let tone = (a * a + b * b - k * a * b) * 2.0 / part.len() as f64;
        row = if power > part.len() as f64 * 100.0 && tone > power * 0.8 { row + 1 } else { 0 };
        if row == 5 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As QEMU records it: two channels, `rate` a second.
    fn recorded(rate: usize, at: impl Fn(f64) -> f64) -> Vec<u8> {
        let mut w = vec![0; 44];
        for i in 0..rate * 2 {
            let v = (at(i as f64 / rate as f64) * 8000.0) as i16;
            w.extend(v.to_le_bytes());
            w.extend(v.to_le_bytes());
        }
        w
    }

    #[test]
    fn the_tone_and_other_sounds() {
        let wave = |hz: f64| move |t: f64| (t * hz * std::f64::consts::TAU).sin();
        assert!(has_tone(&recorded(44_100, wave(TONE)), 44_100.0));
        assert!(has_tone(&recorded(48_000, |t| if t < 1.0 { 0.0 } else { wave(TONE)(t) * 0.1 }), 48_000.0), "late and quiet");
        assert!(!has_tone(&recorded(44_100, wave(440.0)), 44_100.0));
        assert!(!has_tone(&recorded(44_100, |_| 0.0), 44_100.0));
        assert!(!has_tone(&recorded(44_100, |t| if t < 0.2 { wave(TONE)(t) } else { 0.0 }), 44_100.0), "a short chime");
        assert!(!has_tone(b"RIFF", 44_100.0));
    }

    #[test]
    fn the_file_the_guest_plays() {
        let w = tone();
        assert_eq!(w.len(), 44 + 48_000 * 2 * SECONDS);
        assert_eq!((&w[..4], &w[8..16], &w[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
    }
}
