//! The question before a recording. It is part of the state, so whoever asked
//! it, the window and the Mikro show the same one, and one answer closes it
//! in both.

use super::{Ask, Engine, STATUS, ms, read_group};
use crate::{Command, Link, PrintTarget, Refusal};
use isobront_proto::Param;
use serde::{Deserialize, Serialize};
use std::{mem, time::Duration};

/// While it is open the tracks are read this often: someone can arm another
/// one on the recorder meanwhile.
const CHECK_EVERY: Duration = ms(1000);
/// How long a yes is good for, from when it was said. In that time the
/// recorder has to say once more which tracks are armed.
const YES_GOOD: Duration = ms(1500);
/// A yes to a Tracker pass is good for this long. In that time the recorder
/// has to say the same, and the window has to start the pass.
const TO_START: Duration = ms(1000);
const TAKES: Ask = read_group(Param::Take);
/// Why nobody can say yes to a pass while other tracks are armed than its own.
pub(super) const OTHER_TRACKS: &str = "The armed tracks are not those of the Tracker pass.";
/// Why nobody can say yes to a question about another pass than the one that
/// is cued now.
pub(super) const CHANGED: &str = "The Tracker pass changed. Ask again.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// Another one for every question.
    pub number: u64,
    /// The Tracker pass that is cued, in words. Only its window can start it.
    #[serde(default)]
    pub pass: Option<String>,
    /// Why nothing can be recorded now, from the window with the Tracker's
    /// audio. Nobody can say yes while this is there.
    #[serde(default)]
    pub held: Option<String>,
    /// Somebody said yes. The recorder is asked once more which tracks are
    /// armed, and the yes counts if they are still those.
    #[serde(default)]
    pub checking: bool,
    /// Yes was said to the pass, and its window has to start it now.
    #[serde(default)]
    pub answered: bool,
}

/// What the window with the Tracker's audio says about recording.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Pass {
    /// It has nothing to do with it.
    #[default]
    Free,
    /// Why nothing can be recorded now.
    Held(String),
    /// A pass is ready, in words and as the window checks it. A recording
    /// has to be that one.
    Cued(String, PrintTarget),
}

/// A yes that waits until the recorder has said once more which tracks are
/// armed. Someone can have armed another one there since it was asked the
/// last time.
#[derive(Clone, Copy)]
struct Yes {
    question: u64,
    tracks: u16,
    /// When it was said.
    at: Duration,
    /// On the Mikro, and not in a window.
    mikro: bool,
}

#[derive(Default)]
pub(super) struct Asked {
    /// How many questions there were.
    count: u64,
    /// When the open one was asked.
    opened: Duration,
    /// When something last came that ends a recording or keeps one from
    /// beginning: Stop, punch out, winding or the way to zero, from here or
    /// from the recorder.
    stopped: Option<Duration>,
    next_check: Duration,
    /// Nobody answers it any more from then on.
    ends: Option<Duration>,
    yes: Option<Yes>,
    /// When the yes to a pass was said, and whether on the Mikro.
    answered: Option<(Duration, bool)>,
    /// What the Tracker's window says.
    pub pass: Pass,
    /// The pass that the open question is about: the one that was cued when
    /// it was asked, or the first one after that. While another one is cued,
    /// also one with the same words, nobody can say yes to this question.
    about: Option<(String, PrintTarget)>,
}

impl Asked {
    /// For a fresh engine after the recorder was lost.
    pub fn after_a_loss(&mut self) -> Self {
        Self { count: self.count, pass: mem::take(&mut self.pass), ..Self::default() }
    }

    /// A yes waits for the recorder, and nobody can say another one.
    pub const fn yes_waits(&self) -> bool {
        self.yes.is_some()
    }

    /// When the open question was asked.
    pub const fn opened(&self) -> Duration {
        self.opened
    }

    /// Stop or the like came at `at` or later. A yes from then is from before it.
    pub fn stopped_since(&self, at: Duration) -> bool {
        self.stopped.is_some_and(|stopped| stopped >= at)
    }

    /// The pass that is cued, as its window checks it.
    const fn target(&self) -> Option<PrintTarget> {
        match &self.pass {
            Pass::Cued(_, target) => Some(*target),
            Pass::Free | Pass::Held(_) => None,
        }
    }

