//! Streams a long mono PCM16 WAV in short pieces, cut at quiet points.

use anyhow::{bail, Context, Result};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// The cut is searched in this last part of a full piece.
const CUT_SEARCH_SECS: usize = 10;

#[derive(Debug, Clone)]
pub struct WavChunk {
    /// Position of the first sample in the file.
    pub start_ms: u64,
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

/// Holds at most one piece of the file in memory.
#[derive(Debug)]
pub struct WavChunkReader {
    reader: BufReader<File>,
    sample_rate: u32,
    max_chunk_samples: usize,
    /// Samples that are still in the file.
    unread_samples: u64,
    /// Samples read from the file but not returned yet.
    pending: Vec<f32>,
    /// File position of `pending[0]`.
    position: u64,
}

impl WavChunkReader {
    pub fn open(path: &Path, max_chunk_secs: u32) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("Failed to open WAV file {path:?}"))?;
        let file_len = file.metadata()?.len();
        let mut reader = BufReader::new(file);

        let mut riff = [0u8; 12];
        reader.read_exact(&mut riff).context("Invalid WAV header")?;
        if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
            bail!("Invalid WAV header");
        }

        let mut sample_rate = None;
        loop {
            let mut head = [0u8; 8];
            reader
                .read_exact(&mut head)
                .context("WAV file missing 'data' chunk")?;
            let size = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
            let payload_start = reader.stream_position()?;
            match &head[0..4] {
                b"fmt " => {
                    let mut fmt = [0u8; 16];
                    reader
                        .read_exact(&mut fmt)
                        .context("WAV file missing valid 'fmt ' chunk")?;
                    sample_rate = Some(parse_mono_pcm16_rate(&fmt)?);
                }
                b"data" => {
                    let sample_rate = sample_rate.context("WAV file missing valid 'fmt ' chunk")?;
                    let data_len = size.min(file_len.saturating_sub(payload_start));
                    return Ok(Self {
                        reader,
                        sample_rate,
                        max_chunk_samples: sample_rate as usize * max_chunk_secs.max(1) as usize,
                        unread_samples: data_len / 2,
                        pending: Vec::new(),
                        position: 0,
                    });
                }
                _ => {}
            }
            // Chunks are padded to an even length.
            reader.seek(SeekFrom::Start(payload_start + size + size % 2))?;
        }
    }

    /// Fills `pending` up to one full piece.
    fn fill(&mut self) -> Result<()> {
        let missing = (self.max_chunk_samples - self.pending.len()) as u64;
        let count = missing.min(self.unread_samples) as usize;
        let mut bytes = vec![0u8; count * 2];
        self.reader
            .read_exact(&mut bytes)
            .context("WAV file ended unexpectedly")?;
        self.unread_samples -= count as u64;
        self.pending.extend(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0),
        );
        Ok(())
    }
}

impl Iterator for WavChunkReader {
    type Item = Result<WavChunk>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Err(err) = self.fill() {
            // Nothing sensible can follow a read error.
            self.unread_samples = 0;
            self.pending.clear();
            return Some(Err(err));
        }
        if self.pending.is_empty() {
            return None;
        }
        let cut = if self.unread_samples == 0 {
            self.pending.len()
        } else {
            quietest_cut(&self.pending, self.sample_rate as usize)
        };
        let rest = self.pending.split_off(cut);
        let samples = std::mem::replace(&mut self.pending, rest);
        let start_ms = self.position * 1000 / u64::from(self.sample_rate);
        self.position += cut as u64;
        Some(Ok(WavChunk {
            start_ms,
            sample_rate: self.sample_rate,
            samples,
        }))
    }
}

fn parse_mono_pcm16_rate(fmt: &[u8; 16]) -> Result<u32> {
    let format = u16::from_le_bytes([fmt[0], fmt[1]]);
    let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
    let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
    if format != 1 || bits != 16 || channels != 1 {
        bail!("Unsupported WAV format: format={format}, bits={bits}, channels={channels} (expected 16-bit PCM mono)");
    }
    if !(1_000..=384_000).contains(&sample_rate) {
        bail!("Invalid WAV sample rate: {sample_rate}");
    }
    Ok(sample_rate)
}

