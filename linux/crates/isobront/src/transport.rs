//! The bar at the top: transport, position, song and connection.

use crate::{
    adjust::keys_are_free,
    theme,
    tracker::{STALLED, transfer},
    widgets,
};
use egui::{
    Align, Align2, Color32, Event, Frame, Key, Layout, Margin, Modal, Pos2, Rect, Response, RichText, Role,
    Sense, Shape, Stroke, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use isobront_engine::{Command, Control, Link, Motion, Pass, Record, State};
use isobront_proto::{Mmc, VTrack};
use std::time::Duration;

const BUTTONS: [(Mmc, &str, Key); 7] = [
    (Mmc::LocateZero, "Return to zero", Key::Z),
    (Mmc::Rewind, "Rewind", Key::W),
    (Mmc::Forward, "Fast forward", Key::F),
    (Mmc::Stop, "Stop", Key::S),
    (Mmc::Play, "Play", Key::P),
    (Mmc::Record, "Record", Key::R),
    (Mmc::PunchOut, "Punch out", Key::O),
];

/// A bar narrower than this shows less.
const NARROW: f32 = 1120.0;
/// How long a yes of this window can wait for the recorder, at the most. The
/// engine lets no yes wait as long as this.
const SAID: f64 = 2.0;
/// The room of "Start recording", whether the button is there or not. So no
/// button comes under the pointer when it appears or goes.
const START: f32 = 150.0;

/// A yes that this window said, until the state shows what became of it.
struct Said {
    /// When, in the time of the window.
    at: f64,
    /// The state showed that the recorder is asked for it.
    seen: bool,
}

#[derive(Default)]
pub struct Transport {
    /// What to do about the question before recording.
    pub(crate) controls: Vec<Control>,
    /// The number of the question that is shown.
    shown: Option<u64>,
    /// While the audio deck is open, never fall through to a plain Record.
    pub(crate) print: Option<Result<isobront_engine::PrintTarget, String>>,
    pub(crate) monitor_only: bool,
    pub(crate) review_tracker: bool,
    /// The pass that got its yes, and the number of the question that it
    /// was the answer to.
    pub(crate) confirmed_print: Option<(isobront_engine::PrintTarget, u64)>,
    asking_for_print: bool,
    reviewed: Option<isobront_engine::PrintTarget>,
    /// The question that got its answer here. The state can still have it
    /// for a moment, and it is not answered a second time.
    answered: Option<u64>,
    /// The yes to the open question that was said here. The engine asks the
    /// recorder once more before it counts.
    said: Option<Said>,
}

impl Transport {
    /// What the Mikro has to know before it asks to record.
    pub(crate) fn pass(&self) -> Pass {
        match &self.print {
            _ if self.monitor_only => {
                Pass::Held("HDMI is for listening. Choose S/PDIF or RCA line to record.".into())
            }
            None => Pass::Free,
            Some(Err(why)) => Pass::Held(why.clone()),
            Some(Ok(target)) => Pass::Cued(transfer::heading(target.plan, target.destinations), *target),
        }
    }

    /// `detail` is whether the panel with the selected strip is open.
    pub fn ui(&mut self, ui: &mut Ui, state: &State, detail: &mut bool) -> Vec<Command> {
        let mut commands = Vec::new();
        let online = state.link == Link::Online;
        let enabled = |action| takes(state, action) && !(self.monitor_only && action == Mmc::Record);
        let mut wanted = None;
        let narrow = ui.max_rect().width() < NARROW;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (action, name, key) in BUTTONS {
                let hint = format!("{name} ({})", key.name());
                ui.add_enabled_ui(enabled(action), |ui| {
                    if button(ui, action, name, lit(action, state)).on_hover_text(hint).clicked() {
                        wanted = Some(action);
                    }
                });
            }
            ui.add_space(12.0);
            display(ui, state, narrow);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                connection(ui, state, narrow);
                ui.add_space(8.0);
                let on = if online { widgets::Lit::from(state.meters_on) } else { widgets::Lit::Unknown };
                let name = "Meters from the recorder";
                if widgets::lamp(ui, vec2(72.0, 30.0), "METERS", name, on, theme::PLAY).clicked() {
                    commands.push(Command::Meters { on: !on.is_on() });
                }
                if crate::detail::fold(ui, *detail).clicked() {
                    *detail = !*detail;
                }
            });
        });
        if state.question.is_none() && keys_are_free(ui.ctx()) {
            let moving = matches!(state.motion, Motion::Playing | Motion::Shuttling) || state.record.is_on();
            wanted = wanted.or_else(|| pressed(ui, moving).filter(|action| enabled(*action)));
        }
        if std::mem::take(&mut self.review_tracker)
            && wanted.is_none()
            && enabled(Mmc::Record)
            && matches!(self.print, Some(Ok(_)))
        {
            wanted = Some(Mmc::Record);
        }
        match wanted {
            Some(Mmc::Record) => self.controls.push(Control::Ask),
            Some(action) => commands.push(Command::Transport { action, confirmed: false }),
            None => {}
        }
        self.ask(ui, state, &mut commands);
        commands
    }

    /// The question before recording, while it is open.
    fn ask(&mut self, ui: &Ui, state: &State, commands: &mut Vec<Command>) {
        let Some(question) = &state.question else {
            // It is over for all. A later one can have its number again.
            self.forget_question();
            return;
        };
        let number = question.number;
        if self.answered == Some(number) {
            return;
        }
        let new = self.shown.replace(number) != Some(number);
        if new {
            (self.asking_for_print, self.reviewed) = (self.print.is_some(), None);
            (self.answered, self.said) = (None, None);
        }
        if state.link != Link::Online || self.asking_for_print != self.print.is_some() {
            self.close(number);
            return;
        }
        // A change to the reviewed pair, song or V-Tracks cannot silently
        // retarget a confirmation that is already on screen.
        if let Some(Ok(target)) = self.print
            && *self.reviewed.get_or_insert(target) != target
        {
            self.print = Some(Err("The destination changed. Cancel and review this pass again.".into()));
        }
        if new && let Some(Ok(target)) = self.print {
            transfer::inspect(transfer::selected(state, target.plan, target.destinations), commands);
        }
        let now = ui.input(|i| i.time);
        // The yes of this window is over when the state shows that the
        // recorder is not asked for it any more.
        self.said.take_if(|said| {
            said.seen |= question.checking;
            said.seen && !question.checking || now - said.at >= SAID
        });
        if let Some(said) = &self.said {
            ui.ctx().request_repaint_after(Duration::from_secs_f64((said.at + SAID - now).max(0.0)));
        }
        let checking = question.checking || self.said.is_some();
        let tracks = state.armed();
        let own = self.pass();
        // The yes can also come from the Mikro, which leaves the start to the
        // window that has the pass.
        let elsewhere = question.pass.as_ref().filter(|_| self.print.is_none());
        // Why nobody can say yes now. This window knows its own reason first.
        let held = match &own {
            Pass::Held(why) => Some(why.as_str()),
            Pass::Free | Pass::Cued(..) => question.held.as_deref(),
        };
        let possible = state.tracks_checked
            && tracks != 0
            && held.is_none()
            && elsewhere.is_none()
            && !checking
            && !question.answered;
        let mut said = false;
        let frame = Frame::window(ui.style()).inner_margin(20);
        let modal = Modal::new(egui::Id::unique(("record", number))).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(340.0);
            ui.label(RichText::new(state.question_text()).font(theme::text(18.0)));
            let about = if !state.tracks_checked {
                "Reading from the recorder which tracks are armed."
            } else if question.answered {
                "The Tracker pass starts."
            } else if checking {
                "Asking the recorder once more which tracks are armed."
            } else if tracks == 0 {
                "Arm the tracks you want to record on first."
            } else {
                "This replaces what is there now, from the current position on."
            };
            // Two lines, whether the text has one or two: the buttons stay
            // where they are when the recorder answers.
            let font = egui::TextStyle::Body.resolve(ui.style());
            let lines = ui.painter().layout("\n".into(), font, theme::DIM, f32::INFINITY).size().y;
            let room = vec2(ui.available_width(), lines);
            ui.allocate_ui(room, |ui| {
                ui.set_min_size(room);
                ui.label(RichText::new(about).color(theme::DIM));
            });
            match &own {
                Pass::Cued(_, target) => {
                    ui.add_space(8.0);
                    let plan = target.plan;
                    ui.colored_label(theme::LCD, transfer::heading(plan, target.destinations));
                    for (side, ((track, input), label)) in
                        plan.feeds(target.digital).zip(transfer::sources(plan)).enumerate()
                    {
                        if target.destinations & (1 << track) == 0 {
                            continue;
                        }
                        let isobront_proto::Strip::Input(n) = input else { unreachable!() };
                        transfer::destination(
                            ui,
                            state,
                            VTrack::new(track, target.takes[side]),
                            format!(
                                "{label:<8}  IN {:02}  >  T{} V{}",
                                n + 1,
                                track + 1,
                                target.takes[side] + 1
                            ),
                        );
                    }
                    ui.label(format!(
                        "{}   {} Hz",
                        if target.digital { "S/PDIF" } else { "RCA line" },
                        target.rate
                    ));
                    ui.label(
                        "Check levels and inputs on the VS. A two-second lead follows MIDI Start. \
                              Stop is sent after the tails or on a missing start.",
                    );
                    if plan.tracks().start >= 8 {
                        ui.colored_label(theme::MUTE, "Tracks 9 to 16 require a song outside MAS mode.");
                    }
                    if target.destinations.count_ones() == 2
                        && plan.tracks().any(|t| {
                            state.strip(isobront_proto::Strip::Track(t))[isobront_proto::Param::Link].get()
                                == Some(1)
                        })
                    {
                        ui.colored_label(
                            theme::MUTE,
                            "Linked tracks. Check left and right input panning for separation.",
                        );
                    }
                    if target.digital {
                        ui.colored_label(theme::MUTE, "Confirm Digital In Lock on the recorder first.");
                    }
                }
                Pass::Held(_) => {}
                Pass::Free => {
                    if let Some(pass) = elsewhere {
                        ui.add_space(8.0);
                        ui.colored_label(theme::LCD, pass);
                        if held.is_none() {
                            ui.colored_label(theme::MUTE, "Start it in the window that has the Tracker.");
                        }
                    }
                }
            }
            if let Some(why) = held {
                ui.colored_label(theme::MUTE, why);
            }
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Each button is a widget of its own, whatever is drawn beside
                // it: a press that began on one is never a click on the other.
                // For other tracks or another pass the yes is another button,
                // and a press that began before that is no click on it.
                let yes = ("record yes", number, tracks, format!("{:?}", self.print));
                // As high as a button is, so the row is the same with and without it.
                let high =
                    ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y;
                let slot = vec2(START, high.max(ui.spacing().interact_size.y));
                ui.scope_builder(UiBuilder::new().scope_id(egui::Id::unique(yes)), |ui| {
                    if possible {
                        let text = RichText::new("Start recording").color(theme::ON_LIT);
                        said = ui.add_sized(slot, egui::Button::new(text).fill(theme::RECORD)).clicked();
                    } else {
                        ui.allocate_space(slot);
                    }
                });
                let name = if state.tracks_checked && tracks == 0 { "Close" } else { "Cancel" };
                ui.scope_builder(UiBuilder::new().scope_id(egui::Id::unique(("record no", number))), |ui| {
                    if ui.button(name).clicked() {
                        ui.close();
                    }
                });
            });
        });
        if modal.should_close() {
            // A no in the frame in which the yes came wins.
            return self.close(number);
        }
        if let (true, Pass::Cued(_, target)) = (question.answered && state.tracks_checked, &own) {
            // The recorder said once more that the tracks are those of the
            // pass. Only this window can start it.
            self.confirmed_print = Some((*target, number));
            self.close(number);
        } else if said {
            // The engine asks the recorder once more which tracks are armed
            // before the yes counts. The question stays open until then.
            self.controls.push(Control::Start { question: number, tracks });
            self.said = Some(Said { at: now, seen: false });
        }
    }

    /// The question with this number is over: here at once, and everywhere
    /// when the engine has heard of it.
    fn close(&mut self, number: u64) {
        self.controls.push(Control::Close { question: number });
        self.answered = Some(number);
    }

    /// The engine did not take the yes of this window. It can be said again.
    pub(crate) fn refused(&mut self) {
        self.said = None;
    }

    /// What is remembered by the number of a question is about a question
    /// that is over, or about the desk before this one.
    pub(crate) fn forget_question(&mut self) {
        (self.shown, self.answered, self.said) = (None, None, None);
    }
}

