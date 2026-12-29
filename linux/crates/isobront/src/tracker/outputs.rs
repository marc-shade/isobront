//! Output selections belong to the window. Changing one never changes the
//! desktop's default sink, the other PCMs or the recorder's sample rate.
//! What the user chose is kept for the next start of the program.
use crate::theme;
use egui::{ComboBox, RichText, TextEdit, Ui};
use isobront_link::{
    NOT_KEPT, OutputChoice, OutputDisplay, OutputKeeper, OutputPart, OutputRoute as Route, TrackChoice,
};
use isobront_tracker::{Bus, Device, HdmiOutput, Playback, RATES, Render, Result, devices, hdmi_outputs};
use std::{
    thread::{self, JoinHandle},
    time::Duration,
};

/// The window looks for an output that is gone every so many seconds.
const LOOK: f64 = 5.0;

/// An open output is the chosen one as long as this is the same.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Choice {
    route: Route,
    pcm: String,
    rate: u32,
}

impl Choice {
    pub(super) fn hdmi(&self) -> bool {
        self.route == Route::Hdmi
    }
}

pub(super) struct Outputs {
    /// What the user chose. All else the window found by itself, and that is
    /// not kept.
    chosen: OutputChoice,
    keeper: Option<OutputKeeper>,
    /// Someone types the name of a PCM. Half of it can be another one.
    pub(super) typing: bool,
    /// The name was changed since somebody is in its field.
    typed: bool,
    route: Route,
    optical: String,
    line: String,
    names: Vec<String>,
    /// The window looks for the names again, as one of them is gone.
    list: Option<JoinHandle<Result<Vec<String>>>>,
    rate: u32,
    hdmi_rate: u32,
    screens: Vec<HdmiOutput>,
    display: Option<HdmiOutput>,
    scan: Option<JoinHandle<Result<Vec<HdmiOutput>>>>,
    /// Nobody waits for that scan: the window only looks for the display that
    /// is gone.
    quiet: bool,
    /// The user chose HDMI, so what that scan finds belongs to his choice.
    clicked: bool,
    problem: Option<String>,
    /// The display that the user chose is not there.
    gone: Option<String>,
    /// The output failed or stalls. So it can be gone since the last look.
    doubt: bool,
    /// When the window looks again.
    again: f64,
}

impl Default for Outputs {
    fn default() -> Self {
        Self {
            chosen: OutputChoice::default(),
            keeper: None,
            typing: false,
            typed: false,
            route: Route::Optical,
            optical: String::new(),
            line: "default".into(),
            names: Vec::new(),
            list: None,
            rate: RATES[0],
            hdmi_rate: 48000,
            screens: Vec::new(),
            display: None,
            scan: None,
            quiet: false,
            clicked: false,
            problem: None,
            gone: None,
            doubt: false,
            again: 0.0,
        }
    }
}

impl Outputs {
    pub(super) fn init(&mut self, offline: bool) -> Result<()> {
        self.scan_pcms()?;
        // When there is no optical PCM, let a connected window monitor
        // the same named display as the offline editor. Never cue HDMI.
        if self.chosen.route.is_none()
            && (offline || (self.optical.is_empty() && self.names.iter().any(|s| s == "pipewire")))
        {
            self.route = Route::Hdmi;
        }
        if self.hdmi() {
            self.scan_displays(false);
        }
        Ok(())
    }

    /// What the user chose the last time counts more than what the window
    /// finds. What he chooses from now on is kept there too.
    pub(super) fn keep_at(&mut self, keeper: OutputKeeper) {
        self.chosen = keeper.chosen().clone();
        self.keeper = Some(keeper);
        let OutputChoice { route, spdif, line, rate, hdmi_rate, .. } = &self.chosen;
        self.route = route.unwrap_or(self.route);
        for (name, kept) in [(&mut self.optical, spdif), (&mut self.line, line)] {
            if let Some(kept) = kept.as_ref().filter(|kept| !kept.trim().is_empty()) {
                name.clone_from(kept);
            }
        }
        for (rate, kept) in [(&mut self.rate, rate), (&mut self.hdmi_rate, hdmi_rate)] {
            if let Some(kept) = kept.filter(|kept| RATES.contains(kept)) {
                *rate = kept;
            }
        }
    }

