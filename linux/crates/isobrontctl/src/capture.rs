//! Records an audio input of this computer. The recorder is not asked and
//! hears nothing of it.

use clap::Subcommand;
use isobront_link::recordings_folder;
use isobront_tracker::capture::{
    Begin, Capture, Found, Input, Progress, Setup, Stage, Take, inputs, takes, time,
};
use serde::Serialize;
use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM, SIGXFSZ},
    flag,
};
use std::{
    fmt::Write as _,
    io::{IsTerminal, Write as _, stderr},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::sleep,
    time::{Duration, Instant},
};

#[derive(Subcommand)]
pub enum CaptureAction {
    /// List the audio inputs of this computer.
    Inputs,
    /// Record until Ctrl+C, into one 24-bit WAV file per channel.
    ///
    /// The files go to `recordings/SONG/take-NNN` in VS Studio's data folder.
    /// A new take never replaces another. Ends with 1 when the take has a
    /// fault, such as lost sound or nothing but silence. Its files are kept.
    Take {
        /// A name from `capture inputs`.
        #[arg(long)]
        input: String,
        /// Frames a second: what the song on the recorder has.
        #[arg(long, default_value_t = 44100)]
        rate: u32,
        /// Channels of the input, counted from 1.
        #[arg(long, value_delimiter = ',', default_value = "1,2")]
        channels: Vec<u16>,
        /// Their names, in the same order: `Kick,Snare`.
        #[arg(long, value_delimiter = ',')]
        names: Vec<String>,
        #[arg(long, default_value = "Untitled")]
        song: String,
        /// End by itself after this time.
        #[arg(long)]
        seconds: Option<f64>,
    },
    /// List the takes, with everything that is wrong with one.
    List { song: Option<String> },
}

/// What `--json` tells of a take: where it is, what is wrong, and its note, if
/// that can be read.
#[derive(Serialize)]
struct Kept<'a> {
    folder: &'a Path,
    faults: Vec<String>,
    #[serde(flatten)]
    take: Option<&'a Take>,
}

fn json(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| e.to_string())
}

pub fn run(action: CaptureAction, as_json: bool) -> Result<String, String> {
    match action {
        CaptureAction::Inputs => {
            let all = inputs()?;
            if all.is_empty() {
                return Err("This computer has no audio input.".into());
            }
            if as_json {
                return json(&all);
            }
            Ok(all.iter().map(line).collect::<Vec<_>>().join("\n"))
        }
        CaptureAction::List { song } => list(song.as_deref(), as_json),
        CaptureAction::Take { input, rate, channels, names, song, seconds } => {
            if names.len() > channels.len() {
                return Err(format!("{} names for {} channels.", names.len(), channels.len()));
            }
            let length = seconds.map(Duration::try_from_secs_f64).transpose();
            let length = length.map_err(|_| "A take needs a length in seconds.".to_string())?;
            let names = names.into_iter().chain(std::iter::repeat(String::new()));
            let channels = channels.into_iter().zip(names).collect();
            let folder = recordings_folder()?;
            let (folder, take) = record(Setup { input, rate, channels, folder, song, length })?;
            let faults = take.faults();
            let text = if as_json {
                json(&Kept { folder: &folder, faults: faults.clone(), take: Some(&take) })?
            } else {
                format!("{}\n{}", folder.display(), told(&take))
            };
            if faults.is_empty() {
                return Ok(text);
            }
            // The files are worth something all the same, so say where they are.
            println!("{text}");
            Err(format!("The take is kept, but check it.\n{}", faults.join("\n")))
        }
    }
}

fn line(input: &Input) -> String {
    let Input { name, card, device, digital, channels, rates, busy } = input;
    let mut line = format!("{name:24} {card}, {device}");
    if *digital {
        line += ", digital";
    }
    if *busy {
        return line + ", in use";
    }
    if let Some((fewest, most)) = channels {
        let channels = if fewest == most { most.to_string() } else { format!("{fewest} to {most}") };
        let rates: Vec<_> = rates.iter().map(u32::to_string).collect();
        _ = write!(line, ", {channels} channels, {} Hz", rates.join(" "));
    }
    line
}