    /// The pass that is cued, in words too.
    fn cued(&self) -> Option<(String, PrintTarget)> {
        match &self.pass {
            Pass::Cued(words, target) => Some((words.clone(), *target)),
            Pass::Free | Pass::Held(_) => None,
        }
    }
}

impl Engine {
    /// Opens the question, or leaves the one that is open. It closes by
    /// itself after `limit`.
    pub(super) fn ask_to_record(&mut self, limit: Option<Duration>) -> Result<(), Refusal> {
        if self.state.link != Link::Online {
            return Err(Refusal::NotConnected);
        }
        if self.writing() {
            return Err(Refusal::Recording);
        }
        self.close_old_question();
        if self.state.question.is_some() {
            return Ok(());
        }
        self.asked.count += 1;
        self.asked.opened = self.now;
        (self.asked.next_check, self.asked.answered, self.asked.yes) = (self.now + CHECK_EVERY, None, None);
        self.asked.about = self.asked.cued();
        self.asked.ends = limit.map(|limit| self.now + limit);
        let mut question =
            Question { number: self.asked.count, pass: None, held: None, checking: false, answered: false };
        self.about_pass(&mut question);
        self.state.question = Some(question);
        self.read_tracks();
        Ok(())
    }

    /// Writes into the question what the Tracker's window says now, and
    /// whether the armed tracks are those of its pass.
    fn about_pass(&self, question: &mut Question) {
        let (pass, held) = match &self.asked.pass {
            Pass::Free => (None, None),
            Pass::Held(why) => (None, Some(why.clone())),
            Pass::Cued(pass, target) => {
                let others = self.state.tracks_checked && target.destinations != self.state.armed();
                let why = if self.pass_changed() { Some(CHANGED) } else { others.then_some(OTHER_TRACKS) };
                (Some(pass.clone()), why.map(Into::into))
            }
        };
        (question.pass, question.held) = (pass, held);
    }

    /// A question that nobody may answer any more is closed. Whoever takes
    /// an answer looks here first: the time for it can have ended since the
    /// last look.
    pub(super) fn close_old_question(&mut self) {
        self.close_old_question_as_of(self.now);
    }

    /// The same for an answer that was given at `at` and is looked at only
    /// now: whether the time for an answer was over is told from then.
    pub(super) fn close_old_question_as_of(&mut self, at: Duration) {
        let Some(question) = &self.state.question else { return };
        let waits = self.asked.yes.is_some() || question.answered;
        let answered = self.asked.answered.filter(|_| question.answered);
        if self.writing() {
            // It began at the recorder itself. There is nothing to ask any more.
            self.close_question();
        } else if answered.is_some_and(|(at, _)| self.now >= at + TO_START) {
            self.close_question();
            self.tell_all("The window did not start the Tracker pass. Nothing was recorded.");
        } else if self.state.link != Link::Online {
            self.close_question();
        } else if !waits && self.asked.ends.is_some_and(|end| at >= end) {
            // An answer that came in time keeps its own time.
            self.close_question();
        }
    }

    pub(super) fn close_question(&mut self) {
        self.state.question = None;
        (self.asked.yes, self.asked.answered, self.asked.about) = (None, None, None);
    }

    /// Another pass is cued now than the one that the open question is about.
    fn pass_changed(&self) -> bool {
        matches!((&self.asked.about, self.asked.cued()), (Some(about), Some(cued)) if *about != cued)
    }

    /// A yes to a question about another pass than the one that is cued now
    /// ends the question. Nobody saw this pass when it was asked.
    pub(super) fn yes_to_another_pass(&mut self) -> bool {
        let another = self.state.question.is_some() && self.pass_changed();
        if another {
            self.close_question();
            self.tell_all(CHANGED);
        }
        another
    }

    /// For the status line of the windows and the Mikro's display.
    fn tell_all(&mut self, text: &str) {
        self.state.notice = text.into();
        self.mikro_says(text);
    }

