//! One mono 24-bit WAV file. It can be opened at any moment of its recording,
//! because its header is renewed while it grows.
use std::{
    fs::{File, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    path::Path,
};

const BEXT: usize = 602;
/// Everything before the first sample.
pub(super) const HEADER: u64 = 12 + 8 + BEXT as u64 + 8 + 16 + 8;
/// The sizes in a WAV file have 32 bits, and an odd one is filled up.
pub(super) const LONGEST: u64 = (u32::MAX as u64 - HEADER - 1) / 3;

/// Where the files go. Tests use a slow one and a full one.
pub(super) trait Disk: Send {
    fn create(&self, path: &Path) -> io::Result<Box<dyn Media>>;
    /// Bytes that this user can still write.
    fn free(&self, folder: &Path) -> io::Result<u64>;
}

pub(super) trait Media: Write + Seek + Send {
    fn sync(&mut self) -> io::Result<()>;
    fn cut(&mut self, length: u64) -> io::Result<()>;
}

impl Media for File {
    fn sync(&mut self) -> io::Result<()> {
        self.sync_data()
    }
    fn cut(&mut self, length: u64) -> io::Result<()> {
        self.set_len(length)
    }
}

pub(super) struct RealDisk;

impl Disk for RealDisk {
    fn create(&self, path: &Path) -> io::Result<Box<dyn Media>> {
        Ok(Box::new(OpenOptions::new().write(true).create_new(true).open(path)?))
    }
    fn free(&self, folder: &Path) -> io::Result<u64> {
        let disk = rustix::fs::statvfs(folder)?;
        Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
    }
}

/// The part of the header that recording programs read to place the file.
pub(super) struct Origin<'a> {
    pub description: &'a str,
    /// As in `2026-12-23T14:40:00Z`.
    pub started: &'a str,
    /// Samples since midnight, or since whatever a project calls its beginning.
    pub reference: u64,
}

fn text(head: &mut Vec<u8>, text: &str, length: usize) {
    let plain = text.chars().map(|c| if c == ' ' || c.is_ascii_graphic() { c as u8 } else { b'?' });
    let end = head.len() + length;
    head.extend(plain.take(length));
    head.resize(end, 0);
}

fn header(rate: u32, origin: &Origin) -> Vec<u8> {
    let mut head = Vec::with_capacity(HEADER as usize);
    head.extend(b"RIFF\0\0\0\0WAVEbext");
    head.extend((BEXT as u32).to_le_bytes());
    let start = head.len();
    text(&mut head, origin.description, 256);
    text(&mut head, "VS Studio", 32);
    text(&mut head, "", 32);
    text(&mut head, origin.started.get(..10).unwrap_or_default(), 10);
    text(&mut head, origin.started.get(11..19).unwrap_or_default(), 8);
    // The low half first, then the high one: the same as 64 bits.
    head.extend(origin.reference.to_le_bytes());
    head.extend(1_u16.to_le_bytes());
    head.resize(start + BEXT, 0);
    head.extend(b"fmt \x10\0\0\0");
    head.extend(1_u16.to_le_bytes());
    head.extend(1_u16.to_le_bytes());
    head.extend(rate.to_le_bytes());
    head.extend((rate * 3).to_le_bytes());
    head.extend(3_u16.to_le_bytes());
    head.extend(24_u16.to_le_bytes());
    head.extend(b"data\0\0\0\0");
    head
}

pub(super) struct Wave {
    media: Box<dyn Media>,
    bytes: Vec<u8>,
}

impl Wave {
    pub fn create(mut media: Box<dyn Media>, rate: u32, origin: &Origin) -> io::Result<Self> {
        media.write_all(&header(rate, origin))?;
        let mut wave = Self { media, bytes: Vec::new() };
        wave.sizes(0)?;
        Ok(wave)
    }

    /// Samples of 24 bits.
    pub fn write(&mut self, samples: impl Iterator<Item = i32>) -> io::Result<()> {
        self.bytes.clear();
        for sample in samples {
            let [low, middle, high, _] = sample.to_le_bytes();
            self.bytes.extend([low, middle, high]);
        }
        self.media.write_all(&self.bytes)
    }

    /// Makes the file good for this many frames, whatever happens next. The
    /// header never claims more than has reached the disk. An odd last frame
    /// waits, because the byte that fills the file up is not there yet.
    pub fn renew(&mut self, frames: u64) -> io::Result<()> {
        self.media.sync()?;
        self.sizes(frames - frames % 2)
    }

