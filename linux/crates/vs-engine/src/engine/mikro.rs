//! A Maschine Mikro as the recorder's remote control: what its buttons, pads
//! and knob do, and what its lamps show. How it is reached is not known here.
//! What its display shows is in `page.rs`.

use super::{Engine, STATUS, ms, page::Page, question::Pass, read_group};
use crate::{Command, Control, Link, Motion, Playback, Refusal, State};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use vs_proto::{Bus, Mmc, Param, SendPart, Strip, TrackStatus, Unit};

/// A question that nobody answers on the Mikro closes after this.
const QUESTION: Duration = ms(30_000);
/// The display has named the tracks for this long before a yes counts for them.
const READ: Duration = ms(300);
/// How long the recorder has to say which tracks are armed, after a yes.
const YES_WAITS: Duration = ms(1500);
/// How long a sentence takes the place of the page.
const MESSAGE: Duration = ms(2500);
/// Steps of the knob that wait for the recorder longer than this are dropped.
const STEPS_KEPT: Duration = ms(1000);
/// For how long the knob owns the value that it set: see `surface.rs`.
const GRIP: Duration = ms(500);
/// A value that the recorder said this long ago is asked for again.
const FRESH: Duration = ms(250);
/// Steps that come faster than this count twice, and four times.
const QUICK: Duration = ms(40);
const QUICKER: Duration = ms(20);
const BLINK: u128 = 500;

const DARK: u8 = 0;
const GLOW: u8 = 3;
const BRIGHT: u8 = 31;

/// Its buttons, by what is printed on them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Button {
    F1,
    F2,
    F3,
    Main,
    Nav,
    /// The arrows beside NAV.
    Previous,
    Next,
    Enter,
    Browse,
    Sampling,
    Group,
    NoteRepeat,
    Restart,
    /// The arrows beside RESTART.
    Back,
    Ahead,
    Grid,
    Play,
    Rec,
    Erase,
    Shift,
    Scene,
    Pattern,
    PadMode,
    View,
    Duplicate,
    Select,
    Solo,
    Mute,
    /// The knob, pushed in. It has no lamp.
    Knob,
}

impl Button {
    pub const COUNT: usize = 29;
    pub const ALL: [Self; Self::COUNT] = [
        Self::F1,
        Self::F2,
        Self::F3,
        Self::Main,
        Self::Nav,
        Self::Previous,
        Self::Next,
        Self::Enter,
        Self::Browse,
        Self::Sampling,
        Self::Group,
        Self::NoteRepeat,
        Self::Restart,
        Self::Back,
        Self::Ahead,
        Self::Grid,
        Self::Play,
        Self::Rec,
        Self::Erase,
        Self::Shift,
        Self::Scene,
        Self::Pattern,
        Self::PadMode,
        Self::View,
        Self::Duplicate,
        Self::Select,
        Self::Solo,
        Self::Mute,
        Self::Knob,
    ];
}

/// What a hand did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Touch {
    Press(Button),
    Release(Button),
    /// Steps of the knob, to the right if above 0.
    Turn(i8),
    /// Pads count from 0, which is the lower left one.
    Hit {
        pad: u8,
        pressure: u16,
    },
    Lift(u8),
}

/// What the pads do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MikroMode {
    /// Choose the track.
    #[default]
    Select,
    Mute,
    Solo,
}

impl MikroMode {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Select => "choose a track",
            Self::Mute => "mute tracks",
            Self::Solo => "solo tracks",
        }
    }
}

/// Which setting of the chosen strip the knob turns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Turns {
    #[default]
    Level,
    Pan,
    Fx1,
    Fx2,
}

impl Turns {
    pub const fn param(self) -> Param {
        match self {
            Self::Level => Param::Level,
            Self::Pan => Param::Pan,
            Self::Fx1 => Param::Send(Bus::Fx(Unit::Fx1), SendPart::Level),
            Self::Fx2 => Param::Send(Bus::Fx(Unit::Fx2), SendPart::Level),
        }
    }
}

/// The Mikro as it stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mikro {
    /// It is used whenever it is plugged in.
    pub on: bool,
    /// It is plugged in and works.
    pub open: bool,
    pub mode: MikroMode,
    pub turns: Turns,
    /// SHIFT is held.
    pub shift: bool,
    /// REC is held: a pad arms its track.
    pub arming: bool,
    /// A sentence that its display shows for a moment instead of the page.
    pub message: Option<String>,
}

