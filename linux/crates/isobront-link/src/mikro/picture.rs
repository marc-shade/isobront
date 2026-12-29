//! A page of the Mikro as the dots of its display.

use super::font::LETTERS;
use isobront_engine::{Desk, Page, ends};

pub const WIDTH: usize = 128;
pub const HEIGHT: usize = 64;
/// The display takes the picture in this many parts, from the top down.
pub const PARTS: usize = 4;
/// Each has two rows of eight dots.
pub const PART: usize = 2 * WIDTH;

/// Room for a letter, with the gap to the next one.
const LETTER: usize = 6;
/// From one line of a text to the next.
const LINE: usize = 9;
/// Where the bar of the value ends and its number begins.
const BAR: usize = 98;
/// The highest code of a level meter.
const LOUDEST: usize = 54;

/// One byte is eight dots below each other, the top one in bit 0. Set is dark.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture([u8; PARTS * PART]);

impl Picture {
    pub const EMPTY: Self = Self([0; PARTS * PART]);

    pub fn of(page: &Page) -> Self {
        let mut picture = Self::EMPTY;
        match page {
            Page::Text { lines, foot } => {
                for (i, line) in lines.iter().enumerate() {
                    picture.text(1, i * LINE + 1, line);
                }
                if let Some(foot) = foot {
                    let y = HEIGHT - LINE;
                    picture.text((WIDTH - foot.chars().count().min(21) * LETTER) / 2, y + 1, foot);
                    picture.reverse(0, y, WIDTH, LINE);
                }
            }
            Page::Desk(desk) => picture.desk(desk),
        }
        picture
    }

    pub fn part(&self, number: usize) -> &[u8] {
        &self.0[number * PART..][..PART]
    }

    fn desk(&mut self, desk: &Desk) {
        // Right above F1, F2 and F3.
        for (i, (name, on)) in desk.tabs.iter().enumerate() {
            let (left, width) = (i * 43, 42);
            self.text(left + (width - name.len() * LETTER).div_ceil(2), 1, name);
            if *on {
                self.reverse(left, 0, width, LINE);
            }
        }
        self.time(&desk.time);
        self.text(1, 28, &ends(&desk.song, desk.motion));
        self.text(1, 38, &ends(&desk.strip, desk.status));
        let number = desk.value.chars().count().min(4);
        self.text(WIDTH - number * LETTER, 49, &desk.value);
        // The whole of it as a line, so that nothing at all shows as a place.
        self.fill(1, 52, BAR - 1, 1);
        if let Some((from, to)) = desk.bar {
            let at = |value: u8| 1 + usize::from(value.min(127)) * (BAR - 3) / 127;
            self.fill(at(from), 49, at(to) - at(from) + 2, 7);
        }
        if let Some(meter) = desk.meter {
            self.fill(1, 59, usize::from(meter).min(LOUDEST) * (WIDTH - 2) / LOUDEST, 3);
        }
    }

    /// In figures of twice the size. Colons and dots are narrower than those,
    /// or a time code would not fit.
    fn time(&mut self, time: &str) {
        let room = |c: char| if c.is_ascii_digit() || c == '-' { 2 * LETTER } else { LETTER };
        let mut x = WIDTH.saturating_sub(time.chars().map(room).sum()) / 2;
        for c in time.chars() {
            // The dots of a colon are its second and third column.
            let from = if room(c) == LETTER { 1 } else { 0 };
            for (i, column) in letter(c)[from..].iter().take(room(c) / 2 - 1).enumerate() {
                for y in (0..7).filter(|y| column >> y & 1 != 0) {
                    self.fill(x + 2 * i, 12 + 2 * y, 2, 2);
                }
            }
            x += room(c);
        }
    }

    fn text(&mut self, x: usize, y: usize, text: &str) {
        for (i, c) in text.chars().enumerate() {
            for (dx, column) in letter(c).iter().enumerate() {
                for dy in (0..7).filter(|dy| column >> dy & 1 != 0) {
                    self.dot(x + i * LETTER + dx, y + dy, |byte, bit| *byte |= bit);
                }
            }
        }
    }

    fn fill(&mut self, x: usize, y: usize, width: usize, height: usize) {
        self.each(x, y, width, height, |byte, bit| *byte |= bit);
    }

    fn reverse(&mut self, x: usize, y: usize, width: usize, height: usize) {
        self.each(x, y, width, height, |byte, bit| *byte ^= bit);
    }

    fn each(&mut self, x: usize, y: usize, width: usize, height: usize, change: impl Fn(&mut u8, u8)) {
        for y in y..y + height {
            for x in x..x + width {
                self.dot(x, y, &change);
            }
        }
    }

    /// Nothing is drawn beside the display.
    fn dot(&mut self, x: usize, y: usize, change: impl Fn(&mut u8, u8)) {
        if x < WIDTH && y < HEIGHT {
            change(&mut self.0[y / 8 * WIDTH + x], 1 << (y % 8));
        }
    }
}

