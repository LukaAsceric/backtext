use anyhow::{bail, Context, Result};
use backtext_core::{l2_normalize, EMBEDDING_DIM};
use std::f32::consts::PI;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct SpeechSpan {
    pub start_ms: u64,
    pub end_ms: u64,
    pub start_sample: usize,
    pub end_sample: usize,
    pub avg_rms: f32,
}

const MAX_WAV_BYTES: u64 = 512 * 1024 * 1024;

/// Reads a standard 16-bit PCM WAV file into normalized `f32` samples in `[-1.0, 1.0]`
/// alongside its sample rate.
pub fn read_wav_pcm16(path: impl AsRef<Path>) -> Result<(u32, Vec<f32>)> {
    let meta = std::fs::metadata(path.as_ref())
        .with_context(|| format!("Failed to stat WAV file {:?}", path.as_ref()))?;
    if meta.len() > MAX_WAV_BYTES {
        bail!(
            "WAV file exceeds 512 MiB safety limit ({} bytes)",
            meta.len()
        );
    }
    let bytes = std::fs::read(path.as_ref())
        .with_context(|| format!("Failed to read WAV file {:?}", path.as_ref()))?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        bail!("Invalid WAV header");
    }

    let mut pos = 12_usize;
    let mut fmt_found = false;
    let mut audio_format = 1_u16;
    let mut sample_rate = 16_000_u32;
    let mut channels = 1_u16;
    let mut bits_per_sample = 16_u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos.saturating_add(8) <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let payload_start = pos + 8;
        let payload_end = payload_start
            .checked_add(size)
            .unwrap_or(bytes.len())
            .min(bytes.len());
        if id == b"fmt " && payload_end.saturating_sub(payload_start) >= 16 {
            fmt_found = true;
            audio_format = u16::from_le_bytes([bytes[payload_start], bytes[payload_start + 1]]);
            channels = u16::from_le_bytes([bytes[payload_start + 2], bytes[payload_start + 3]]);
            sample_rate = u32::from_le_bytes([
                bytes[payload_start + 4],
                bytes[payload_start + 5],
                bytes[payload_start + 6],
                bytes[payload_start + 7],
            ]);
            bits_per_sample =
                u16::from_le_bytes([bytes[payload_start + 14], bytes[payload_start + 15]]);
        } else if id == b"data" {
            data_slice = Some(&bytes[payload_start..payload_end]);
            break;
        }
        let next_pos = payload_end.saturating_add(size % 2);
        if next_pos <= pos {
            break;
        }
        pos = next_pos;
    }

    if !fmt_found {
        bail!("WAV file missing valid 'fmt ' chunk");
    }
    if audio_format != 1 || bits_per_sample != 16 {
        bail!("Unsupported WAV format: audio_format={audio_format}, bits_per_sample={bits_per_sample} (expected 16-bit PCM)");
    }
    if channels == 0 || channels > 16 || !(1_000..=384_000).contains(&sample_rate) {
        bail!("Invalid WAV audio parameters: channels={channels}, sample_rate={sample_rate}");
    }

    let raw = data_slice.ok_or_else(|| anyhow::anyhow!("WAV file missing 'data' chunk"))?;
    let ch = channels as usize;
    let mut samples = Vec::with_capacity(raw.len() / (2 * ch));

    for frame in raw.chunks_exact(2 * ch) {
        let mut acc = 0.0_f32;
        for c in 0..ch {
            let s = i16::from_le_bytes([frame[c * 2], frame[c * 2 + 1]]);
            acc += (s as f32) / 32768.0;
        }
        samples.push(acc / (ch as f32));
    }

    Ok((sample_rate, samples))
}

