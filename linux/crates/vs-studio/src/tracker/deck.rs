//! The stereo output remains open across the MIDI Start edge. Only the
//! normal VS Studio confirmation dialog can turn a cue into a recording.
use crate::theme;
use egui::{Button, ComboBox, RichText, TextEdit, Ui};
use std::time::Duration;
use vs_engine::{Command, PRINT_LEAD, PrintTarget, State};
use vs_link::Desk;
use vs_proto::Mmc;
use vs_tracker::{Bus, Device, Kit, LANES, Playback, RATES, Render, Result, Stage, Step, devices};

struct Stream {
    player: Playback,
    epoch: u64,
    revision: u64,
    bar: Option<u16>,
    cue: bool,
    single: bool,
    started: bool,
    number: Option<u64>,
    frames: u64,
}

pub(super) struct Deck {
    names: Vec<String>,
    pub(super) rate: u32,
    digital: bool,
    device: String,
    other_device: String,
    pair: u8,
    stream: Option<Stream>,
    pub(super) message: String,
    pub(super) error: bool,
}

impl Default for Deck {
    fn default() -> Self {
        Self {
            names: Vec::new(),
            rate: RATES[0],
            digital: true,
            device: String::new(),
            other_device: "default".into(),
            pair: 0,
            stream: None,
            message: String::new(),
            error: false,
        }
    }
}

impl Deck {
    pub(super) fn tell(&mut self, result: Result<String>) {
        self.error = result.is_err();
        self.message = result.unwrap_or_else(|why| why);
    }

    pub(super) fn busy(&self) -> bool {
        self.stream.is_some()
    }

    fn scan(&mut self) {
        match devices() {
            Ok(names) => {
                self.names = names;
                let digital = if self.digital { &mut self.device } else { &mut self.other_device };
                // Never replace an explicit selection by scanning, or guess
                // between two different optical interfaces.
                let mut choices =
                    self.names.iter().filter(|n| !n.starts_with("hw:") && Device::is_digital_name(n));
                if digital.is_empty()
                    && let Some(first) = choices.next()
                    && choices.next().is_none()
                {
                    digital.clone_from(first);
                }
            }
            Err(e) => self.tell(Err(e)),
        }
    }

    fn target(&self, state: &State, desk: &dyn Desk) -> Result<PrintTarget> {
        if state.link != vs_engine::Link::Online {
            return Err("Local playback and export available. Connect the VS-1680 to record.".into());
        }
        if desk.clock_origin().is_none() {
            return Err("Use the VS Studio window that owns the MIDI connection.".into());
        }
        PrintTarget::read(state, self.pair, self.digital, self.rate).map_err(str::to_owned)
    }

    pub(super) fn policy(&self, state: &State, desk: &dyn Desk) -> Option<Result<PrintTarget>> {
        let stream = self.stream.as_ref()?;
        let active = stream.player.progress();
        Some(if !stream.cue {
            Err("Stop local audio first. Cue a pair to record it.".into())
        } else if stream.revision != state.session.revision || stream.epoch != state.epoch {
            Err("The song or recorder changed. Release the output and cue again.".into())
        } else if stream.number.is_some() || active.stage != Stage::Ready {
            Err("Wait for a fresh pair cue before recording.".into())
        } else if active.stalled() {
            Err("Audio output stalled. Release it and cue again.".into())
        } else if active.bus != Bus::Pair(self.pair) {
            Err("The output pair changed. Release the output and cue again.".into())
        } else {
            self.target(state, desk)
        })
    }

    pub(super) fn recorded(&mut self, number: u64) {
        if let Some(stream) = &mut self.stream {
            stream.number = Some(number);
        }
    }