fn takes(state: &State, action: Mmc) -> bool {
    state.link == Link::Online || action == Mmc::Stop && state.takes_stop()
}

/// The transport key that went down. Holding it does not repeat it.
fn pressed(ui: &Ui, moving: bool) -> Option<Mmc> {
    ui.input(|i| {
        i.events.iter().find_map(|event| match event {
            Event::Key { key: Key::Space, pressed: true, repeat: false, modifiers, .. }
                if modifiers.is_none() =>
            {
                Some(if moving { Mmc::Stop } else { Mmc::Play })
            }
            Event::Key { key, pressed: true, repeat: false, modifiers, .. } if modifiers.is_none() => {
                BUTTONS.iter().find(|(.., k)| k == key).map(|(action, ..)| *action)
            }
            _ => None,
        })
    })
}

pub(crate) enum LocalAction {
    Play,
    Stop,
}

/// A Stop can reach the recorder, and nobody knows that it stands still: it
/// did not show that, or its settings are read now, and nobody asks where it
/// is while those reads wait. So it may run.
pub(crate) fn may_run(state: &State) -> bool {
    state.takes_stop() && (!state.at_rest() || state.reading)
}

/// Offline controls intentionally produce no recorder commands. Both the
/// upper transport and the tracker grid use the same sampler and playhead.
/// The window with the recorder has them on the page of the Tracker, and
/// says there with `recorder` how the recorder is connected. Stop can be
/// pressed there with nothing playing while the recorder may run: the caller
/// sends it to the recorder too.
pub(crate) fn local_controls(
    ui: &mut Ui,
    preview: Option<&isobront_tracker::Progress>,
    output: &str,
    hint: Option<&str>,
    recorder: Option<&State>,
) -> Option<LocalAction> {
    let playing = preview.is_some();
    let unsure = recorder.is_some_and(may_run);
    let mut wanted = None;
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.allocate_ui(vec2(152.0, 48.0), |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("TRACKER").font(theme::text(18.0)).color(theme::LCD));
                ui.colored_label(theme::DIM, "Local playback");
            });
        });
        let stop =
            if unsure { "Stop local audio, and the recorder if it runs (S)" } else { "Stop local audio (S)" };
        for (action, label, hint, active, color) in [
            (Mmc::Stop, "Stop", stop, !playing && !unsure, theme::DIM),
            (Mmc::Play, "Play", "Play the full mix (P)", playing, theme::PLAY),
        ] {
            ui.add_enabled_ui(!active, |ui| {
                if button(ui, action, label, active.then_some(color)).on_hover_text(hint).clicked() {
                    wanted = Some(action);
                }
            });
        }
        ui.add_space(12.0);
        let tenths = preview.map_or(0, |p| p.elapsed * 10 / u64::from(p.rate));
        let clock = format!("{:02}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10);
        Frame::new().fill(theme::GLASS).corner_radius(4).inner_margin(Margin::symmetric(16, 8)).show(
            ui,
            |ui| {
                ui.set_height(44.0);
                ui.set_width((ui.available_width() - 228.0).clamp(330.0, 450.0));
                ui.label(RichText::new(clock).font(theme::digits(32.0)).color(theme::LCD));
                ui.add_space(18.0);
                ui.vertical(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(output).font(theme::text(16.0)).color(theme::LCD))
                            .truncate(),
                    );
                    if preview.is_some_and(|p| p.stage == isobront_tracker::Stage::Opening) {
                        ui.colored_label(theme::LCD, "Opening…");
                    } else if preview.is_some_and(isobront_tracker::Progress::stalled) {
                        ui.colored_label(theme::MUTE, STALLED);
                    } else if preview.is_some_and(|p| p.underruns > 0) {
                        ui.colored_label(theme::MUTE, "Playing after an HDMI audio gap");
                    } else if playing {
                        ui.colored_label(theme::PLAY, "Playing");
                    } else if let Some(hint) = hint {
                        ui.add(egui::Label::new(RichText::new(hint).color(theme::MUTE)).truncate())
                            .on_hover_text(hint);
                    } else {
                        ui.colored_label(theme::DIM, "Stopped");
                    }
                });
            },
        );
        let narrow = ui.max_rect().width() < NARROW;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match recorder {
            Some(state) => connection(ui, state, narrow),
            None => _ = ui.colored_label(theme::DIM, "Space    Play / Stop"),
        });
    });
    if wanted.is_none() && keys_are_free(ui.ctx()) {
        wanted = pressed(ui, playing);
        if wanted.is_some() {
            // Arrange also handles Space when the user changes pages mid-preview.
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Space));
        }
    }
    match wanted {
        Some(Mmc::Play) if !playing => Some(LocalAction::Play),
        Some(Mmc::Stop) if playing || unsure => Some(LocalAction::Stop),
        _ => None,
    }
}