impl Mikro {
    /// What is wrong with it begins with this in [`Ports::troubles`](crate::Ports).
    pub const NAME: &str = "The Maschine Mikro";
}

impl State {
    pub fn mikro_trouble(&self) -> Option<&str> {
        self.ports.troubles.iter().find(|trouble| trouble.starts_with(Mikro::NAME)).map(String::as_str)
    }

    /// Whether the Mikro is there and used.
    pub fn mikro_text(&self) -> &'static str {
        match (self.mikro.on, self.mikro.open) {
            (false, _) => "not used",
            (_, true) => "connected",
            _ if self.mikro_trouble().is_some() => "does not work",
            _ => "not found",
        }
    }
}

impl Default for Mikro {
    fn default() -> Self {
        Self {
            on: true,
            open: false,
            mode: MikroMode::default(),
            turns: Turns::default(),
            shift: false,
            arming: false,
            message: None,
        }
    }
}

/// How bright each lamp is, from 0 to 31.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lamps {
    /// As in [`Button::ALL`].
    pub buttons: [u8; Button::COUNT],
    pub warm: [u8; 16],
    /// Only pads 9 to 16 have a blue light too.
    pub blue: [u8; 8],
}

/// A wind button that is held.
#[derive(Clone, Copy)]
struct Winding {
    button: Button,
    /// The recorder played before.
    played: bool,
    /// How often the transport had been told something when it was told to wind.
    moved: u64,
}

/// ENTER was pressed for these tracks. Recording waits until the recorder
/// has said once more, after the press, that it is those.
#[derive(Clone, Copy)]
struct Yes {
    question: u64,
    tracks: u16,
    at: Duration,
}

#[derive(Clone, Copy)]
struct Named {
    question: u64,
    tracks: u16,
    since: Duration,
}

#[derive(Default)]
pub(super) struct Player {
    winding: Option<Winding>,
    /// REC is held, and whether a pad was struck meanwhile.
    rec: Option<bool>,
    message_ends: Duration,
    /// Steps of the knob that wait for the value that the recorder has.
    steps: i16,
    /// The value that was asked for them. They move no other one.
    asked: Option<(Strip, Param)>,
    turned: Option<Duration>,
    /// What the knob set last.
    set: Option<(Strip, Param, Duration)>,
    /// The tracks that the open question names on the display.
    named: Option<Named>,
    yes: Option<Yes>,
    /// The open question was asked here.
    mine: Option<u64>,
}

impl Engine {
    /// Does what a window or the command line asks for beside the recorder.
    pub fn control(&mut self, control: Control, now: Duration) -> Result<(), Refusal> {
        self.now = now;
        match control {
            Control::Ask => return self.ask_to_record(None),
            Control::Start { question, tracks } => {
                let open = self.state.question.as_ref();
                if !open.is_some_and(|open| open.number == question) {
                    return Err(Refusal::NotAsked);
                }
                self.command(Command::Record { tracks }, now)?;
            }
            Control::Close { question } => {
                let open = self.state.question.take_if(|open| open.number == question);
                if open.is_some_and(|question| question.answered) {
                    self.mikro_says("The Tracker pass did not start. The window says why.");
                }
            }
            Control::Select { strip } if Strip::from_index(strip.index()) != Some(strip) => {
                return Err(Refusal::OutOfRange);
            }
            Control::Select { strip } => self.select(strip),
            Control::Mikro { on } => {
                if !on {
                    self.mikro_open(false, now);
                }
                self.state.mikro.on = on;
            }
        }
        Ok(())
    }

    /// As it was used the last time.
    pub fn mikro_chosen(&mut self, on: bool, mode: MikroMode) {
        (self.state.mikro.on, self.state.mikro.mode) = (on, mode);
    }

    /// What is held says nothing about another recorder or song.
    pub(super) fn mikro_forgets(&mut self) {
        self.player = Player { message_ends: self.player.message_ends, ..Player::default() };
        self.state.mikro.arming = false;
    }

    /// A wind button is held. The recorder winds until it is let go.
    pub(super) const fn mikro_winds(&self) -> bool {
        self.player.winding.is_some()
    }