    /// The same for the last time. What follows these frames is cut off.
    pub fn close(&mut self, frames: u64) -> io::Result<()> {
        let end = HEADER + frames * 3;
        self.media.cut(end)?;
        if end % 2 == 1 {
            self.media.seek(SeekFrom::Start(end))?;
            self.media.write_all(&[0])?;
        }
        self.media.sync()?;
        self.sizes(frames)?;
        self.media.sync()
    }

    fn sizes(&mut self, frames: u64) -> io::Result<()> {
        // `LONGEST` keeps both within 32 bits.
        let data = (frames * 3) as u32;
        let all = HEADER as u32 - 8 + data + data % 2;
        self.media.seek(SeekFrom::Start(4))?;
        self.media.write_all(&all.to_le_bytes())?;
        self.media.seek(SeekFrom::Start(HEADER - 4))?;
        self.media.write_all(&data.to_le_bytes())?;
        self.media.seek(SeekFrom::End(0)).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::testing::Folder;
    use std::fs;

    const ORIGIN: Origin =
        Origin { description: "Jungle, take 4", started: "2026-12-23T14:40:09Z", reference: 0x1_2345_6789 };

    fn samples(path: &Path) -> Vec<i32> {
        let reader = hound::WavReader::open(path).unwrap();
        assert_eq!((reader.spec().channels, reader.spec().bits_per_sample), (1, 24));
        reader.into_samples::<i32>().map(Result::unwrap).collect()
    }

    #[test]
    fn the_header_is_what_the_format_says() {
        let folder = Folder::new("header");
        let path = folder.join("a.wav");
        let mut wave = Wave::create(RealDisk.create(&path).unwrap(), 44100, &ORIGIN).unwrap();
        wave.write([1, -1, 0x7f_ffff].into_iter()).unwrap();
        wave.close(3).unwrap();
        let file = fs::read(&path).unwrap();
        // 654 of header, 9 of samples and one to make them even.
        assert_eq!(file.len(), 664);
        assert_eq!(file[..20], *b"RIFF\x90\x02\0\0WAVEbext\x5a\x02\0\0");
        assert_eq!(file[20..35], *b"Jungle, take 4\0");
        assert_eq!(file[276..286], *b"VS Studio\0");
        assert_eq!(file[340..358], *b"2026-12-2314:40:09");
        assert_eq!(file[358..368], [0x89, 0x67, 0x45, 0x23, 1, 0, 0, 0, 1, 0]);
        assert!(file[368..622].iter().all(|b| *b == 0));
        assert_eq!(file[622..638], *b"fmt \x10\0\0\0\x01\0\x01\0\x44\xac\0\0");
        assert_eq!(file[638..654], *b"\xcc\x04\x02\0\x03\0\x18\0data\x09\0\0\0");
        assert_eq!(file[654..], [1, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f, 0]);
        assert_eq!(samples(&path), [1, -1, 0x7f_ffff]);
    }

    #[test]
    fn a_file_that_was_never_closed_opens_with_what_it_had() {
        let folder = Folder::new("unclosed");
        let path = folder.join("a.wav");
        let mut wave = Wave::create(RealDisk.create(&path).unwrap(), 48000, &ORIGIN).unwrap();
        assert_eq!(samples(&path), [0; 0]);
        wave.write(0..5).unwrap();
        wave.renew(5).unwrap();
        // Five frames would need a byte to fill up, and it is not there yet.
        let file = fs::read(&path).unwrap();
        assert!(u32::from_le_bytes(file[4..8].try_into().unwrap()) as usize + 8 <= file.len());
        assert_eq!(samples(&path), [0, 1, 2, 3]);
        wave.write(5..9).unwrap();
        wave.renew(8).unwrap();
        wave.write(9..12).unwrap();
        drop(wave);
        assert_eq!(samples(&path), [0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn closing_cuts_what_other_channels_do_not_have() {
        let folder = Folder::new("cut");
        let path = folder.join("a.wav");
        let mut wave = Wave::create(RealDisk.create(&path).unwrap(), 48000, &ORIGIN).unwrap();
        wave.write(0..9).unwrap();
        wave.close(4).unwrap();
        assert_eq!(samples(&path), [0, 1, 2, 3]);
        assert_eq!(fs::metadata(&path).unwrap().len(), HEADER + 12);
    }

    #[test]
    fn an_existing_file_is_never_opened() {
        let folder = Folder::new("existing");
        let path = folder.join("a.wav");
        fs::write(&path, "mine").unwrap();
        assert_eq!(RealDisk.create(&path).err().unwrap().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"mine");
    }

    #[test]
    fn the_longest_file_fits_its_header() {
        // With the byte that fills it up.
        assert!(HEADER + LONGEST * 3 < u64::from(u32::MAX));
        assert!(HEADER - 8 + LONGEST * 3 < u64::from(u32::MAX));
    }
}