    pub(super) fn stop_preview(&mut self) {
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
        let Some(stream) = &mut self.stream else { return };
        let p = stream.player.progress();
        ui.ctx().request_repaint_after(Duration::from_millis(20));
        let running = state.print.filter(|r| Some(r.command) == stream.number);
        if matches!(p.stage, Stage::Failed | Stage::Finished) {
            let stream = self.stream.take().unwrap();
            let result = stream.player.finish();
            if running.is_some() {
                commands.push(stop());
            }
            self.tell(result.map(|_| if stream.cue { "Output released." } else { "Preview ended." }.into()));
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
            if p.stage == Stage::Holding {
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
        let render = Render::new(&state.session.song, kit.clone(), self.rate, bar, bar.is_some());
        self.begin(state, render, bar, bus, cue);
    }

    pub(super) fn audition(&mut self, state: &State, kit: &Kit, lane: usize, step: Step) {
        let render = Render::audition(kit.clone(), self.rate, lane as u8, step, state.session.song.bpm());
        self.begin(state, render, None, Bus::Solo(lane as u8), false);
    }

    fn begin(&mut self, state: &State, render: Result<Render>, bar: Option<u16>, bus: Bus, cue: bool) {
        let device = Device { name: self.device.trim().to_owned(), digital: self.digital };
        let result = (|| {
            if device.name.is_empty() {
                return Err("Choose the Linux output in Stereo out first.".into());
            }
            if self.busy() || state.record.is_on() {
                return Err("Stop the current pass first.".into());
            }
            let render = render?;
            let frames = render.frames();
            let player = Playback::start(device, render, bus, cue)?;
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
                ("Hear pair", None, Bus::Pair(self.pair)),
            ] {
                if ui.add_enabled(can_play, Button::new(label)).clicked() {
                    self.play(state, kit, at, bus, false);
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
        ui.add_enabled_ui(!self.busy(), |ui| {
            ui.horizontal(|ui| {
                let was = self.digital;
                ui.selectable_value(&mut self.digital, true, "S/PDIF");
                ui.selectable_value(&mut self.digital, false, "RCA line");
                if was != self.digital {
                    std::mem::swap(&mut self.device, &mut self.other_device);
                }
                let rates = ComboBox::from_id_salt("sampling")
                    .width(92.0)
                    .selected_text(format!("{} Hz", self.rate))
                    .show_ui(ui, |ui| {
                        for rate in RATES {
                            ui.selectable_value(&mut self.rate, rate, format!("{rate} Hz"));
                        }
                    });
                ui.ctx().accesskit_node_builder(rates.response.id, |node| node.set_label("Sample rate"));
            });
            ui.horizontal(|ui| {
                if ui.button("Scan").on_hover_text("Refresh ALSA playback devices").clicked() {
                    self.scan();
                }
                let outputs = ComboBox::from_id_salt("outputs")
                    .width((ui.available_width() - 4.0).max(96.0))
                    .truncate()
                    .selected_text(if self.device.is_empty() { "Select ALSA output" } else { &self.device })
                    .show_ui(ui, |ui| {
                        for name in &self.names {
                            if !self.digital || Device::is_digital_name(name) {
                                ui.selectable_value(&mut self.device, name.clone(), name);
                            }
                        }
                    });
                ui.ctx().accesskit_node_builder(outputs.response.id, |node| node.set_label("ALSA output"));
            });
            let field = ui.add(
                TextEdit::singleline(&mut self.device)
                    .desired_width(f32::INFINITY)
                    .hint_text(if self.digital { "iec958:CARD=...,DEV=..." } else { "ALSA line output" }),
            );
            ui.ctx().accesskit_node_builder(field.id, |node| node.set_label("PCM name"));
        });
        self.meters(ui);
        ui.add_space(4.0);
        ui.label(RichText::new("VS-1680    /    STEREO PASSES").color(theme::LCD).strong());
        let repeat = self.stream.as_ref().is_some_and(|s| {
            s.cue
                && s.number.is_none()
                && s.epoch == state.epoch
                && s.revision == state.session.revision
                && s.player.progress().stage == Stage::Holding
        }) && state.print.is_none()
            && !state.record.is_on();
        ui.add_enabled_ui(!self.busy() || repeat, |ui| {
            ui.horizontal(|ui| {
                for p in 0..4 {
                    ui.selectable_value(&mut self.pair, p, format!("{} + {}", p * 2 + 1, p * 2 + 2));
                }
            });
        });
        let i = self.pair as usize * 2;
        let source = if self.digital { 9 } else { 1 };
        for (side, tag) in ["L", "R"].iter().enumerate() {
            ui.colored_label(
                theme::TEXT,
                RichText::new(format!(
                    "{tag}   {:<6}   IN {:02}   >   T{:02}",
                    LANES[i + side],
                    source + side,
                    i + side + 1
                ))
                .monospace(),
            );
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    state.link == vs_engine::Link::Online && state.print.is_none(),
                    Button::new("Read VS"),
                )
                .clicked()
            {
                cmd.extend([Command::ReadSetup, Command::ReadMixer, Command::ReadTracks]);
            }
            if let Some(stream) = &mut self.stream {
                if repeat
                    && ui
                        .button("Re-cue")
                        .on_hover_text("Reset the song and cue this pair without dropping digital lock.")
                        .clicked()
                {
                    stream.started = false;
                    let result = stream.player.recue(self.pair);
                    self.error = result.is_err();
                    self.message = result
                        .map(|()| "Pair cued. Check routes and arms before each pass.".into())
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
                .add_enabled(!state.record.is_on(), Button::new("Cue pair"))
                .on_hover_text("Start silent stereo output. Does not arm or start recording.")
                .clicked()
            {
                self.play(state, kit, None, Bus::Pair(self.pair), true);
            }
        });
        let info = if state.print.is_some() {
            ("Check REC on the VS. Stop ends the pass early.", theme::MUTE)
        } else if self.stream.as_ref().is_some_and(|s| s.cue && s.player.progress().stage == Stage::Holding) {
            ("Choose a pair and re-cue to keep the clock. Release after Stop.", theme::MUTE)
        } else if let Err(why) = self.target(state, desk) {
            ui.colored_label(theme::DIM, why);
            return;
        } else if self.stream.is_none() {
            ("Cue the pair to open the output.", theme::DIM)
        } else if self.digital {
            ("Confirm Digital In Lock, then R to review and record.", theme::MUTE)
        } else {
            ("Check line levels, then R to review and record.", theme::MUTE)
        };
        ui.colored_label(info.1, info.0);
    }

    pub(super) fn init(&mut self) {
        if self.names.is_empty() && self.device.is_empty() {
            self.scan();
        }
    }
}

fn stop() -> Command {
    Command::Transport { action: Mmc::Stop, confirmed: false }
}