    /// It was plugged in, or went away. Then nothing is held any more. One
    /// that went away takes the open question with it, whoever asked: its
    /// display showed it, and somebody was perhaps about to answer there.
    pub fn mikro_open(&mut self, open: bool, now: Duration) {
        self.now = now;
        self.end_winding(None);
        let went = self.state.mikro.open && !open;
        if went || self.state.question.as_ref().is_some_and(|q| self.player.mine == Some(q.number)) {
            self.state.question = None;
        }
        self.player = Player::default();
        let mikro = &mut self.state.mikro;
        (mikro.open, mikro.shift, mikro.arming, mikro.message) = (open, false, false, None);
    }

    /// Reports from it were lost, so a button that was let go meanwhile may
    /// still count as held. Nothing is held any more: a button that really
    /// is has to be pressed again.
    pub fn mikro_let_go(&mut self, now: Duration) {
        self.now = now;
        self.end_winding(None);
        self.player.rec = None;
        (self.state.mikro.shift, self.state.mikro.arming) = (false, false);
    }

    /// The display begins to show another page. What it named until now is
    /// not there for certain any more.
    pub fn mikro_draws(&mut self, now: Duration) {
        self.now = now;
        self.player.named = None;
    }

    pub fn mikro_touched(&mut self, touch: Touch, now: Duration) {
        self.mikro_touched_at(touch, now, now);
    }

    /// `at` is when it was touched. That can be a while before `now`, and how
    /// quickly the knob was turned is told from it.
    pub fn mikro_touched_at(&mut self, touch: Touch, at: Duration, now: Duration) {
        self.now = now;
        if !self.state.mikro.open {
            return;
        }
        match touch {
            Touch::Press(button) => self.press_button(button),
            Touch::Release(button) => self.release_button(button),
            Touch::Turn(steps) => self.turn_knob(steps, at.min(now)),
            Touch::Hit { pad, .. } if pad < 16 => self.hit(pad),
            Touch::Hit { .. } | Touch::Lift(_) => {}
        }
    }

    /// This page went to the display. Only what the state still says was read there.
    pub fn mikro_drawn(&mut self, page: &Page, now: Duration) {
        self.now = now;
        if *page != self.state.page() {
            // Something else is there now, so nothing of this is read any more.
            self.player.named = None;
            return;
        }
        let question = self.state.question.as_ref().filter(|_| self.state.tracks_checked);
        let question = question.filter(|_| self.state.mikro.message.is_none()).map(|q| q.number);
        let tracks = self.state.armed();
        let same = |named: &Named| (Some(named.question), named.tracks) == (question, tracks);
        self.player.named = self
            .player
            .named
            .filter(same)
            .or_else(|| question.map(|question| Named { question, tracks, since: self.now }));
    }

    pub(super) fn mikro_says(&mut self, text: impl Into<String>) {
        if self.state.mikro.open {
            self.state.mikro.message = Some(text.into());
            self.player.message_ends = self.now + MESSAGE;
        }
    }

    pub(super) fn look_after_mikro(&mut self) {
        if self.now >= self.player.message_ends {
            self.state.mikro.message = None;
        }
        if self.player.turned.is_some_and(|at| self.now - at >= STEPS_KEPT) {
            self.drop_steps();
        }
        self.yes_on();
    }

    fn told(&mut self, command: Command) -> bool {
        let done = self.ask_for(command, self.now);
        if !done {
            self.mikro_says(self.state.notice.clone());
        }
        done
    }

    fn run(&mut self, action: Mmc) -> bool {
        self.told(Command::Transport { action, confirmed: false })
    }

    /// A finger beside the button must not change what is being recorded.
    fn may_change(&mut self) -> bool {
        let recording = self.state.record.is_on();
        if recording {
            self.mikro_says(Refusal::Recording.to_string());
        }
        !recording
    }

    /// Takes away what covers the page. True if this press was the answer to that.
    fn uncover(&mut self, button: Option<Button>) -> bool {
        let message = self.state.mikro.message.take().is_some();
        if self.state.question.is_some() {
            match button {
                Some(Button::Enter) => self.yes(),
                _ => (self.state.question, self.player.yes) = (None, None),
            }
            return true;
        }
        message && button == Some(Button::Main)
    }