    /// The user chose the output that is shown now.
    fn choose(&mut self) {
        let name = |name: &str| Some(name.trim().to_owned()).filter(|name| !name.is_empty());
        self.chosen.route = Some(self.route);
        match self.route {
            Route::Optical => self.chosen.spdif = name(&self.optical),
            Route::Line => self.chosen.line = name(&self.line),
            Route::Hdmi => {
                if let Some(HdmiOutput { label, pcm }) = self.display.clone() {
                    self.chosen.display = Some(OutputDisplay { label, pcm });
                }
            }
        }
        self.keep(OutputPart::Route);
    }

    /// The folder of the kit that the user chose. No text: the built-in kit.
    pub(super) fn keep_kit(&mut self, folder: &str) {
        if let Some(keeper) = &mut self.keeper {
            keeper.keep_kit(folder);
        }
    }

    /// The song goes round from now on, or not.
    pub(super) fn keep_looping(&mut self, on: bool) {
        if let Some(keeper) = &mut self.keeper {
            keeper.keep_looping(on);
        }
    }

    /// This track plays on that from now on, in every song.
    pub(super) fn keep_track(&mut self, lane: usize, choice: TrackChoice) {
        if let Some(keeper) = &mut self.keeper {
            keeper.keep_track(lane, choice);
        }
    }

    fn keep(&mut self, part: OutputPart) {
        if let Some(keeper) = &mut self.keeper {
            keeper.keep(self.chosen.clone(), part);
        }
    }

    /// The display that the user chose.
    fn kept_display(&self) -> Option<HdmiOutput> {
        self.chosen.display.clone().map(|OutputDisplay { label, pcm }| HdmiOutput { label, pcm })
    }

    /// Something was to sound there, and does not. The window looks whether
    /// the output is still there: at once if it failed, and in its time if it
    /// only stalls.
    pub(super) fn doubt(&mut self, failed: bool) {
        self.doubt = true;
        if failed {
            self.again = 0.0;
        }
    }

    pub(super) fn hdmi(&self) -> bool {
        self.route == Route::Hdmi
    }

    pub(super) fn digital(&self) -> bool {
        self.route == Route::Optical
    }

    pub(super) fn default_line(&self) -> bool {
        self.route == Route::Line && self.line.trim() == "default"
    }

    pub(super) fn rate(&self) -> u32 {
        if self.hdmi() { self.hdmi_rate } else { self.rate }
    }

    pub(super) fn label(&self) -> &str {
        match self.route {
            Route::Optical => "S/PDIF",
            Route::Line => "RCA line",
            Route::Hdmi => self.display.as_ref().map_or("HDMI", |d| d.label.as_str()),
        }
    }

    pub(super) fn prompt(&self) -> Option<&str> {
        match self.route {
            Route::Hdmi if self.scans() => Some("Scanning for HDMI…"),
            Route::Hdmi if self.display.is_none() => {
                Some(self.gone.as_deref().unwrap_or("Select a display under Stereo out"))
            }
            Route::Optical if self.optical.trim().is_empty() => Some("Choose an S/PDIF device"),
            Route::Optical if !Device::is_digital_name(self.optical.trim()) => {
                Some("Choose an IEC958, S/PDIF or hw: output")
            }
            Route::Line if self.line.trim().is_empty() => Some("Choose a line output"),
            _ => None,
        }
    }

    fn scan_pcms(&mut self) -> Result<()> {
        self.names = devices()?;
        let mut digital =
            self.names.iter().filter(|name| !name.starts_with("hw:") && Device::is_digital_name(name));
        if self.optical.is_empty()
            && let Some(first) = digital.next()
            && digital.next().is_none()
        {
            self.optical.clone_from(first);
        }
        Ok(())
    }

