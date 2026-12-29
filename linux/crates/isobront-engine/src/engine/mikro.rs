//! A Maschine Mikro as the recorder's remote control: what its buttons, pads
//! and knob do, and what its lamps show. How it is reached is not known here.
//! What its display shows is in `page.rs`.

use super::{
    Engine,
    drums::Drums,
    ms,
    page::Page,
    question::{OTHER_TRACKS, Pass},
    read_group,
};
use crate::{Command, Control, Link, Motion, Playback, Refusal, State};
use isobront_proto::{Bus, Mmc, Param, SendPart, Strip, TrackStatus, Unit};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// A question that nobody answers on the Mikro closes after this.
const QUESTION: Duration = ms(30_000);
/// The display has named the tracks for this long before a yes counts for them.
const READ: Duration = ms(300);
/// How long a sentence takes the place of the page.
const MESSAGE: Duration = ms(2500);
/// Steps of the knob that wait for the recorder longer than this are dropped.
const STEPS_KEPT: Duration = ms(1000);
/// A value that the recorder said this long ago is asked for again. One that
/// the knob set itself counts as long, so that it goes on while it turns.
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
    /// This button went down while reports were lost, and it is still down
    /// now that all of them are read.
    Found(Button),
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
    /// Play the Tracker's sounds on this computer.
    Pads,
}

impl MikroMode {
    pub const fn text(self) -> &'static str {
        match self {
            Self::Select => "choose a track",
            Self::Mute => "mute tracks",
            Self::Solo => "solo tracks",
            Self::Pads => "play drums",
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
    /// The lane that pads 9 to 16 play: the one of pads 1 to 8 struck last.
    pub sound: u8,
    /// A captured strike goes to the nearest sixteenth.
    pub grid: bool,
    /// Strikes go into the song.
    pub capture: bool,
    /// The pads that are down in PAD MODE. Bit 0 is pad 1.
    pub held: u16,
    /// What the output of this computer said at the last look.
    pub local: Local,
}

/// The output of this computer that plays the pads and the Tracker's song.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Local {
    /// A strike would sound.
    pub open: bool,
    /// The tick of the song that is heard now. None while the song rests.
    pub heard: Option<u32>,
    /// The first tick and the end of the round that plays.
    pub span: Option<(u32, u32)>,
    /// No other round follows that one.
    pub once: bool,
    /// Something that is not the song plays, or is about to: a strike of the
    /// window, or a preview that still opens or that stalls.
    pub other: bool,
    /// Why no output is open.
    pub why: Option<String>,
}

impl Local {
    /// Something plays here that PLAY can end.
    pub fn plays(&self) -> bool {
        self.span.is_some() || self.other
    }
}

impl Mikro {
    /// What is wrong with it begins with this in [`Ports::troubles`](crate::Ports).
    pub const NAME: &str = "The Maschine Mikro";
}

impl State {
    /// The recorder moves or records, or the song of the keyboard runs. Then
    /// PLAY stops that, and does nothing else.
    pub(super) fn runs(&self) -> bool {
        let recorder = matches!(self.motion, Motion::Playing | Motion::Shuttling);
        recorder || self.session.playback != Playback::Stopped || self.record.is_on()
    }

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
            sound: 0,
            grid: true,
            capture: false,
            held: 0,
            local: Local::default(),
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
    /// What it named counts no more, and its page is the same: it has to
    /// say once more that the page is there.
    again: bool,
    /// The open question was asked here.
    mine: Option<u64>,
    /// Its thread does not know whether ENTER is up. A press of it that is
    /// told then is no yes, so its lamp is dark.
    unsure: bool,
    /// Since when the recorder records.
    records: Option<Duration>,
    /// PLAY and REC, when a press of it that was told late ended the
    /// recording. That press has done its work if it is found still down.
    ended: Vec<Button>,
    pub(super) drums: Drums,
}