    fn press_button(&mut self, button: Button) {
        self.state.mikro.shift |= button == Button::Shift;
        if self.uncover(Some(button)) {
            return;
        }
        match button {
            Button::Play => {
                self.player.winding = None;
                let recorder = matches!(self.state.motion, Motion::Playing | Motion::Shuttling);
                let song = self.state.session.playback != Playback::Stopped;
                let runs = recorder || song || self.state.record.is_on();
                self.run(if runs { Mmc::Stop } else { Mmc::Play });
            }
            Button::Rec if self.state.record.is_on() => _ = self.run(Mmc::PunchOut),
            Button::Rec => (self.player.rec, self.state.mikro.arming) = (Some(false), true),
            Button::Restart if self.may_change() => _ = self.run(Mmc::LocateZero),
            Button::Back | Button::Ahead if self.player.winding.is_none() && self.may_change() => {
                let played = self.state.motion == Motion::Playing;
                if self.run(if button == Button::Back { Mmc::Rewind } else { Mmc::Forward }) {
                    self.player.winding = Some(Winding { button, played, moved: self.moved });
                }
            }
            Button::Previous => self.choose(-1),
            Button::Next => self.choose(1),
            // Choosing a track is all that the pads do while it records.
            Button::Select => self.state.mikro.mode = MikroMode::Select,
            Button::F1 | Button::F2 | Button::F3 | Button::Mute | Button::Solo if !self.may_change() => {}
            Button::F1 => self.state.mikro.turns = Turns::Level,
            Button::F2 => self.state.mikro.turns = Turns::Pan,
            Button::F3 if self.state.mikro.turns == Turns::Fx1 => self.state.mikro.turns = Turns::Fx2,
            Button::F3 => self.state.mikro.turns = Turns::Fx1,
            Button::Mute => self.state.mikro.mode = MikroMode::Mute,
            Button::Solo => self.state.mikro.mode = MikroMode::Solo,
            _ => {}
        }
    }

    fn release_button(&mut self, button: Button) {
        match button {
            Button::Shift => self.state.mikro.shift = false,
            Button::Back | Button::Ahead => self.end_winding(Some(button)),
            Button::Rec => {
                self.state.mikro.arming = false;
                if self.player.rec.take() == Some(false) {
                    self.ask_here();
                }
            }
            _ => {}
        }
    }

    /// Lets the recorder go on as before it wound, unless it was told
    /// something else meanwhile.
    fn end_winding(&mut self, button: Option<Button>) {
        let ends = |w: &mut Winding| button.is_none_or(|button| button == w.button);
        if let Some(winding) = self.player.winding.take_if(ends)
            && self.moved == winding.moved
        {
            self.run(if winding.played { Mmc::Play } else { Mmc::Stop });
        }
    }

    fn ask_here(&mut self) {
        if let Pass::Held(why) = &self.asked.pass {
            return self.mikro_says(why.clone());
        }
        match self.ask_to_record(Some(QUESTION)) {
            Ok(()) => self.player.mine = self.state.question.as_ref().map(|q| q.number),
            Err(why) => self.mikro_says(why.to_string()),
        }
    }

    /// ENTER, while the question is open. It counts only for the tracks that
    /// the display has named for a moment, and only once.
    fn yes(&mut self) {
        let Some(question) = self.state.question.clone() else { return };
        if question.answered || self.player.yes.is_some() {
            return;
        }
        self.check_tracks();
        if !self.state.tracks_checked {
            return;
        }
        if self.state.armed() == 0 {
            self.state.question = None;
            return;
        }
        let Some(tracks) = self.enter_counts() else { return };
        if let Pass::Held(why) = &self.asked.pass {
            return self.mikro_says(why.clone());
        }
        // Someone can have armed another track on the recorder since it was
        // asked the last time. So it is asked once more, in front of all else.
        self.player.yes = Some(Yes { question: question.number, tracks, at: self.now });
        self.asks.retain(|ask| *ask != STATUS);
        self.asks.push_front(STATUS);
        self.tracks_wanted = true;
    }

    /// The tracks that ENTER would say yes to now: those that the display
    /// has named for long enough to read them.
    fn enter_counts(&self) -> Option<u16> {
        let question = self.state.question.as_ref().filter(|q| !q.answered)?;
        let now = (question.number, self.state.armed());
        let named = self.player.named.filter(|n| (n.question, n.tracks) == now)?;
        (self.state.tracks_checked && self.now - named.since >= READ).then_some(named.tracks)
    }

