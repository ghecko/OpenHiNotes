//! The recording on disk: a FLAC file, written as the meeting goes.
//!
//! FLAC keeps every sample and takes about half the room of a WAV file
//! (some 60 MB for an hour at 16 kHz). Each block of audio is a frame that
//! stands on its own, so a file whose writing was cut short (the computer
//! went down mid-meeting) still plays up to that point. The header is written
//! first with the length left open, and once more at the end with the length
//! and the checksum of the audio.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use flacenc::bitsink::ByteSink;
use flacenc::component::{BitRepr, Stream};
use flacenc::error::{Verified, Verify};
use flacenc::source::{Context, Fill, FrameBuf};

use super::RATE;

/// Samples per frame and channel: a quarter of a second
pub const BLOCK: usize = 4096;
const BITS: usize = 16;

pub struct FlacWriter {
    file: File,
    channels: usize,
    config: Verified<flacenc::config::Encoder>,
    /// Only its header is used: the frames go straight to the file
    stream: Stream,
    /// Counts the samples and computes their MD5, as FLAC wants it
    context: Context,
    buffer: FrameBuf,
    /// Samples waiting for a full block
    pending: Vec<i32>,
    frames: usize,
    /// Smallest and largest frame written, in bytes
    frame_sizes: Option<(usize, usize)>,
    sink: ByteSink,
}

fn failed(what: &str, error: impl std::fmt::Debug) -> String {
    format!("Could not {what}: {error:?}")
}

impl FlacWriter {
    /// Create (or replace) `path` and write a header that already plays.
    pub fn create(path: &Path, channels: usize) -> Result<Self, String> {
        let config = flacenc::config::Encoder::default()
            .into_verified()
            .map_err(|(_, error)| failed("set up the encoder", error))?;
        let mut stream = Stream::new(RATE as usize, channels, BITS)
            .map_err(|e| failed("set up the encoder", e))?;
        stream
            .stream_info_mut()
            .set_block_sizes(BLOCK, BLOCK)
            .map_err(|e| failed("set up the encoder", e))?;
        let file =
            File::create(path).map_err(|e| format!("Could not create {}: {e}", path.display()))?;
        let mut writer = Self {
            file,
            channels,
            config,
            stream,
            context: Context::new(BITS, channels),
            buffer: FrameBuf::with_size(channels, BLOCK)
                .map_err(|e| failed("set up the encoder", e))?,
            pending: Vec::with_capacity(2 * BLOCK * channels),
            frames: 0,
            frame_sizes: None,
            sink: ByteSink::new(),
        };
        writer.write_header()?;
        Ok(writer)
    }

    fn write_header(&mut self) -> Result<(), String> {
        self.sink.clear();
        self.stream
            .write(&mut self.sink)
            .map_err(|e| failed("write the header of the recording", e))?;
        self.file
            .seek(SeekFrom::Start(0))
            .and_then(|_| self.file.write_all(self.sink.as_slice()))
            .map_err(|e| format!("Could not write the recording: {e}"))
    }

    /// Samples written so far on each channel, counting the ones waiting for
    /// a full block
    pub fn samples(&self) -> u64 {
        (self.frames * BLOCK + self.pending.len() / self.channels) as u64
    }

    /// Add 16-bit samples, one for each channel in turn. Full blocks go to the
    /// file right away.
    pub fn write(&mut self, samples: &[i32]) -> Result<(), String> {
        debug_assert_eq!(samples.len() % self.channels, 0);
        self.pending.extend_from_slice(samples);
        let size = BLOCK * self.channels;
        let mut done = 0;
        while self.pending.len() - done >= size {
            let block: Vec<i32> = self.pending[done..done + size].to_vec();
            self.write_frame(&block)?;
            done += size;
        }
        self.pending.drain(..done);
        Ok(())
    }

    fn write_frame(&mut self, block: &[i32]) -> Result<(), String> {
        let size = block.len() / self.channels;
        if self.buffer.size() != size {
            self.buffer.resize(size);
        }
        self.buffer
            .fill_interleaved(block)
            .and_then(|()| self.context.fill_interleaved(block))
            .map_err(|e| failed("encode the recording", e))?;
        let frame = flacenc::encode_fixed_size_frame(
            &self.config,
            &self.buffer,
            self.frames,
            self.stream.stream_info(),
        )
        .map_err(|e| failed("encode the recording", e))?;
        self.sink.clear();
        frame
            .write(&mut self.sink)
            .map_err(|e| failed("encode the recording", e))?;
        let bytes = self.sink.as_slice();
        self.file
            .write_all(bytes)
            .map_err(|e| format!("Could not write the recording: {e}"))?;
        let written = bytes.len();
        self.frame_sizes = Some(match self.frame_sizes {
            Some((min, max)) => (min.min(written), max.max(written)),
            None => (written, written),
        });
        if size == BLOCK {
            self.frames += 1;
        }
        Ok(())
    }

