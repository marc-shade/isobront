//! What the eight tracks play on: the samples of the kit, an instrument on a
//! MIDI port, or both. It is the same for every song, and it says nothing
//! about a pass to the recorder or a file: those have all samples.
use super::lane_ink;
use crate::{theme, widgets};
use egui::{Align2, DragValue, Popup, PopupCloseBehavior, Rect, RichText, Role, Sense, Ui, WidgetInfo};
use std::time::Duration;
use vs_engine::key_name;
use vs_link::{Feed, Instruments, PlaysOn, Seen, Track, TrackChoice, TrackChoices};
use vs_tracker::{LANES, Result};

/// The channel of the drums in General MIDI, from 0.
const DRUMS: u8 = 9;
/// What the first four tracks strike there: bass drum, snare, closed hi-hat
/// and open hi-hat. Their notes choose a sample, and no pitch.
const KEYS: [u8; 4] = [36, 38, 42, 46];

/// With all that the choice leaves open.
fn whole(lane: usize, choice: TrackChoice) -> TrackChoice {
    let drum = KEYS.get(lane).copied();
    TrackChoice {
        channel: choice.channel.or(Some(if drum.is_some() { DRUMS } else { lane as u8 })),
        key: drum.map(|drum| choice.key.unwrap_or(drum)),
        ..choice
    }
}

fn name(on: PlaysOn) -> &'static str {
    match on {
        PlaysOn::Samples => "Samples",
        PlaysOn::Instrument => "Instrument",
        PlaysOn::Both => "Both",
    }
}

pub(super) struct Band {
    instruments: Instruments,
    tracks: [TrackChoice; 8],
    /// The port on which a recorder answers now. It is no instrument.
    recorder: Option<String>,
}

impl Default for Band {
    fn default() -> Self {
        let tracks = std::array::from_fn(|lane| whole(lane, TrackChoice::default()));
        Self { instruments: Instruments::default(), tracks, recorder: None }
    }
}

impl Band {
    /// What was chosen the last time.
    pub(super) fn begin(&mut self, kept: &TrackChoices) -> Result<()> {
        self.tracks = std::array::from_fn(|lane| whole(lane, kept[lane].clone().unwrap_or_default()));
        self.play()
    }

    /// `recorder`: the port on which a recorder answers, if one does. It
    /// never gets the notes of a track.
    pub(super) fn follow(&mut self, recorder: Option<&str>) -> Result<()> {
        if self.recorder.as_deref() == recorder {
            return Ok(());
        }
        self.recorder = recorder.map(str::to_owned);
        self.play()
    }

    fn play(&mut self) -> Result<()> {
        self.instruments.choose(self.plays())
    }

    fn plays(&self) -> [Track; 8] {
        // A track without a port plays its samples too.
        self.tracks.each_ref().map(|track| match track.port == self.recorder {
            true => Track::default(),
            false => track.track(),
        })
    }

    /// For a song that is to be heard here.
    pub(super) fn feed(&mut self) -> Feed {
        self.instruments.feed()
    }

    /// Ends the notes that sound. An output that hangs does not do it itself.
    pub(super) fn hush(&self) {
        self.instruments.hush();
    }

    /// The user chose this. A track that is to play on an instrument for the
    /// first time takes the port that another one has.
    fn choose(&mut self, lane: usize, mut choice: TrackChoice) -> Result<()> {
        if choice.on != PlaysOn::Samples && choice.port.is_none() {
            choice.port = self.tracks.iter().find_map(|track| track.port.clone());
        }
        self.tracks[lane] = choice;
        self.play()
    }

    /// Why no instrument plays this track, although it is to.
    fn trouble(&self, lane: usize, seen: &Seen) -> Option<String> {
        let track = &self.tracks[lane];
        if track.on == PlaysOn::Samples {
            return None;
        }
        match &track.port {
            None => Some("No MIDI port is chosen, so the samples play.".into()),
            port if *port == self.recorder => {
                Some("The recorder answers on this MIDI port, so the samples play.".into())
            }
            Some(port) => seen.troubles.get(port).cloned(),
        }
    }

