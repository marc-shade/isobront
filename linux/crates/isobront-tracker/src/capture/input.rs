//! ALSA inputs.
use crate::Result;
use alsa::{
    Ctl, Direction, ValueOr, card,
    ctl::PcmDeviceIter,
    pcm::{Access, Format, HwParams, PCM},
};
use rustix::io::Errno;
use serde::Serialize;
use std::{
    thread::sleep,
    time::{Duration, Instant},
};

const RATES: [u32; 5] = [32000, 44100, 48000, 88200, 96000];
/// Microseconds. The device keeps the sound for half a second when this
/// program does not get to run.
const BUFFER: u32 = 500_000;
const PERIOD: u32 = 10_000;
/// A device that gives nothing for so long has stopped.
const PATIENCE: Duration = Duration::from_secs(3);
/// If this thread had to wait for longer in the middle of a reading, it reads again.
const TOGETHER: Duration = Duration::from_micros(300);

/// A device that sound can be recorded from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Input {
    /// For [`Setup::input`](super::Setup::input), as in `hw:CARD=PCH,DEV=2`.
    pub name: String,
    pub card: String,
    pub device: String,
    /// It takes a digital signal and has to follow its clock.
    pub digital: bool,
    /// The fewest and the most channels it opens with. Unknown while it is busy.
    pub channels: Option<(u32, u32)>,
    pub rates: Vec<u32>,
    pub busy: bool,
}

/// The inputs of all sound cards. Nothing is recorded.
pub fn inputs() -> Result<Vec<Input>> {
    let mut all = Vec::new();
    for card in card::Iter::new() {
        let card = card.map_err(|e| e.to_string())?;
        // A card can be unplugged between the list and the question.
        let Ok(ctl) = Ctl::from_card(&card, true) else { continue };
        let Ok(info) = ctl.card_info() else { continue };
        let (Ok(id), Ok(card)) = (info.get_id(), info.get_name()) else { continue };
        for number in PcmDeviceIter::new(&ctl).map_while(alsa::Result::ok) {
            let Ok(pcm) = ctl.pcm_info(number, 0, Direction::Capture) else { continue };
            let device = pcm.get_name().unwrap_or_default().to_owned();
            let name = format!("hw:CARD={id},DEV={number}");
            let (mut channels, mut rates, mut busy) = (None, Vec::new(), false);
            match PCM::new(&name, Direction::Capture, true) {
                Ok(pcm) => {
                    if let Ok(hw) = HwParams::any(&pcm) {
                        channels = hw.get_channels_min().ok().zip(hw.get_channels_max().ok());
                        rates = RATES.into_iter().filter(|&rate| hw.test_rate(rate).is_ok()).collect();
                    }
                }
                Err(e) => busy = e.errno() == Errno::BUSY.raw_os_error(),
            }
            let lower = device.to_lowercase();
            let digital = ["digital", "iec958", "s/pdif", "spdif", "adat"].iter().any(|w| lower.contains(w));
            all.push(Input { name, card: card.to_owned(), device, digital, channels, rates, busy });
        }
    }
    Ok(all)
}

/// What one reading brought.
pub(super) enum Heard {
    /// Frames, as samples of 24 bits. `waiting` more were at the input at `at`.
    Sound { waiting: Option<u64>, at: Instant },
    /// Sound was lost, and the input began again at this moment.
    Restarted { at: Instant },
}

/// Where the sound comes from. Tests use one that is made up.
pub(super) trait Source: Send {
    /// How many channels a frame has.
    fn width(&self) -> usize;
    /// How many frames a reading brings, more or less.
    fn frames(&self) -> usize;
    /// When the input was told to start.
    fn started(&self) -> Instant;
    /// Waits for sound. After an error there is no more.
    fn read(&mut self, sound: &mut Vec<i32>) -> Result<Heard>;
}

pub(super) struct Alsa {
    pcm: PCM,
    name: String,
    format: Format,
    width: usize,
    frames: usize,
    bytes: Vec<u8>,
    started: Instant,
    pace: Pace,
}

/// Inputs that are not hardware can give any amount at once, and may run a
/// second ahead of the clock. One that has to be waited for is never held up:
/// a clock a little faster than this computer's would lose sound after an hour.
struct Pace {
    rate: f64,
    since: Instant,
    /// Frames since then that nobody had to wait for.
    frames: usize,
}

