//! The factory bank is synthesized locally. Imported audio never travels over MIDI.
use crate::{LANES, Result};
use std::{
    f64::consts::TAU,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

const RATE: u32 = 48000;

#[derive(Clone)]
pub(crate) struct Wave {
    pub(crate) pcm: Arc<[f32]>,
    pub(crate) rate: u32,
    pub(crate) custom: bool,
    peaks: Arc<[f32; 256]>,
}

impl Wave {
    fn new(pcm: Vec<f32>, rate: u32, custom: bool) -> Self {
        let peaks = std::array::from_fn(|i| {
            let start = i * pcm.len() / 256;
            let end = ((i + 1) * pcm.len() / 256).max(start + 1);
            pcm[start..end].iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
        });
        Self { pcm: pcm.into(), rate, custom, peaks: Arc::new(peaks) }
    }
}

#[derive(Clone)]
pub struct Kit {
    pub(crate) slots: [Wave; 8],
    pub names: [String; 8],
}

impl Default for Kit {
    fn default() -> Self {
        static BANK: OnceLock<Kit> = OnceLock::new();
        BANK.get_or_init(|| Self {
            slots: std::array::from_fn(|i| Wave::new(design(i), RATE, false)),
            names: LANES.map(|s| format!("Studio {s}")),
        })
        .clone()
    }
}

impl Kit {
    pub fn waveform(&self, lane: usize) -> &[f32; 256] {
        &self.slots[lane].peaks
    }

    /// Preserve the exact samples in memory, even if an original file was
    /// moved after import. Built-in sounds are reproducible from the bank.
    pub(crate) fn snapshot(&self, folder: &Path) -> Result<Vec<String>> {
        let mut samples = Vec::new();
        for (i, wave) in self.slots.iter().enumerate().filter(|(_, w)| w.custom) {
            if samples.is_empty() {
                std::fs::create_dir(folder.join("kit")).map_err(|e| e.to_string())?;
            }
            let name = format!("kit/{:02}.wav", i + 1);
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: wave.rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut file = hound::WavWriter::create(folder.join(&name), spec).map_err(|e| e.to_string())?;
            for &x in wave.pcm.iter() {
                file.write_sample(x).map_err(|e| e.to_string())?;
            }
            file.finalize().map_err(|e| e.to_string())?;
            samples.push(name);
        }
        Ok(samples)
    }

    /// A missing slot keeps the built-in voice. A present but unreadable file
    /// fails the load so a bad break cannot silently change a recorded take.
    pub fn load(folder: &Path) -> Result<Self> {
        if !folder.is_dir() {
            return Err(format!("Kit directory missing: {}", folder.display()));
        }
        let mut kit = Self::default();
        let mut loaded = 0;
        for lane in 0..8 {
            let path = folder.join(format!("{:02}.wav", lane + 1));
            if path.try_exists().map_err(|e| e.to_string())? {
                kit.replace(lane, &path)?;
                loaded += 1;
            }
        }
        if loaded == 0 {
            return Err("No samples found. Name your WAV files 01.wav through 08.wav.".into());
        }
        Ok(kit)
    }

    pub fn replace(&mut self, lane: usize, path: &Path) -> Result<()> {
        if lane >= 8 {
            return Err("Select a lane first.".into());
        }
        let wave = read_wave(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if lane == 3 && wave.pcm.len() < 16 * 32 {
            return Err("Break too short for 16 slices.".into());
        }
        self.slots[lane] = wave;
        self.names[lane] = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Ok(())
    }
}

/// A folder that can be a kit, with the name that the user sees for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KitFolder {
    pub label: String,
    pub path: PathBuf,
}

impl KitFolder {
    /// This folder with its name: its folders below `root` when it is there,
    /// as in the list, and else the name of the folder alone. What is no
    /// text there is a question mark in the name.
    pub fn named(root: Option<&Path>, path: &Path) -> Self {
        let below = root.and_then(|root| path.strip_prefix(root).ok());
        let parts: Vec<_> = below.map(|below| below.iter().collect()).unwrap_or_default();
        let parts = if parts.is_empty() { path.file_name().into_iter().collect() } else { parts };
        let names: Vec<_> = parts.iter().map(|part| part.to_string_lossy()).collect();
        let label = if names.is_empty() { path.to_string_lossy().into_owned() } else { names.join(" / ") };
        Self { label: label.replace(char::REPLACEMENT_CHARACTER, "?"), path: path.to_owned() }
    }
}

/// The name that the Kit list has for the built-in sounds.
pub const FACTORY_KIT: &str = "Factory kit";

/// The folder of the kit with this name: a line of the Kit list for `root`, or
/// a folder that begins at the root of the file system. None for the built-in
/// kit.
pub fn kit_named(root: Option<&Path>, name: &str) -> Result<Option<PathBuf>> {
    let folder = Path::new(name);
    if name == FACTORY_KIT {
        return Ok(None);
    }
    if folder.is_absolute() {
        let there = folder.is_dir().then(|| Some(folder.to_owned()));
        return there.ok_or_else(|| format!("The kit \"{name}\" is not there."));
    }
    let root = root.ok_or_else(|| format!("The kit \"{name}\" cannot be looked for: HOME is not set."))?;
    let found = kit_folders(root).into_iter().find(|kit| kit.label == name);
    found.map(|kit| Some(kit.path)).ok_or_else(|| format!("The kit \"{name}\" is not in {}.", root.display()))
}

/// The kit folders in `root` and one level below it, by name. A kit folder
/// holds at least one of `01.wav` to `08.wav`, which is what [`Kit::load`]
/// asks for. What cannot be read is no kit folder, and neither is a folder
/// whose path is no text: it could not be kept in the settings.
pub fn kit_folders(root: &Path) -> Vec<KitFolder> {
    fn folders(of: &Path) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(of) else { return Vec::new() };
        entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect()
    }
    let mut found = Vec::new();
    for outer in folders(root) {
        let inner = folders(&outer);
        for path in std::iter::once(outer).chain(inner) {
            let lanes = (1..=8).any(|lane| path.join(format!("{lane:02}.wav")).is_file());
            if lanes && path.to_str().is_some() {
                found.push(KitFolder::named(Some(root), &path));
            }
        }
    }
    found.sort_by_key(|kit| (kit.label.to_lowercase(), kit.label.clone()));
    found
}

