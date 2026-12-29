//! A transfer selection determines the audio, the input routes and the
//! exact tracks in the record question. Selecting it never writes to the VS.
use crate::{theme, widgets};
use egui::{Button, ComboBox, Modal, RichText, Ui};
use isobront_engine::{Command, PrintPlan, PrintSetup, State, Value};
use isobront_link::{Desk, RouteFiles};
use isobront_proto::{AudioRead, Param, Setup, Strip, SyncGen, VTrack};
use isobront_tracker::{LANES, Result};
use std::time::Duration;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Layout {
    Mono,
    Stereo,
    #[default]
    Individual,
}

#[derive(Default)]
pub(super) struct Transfer {
    layout: Layout,
    pub(super) pair: u8,
    mono: u8,
    stereo: u8,
    bank: u8,
    asking: Option<(PrintSetup, f64)>,
    clock: Option<(u64, u8)>,
    inspected: Option<Selection>,
}

/// Invalidate the display's selection after a reconnect, recording or edit.
/// The counts themselves live only in the recorder's audio readback.
#[derive(PartialEq, Eq)]
struct Selection {
    epoch: u64,
    recordings: u64,
    moved: u64,
    takes: [Option<VTrack>; 2],
}

pub(crate) fn selected(state: &State, plan: PrintPlan, mask: u16) -> [Option<VTrack>; 2] {
    let mut takes = [None; 2];
    for (side, track) in plan.tracks().enumerate() {
        if mask & (1 << track) != 0
            && let Value::Reported(take) = state.strip(Strip::Track(track))[Param::Take]
        {
            takes[side] = VTrack::new(track, take);
        }
    }
    takes
}

pub(crate) fn inspect(takes: [Option<VTrack>; 2], cmd: &mut Vec<Command>) {
    for take in takes.into_iter().flatten() {
        cmd.push(Command::Audio(AudioRead::Events { take }));
    }
}

/// A missing reply must never look like an empty take. Even a zero count
/// refers only to the last reading, not permission to replace a V-Track.
pub(crate) fn destination(ui: &mut Ui, state: &State, take: Option<VTrack>, text: String) {
    let count = take.and_then(|take| state.audio.events.get(&take).copied());
    let (pieces, colour) = match count {
        None => ("unread".into(), theme::DIM),
        Some(0) => ("0 pieces".into(), theme::TEXT),
        Some(1) => ("1 piece".into(), theme::MUTE),
        Some(n) => (format!("{n} pieces"), theme::MUTE),
    };
    ui.label(RichText::new(format!("{text}  {pieces}")).monospace().color(colour)).on_hover_text(
        "Audio pieces last reported by the VS. Use Read VS to refresh. Choose unused takes in V-Tracks (3).",
    );
}

pub(crate) fn sources(plan: PrintPlan) -> [&'static str; 2] {
    match plan {
        PrintPlan::Mono { .. } => ["Mono mix", ""],
        PrintPlan::Stereo { .. } => ["Mix L", "Mix R"],
        PrintPlan::Individual { pair, .. } => {
            let i = usize::from(pair) * 2;
            [LANES[i], LANES[i + 1]]
        }
    }
}

pub(crate) fn heading(plan: PrintPlan, destinations: u16) -> String {
    match plan {
        PrintPlan::Mono { track } => format!("Mono mix to T{}", track + 1),
        PrintPlan::Stereo { pair } => format!("Stereo mix to {}", pair_name(pair)),
        PrintPlan::Individual { pair, bank } => {
            let tracks = if destinations.is_power_of_two() {
                format!("T{}", destinations.trailing_zeros() + 1)
            } else {
                pair_name(bank * 4 + pair)
            };
            format!("Individual   pair {} of 4   to {tracks}", pair + 1)
        }
    }
}

fn pair_name(pair: u8) -> String {
    format!("T{} + T{}", 2 * pair + 1, 2 * pair + 2)
}

fn select(ui: &mut Ui, choice: &mut u8, count: u8, name: impl Fn(u8) -> String) {
    let selection = ComboBox::from_id_salt("tracker-destination")
        .width(118.0)
        .selected_text(name(*choice))
        .show_ui(ui, |ui| {
            for n in 0..count {
                ui.selectable_value(choice, n, name(n));
            }
        });
    ui.ctx().accesskit_node_builder(selection.response.id, |node| node.set_label("VS destination"));
}