/// Energy + Zero-Crossing Voice Activity Detection (VAD) returning contiguous speech utterances.
pub fn detect_speech_spans(
    samples: &[f32],
    sample_rate: u32,
    min_rms: f32,
    min_speech_ms: u64,
    hangover_ms: u64,
) -> Vec<SpeechSpan> {
    if samples.is_empty() || sample_rate == 0 {
        return Vec::new();
    }
    let frame_len = ((sample_rate as usize) * 20) / 1000; // 20 ms frames
    if frame_len == 0 {
        return Vec::new();
    }

    let mut spans = Vec::new();
    let mut active_start: Option<usize> = None;
    let mut last_voiced_end: usize = 0;
    let mut rms_sum = 0.0_f32;
    let mut rms_frames = 0_usize;

    let hangover_samples = ((sample_rate as usize) * (hangover_ms as usize)) / 1000;

    for (idx, chunk) in samples.chunks(frame_len).enumerate() {
        let start_s = idx * frame_len;
        let end_s = start_s + chunk.len();
        let energy: f32 = chunk.iter().map(|x| x * x).sum::<f32>() / (chunk.len() as f32);
        let rms = energy.sqrt();

        let mut zcr = 0_usize;
        for w in chunk.windows(2) {
            if (w[0] >= 0.0 && w[1] < 0.0) || (w[0] < 0.0 && w[1] >= 0.0) {
                zcr += 1;
            }
        }
        let zcr_ratio = (zcr as f32) / (chunk.len().max(1) as f32);
        let is_voiced = rms >= min_rms && zcr_ratio < 0.45;

        if is_voiced {
            if active_start.is_none() {
                active_start = Some(start_s);
                rms_sum = 0.0;
                rms_frames = 0;
            }
            last_voiced_end = end_s;
            rms_sum += rms;
            rms_frames += 1;
        } else if let Some(s0) = active_start {
            if end_s.saturating_sub(last_voiced_end) >= hangover_samples {
                let start_ms = (s0 as u64) * 1000 / (sample_rate as u64);
                let end_ms = (last_voiced_end as u64) * 1000 / (sample_rate as u64);
                if end_ms.saturating_sub(start_ms) >= min_speech_ms {
                    spans.push(SpeechSpan {
                        start_ms,
                        end_ms,
                        start_sample: s0,
                        end_sample: last_voiced_end,
                        avg_rms: rms_sum / (rms_frames.max(1) as f32),
                    });
                }
                active_start = None;
            }
        }
    }

    if let Some(s0) = active_start {
        let start_ms = (s0 as u64) * 1000 / (sample_rate as u64);
        let end_ms = (last_voiced_end as u64) * 1000 / (sample_rate as u64);
        if end_ms.saturating_sub(start_ms) >= min_speech_ms {
            spans.push(SpeechSpan {
                start_ms,
                end_ms,
                start_sample: s0,
                end_sample: last_voiced_end,
                avg_rms: rms_sum / (rms_frames.max(1) as f32),
            });
        }
    }

    spans
}

fn hz_to_mel(hz: f32) -> f32 {
    2595.0 * (1.0 + hz / 700.0).log10()
}

fn mel_to_hz(mel: f32) -> f32 {
    700.0 * (10.0_f32.powf(mel / 2595.0) - 1.0)
}

/// Goertzel single-frequency energy probe (fast pure-Rust filterbank evaluation).
fn goertzel_power(frame: &[f32], freq_hz: f32, sample_rate: f32) -> f32 {
    let n = frame.len() as f32;
    let k = (0.5 + (n * freq_hz) / sample_rate).floor();
    let omega = (2.0 * PI * k) / n;
    let coeff = 2.0 * omega.cos();
    let mut q1 = 0.0_f32;
    let mut q2 = 0.0_f32;
    for &sample in frame {
        let q0 = coeff * q1 - q2 + sample;
        q2 = q1;
        q1 = q0;
    }
    (q1 * q1 + q2 * q2 - q1 * q2 * coeff).max(1e-10)
}

/// Estimates pitch fundamental frequency (F0 in 70–420 Hz) and periodicity strength via
/// lag-normalized autocorrelation with octave-error resistance.
fn estimate_pitch_hz_and_voicing(frame: &[f32], sample_rate: u32) -> (f32, f32) {
    let min_lag = (sample_rate / 420).max(16) as usize;
    let max_lag = ((sample_rate / 70) as usize).min(frame.len() / 2);
    if max_lag <= min_lag + 2 {
        return (0.0, 0.0);
    }

    let mut corrs = Vec::with_capacity(max_lag - min_lag);
    let mut global_max = 0.0_f32;
    let mut global_best_lag = 0_usize;

    for lag in min_lag..max_lag {
        let len = frame.len() - lag;
        let mut num = 0.0_f32;
        let mut e1 = 0.0_f32;
        let mut e2 = 0.0_f32;
        for i in 0..len {
            let a = frame[i];
            let b = frame[i + lag];
            num += a * b;
            e1 += a * a;
            e2 += b * b;
        }
        let denom = (e1 * e2).sqrt().max(1e-8);
        let c = num / denom;
        corrs.push((lag, c));
        if c > global_max {
            global_max = c;
            global_best_lag = lag;
        }
    }

    if global_max < 0.28 || global_best_lag == 0 {
        return (0.0, global_max.max(0.0));
    }

    // Prefer the first strong local peak (>= 88% of global max) to avoid octave-halving (2*T0)
    let threshold = (global_max * 0.88).max(0.32);
    let mut chosen_lag = global_best_lag;
    for i in 1..corrs.len().saturating_sub(1) {
        let (lag, c) = corrs[i];
        if c >= threshold && c >= corrs[i - 1].1 && c >= corrs[i + 1].1 {
            chosen_lag = lag;
            break;
        }
    }

    ((sample_rate as f32) / (chosen_lag as f32), global_max)
}