fn read_wave(path: &Path) -> Result<Wave> {
    let mut input = hound::WavReader::open(path).map_err(|e| e.to_string())?;
    let spec = input.spec();
    let channels = usize::from(spec.channels);
    if !(1..=2).contains(&channels)
        || !(8000..=192000).contains(&spec.sample_rate)
        || !(32..=8_000_000).contains(&input.duration())
    {
        return Err("Use a mono or stereo WAV, 8–192 kHz, 32 to 8 million frames.".into());
    }
    let mut pcm = Vec::with_capacity(input.duration() as usize);
    let mut append = |i: usize, x: f32| -> Result<()> {
        if !x.is_finite() || x.abs() > 1.0001 {
            return Err("Sample exceeds full scale or is non-finite.".into());
        }
        if channels == 1 {
            pcm.push(x);
        } else if i.is_multiple_of(2) {
            pcm.push(x * 0.5);
        } else {
            *pcm.last_mut().unwrap() += x * 0.5;
        }
        Ok(())
    };
    match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, 32) => {
            for (i, x) in input.samples::<f32>().enumerate() {
                append(i, x.map_err(|e| e.to_string())?)?;
            }
        }
        (hound::SampleFormat::Int, bits @ (8 | 16 | 24 | 32)) => {
            let scale = 2.0_f32.powi(1 - i32::from(bits));
            for (i, x) in input.samples::<i32>().enumerate() {
                append(i, x.map_err(|e| e.to_string())? as f32 * scale)?;
            }
        }
        _ => return Err("Expected 8/16/24/32-bit PCM or 32-bit float WAV.".into()),
    }
    if pcm.len() != input.duration() as usize || pcm.iter().all(|x| x.abs() < 1.0e-7) {
        return Err("Audio is truncated, silent or cancels when folded to mono.".into());
    }
    Ok(Wave::new(pcm, spec.sample_rate, true))
}

struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(self.0) / 2147483648.0 - 1.0
    }
}
fn sine(turns: f64) -> f64 {
    (TAU * turns).sin()
}

