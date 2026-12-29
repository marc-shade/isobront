//! What the Mikro's display shows, from the state alone.

use super::mikro::Turns;
use crate::{Link, Motion, Record, State, TICKS_PER_BAR, TICKS_PER_BEAT, pattern::LANES};
use isobront_proto::{Param, Strip, TrackStatus, VTrack};

/// Letters in a line of the display.
pub const WIDTH: usize = 21;
/// Lines of a page that is only text.
pub const LINES: usize = 7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    /// Lines of up to [`WIDTH`] letters, and what ENTER or PLAY does now.
    Text {
        lines: Vec<String>,
        foot: Option<String>,
    },
    Desk(Desk),
}

/// The chosen strip and the recorder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Desk {
    /// What F1, F2 and F3 let the knob turn, and which of them it is.
    pub tabs: [(&'static str, bool); 3],
    pub time: String,
    /// The recorder's song and what the recorder does, or what PLAY ends on
    /// this computer before it runs the recorder.
    pub song: String,
    pub motion: &'static str,
    pub strip: String,
    pub status: &'static str,
    /// What the knob turns now, as a number and as a part of 0 to 127.
    pub value: String,
    pub bar: Option<(u8, u8)>,
    /// Meter code 0 to 54, if the recorder sends meters.
    pub meter: Option<u8>,
}

/// Breaks a text into lines of up to `WIDTH` letters. What does not fit into
/// `most` lines is left out, and the last line shows that.
pub fn wrap(text: &str, most: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let mut letters: Vec<char> = word.chars().collect();
        let line = lines.last_mut().expect("there is always one");
        let used = line.chars().count();
        if used > 0 && used + 1 + letters.len() <= WIDTH {
            line.push(' ');
            line.extend(letters);
            continue;
        }
        if used > 0 {
            lines.push(String::new());
        }
        while letters.len() > WIDTH {
            let rest = letters.split_off(WIDTH);
            lines.last_mut().expect("there is always one").extend(letters);
            lines.push(String::new());
            letters = rest;
        }
        lines.last_mut().expect("there is always one").extend(letters);
    }
    if lines.len() > most {
        lines.truncate(most);
        if let Some(last) = lines.last_mut() {
            *last = last.chars().take(WIDTH - 1).chain(['~']).collect();
        }
    }
    lines
}

/// One line with a text at each end. The left one is cut where they meet.
pub fn ends(left: &str, right: &str) -> String {
    let room = WIDTH.saturating_sub(right.chars().count() + usize::from(!right.is_empty()));
    let whole = left.chars().count() <= room;
    let left: String =
        if whole { left.into() } else { left.chars().take(room.saturating_sub(1)).chain(['~']).collect() };
    format!("{left:<0$}{right}", WIDTH - right.chars().count().min(WIDTH))
}

impl State {
    /// The recorder's place in the song, as its display writes it.
    pub fn time_text(&self) -> String {
        match (self.timecode, self.position) {
            (Some(time), _) => time.to_string(),
            (None, Some(position)) => {
                let tenths = (position.seconds() * 10.0) as u64;
                let (hours, minutes) = (tenths / 36_000, tenths / 600 % 60);
                format!("{hours:02}:{minutes:02}:{:02}.{}", tenths / 10 % 60, tenths % 10)
            }
            (None, None) => "--:--:--".into(),
        }
    }

