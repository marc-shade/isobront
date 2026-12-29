//! Headless renderer and MIDI sampler for the same songs as the Tracker page.
use clap::{Parser, Subcommand};
use isobront_tracker::{Bus, Device, Playback, Render, devices, export, listen};
use std::{path::PathBuf, process::ExitCode};

mod tools;

use tools::Stop;

#[derive(Parser)]
#[command(version, about = "VS Studio tracker for Linux and Atari ST")]
struct Args {
    #[command(subcommand)]
    action: Action,
    /// A kit by its name in the Tracker's Kit list, or a folder with 01.wav to 08.wav. 04.wav is the break.
    #[arg(long, global = true)]
    kit: Option<PathBuf>,
    /// Match the Roland song rate.
    #[arg(long, default_value_t = 44100, global = true)]
    rate: u32,
}

#[derive(clap::Args)]
struct Output {
    /// ALSA playback PCM. Use ports to see the names.
    #[arg(long, default_value = "default")]
    device: String,
    /// Require a direct digital PCM. Keep resampling off.
    #[arg(long)]
    spdif: bool,
    /// 1 for lanes 1/2, through 4 for lanes 7/8. Otherwise play the mix.
    #[arg(long,value_parser=clap::value_parser!(u8).range(1..=4))]
    pair: Option<u8>,
}

#[derive(Subcommand)]
enum Action {
    /// Tell all that is needed to write a song as text.
    Guide,
    /// Write a song as text. SONG is jungle, triphop, a MIDI file or a song text.
    Text { song: String },
    /// Say whether a song text is valid, or what is wrong in which line.
    Check { file: String },
    /// Make a MIDI file of a song text.
    Build {
        file: String,
        out: PathBuf,
        /// Replace the file when it is there already.
        #[arg(long)]
        yes: bool,
    },
    /// Put a song text into the song library of VS Studio, with its kit.
    Save {
        file: String,
        /// Save it under this name instead of its title.
        #[arg(long)]
        name: Option<String>,
        /// Replace the song that has this name.
        #[arg(long)]
        yes: bool,
    },
    /// Measure the sounds of a kit: their length, level and notes, and the tempo of the break.
    Kit {
        /// Print the names of the kits that a song can have, and measure none.
        #[arg(long, conflicts_with_all = ["json", "kit"])]
        list: bool,
        /// Print one JSON value instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Measure a song in any form: levels, repeats, cut notes and what sounds together.
    Report {
        song: String,
        /// Print one JSON value instead of a text.
        #[arg(long)]
        json: bool,
    },
    /// List ALSA PCM outputs and MIDI input names.
    Ports,
    /// Write the stereo mix, four isolated pairs, eight mono WAVs and MIDI.
    Export { song: String, folder: PathBuf },
    /// Audition a song in any form: jungle, triphop, a MIDI file or a song text.
    Play {
        song: String,
        #[command(flatten)]
        output: Output,
    },
    /// Play the kit from the Atari's MIDI Out. This sends no MIDI.
    Listen {
        port: String,
        #[command(flatten)]
        output: Output,
    },
}

impl Output {
    fn route(self) -> (Device, Bus) {
        (Device { name: self.device, digital: self.spdif }, self.pair.map_or(Bus::Mix, |n| Bus::Pair(n - 1)))
    }
}

fn run(args: Args) -> Result<(), Stop> {
    let kit = args.kit.as_deref();
    match args.action {
        Action::Guide => tools::say(include_str!("guide.md"))?,
        Action::Text { song } => tools::text(&song)?,
        Action::Check { file } => tools::check(&file, kit)?,
        Action::Build { file, out, yes } => tools::build(&file, &out, yes, kit)?,
        Action::Save { file, name, yes } => tools::save(&file, name.as_deref(), yes, kit)?,
        Action::Report { song, json } => tools::report(&song, kit, json)?,
        Action::Kit { list: true, .. } => tools::kits()?,
        Action::Kit { json, .. } => tools::kit(kit, json)?,
        Action::Ports => {
            for d in devices()? {
                println!("PCM   {d}");
            }
            let inputs = midir::MidiInput::new("VS Studio inputs").map_err(|e| e.to_string())?;
            for port in inputs.ports() {
                println!("MIDI  {}", inputs.port_name(&port).map_err(|e| e.to_string())?);
            }
        }
        Action::Export { song, folder } => {
            let read = tools::open(&song)?;
            let kit = tools::choose(kit, read.kit.as_ref())?.kit;
            let song = read.song;
            let frames = export(&song, kit, args.rate, &folder)?;
            println!(
                "{} bars at {} BPM. {frames} frames per WAV at {} Hz, 24-bit. {}",
                song.bars(),
                song.bpm(),
                args.rate,
                folder.display()
            );
        }
        Action::Play { song, output } => {
            let read = tools::open(&song)?;
            let kit = tools::choose(kit, read.kit.as_ref())?.kit;
            let (device, bus) = output.route();
            let render = Render::new(&read.song, kit, args.rate, None, false)?;
            Playback::start(device, render, bus, false)?.finish()?;
        }
        Action::Listen { port, output } => {
            let (device, bus) = output.route();
            listen(&port, device, tools::choose(kit, None)?.kit, args.rate, bus)?;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop::Why(why)) => {
            eprintln!("isobront-tracker: {why}");
            ExitCode::FAILURE
        }
        Err(Stop::Faults(lines)) => {
            for line in lines {
                eprintln!("{line}");
            }
            ExitCode::from(3)
        }
    }
}