/// The light of a button, weaker until the recorder shows what it stands for.
fn lit(action: Mmc, state: &State) -> Option<Color32> {
    let shown = |colour: Color32, sure| if sure { colour } else { colour.gamma_multiply(0.55) };
    match (action, state.motion) {
        (Mmc::Record, _) if state.record.is_on() => {
            Some(shown(theme::RECORD, state.record == Record::Pressed))
        }
        (Mmc::Play, Motion::Playing) => Some(shown(theme::PLAY, state.motion_reported)),
        (Mmc::Stop, Motion::Stopped) => Some(shown(theme::DIM, state.motion_reported)),
        _ => None,
    }
}

fn button(ui: &mut Ui, action: Mmc, name: &str, lit: Option<Color32>) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), lit.is_some(), name));
    let fill = if response.hovered() { theme::BUTTON_HOVER } else { theme::BUTTON };
    let painter = ui.painter();
    painter.rect_filled(rect, theme::ROUND, fill);
    if response.has_focus() {
        let ring = Stroke::new(1.5, theme::LCD);
        painter.rect_stroke(rect, theme::ROUND, ring, egui::StrokeKind::Inside);
    }
    let ink = lit.unwrap_or(match action {
        Mmc::Record => theme::RECORD.gamma_multiply(0.75),
        _ => theme::TEXT,
    });
    icon(painter, rect.center(), action, ink);
    if let Some(colour) = lit {
        let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 3.0), rect.max);
        painter.rect_filled(bar, theme::ROUND, colour);
    }
    response
}