/// Index of the quietest point in the last 10 s (at most the second half) of a full piece.
fn quietest_cut(samples: &[f32], sample_rate: usize) -> usize {
    let window = (sample_rate / 5).max(1); // 200 ms
    let step = (sample_rate / 50).max(1); // 20 ms
    let search_start = samples
        .len()
        .saturating_sub(CUT_SEARCH_SECS * sample_rate)
        .max(samples.len() / 2);
    let mut quietest = (f32::INFINITY, samples.len());
    let mut start = search_start;
    while start + window <= samples.len() {
        let energy: f32 = samples[start..start + window].iter().map(|s| s * s).sum();
        if energy < quietest.0 {
            quietest = (energy, start + window / 2);
        }
        start += step;
    }
    quietest.1.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write_wav_pcm16;

    struct TempWav(std::path::PathBuf);

    impl TempWav {
        fn new() -> Self {
            Self(
                std::env::temp_dir()
                    .join(format!("bt_chunks_{}.wav", uuid::Uuid::new_v4().simple())),
            )
        }

        fn with_samples(samples: &[f32]) -> Self {
            let wav = Self::new();
            write_wav_pcm16(&wav.0, RATE, samples).unwrap();
            wav
        }

        fn with_bytes(bytes: &[u8]) -> Self {
            let wav = Self::new();
            std::fs::write(&wav.0, bytes).unwrap();
            wav
        }
    }

    impl Drop for TempWav {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    const RATE: u32 = 16_000;

    fn tone(ms: usize) -> Vec<f32> {
        (0..ms * RATE as usize / 1000)
            .map(|i| 0.3 * (i as f32 * 0.08).sin())
            .collect()
    }

    fn chunks(wav: &TempWav) -> Vec<WavChunk> {
        WavChunkReader::open(&wav.0, 60)
            .unwrap()
            .collect::<Result<Vec<_>>>()
            .unwrap()
    }

    /// `extra` goes between the `fmt ` and the `data` chunk.
    fn wav_bytes(channels: u16, extra: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(channels.to_le_bytes());
        out.extend(RATE.to_le_bytes());
        out.extend((RATE * 2 * u32::from(channels)).to_le_bytes());
        out.extend((2 * channels).to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(extra);
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    #[test]
    fn long_file_is_split_without_losing_or_repeating_samples() {
        // A ramp, so a lost or repeated sample shows up in the comparison.
        let samples: Vec<f32> = (0..150 * RATE as usize)
            .map(|i| ((i % 20_011) as f32 / 20_011.0) - 0.5)
            .collect();
        let wav = TempWav::with_samples(&samples);
        let (_, whole_file) = crate::read_wav_pcm16(&wav.0).unwrap();

        let chunks = chunks(&wav);
        assert!(chunks.len() >= 3);
        let mut joined = Vec::new();
        for chunk in &chunks {
            assert!(!chunk.samples.is_empty());
            assert!(chunk.samples.len() <= 60 * RATE as usize);
            assert_eq!(chunk.sample_rate, RATE);
            assert_eq!(chunk.start_ms, joined.len() as u64 * 1000 / 16_000);
            joined.extend_from_slice(&chunk.samples);
        }
        assert!(joined == whole_file);
    }

    #[test]
    fn pause_near_the_limit_becomes_the_cut() {
        let mut samples = tone(55_000);
        samples.extend(vec![0.0; RATE as usize]);
        samples.extend(tone(34_000));
        let chunks = chunks(&TempWav::with_samples(&samples));
        assert_eq!(chunks.len(), 2);
        assert!((55_000..=56_000).contains(&chunks[1].start_ms));
    }

    #[test]
    fn silence_only_still_advances_and_ends() {
        let chunks = chunks(&TempWav::with_samples(&vec![0.0; 130 * RATE as usize]));
        let total: usize = chunks.iter().map(|c| c.samples.len()).sum();
        assert_eq!(total, 130 * RATE as usize);
        assert!(chunks.len() <= 3);
    }

    #[test]
    fn very_short_file_is_one_chunk() {
        let chunks = chunks(&TempWav::with_samples(&tone(400)));
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].start_ms, 0);
        assert_eq!(chunks[0].samples.len(), 6_400);
    }

    #[test]
    fn exactly_full_chunk_is_not_cut() {
        let chunks = chunks(&TempWav::with_samples(&tone(60_000)));
        assert_eq!(chunks.len(), 1);
    }

    #[test]
    fn header_without_samples_gives_no_chunk() {
        assert!(chunks(&TempWav::with_samples(&[])).is_empty());
    }

    #[test]
    fn odd_trailing_byte_is_ignored() {
        let wav = TempWav::with_bytes(&wav_bytes(1, &[], &[0, 64, 0, 64, 7]));
        let chunks = chunks(&wav);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].samples, vec![0.5, 0.5]);
    }

    #[test]
    fn data_size_beyond_the_file_end_is_clamped() {
        let mut bytes = wav_bytes(1, &[], &[0, 64, 0, 64]);
        bytes[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(chunks(&TempWav::with_bytes(&bytes))[0].samples.len(), 2);
    }

    #[test]
    fn list_chunk_before_the_data_is_skipped() {
        // Odd size: RIFF chunks are padded to an even length.
        let wav = TempWav::with_bytes(&wav_bytes(1, b"LIST\x05\0\0\0INFO!\0", &[0, 64]));
        assert_eq!(chunks(&wav)[0].samples, vec![0.5]);
    }

    #[test]
    fn stereo_and_other_files_are_rejected() {
        let stereo = TempWav::with_bytes(&wav_bytes(2, &[], &[0; 8]));
        let err = WavChunkReader::open(&stereo.0, 60).unwrap_err();
        assert!(err.to_string().contains("mono"), "{err}");
        let text = TempWav::with_bytes(b"just some text, but longer than a header would be");
        assert!(WavChunkReader::open(&text.0, 60).is_err());
    }
}
