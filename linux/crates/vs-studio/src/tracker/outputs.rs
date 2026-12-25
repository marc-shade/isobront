//! Output selections belong to the window. Changing one never changes the
//! desktop's default sink, the other PCMs or the recorder's sample rate.
use crate::theme;
use egui::{ComboBox, RichText, TextEdit, Ui};
use std::{
    thread::{self, JoinHandle},
    time::Duration,
};
use vs_tracker::{Bus, Device, HdmiOutput, Playback, RATES, Render, Result, devices, hdmi_outputs};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Optical,
    Line,
    Hdmi,
}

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
    /// Someone types the name of a PCM. Half of it can be another one.
    pub(super) typing: bool,
    route: Route,
    optical: String,
    line: String,
    names: Vec<String>,
    rate: u32,
    hdmi_rate: u32,
    screens: Vec<HdmiOutput>,
    display: Option<HdmiOutput>,
    scan: Option<JoinHandle<Result<Vec<HdmiOutput>>>>,
    problem: Option<String>,
}

impl Default for Outputs {
    fn default() -> Self {
        Self {
            typing: false,
            route: Route::Optical,
            optical: String::new(),
            line: "default".into(),
            names: Vec::new(),
            rate: RATES[0],
            hdmi_rate: 48000,
            screens: Vec::new(),
            display: None,
            scan: None,
            problem: None,
        }
    }
}

impl Outputs {
    pub(super) fn init(&mut self, offline: bool) -> Result<()> {
        self.scan_pcms()?;
        // When there is no optical PCM, let a connected window monitor
        // the same named display as the offline editor. Never cue HDMI.
        if offline || (self.optical.is_empty() && self.names.iter().any(|s| s == "pipewire")) {
            self.route = Route::Hdmi;
            self.scan_displays();
        }
        Ok(())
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
            Route::Hdmi if self.scan.is_some() => Some("Scanning for HDMI…"),
            Route::Hdmi if self.display.is_none() => Some("Select a display under Stereo out"),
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

    fn scan_displays(&mut self) {
        if self.scan.is_some() {
            return;
        }
        self.problem = None;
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
        self.screens.clear();
        match result {
            Ok(screens) => self.screens = screens,
            Err(why) => self.problem = Some(why),
        }
        if let Some(previous) = &self.display {
            if !self.screens.contains(previous) {
                self.problem
                    .get_or_insert_with(|| format!("{} disconnected. Choose an output.", previous.label));
                self.display = None;
            }
        } else if let [only] = self.screens.as_slice()
            && only.managed()
        {
            self.display = Some(only.clone());
        }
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

    fn screen(&self) -> Result<HdmiOutput> {
        if self.scan.is_some() {
            return Err("Wait for the HDMI scan to finish.".into());
        }
        Ok(self.display.clone().ok_or("Choose an HDMI display under Stereo out.")?)
    }

    fn device(&self) -> Result<Device> {
        let name = self.pcm().to_owned();
        if name.is_empty() {
            return Err("Choose a device under Stereo out first.".into());
        }
        Ok(Device { name, digital: self.digital() })
    }

    pub(super) fn play(&self, render: Render, bus: Bus, cue: bool) -> Result<Playback> {
        if self.hdmi() {
            if cue {
                return Err("HDMI is for listening. Choose S/PDIF or RCA line to record.".into());
            }
            return Playback::preview_hdmi(self.screen()?, render, bus);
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

    pub(super) fn ui(&mut self, ui: &mut Ui) -> Result<()> {
        ui.horizontal(|ui| {
            ui.label(RichText::new("STEREO OUT").color(theme::LCD).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let rate = if self.hdmi() { &mut self.hdmi_rate } else { &mut self.rate };
                let rates = ComboBox::from_id_salt("sampling")
                    .width(92.0)
                    .selected_text(format!("{rate} Hz"))
                    .show_ui(ui, |ui| {
                        for value in RATES {
                            ui.selectable_value(rate, value, format!("{value} Hz"));
                        }
                    });
                ui.ctx().accesskit_node_builder(rates.response.id, |node| node.set_label("Sample rate"));
            });
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.route, Route::Optical, "S/PDIF");
            ui.selectable_value(&mut self.route, Route::Line, "RCA line");
            if ui.selectable_value(&mut self.route, Route::Hdmi, "HDMI").changed() {
                self.scan_displays();
            }
        });
        if self.hdmi() {
            self.displays(ui);
            return Ok(());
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
                            ui.selectable_value(pcm, name.clone(), name);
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
        if pcm.trim().is_empty() {
            ui.colored_label(theme::MUTE, "Choose an output before playing.");
        }
        Ok(())
    }

    fn displays(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui.add_enabled(self.scan.is_none(), egui::Button::new("Scan")).clicked() {
                self.scan_displays();
            }
            let title = if self.scan.is_some() {
                "Scanning…"
            } else if let Some(display) = &self.display {
                &display.label
            } else {
                "Choose HDMI display"
            };
            let title = title.to_owned();
            let choice = ui
                .add_enabled_ui(self.scan.is_none() && !self.screens.is_empty(), |ui| {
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
                                    self.problem = None;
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
        } else if self.scan.is_none() && self.screens.is_empty() {
            ui.colored_label(theme::MUTE, "No HDMI output. Connect a display and click Scan.");
        } else if self.screens.iter().any(|d| !d.managed()) {
            ui.colored_label(
                theme::MUTE,
                "Direct ALSA bypasses desktop volume. Lower the display volume first.",
            );
        }
    }
}