fn icon(painter: &egui::Painter, centre: Pos2, action: Mmc, ink: Color32) {
    let at = |x: f32, y: f32| centre + Vec2::new(x, y);
    let triangle = |x: f32, way: f32| {
        Shape::convex_polygon(vec![at(x, -7.0), at(x + 10.0 * way, 0.0), at(x, 7.0)], ink, Stroke::NONE)
    };
    let bar = |x: f32| Shape::rect_filled(Rect::from_center_size(at(x, 0.0), vec2(2.5, 14.0)), 0.0, ink);
    match action {
        Mmc::Play => {
            painter.add(Shape::convex_polygon(
                vec![at(-6.0, -9.0), at(9.0, 0.0), at(-6.0, 9.0)],
                ink,
                Stroke::NONE,
            ));
        }
        Mmc::Rewind => painter.extend([triangle(0.0, -1.0), triangle(10.0, -1.0)]),
        Mmc::Forward => painter.extend([triangle(0.0, 1.0), triangle(-10.0, 1.0)]),
        Mmc::LocateZero => painter.extend([triangle(6.0, -1.0), bar(-6.0)]),
        Mmc::Stop => {
            painter.rect_filled(Rect::from_center_size(centre, Vec2::splat(14.0)), 1.0, ink);
        }
        Mmc::Record => {
            painter.circle_filled(centre, 8.0, ink);
        }
        Mmc::PunchOut => {
            painter.circle_stroke(at(-4.0, 0.0), 6.0, Stroke::new(2.0, ink));
            painter.add(bar(8.0));
        }
        Mmc::Recall(_) | Mmc::Store(_) => {}
    }
}

