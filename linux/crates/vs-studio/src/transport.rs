//! The bar at the top: transport, position, song and connection.

use crate::{adjust::keys_are_free, theme, tracker::transfer, widgets};
use egui::{
    Align, Align2, Color32, Event, Frame, Key, Layout, Margin, Modal, Pos2, Rect, Response, RichText, Role,
    Sense, Shape, Stroke, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use vs_engine::{Command, Control, Link, Motion, Pass, Record, State};
use vs_proto::{Mmc, VTrack};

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

#[derive(Default)]
pub struct Transport {
    /// What to do about the question before recording.
    pub(crate) controls: Vec<Control>,
    /// The number of the question that is shown.
    shown: Option<u64>,
    /// While the audio deck is open, never fall through to a plain Record.
    pub(crate) print: Option<Result<vs_engine::PrintTarget, String>>,
    pub(crate) monitor_only: bool,
    pub(crate) review_tracker: bool,
    /// The pass that got its yes, and the number of the question that it
    /// was the answer to.
    pub(crate) confirmed_print: Option<(vs_engine::PrintTarget, u64)>,
    asking_for_print: bool,
    reviewed: Option<vs_engine::PrintTarget>,
    /// The question that got its answer here. The state can still have it
    /// for a moment, and it is not answered a second time.
    answered: Option<u64>,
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
            self.shown = None;
            return;
        };
        let number = question.number;
        if self.answered == Some(number) {
            return;
        }
        let new = self.shown.replace(number) != Some(number);
        if new {
            (self.asking_for_print, self.reviewed) = (self.print.is_some(), None);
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
        let tracks = state.armed();
        // The yes can also come from the Mikro, which leaves the start to the
        // window that has the pass.
        let elsewhere = question.pass.as_ref().filter(|_| self.print.is_none());
        let mut yes = question.answered && state.tracks_checked && matches!(self.print, Some(Ok(_)));
        let frame = Frame::window(ui.style()).inner_margin(20);
        let modal = Modal::new(egui::Id::unique(("record", number))).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(340.0);
            ui.label(RichText::new(state.question_text()).font(theme::text(18.0)));
            ui.label(
                RichText::new(if !state.tracks_checked {
                    "Reading from the recorder which tracks are armed."
                } else if tracks == 0 {
                    "Arm the tracks you want to record on first."
                } else {
                    "This replaces what is there now, from the current position on."
                })
                .color(theme::DIM),
            );
            match &self.print {
                Some(Ok(target)) => {
                    ui.add_space(8.0);
                    let plan = target.plan;
                    ui.colored_label(theme::LCD, transfer::heading(plan, target.destinations));
                    for (side, ((track, input), label)) in
                        plan.feeds(target.digital).zip(transfer::sources(plan)).enumerate()
                    {
                        if target.destinations & (1 << track) == 0 {
                            continue;
                        }
                        let vs_proto::Strip::Input(n) = input else { unreachable!() };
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
                            state.strip(vs_proto::Strip::Track(t))[vs_proto::Param::Link].get() == Some(1)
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
                Some(Err(why)) => {
                    ui.colored_label(theme::MUTE, why);
                }
                None => {
                    if let Some(pass) = elsewhere {
                        ui.add_space(8.0);
                        ui.colored_label(theme::LCD, pass);
                        ui.colored_label(theme::MUTE, "Start it in the window that has the Tracker.");
                    }
                }
            }
            ui.add_space(12.0);
            // For other tracks or another pass these are other buttons. A
            // press that began before that is no click on them.
            ui.push_id(format!("{tracks} {:?}", self.print), |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let possible = !matches!(self.print, Some(Err(_))) && elsewhere.is_none();
                    if state.tracks_checked && tracks != 0 && possible {
                        let text = RichText::new("Start recording").color(theme::ON_LIT);
                        yes |= ui.add(egui::Button::new(text).fill(theme::RECORD)).clicked();
                    }
                    let name = if state.tracks_checked && tracks == 0 { "Close" } else { "Cancel" };
                    if ui.button(name).clicked() {
                        ui.close();
                    }
                });
            });
        });
        if yes {
            match &self.print {
                Some(Ok(target)) => self.confirmed_print = Some((*target, number)),
                None => self.controls.push(Control::Start { question: number, tracks }),
                Some(Err(_)) => {}
            }
        }
        if yes || modal.should_close() {
            self.close(number);
        }
    }

    /// The question with this number is over: here at once, and everywhere
    /// when the engine has heard of it. A yes that was refused closes it too.
    fn close(&mut self, number: u64) {
        self.controls.push(Control::Close { question: number });
        self.answered = Some(number);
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

/// Offline controls intentionally produce no recorder commands. Both the
/// upper transport and the tracker grid use the same sampler and playhead.
pub(crate) fn local_controls(
    ui: &mut Ui,
    preview: Option<&vs_tracker::Progress>,
    output: &str,
    hint: Option<&str>,
) -> Option<LocalAction> {
    let playing = preview.is_some();
    let mut wanted = None;
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.allocate_ui(vec2(152.0, 48.0), |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("TRACKER").font(theme::text(18.0)).color(theme::LCD));
                ui.colored_label(theme::DIM, "Local playback");
            });
        });
        for (action, label, hint, active, color) in [
            (Mmc::Stop, "Stop", "Stop local audio (S)", !playing, theme::DIM),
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
                    if preview.is_some_and(|p| p.stage == vs_tracker::Stage::Opening) {
                        ui.colored_label(theme::LCD, "Opening…");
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
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.colored_label(theme::DIM, "Space    Play / Stop");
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
        Some(Mmc::Stop) if playing => Some(LocalAction::Stop),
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
