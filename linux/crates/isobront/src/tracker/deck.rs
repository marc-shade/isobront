//! The stereo output remains open across the MIDI Start edge. Only the
//! normal VS Studio confirmation dialog can turn a cue into a recording.
use super::{
    band::Band,
    outputs::{Choice, Outputs},
    pads::{Open, Pads},
    transfer::{Transfer, heading},
};
use crate::{
    theme,
    widgets::{Lit, lamp},
};
use egui::{Button, Rect, RichText, Ui, vec2};
use isobront_engine::{
    Command, PRINT_LEAD, PrintPlan, PrintTarget, Session, SongCommand, State, TICKS_PER_BAR, TICKS_PER_BEAT,
};
use isobront_link::{Desk, Sounds};
use isobront_proto::{Mmc, Setup};
use isobront_tracker::{
    Bus, Kit, LANES, MISTAKE, Playback, Progress, Render, Result, Stage, Step, tick_frame,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// An output for the pads that failed is tried again after so many seconds.
const AGAIN: f64 = 2.0;
/// The output stays open so many seconds for a Mikro that went away. When a
/// connection takes it over, going dark can take it two seconds.
const AWAY: f64 = 3.0;
/// An output that was asked to end has this long for it.
const ENDS: Duration = Duration::from_secs(1);
const BUSY: &str = "Stop the current pass first.";
// The display of the Mikro has room for 21 letters.
const CUED: &str = "A cue has the output.";
pub(crate) const STALLED: &str = "The output stalled.";
const UNOPENED: &str = "The output did not open.";

/// What is to be played, as it was at the click.
struct Start {
    render: Render,
    epoch: u64,
    revision: u64,
    bar: Option<u16>,
    bus: Bus,
    cue: bool,
}

impl Start {
    /// See [`Stream::whole`].
    fn whole(&self) -> bool {
        self.bar.is_none() && self.bus == Bus::Mix && !self.cue
    }

    /// What LOOP SONG counts for: no bar, which goes round in any case, no
    /// single strike, and no pass.
    fn song(&self) -> bool {
        self.bar.is_none() && !matches!(self.bus, Bus::Solo(_)) && !self.cue
    }
}

/// An output for the pads that did not open, or that broke.
struct Failed {
    choice: Choice,
    until: f64,
    why: String,
}

struct Stream {
    player: Playback,
    choice: Choice,
    /// It stays open for the pads, and rests while no song plays.
    live: bool,
    /// It has the whole song with the present kit. That is what PLAY on the
    /// Mikro starts.
    whole: bool,
    /// The song played, and its last place is not told yet.
    sang: bool,
    /// The song was told to rest, and is not seen to rest yet.
    halts: bool,
    /// When it was seen that the stream has to end, and whether it stalled
    /// already then.
    asked: Option<(Instant, bool)>,
    epoch: u64,
    revision: u64,
    bar: Option<u16>,
    cue: bool,
    single: bool,
    started: bool,
    number: Option<u64>,
    completed: Option<PrintPlan>,
    frames: u64,
}

impl Stream {
    fn position(&self, session: &Session, p: &Progress) -> u32 {
        let ticks =
            p.elapsed * u64::from(session.song.bpm()) * u64::from(TICKS_PER_BEAT) / (60 * u64::from(p.rate));
        let start = u32::from(self.bar.unwrap_or(0)) * TICKS_PER_BAR;
        (start + ticks as u32).min(session.song.end() - 1)
    }

    /// As [`Start::song`].
    fn song(&self) -> bool {
        self.bar.is_none() && !self.single && !self.cue
    }

    /// Only the pads have it: it rests, or it ends.
    fn idle(&self) -> bool {
        self.live && (self.player.stop_requested() || !self.player.plays())
    }

    /// Takes a changed song over where it plays. False if it cannot: the
    /// song has another tempo or length now, or this is a single strike.
    fn keeps_up(&mut self, session: &Session, kit: &Kit) -> bool {
        if self.revision != session.revision && !self.single {
            let rate = self.player.progress().rate;
            let song = Render::live(&session.song, kit.clone(), rate, self.bar);
            if song.and_then(|song| self.player.take_over(song)).is_ok() {
                self.revision = session.revision;
            }
        }
        self.revision == session.revision
    }

    /// Another song on the open output.
    fn load(&mut self, start: Start, play: bool) -> Result<()> {
        let (frames, whole) = (start.render.frames(), start.whole());
        self.player.load(start.render, play)?;
        (self.epoch, self.revision, self.bar) = (start.epoch, start.revision, start.bar);
        (self.whole, self.sang, self.halts, self.frames) = (whole, false, false, frames);
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Deck {
    pub(super) offline: bool,
    pub(super) outputs: Outputs,
    pub(super) band: Band,
    transfer: Transfer,
    read_epoch: Option<u64>,
    pub(super) review: bool,
    /// The song is heard once: the user switched LOOP SONG off.
    pub(super) once: bool,
    stream: Option<Stream>,
    /// It begins as soon as the output for the pads has ended.
    next: Option<Start>,
    failed: Option<Failed>,
    /// Since when the Mikro is to be used and is not open.
    away: Option<f64>,
    pub(super) pads: Arc<Pads>,
    pub(super) message: String,
    pub(super) error: bool,
}

impl Deck {
    pub(super) fn tell(&mut self, result: Result<String>) {
        self.error = result.is_err();
        self.message = result.unwrap_or_else(|why| why);
    }

    /// The stream, unless only the pads have it.
    fn active(&self) -> Option<&Stream> {
        self.stream.as_ref().filter(|s| !s.idle())
    }

    pub(super) fn busy(&self) -> bool {
        self.next.is_some() || self.active().is_some()
    }

    /// A cue is open, or it waits for the output.
    pub(super) fn cued(&self) -> bool {
        self.next.as_ref().is_some_and(|n| n.cue) || self.stream.as_ref().is_some_and(|s| s.cue)
    }

    /// The pads play, and this window has their Mikro. A window that shares
    /// the connection of another one sees the same state.
    pub(super) fn wants_pads(&self, state: &State, desk: &dyn Desk) -> bool {
        state.pads() && (self.offline || desk.clock_origin().is_some())
    }

    /// The open output has the old kit until the song is loaded again.
    pub(super) fn kit_changed(&mut self) {
        if let Some(stream) = &mut self.stream {
            stream.whole = false;
        }
    }

    /// What "Stop" ends: a preview, or a start that waits for the output.
    pub(super) fn preview(&self) -> Option<Progress> {
        let stream = self.stream.as_ref().filter(|s| !s.cue && (self.next.is_some() || !s.idle()))?;
        let mut progress = stream.player.progress();
        if !stream.choice.hdmi() {
            // The transport calls every gap one of HDMI.
            progress.underruns = 0;
        }
        Some(progress)
    }

    /// Only the sampler advances the offline playhead. Arrange sees its
    /// actual position instead of running a second, inaudible MIDI clock. So
    /// its LOOP is LOOP SONG there. The one of the MIDI song stays off, because
    /// a connection takes that over, and a song that goes round does not stop
    /// the recorder at its end.
    pub(super) fn show_preview(&self, session: &mut Session) {
        session.looping = !self.once;
        if let Some(stream) = self.active() {
            session.playback = isobront_engine::Playback::Playing;
            if !stream.single && stream.revision == session.revision {
                session.position = stream.position(session, &stream.player.progress());
            }
        }
    }

    pub(super) fn mix(&mut self, state: &State, kit: &Kit, from_ruler: bool) {
        let session = &state.session;
        let rate = self.outputs.rate();
        let render =
            Render::new(&session.song, kit.clone(), rate, None, !self.once).and_then(|mut render| {
                if from_ruler {
                    render.locate(tick_frame(session.position, session.song.bpm(), rate))?;
                }
                Ok(render)
            });
        self.begin(state, render, None, Bus::Mix, false);
    }

    /// The song goes round from now on, or it ends at its end. That counts for
    /// the one that plays too, and for one that waits for its output.
    fn switch_loop(&mut self, on: bool) {
        self.once = !on;
        self.outputs.keep_looping(on);
        if let Some(next) = self.next.as_mut().filter(|next| next.song()) {
            next.render.set_looping(on);
        }
        if let Some(stream) = self.stream.as_ref().filter(|stream| stream.song())
            && let Err(why) = stream.player.set_looping(on)
        {
            self.tell(Err(why));
        }
    }

    pub(super) fn arrange(&mut self, state: &State, kit: &Kit, action: &SongCommand) -> bool {
        let tick = match action {
            SongCommand::Play => {
                self.mix(state, kit, true);
                return true;
            }
            SongCommand::Stop => {
                self.stop_preview();
                return true;
            }
            SongCommand::Loop { on } => {
                self.switch_loop(*on);
                return true;
            }
            SongCommand::Locate { tick } => *tick,
            _ => return false,
        };
        if let Some(stream) = self.stream.as_mut().filter(|s| !s.idle()) {
            let p = stream.player.progress();
            if stream.bar.is_none() && p.bus == Bus::Mix {
                let frame = tick_frame(tick, state.session.song.bpm(), p.rate);
                if let Err(why) = stream.player.arrange(Some(frame), !self.once) {
                    self.tell(Err(why));
                }
            } else {
                self.stop_preview();
            }
        }
        // The editor also needs the new ruler position.
        false
    }

    fn target(&self, state: &State, desk: &dyn Desk) -> Result<PrintTarget> {
        if self.outputs.hdmi() {
            return Err("HDMI is for listening. Choose S/PDIF or RCA line to record.".into());
        }
        if state.link != isobront_engine::Link::Online {
            return Err("Local playback and export available. Connect the VS-1680 to record.".into());
        }
        if desk.clock_origin().is_none() {
            return Err("Use the VS Studio window that owns the MIDI connection.".into());
        }
        PrintTarget::read(state, self.transfer.plan(), self.outputs.digital(), self.outputs.rate())
            .map_err(str::to_owned)
    }

    pub(super) fn policy(&self, state: &State, desk: &dyn Desk) -> Option<Result<PrintTarget>> {
        let stream = self.active()?;
        let active = stream.player.progress();
        Some(if !stream.cue {
            Err("Stop local audio first. Cue the intended transfer to record it.".into())
        } else if stream.revision != state.session.revision || stream.epoch != state.epoch {
            Err("The song or recorder changed. Release the output and cue again.".into())
        } else if stream.number.is_some() || active.stage != Stage::Ready {
            Err("Wait for a fresh cue before recording.".into())
        } else if active.stalled() {
            Err("Audio output stalled. Release it and cue again.".into())
        } else if active.bus != Bus::from(self.transfer.plan()) {
            Err("The Tracker output changed. Release the output and cue again.".into())
        } else {
            self.target(state, desk)
        })
    }

    pub(super) fn recorded(&mut self, number: u64) {
        if let Some(stream) = &mut self.stream {
            stream.number = Some(number);
            stream.completed = None;
        }
    }

    /// It also takes back a start that waits.
    pub(super) fn stop_preview(&mut self) {
        self.next = None;
        let Some(stream) = self.stream.as_mut().filter(|s| !s.cue) else { return };
        match stream.player.handle() {
            // The song rests, and the output stays open for the pads.
            Some(output) if stream.live && (output.open() || stream.idle()) => {
                stream.halts = output.song(false);
            }
            // One that opens or stalls hears nothing before its device goes
            // on. So it has to end.
            _ => stream.player.stop(),
        }
    }

    pub(super) fn head(&self, state: &State) -> Option<(u16, usize)> {
        let stream = self.stream.as_ref()?;
        let p = stream.player.progress();
        if p.stage != Stage::Playing || stream.single || stream.revision != state.session.revision {
            return None;
        }
        let steps = p.elapsed * u64::from(state.session.song.bpm()) / (15 * u64::from(p.rate));
        let bar = stream.bar.unwrap_or((steps / 16) as u16);
        (bar < state.session.song.bars()).then_some((bar, (steps % 16) as usize))
    }

    // Called from every page. Leaving the tracker must never strand a pass.
    pub(super) fn follow(
        &mut self,
        ui: &Ui,
        state: &State,
        kit: &Kit,
        desk: &dyn Desk,
        commands: &mut Vec<Command>,
    ) {
        let missing = self.outputs.prompt().is_some();
        self.outputs.refresh(ui);
        if missing && self.outputs.prompt().is_none() && self.error {
            self.tell(Ok(String::new()));
        }
        if state.record.is_on() && self.next.take().is_some() {
            self.tell(Err(BUSY.into()));
        }
        // While it is looked for, this is each port in turn.
        let recorder = state.ports.recorder.as_deref();
        if let Err(why) = self.band.follow(recorder.filter(|_| state.link == isobront_engine::Link::Online)) {
            self.tell(Err(why));
        }
        let (wanted, now) = (self.wants_pads(state, desk), ui.input(|i| i.time));
        let away = state.mikro.on && !state.mikro.open;
        self.away = away.then(|| self.away.unwrap_or(now));
        let stays = wanted || self.away.is_some_and(|since| now < since + AWAY);
        if self.stream.as_ref().is_some_and(|s| s.player.progress().stalled()) {
            self.outputs.doubt(false);
            self.band.hush();
        }
        if wanted && let Err(why) = self.outputs.look(ui) {
            self.tell(Err(why));
        }
        if self.pads.broke() {
            self.give_up(MISTAKE, now);
        }
        if let Some(why) = self.stuck() {
            self.give_up(why, now);
            // Somebody wanted this end. So it is told each time.
            self.tell(Err(why.into()));
        }
        match self.stream.as_ref().map(|s| s.live) {
            Some(true) => self.follow_pads(state, kit, stays, now, commands),
            Some(false) => self.follow_stream(ui, state, kit, desk, commands),
            None => {}
        }
        if self.stream.is_none() {
            if let Some(next) = self.next.take() {
                let result = self.open(next, false);
                self.tell(result.map(|()| String::new()));
            } else if wanted && !self.outputs.typing && self.outputs.prompt().is_none() {
                self.open_pads(state, kit, now);
            }
        }
        // The field says it again when it is drawn.
        self.outputs.typing = false;
        let again = match (&self.stream, &self.failed) {
            // It rests most of the time. Then it only has to be seen that it broke.
            (Some(s), _) if s.live && s.player.progress().stage == Stage::Holding => 0.1,
            (Some(_), _) => 0.02,
            (None, Some(failed)) if wanted => (failed.until - now).max(0.0),
            _ => f64::MAX,
        };
        if again < f64::MAX {
            ui.ctx().request_repaint_after(Duration::from_secs_f64(again));
        }
        let (open, why) = self.reached();
        self.pads.set(open, why);
    }

    /// What the pads reach now, or why they reach nothing: what failed, then
    /// what is still to be chosen, then the cue.
    fn reached(&self) -> (Option<Box<dyn Sounds>>, Option<String>) {
        let (choice, stream) = (self.outputs.choice(), self.stream.as_ref());
        let failed = self.failed.as_ref().filter(|f| f.choice == choice).map(|f| f.why.as_str());
        let stalled = stream.is_some_and(|s| s.player.progress().stalled());
        let why = failed
            .or(stalled.then_some(STALLED))
            .or(self.outputs.prompt())
            .or(self.cued().then_some(CUED))
            .map(str::to_owned);
        let open = stream.and_then(|s| {
            let (bus, song) = (s.player.progress().bus, !s.single);
            s.player.handle().map(|live| Box::new(Open { live, bus, song }) as Box<dyn Sounds>)
        });
        (open, why)
    }

    /// Opens the chosen output for the pads, unless it failed a moment ago.
    fn open_pads(&mut self, state: &State, kit: &Kit, now: f64) {
        let choice = self.outputs.choice();
        if self.failed.as_ref().is_some_and(|f| f.choice == choice && now < f.until) {
            return;
        }
        let start = whole_song(state, kit, self.outputs.rate(), !self.once, &mut self.band);
        if let Err(why) = start.and_then(|start| self.open(start, true)) {
            self.fail(choice, why, now);
        }
    }

    /// The Mikro shows the reason until it is over. The window tells it once.
    fn fail(&mut self, choice: Choice, mut why: String, now: f64) {
        if choice == self.outputs.choice() {
            why = self.outputs.explain(why, self.failed.as_ref().is_some_and(|f| f.choice == choice));
        }
        if !self.failed.as_ref().is_some_and(|f| f.choice == choice && f.why == why) {
            self.tell(Err(why.clone()));
        }
        self.failed = Some(Failed { choice, until: now + AGAIN, why });
    }

    /// Why the stream is not waited for any longer: it was asked to end, and
    /// its device does not let it.
    fn stuck(&mut self) -> Option<&'static str> {
        let waits = self.next.is_some();
        let stream = self.stream.as_mut().filter(|s| s.player.stop_requested())?;
        let p = stream.player.progress();
        let (asked, stalled) = *stream.asked.get_or_insert_with(|| (Instant::now(), p.stalled()));
        let late = asked.elapsed() >= ENDS;
        match p.stage {
            Stage::Failed | Stage::Finished => None,
            // What is to begin after it waits until somebody takes it back.
            Stage::Opening => (late && !waits).then_some(UNOPENED),
            _ => (late || stalled).then_some(STALLED),
        }
    }

    /// Leaves the stream alone. It ends by itself as soon as its device lets
    /// it, and plays nothing more. Joining it would block the window while its
    /// writer is blocked.
    fn give_up(&mut self, why: &str, now: f64) {
        self.next = None;
        if let Some(stream) = self.stream.take() {
            self.fail(stream.choice, why.into(), now);
        }
    }

    /// Looks after the output that stays open for the pads.
    fn follow_pads(&mut self, state: &State, kit: &Kit, stays: bool, now: f64, commands: &mut Vec<Command>) {
        let Some(stream) = &mut self.stream else { return };
        // First whether the song plays, then where it is. The other way round
        // a song that ends in between would seem to rest before its end.
        let plays = stream.player.plays();
        let p = stream.player.progress();
        if matches!(p.stage, Stage::Failed | Stage::Finished) {
            let Some(Stream { player, choice, .. }) = self.stream.take() else { return };
            if let Err(why) = player.finish() {
                self.fail(choice, why, now);
            }
            return;
        }
        if let Some(failed) = self.failed.take_if(|_| p.stage != Stage::Opening)
            && failed.why == self.message
        {
            self.error = false;
            self.message.clear();
        }
        if stream.player.stop_requested() {
            return;
        }
        stream.halts &= plays;
        if plays {
            stream.sang = true;
        } else if std::mem::take(&mut stream.sang)
            && self.offline
            && stream.bar.is_none()
            && stream.revision == state.session.revision
        {
            let ended = p.elapsed >= stream.frames;
            let tick = if ended { 0 } else { stream.position(&state.session, &p) };
            commands.push(Command::Song(SongCommand::Locate { tick }));
        }
        // Half of a name can be the name of another output.
        let other = stream.choice != self.outputs.choice() && !self.outputs.typing;
        let unwanted = !stays || other;
        // A song goes on without the pads. On an output that stalls it cannot,
        // and neither can it be told there to rest.
        if state.record.is_on() || !plays && unwanted || p.stalled() && (unwanted || stream.halts) {
            stream.player.stop();
        } else if !stream.keeps_up(&state.session, kit) || !plays && !stream.whole {
            let song = whole_song(state, kit, p.rate, !self.once, &mut self.band);
            if song.and_then(|song| stream.load(song, false)).is_err() {
                // The next frame opens it again, or tells why it cannot.
                stream.player.stop();
            }
        }
    }

    /// Looks after a preview or a pass.
    fn follow_stream(
        &mut self,
        ui: &Ui,
        state: &State,
        kit: &Kit,
        desk: &dyn Desk,
        commands: &mut Vec<Command>,
    ) {
        let Some(stream) = &mut self.stream else { return };
        let p = stream.player.progress();
        ui.ctx().request_repaint_after(Duration::from_millis(20));
        let running = state.print.filter(|r| Some(r.command) == stream.number);
        if matches!(p.stage, Stage::Failed | Stage::Finished) {
            let stream = self.stream.take().unwrap();
            if self.offline
                && p.stage == Stage::Finished
                && stream.revision == state.session.revision
                && stream.bar.is_none()
                && p.bus == Bus::Mix
            {
                let tick =
                    if stream.player.stop_requested() { stream.position(&state.session, &p) } else { 0 };
                commands.push(Command::Song(SongCommand::Locate { tick }));
            }
            let result = stream.player.finish();
            if running.is_some() {
                commands.push(stop());
            }
            if result.is_err() {
                self.outputs.doubt(true);
            }
            self.tell(result.map(|_| {
                if stream.cue {
                    "Output released.".into()
                } else {
                    let hdmi = if stream.choice.hdmi() { "HDMI " } else { "" };
                    match p.underruns {
                        0 => "Preview ended.".into(),
                        1 => format!("Preview ended with one {hdmi}audio gap."),
                        gaps => format!("Preview ended with {gaps} {hdmi}audio gaps."),
                    }
                }
            }));
            return;
        }
        if running.is_some() && p.stalled() {
            // Drop signals the worker to stop. Joining a blocked PCM writer
            // here would also prevent the window from issuing MIDI Stop.
            commands.push(stop());
            self.stream = None;
            self.tell(Err("Audio output stalled. Verify Stop on the VS and check the take.".into()));
            return;
        }
        if !stream.cue {
            if state.record.is_on() || !stream.keeps_up(&state.session, kit) {
                stream.player.stop();
            }
            return;
        }
        if stream.number.is_none() {
            return;
        }
        let Some(run) = running else {
            stream.number = None;
            let result = stream.player.hold();
            if p.stage == Stage::Holding && stream.started && p.elapsed == stream.frames {
                stream.completed = Some(self.transfer.plan());
                self.tell(result.map(|()| {
                    "Pass audio ended. Check the take before re-cueing or releasing the output.".into()
                }));
            } else {
                self.tell(Err(result.err().unwrap_or_else(|| {
                    "Pass interrupted. Verify Stop on the VS and check this take.".into()
                })));
            }
            return;
        };
        if !stream.started
            && let Some(since) = run.started
        {
            let start = desk
                .clock_origin()
                .ok_or_else(|| "Lost the direct MIDI connection.".to_owned())
                .and_then(|origin| stream.player.trigger(origin + since + PRINT_LEAD));
            if let Err(why) = start {
                commands.push(stop());
                self.tell(Err(format!("Stop requested. {why}")));
                return;
            }
            stream.started = true;
        }
    }

    fn play(&mut self, state: &State, kit: &Kit, bar: Option<u16>, bus: Bus, cue: bool) {
        // A pass is heard once, whatever the switch says.
        let looping = bar.is_some() || !cue && !self.once;
        let render = Render::new(&state.session.song, kit.clone(), self.outputs.rate(), bar, looping);
        self.begin(state, render, bar, bus, cue);
    }

    pub(super) fn audition(&mut self, state: &State, kit: &Kit, lane: usize, step: Step) {
        let render =
            Render::audition(kit.clone(), self.outputs.rate(), lane as u8, step, state.session.song.bpm());
        self.begin(state, render, None, Bus::Solo(lane as u8), false);
    }

    fn begin(&mut self, state: &State, render: Result<Render>, bar: Option<u16>, bus: Bus, cue: bool) {
        let result = (|| {
            if self.busy() || state.record.is_on() {
                return Err(BUSY.into());
            }
            let (epoch, revision) = (state.epoch, state.session.revision);
            let mut render = render?;
            if !cue {
                render = render.with_instruments(self.band.feed(), bus);
            }
            let start = Start { render, epoch, revision, bar, bus, cue };
            let choice = self.outputs.choice();
            match &mut self.stream {
                None => self.open(start, false)?,
                // The output for the pads plays the mix too.
                Some(stream)
                    if bus == Bus::Mix
                        && !cue
                        && stream.choice == choice
                        && !stream.player.stop_requested() =>
                {
                    stream.load(start, true)?;
                }
                // Everything else opens its own output, when this one has ended.
                Some(stream) => {
                    stream.player.stop();
                    self.next = Some(start);
                }
            }
            Ok(String::new())
        })();
        self.tell(result);
    }

    /// Opens the chosen output. `live`: it stays open for the pads.
    fn open(&mut self, start: Start, live: bool) -> Result<()> {
        let whole = start.whole();
        let Start { render, epoch, revision, bar, bus, cue } = start;
        let frames = render.frames();
        let choice = self.outputs.choice();
        let player = if live { self.outputs.live(render)? } else { self.outputs.play(render, bus, cue)? };
        self.stream = Some(Stream {
            player,
            choice,
            live,
            whole,
            sang: false,
            halts: false,
            asked: None,
            epoch,
            bar,
            cue,
            single: matches!(bus, Bus::Solo(_)) && bar.is_none(),
            revision,
            frames,
            started: false,
            number: None,
            completed: None,
        });
        Ok(())
    }

    pub(super) fn listen(&mut self, ui: &mut Ui, state: &State, kit: &Kit, bar: u16, lane: usize) {
        ui.horizontal_wrapped(|ui| {
            let can_play = !self.busy() && !state.record.is_on();
            for (label, at, bus) in [
                ("Play mix", None, Bus::Mix),
                ("Loop bar", Some(bar), Bus::Mix),
                ("Solo lane", Some(bar), Bus::Solo(lane as u8)),
                if self.offline {
                    ("Hear pair", None, Bus::Pair(self.transfer.pair))
                } else {
                    let bus = Bus::from(self.transfer.plan());
                    (if matches!(bus, Bus::Pair(_)) { "Hear pair" } else { "Hear output" }, None, bus)
                },
            ] {
                if ui.add_enabled(can_play, Button::new(label)).clicked() {
                    if bus == Bus::Mix && at.is_none() {
                        self.mix(state, kit, false);
                    } else {
                        self.play(state, kit, at, bus, false);
                    }
                }
            }
            if ui.add_enabled(self.preview().is_some(), Button::new("Stop audio")).clicked() {
                self.stop_preview();
            }
            let name = "Loop song: at its end the song starts again";
            let lit = Lit::Shown(!self.once);
            if lamp(ui, vec2(84.0, 22.0), "LOOP SONG", name, lit, theme::LCD).clicked() {
                self.switch_loop(self.once);
            }
            if let Some(s) = &self.stream {
                let p = s.player.progress();
                let desc = match p.stage {
                    _ if p.stalled() => STALLED,
                    Stage::Holding if s.live => "Open for the pads",
                    Stage::Ready if s.number.is_some() => "Waiting for MIDI Start",
                    Stage::Ready => "Carrier open",
                    Stage::Lead => "Lead-in",
                    Stage::Playing => "Playing",
                    Stage::Holding => "Holding silence",
                    Stage::Opening => "Opening",
                    Stage::Finished => "Stopped",
                    Stage::Failed => "Output failed",
                };
                ui.colored_label(
                    theme::PLAY,
                    format!("{desc}   {}   {:.1} s", p.format, p.elapsed as f64 / f64::from(p.rate)),
                );
                if p.underruns > 0 {
                    let name = if s.choice.hdmi() { "HDMI gaps" } else { "Gaps" };
                    ui.colored_label(theme::MUTE, format!("{name}  {}", p.underruns));
                }
                ui.add(
                    egui::ProgressBar::new(p.elapsed as f32 / s.frames as f32)
                        .desired_width(96.0)
                        .fill(theme::PLAY),
                );
            }
        });
    }

    /// The switch of a track between its samples and an instrument. It counts
    /// at once, also for a song that plays.
    pub(super) fn plays_on(&mut self, ui: &mut Ui, lane: usize, rect: Rect) {
        match self.band.button(ui, lane, rect) {
            Some(Ok(choice)) => self.outputs.keep_track(lane, choice),
            Some(Err(why)) => self.tell(Err(why)),
            None => {}
        }
    }

    fn meters(&self, ui: &mut Ui) {
        let peak = self.stream.as_ref().map_or([0.0; 2], |s| s.player.progress().peaks);
        for (name, value) in ["L", "R"].into_iter().zip(peak) {
            ui.horizontal(|ui| {
                ui.monospace(name);
                let db = 20.0 * value.max(0.001).log10();
                let width = ui.available_width() - 62.0;
                let (rect, _) = ui.allocate_exact_size(vec2(width, 9.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 1, theme::WELL);
                for step in 0..32 {
                    let from = step as f32 / 32.0;
                    if (db + 60.0) / 60.0 <= from {
                        break;
                    }
                    let mut bar = rect;
                    bar.min.x += from * width;
                    bar.max.x = bar.min.x + width / 32.0 - 1.2;
                    ui.painter().rect_filled(bar, 0, if step >= 29 { theme::MUTE } else { theme::PLAY });
                }
                ui.monospace(if value <= 0.001 { "  --".to_owned() } else { format!("{db:5.1}") });
            });
        }
    }

    pub(super) fn output(
        &mut self,
        ui: &mut Ui,
        state: &State,
        desk: &dyn Desk,
        kit: &Kit,
        cmd: &mut Vec<Command>,
    ) {
        let missing = self.outputs.prompt().is_some();
        let open = self.stream.as_ref().is_some_and(|stream| {
            !matches!(stream.player.progress().stage, Stage::Opening | Stage::Finished | Stage::Failed)
        });
        if let Err(why) = ui.add_enabled_ui(!self.busy(), |ui| self.outputs.ui(ui, open)).inner {
            self.tell(Err(why));
        } else if missing && self.outputs.prompt().is_none() && self.error {
            self.tell(Ok(String::new()));
        }
        if missing != self.outputs.prompt().is_some() {
            ui.ctx().request_repaint();
        }
        self.meters(ui);
        ui.add_space(4.0);
        let online = state.link == isobront_engine::Link::Online;
        if !self.offline && online && self.read_epoch != Some(state.epoch) && !state.record.is_on() {
            self.read_epoch = Some(state.epoch);
            if state.setup(Setup::Sync) == isobront_engine::Value::Unknown {
                cmd.push(Command::ReadSetup);
            }
        }
        if self.offline {
            ui.label(RichText::new("MONITOR PAIR").color(theme::LCD).strong());
            ui.add_enabled_ui(!self.busy(), |ui| self.transfer.pairs(ui));
            let i = self.transfer.pair as usize * 2;
            ui.monospace(format!("L  {}    R  {}", LANES[i], LANES[i + 1]));
            ui.colored_label(theme::DIM, "Hear pair plays these two lanes. Play mix plays all eight.");
            return;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("SEND TO VS-1680").color(theme::LCD).strong());
            if ui.add_enabled(online && !state.record.is_on(), Button::new("Read VS")).clicked() {
                cmd.extend([Command::ReadSetup, Command::ReadMixer, Command::ReadTracks]);
            }
        });
        let repeat = self.stream.as_ref().is_some_and(|s| {
            s.cue
                && s.number.is_none()
                && s.epoch == state.epoch
                && s.revision == state.session.revision
                && s.player.progress().stage == Stage::Holding
        }) && state.print.is_none()
            && !state.record.is_on();
        let digital = self.outputs.digital();
        let monitor = self.outputs.hdmi();
        self.transfer.choose(
            ui,
            state,
            (!monitor).then_some(digital),
            (!self.busy() || repeat) && !state.record.is_on(),
            cmd,
        );
        if monitor {
            ui.colored_label(theme::DIM, "HDMI monitors the selection. Choose RCA line or S/PDIF to send audio to the VS. Top Play plays the song here unless the recorder runs.");
            return;
        }
        let plan = self.transfer.plan();
        let individual = matches!(plan, PrintPlan::Individual { .. });
        let ready = self.policy(state, desk).is_some_and(|target| target.is_ok());
        ui.horizontal_wrapped(|ui| {
            if online && desk.clock_origin().is_some() {
                self.transfer.clock_control(ui, state, cmd);
            }
            let selected = self.outputs.prompt().is_none();
            ui.add_enabled_ui(selected && self.preview().is_none(), |ui| self.transfer.setup_button(ui, state, desk, digital));
            if let Some(stream) = self.stream.as_mut().filter(|s| !s.idle()) {
                if repeat && stream.completed == Some(plan)
                    && individual && state.at_rest()
                    && let Some(next) = self.transfer.next_pair(state)
                    && ui.button("Next pair + zero")
                        .on_hover_text("Cue the next lanes and return the VS to zero. Review the new routing and arms before recording.")
                        .clicked() {
                    match stream.player.recue(Bus::Pair(next)) {
                        Ok(()) => {
                            stream.started = false;
                            stream.completed = None;
                            self.transfer.pair = next;
                            cmd.push(Command::Transport { action: Mmc::LocateZero, confirmed: false });
                            self.error = false;
                            self.message = "Next pair requested. Check the takes, then use Route & arm.".into();
                        }
                        Err(why) => {
                            self.error = true;
                            self.message = why;
                        }
                    }
                }
                if repeat
                    && ui
                        .button("Re-cue")
                        .on_hover_text("Reset the song for this source without dropping digital lock.")
                        .clicked()
                {
                    stream.started = false;
                    stream.completed = None;
                    let result = stream.player.recue(plan.into());
                    self.error = result.is_err();
                    self.message = result
                        .map(|()| "Cue requested. Check the track selection and input routes.".into())
                        .unwrap_or_else(|why| why);
                }
                if stream.cue
                    && ui
                        .add_enabled(
                            state.print.is_none() && !state.record.is_on(),
                            Button::new("Release output"),
                        )
                        .clicked()
                {
                    stream.player.stop();
                }
            } else if ui
                .add_enabled(
                    selected
                        && self.next.is_none()
                        && !state.record.is_on()
                        && desk.clock_origin().is_some(),
                    Button::new(if individual { "Cue pair" } else { "Cue mix" }),
                )
                .on_hover_text("Open a silent output. The VS stays stopped.")
                .clicked()
            {
                self.play(state, kit, None, plan.into(), true);
            }
            if ready && ui.button("Review…").on_hover_text("Review the take before recording (R)").clicked()
            {
                self.review = true;
                ui.ctx().request_repaint();
            }
        });
        if let Some(result) = self.transfer.review_setup(ui, state, desk, digital, cmd) {
            self.tell(result);
        }
        let info = if state.print.is_some() {
            ("Check REC on the VS. Stop ends the pass early.", theme::MUTE)
        } else if self.stream.as_ref().is_some_and(|s| s.cue && s.player.progress().stage == Stage::Holding) {
            ("Choose the next output and re-cue, or release after Stop.", theme::MUTE)
        } else if let Some(why) = self.outputs.prompt() {
            (why, theme::MUTE)
        } else if let Err(why) = self.target(state, desk) {
            ui.colored_label(theme::DIM, why);
            return;
        } else if self.active().is_none() {
            ("Cue the output for this pass.", theme::DIM)
        } else if digital {
            ("Confirm Digital In Lock, then R to review.", theme::MUTE)
        } else if self.outputs.default_line() {
            ("Check the desktop output feeds the VS line inputs, then R to review.", theme::MUTE)
        } else {
            ("Check line levels, then R to review.", theme::MUTE)
        };
        ui.colored_label(info.1, info.0);
    }

    pub(super) fn status(&mut self, ui: &mut Ui, state: &State) {
        let Some(s) = &self.stream else { return };
        let cue = self.cued();
        let p = s.player.progress();
        let desc = if cue {
            let plan = self.transfer.plan();
            heading(plan, plan.destinations(&state.session.song))
        } else {
            format!("Preview on {}", self.outputs.label())
        };
        ui.label(desc);
        let stage = match p.stage {
            _ if p.stalled() => STALLED,
            Stage::Opening => "Opening",
            Stage::Ready if s.number.is_some() => "Waiting for MIDI Start",
            Stage::Ready => "Cued",
            Stage::Lead => "Lead-in",
            Stage::Playing if s.cue => "Sending to VS",
            Stage::Playing => "Playing",
            Stage::Holding => "Holding silence",
            Stage::Finished => "Stopped",
            Stage::Failed => "Output failed",
        };
        ui.colored_label(if cue { theme::MUTE } else { theme::PLAY }, stage);
        ui.monospace(format!("{:.1} s", p.elapsed as f64 / f64::from(p.rate)));
        if !s.cue && ui.button("Stop audio").clicked() {
            self.stop_preview();
        }
    }
}

/// The song from its first step, for the open output.
fn whole_song(state: &State, kit: &Kit, rate: u32, looping: bool, band: &mut Band) -> Result<Start> {
    let render = Render::live(&state.session.song, kit.clone(), rate, None)?;
    let mut render = render.with_instruments(band.feed(), Bus::Mix);
    render.set_looping(looping);
    let (epoch, revision) = (state.epoch, state.session.revision);
    Ok(Start { render, epoch, revision, bar: None, bus: Bus::Mix, cue: false })
}

fn stop() -> Command {
    Command::Transport { action: Mmc::Stop, confirmed: false }
}