/// Extracts a deterministic, L2-normalized **256-dim zero-mean acoustic speaker voiceprint**
/// directly from PCM audio using pre-emphasized 32-band Mel spectral shape & slopes,
/// CMN MFCCs (c1..c16) + mean-centered modulation, Gaussian-smoothed semitone log-F0
/// distribution, and vocal-tract timbre ratios — zero positive-orthant bias so distinct
/// speakers separate sharply even when sharing similar vocal ranges.
pub fn extract_acoustic_voiceprint_256(samples: &[f32], sample_rate: u32) -> Vec<f32> {
    let mut embedding = vec![0.0_f32; EMBEDDING_DIM];
    if samples.len() < 400 || sample_rate == 0 {
        return embedding;
    }

    const NUM_MELS: usize = 32;
    const NUM_MFCC: usize = 16; // c1..c16 (skip c0 energy DC)

    // Pre-emphasis (0.97) amplifies vocal-tract formants (F1–F4) over room rumble
    let mut pre = Vec::with_capacity(samples.len());
    pre.push(samples[0]);
    for i in 1..samples.len() {
        pre.push(samples[i] - 0.97 * samples[i - 1]);
    }

    let mel_lo = hz_to_mel(80.0);
    let mel_hi = hz_to_mel(((sample_rate as f32) * 0.45).min(7200.0));
    let mel_freqs: Vec<f32> = (0..NUM_MELS)
        .map(|m| {
            let frac = (m as f32) / ((NUM_MELS - 1) as f32);
            mel_to_hz(mel_lo + frac * (mel_hi - mel_lo))
        })
        .collect();

    let frame_len = ((sample_rate as usize) * 25) / 1000; // 25ms
    let base_hop = ((sample_rate as usize) * 15) / 1000; // 15ms
    if frame_len < 64 || samples.len() < frame_len {
        return embedding;
    }

    // Stride uniformly across the entire utterance (not just the first 2.7s)
    let total_frames = ((samples.len() - frame_len) / base_hop.max(1)) + 1;
    let max_frames = 220_usize;
    let stride = (total_frames / max_frames).max(1);
    let hop_len = base_hop * stride;

    let hamming: Vec<f32> = (0..frame_len)
        .map(|i| 0.54 - 0.46 * (2.0 * PI * (i as f32) / ((frame_len - 1) as f32)).cos())
        .collect();

    let mut mel_mean = [0.0_f32; NUM_MELS];
    let mut mfcc_mean = [0.0_f32; NUM_MFCC];
    let mut mfcc_sq = [0.0_f32; NUM_MFCC];
    let mut pitch_bins = [0.0_f32; 32];
    let mut log_f0_values: Vec<f32> = Vec::with_capacity(128);
    let mut spectral_centroid_sum = 0.0_f32;
    let mut speech_frames = 0_usize;

    let log_f0_min = 70.0_f32.log2();
    let log_f0_max = 420.0_f32.log2();
    let log_f0_span = log_f0_max - log_f0_min;

    let mut pos = 0_usize;
    while pos + frame_len <= samples.len() && speech_frames < max_frames {
        let raw_slice = &samples[pos..pos + frame_len];
        let pre_slice = &pre[pos..pos + frame_len];
        pos += hop_len;

        let rms = (raw_slice.iter().map(|x| x * x).sum::<f32>() / (frame_len as f32)).sqrt();
        if rms < 0.008 {
            continue;
        }

        // Pitch F0 from un-emphasized signal (fundamental energy is strongest before pre-emphasis)
        let (f0, voicing) = estimate_pitch_hz_and_voicing(raw_slice, sample_rate);
        let is_voiced = (70.0..=420.0).contains(&f0) && voicing >= 0.30;

        // Skip pure unvoiced fricatives/hiss when we already have voiced speech
        let mut zcr = 0_usize;
        for w in raw_slice.windows(2) {
            if (w[0] >= 0.0 && w[1] < 0.0) || (w[0] < 0.0 && w[1] >= 0.0) {
                zcr += 1;
            }
        }
        let zcr_ratio = (zcr as f32) / (frame_len as f32);
        if !is_voiced && zcr_ratio > 0.28 {
            continue;
        }

        let windowed: Vec<f32> = pre_slice.iter().zip(&hamming).map(|(s, w)| s * w).collect();

        // 1. 32-band Mel Log-Energies + Spectral Centroid
        let mut log_mels = [0.0_f32; NUM_MELS];
        let mut power_sum = 0.0_f32;
        let mut weighted_freq_sum = 0.0_f32;
        for (m, &freq) in mel_freqs.iter().enumerate() {
            let p = goertzel_power(&windowed, freq, sample_rate as f32);
            let lm = (p + 1e-6).ln();
            log_mels[m] = lm;
            mel_mean[m] += lm;
            let mag = p.sqrt();
            power_sum += mag;
            weighted_freq_sum += mag * freq;
        }
        if power_sum > 1e-6 {
            spectral_centroid_sum += (weighted_freq_sum / power_sum) / 4000.0;
        }

        // 2. DCT-II MFCCs c1..c16 (c0 omitted for loudness invariance)
        for k in 0..NUM_MFCC {
            let coeff_idx = (k + 1) as f32;
            let mut sum = 0.0_f32;
            for (m, &mel_val) in log_mels.iter().enumerate().take(NUM_MELS) {
                sum += mel_val * (PI * coeff_idx * ((m as f32) + 0.5) / (NUM_MELS as f32)).cos();
            }
            let val = sum / (NUM_MELS as f32).sqrt();
            mfcc_mean[k] += val;
            mfcc_sq[k] += val * val;
        }

        // 3. Soft Gaussian-smoothed semitone Log-Pitch (F0) Histogram
        if is_voiced {
            let lf0 = f0.log2();
            log_f0_values.push(lf0);
            let bin_pos = ((lf0 - log_f0_min) / log_f0_span) * 31.0;
            for (b, pitch_bin) in pitch_bins.iter_mut().enumerate() {
                let d = (b as f32) - bin_pos;
                let weight = (-0.5 * (d / 1.55).powi(2)).exp();
                *pitch_bin += weight;
            }
        }

        speech_frames += 1;
    }

    if speech_frames == 0 {
        return embedding;
    }
    let inv_n = 1.0 / (speech_frames as f32);

    // Helper: L2-normalize an individual feature slice in place and multiply by block weight
    let scale_block = |slice: &mut [f32], weight: f32| {
        let norm = slice.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 1e-6 {
            let s = weight / norm;
            for x in slice.iter_mut() {
                *x *= s;
            }
        }
    };

    // [0..16]: Liftered vocal-tract MFCCs (skip c0 loudness AND suppress c1 universal speech rolloff!)
    // Store c2..c16 in [0..15] and zero-centered c1 tilt deviation in [15]
    let mut mfcc_stds = [0.0_f32; NUM_MFCC];
    for k in 0..NUM_MFCC {
        let mu = mfcc_mean[k] * inv_n;
        let var = (mfcc_sq[k] * inv_n - mu * mu).max(0.0);
        mfcc_stds[k] = var.sqrt();
        if k >= 1 {
            // k=1..15 corresponds to cepstral coeffs c2..c16 (pure vocal-tract geometry!)
            let lifter = 1.0 + 0.35 * (PI * ((k + 1) as f32) / 14.0).sin();
            embedding[k - 1] = mu * lifter;
        }
    }
    scale_block(&mut embedding[0..16], 0.50);

    // [16..32]: Mean-centered MFCC modulation stds (zero DC positive bias)
    let std_dc: f32 = mfcc_stds.iter().sum::<f32>() / (NUM_MFCC as f32);
    for k in 0..NUM_MFCC {
        embedding[16 + k] = mfcc_stds[k] - std_dc;
    }
    scale_block(&mut embedding[16..32], 0.25);

    // Compute linearly detrended 32-band Mel formant residual:
    // Removes BOTH DC offset AND universal downward human speech spectral rolloff (a*m + b),
    // leaving pure speaker-specific vocal-tract resonances (F1, F2, F3, F4)!
    let mut mel_raw = [0.0_f32; NUM_MELS];
    let mut sum_m = 0.0_f32;
    let mut sum_y = 0.0_f32;
    let mut sum_mm = 0.0_f32;
    let mut sum_my = 0.0_f32;
    for m in 0..NUM_MELS {
        let y = mel_mean[m] * inv_n;
        let mf = m as f32;
        mel_raw[m] = y;
        sum_m += mf;
        sum_y += y;
        sum_mm += mf * mf;
        sum_my += mf * y;
    }
    let nf = NUM_MELS as f32;
    let denom = (nf * sum_mm - sum_m * sum_m).max(1e-6);
    let slope = (nf * sum_my - sum_m * sum_y) / denom;
    let intercept = (sum_y - slope * sum_m) / nf;

    let mut mel_detrended = [0.0_f32; NUM_MELS];
    for m in 0..NUM_MELS {
        mel_detrended[m] = mel_raw[m] - (intercept + slope * (m as f32));
        embedding[32 + m] = mel_detrended[m];
    }
    scale_block(&mut embedding[32..64], 0.42);

    // [64..96]: First-difference formant peak slopes on detrended Mel bands
    for m in 0..NUM_MELS {
        let next = mel_detrended[(m + 1).min(NUM_MELS - 1)];
        let prev = mel_detrended[m.saturating_sub(1)];
        embedding[64 + m] = next - prev;
    }
    scale_block(&mut embedding[64..96], 0.30);

    // [96..128]: Mean-centered Gaussian-smoothed semitone Log-F0 Pitch Distribution
    // Block-normalized to strong weight 0.62 so pitch register is NEVER drowned out by spectral tilt!
    let pitch_total: f32 = pitch_bins.iter().sum();
    if pitch_total > 1e-4 {
        let uniform = 1.0 / 32.0;
        for b in 0..32 {
            embedding[96 + b] = (pitch_bins[b] / pitch_total) - uniform;
        }
        scale_block(&mut embedding[96..128], 0.62);
    }

    // [128..144]: Zero-centered prosodic register & spectral-tilt/brightness descriptors
    if !log_f0_values.is_empty() {
        log_f0_values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mid_idx = log_f0_values.len() / 2;
        let p20_idx = log_f0_values.len() / 5;
        let p80_idx = (log_f0_values.len() * 4) / 5;
        let median_lf0 = log_f0_values[mid_idx];
        let iqr_lf0 = log_f0_values[p80_idx.min(log_f0_values.len() - 1)] - log_f0_values[p20_idx];
        let pitch_rel = (median_lf0 - 148.0_f32.log2()) * 2.4;
        embedding[128] = pitch_rel;
        embedding[129] = pitch_rel;
        embedding[130] = pitch_rel;
        embedding[131] = (iqr_lf0 - 0.22) * 1.4;
    }
    // Spectral tilt deviation (bright vs warm voice relative to typical speech slope ~ -0.18/band)
    let tilt_dev = (slope - (-0.18)) * 4.0;
    let centroid_rel = ((spectral_centroid_sum * inv_n) - 0.34) * 3.0;
    embedding[132] = tilt_dev;
    embedding[133] = tilt_dev;
    embedding[134] = centroid_rel;
    embedding[135] = centroid_rel;
    for j in 0..8 {
        embedding[136 + j] = mel_detrended[j * 4] - mel_detrended[(j * 4 + 12) % NUM_MELS];
    }
    scale_block(&mut embedding[128..144], 0.42);

    // [144..256]: Zero-mean pairwise detrended formant contrast fingerprint
    for i in 0..112 {
        let a = mel_detrended[i % NUM_MELS];
        let b = mel_detrended[(i * 7 + 5) % NUM_MELS];
        embedding[144 + i] = a - b;
    }
    scale_block(&mut embedding[144..256], 0.32);

    l2_normalize(&mut embedding);
    embedding
}