fn kick(t: f64) -> f64 {
    let phase = 48.0 * t + 2.15 * (1.0 - (-76.0 * t).exp()) + 0.23 * (1.0 - (-800.0 * t).exp());
    (1.55 * sine(phase) + 0.18 * sine(phase * 2.0)).tanh() * (-8.9 * t).exp()
}
fn snare(t: f64, wire: f64) -> f64 {
    (0.67 * sine(184.0 * t + 0.4 * (1.0 - (-100.0 * t).exp())) * (-23.0 * t).exp()
        + 0.25 * sine(337.0 * t) * (-38.0 * t).exp()
        + wire * 0.82 * (-16.0 * t).exp())
    .tanh()
}
fn hat(t: f64, metal: f64) -> f64 {
    (metal * 0.65 + 0.12 * sine(6150.0 * t) * sine(2815.0 * t) + 0.1 * sine(9337.0 * t)) * (-46.0 * t).exp()
}

fn design(lane: usize) -> Vec<f32> {
    let duration = [0.68, 0.53, 0.27, 1.50, 5.0, 5.0, 4.0, 5.0][lane];
    let frames = (duration * f64::from(RATE)) as usize;
    let mut out = Vec::with_capacity(frames);
    let mut noise = Noise(0x75b7e91 + lane as u32);
    let (mut mid, mut low, mut smooth) = (0.0, 0.0, 0.0);
    let f = 440.0 * 2.0_f64.powf((f64::from(crate::ROOTS[lane]) - 69.0) / 12.0);
    for i in 0..frames {
        let t = i as f64 / f64::from(RATE);
        let n = noise.next();
        mid += 0.64 * (n - mid);
        low += 0.089 * (mid - low);
        let metal = n - mid;
        let wire = mid - low;
        let sample = match lane {
            0 => kick(t) + metal * 0.23 * (-270.0 * t).exp(),
            1 => snare(t, wire),
            2 => hat(t, metal),
            3 => {
                // A dry break with changing room tone and hand-played ghost strokes.
                let idx = i * 16 / 72000;
                let time = (i % 4500) as f64 / f64::from(RATE);
                let skin = match idx {
                    0 | 8 | 10 => kick(time * 1.24) * 0.76,
                    4 | 12 => snare(time * 1.05, wire),
                    3 | 7 | 11 | 13 | 15 => snare(time * 1.35, wire) * 0.44,
                    1 | 6 | 9 => 0.28 * sine(time * 275.0) * (-32.0 * time).exp(),
                    _ => 0.0,
                };
                smooth += 0.57 * ((skin + hat(time * 0.6, metal) * 0.8 + 0.08 * wire) - smooth);
                (1.85 * smooth).tanh()
            }
            4 => 0.81 * sine(f * t) + 0.12 * sine(2.0 * f * t) + 0.052 * sine(3.0 * f * t),
            5 => {
                // Two slightly detuned harmonic stacks with moving bandwidth.
                let mut bass = 0.0;
                let motion = 0.77 + 0.14 * sine(t * 0.85);
                let mut amount = 1.0;
                for h in 1..=22 {
                    let phase = f * t * f64::from(h);
                    bass += amount * (sine(phase * 0.993) + sine(phase * 1.008)) / f64::from(h);
                    amount *= motion;
                }
                (bass * 0.63).tanh()
            }
            6 => {
                let mut chord = 0.0;
                for (j, ratio) in [1.0, 1.189207115, 1.498307077, 1.781797436].iter().enumerate() {
                    let p = f * ratio * (t + 0.00013 * sine(3.6 * t)) * 1.0007_f64.powi(j as i32);
                    chord += sine(p + 0.14 * (-6.0 * t).exp() * sine(3.0 * p));
                }
                chord * 0.275 * (-1.55 * t).exp() * (0.91 + 0.09 * sine(4.0 * t))
            }
            _ => {
                let p = t * f + 0.06 * sine(0.33 * t);
                (sine(p) * 0.37
                    + sine(p * 1.503) * 0.26
                    + sine(p * 2.004) * 0.22
                    + 0.14 * sine(p * 0.495)
                    + 0.35 * low)
                    * (1.0 - (-9.0 * t).exp())
                    * (-0.41 * t).exp()
            }
        };
        out.push(sample as f32);
    }
    out
}