impl Pace {
    fn hold(&self, now: Instant) -> Duration {
        let sound = Duration::from_secs_f64(self.frames as f64 / self.rate);
        sound.saturating_sub(now - self.since).saturating_sub(Duration::from_secs(1))
    }

    fn heard(&mut self, frames: usize, asked: Instant, now: Instant) {
        if (now - asked).as_secs_f64() * self.rate * 2.0 > frames as f64 {
            (self.since, self.frames) = (now, 0);
        } else {
            self.frames += frames;
        }
    }
}

/// The number of an ALSA error.
fn number(e: &alsa::Error) -> Option<Errno> {
    (e.errno() != 0).then(|| Errno::from_raw_os_error(e.errno()))
}

impl Alsa {
    /// Opens the input with the fewest channels that hold the wanted ones.
    pub fn open(name: &str, rate: u32, highest: u16) -> Result<Self> {
        if name.is_empty() || name.contains('\0') {
            return Err("Choose an input: isobrontctl capture inputs.".into());
        }
        let told = |e: alsa::Error| format!("{name}: {e}");
        let pcm = PCM::new(name, Direction::Capture, true).map_err(|e| match number(&e) {
            Some(Errno::BUSY) => format!(
                "{name} is in use. The desktop's sound server may hold it: close the program that records, or turn this device off in the sound settings."
            ),
            Some(Errno::NOENT | Errno::NODEV) => format!("There is no input {name}: isobrontctl capture inputs."),
            _ => told(e),
        })?;
        let hw = HwParams::any(&pcm).map_err(told)?;
        hw.set_access(Access::RWInterleaved).map_err(told)?;
        hw.set_rate_resample(false).map_err(told)?;
        hw.set_rate(rate, ValueOr::Nearest).map_err(|_| format!("{name} does not run at {rate} Hz."))?;
        let highest = u32::from(highest);
        let most = hw.get_channels_max().map_err(told)?;
        let width = (highest..=most.min(256))
            .find(|&n| hw.test_channels(n).is_ok())
            .ok_or_else(|| format!("{name} has {most} channels and no channel {highest}."))?;
        hw.set_channels(width).map_err(told)?;
        let format = [Format::s32(), Format::s24_3(), Format::s24(), Format::s16()]
            .into_iter()
            .find(|&format| hw.test_format(format).is_ok())
            .ok_or_else(|| format!("{name} has no sample format that this program knows."))?;
        hw.set_format(format).map_err(told)?;
        hw.set_period_time_near(PERIOD, ValueOr::Nearest).map_err(told)?;
        hw.set_buffer_time_near(BUFFER, ValueOr::Nearest).map_err(told)?;
        pcm.hw_params(&hw).map_err(told)?;
        drop(hw);
        let set = pcm.hw_params_current().map_err(told)?;
        let frames = set.get_period_size().map_err(told)?;
        let same = set.get_rate().map_err(told)? == rate
            && set.get_channels().map_err(told)? == width
            && set.get_format().map_err(told)? == format;
        drop(set);
        if !same || frames < 1 {
            return Err(format!("{name} did not accept {width} channels at {rate} Hz."));
        }
        let frames = (frames as usize).min(rate as usize / 10);
        let size = pcm.frames_to_bytes(frames as i64) as usize;
        pcm.start().map_err(told)?;
        Ok(Self {
            name: name.to_owned(),
            format,
            width: width as usize,
            frames,
            bytes: vec![0; size],
            started: Instant::now(),
            pace: Pace { rate: f64::from(rate), since: Instant::now(), frames: 0 },
            pcm,
        })
    }

    /// Begins again after an overrun. Every other error is the end.
    fn trouble(&mut self, e: &alsa::Error) -> Result<Heard> {
        let name = &self.name;
        match number(e) {
            Some(Errno::PIPE) => {
                let again = self.pcm.prepare().and_then(|()| self.pcm.start());
                again.map_err(|e| format!("{name} did not start again after lost sound: {e}"))?;
                Ok(Heard::Restarted { at: Instant::now() })
            }
            // How long it slept is not known: the clock slept too.
            Some(Errno::STRPIPE) => Err("the computer slept.".into()),
            Some(Errno::NODEV) => Err(format!("{name} was unplugged.")),
            _ => Err(format!("{name}: {e}")),
        }
    }
}

impl Source for Alsa {
    fn width(&self) -> usize {
        self.width
    }

    fn frames(&self) -> usize {
        self.frames
    }

    fn started(&self) -> Instant {
        self.started
    }