impl Engine {
    /// Does what a window or the command line asks for beside the recorder.
    pub fn control(&mut self, control: Control, now: Duration) -> Result<(), Refusal> {
        self.now = now;
        match control {
            Control::Ask => return self.ask_to_record(None),
            Control::Start { question, tracks } => return self.say_yes(question, tracks, now, false),
            Control::Close { question } => {
                let open = self.state.question.as_ref().filter(|open| open.number == question);
                if let Some(answered) = open.map(|open| open.answered) {
                    self.close_question();
                    if answered {
                        self.mikro_says("The Tracker pass did not start. The window says why.");
                    }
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
            Control::KeyboardChannel { channel } => return self.keyboard_plays_on(channel),
        }
        Ok(())
    }

    /// As it was used the last time.
    pub fn mikro_chosen(&mut self, on: bool, mode: MikroMode) {
        (self.state.mikro.on, self.state.mikro.mode) = (on, mode);
    }

    /// What is held says nothing about another recorder or song.
    pub(super) fn mikro_forgets(&mut self) {
        let Player { message_ends, unsure, .. } = self.player;
        // What the pads play on this computer has nothing to do with the recorder.
        let drums = std::mem::take(&mut self.player.drums);
        self.player = Player { message_ends, unsure, drums, ..Player::default() };
        self.state.mikro.arming = false;
    }

    /// A wind button is held, and the recorder still winds for it: nobody
    /// told the transport anything else since.
    pub(super) fn mikro_winds(&self) -> bool {
        self.player.winding.is_some_and(|winding| winding.moved == self.moved)
    }

    /// What the display named until now is not what a yes would be said to.
    pub(super) fn mikro_names_nothing(&mut self) {
        (self.player.named, self.player.again) = (None, true);
    }

    /// True once after what the display named stopped counting while its
    /// page stayed the same. Then it is told the page once more, so that it
    /// says again since when that is there.
    pub fn mikro_page_again(&mut self) -> bool {
        std::mem::take(&mut self.player.again)
    }

    /// It was plugged in, or went away. Then nothing is held any more. One
    /// that went away takes the open question with it, whoever asked: its
    /// display showed it, and somebody was perhaps about to answer there.
    pub fn mikro_open(&mut self, open: bool, now: Duration) {
        self.now = now;
        self.end_winding(None);
        let went = self.state.mikro.open && !open;
        if went || self.state.question.as_ref().is_some_and(|q| self.player.mine == Some(q.number)) {
            self.close_question();
        }
        self.drums_rest();
        self.player = Player::default();
        let mikro = &mut self.state.mikro;
        (mikro.open, mikro.shift, mikro.arming, mikro.message) = (open, false, false, None);
        mikro.local = Local::default();
    }

    /// Reports from it were lost, so a button that was let go meanwhile may
    /// still count as held. Nothing is held any more: a button that really
    /// is has to be pressed again. A press that took a yes back can be lost
    /// too, so a yes from there does not count any more. And ENTER counts
    /// only for what stood on the display for a moment after this: one that
    /// is still down is told as pressed once more, as old as this or older,
    /// and that is no yes.
    pub fn mikro_let_go(&mut self, now: Duration) {
        self.now = now;
        self.end_winding(None);
        self.player.rec = None;
        self.player.ended.clear();
        (self.state.mikro.shift, self.state.mikro.arming, self.state.mikro.held) = (false, false, 0);
        self.take_back_mikros_yes("The Mikro's reports were lost. Nothing was recorded.");
        if let Some(named) = &mut self.player.named {
            named.since = now;
        }
    }

    /// Whether its thread knows that ENTER is up. It does not after it was
    /// opened and after lost reports, until a report says which buttons are
    /// down. A press that it finds then comes with the time since when it
    /// does not know, and that is before anything stood on the display.
    pub const fn mikro_knows_enter(&mut self, known: bool) {
        self.player.unsure = !known;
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
        let at = at.min(now);
        // It can record by now, or the time for an answer can be over. An
        // ENTER that was pressed in time is still an answer.
        let enter = touch == Touch::Press(Button::Enter);
        self.close_old_question_as_of(if enter { at } else { now });
        match touch {
            Touch::Press(button) => self.press_button(button, at),
            Touch::Release(button) => self.release_button(button),
            Touch::Turn(steps) => self.turn_knob(steps, at),
            Touch::Hit { pad, .. } | Touch::Lift(pad) if pad >= 16 => {}
            // In PAD MODE its thread plays the pads, and says what it played.
            Touch::Hit { pad, .. } if self.state.mikro.mode == MikroMode::Pads => self.pad_moved(pad, true),
            Touch::Hit { pad, .. } => self.hit(pad),
            Touch::Lift(pad) => self.pad_moved(pad, false),
            // It can be down since the loss, and that is no yes.
            Touch::Found(Button::Enter) => {}
            Touch::Found(button) => self.found_down(button, at),
        }
    }

    /// This page went to the display at `at`. Only what the state still
    /// says was read there. False if the display has to show another page by
    /// now: then it is told so once more, also if that is the same page as
    /// the one before this.
    pub fn mikro_drawn(&mut self, page: &Page, at: Duration, now: Duration) -> bool {
        self.now = now;
        if *page != self.state.page() {
            // Something else is there now, so nothing of this is read any more.
            self.player.named = None;
            return false;
        }
        let question = self.state.question.as_ref().filter(|_| self.state.tracks_checked);
        let question = question.filter(|_| self.state.mikro.message.is_none()).map(|q| q.number);
        let (tracks, opened) = (self.state.armed(), self.asked.opened());
        let same = |named: &Named| (Some(named.question), named.tracks) == (question, tracks);
        self.player.named = self
            .player
            .named
            .filter(same)
            // No sooner than the question was asked: the same page can have
            // stood there for one before it.
            .or_else(|| question.map(|question| Named { question, tracks, since: at.min(now).max(opened) }));
        true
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
        self.drop_old_steps();
        let records = self.state.record.is_on();
        self.player.records = self.player.records.or(Some(self.now)).filter(|_| records);
    }

    /// PLAY or REC was pressed at `at` or later, and that could not be told
    /// in time: reports around it were lost, or nobody listened for a while.
    /// Whether it is still held is not known. It does one thing only: it
    /// ends a recording that ran already when it was pressed.
    pub fn mikro_pressed_late(&mut self, button: Button, at: Duration, now: Duration) {
        self.now = now;
        let ran = self.player.records.is_some_and(|since| at >= since);
        if !self.state.mikro.open || !ran || !self.state.record.is_on() {
            return;
        }
        let ended = match button {
            Button::Play => self.run(Mmc::Stop),
            Button::Rec => self.run(Mmc::PunchOut),
            _ => false,
        };
        if ended {
            self.player.ended.push(button);
        }
    }

    /// A button that went down while reports were lost is pressed. But PLAY
    /// or REC that ended a recording when it was told late is the same
    /// press, and it has done its work.
    fn found_down(&mut self, button: Button, at: Duration) {
        if let Some(place) = self.player.ended.iter().position(|ended| *ended == button) {
            self.player.ended.swap_remove(place);
        } else {
            self.press_button(button, at);
        }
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
    pub(super) fn uncover(&mut self, button: Option<Button>, at: Duration) -> bool {
        let message = self.state.mikro.message.take().is_some();
        if self.state.question.is_some() {
            match button {
                Some(Button::Enter) => self.yes(at),
                _ => self.close_question(),
            }
            return true;
        }
        message && button == Some(Button::Main)
    }

    fn press_button(&mut self, button: Button, at: Duration) {
        self.state.mikro.shift |= button == Button::Shift;
        if self.uncover(Some(button), at) {
            return;
        }
        match button {
            Button::Play => {
                self.player.winding = None;
                // One press does one of these things, and never two.
                if self.state.runs() {
                    self.run(Mmc::Stop);
                } else if self.state.mikro.mode == MikroMode::Pads {
                    // The song on this computer, and never the recorder.
                    self.wish_song();
                } else if !self.ends_here(at) {
                    self.run(Mmc::Play);
                }
            }
            Button::Rec if self.state.record.is_on() => _ = self.run(Mmc::PunchOut),
            // No question is asked from here in PAD MODE, and no track is armed.
            Button::Rec if self.state.mikro.mode == MikroMode::Pads => {
                self.capture_pads(!self.state.mikro.capture);
            }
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
            Button::Select => self.change_mode(MikroMode::Select),
            Button::F1 | Button::F2 | Button::F3 | Button::Mute | Button::Solo | Button::PadMode
                if !self.may_change() => {}
            Button::F1 => self.turn_to(Turns::Level),
            Button::F2 => self.turn_to(Turns::Pan),
            Button::F3 if self.state.mikro.turns == Turns::Fx1 => self.turn_to(Turns::Fx2),
            Button::F3 => self.turn_to(Turns::Fx1),
            Button::Mute => self.change_mode(MikroMode::Mute),
            Button::Solo => self.change_mode(MikroMode::Solo),
            Button::PadMode => self.change_mode(MikroMode::Pads),
            Button::Grid if self.state.mikro.mode == MikroMode::Pads => self.state.mikro.grid ^= true,
            _ => {}
        }
    }

    /// The pads do something else from now on.
    fn change_mode(&mut self, mode: MikroMode) {
        if self.state.mikro.mode == mode {
            return;
        }
        if mode == MikroMode::Pads {
            // REC that is held arms nothing any more, and asks nothing when it is let go.
            (self.player.rec, self.state.mikro.arming) = (None, false);
        }
        // Leaving PAD MODE ends its take, and nothing of it is held any more.
        self.drums_rest();
        self.state.mikro.mode = mode;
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

    /// ENTER, pressed at `at` while the question is open. It counts only for
    /// the tracks that the display had named for a moment by then, and only once.
    fn yes(&mut self, at: Duration) {
        let Some(question) = self.state.question.clone() else { return };
        if question.answered || self.asked.yes_waits() || self.yes_to_another_pass() {
            return;
        }
        if self.asked.stopped_since(at) {
            // It is looked at only now, and was pressed before that.
            return self.mikro_says("Stop came after ENTER. Press ENTER once more to record.");
        }
        if let Some(why) = question.held {
            return self.mikro_says(why);
        }
        self.check_tracks();
        if !self.state.tracks_checked {
            return;
        }
        if self.state.armed() == 0 {
            return self.close_question();
        }
        if matches!(&self.asked.pass, Pass::Cued(_, target) if target.destinations != self.state.armed()) {
            return self.mikro_says(OTHER_TRACKS);
        }
        let Some(tracks) = self.enter_counts(at) else { return };
        if let Err(why) = self.say_yes(question.number, tracks, at, true) {
            self.mikro_says(why.to_string());
        }
    }

    /// The tracks that ENTER would say yes to at `at`: those that the
    /// display has named for long enough by then to read them.
    fn enter_counts(&self, at: Duration) -> Option<u16> {
        let question = self.state.question.as_ref().filter(|q| !q.answered && q.held.is_none())?;
        let now = (question.number, self.state.armed());
        let named = self.player.named.filter(|n| (n.question, n.tracks) == now)?;
        let of_pass = match &self.asked.pass {
            Pass::Free => true,
            Pass::Held(_) => false,
            Pass::Cued(_, target) => target.destinations == named.tracks,
        };
        let read = at.checked_sub(named.since).is_some_and(|shown| shown >= READ);
        (self.state.tracks_checked && named.tracks != 0 && of_pass && read).then_some(named.tracks)
    }

    fn drop_steps(&mut self) {
        (self.player.steps, self.player.asked) = (0, None);
    }

    /// Steps that waited too long for the recorder's answer move nothing.
    fn drop_old_steps(&mut self) {
        if self.player.turned.is_some_and(|at| self.now.saturating_sub(at) >= STEPS_KEPT) {
            self.drop_steps();
        }
    }

    /// The knob turns another setting from now on. Steps for the one before
    /// are over, and how quickly they came says nothing about the next ones.
    fn turn_to(&mut self, turns: Turns) {
        if self.state.mikro.turns != turns {
            self.state.mikro.turns = turns;
            self.drop_steps();
            self.player.turned = None;
        }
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
        if self.state.selected != strip {
            // Steps of the knob were for the strip before.
            self.drop_steps();
            self.player.turned = None;
        }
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
        if self.uncover(None, self.now) {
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
            // No pad comes here in PAD MODE.
            (false, MikroMode::Pads) => return,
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
        self.drop_old_steps();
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
        if self.writing() && self.player.asked.is_some() {
            // Steps that waited for the recorder's answer when the recording
            // began move nothing, also if the answer comes now.
            return self.drop_steps();
        }
        let owns = |(s, p, at): (Strip, Param, Duration)| (s, p) == (strip, param) && self.now - at < FRESH;
        let heard = self.hands.when_heard(strip, param);
        let old = heard.is_none_or(|heard| self.now - heard >= FRESH);
        // While it records it is asked nothing, and the last value counts.
        if old && !self.player.set.is_some_and(owns) && !self.writing() {
            if self.player.asked.replace((strip, param)).is_none() {
                self.ask(read_group(param));
            }
            return;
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
        if state.mikro.mode == MikroMode::Pads {
            // With or without a recorder. While no strike would sound, no pad is lit.
            if state.pads() && state.mikro.local.open {
                for (pad, lamp) in (0..8).zip(&mut lamps.warm) {
                    *lamp = level(pad == state.mikro.sound);
                }
                for (pad, lamp) in (8..).zip(&mut lamps.blue) {
                    *lamp = level(state.mikro.held & 1 << pad != 0);
                }
            }
            return lamps;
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
                MikroMode::Pads => DARK,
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
        let pads = mikro.mode == MikroMode::Pads;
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
            Button::Enter => {
                let counts = self.enter_counts(self.now).is_some() && !self.player.unsure;
                works(counts && !self.asked.yes_waits(), true)
            }
            Button::PadMode => kept(pads),
            Button::Grid => works(pads, mikro.grid),
            Button::Erase => works(state.pads() && mikro.local.open, false),
            // In PAD MODE it runs the song here, and stops a recorder that moves.
            Button::Play if pads => level(mikro.local.span.is_some() || state.motion == Motion::Playing),
            // In the others it ends what plays here, or runs the recorder.
            Button::Play => {
                let ends = state.play_ends().is_some();
                works(ends || online || state.takes_stop(), ends || state.motion == Motion::Playing)
            }
            Button::Rec if state.question.is_some() || pads && recording => works(blinks, true),
            Button::Rec if pads => level(mikro.capture),
            Button::Rec => works(online, recording || mikro.arming),
            Button::Restart => works(online && !recording, false),
            Button::Back | Button::Ahead => works(online && !recording, winding == Some(button)),
            _ => DARK,
        }
    }
}