pub fn read_wav_and_spans(path: impl AsRef<Path>) -> Result<(u32, Vec<f32>, Vec<SpeechSpan>)> {
    let (sr, samples) = read_wav_pcm16(path)?;
    let spans = detect_speech_spans(&samples, sr, 0.012, 180, 260);
    Ok((sr, samples, spans))
}

/// Extracts an acoustic 256-dim speaker voiceprint for a specific `[start_ms..end_ms]`
/// utterance window inside a multi-speaker WAV chunk, enabling sub-chunk remote speaker
/// separation even when using local Whisper or single-channel remote audio.
pub fn extract_voiceprint_for_window(
    samples: &[f32],
    sample_rate: u32,
    start_ms: u64,
    end_ms: u64,
) -> Option<Vec<f32>> {
    if samples.is_empty() || sample_rate == 0 {
        return None;
    }
    let start_idx = ((start_ms as usize) * (sample_rate as usize)) / 1000;
    let mut end_idx = ((end_ms as usize) * (sample_rate as usize)) / 1000;
    let min_window = ((sample_rate as usize) * 400) / 1000;
    if end_idx <= start_idx || end_idx - start_idx < min_window {
        end_idx = start_idx + min_window;
    }
    let clamped_start = start_idx.min(samples.len());
    let clamped_end = end_idx.min(samples.len());
    if clamped_end.saturating_sub(clamped_start) < 400 {
        return None;
    }
    let vp = extract_acoustic_voiceprint_256(&samples[clamped_start..clamped_end], sample_rate);
    let norm_sq: f32 = vp.iter().map(|x| x * x).sum();
    if norm_sq > 0.1 {
        Some(vp)
    } else {
        None
    }
}