/// A name can have signs that are not in the font.
fn letter(c: char) -> [u8; 5] {
    let known = (c as usize).checked_sub(32).and_then(|at| LETTERS.get(at));
    known.copied().unwrap_or(LETTERS['?' as usize - 32])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Two rows of dots in one line of text.
    fn as_text(picture: &Picture) -> String {
        let set = |x: usize, y: usize| picture.0[y / 8 * WIDTH + x] >> (y % 8) & 1 != 0;
        let mut text = String::new();
        for y in (0..HEIGHT).step_by(2) {
            let line: String = (0..WIDTH)
                .map(|x| match (set(x, y), set(x, y + 1)) {
                    (false, false) => '.',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (true, true) => '█',
                })
                .collect();
            text += line.trim_end_matches('.');
            text.push('\n');
        }
        text
    }

    #[track_caller]
    fn looks_like(name: &str, page: &Page) {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("src/mikro/pages/{name}.txt"));
        let drawn = as_text(&Picture::of(page));
        let wanted = std::fs::read_to_string(&file).unwrap_or_default();
        assert!(drawn == wanted, "{} is not what was drawn:\n{drawn}", file.display());
    }

    fn desk() -> Desk {
        Desk {
            tabs: [("LEVEL", true), ("PAN", false), ("FX1", false)],
            time: "01:23:14.0".into(),
            song: "Jungle 172".into(),
            motion: "Playing",
            strip: "T5 Snare 2".into(),
            status: "ARMED",
            value: "100".into(),
            bar: Some((0, 100)),
            meter: Some(40),
        }
    }

    #[test]
    fn a_page_is_drawn_as_it_was_agreed() {
        looks_like("desk", &Page::Desk(desk()));
        let pan = Desk {
            tabs: [("LEVEL", false), ("PAN", true), ("FX2", false)],
            time: "23:59:59:29".into(),
            song: "A song with a long name".into(),
            motion: "Punch out sent",
            strip: "T16 Überlänge Straße".into(),
            status: "PLAY",
            value: "L24".into(),
            bar: Some((40, 64)),
            meter: None,
        };
        looks_like("pan", &Page::Desk(pan));
        let unknown = Desk {
            time: "--:--:--".into(),
            song: "--".into(),
            motion: "",
            strip: "Track 1".into(),
            status: "--",
            value: "--".into(),
            bar: None,
            meter: Some(0),
            ..desk()
        };
        looks_like("unknown", &Page::Desk(unknown));
        let lines = ["Record on tracks 3", "and 5?", "This replaces what is", "there now."];
        let question =
            Page::Text { lines: lines.map(Into::into).into(), foot: Some("ENTER starts it".into()) };
        looks_like("question", &question);
        let refusal = isobront_engine::Refusal::TracksUnchecked.to_string();
        looks_like("refusal", &Page::Text { lines: isobront_engine::wrap(&refusal, 7), foot: None });
        // The question about a Tracker pass, as the connected test waits for it.
        let lines = ["Record on tracks 11", "and 12?", "Individual pair 2 of", "4 to T11 + T12"];
        let tracker =
            Page::Text { lines: lines.map(Into::into).into(), foot: Some("ENTER starts it".into()) };
        looks_like("tracker", &tracker);
    }

    /// PAD MODE: bar and beat of what is heard, the sound of the pads and
    /// the song on this computer. The rest is the desk.
    #[test]
    fn the_page_of_the_pads_is_drawn() {
        let pads = Desk { time: "12.3".into(), song: "Reese".into(), motion: "SONG REC", ..desk() };
        looks_like("pads", &Page::Desk(pads));
        let resting = Desk { time: "--".into(), song: "No output".into(), motion: "", ..desk() };
        looks_like("pads-closed", &Page::Desk(resting));
    }

    /// Whatever a page holds, nothing is drawn beside the display.
    #[test]
    fn too_much_of_everything_is_cut() {
        let long = "x".repeat(300);
        let much = Desk {
            time: long.clone(),
            song: long.clone(),
            strip: long.clone(),
            value: long.clone(),
            bar: Some((0, 255)),
            meter: Some(255),
            ..desk()
        };
        Picture::of(&Page::Desk(much));
        let much = Page::Text { lines: vec![long.clone(); 40], foot: Some(long) };
        assert!(Picture::of(&much) != Picture::EMPTY);
    }

    #[test]
    fn the_four_parts_are_the_picture_from_the_top_down() {
        let mut picture = Picture::EMPTY;
        picture.fill(3, 0, 1, 1);
        picture.fill(5, 63, 1, 1);
        assert_eq!((picture.part(0)[3], picture.part(3)[WIDTH + 5]), (1, 0x80));
        assert_eq!((0..PARTS).flat_map(|i| picture.part(i)).filter(|b| **b != 0).count(), 2);
    }
}