    /// Somebody waits for a scan.
    fn scans(&self) -> bool {
        self.scan.is_some() && !self.quiet
    }

    fn scan_displays(&mut self, quiet: bool) {
        if self.scan.is_some() {
            self.quiet &= quiet;
            return;
        }
        self.quiet = quiet;
        match thread::Builder::new().name("hdmi-scan".into()).spawn(hdmi_outputs) {
            Ok(scan) => self.scan = Some(scan),
            Err(error) => self.problem = Some(error.to_string()),
        }
    }

    pub(super) fn refresh(&mut self, ui: &Ui) {
        let Some(scan) = self.scan.as_ref() else { return };
        if !scan.is_finished() {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
            return;
        }
        let result = self.scan.take().unwrap().join().unwrap_or_else(|_| Err("HDMI scan failed.".into()));
        (self.problem, self.gone) = (None, None);
        self.screens.clear();
        match result {
            Ok(screens) => self.screens = screens,
            Err(why) => self.problem = Some(why),
        }
        let clicked = std::mem::take(&mut self.clicked);
        match (self.display.take(), self.kept_display()) {
            (Some(display), _) if self.screens.contains(&display) => self.display = Some(display),
            (_, Some(display)) if self.screens.contains(&display) => self.display = Some(display),
            // No other one takes its place.
            (_, Some(display)) if self.problem.is_none() => {
                self.gone = Some(format!("{} is not connected", display.label));
            }
            (Some(display), None) => {
                self.problem
                    .get_or_insert_with(|| format!("{} disconnected. Choose an output.", display.label));
            }
            (None, None) => {
                if let [only] = self.screens.as_slice()
                    && only.managed()
                {
                    self.display = Some(only.clone());
                    if clicked {
                        self.choose();
                    }
                }
            }
            _ => {}
        }
    }

    /// Looks whether the chosen output is still there when it failed, and from
    /// time to time whether it is there again. That can take a while, and
    /// nobody waits for it.
    pub(super) fn look(&mut self, ui: &Ui) -> Result<()> {
        if let Some(list) = self.list.take_if(|list| list.is_finished()) {
            match list.join().unwrap_or_else(|_| Err("ALSA scan failed.".into())) {
                Ok(names) => self.names = names,
                Err(why) if self.unlisted().is_some() => return Err(why),
                // The last list counts. The window says why the output
                // failed, and that says more than why there is no new list.
                Err(_) => {}
            }
        }
        let hdmi = self.hdmi();
        let gone = if hdmi {
            (self.doubt || self.display.is_none()) && self.chosen.display.is_some()
        } else {
            self.doubt || self.unlisted().is_some()
        };
        if !gone {
            return Ok(());
        }
        let now = ui.input(|i| i.time);
        if now >= self.again {
            self.again = now + LOOK;
            self.doubt = false;
            if hdmi {
                self.scan_displays(true);
            } else if self.list.is_none() {
                let list = thread::Builder::new().name("alsa-list".into()).spawn(devices);
                self.list = Some(list.map_err(|e| e.to_string())?);
            }
        }
        let next = if self.list.is_some() || self.scan.is_some() { 0.04 } else { self.again - now };
        ui.ctx().request_repaint_after(Duration::from_secs_f64(next));
        Ok(())
    }

    /// The name of the chosen PCM, if ALSA does not list it now. There are
    /// some that open all the same, and `default` is always one of them.
    fn unlisted(&self) -> Option<&str> {
        let name = self.pcm();
        let known = self.hdmi() || self.typing || matches!(name, "" | "default");
        (!known && !self.names.iter().any(|listed| listed == name)).then_some(name)
    }

    /// Why the chosen output failed, with its name if it is gone. `again`: it
    /// failed before, and that was looked up then.
    pub(super) fn explain(&mut self, why: String, again: bool) -> String {
        self.doubt(true);
        // Without a new list the last one counts. Why the output failed says
        // more than why there is none.
        if !again
            && !self.hdmi()
            && let Ok(names) = devices()
        {
            self.names = names;
        }
        self.unlisted().map(|name| format!("{name} is not listed now. {why}")).unwrap_or(why)
    }