fn decibels(peak: f32) -> String {
    if peak == 0.0 { "silent".into() } else { format!("{:.1} dB", 20.0 * peak.log10()) }
}

fn told(take: &Take) -> String {
    let mut text = format!("{} at {} Hz", time(take.frames, take.rate), take.rate);
    if let Some(rate) = take.measured_rate {
        _ = write!(text, ", measured {rate:.1} Hz");
    }
    for channel in &take.channels {
        _ = write!(text, "\n  {:28} peak {}", channel.file, decibels(channel.peak));
    }
    text
}

fn record(setup: Setup) -> Result<(std::path::PathBuf, Take), String> {
    let quit = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM, SIGHUP] {
        flag::register(signal, quit.clone()).map_err(|e| e.to_string())?;
    }
    // A limit for the size of files would kill this program. Now the write fails,
    // and the take is closed with the reason.
    flag::register(SIGXFSZ, Arc::default()).map_err(|e| e.to_string())?;
    let (rate, names) = (setup.rate, setup.channels.clone());
    let capture = Capture::start(setup)?;
    // The input has just been opened, so this is all it has given.
    capture.begin(Begin { at: Instant::now(), before: Duration::from_secs(2), place: None });
    let screen = stderr().is_terminal();
    let mut shown = Instant::now();
    loop {
        let progress = capture.progress();
        if progress.stage == Stage::Finished {
            break;
        }
        if quit.load(Ordering::Acquire) {
            capture.stop();
        }
        if screen && shown.elapsed() > Duration::from_millis(250) {
            shown = Instant::now();
            // The screen may be gone, and the take goes on.
            _ = write!(stderr(), "\r\x1b[K{}", meters(&progress, rate, &names));
        }
        sleep(Duration::from_millis(20));
    }
    if screen {
        _ = write!(stderr(), "\r\x1b[K");
    }
    capture.finish()?.ok_or_else(|| "Stopped before anything was recorded.".into())
}

fn meters(progress: &Progress, rate: u32, names: &[(u16, String)]) -> String {
    let mut line = time(progress.frames, rate);
    line.truncate(line.len() - 4);
    for ((number, name), peak) in names.iter().zip(&progress.peaks) {
        let name = if name.is_empty() { number.to_string() } else { name.clone() };
        _ = write!(line, "  {name} {}", decibels(*peak));
    }
    if progress.gaps > 0 {
        _ = write!(line, "  LOST SOUND {} times", progress.gaps);
    }
    line + "  Ctrl+C ends"
}

fn list(song: Option<&str>, as_json: bool) -> Result<String, String> {
    let root = recordings_folder()?;
    let of_song = |folder: &Path, take: &Result<Take, String>| {
        song.is_none_or(|song| match take {
            Ok(take) => take.song == song,
            // Its note is damaged, so only the folder can tell.
            Err(_) => folder.parent().and_then(Path::file_name).is_some_and(|name| name == song),
        })
    };
    let found: Vec<_> = takes(&root)?.into_iter().filter(|t| of_song(&t.folder, &t.take)).collect();
    if as_json {
        let kept = |found: &Found| match &found.take {
            Ok(take) => json(&Kept { folder: &found.folder, faults: take.faults(), take: Some(take) }),
            Err(why) => json(&Kept { folder: &found.folder, faults: vec![why.clone()], take: None }),
        };
        let all = found.iter().map(kept).collect::<Result<Vec<_>, _>>()?;
        return Ok(format!("[{}]", all.join(",")));
    }
    let mut text = Vec::new();
    for found in &found {
        match &found.take {
            Ok(take) => {
                let (length, files) = (time(take.frames, take.rate), take.channels.len());
                let folder = found.folder.display();
                text.push(format!(
                    "{} take {}   {files} files   {length}   {folder}",
                    take.song, take.number
                ));
                text.extend(take.faults().into_iter().map(|fault| format!("    {fault}")));
            }
            Err(why) => text.push(format!("{}\n    {why}", found.folder.display())),
        }
    }
    Ok(if text.is_empty() { format!("No takes in {}.", root.display()) } else { text.join("\n") })
}