pub fn extract_voiceprint_from_wav(path: impl AsRef<Path>) -> Result<(Vec<f32>, Vec<SpeechSpan>)> {
    let (sr, samples, spans) = read_wav_and_spans(path)?;
    let vp = extract_acoustic_voiceprint_256(&samples, sr);
    Ok((vp, spans))
}

/// Writes normalized `[-1.0, 1.0]` f32 mono samples as a standard 16-bit PCM WAV file.
pub fn write_wav_pcm16(path: impl AsRef<Path>, sample_rate: u32, samples: &[f32]) -> Result<()> {
    let data_len = (samples.len() * 2) as u32;
    let riff_size = 36u32.saturating_add(data_len);
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, out)?;
    Ok(())
}

fn compute_envelope_rms(samples: &[f32], hop: usize) -> Vec<f32> {
    if samples.is_empty() || hop == 0 {
        return Vec::new();
    }
    let mut env = Vec::with_capacity(samples.len().div_ceil(hop));
    let mut idx = 0usize;
    while idx < samples.len() {
        let end = (idx + hop).min(samples.len());
        let n = (end - idx) as f32;
        let energy: f32 = samples[idx..end].iter().map(|x| x * x).sum();
        env.push((energy / n).sqrt());
        idx = end;
    }
    env
}

