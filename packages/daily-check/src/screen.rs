//! The guest's screen, as QEMU's screendump writes it (a binary PPM).

use std::collections::HashMap;

use crate::R;

pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// Red, green, blue for each point.
    pub points: Vec<u8>,
}

pub fn read(ppm: &[u8]) -> R<Picture> {
    let bad = || "not a picture QEMU makes".to_string();
    let mut at = 0;
    let mut word = || -> R<&[u8]> {
        while ppm.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        let from = at;
        while ppm.get(at).is_some_and(|b| !b.is_ascii_whitespace()) {
            at += 1;
        }
        ppm.get(from..at).filter(|w| !w.is_empty() && w.len() < 8).ok_or_else(bad)
    };
    if word()? != b"P6" {
        return Err(bad());
    }
    let mut number = || word().and_then(|w| std::str::from_utf8(w).ok().and_then(|w| w.parse::<usize>().ok()).ok_or_else(bad));
    let (width, height, most) = (number()?, number()?, number()?);
    let points = ppm.get(at + 1..).filter(|p| most == 255 && width * height > 0 && p.len() == width * height * 3).ok_or_else(bad)?;
    Ok(Picture { width, height, points: points.to_vec() })
}

impl Picture {
    /// Whether something is drawn: the most common colour (four bits of each part) leaves at least two points in a hundred to others.
    /// A black screen, one colour, or a lone text cursor or line is nothing.
    pub fn shows_something(&self) -> bool {
        let mut counts: HashMap<[u8; 3], usize> = HashMap::new();
        for p in self.points.as_chunks::<3>().0 {
            *counts.entry([p[0] >> 4, p[1] >> 4, p[2] >> 4]).or_default() += 1;
        }
        let all = self.width * self.height;
        let most = counts.values().max().copied().unwrap_or(all);
        (all - most) * 50 >= all
    }

    /// Whether it is another picture: a tenth of its points have a clearly different colour. The lock screen has the desktop's own
    /// wallpaper, and its sign-in makes it differ in a third of them; a clock, a message or the pointer change far fewer.
    pub fn differs(&self, from: &Picture) -> bool {
        let all = self.width * self.height;
        let points = |p: &Picture| p.points.as_chunks::<3>().0.to_vec();
        let other = |(a, b): &([u8; 3], [u8; 3])| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 16);
        (self.width, self.height) != (from.width, from.height)
            || points(self).into_iter().zip(points(from)).filter(other).count() * 10 >= all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ppm(w: usize, h: usize, at: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
        let mut p = format!("P6\n{w} {h}\n255\n").into_bytes();
        for y in 0..h {
            for x in 0..w {
                p.extend(at(x, y));
            }
        }
        p
    }

    #[test]
    fn a_desktop_and_an_empty_screen() {
        let shows = |p: &[u8]| read(p).unwrap().shows_something();
        assert!(!shows(&ppm(100, 50, |_, _| [0, 0, 0])));
        assert!(!shows(&ppm(100, 50, |x, y| if y == 3 && x < 20 { [200, 200, 200] } else { [0, 0, 0] })), "a line of text");
        assert!(shows(&ppm(100, 50, |x, _| [x as u8 * 2, 40, 90])));
    }

    #[test]
    fn the_same_picture_and_another() {
        let shade = |light: u8, w: usize| read(&ppm(100, 50, |x, y| if x < w { [light; 3] } else { [y as u8, 40, 90] })).unwrap();
        assert!(!shade(200, 0).differs(&shade(200, 9)), "a message on it");
        assert!(!shade(100, 100).differs(&shade(116, 100)), "a shade lighter");
        assert!(shade(100, 100).differs(&shade(117, 100)) && shade(200, 0).differs(&shade(200, 10)));
        assert!(shade(1, 0).differs(&read(&ppm(50, 100, |_, _| [0; 3])).unwrap()), "of another size");
    }

    #[test]
    fn what_is_no_picture() {
        let good = ppm(10, 10, |_, _| [1, 2, 3]);
        assert!(read(&good).is_ok());
        assert!(read(&good[..good.len() - 1]).is_err(), "half written");
        for bad in [&b""[..], b"P6", b"P6\n0 0\n255\n", b"P5\n1 1\n255\nabc", b"P6\nx 1\n255\nabc"] {
            assert!(read(bad).is_err());
        }
    }
}