    /// Yes to the question with this number, said at `at`, for these
    /// tracks. Nothing is recorded yet: the recorder is asked first which
    /// tracks are armed now.
    pub(super) fn say_yes(
        &mut self,
        question: u64,
        tracks: u16,
        at: Duration,
        mikro: bool,
    ) -> Result<(), Refusal> {
        self.close_old_question_as_of(at.min(self.now));
        let open = self.state.question.as_ref().filter(|open| open.number == question && !open.answered);
        if open.is_none() {
            return Err(Refusal::NotAsked);
        }
        if self.yes_to_another_pass() {
            return Err(Refusal::PrintChanged);
        }
        if self.asked.yes.is_some() {
            // One yes is enough.
            return Ok(());
        }
        match &self.asked.pass {
            Pass::Held(_) => return Err(Refusal::PassWaits),
            // The yes is to the tracks of the pass, and to no others.
            Pass::Cued(_, target) if target.destinations != tracks => return Err(Refusal::PrintChanged),
            Pass::Cued(..) | Pass::Free => {}
        }
        self.check_record(tracks)?;
        self.asked.yes = Some(Yes { question, tracks, at, mikro });
        if let Some(open) = &mut self.state.question {
            open.checking = true;
        }
        self.read_for_yes();
        Ok(())
    }

    /// Asks in front of all else what a yes waits for. A read that waits
    /// its turn behind others moves to the front too.
    pub(super) fn read_for_yes(&mut self) {
        let Some(yes) = self.asked.yes else { return };
        let read = |at: Option<Duration>| at.is_some_and(|read| read > yes.at);
        // The V-Tracks of a pass can have been changed on the recorder too.
        let takes = matches!(self.asked.pass, Pass::Cued(..)) && !read(self.takes_at);
        for ask in [(TAKES, takes), (STATUS, !read(self.tracks_at))]
            .into_iter()
            .filter_map(|(ask, due)| due.then_some(ask))
        {
            if self.outstanding.as_ref().is_none_or(|open| open.ask != ask) {
                self.asks.retain(|waits| *waits != ask);
                self.asks.push_front(ask);
            }
        }
        self.tracks_wanted = true;
    }

    /// The yes that waits does not count any more.
    fn end_yes(&mut self) {
        self.asked.yes = None;
        if let Some(open) = &mut self.state.question {
            open.checking = false;
        }
    }

    /// Nobody knows any more whether the hands on the Mikro still mean yes.
    pub(super) fn take_back_mikros_yes(&mut self, why: &str) {
        if self.asked.yes.is_some_and(|yes| yes.mikro) {
            self.end_yes();
            self.tell_all(why);
        } else if self.asked.answered.is_some_and(|(_, mikro)| mikro) && self.state.question.is_some() {
            self.close_question();
            self.tell_all(why);
        }
    }

    /// Stop came, from wherever. A yes from before it is no yes any more.
    pub(super) fn take_back_yes(&mut self) {
        self.take_yes_back("Stop came before the recording began. Nothing was recorded.");
    }

    /// The same for whatever else keeps a recording from beginning. A yes
    /// that is looked at only later can be from before this too.
    pub(super) fn take_yes_back(&mut self, why: &str) {
        self.asked.stopped = Some(self.now);
        let answered = self.state.question.as_ref().is_some_and(|open| open.answered);
        if self.asked.yes.is_some() || answered {
            self.close_question();
            self.tell_all(why);
        }
    }

    /// The recorder did not answer the question that a yes waits for.
    pub(super) fn yes_unanswered(&mut self, ask: Ask) {
        // Only the yes to a pass waits for the V-Tracks.
        let takes = ask == TAKES && matches!(self.asked.pass, Pass::Cued(..));
        if self.asked.yes.is_some() && (ask == STATUS || takes) {
            self.end_yes();
            self.tell_all("The recorder did not say in time which tracks are armed. Nothing was recorded.");
        }
    }