    /// Write what is left, then the header with the final length. Returns the
    /// number of samples on each channel.
    pub fn finish(mut self) -> Result<u64, String> {
        let total = self.samples();
        if !self.pending.is_empty() {
            // The last frame of a FLAC file may be shorter than the others
            let rest = std::mem::take(&mut self.pending);
            self.write_frame(&rest)?;
        }
        let digest = self.context.md5_digest();
        let info = self.stream.stream_info_mut();
        info.set_total_samples(total as usize);
        info.set_md5_digest(&digest);
        if let Some((min, max)) = self.frame_sizes {
            info.set_frame_sizes(min, max)
                .map_err(|e| failed("finish the recording", e))?;
        }
        self.write_header()?;
        self.file
            .sync_all()
            .map_err(|e| format!("Could not write the recording: {e}"))?;
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ohn-flac-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("meeting.flac")
    }

    fn tone(samples: usize) -> Vec<i32> {
        (0..samples)
            .map(|i| (8_000.0 * (i as f32 * 0.05).sin()) as i32)
            .collect()
    }

    /// Total samples as the header gives them (36 bits, after the 20 of the
    /// rate, the 3 of the channels and the 5 of the sample size)
    fn header(bytes: &[u8]) -> (u32, u64, [u8; 16]) {
        assert_eq!(&bytes[..4], b"fLaC");
        assert_eq!(bytes[4] & 0x7f, 0, "the first block is STREAMINFO");
        let info = &bytes[8..42];
        let rate =
            (u32::from(info[10]) << 12) | (u32::from(info[11]) << 4) | (u32::from(info[12]) >> 4);
        let total = (u64::from(info[13] & 0x0f) << 32)
            | u64::from(u32::from_be_bytes([info[14], info[15], info[16], info[17]]));
        (rate, total, info[18..34].try_into().unwrap())
    }

    #[test]
    fn the_file_says_how_long_it_is_and_is_smaller_than_the_samples() {
        let path = temp("length");
        let samples = tone(5 * RATE as usize + 123);
        let mut writer = FlacWriter::create(&path, 1).unwrap();
        // As the mixer hands it over: a tenth of a second at a time
        for chunk in samples.chunks(1_600) {
            writer.write(chunk).unwrap();
        }
        assert_eq!(writer.samples(), samples.len() as u64);
        assert_eq!(writer.finish().unwrap(), samples.len() as u64);

        let bytes = std::fs::read(&path).unwrap();
        let (rate, total, md5) = header(&bytes);
        assert_eq!(rate, RATE);
        assert_eq!(total, samples.len() as u64);
        assert_ne!(md5, [0; 16], "the checksum of the audio is there");
        assert!(bytes.len() < samples.len() * 2, "{} bytes", bytes.len());
        // Every frame starts with the sync code of a fixed-block stream
        assert_eq!(&bytes[42..44], &[0xff, 0xf8]);
    }

    #[test]
    fn a_recording_cut_short_still_has_a_header_and_whole_frames() {
        let path = temp("cut");
        let mut writer = FlacWriter::create(&path, 1).unwrap();
        writer.write(&tone(3 * BLOCK + 500)).unwrap();
        // No finish(): the app was killed
        drop(writer);
        let bytes = std::fs::read(&path).unwrap();
        let (rate, total, _) = header(&bytes);
        assert_eq!((rate, total), (RATE, 0), "length left open");
        let frames = bytes
            .windows(2)
            .skip(42)
            .filter(|w| w == &[0xff, 0xf8])
            .count();
        assert!(frames >= 3, "{frames} frames on disk");
    }

    #[test]
    fn an_empty_recording_is_a_valid_empty_file() {
        let path = temp("empty");
        let writer = FlacWriter::create(&path, 1).unwrap();
        assert_eq!(writer.finish().unwrap(), 0);
        let (_, total, _) = header(&std::fs::read(&path).unwrap());
        assert_eq!(total, 0);
    }
}