    /// The recorder said something, or time passed: a yes that waited for the
    /// armed tracks can count now.
    pub(super) fn yes_on(&mut self) {
        let Some(yes) = self.player.yes else { return };
        let open = self.state.question.as_ref().is_some_and(|q| q.number == yes.question && !q.answered);
        if !open {
            self.player.yes = None;
            return;
        }
        if !self.tracks_at.is_some_and(|read| read > yes.at) {
            if self.now - yes.at >= YES_WAITS {
                self.player.yes = None;
                self.mikro_says(
                    "The recorder did not say in time which tracks are armed. Nothing was recorded.",
                );
            } else if !self.tracks_wanted {
                // That was the answer to a question from before the press.
                self.read_tracks();
            }
            return;
        }
        self.player.yes = None;
        self.check_tracks();
        // Other tracks than those are on the display in a moment.
        if self.enter_counts() != Some(yes.tracks) {
            return;
        }
        match self.asked.pass.clone() {
            Pass::Held(why) => self.mikro_says(why),
            Pass::Cued(pass, target)
                if self.state.question.as_ref().is_some_and(|q| q.pass.as_ref() == Some(&pass))
                    && self.asked.target == Some(target) =>
            {
                self.answer_pass();
            }
            Pass::Cued(..) => {
                self.state.question = None;
                self.mikro_says("The Tracker pass changed. Ask again.");
            }
            Pass::Free => _ = self.told(Command::Record { tracks: yes.tracks }),
        }
    }

    fn drop_steps(&mut self) {
        (self.player.steps, self.player.asked) = (0, None);
    }

    fn choose(&mut self, by: i8) {
        self.select(Strip::Track(match self.state.selected {
            Strip::Track(track) => track.saturating_add_signed(by).min(15),
            Strip::Input(_) => 0,
        }));
    }

    /// Every choice counts, so that all who show the chosen strip follow the
    /// last one.
    fn select(&mut self, strip: Strip) {
        self.state.selected = strip;
        self.state.chosen += 1;
    }

    /// What the knob moves now: of a linked pair the first strip, where the
    /// pair has the setting together.
    fn knob_moves(&self) -> Option<(Strip, Param)> {
        let (chosen, param) = (self.state.selected, self.state.mikro.turns.param());
        let strip = if param.is_shared() { self.state.leader(chosen) } else { Some(chosen) };
        Some((strip?, param))
    }

    /// Steps that wait for the recorder's answer were for another strip or
    /// setting than the knob moves now. They move nothing any more.
    fn drop_steps_for_another(&mut self) {
        if self.player.asked.is_some_and(|asked| Some(asked) != self.knob_moves()) {
            self.drop_steps();
        }
    }

    fn hit(&mut self, track: u8) {
        if self.uncover(None) {
            return;
        }
        let strip = Strip::Track(track);
        let state = self.state.strip(strip);
        let commands = match (self.player.rec.is_some(), self.state.mikro.mode) {
            (true, _) => state.press_arm(track),
            (false, MikroMode::Mute) => state.press_mute(strip),
            (false, MikroMode::Solo) => {
                let solo = state[Param::Solo].get();
                let set = |solo: u8| Command::Set { strip, param: Param::Solo, value: 1 - solo.min(1) };
                solo.map(set).into_iter().collect()
            }
            (false, MikroMode::Select) => return self.select(strip),
        };
        if let Some(used) = &mut self.player.rec {
            *used = true;
        }
        if !self.may_change() {
            return;
        }
        if commands.is_empty() {
            let offline = self.state.link != Link::Online;
            let why = if offline { Refusal::NotConnected } else { Refusal::ValueUnknown };
            self.mikro_says(why.to_string());
        }
        for command in commands {
            self.told(command);
        }
    }

    fn turn_knob(&mut self, steps: i8, at: Duration) {
        if self.state.question.is_some() {
            return;
        }
        self.state.mikro.message = None;
        let gap = self.player.turned.replace(at).map(|before| at.saturating_sub(before));
        let gain = match gap {
            _ if self.state.mikro.shift => 1,
            Some(gap) if gap < QUICKER => 4,
            Some(gap) if gap < QUICK => 2,
            _ => 1,
        };
        self.drop_steps_for_another();
        self.player.steps = self.player.steps.saturating_add(i16::from(steps) * gain);
        self.move_value();
    }

    /// The recorder said something: steps that waited for that can go on.
    pub(super) fn knob_on(&mut self) {
        self.drop_steps_for_another();
        if self.player.asked.is_some() {
            self.move_value();
        }
    }