/// Pure-Rust Dual-Channel Acoustic Echo / Speaker-Bleed Gate (zero OS audio ducking).
/// Combines waveform cross-correlation (0–80ms) AND 20ms RMS envelope correlation across
/// ±160ms buffer-delivery jitter so loudspeaker bleed in reverberant rooms is suppressed
/// cleanly before Whisper runs while preserving genuine local self-speech.
/// Returns `(cleaned_mic_samples, has_remaining_self_speech)`.
pub fn suppress_speaker_echo_in_mic(
    mic_samples: &[f32],
    sys_samples: &[f32],
    sample_rate: u32,
) -> (Vec<f32>, bool) {
    if mic_samples.is_empty() || sample_rate == 0 {
        return (Vec::new(), false);
    }
    if sys_samples.is_empty() {
        let spans = detect_speech_spans(mic_samples, sample_rate, 0.014, 200, 260);
        return (mic_samples.to_vec(), !spans.is_empty());
    }

    let mut cleaned = mic_samples.to_vec();
    let frame_len = ((sample_rate as usize) / 10).max(320); // 100ms
    let max_lag = ((sample_rate as usize) * 80) / 1000; // 80ms waveform lag
    let lag_step = (((sample_rate as usize) * 2) / 1000).max(1); // 2ms step

    // 20ms envelope frames for reverb- & jitter-invariant echo detection (±160ms = ±8 hops)
    let env_hop = ((sample_rate as usize) * 20) / 1000;
    let mic_env = compute_envelope_rms(mic_samples, env_hop);
    let sys_env = compute_envelope_rms(sys_samples, env_hop);

    let mut offset = 0usize;
    while offset < mic_samples.len() {
        let end = (offset + frame_len).min(mic_samples.len());
        let win_len = end - offset;
        if win_len < 160 {
            break;
        }
        let mic_slice = &mic_samples[offset..end];
        let mic_energy: f32 = mic_slice.iter().map(|x| x * x).sum();
        let mic_rms = (mic_energy / win_len as f32).sqrt();

        // Peak System-Audio RMS within ±160ms around this 100ms frame
        let env_start = offset / env_hop.max(1);
        let env_end = (end.div_ceil(env_hop.max(1))).min(mic_env.len());
        let sys_env_lo = env_start.saturating_sub(8).min(sys_env.len());
        let sys_env_hi = (env_end + 8).min(sys_env.len());
        let sys_rms_window = if sys_env_hi > sys_env_lo {
            sys_env[sys_env_lo..sys_env_hi]
                .iter()
                .copied()
                .fold(0.0_f32, f32::max)
        } else {
            0.0
        };

        if mic_rms >= 0.008 && sys_rms_window >= 0.014 {
            // 1. Direct waveform cross-correlation across 0..80ms
            let mut best_abs_corr = 0.0_f32;
            let mut lag = 0usize;
            while lag <= max_lag {
                let s_start = offset.saturating_sub(lag);
                let avail = (sys_samples.len().saturating_sub(s_start)).min(win_len);
                if avail >= 160 {
                    let mut dot = 0.0_f32;
                    let mut e_m = 0.0_f32;
                    let mut e_s = 0.0_f32;
                    let mut i = 0;
                    while i < avail {
                        let m = mic_slice[i];
                        let s = sys_samples[s_start + i];
                        dot += m * s;
                        e_m += m * m;
                        e_s += s * s;
                        i += 2;
                    }
                    let denom = (e_m * e_s).sqrt();
                    if denom > 1e-6 {
                        let corr = (dot / denom).abs();
                        if corr > best_abs_corr {
                            best_abs_corr = corr;
                        }
                    }
                }
                lag += lag_step;
            }

            // 2. Reverb- & offset-invariant 20ms RMS envelope correlation across ±160ms
            let mut best_env_corr = 0.0_f32;
            let ctx_lo = env_start.saturating_sub(8);
            let ctx_hi = (env_end + 8).min(mic_env.len());
            if ctx_hi.saturating_sub(ctx_lo) >= 6 && !sys_env.is_empty() {
                for shift in -8isize..=8isize {
                    let mut dot = 0.0_f32;
                    let mut e_m = 0.0_f32;
                    let mut e_s = 0.0_f32;
                    let mut count = 0usize;
                    for (k, &mv) in mic_env.iter().enumerate().take(ctx_hi).skip(ctx_lo) {
                        let sk = k as isize + shift;
                        if sk >= 0 && (sk as usize) < sys_env.len() {
                            let sv = sys_env[sk as usize];
                            dot += mv * sv;
                            e_m += mv * mv;
                            e_s += sv * sv;
                            count += 1;
                        }
                    }
                    if count >= 6 {
                        let denom = (e_m * e_s).sqrt();
                        if denom > 1e-6 {
                            let c = dot / denom;
                            if c > best_env_corr {
                                best_env_corr = c;
                            }
                        }
                    }
                }
            }

            let is_correlated_bleed = best_abs_corr >= 0.30 && mic_rms < sys_rms_window * 1.45;
            let is_envelope_bleed = best_env_corr >= 0.72 && mic_rms < sys_rms_window * 1.05;
            let is_quiet_leak_under_loud_speaker =
                sys_rms_window >= 0.020 && mic_rms < sys_rms_window * 0.55;

            if is_correlated_bleed || is_envelope_bleed || is_quiet_leak_under_loud_speaker {
                for s in &mut cleaned[offset..end] {
                    *s = 0.0;
                }
            }
        }
        offset += frame_len;
    }

    let remaining_spans = detect_speech_spans(&cleaned, sample_rate, 0.014, 220, 260);
    (cleaned, !remaining_spans.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use backtext_core::cosine_similarity;

    fn synth_voice(f0: f32, sr: u32, secs: f32) -> Vec<f32> {
        let n = (sr as f32 * secs) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / sr as f32;
                0.45 * (2.0 * PI * f0 * t).sin()
                    + 0.25 * (2.0 * PI * f0 * 2.0 * t).sin()
                    + 0.15 * (2.0 * PI * f0 * 3.1 * t).sin()
            })
            .collect()
    }

    #[test]
    fn acoustic_voiceprint_separates_distinct_speakers_and_detects_vad() {
        let speaker_a1 = synth_voice(125.0, 16_000, 1.2);
        let speaker_a2 = synth_voice(127.0, 16_000, 1.2);
        let speaker_b = synth_voice(235.0, 16_000, 1.2);

        let spans = detect_speech_spans(&speaker_a1, 16_000, 0.01, 200, 200);
        assert_eq!(spans.len(), 1);
        assert!(spans[0].end_ms >= 1000);

        let vp_a1 = extract_acoustic_voiceprint_256(&speaker_a1, 16_000);
        let vp_a2 = extract_acoustic_voiceprint_256(&speaker_a2, 16_000);
        let vp_b = extract_acoustic_voiceprint_256(&speaker_b, 16_000);

        let same_sim = cosine_similarity(&vp_a1, &vp_a2);
        let diff_sim = cosine_similarity(&vp_a1, &vp_b);
        assert!(
            same_sim > 0.90,
            "Same speaker similarity expected > 0.90, got {same_sim}"
        );
        assert!(
            same_sim > diff_sim + 0.15,
            "Expected clear separation: same={same_sim} vs diff={diff_sim}"
        );
    }

    #[test]
    fn sub_chunk_window_voiceprints_separate_two_speakers_in_one_chunk() {
        let mut combined = synth_voice(120.0, 16_000, 1.5);
        combined.extend(vec![0.0_f32; 8_000]); // 500ms pause
        combined.extend(synth_voice(240.0, 16_000, 1.5));

        let vp_first = extract_voiceprint_for_window(&combined, 16_000, 0, 1500).unwrap();
        let vp_second = extract_voiceprint_for_window(&combined, 16_000, 2000, 3500).unwrap();
        let ref_first = extract_acoustic_voiceprint_256(&synth_voice(122.0, 16_000, 1.0), 16_000);

        let sim_same = cosine_similarity(&vp_first, &ref_first);
        let sim_cross = cosine_similarity(&vp_first, &vp_second);
        assert!(
            sim_same > 0.85,
            "Expected first utterance to match speaker 1, got {sim_same}"
        );
        assert!(
            sim_same > sim_cross + 0.15,
            "Expected sub-chunk speakers separated: {sim_same} vs {sim_cross}"
        );
    }

    #[test]
    fn echo_gate_suppresses_delayed_speaker_bleed_but_preserves_self_speech() {
        let sr = 16_000u32;
        let remote = synth_voice(195.0, sr, 1.5);
        // Simulate acoustic speaker-to-mic bleed delayed by 18ms (288 samples) at 0.45x gain
        let delay = 288usize;
        let mut mic_bleed = vec![0.0_f32; remote.len()];
        for i in delay..remote.len() {
            mic_bleed[i] = remote[i - delay] * 0.45;
        }
        let (_cleaned_bleed, has_speech_bleed) =
            suppress_speaker_echo_in_mic(&mic_bleed, &remote, sr);
        assert!(
            !has_speech_bleed,
            "Delayed speaker bleed should be suppressed completely"
        );

        // Simulate reverberant + 110ms offset speaker bleed (phase-shifted frequency so raw waveform corr is low)
        let offset_samples = (sr as usize * 110) / 1000;
        let reverb_src = synth_voice(203.0, sr, 1.5);
        let mut mic_reverb_bleed = vec![0.0_f32; remote.len()];
        for i in offset_samples..remote.len() {
            mic_reverb_bleed[i] = reverb_src[i - offset_samples] * 0.65;
        }
        let (_cleaned_reverb, has_speech_reverb) =
            suppress_speaker_echo_in_mic(&mic_reverb_bleed, &remote, sr);
        assert!(
            !has_speech_reverb,
            "Reverberant/offset speaker bleed should be suppressed via envelope correlation"
        );

        let self_voice = synth_voice(118.0, sr, 1.2);
        let silent_sys = vec![0.0_f32; self_voice.len()];
        let (_cleaned_self, has_speech_self) =
            suppress_speaker_echo_in_mic(&self_voice, &silent_sys, sr);
        assert!(
            has_speech_self,
            "Genuine self speech must be preserved when system audio is quiet"
        );
    }

    #[test]
    fn rejects_corrupt_or_non_pcm_wav_and_handles_empty_or_zero_rate() {
        let dir = std::env::temp_dir().join(format!(
            "backtext_wav_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // Corrupt chunk size (u32::MAX) must not loop or panic
        let mut corrupt = Vec::new();
        corrupt.extend_from_slice(b"RIFF");
        corrupt.extend_from_slice(&36u32.to_le_bytes());
        corrupt.extend_from_slice(b"WAVEfmt ");
        corrupt.extend_from_slice(&16u32.to_le_bytes());
        corrupt.extend_from_slice(&1u16.to_le_bytes()); // PCM
        corrupt.extend_from_slice(&1u16.to_le_bytes()); // ch
        corrupt.extend_from_slice(&16_000u32.to_le_bytes()); // sr
        corrupt.extend_from_slice(&32_000u32.to_le_bytes());
        corrupt.extend_from_slice(&2u16.to_le_bytes());
        corrupt.extend_from_slice(&16u16.to_le_bytes());
        corrupt.extend_from_slice(b"JUNK");
        corrupt.extend_from_slice(&u32::MAX.to_le_bytes());
        let corrupt_path = dir.join("corrupt.wav");
        std::fs::write(&corrupt_path, &corrupt).unwrap();
        assert!(read_wav_pcm16(&corrupt_path).is_err());

        // Non-PCM IEEE float (format = 3) must be rejected cleanly
        let mut float_wav = Vec::new();
        float_wav.extend_from_slice(b"RIFF");
        float_wav.extend_from_slice(&40u32.to_le_bytes());
        float_wav.extend_from_slice(b"WAVEfmt ");
        float_wav.extend_from_slice(&16u32.to_le_bytes());
        float_wav.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
        float_wav.extend_from_slice(&1u16.to_le_bytes());
        float_wav.extend_from_slice(&16_000u32.to_le_bytes());
        float_wav.extend_from_slice(&64_000u32.to_le_bytes());
        float_wav.extend_from_slice(&4u16.to_le_bytes());
        float_wav.extend_from_slice(&32u16.to_le_bytes());
        float_wav.extend_from_slice(b"data");
        float_wav.extend_from_slice(&4u32.to_le_bytes());
        float_wav.extend_from_slice(&[0u8; 4]);
        let float_path = dir.join("float.wav");
        std::fs::write(&float_path, &float_wav).unwrap();
        assert!(read_wav_pcm16(&float_path).is_err());

        assert!(detect_speech_spans(&[], 16_000, 0.01, 100, 100).is_empty());
        assert!(detect_speech_spans(&[0.5; 400], 0, 0.01, 100, 100).is_empty());
        assert!(extract_acoustic_voiceprint_256(&[0.5; 1000], 0)
            .iter()
            .all(|&v| v == 0.0));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