    /// What the transport does, as far as it is known.
    pub const fn motion_text(&self) -> &'static str {
        match (self.record, self.motion, self.motion_reported) {
            (Record::Sent, ..) => "Record sent",
            (Record::OutSent, ..) => "Punch out sent",
            (Record::StopSent, Motion::Playing, true) => "Still running",
            (Record::Pressed, Motion::Playing, _) => "Recording",
            (Record::Pressed, ..) => "REC pressed",
            (_, Motion::Unknown, _) => "",
            (_, Motion::Stopped, true) => "Stopped",
            (_, Motion::Stopped, false) => "Stop sent",
            (_, Motion::Playing, true) => "Playing",
            (_, Motion::Playing, false) => "Play sent",
            (_, Motion::Shuttling, _) => "Winding",
        }
    }

    /// The question before a recording, with the tracks it is about.
    pub fn question_text(&self) -> String {
        let armed = self.armed();
        let armed: Vec<_> = (0..16).filter(|i| armed & 1 << i != 0).map(|i| (i + 1).to_string()).collect();
        match &armed[..] {
            _ if !self.tracks_checked => "Checking the tracks".into(),
            [] => "No track is armed".into(),
            [one] => format!("Record on track {one}?"),
            [rest @ .., last] => format!("Record on tracks {} and {last}?", rest.join(", ")),
        }
    }

    /// What the Mikro's display shows now.
    pub fn page(&self) -> Page {
        if let Some(message) = &self.mikro.message {
            return Page::Text { lines: wrap(message, LINES), foot: None };
        }
        if let Some(question) = &self.question {
            let armed = self.tracks_checked && self.armed() != 0;
            let more = match (&question.held, &question.pass) {
                _ if !self.tracks_checked => "",
                (Some(held), _) => held,
                _ if !armed => "Hold REC and press a pad to arm it.",
                (None, Some(pass)) => pass,
                (None, None) => "This replaces what is there now.",
            };
            let mut lines = wrap(&self.question_text(), LINES - 1);
            let room = LINES - 1 - lines.len();
            if room > 0 && !more.is_empty() {
                lines.extend(wrap(more, room));
            }
            let foot = match (question.answered, question.checking) {
                (true, _) => Some("Starting the pass".into()),
                (false, true) => Some("Checking the tracks".into()),
                (false, false) => (armed && question.held.is_none()).then(|| "ENTER starts it".into()),
            };
            return Page::Text { lines, foot };
        }
        if self.pads() {
            return Page::Desk(self.drum_desk());
        }
        let heading = match self.link {
            Link::Online => return Page::Desk(self.desk()),
            Link::Connecting => "Looking for the VS-1680",
            Link::Silent => "The VS-1680 is not answering",
            Link::Lost => "No connection",
        };
        let foot = self.play_ends().map(str::to_owned);
        let most = LINES - usize::from(foot.is_some());
        let mut lines = wrap(heading, most);
        if self.notice != "Looking for the recorder." {
            lines.push(String::new());
            lines.extend(wrap(&self.notice, most - lines.len()));
        }
        Page::Text { lines, foot }
    }

    /// The desk in PAD MODE: bar and beat of what is heard here, the sound
    /// of the pads and the song on this computer. The strip and what the
    /// knob turns stay the recorder's.
    fn drum_desk(&self) -> Desk {
        let local = &self.mikro.local;
        let place =
            |tick: u32| format!("{}.{}", tick / TICKS_PER_BAR + 1, tick % TICKS_PER_BAR / TICKS_PER_BEAT + 1);
        let (song, motion) = if local.open {
            let sound = LANES.get(usize::from(self.mikro.sound)).copied().unwrap_or("--");
            let motion = match (local.span, self.mikro.capture) {
                (None, _) => "SONG STOP",
                (Some(_), true) => "SONG REC",
                (Some(_), false) => "SONG PLAY",
            };
            (sound.to_owned(), motion)
        } else {
            (local.why.clone().unwrap_or_else(|| "No output".into()), "")
        };
        Desk { time: local.heard.map_or("--".into(), place), song, motion, ..self.desk() }
    }

    fn desk(&self) -> Desk {
        let turns = self.mikro.turns;
        let effect = if turns == Turns::Fx2 { "FX2" } else { "FX1" };
        let strip = self.strip(self.selected);
        let name = match self.selected {
            Strip::Track(track) => {
                let take = strip[Param::Take].get().and_then(|take| VTrack::new(track, take));
                match take.and_then(|take| self.audio.names.get(&take)).filter(|name| !name.trim().is_empty())
                {
                    Some(name) => format!("T{} {}", track + 1, name.trim()),
                    None => format!("Track {}", track + 1),
                }
            }
            Strip::Input(input) => format!("Input {}", input + 1),
        };
        let muted = strip.muted(self.selected).get() == Some(true);
        let status = match (self.selected, strip.track_status()) {
            _ if muted => "MUTE",
            (Strip::Input(_), _) => "",
            (_, None) => "--",
            (_, Some(TrackStatus::Arm)) => "ARMED",
            (_, Some(TrackStatus::Source)) => "SRC",
            (_, Some(TrackStatus::Play | TrackStatus::Mute)) => "PLAY",
        };
        let param = turns.param();
        let (song, motion) = match self.play_ends() {
            Some(what) => (what, ""),
            None => (self.song.as_deref().unwrap_or("--").trim(), self.motion_text()),
        };
        // A linked pair has its sends on the first of the two.
        let owner = if param.is_shared() { self.leader(self.selected) } else { Some(self.selected) };
        let value = owner.and_then(|owner| self.strip(owner)[param].get());
        Desk {
            tabs: [
                ("LEVEL", turns == Turns::Level),
                ("PAN", turns == Turns::Pan),
                (effect, matches!(turns, Turns::Fx1 | Turns::Fx2)),
            ],
            time: self.time_text(),
            song: song.into(),
            motion,
            strip: name,
            status,
            value: value.map_or("--".into(), |value| param.text(value)),
            bar: value
                .map(|value| if turns == Turns::Pan { (value.min(64), value.max(64)) } else { (0, value) }),
            meter: strip.meter.filter(|_| self.meters_on.get() == Some(1)),
        }
    }
}

impl Page {
    /// As lines of text, for a terminal.
    pub fn text(&self) -> String {
        match self {
            Self::Text { lines, foot } => {
                let foot = foot.iter().map(|foot| format!("[{foot}]"));
                lines.iter().cloned().chain(foot).collect::<Vec<_>>().join("\n")
            }
            Self::Desk(desk) => {
                let tab = |(name, on): &(&str, bool)| if *on { format!("[{name}]") } else { (*name).into() };
                [
                    desk.tabs.iter().map(tab).collect::<Vec<_>>().join("  "),
                    desk.time.clone(),
                    ends(&desk.song, desk.motion),
                    ends(&desk.strip, desk.status),
                    desk.value.clone(),
                ]
                .join("\n")
            }
        }
    }
}
