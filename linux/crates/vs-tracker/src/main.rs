//! Headless renderer and MIDI sampler for the same songs as the Tracker page.
use clap::{Parser, Subcommand};
use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};
use vs_engine::Song;
use vs_tracker::{Bus, Device, JUNGLE, Kit, Playback, Render, Result, TRIP_HOP, devices, export, listen};

#[derive(Parser)]
#[command(version, about = "VS Studio tracker for Linux and Atari ST")]
struct Args {
    #[command(subcommand)]
    action: Action,
    /// Optional directory containing 01.wav to 08.wav. 04.wav is the break.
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
    /// List ALSA PCM outputs and MIDI input names.
    Ports,
    /// Write the stereo mix, four isolated pairs, eight mono WAVs and MIDI.
    Export { song: String, folder: PathBuf },
    /// Audition a MIDI file or either built-in song (jungle, triphop).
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

fn read_song(name: &str) -> Result<Song> {
    let data = match name {
        "jungle" => JUNGLE.to_vec(),
        "triphop" => TRIP_HOP.to_vec(),
        _ => {
            let path = Path::new(name);
            let len = path.metadata().map_err(|e| e.to_string())?.len();
            if len > 4 << 20 {
                return Err("MIDI file exceeds 4 MiB.".into());
            }
            fs::read(path).map_err(|e| e.to_string())?
        }
    };
    let opened = Song::from_midi(&data).map_err(|e| e.to_string())?;
    for change in opened.changes {
        eprintln!("MIDI import: {change}");
    }
    Ok(opened.song)
}

impl Output {
    fn route(self) -> (Device, Bus) {
        (Device { name: self.device, digital: self.spdif }, self.pair.map_or(Bus::Mix, |n| Bus::Pair(n - 1)))
    }
}

fn run(args: Args) -> Result<()> {
    if matches!(args.action, Action::Ports) {
        for d in devices()? {
            println!("PCM   {d}");
        }
        let inputs = midir::MidiInput::new("VS Studio inputs").map_err(|e| e.to_string())?;
        for port in inputs.ports() {
            println!("MIDI  {}", inputs.port_name(&port).map_err(|e| e.to_string())?);
        }
        return Ok(());
    }
    let kit = args.kit.as_deref().map(Kit::load).transpose()?.unwrap_or_default();
    match args.action {
        Action::Export { song, folder } => {
            let song = read_song(&song)?;
            let frames = export(&song, kit, args.rate, &folder)?;
            println!(
                "{} bars at {} BPM. {frames} frames per WAV at {} Hz, 24-bit. {}",
                song.bars(),
                song.bpm(),
                args.rate,
                folder.display()
            );
            Ok(())
        }
        Action::Play { song, output } => {
            let (device, bus) = output.route();
            let render = Render::new(&read_song(&song)?, kit, args.rate, None, false)?;
            Playback::start(device, render, bus, false)?.finish()
        }
        Action::Listen { port, output } => {
            let (device, bus) = output.route();
            listen(&port, device, kit, args.rate, bus)
        }
        Action::Ports => unreachable!(),
    }
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("vs-tracker: {why}");
            ExitCode::FAILURE
        }
    }
}