/// What the time says while the computer counts it.
pub const COUNTED: &str = "Position counted by this computer: the recorder gives none while it plays";

fn display(ui: &mut Ui, state: &State, narrow: bool) {
    let (width, size) = if narrow { (166.0, 25.0) } else { (212.0, 32.0) };
    let known = state.link == Link::Online;
    Frame::new().fill(theme::GLASS).corner_radius(4).inner_margin(Margin::symmetric(16, 8)).show(ui, |ui| {
        ui.set_height(44.0);
        ui.spacing_mut().item_spacing = vec2(24.0, 2.0);
        let text = if known { state.time_text() } else { "--:--:--".into() };
        ui.allocate_ui(vec2(width, 44.0), |ui| {
            ui.set_width(width);
            // The recorder gives no position while it plays.
            let counted = known && state.position_counted && state.timecode.is_none();
            let (colour, what) = match counted {
                true => (theme::LCD_DIM, COUNTED),
                false => (theme::LCD, "Position of the recorder"),
            };
            let label = egui::Label::new(RichText::new(text).font(theme::digits(size)).color(colour));
            let shown = ui.add(label.selectable(false)).on_hover_text(what);
            shown.widget_info(|| WidgetInfo::labeled(Role::Label, true, what));
        });
        ui.vertical(|ui| {
            // Leave room for the buttons and the connection on the right.
            let right = if narrow { 260.0 } else { 340.0 };
            ui.set_width((ui.available_width() - right).clamp(60.0, 170.0));
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            let song = state.song.as_deref().filter(|_| known).unwrap_or("--");
            ui.label(RichText::new(song).font(theme::text(16.0)).color(theme::LCD));
            let motion = if known { state.motion_text() } else { "" };
            ui.label(RichText::new(motion).font(theme::text(12.0)).color(theme::LCD_DIM));
        });
    });
}