    /// The list of the menu. One that some track has can be seen there, and
    /// chosen, also when it is not plugged in.
    fn ports<'a>(&'a self, seen: &'a Seen) -> Vec<&'a String> {
        let there = seen.ports.iter().filter(|port| self.recorder.as_ref() != Some(port));
        let mut ports: Vec<_> = there.chain(self.tracks.iter().filter_map(|t| t.port.as_ref())).collect();
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    /// The first trouble, with the names of all tracks that have it. While a
    /// track plays on an instrument the page looks for one now and then.
    pub(super) fn news(&self, ui: &Ui) -> Option<String> {
        if self.tracks.iter().all(|track| track.on == PlaysOn::Samples) {
            return None;
        }
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        let seen = self.instruments.seen();
        let troubles: Vec<_> = (0..8).map(|lane| self.trouble(lane, &seen)).collect();
        let first = troubles.iter().flatten().next()?;
        let who = LANES.iter().zip(&troubles).filter(|(_, why)| why.as_ref() == Some(first));
        let who: Vec<_> = who.map(|(name, _)| *name).collect();
        Some(format!("{}: {first}", who.join(", ")))
    }

    /// The button of a track, with its menu. Returns what the user chose.
    pub(super) fn button(&mut self, ui: &mut Ui, lane: usize, rect: Rect) -> Option<Result<TrackChoice>> {
        let seen = self.instruments.seen();
        let trouble = self.trouble(lane, &seen);
        let track = &self.tracks[lane];
        let on = track.on;
        let hit = ui.interact(rect, ui.scope_id().with(("plays on", lane)), Sense::click());
        let label = format!("{} plays on: {}", LANES[lane], name(on));
        hit.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
        let fill = if hit.hovered() { theme::BUTTON_HOVER } else { theme::BUTTON };
        let ink = match on {
            _ if trouble.is_some() => theme::MUTE,
            PlaysOn::Samples => theme::DIM,
            _ => theme::TEXT,
        };
        let paint = ui.painter_at(rect);
        paint.rect_filled(rect, theme::ROUND, fill);
        paint.text(rect.center(), Align2::CENTER_CENTER, name(on), theme::text(11.0), ink);
        widgets::focus_ring(ui, &hit, rect);

        let mut wanted = track.clone();
        let menu = Popup::menu(&hit).close_behavior(PopupCloseBehavior::CloseOnClickOutside);
        let open = menu.show(|ui| {
            let title = format!("{:02}  {} plays on", lane + 1, LANES[lane]);
            ui.label(RichText::new(title).strong().color(lane_ink(lane)));
            ui.horizontal(|ui| {
                for on in [PlaysOn::Samples, PlaysOn::Instrument, PlaysOn::Both] {
                    ui.selectable_value(&mut wanted.on, on, name(on));
                }
            });
            ui.separator();
            ui.colored_label(theme::DIM, "MIDI port of the instrument");
            let ports = self.ports(&seen);
            for &port in &ports {
                let text = match seen.troubles.contains_key(port) {
                    true => RichText::new(format!("{port}, not ready")).color(theme::MUTE),
                    false => RichText::new(port).color(theme::TEXT),
                };
                if ui.selectable_label(wanted.port.as_ref() == Some(port), text).clicked() {
                    wanted.port = Some(port.clone());
                    // Whoever chooses a port wants to hear what is there.
                    if on == PlaysOn::Samples {
                        wanted.on = PlaysOn::Instrument;
                    }
                }
            }
            if ports.is_empty() {
                ui.colored_label(theme::DIM, "None is plugged in.");
            }
            ui.separator();
            ui.horizontal(|ui| {
                let label = ui.label("Channel");
                let mut channel = wanted.channel.unwrap_or(0) + 1;
                let field = DragValue::new(&mut channel).range(1..=16).speed(0.1).update_while_editing(false);
                if ui.add(field).labelled_by(label.id).changed() {
                    wanted.channel = Some(channel - 1);
                }
                if let Some(key) = &mut wanted.key {
                    let label = ui.label("Drum key");
                    let field = DragValue::new(key).range(0..=127).speed(0.1).update_while_editing(false);
                    ui.add(field).labelled_by(label.id);
                    ui.colored_label(theme::DIM, key_name(*key));
                }
            });
            if let Some(why) = &trouble {
                ui.colored_label(theme::MUTE, why);
            }
        });
        let looks = if open.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            self.instruments.look()
        } else {
            Ok(())
        };
        hit.on_hover_text(match (&trouble, &self.tracks[lane]) {
            (Some(why), _) => format!("{label}. {why}"),
            (None, TrackChoice { port: Some(port), channel: Some(channel), .. })
                if on != PlaysOn::Samples =>
            {
                format!("{label}. {port}, channel {}.", channel + 1)
            }
            _ => format!("{label}. Click to play its notes on an instrument."),
        });
        if let Err(why) = looks {
            return Some(Err(why));
        }
        if wanted == self.tracks[lane] {
            return None;
        }
        let result = self.choose(lane, wanted);
        ui.ctx().request_repaint();
        Some(result.map(|()| self.tracks[lane].clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recorder_is_not_in_the_list_unless_a_track_has_it() {
        let mut band = Band::default();
        let seen = Seen { ports: vec!["Synth".into(), "Recorder".into()], ..Seen::default() };
        assert_eq!(band.ports(&seen), ["Recorder", "Synth"], "no recorder answers");
        band.follow(Some("Recorder")).unwrap();
        assert_eq!(band.ports(&seen), ["Synth"]);
        band.tracks[3].port = Some("Away".into());
        band.tracks[4].port = Some("Away".into());
        assert_eq!(band.ports(&seen), ["Away", "Synth"]);
        band.tracks[4].port = Some("Recorder".into());
        assert_eq!(band.ports(&seen), ["Away", "Recorder", "Synth"]);
    }

    #[test]
    fn a_recorder_that_answers_gets_no_notes_of_a_track() {
        let mut band = Band::default();
        for (lane, port) in [(3, "Synth"), (4, "Recorder")] {
            (band.tracks[lane].on, band.tracks[lane].port) = (PlaysOn::Instrument, Some(port.into()));
        }
        let plays = |band: &Band| band.plays().map(|track| (track.samples, track.part.map(|part| part.port)));
        let (own, seen) = (|| (true, None), Seen::default());
        let on = |port: &str| (false, Some(port.to_owned()));
        let both = [own(), own(), own(), on("Synth"), on("Recorder"), own(), own(), own()];
        assert_eq!((plays(&band), band.trouble(4, &seen)), (both.clone(), None));
        band.play().unwrap();
        assert!(band.feed().plays(3) && band.feed().plays(4));
        band.follow(Some("Recorder")).unwrap();
        assert_eq!(plays(&band), [own(), own(), own(), on("Synth"), own(), own(), own(), own()]);
        assert!(band.feed().plays(3) && !band.feed().plays(4), "also in a song that plays");
        let why = "The recorder answers on this MIDI port, so the samples play.";
        assert_eq!(band.trouble(4, &seen).as_deref(), Some(why));
        assert_eq!((band.trouble(3, &seen), band.trouble(0, &seen)), (None, None));
        band.follow(None).unwrap();
        assert_eq!(plays(&band), both);
    }

    /// The drums have a channel and a key each. The others have a channel
    /// each, and strike the keys of their notes.
    #[test]
    fn what_a_choice_leaves_open_is_filled_in() {
        let of = |lane, choice| {
            let TrackChoice { channel, key, .. } = whole(lane, choice);
            (channel, key)
        };
        let open: Vec<_> = (0..8).map(|lane| of(lane, TrackChoice::default())).collect();
        let drums = [36, 38, 42, 46].map(|key| (Some(9), Some(key)));
        let others = [4, 5, 6, 7].map(|channel| (Some(channel), None));
        assert_eq!(open, [drums, others].concat());
        let chosen = TrackChoice { channel: Some(0), key: Some(0), ..TrackChoice::default() };
        assert_eq!(of(1, chosen.clone()), (Some(0), Some(0)));
        assert_eq!(of(6, chosen), (Some(0), None), "the window has no field for its key");
    }
}