    /// The recorder said something, or time passed: a yes that waited for
    /// the armed tracks can count now.
    pub(super) fn yes_on(&mut self) {
        if self.asked.yes.is_none() {
            return;
        }
        // It can record by now. Then there is nothing left to say yes to.
        self.close_old_question();
        let Some(yes) = self.asked.yes else { return };
        let open = self.state.question.as_ref().is_some_and(|q| q.number == yes.question && !q.answered);
        if !open {
            return self.end_yes();
        }
        let cued = matches!(self.asked.pass, Pass::Cued(..));
        if self.now >= yes.at + if cued { TO_START } else { YES_GOOD } {
            self.end_yes();
            return self
                .tell_all("The recorder did not say in time which tracks are armed. Nothing was recorded.");
        }
        let read = |at: Option<Duration>| at.is_some_and(|read| read > yes.at);
        if !read(self.tracks_at) {
            // An answer to a question from before the yes says nothing.
            return self.read_for_yes();
        }
        self.check_tracks();
        if !self.state.tracks_checked || self.state.armed() != yes.tracks {
            // Other tracks than those are armed. They are on view in a
            // moment, and the question stays for whoever looks again.
            self.end_yes();
            self.state.notice = "Other tracks are armed now. Look again before you say yes.".into();
            return;
        }
        if cued && !read(self.takes_at) {
            // The V-Tracks of the pass are still to come.
            return self.read_for_yes();
        }
        self.end_yes();
        match self.asked.pass.clone() {
            Pass::Held(why) => self.tell_all(&why),
            Pass::Cued(pass, target)
                if self.state.question.as_ref().is_some_and(|q| q.pass.as_ref() == Some(&pass))
                    && target.destinations == yes.tracks =>
            {
                if let Some(question) = &mut self.state.question {
                    question.answered = true;
                    self.asked.answered = Some((yes.at, yes.mikro));
                }
            }
            Pass::Cued(..) => {
                self.close_question();
                self.tell_all(CHANGED);
            }
            Pass::Free => {
                if !self.ask_for(Command::Record { tracks: yes.tracks }, self.now) {
                    self.mikro_says(self.state.notice.clone());
                }
            }
        }
    }

    /// The window starts the Tracker pass that the open question is about.
    /// A yes counts once, for this question and this pass, and only for a
    /// moment after it was said.
    pub fn record_pass(&mut self, target: PrintTarget, question: u64, now: Duration) -> Result<u64, Refusal> {
        self.now = now;
        self.close_old_question();
        if !target.matches(&self.state) {
            return Err(Refusal::PrintChanged);
        }
        let Some(open) = self.state.question.as_ref().filter(|open| open.number == question) else {
            return Err(Refusal::NotAsked);
        };
        if !open.answered {
            // The recorder has not said yet that the tracks are still those.
            return Err(Refusal::NotAsked);
        }
        if self.asked.target() != Some(target) {
            self.close_question();
            self.tell_all(CHANGED);
            return Err(Refusal::PrintChanged);
        }
        self.record_tracker(target)
    }

    pub(super) fn look_after_question(&mut self) {
        self.close_old_question();
        if self.state.question.is_some() && self.now >= self.asked.next_check {
            self.asked.next_check = self.now + CHECK_EVERY;
            self.read_tracks();
        }
        if let Some(mut question) = self.state.question.take() {
            // Other tracks can be armed by now than those of the pass.
            self.about_pass(&mut question);
            self.state.question = Some(question);
        }
        self.yes_on();
    }

    /// The window tells this whenever it changes. A question with a yes to
    /// something else is closed. One without a yes stays open, and nobody
    /// can say yes to it while another pass is cued than it is about.
    pub fn pass(&mut self, pass: &Pass) {
        if self.asked.pass == *pass {
            return;
        }
        let before = mem::replace(&mut self.asked.pass, pass.clone());
        let Some(mut question) = self.state.question.take() else { return };
        if (before == Pass::Free) != (*pass == Pass::Free) {
            return self.close_question();
        }
        if question.answered || self.asked.yes.is_some() {
            // The yes was to the pass as it was.
            self.close_question();
            return self.tell_all(CHANGED);
        }
        // The question stays open for the window that reviews the pass. A
        // pass that comes onto a question without one is what the question
        // is about from now on. What the Mikro's display named before is not
        // what a yes would be said to.
        if self.asked.about.is_none() {
            self.asked.about = self.asked.cued();
        }
        self.about_pass(&mut question);
        self.state.question = Some(question);
        self.mikro_names_nothing();
    }
}
