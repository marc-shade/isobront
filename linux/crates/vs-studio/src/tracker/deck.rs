//! The stereo output remains open across the MIDI Start edge. Only the
//! normal VS Studio confirmation dialog can turn a cue into a recording.
use super::{
    outputs::Outputs,
    transfer::{Transfer, heading},
};
use crate::theme;
use egui::{Button, RichText, Ui};
use std::time::Duration;
use vs_engine::{
    Command, PRINT_LEAD, PrintPlan, PrintTarget, Session, SongCommand, State, TICKS_PER_BAR, TICKS_PER_BEAT,
};
use vs_link::Desk;
use vs_proto::{Mmc, Setup};
use vs_tracker::{Bus, Kit, LANES, Playback, Progress, Render, Result, Stage, Step, tick_frame};

struct Stream {
    player: Playback,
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
}

#[derive(Default)]
pub(super) struct Deck {
    pub(super) offline: bool,
    pub(super) outputs: Outputs,
    transfer: Transfer,
    read_epoch: Option<u64>,
    pub(super) review: bool,
    stream: Option<Stream>,
    pub(super) message: String,
    pub(super) error: bool,
}

impl Deck {
    pub(super) fn tell(&mut self, result: Result<String>) {
        self.error = result.is_err();
        self.message = result.unwrap_or_else(|why| why);
    }

    pub(super) fn busy(&self) -> bool {
        self.stream.is_some()
    }

    pub(super) fn preview(&self) -> Option<Progress> {
        let stream = self.stream.as_ref().filter(|s| !s.cue)?;
        Some(stream.player.progress())
    }

    /// Only the sampler advances the offline playhead. Arrange sees its
    /// actual position instead of running a second, inaudible MIDI clock.
    pub(super) fn show_preview(&self, session: &mut Session) {
        if let Some(stream) = &self.stream {
            session.playback = vs_engine::Playback::Playing;
            if !stream.single && stream.revision == session.revision {
                session.position = stream.position(session, &stream.player.progress());
            }
        }
    }

    pub(super) fn mix(&mut self, state: &State, kit: &Kit, from_ruler: bool) {
        let session = &state.session;
        let rate = self.outputs.rate();
        let render = Render::new(&session.song, kit.clone(), rate, None, self.offline && session.looping)
            .and_then(|mut render| {
                if from_ruler {
                    render.locate(tick_frame(session.position, session.song.bpm(), rate))?;
                }
                Ok(render)
            });
        self.begin(state, render, None, Bus::Mix, false);
    }

    pub(super) fn arrange(&mut self, state: &State, kit: &Kit, action: &SongCommand) -> bool {
        let (position, looping) = match action {
            SongCommand::Play => {
                self.mix(state, kit, true);
                return true;
            }
            SongCommand::Stop => {
                self.stop_preview();
                return true;
            }
            SongCommand::Locate { tick } => (Some(*tick), state.session.looping),
            SongCommand::Loop { on } => (None, *on),
            _ => return false,
        };
        if let Some(stream) = &self.stream {
            let p = stream.player.progress();
            if stream.bar.is_none() && p.bus == Bus::Mix {
                let frame = position.map(|tick| tick_frame(tick, state.session.song.bpm(), p.rate));
                if let Err(why) = stream.player.arrange(frame, looping) {
                    self.tell(Err(why));
                }
            } else if position.is_some() {
                self.stop_preview();
            }
        }
        // The editor also needs the new ruler position or loop flag.
        false
    }

    fn target(&self, state: &State, desk: &dyn Desk) -> Result<PrintTarget> {
        if self.outputs.hdmi() {
            return Err("HDMI is for listening. Choose S/PDIF or RCA line to record.".into());
        }
        if state.link != vs_engine::Link::Online {
            return Err("Local playback and export available. Connect the VS-1680 to record.".into());
        }
        if desk.clock_origin().is_none() {
            return Err("Use the VS Studio window that owns the MIDI connection.".into());
        }
        PrintTarget::read(state, self.transfer.plan(), self.outputs.digital(), self.outputs.rate())
            .map_err(str::to_owned)
    }