    /// The PCM of the chosen output. None is there until one was chosen.
    fn pcm(&self) -> &str {
        match self.route {
            Route::Optical => self.optical.trim(),
            Route::Line => self.line.trim(),
            Route::Hdmi => self.display.as_ref().map_or("", |d| d.pcm.as_str()),
        }
    }

    pub(super) fn choice(&self) -> Choice {
        Choice { route: self.route, pcm: self.pcm().into(), rate: self.rate() }
    }

    /// One that was gone can be back since the last look. It is looked for
    /// once more before it opens.
    fn screen(&self) -> Result<HdmiOutput> {
        if self.scans() {
            return Err("Wait for the HDMI scan to finish.".into());
        }
        let display = self.display.clone().or_else(|| self.kept_display());
        display.ok_or_else(|| "Choose an HDMI display under Stereo out.".into())
    }

    fn device(&self) -> Result<Device> {
        let name = self.pcm().to_owned();
        if name.is_empty() {
            return Err("Choose a device under Stereo out first.".into());
        }
        Ok(Device { name, digital: self.digital() })
    }

    pub(super) fn play(&mut self, render: Render, bus: Bus, cue: bool) -> Result<Playback> {
        if self.hdmi() {
            if cue {
                return Err("HDMI is for listening. Choose S/PDIF or RCA line to record.".into());
            }
            let screen = self.screen()?;
            if self.display.is_none() {
                self.scan_displays(true);
            }
            return Playback::preview_hdmi(screen, render, bus);
        }
        let device = self.device()?;
        let pcm = &device.name;
        if cue && (pcm == "hdmi" || pcm.starts_with("hdmi:") || pcm.contains(".hdmi-")) {
            return Err("HDMI is for listening. Choose a recorder input for the pass.".into());
        }
        Playback::start(device, render, bus, cue)
    }

    /// The same output, open for the pads until it is stopped.
    pub(super) fn live(&self, render: Render) -> Result<Playback> {
        if self.hdmi() {
            Playback::live_hdmi(self.screen()?, render, Bus::Mix)
        } else {
            Playback::live(self.device()?, render, Bus::Mix)
        }
    }

