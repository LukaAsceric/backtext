//! Result of turning an audio or video file into a WAV for transcription.

use anyhow::{bail, Result};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const UNSUPPORTED_FORMAT: &str = "Dieses Format wird hier nicht unterstützt.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaConversion {
    pub duration_ms: u64,
}

/// Reads the answer of the sensor's `convert-media`:
/// `{"ok": true, "duration_ms": …}` or `{"ok": false, "error": "…"}`.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn parse_media_conversion(stdout: &[u8]) -> Result<MediaConversion> {
    let answer: serde_json::Value = serde_json::from_slice(stdout).unwrap_or_default();
    match (answer["ok"].as_bool(), answer["duration_ms"].as_u64()) {
        (Some(true), Some(duration_ms)) => Ok(MediaConversion { duration_ms }),
        _ => bail!(
            "{}",
            answer["error"]
                .as_str()
                .unwrap_or("Die Datei konnte nicht umgewandelt werden.")
        ),
    }
}

pub(crate) fn copy_pcm16_wav(input: &Path, output: &Path) -> Result<MediaConversion> {
    let Some(duration_ms) = pcm16_wav_duration_ms(input)? else {
        bail!(UNSUPPORTED_FORMAT);
    };
    std::fs::copy(input, output)?;
    Ok(MediaConversion { duration_ms })
}

/// `None` when the file is not a complete PCM16 WAV.
fn pcm16_wav_duration_ms(path: &Path) -> Result<Option<u64>> {
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    let mut riff = [0u8; 12];
    if reader.read_exact(&mut riff).is_err() || &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return Ok(None);
    }
    let mut bytes_per_sec = None;
    let mut head = [0u8; 8];
    while reader.read_exact(&mut head).is_ok() {
        let size = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
        let payload_start = reader.stream_position()?;
        if &head[0..4] == b"fmt " {
            let mut fmt = [0u8; 16];
            if reader.read_exact(&mut fmt).is_err() {
                return Ok(None);
            }
            let format = u16::from_le_bytes([fmt[0], fmt[1]]);
            let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
            let rate = u64::from(u32::from_le_bytes([fmt[8], fmt[9], fmt[10], fmt[11]]));
            if format != 1 || bits != 16 || rate == 0 {
                return Ok(None);
            }
            bytes_per_sec = Some(rate);
        } else if &head[0..4] == b"data" {
            let data_len = size.min(file_len.saturating_sub(payload_start));
            return Ok(bytes_per_sec.map(|rate| data_len * 1000 / rate));
        }
        reader.seek(SeekFrom::Start(payload_start + size + size % 2))?;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PlatformSensors, SimulatorPlatformSensors};

    #[test]
    fn sensor_answer_becomes_duration_or_error_message() {
        let ok = parse_media_conversion(br#"{"ok":true,"duration_ms":1500}"#).unwrap();
        assert_eq!(ok.duration_ms, 1500);

        let refused = parse_media_conversion(
            "{\"ok\":false,\"error\":\"Die Datei hat keine Tonspur.\"}".as_bytes(),
        );
        assert_eq!(
            refused.unwrap_err().to_string(),
            "Die Datei hat keine Tonspur."
        );
        assert!(parse_media_conversion(b"").is_err());
        assert!(parse_media_conversion(br#"{"ok":true}"#).is_err());
    }

    #[tokio::test]
    async fn without_native_converter_only_pcm16_wav_is_accepted() {
        let dir = std::env::temp_dir().join(format!("bt_media_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sensors = SimulatorPlatformSensors::new();

        let wav = dir.join("in.wav");
        assert!(sensors
            .record_mic_wav(&wav.display().to_string(), 2)
            .await
            .unwrap());
        let out = dir.join("out.wav");
        let converted = sensors.convert_media_to_wav(&wav, &out).await.unwrap();
        assert_eq!(converted.duration_ms, 2_000);
        assert_eq!(std::fs::read(&wav).unwrap(), std::fs::read(&out).unwrap());

        let text = dir.join("text.mp3");
        std::fs::write(&text, "not audio").unwrap();
        let refused = dir.join("refused.wav");
        let err = sensors
            .convert_media_to_wav(&text, &refused)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), UNSUPPORTED_FORMAT);
        assert!(!refused.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