fn connection(ui: &mut Ui, state: &State, narrow: bool) {
    let (colour, text) = match state.link {
        Link::Online => (theme::PLAY, format!("VS-1680, Device ID {}", state.device + 1)),
        Link::Connecting => (theme::MUTE, "Looking for the VS-1680".into()),
        Link::Silent => (theme::RECORD, "Not answering".into()),
        Link::Lost => (theme::RECORD, "Not connected".into()),
    };
    let shown =
        if narrow && state.link == Link::Online { format!("ID {}", state.device + 1) } else { text.clone() };
    let galley = ui.painter().layout_no_wrap(shown.clone(), theme::text(12.0), theme::DIM);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, 30.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &text));
    ui.painter().circle_filled(rect.left_center() + vec2(4.0, 0.0), 4.0, colour);
    ui.painter().text(
        rect.left_center() + vec2(14.0, 0.0),
        Align2::LEFT_CENTER,
        shown,
        theme::text(12.0),
        theme::DIM,
    );
    response.on_hover_text(text);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, PointerButton};
    use egui_kittest::{Harness, kittest::Queryable};
    use isobront_engine::{PrintPlan, PrintTarget, Question, Value};
    use isobront_proto::Param;

    const NUMBER: u64 = 7;
    const HDMI: &str = "HDMI is for listening. Choose S/PDIF or RCA line to record.";

    type Window = Harness<'static, (Transport, State)>;

    /// The bar of the window that has the Tracker's audio, with a pass to
    /// tracks 1 and 2 cued and the question about it open.
    fn owner() -> (Window, PrintTarget) {
        let plan = PrintPlan::Individual { pair: 0, bank: 0 };
        let target = PrintTarget {
            plan,
            destinations: 0b11,
            digital: false,
            rate: 44_100,
            takes: [0, 0],
            epoch: 0,
            revision: 0,
        };
        let mut state = State { link: Link::Online, motion: Motion::Stopped, ..State::default() };
        (state.motion_reported, state.tracks_checked) = (true, true);
        for track in 0..2 {
            state.strips[track][Param::Status] = Value::Reported(2);
        }
        state.question = Some(Question {
            number: NUMBER,
            pass: Some(transfer::heading(plan, target.destinations)),
            held: None,
            checking: false,
            answered: false,
        });
        let transport = Transport { print: Some(Ok(target)), ..Transport::default() };
        let mut window = Harness::builder()
            .with_size(vec2(1600.0, 900.0))
            .with_step_dt(1.0 / 60.0)
            .with_context_setup(theme::install)
            .build_ui_state(
                |ui, (transport, state): &mut (Transport, State)| {
                    transport.ui(ui, state, &mut false);
                },
                (transport, state),
            );
        window.run();
        (window, target)
    }

    fn question(window: &mut Window) -> &mut Question {
        window.state_mut().1.question.as_mut().expect("it is open")
    }

    /// The button of a mouse that is at `pos` already, and one frame with it.
    /// A frame is drawn for every event, so there is only this one.
    fn mouse(window: &mut Window, pos: Pos2, pressed: bool) {
        window.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        window.step();
    }

    const YES: Control = Control::Start { question: NUMBER, tracks: 0b11 };
    const CLOSE: Control = Control::Close { question: NUMBER };

    /// The window with the pass records nothing for its own click either.
    /// It starts the pass when the engine says that the recorder was asked
    /// once more, whoever said the yes.
    #[test]
    fn the_pass_starts_when_the_engine_has_the_answer() {
        let (mut w, target) = owner();
        assert!(w.query_by_label("Record on tracks 1 and 2?").is_some());
        w.get_by_label("Start recording").click();
        w.run();
        assert_eq!(w.state().0.controls, [YES]);
        assert_eq!(w.state().0.confirmed_print, None, "not before the recorder was asked once more");
        question(&mut w).checking = true;
        w.run();
        assert!(w.query_by_label("Start recording").is_none());
        assert_eq!((&w.state().0.controls[..], w.state().0.confirmed_print), (&[YES][..], None));
        (question(&mut w).checking, question(&mut w).answered) = (false, true);
        w.run();
        assert_eq!(w.state().0.confirmed_print, Some((target, NUMBER)));
        assert_eq!(w.state().0.controls, [YES, CLOSE], "the question is over for this window");

        // The yes came from the Mikro.
        let (mut w, target) = owner();
        question(&mut w).answered = true;
        w.run();
        assert_eq!(w.state().0.confirmed_print, Some((target, NUMBER)));
        assert_eq!(w.state().0.controls, [CLOSE]);
    }

    /// A no in the frame in which the answer is seen first wins over it.
    #[test]
    fn a_no_in_the_frame_of_the_answer_starts_nothing() {
        let (mut w, _) = owner();
        question(&mut w).answered = true;
        w.key_press(Key::Escape);
        w.run();
        assert_eq!(w.state().0.confirmed_print, None, "nothing is started");
        assert_eq!(w.state().0.controls, [CLOSE], "and the question is closed for all");

        // The button went down before the answer came, and comes up in the
        // frame that shows the answer first.
        let (mut w, _) = owner();
        let cancel = w.get_by_label("Cancel").rect().center();
        w.event(Event::PointerMoved(cancel));
        w.step();
        mouse(&mut w, cancel, true);
        assert!(w.state().0.controls.is_empty());
        question(&mut w).answered = true;
        mouse(&mut w, cancel, false);
        assert_eq!(w.state().0.confirmed_print, None);
        assert_eq!(w.state().0.controls, [CLOSE]);
        w.run();
        assert_eq!((w.state().0.confirmed_print, &w.state().0.controls[..]), (None, &[CLOSE][..]));

        // A button that is only held starts nothing and stops nothing.
        let (mut w, target) = owner();
        w.event(Event::PointerMoved(cancel));
        w.step();
        mouse(&mut w, cancel, true);
        question(&mut w).answered = true;
        w.step();
        assert_eq!(w.state().0.confirmed_print, Some((target, NUMBER)));
    }

    /// With the Tracker on HDMI nothing can be recorded. The window says so
    /// before the engine has heard of it, and starts nothing.
    #[test]
    fn a_window_that_only_listens_offers_no_yes() {
        let (mut w, _) = owner();
        assert!(w.query_by_label("Start recording").is_some());
        w.state_mut().0.monitor_only = true;
        w.run();
        assert!(w.query_by_label(HDMI).is_some() && w.query_by_label("Start recording").is_none());
        question(&mut w).answered = true;
        w.run();
        assert_eq!(w.state().0.confirmed_print, None);
        assert!(w.state().0.controls.is_empty());
    }

    /// A question that is over for all is forgotten here too. A later one can
    /// have its number again, when the program behind the window began anew.
    #[test]
    fn a_later_question_with_the_number_of_an_old_one_is_shown() {
        let (mut w, _) = owner();
        let open = w.state().1.question.clone();
        w.key_press(Key::Escape);
        w.run();
        assert_eq!(w.state().0.controls, [CLOSE]);
        assert!(w.query_by_label("Record on tracks 1 and 2?").is_none(), "it is over here at once");
        w.state_mut().1.question = None;
        w.run();
        w.state_mut().1.question = open;
        w.run();
        assert!(w.query_by_label("Record on tracks 1 and 2?").is_some());
        assert!(w.query_by_label("Start recording").is_some());
    }

    /// In the frame in which the pass starts, nobody is offered a yes to it.
    #[test]
    fn a_pass_that_starts_offers_no_yes() {
        let (mut w, target) = owner();
        question(&mut w).answered = true;
        w.step();
        assert!(w.query_by_label("The Tracker pass starts.").is_some());
        assert!(w.query_by_label("Start recording").is_none());
        assert_eq!(w.state().0.confirmed_print, Some((target, NUMBER)));
    }
}
