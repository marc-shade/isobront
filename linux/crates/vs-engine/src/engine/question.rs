//! The question before a recording. It is part of the state, so whoever asked
//! it, the window and the Mikro show the same one, and one answer closes it
//! in both.

use super::{Engine, ms};
use crate::{Link, PrintTarget, Refusal};
use serde::{Deserialize, Serialize};
use std::{mem, time::Duration};

/// While it is open the tracks are read this often: someone can arm another
/// one on the recorder meanwhile.
const CHECK_EVERY: Duration = ms(1000);
/// How long the window has to start its Tracker pass after a yes elsewhere.
const TO_START: Duration = ms(1000);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// Another one for every question.
    pub number: u64,
    /// The Tracker pass that is cued, in words. Only its window can start it.
    #[serde(default)]
    pub pass: Option<String>,
    /// The Mikro said yes to the pass, and its window has to start it now.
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

#[derive(Default)]
pub(super) struct Asked {
    /// How many questions there were.
    count: u64,
    next_check: Duration,
    /// Nobody answers it any more from then on.
    ends: Option<Duration>,
    /// When the yes to a pass came.
    answered: Option<Duration>,
    /// The pass that the open question is about. Its words can stay the same
    /// while it becomes another one.
    pub target: Option<PrintTarget>,
    pub pass: Pass,
}

impl Asked {
    /// For a fresh engine after the recorder was lost.
    pub fn after_a_loss(&mut self) -> Self {
        Self { count: self.count, pass: mem::take(&mut self.pass), ..Self::default() }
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
        if self.state.question.is_some() {
            return Ok(());
        }
        self.asked.count += 1;
        (self.asked.next_check, self.asked.answered) = (self.now + CHECK_EVERY, None);
        self.asked.ends = limit.map(|limit| self.now + limit);
        let (pass, target) = match &self.asked.pass {
            Pass::Cued(pass, target) => (Some(pass.clone()), Some(*target)),
            Pass::Free | Pass::Held(_) => (None, None),
        };
        self.asked.target = target;
        self.state.question = Some(Question { number: self.asked.count, pass, answered: false });
        self.read_tracks();
        Ok(())
    }

    /// The window has to start its pass. It looks at it once more before.
    pub(super) fn answer_pass(&mut self) {
        if let Some(question) = &mut self.state.question {
            question.answered = true;
            self.asked.answered = Some(self.now);
        }
    }

    /// The window starts the Tracker pass that the open question is about.
    /// A yes counts once, for this question and this pass. After a yes on
    /// the Mikro it counts only for a moment.
    pub fn record_pass(&mut self, target: PrintTarget, question: u64, now: Duration) -> Result<u64, Refusal> {
        self.now = now;
        if !target.matches(&self.state) {
            return Err(Refusal::PrintChanged);
        }
        let Some(open) = self.state.question.as_ref().filter(|open| open.number == question) else {
            return Err(Refusal::NotAsked);
        };
        if open.answered && !self.asked.answered.is_some_and(|at| now < at + TO_START) {
            return Err(Refusal::NotAsked);
        }
        if self.asked.target != Some(target) {
            self.state.question = None;
            self.mikro_says("The Tracker pass changed. Ask again.");
            return Err(Refusal::PrintChanged);
        }
        self.record_tracker(target)
    }

    pub(super) fn look_after_question(&mut self) {
        if self.state.question.is_none() {
            return;
        }
        if self.writing() {
            // It began at the recorder itself. There is nothing to ask any more.
            self.state.question = None;
        } else if self.asked.answered.is_some_and(|at| self.now >= at + TO_START) {
            self.state.question = None;
            self.mikro_says("The window did not start the Tracker pass. Nothing was recorded.");
        } else if self.state.link != Link::Online || self.asked.ends.is_some_and(|end| self.now >= end) {
            self.state.question = None;
        } else if self.now >= self.asked.next_check {
            self.asked.next_check = self.now + CHECK_EVERY;
            self.read_tracks();
        }
    }

    /// The window tells this whenever it changes. A question that was about
    /// something else is closed.
    pub fn pass(&mut self, pass: &Pass) {
        if self.asked.pass == *pass {
            return;
        }
        let was_free = mem::replace(&mut self.asked.pass, pass.clone()) == Pass::Free;
        let Some(question) = &mut self.state.question else { return };
        let same = matches!(pass, Pass::Cued(_, target) if self.asked.target == Some(*target));
        if was_free != (*pass == Pass::Free) {
            self.state.question = None;
        } else if question.answered && !same {
            // The yes was to the pass as it was.
            self.state.question = None;
            self.mikro_says("The Tracker pass changed. Ask again.");
        } else if let (Pass::Cued(pass, target), None) = (pass, &question.pass) {
            (question.pass, self.asked.target) = (Some(pass.clone()), Some(*target));
        }
    }
}