    fn read(&mut self, sound: &mut Vec<i32>) -> Result<Heard> {
        sleep(self.pace.hold(Instant::now()));
        let asked = Instant::now();
        let frames = loop {
            let ready = self.pcm.wait(Some(500));
            let read = ready.and_then(|_| self.pcm.io_bytes().readi(&mut self.bytes));
            match read {
                Ok(0) => {}
                Ok(frames) => break frames,
                Err(e) if matches!(number(&e), Some(Errno::AGAIN | Errno::INTR)) => {}
                Err(e) => return self.trouble(&e),
            }
            if asked.elapsed() > PATIENCE {
                return Err(format!("{} gives no sound data. Is its clock signal there?", self.name));
            }
        };
        // An overrun since then is told by the next reading.
        // The answer and the moment have to belong together.
        let (waiting, at) = loop {
            let before = Instant::now();
            let waiting = self.pcm.avail_delay().ok().map(|(_, delay)| delay.max(0) as u64);
            let at = Instant::now();
            if waiting.is_none() || at - before < TOGETHER || at - asked > PATIENCE {
                break (waiting, at);
            }
        };
        self.pace.heard(frames, asked, at);
        let bytes = &self.bytes[..self.pcm.frames_to_bytes(frames as i64) as usize];
        convert(self.format, bytes, sound);
        Ok(Heard::Sound { waiting, at })
    }
}

/// To 24 bits in the lower part of 32.
fn convert(format: Format, bytes: &[u8], sound: &mut Vec<i32>) {
    if format == Format::s16() {
        sound.extend(bytes.as_chunks().0.iter().map(|b| i32::from(i16::from_ne_bytes(*b)) << 8));
    } else if format == Format::s24_3() {
        let whole = |b: &[u8; 3]| {
            if cfg!(target_endian = "little") { [0, b[0], b[1], b[2]] } else { [b[0], b[1], b[2], 0] }
        };
        sound.extend(bytes.as_chunks().0.iter().map(|b| i32::from_ne_bytes(whole(b)) >> 8));
    } else if format == Format::s24() {
        sound.extend(bytes.as_chunks().0.iter().map(|b| (i32::from_ne_bytes(*b) << 8) >> 8));
    } else {
        sound.extend(bytes.as_chunks().0.iter().map(|b| i32::from_ne_bytes(*b) >> 8));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fast_clock_is_never_held_up_and_a_file_is() {
        let start = Instant::now();
        let new = || Pace { rate: 48_000.0, since: start, frames: 0 };
        // Two hours of an input that is 0.05 percent fast, with a stop of 0.4 s.
        let (mut pace, block) = (new(), Duration::from_secs_f64(480.0 / 48_024.0));
        let mut asked = start;
        for i in 1..720_000 {
            let there = start + block * i;
            let now = asked.max(there) + Duration::from_micros(30);
            pace.heard(480, asked, now);
            assert_eq!(pace.hold(now), Duration::ZERO, "block {i}");
            asked = if i == 360_000 { now + Duration::from_millis(400) } else { now };
        }
        // A file gives everything at once.
        let mut pace = new();
        for _ in 0..300 {
            pace.heard(480, start, start + Duration::from_micros(30));
        }
        assert_eq!(pace.hold(start + Duration::from_millis(500)), Duration::from_millis(1500));
    }

    #[test]
    fn every_format_gives_the_same_samples() {
        let wanted = [0, 1, -1, 0x7f_ffff, -0x80_0000, 0x12_3456];
        let all = |format, bytes: Vec<u8>| {
            let mut sound = Vec::new();
            convert(format, &bytes, &mut sound);
            sound
        };
        let words = |f: fn(i32) -> i32| wanted.iter().flat_map(|&x| f(x).to_ne_bytes()).collect::<Vec<_>>();
        assert_eq!(all(Format::s32(), words(|x| x << 8 | 0x5a)), wanted);
        // The upper byte of this format may hold anything.
        assert_eq!(all(Format::s24(), words(|x| x & 0xff_ffff | 0x5a00_0000)), wanted);
        #[cfg(target_endian = "little")]
        assert_eq!(
            all(Format::s24_3(), wanted.iter().flat_map(|x| x.to_le_bytes()[..3].to_vec()).collect()),
            wanted
        );
        let short = [0_i16, 1, -1, i16::MAX, i16::MIN].iter().flat_map(|x| x.to_ne_bytes()).collect();
        assert_eq!(all(Format::s16(), short), [0, 256, -256, 0x7f_ff00, -0x80_0000]);
    }
}
