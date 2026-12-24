//! The question before a recording. It is part of the state, so whoever asked
//! it, the window and the Mikro show the same one, and one answer closes it
//! in both.

use super::{Engine, ms};
use crate::{Link, Refusal};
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
    /// A pass is ready. A recording has to be that one.
    Cued(String),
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
        let pass = match &self.asked.pass {
            Pass::Cued(pass) => Some(pass.clone()),
            Pass::Free | Pass::Held(_) => None,
        };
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

    pub(super) fn look_after_question(&mut self) {
        if self.state.question.is_none() {
            return;
        }
        if self.asked.answered.is_some_and(|at| self.now >= at + TO_START) {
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
        if was_free != (self.asked.pass == Pass::Free) {
            self.state.question = None;
        } else if let (Pass::Cued(pass), Some(question)) = (&self.asked.pass, &mut self.state.question) {
            question.pass.get_or_insert_with(|| pass.clone());
        }
    }
}