    pub(super) fn policy(&self, state: &State, desk: &dyn Desk) -> Option<Result<PrintTarget>> {
        let stream = self.stream.as_ref()?;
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

    pub(super) fn stop_preview(&self) {
        if let Some(stream) = &self.stream
            && !stream.cue
        {
            stream.player.stop();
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
    pub(super) fn follow(&mut self, ui: &Ui, state: &State, desk: &dyn Desk, commands: &mut Vec<Command>) {
        let missing = self.outputs.prompt().is_some();
        self.outputs.refresh(ui);
        if missing && self.outputs.prompt().is_none() && self.error {
            self.tell(Ok(String::new()));
        }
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
            self.tell(result.map(|_| {
                if stream.cue {
                    "Output released.".into()
                } else if p.underruns == 1 {
                    "Preview ended with one HDMI audio gap.".into()
                } else if p.underruns > 1 {
                    format!("Preview ended with {} HDMI audio gaps.", p.underruns)
                } else {
                    "Preview ended.".into()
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
            if state.record.is_on() || state.session.revision != stream.revision {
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
        let render = Render::new(&state.session.song, kit.clone(), self.outputs.rate(), bar, bar.is_some());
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
                return Err("Stop the current pass first.".into());
            }
            let render = render?;
            let frames = render.frames();
            let player = self.outputs.play(render, bus, cue)?;
            self.stream = Some(Stream {
                player,
                epoch: state.epoch,
                bar,
                cue,
                single: matches!(bus, Bus::Solo(_)) && bar.is_none(),
                revision: state.session.revision,
                frames,
                started: false,
                number: None,
                completed: None,
            });
            Ok(String::new())
        })();
        self.tell(result);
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
            if ui
                .add_enabled(self.stream.as_ref().is_some_and(|s| !s.cue), Button::new("Stop audio"))
                .clicked()
            {
                self.stop_preview();
            }
            if let Some(s) = &self.stream {
                let p = s.player.progress();
                let desc = match p.stage {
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
                    ui.colored_label(theme::MUTE, format!("HDMI gaps  {}", p.underruns));
                }
                ui.add(
                    egui::ProgressBar::new(p.elapsed as f32 / s.frames as f32)
                        .desired_width(96.0)
                        .fill(theme::PLAY),
                );
            }
        });
    }

    fn meters(&self, ui: &mut Ui) {
        let peak = self.stream.as_ref().map_or([0.0; 2], |s| s.player.progress().peaks);
        for (name, value) in ["L", "R"].into_iter().zip(peak) {
            ui.horizontal(|ui| {
                ui.monospace(name);
                let db = 20.0 * value.max(0.001).log10();
                let width = ui.available_width() - 62.0;
                let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 9.0), egui::Sense::hover());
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
        if let Err(why) = ui.add_enabled_ui(!self.busy(), |ui| self.outputs.ui(ui)).inner {
            self.tell(Err(why));
        } else if missing && self.outputs.prompt().is_none() && self.error {
            self.tell(Ok(String::new()));
        }
        if missing != self.outputs.prompt().is_some() {
            ui.ctx().request_repaint();
        }
        self.meters(ui);
        ui.add_space(4.0);
        let online = state.link == vs_engine::Link::Online;
        if !self.offline && online && self.read_epoch != Some(state.epoch) && !state.record.is_on() {
            self.read_epoch = Some(state.epoch);
            if state.setup(Setup::Sync) == vs_engine::Value::Unknown {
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
            ui.colored_label(theme::DIM, "HDMI monitors the selection. Choose RCA line or S/PDIF to send audio to the VS. Top Play controls the recorder.");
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
            if let Some(stream) = &mut self.stream {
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
                    selected && !state.record.is_on() && desk.clock_origin().is_some(),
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
        } else if self.stream.is_none() {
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

    pub(super) fn status(&self, ui: &mut Ui, state: &State) {
        let Some(s) = &self.stream else { return };
        let p = s.player.progress();
        let desc = if s.cue {
            let plan = self.transfer.plan();
            heading(plan, plan.destinations(&state.session.song))
        } else {
            format!("Preview on {}", self.outputs.label())
        };
        ui.label(desc);
        let stage = match p.stage {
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
        ui.colored_label(if s.cue { theme::MUTE } else { theme::PLAY }, stage);
        ui.monospace(format!("{:.1} s", p.elapsed as f64 / f64::from(p.rate)));
        if !s.cue && ui.button("Stop audio").clicked() {
            self.stop_preview();
        }
    }
}

fn stop() -> Command {
    Command::Transport { action: Mmc::Stop, confirmed: false }
}