    /// `open`: an output is open now, so nobody misses it.
    pub(super) fn ui(&mut self, ui: &mut Ui, open: bool) -> Result<()> {
        let (mut chose, mut rated) = (false, false);
        ui.horizontal(|ui| {
            ui.label(RichText::new("STEREO OUT").color(theme::LCD).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let rate = if self.hdmi() { &mut self.hdmi_rate } else { &mut self.rate };
                let rates = ComboBox::from_id_salt("sampling")
                    .width(92.0)
                    .selected_text(format!("{rate} Hz"))
                    .show_ui(ui, |ui| {
                        for value in RATES {
                            rated |= ui.selectable_value(rate, value, format!("{value} Hz")).clicked();
                        }
                    });
                ui.ctx().accesskit_node_builder(rates.response.id, |node| node.set_label("Sample rate"));
            });
        });
        if rated {
            let rate = Some(self.rate());
            if self.hdmi() {
                self.chosen.hdmi_rate = rate;
                self.keep(OutputPart::HdmiRate);
            } else {
                self.chosen.rate = rate;
                self.keep(OutputPart::Rate);
            }
        }
        ui.horizontal(|ui| {
            chose |= ui.selectable_value(&mut self.route, Route::Optical, "S/PDIF").clicked();
            chose |= ui.selectable_value(&mut self.route, Route::Line, "RCA line").clicked();
            let hdmi = ui.selectable_value(&mut self.route, Route::Hdmi, "HDMI");
            if hdmi.changed() {
                self.scan_displays(false);
            }
            if hdmi.clicked() {
                chose = true;
                self.clicked = self.scan.is_some();
            }
        });
        if let Some(why) = self.keeper.as_ref().and_then(OutputKeeper::trouble) {
            ui.colored_label(theme::MUTE, format!("{NOT_KEPT}: {why}"));
        }
        if self.hdmi() {
            if self.displays(ui) || chose {
                self.choose();
            }
            return self.look(ui);
        }
        ui.horizontal(|ui| {
            if ui.button("Scan").on_hover_text("Refresh ALSA playback devices").clicked() {
                self.scan_pcms()?;
            }
            let digital = self.digital();
            let pcm = if digital { &mut self.optical } else { &mut self.line };
            let outputs = ComboBox::from_id_salt("outputs")
                .width((ui.available_width() - 4.0).max(96.0))
                .truncate()
                .selected_text(if pcm.is_empty() { "Select ALSA output" } else { pcm.as_str() })
                .show_ui(ui, |ui| {
                    for name in &self.names {
                        if name != "hdmi"
                            && !name.starts_with("hdmi:")
                            && (!digital || Device::is_digital_name(name))
                        {
                            chose |= ui.selectable_value(pcm, name.clone(), name).clicked();
                        }
                    }
                });
            ui.ctx().accesskit_node_builder(outputs.response.id, |node| node.set_label("ALSA output"));
            Ok::<_, String>(())
        })
        .inner?;
        let digital = self.digital();
        let pcm = if digital { &mut self.optical } else { &mut self.line };
        let field = ui.add(TextEdit::singleline(pcm).desired_width(f32::INFINITY).hint_text(if digital {
            "iec958:CARD=...,DEV=..."
        } else {
            "ALSA line output"
        }));
        ui.ctx().accesskit_node_builder(field.id, |node| node.set_label("PCM name"));
        self.typing = field.has_focus();
        self.typed |= field.changed();
        // Only a whole name is a choice.
        chose |= field.lost_focus() && std::mem::take(&mut self.typed);
        if pcm.trim().is_empty() {
            ui.colored_label(theme::MUTE, "Choose an output before playing.");
        }
        if chose {
            self.choose();
        }
        let looked = self.look(ui);
        if !open && let Some(name) = self.unlisted() {
            let line = format!("ALSA does not list {name} now. It is used as soon as it opens.");
            ui.colored_label(theme::MUTE, line);
        }
        looked
    }

    /// True if the user chose one.
    fn displays(&mut self, ui: &mut Ui) -> bool {
        let mut chose = false;
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.scans(), egui::Button::new("Scan")).clicked() {
                self.scan_displays(false);
            }
            let title = if self.scans() {
                "Scanning…"
            } else if let Some(display) = &self.display {
                &display.label
            } else {
                "Choose HDMI display"
            };
            let title = title.to_owned();
            let choice = ui
                .add_enabled_ui(!self.scans() && !self.screens.is_empty(), |ui| {
                    ComboBox::from_id_salt("hdmi")
                        .width((ui.available_width() - 4.0).max(96.0))
                        .truncate()
                        .selected_text(title)
                        .show_ui(ui, |ui| {
                            for screen in &self.screens {
                                if ui
                                    .selectable_label(self.display.as_ref() == Some(screen), &screen.label)
                                    .on_hover_text(&screen.pcm)
                                    .clicked()
                                {
                                    self.display = Some(screen.clone());
                                    (self.problem, self.gone) = (None, None);
                                    chose = true;
                                }
                            }
                        })
                        .response
                })
                .inner;
            ui.ctx().accesskit_node_builder(choice.id, |node| node.set_label("HDMI output"));
        });
        if let Some(why) = &self.problem {
            ui.colored_label(theme::MUTE, why);
        } else if let Some(gone) = &self.gone {
            ui.colored_label(theme::MUTE, format!("{gone}. It is used as soon as it is back."));
        } else if self.scan.is_none() && self.screens.is_empty() {
            ui.colored_label(theme::MUTE, "No HDMI output. Connect a display and click Scan.");
        } else if self.screens.iter().any(|d| !d.managed()) {
            ui.colored_label(
                theme::MUTE,
                "Direct ALSA bypasses desktop volume. Lower the display volume first.",
            );
        }
        chose
    }
}