    /// Moves the value of the chosen strip by the steps that were turned. A
    /// value that was read some moments ago can be another by now, so it is
    /// read again first.
    fn move_value(&mut self) {
        if self.player.steps == 0 {
            return;
        }
        if matches!(self.state.selected, Strip::Input(_)) && !self.may_change() {
            return self.drop_steps();
        }
        let moves = self.knob_moves();
        let Some((strip, param, there)) =
            moves.and_then(|(s, p)| Some((s, p, self.state.strip(s)[p].get()?)))
        else {
            self.drop_steps();
            let offline = self.state.link != Link::Online;
            let why = if offline { Refusal::NotConnected } else { Refusal::ValueUnknown };
            return self.mikro_says(why.to_string());
        };
        let owns = |(s, p, at): (Strip, Param, Duration)| (s, p) == (strip, param) && self.now - at < GRIP;
        let heard = self.hands.when_heard(strip, param);
        let old = heard.is_none_or(|heard| self.now - heard >= FRESH);
        if old && !self.player.set.is_some_and(owns) {
            if !self.writing() {
                if self.player.asked.replace((strip, param)).is_none() {
                    self.ask(read_group(param));
                }
                return;
            }
            // While it records it is asked nothing, and the last value counts.
            // Steps from before, which still wait for their answer, do not.
            if self.player.asked.is_some() {
                return self.drop_steps();
            }
        }
        let steps = std::mem::take(&mut self.player.steps);
        self.player.asked = None;
        let range = param.range();
        let value = (i16::from(there) + steps).clamp((*range.start()).into(), (*range.end()).into()) as u8;
        if value == there || self.told(Command::Set { strip, param, value }) {
            self.player.set = Some((strip, param, self.now));
        }
    }

    // ---- lamps ----

    pub fn mikro_lamps(&self) -> Lamps {
        let mut lamps = Lamps::default();
        let state = &self.state;
        let online = state.link == Link::Online;
        let blinks = (self.now.as_millis() / BLINK).is_multiple_of(2);
        let level = |on: bool| if on { BRIGHT } else { GLOW };
        for (lamp, button) in lamps.buttons.iter_mut().zip(Button::ALL) {
            *lamp = self.button_lamp(button, online, blinks, level);
        }
        if !online {
            return lamps;
        }
        for (track, lamp) in (0..).zip(&mut lamps.warm) {
            let strip = Strip::Track(track);
            let now = state.strip(strip);
            let armed = now.track_status() == Some(TrackStatus::Arm);
            *lamp = match state.mikro.mode {
                _ if state.mikro.arming => now.track_status().map_or(DARK, |_| level(armed)),
                MikroMode::Select if armed && !blinks => DARK,
                MikroMode::Select => level(state.selected == strip),
                MikroMode::Mute => now.muted(strip).get().map_or(DARK, |muted| level(!muted)),
                MikroMode::Solo => now[Param::Solo].get().map_or(DARK, |solo| level(solo != 0)),
            };
        }
        lamps
    }

    /// A button that does nothing now is dark.
    fn button_lamp(&self, button: Button, online: bool, blinks: bool, level: impl Fn(bool) -> u8) -> u8 {
        let (state, mikro) = (&self.state, &self.state.mikro);
        let recording = state.record.is_on();
        let winding = self.player.winding.map(|w| w.button);
        let works = |works: bool, on: bool| if works { level(on) } else { DARK };
        // While it records these change nothing. The one that is on still shows.
        let kept = |on: bool| works(on || !recording, on);
        match button {
            Button::Shift => level(mikro.shift),
            Button::Select => level(mikro.mode == MikroMode::Select),
            Button::Mute => kept(mikro.mode == MikroMode::Mute),
            Button::Solo => kept(mikro.mode == MikroMode::Solo),
            Button::F1 => kept(mikro.turns == Turns::Level),
            Button::F2 => kept(mikro.turns == Turns::Pan),
            Button::F3 => kept(matches!(mikro.turns, Turns::Fx1 | Turns::Fx2)),
            Button::Previous => works(state.selected != Strip::Track(0), false),
            Button::Next => works(state.selected != Strip::Track(15), false),
            Button::Main => works(state.question.is_some() || mikro.message.is_some(), false),
            Button::Enter => works(self.enter_counts().is_some() && self.player.yes.is_none(), true),
            Button::Play => works(online || state.takes_stop(), state.motion == Motion::Playing),
            Button::Rec if state.question.is_some() => works(blinks, true),
            Button::Rec => works(online, recording || mikro.arming),
            Button::Restart => works(online && !recording, false),
            Button::Back | Button::Ahead => works(online && !recording, winding == Some(button)),
            _ => DARK,
        }
    }
}