impl Transfer {
    pub(super) fn plan(&self) -> PrintPlan {
        match self.layout {
            Layout::Mono => PrintPlan::Mono { track: self.mono },
            Layout::Stereo => PrintPlan::Stereo { pair: self.stereo },
            Layout::Individual => PrintPlan::Individual { pair: self.pair, bank: self.bank },
        }
    }

    pub(super) fn next_pair(&self, state: &State) -> Option<u8> {
        (self.pair + 1..4).find(|&pair| {
            PrintPlan::Individual { pair, bank: self.bank }.destinations(&state.session.song) != 0
        })
    }

    pub(super) fn pairs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for p in 0..4 {
                ui.selectable_value(&mut self.pair, p, format!("{} + {}", p * 2 + 1, p * 2 + 2));
            }
        });
    }

    pub(super) fn choose(
        &mut self,
        ui: &mut Ui,
        state: &State,
        digital: Option<bool>,
        enabled: bool,
        cmd: &mut Vec<Command>,
    ) {
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.layout, Layout::Mono, "Mono mix");
                ui.selectable_value(&mut self.layout, Layout::Stereo, "Stereo mix");
                ui.selectable_value(&mut self.layout, Layout::Individual, "Individual");
            });
            ui.horizontal(|ui| {
                ui.label("Destination");
                match self.layout {
                    Layout::Mono => select(ui, &mut self.mono, 16, |n| format!("T{}", n + 1)),
                    Layout::Stereo => select(ui, &mut self.stereo, 8, pair_name),
                    Layout::Individual => {
                        select(ui, &mut self.bank, 2, |n| format!("T{} to T{}", n * 8 + 1, n * 8 + 8))
                    }
                }
            });
            if self.layout == Layout::Individual {
                self.pairs(ui);
            }
        });
        let plan = self.plan();
        let destinations = plan.destinations(&state.session.song);
        let takes = selected(state, plan, destinations);
        if state.link != isobront_engine::Link::Online
            || !state.at_rest()
            || state.reading
            || state.print.is_some()
            || cmd.contains(&Command::ReadMixer)
        {
            self.inspected = None;
        } else {
            let selection = Selection {
                epoch: state.epoch,
                recordings: state.audio.recordings,
                moved: state.audio.moved,
                takes,
            };
            if self.inspected.as_ref() != Some(&selection) {
                inspect(takes, cmd);
                self.inspected = Some(selection);
            }
        }
        for (((track, input), label), take) in
            plan.feeds(digital.unwrap_or(false)).zip(sources(plan)).zip(takes)
        {
            if destinations & (1 << track) == 0 {
                ui.colored_label(theme::DIM, format!("{label}   No notes. Skip T{}.", track + 1));
                continue;
            }
            let Strip::Input(index) = input else { unreachable!() };
            let source = if digital.is_some() { format!("IN {:02}", index + 1) } else { "     ".into() };
            let number = take.map_or_else(|| "V--".into(), |t| format!("V{:02}", t.take() + 1));
            destination(ui, state, take, format!("{label:<8}  {source}  >  T{:02} {number}", track + 1));
        }
        if self.layout == Layout::Mono {
            ui.colored_label(theme::DIM, "L + R averaged on left. Right is silent.");
        }
    }

    pub(super) fn clock_control(&mut self, ui: &mut Ui, state: &State, cmd: &mut Vec<Command>) {
        let setting = state.setup(Setup::Sync);
        let stopped = state.at_rest() && state.session.playback == isobront_engine::Playback::Stopped;
        if let Value::Reported(value) = setting
            && value != SyncGen::Clock as u8
            && ui.add_enabled(stopped, Button::new("Set MIDI clock…")).clicked()
        {
            self.clock = Some((state.epoch, value));
        }
        let Some((epoch, previous)) = self.clock else { return };
        let current = stopped && state.epoch == epoch && setting == Value::Reported(previous);
        let detail = if current {
            format!(
                "Change the VS sync generator from {} to MIDI clock. Tracker needs MIDI Start from the VS for a synchronized pass. This does not start transport.",
                Setup::Sync.text(previous)
            )
        } else {
            "The recorder or its sync setting changed. Cancel and check Read VS.".into()
        };
        if let Some(yes) = widgets::question(
            ui,
            "tracker-clock",
            "Send MIDI clock from the VS-1680?",
            &detail,
            "Change sync",
            current,
        ) {
            self.clock = None;
            if yes && current {
                cmd.push(Command::Sync { generator: SyncGen::Clock, confirmed: true });
            }
        }
    }

    pub(super) fn setup_button(&mut self, ui: &mut Ui, state: &State, desk: &dyn Desk, digital: bool) {
        let setup = PrintSetup::read(state, self.plan(), digital);
        let allow = desk.clock_origin().is_some() && setup.is_ok_and(|s| !s.ready());
        let button = ui.add_enabled(allow, Button::new("Route & arm…"));
        if let Err(why) = setup {
            button.on_disabled_hover_text(why);
        } else if button.clicked()
            && let Ok(setup) = setup
        {
            self.asking = Some((setup, 0.0));
        }
    }

    pub(super) fn review_setup(
        &mut self,
        ui: &Ui,
        state: &State,
        desk: &dyn Desk,
        digital: bool,
        cmd: &mut Vec<Command>,
    ) -> Option<Result<String>> {
        let (setup, check_at) = self.asking?;
        let now = ui.input(|i| i.time);
        let current = PrintSetup::read(state, self.plan(), digital) == Ok(setup);
        if current && now >= check_at {
            if check_at == 0.0 {
                inspect(selected(state, setup.plan, setup.destinations), cmd);
            }
            cmd.push(Command::ReadTracks);
            self.asking = Some((setup, now + 1.0));
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let mut apply = false;
        let modal = Modal::new(egui::Id::unique("tracker-routing")).show(ui.ctx(), |ui| {
            ui.set_width(400.0);
            ui.label(RichText::new("Prepare the VS-1680").color(theme::LCD).strong().size(18.0));
            ui.label(heading(setup.plan, setup.destinations));
            for (side, ((track, input), label)) in setup.plan.feeds(digital).zip(sources(setup.plan)).enumerate() {
                if setup.destinations & (1 << track) == 0 {
                    continue;
                }
                let Strip::Input(index) = input else { unreachable!() };
                destination(
                    ui,
                    state,
                    VTrack::new(track, setup.takes[side]),
                    format!("{label:<8}  IN {:02} only  >  T{:02} V{:02}", index+1, track+1, setup.takes[side]+1),
                );
                let remove: Vec<_> = setup.changes()
                    .filter(|(bus, _, on)| *bus == track && !on)
                    .map(|(_, s, _)| s.to_string().to_uppercase()).collect();
                if !remove.is_empty() {
                    ui.colored_label(theme::MUTE, format!("Remove {} from bus {}.", remove.join(", "), track+1));
                }
            }
            let release = setup.armed & !setup.destinations;
            if release != 0 {
                let tracks: Vec<_> = (0..16).filter(|i| release & (1 << i) != 0).map(|i| format!("T{}", i+1)).collect();
                ui.colored_label(theme::MUTE, format!("Return {} to Play.", tracks.join(", ")));
            }
            if setup.plan.tracks().start >= 8 {
                ui.colored_label(theme::MUTE, "Confirm the VS song allows tracks 9 to 16. MAS mode uses tracks 1 to 8 only.");
            }
            ui.label("Arm the destinations shown here. Keep the current V-Tracks. Changed routing is backed up in Routing. The recorder stays stopped.");
            let ready = current && state.tracks_checked;
            if !current {
                ui.colored_label(theme::MUTE, "Setup changed. Cancel and review again.");
            } else if !ready {
                ui.label("Checking track status on the VS…");
            }
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    ui.close();
                }
                apply = ui.add_enabled(ready, Button::new("Apply routing and arms")).clicked();
            });
        });
        if apply || modal.should_close() {
            self.asking = None;
        }
        apply.then(|| {
            let backup = if setup.changes().next().is_some() {
                let name = RouteFiles::open()?.save_before_restore(&setup.routes, state.device)?;
                format!(" Previous routing saved as {name}.")
            } else {
                String::new()
            };
            desk.prepare_print(setup).map_err(|e| e.to_string())?;
            Ok(format!("Setup requested. Check the VS before recording.{backup}"))
        })
    }
}
