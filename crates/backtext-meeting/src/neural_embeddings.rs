//! Native in-process neural speaker embedding & diarization engine powered by `speakrs` v0.8.1
//! (WeSpeaker ResNet34 256-dim embeddings + pyannote segmentation + PLDA + VBx).
//!
//! - **macOS Apple Silicon:** runs directly on Apple CoreML (ANE + GPU + CPU) via `objc2-core-ml`
//!   with `CoreMlSegmentationBatch::Single` (~1.4 GB peak RSS during full-call diarization, ~35 MB
//!   for standalone live voiceprint embeddings) and automatic native Rust CPU fallback.
//! - **Linux / non-CoreML:** runs pure native Rust CPU inference (`safetensors` weights).
//! - **Zero ONNX Runtime, zero Python, zero subprocess overhead.**

use crate::audio_dsp::{detect_speech_spans, extract_acoustic_voiceprint_256, read_wav_pcm16};
use crate::diarizer::{speakrs_models_cache_dir, DiarizationTurn};
use anyhow::{bail, Context, Result};
use backtext_core::{
    l2_normalize, NeuralVoiceprintModelStatus, EMBEDDING_DIM, VOICEPRINT_MODEL_DSP,
    VOICEPRINT_MODEL_NEURAL,
};
use speakrs::inference::EmbeddingModel;
use speakrs::models::{required_model_files, MODEL_REVISION};
use speakrs::pipeline::ReconstructMethod;
use speakrs::{
    AhcConfig, ClusteringBackend, ClusteringConfig, ExecutionMode, ModelBundle, ModelManager,
    PipelineBuilder, PipelineConfig, ResponsibilityInitialization, RuntimeConfig, VbxConfig,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[cfg(target_os = "macos")]
use speakrs::CoreMlSegmentationBatch;

const TARGET_SAMPLE_RATE: usize = 16_000;
const WINDOW_SAMPLES: usize = 160_000; // 10.0 seconds @ 16 kHz (WeSpeaker model window)
const STEP_SAMPLES: usize = 80_000; // 5.0 seconds hop for multi-window aggregation
const MASK_FRAMES: usize = 589; // Exact segmentation frame grid expected by EmbeddingModel
const MIN_NEURAL_SAMPLES: usize = 8_000; // ~0.5s minimum speech duration
const MAX_WINDOWS_PER_CLIP: usize = 6; // Cap single-clip embedding extraction to ~35s for low latency

static EMBEDDING_MODEL_CACHE: OnceLock<Mutex<Option<(ExecutionMode, EmbeddingModel)>>> =
    OnceLock::new();

#[derive(Debug, Clone)]
pub struct NeuralDiarizationOutput {
    pub turns: Vec<DiarizationTurn>,
    /// L2-normalized 256-dim WeSpeaker ResNet34 centroids keyed by raw `speakrs` speaker ID
    /// (e.g. `"SPEAKER_00"`, `"SPEAKER_01"`).
    pub centroids: HashMap<String, Vec<f32>>,
    pub backend: String,
}

/// Returns the primary execution mode for this OS (`CoreMl` on macOS, `Cpu` elsewhere).
pub fn preferred_neural_mode() -> ExecutionMode {
    #[cfg(target_os = "macos")]
    {
        ExecutionMode::CoreMl
    }
    #[cfg(not(target_os = "macos"))]
    {
        ExecutionMode::Cpu
    }
}

/// Human-readable label of the native neural backend on this platform.
pub fn preferred_neural_backend_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Apple CoreML (WeSpeaker ResNet34)"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Native CPU (WeSpeaker ResNet34)"
    }
}

/// Exact HuggingFace cache snapshot directory used by `speakrs::ModelManager` for its pinned revision.
pub fn speakrs_snapshot_dir() -> PathBuf {
    speakrs_models_cache_dir()
        .join("models--avencera--speakrs-models")
        .join("snapshots")
        .join(MODEL_REVISION)
}

/// Checks locally (without any network I/O) whether every required model asset for `mode` is cached.
pub fn are_models_cached_for_mode(mode: ExecutionMode) -> bool {
    let snapshot = speakrs_snapshot_dir();
    if !snapshot.is_dir() {
        return false;
    }
    let files = required_model_files(mode);
    if files.is_empty() {
        return false;
    }
    files.iter().all(|rel| {
        let path = snapshot.join(rel);
        std::fs::metadata(&path)
            .map(|m| m.is_file() && m.len() > 0)
            .unwrap_or(false)
    })
}

/// Returns the best locally cached `(ExecutionMode, snapshot_dir)` without hitting the network.
pub fn detect_cached_neural_mode() -> Option<(ExecutionMode, PathBuf)> {
    let snapshot = speakrs_snapshot_dir();
    #[cfg(target_os = "macos")]
    {
        if are_models_cached_for_mode(ExecutionMode::CoreMl) {
            return Some((ExecutionMode::CoreMl, snapshot));
        }
    }
    if are_models_cached_for_mode(ExecutionMode::Cpu) {
        return Some((ExecutionMode::Cpu, snapshot));
    }
    None
}

/// Fast local check for whether genuine WeSpeaker ResNet34 neural models are already downloaded.
pub fn are_neural_voiceprint_models_cached() -> bool {
    detect_cached_neural_mode().is_some()
}

fn dir_size_bytes(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if let Ok(meta) = std::fs::symlink_metadata(&p) {
            if meta.is_dir() {
                total = total.saturating_add(dir_size_bytes(&p));
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            } else if meta.file_type().is_symlink() {
                if let Ok(target_meta) = std::fs::metadata(&p) {
                    total = total.saturating_add(target_meta.len());
                }
            }
        }
    }
    total
}

/// Returns structured installation and backend status for Settings & Personalization UI.
pub fn neural_voiceprint_model_status() -> NeuralVoiceprintModelStatus {
    let cache_dir = speakrs_models_cache_dir();
    let cached = detect_cached_neural_mode();
    let installed = cached.is_some();
    let backend = match cached.as_ref().map(|(m, _)| *m) {
        #[cfg(target_os = "macos")]
        Some(ExecutionMode::CoreMl | ExecutionMode::CoreMlFast) => {
            "Apple CoreML (WeSpeaker ResNet34)".to_string()
        }
        Some(ExecutionMode::Cpu) => "Native CPU (WeSpeaker ResNet34)".to_string(),
        _ => preferred_neural_backend_label().to_string(),
    };
    let size_mb = if installed {
        let bytes = dir_size_bytes(&cache_dir);
        (bytes / (1024 * 1024)).max(1)
    } else {
        0
    };
    NeuralVoiceprintModelStatus {
        installed,
        backend,
        model_name: "WeSpeaker ResNet34 (256-dim)".to_string(),
        cache_dir: cache_dir.display().to_string(),
        size_mb,
    }
}

fn downloads_disabled_by_env() -> bool {
    matches!(
        std::env::var("BACKTEXT_DISABLE_MODEL_DOWNLOAD")
            .ok()
            .as_deref(),
        Some("1" | "true" | "TRUE")
    )
}

fn build_runtime_config() -> RuntimeConfig {
    #[cfg(target_os = "macos")]
    {
        // Keep peak RAM at ~1.4 GB instead of ~4.6 GB during long-call diarization with identical DER
        RuntimeConfig::default().with_coreml_segmentation_batch(CoreMlSegmentationBatch::Single)
    }
    #[cfg(not(target_os = "macos"))]
    {
        RuntimeConfig::default()
    }
}

/// Downloads (or resolves from cache) the pinned `avencera/speakrs-models` bundle into
/// `~/.backtext-data/models/speakrs/`. On macOS prefers native CoreML and falls back to CPU.
pub fn ensure_neural_voiceprint_models_downloaded() -> Result<(ExecutionMode, PathBuf)> {
    if let Some(cached) = detect_cached_neural_mode() {
        return Ok(cached);
    }
    if downloads_disabled_by_env() {
        bail!("Neural model downloads disabled via BACKTEXT_DISABLE_MODEL_DOWNLOAD");
    }

    let cache_dir = speakrs_models_cache_dir();
    std::fs::create_dir_all(&cache_dir)
        .with_context(|| format!("Failed to create speakrs cache dir {}", cache_dir.display()))?;
    let manager = ModelManager::with_cache_dir(cache_dir)
        .context("Failed to initialize speakrs ModelManager")?;

    #[cfg(target_os = "macos")]
    {
        match manager.ensure(ExecutionMode::CoreMl) {
            Ok(dir) => return Ok((ExecutionMode::CoreMl, dir)),
            Err(err) => {
                eprintln!(
                    "[backtext-meeting] CoreML model download failed ({err}), falling back to native CPU weights"
                );
            }
        }
    }

    let dir = manager
        .ensure(ExecutionMode::Cpu)
        .context("Failed to download speakrs CPU neural voiceprint models")?;
    Ok((ExecutionMode::Cpu, dir))
}

/// Resamples mono PCM audio to 16 kHz using linear interpolation (zero-copy clone when already 16 kHz).
pub fn resample_to_16k(samples: &[f32], sample_rate: u32) -> Vec<f32> {
    if samples.is_empty() || sample_rate == 0 {
        return Vec::new();
    }
    if sample_rate == TARGET_SAMPLE_RATE as u32 {
        return samples.to_vec();
    }
    let ratio = (sample_rate as f64) / (TARGET_SAMPLE_RATE as f64);
    let out_len = ((samples.len() as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = (i as f64) * ratio;
        let idx = (src_pos.floor() as usize).min(samples.len() - 1);
        let next = (idx + 1).min(samples.len() - 1);
        let frac = (src_pos - idx as f64) as f32;
        out.push(samples[idx] * (1.0 - frac) + samples[next] * frac);
    }
    out
}

/// Builds the 589-frame WeSpeaker attention/pooling mask for an audio window of up to 10s (160,000 samples).
/// Crucial: frames beyond `window_16k.len()` are strictly masked to `0.0` so zero-padding on short clips
/// never dilutes the neural speaker embedding; intra-clip silence is also masked via energy VAD.
pub fn build_speech_mask_589(window_16k: &[f32]) -> (Vec<f32>, f32) {
    let mut mask = vec![0.0f32; MASK_FRAMES];
    if window_16k.is_empty() {
        return (mask, 0.0);
    }

    let clipped_len = window_16k.len().min(WINDOW_SAMPLES);
    let active_end_frame = ((clipped_len * MASK_FRAMES) / WINDOW_SAMPLES).clamp(1, MASK_FRAMES);

    let spans = detect_speech_spans(
        &window_16k[..clipped_len],
        TARGET_SAMPLE_RATE as u32,
        0.008,
        120,
        180,
    );
    let mut speech_weight = 0.0f32;
    for span in &spans {
        let f_start =
            ((span.start_sample * MASK_FRAMES) / WINDOW_SAMPLES).min(active_end_frame - 1);
        let f_end = ((span.end_sample * MASK_FRAMES).div_ceil(WINDOW_SAMPLES))
            .clamp(f_start + 1, active_end_frame);
        for slot in &mut mask[f_start..f_end] {
            if *slot == 0.0 {
                *slot = 1.0;
                speech_weight += 1.0;
            }
        }
    }

    // If VAD found fewer than ~0.3s of voiced frames (e.g. quiet headset mic), fall back to
    // uniform weight over the actual non-padded audio duration only.
    if speech_weight < 18.0 {
        for slot in &mut mask[..active_end_frame] {
            *slot = 1.0;
        }
        speech_weight = active_end_frame as f32;
    }

    (mask, speech_weight)
}

fn load_embedding_model_for_dir(
    mode: ExecutionMode,
    dir: &Path,
) -> Result<(ExecutionMode, EmbeddingModel)> {
    let bundle = ModelBundle::from_dir(dir).context("Invalid speakrs model bundle directory")?;
    let runtime = build_runtime_config();
    match EmbeddingModel::with_mode_and_config(bundle.embedding_path(), mode, &runtime) {
        Ok(model) => Ok((mode, model)),
        Err(err) => {
            #[cfg(target_os = "macos")]
            if mode != ExecutionMode::Cpu && are_models_cached_for_mode(ExecutionMode::Cpu) {
                if let Ok(cpu_model) = EmbeddingModel::with_mode_and_config(
                    bundle.embedding_path(),
                    ExecutionMode::Cpu,
                    &runtime,
                ) {
                    return Ok((ExecutionMode::Cpu, cpu_model));
                }
            }
            bail!("Failed to load WeSpeaker EmbeddingModel ({mode}): {err}")
        }
    }
}

/// Pre-loads the cached `EmbeddingModel` into memory (after downloading weights if needed)
/// so the very first live recording or calibration runs without model-load stutter.
pub fn warm_neural_embedding_model(allow_download: bool) -> Result<NeuralVoiceprintModelStatus> {
    let (mode, dir) = if let Some(cached) = detect_cached_neural_mode() {
        cached
    } else if allow_download {
        ensure_neural_voiceprint_models_downloaded()?
    } else {
        bail!("Neural voiceprint models are not downloaded yet");
    };

    let cache = EMBEDDING_MODEL_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache
        .lock()
        .map_err(|_| anyhow::anyhow!("EmbeddingModel cache mutex poisoned"))?;
    let needs_load = guard
        .as_ref()
        .map(|(loaded_mode, _)| *loaded_mode != mode)
        .unwrap_or(true);
    if needs_load {
        let loaded = load_embedding_model_for_dir(mode, &dir)?;
        *guard = Some(loaded);
    }
    drop(guard);
    Ok(neural_voiceprint_model_status())
}

/// Extracts a genuine L2-normalized 256-dim WeSpeaker ResNet34 neural speaker embedding from
/// arbitrary-length mono audio using speech-masked multi-window pooling.
///
/// Returns `None` if neural models aren't available (when `allow_download == false`) or if the
/// audio clip is too short / silent.
pub fn try_extract_neural_voiceprint_256(
    samples: &[f32],
    sample_rate: u32,
    allow_download: bool,
) -> Option<Vec<f32>> {
    if samples.is_empty() || sample_rate == 0 {
        return None;
    }

    let samples_16k = resample_to_16k(samples, sample_rate);
    if samples_16k.len() < MIN_NEURAL_SAMPLES {
        return None;
    }

    // Skip near-silent clips so we never enroll background hiss as a voiceprint
    let energy: f32 = samples_16k.iter().map(|&x| x * x).sum::<f32>() / (samples_16k.len() as f32);
    if energy.sqrt() < 0.002 {
        return None;
    }

    let (mode, dir) = match detect_cached_neural_mode() {
        Some(found) => found,
        None if allow_download => ensure_neural_voiceprint_models_downloaded().ok()?,
        None => return None,
    };

    let cache = EMBEDDING_MODEL_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().ok()?;
    if guard.is_none() {
        match load_embedding_model_for_dir(mode, &dir) {
            Ok(loaded) => *guard = Some(loaded),
            Err(err) => {
                eprintln!("[backtext-meeting] EmbeddingModel load failed: {err}");
                return None;
            }
        }
    }

    let (_, model) = guard.as_mut()?;

    // Extract masked embeddings across 10s windows (5s hop for long clips) and average in f64
    let mut sum = vec![0.0f64; EMBEDDING_DIM];
    let mut weight_total = 0.0f64;

    let mut offset = 0usize;
    let mut windows_done = 0usize;
    while offset < samples_16k.len() && windows_done < MAX_WINDOWS_PER_CLIP {
        let end = (offset + WINDOW_SAMPLES).min(samples_16k.len());
        let win = &samples_16k[offset..end];
        if win.len() >= MIN_NEURAL_SAMPLES {
            let (mask, mask_weight) = build_speech_mask_589(win);
            if mask_weight > 0.0 {
                if let Ok(arr) = model.embed_masked(win, &mask, None) {
                    if let Some(slice) = arr.as_slice() {
                        if slice.len() == EMBEDDING_DIM && slice.iter().all(|v| v.is_finite()) {
                            let norm_sq: f64 = slice.iter().map(|&v| (v as f64) * (v as f64)).sum();
                            if norm_sq > 1e-6 {
                                let w = mask_weight as f64;
                                for (acc, &v) in sum.iter_mut().zip(slice.iter()) {
                                    *acc += (v as f64) * w;
                                }
                                weight_total += w;
                            }
                        }
                    }
                }
            }
        }
        windows_done += 1;
        if end >= samples_16k.len() {
            break;
        }
        offset += STEP_SAMPLES;
    }

    if weight_total <= 0.0 {
        return None;
    }

    let norm = sum.iter().map(|&v| v * v).sum::<f64>().sqrt();
    if !norm.is_finite() || norm <= 1e-6 {
        return None;
    }
    let mut out: Vec<f32> = sum.into_iter().map(|v| (v / norm) as f32).collect();
    l2_normalize(&mut out);
    Some(out)
}

/// Extracts the highest-quality available 256-dim speaker voiceprint for an audio slice:
/// tries genuine neural WeSpeaker ResNet34 (`"wespeaker_v2"`) first and falls back transparently
/// to pure-Rust DSP acoustic MFCC+pitch (`"dsp_v1"`) if neural weights are not yet cached.
pub fn extract_best_voiceprint_256(
    samples: &[f32],
    sample_rate: u32,
    allow_download: bool,
) -> (Vec<f32>, &'static str) {
    if let Some(neural) = try_extract_neural_voiceprint_256(samples, sample_rate, allow_download) {
        return (neural, VOICEPRINT_MODEL_NEURAL);
    }
    (
        extract_acoustic_voiceprint_256(samples, sample_rate),
        VOICEPRINT_MODEL_DSP,
    )
}

/// Extracts the highest-quality available 256-dim speaker voiceprint for a sub-window `[start_ms, end_ms]`.
pub fn extract_best_voiceprint_for_window(
    samples: &[f32],
    sample_rate: u32,
    start_ms: u64,
    end_ms: u64,
    allow_download: bool,
) -> Option<(Vec<f32>, &'static str)> {
    if samples.is_empty() || sample_rate == 0 || end_ms <= start_ms {
        return None;
    }
    let start_idx = ((start_ms as usize) * (sample_rate as usize)) / 1000;
    let end_idx = (((end_ms as usize) * (sample_rate as usize)) / 1000).min(samples.len());
    if start_idx >= end_idx || end_idx.saturating_sub(start_idx) < (sample_rate as usize / 2) {
        return None;
    }
    let slice = &samples[start_idx..end_idx];
    let (vp, model) = extract_best_voiceprint_256(slice, sample_rate, allow_download);
    let norm_sq: f32 = vp.iter().map(|x| x * x).sum();
    if norm_sq > 0.05 {
        Some((vp, model))
    } else {
        None
    }
}

/// Reads a WAV file and extracts the best available voiceprint (`wespeaker_v2` neural or `dsp_v1` fallback).
pub fn extract_best_voiceprint_from_wav(
    wav_path: impl AsRef<Path>,
    allow_download: bool,
) -> Result<(Vec<f32>, &'static str)> {
    let (sr, samples) = read_wav_pcm16(wav_path)?;
    let (vp, model) = extract_best_voiceprint_256(&samples, sr, allow_download);
    Ok((vp, model))
}

/// Builds a conservative `speakrs` diarization config (higher AHC merge cutoff, stronger VBx
/// speaker KL regularization `fb=1.15`, and smoother frame reconstruction `epsilon=0.16`) so
/// single-speaker timbre/room variations resist over-splitting while genuine speakers stay distinct.
fn build_conservative_pipeline_config() -> PipelineConfig {
    let ahc = AhcConfig::new(0.68).unwrap_or_default();
    let vbx = VbxConfig::new(
        0.07,
        1.15,
        20,
        1e-4,
        ResponsibilityInitialization::Smoothed(7.0),
    )
    .unwrap_or_default();
    let clustering = ClusteringConfig::default()
        .with_ahc(ahc)
        .with_backend(ClusteringBackend::GaussianVbx(vbx));
    PipelineConfig {
        clustering,
        reconstruct_method: ReconstructMethod::Smoothed { epsilon: 0.16 },
        ..PipelineConfig::default()
    }
}

/// Runs full-recording multi-speaker diarization directly in-process via `speakrs` v0.8.1
/// (pyannote segmentation + WeSpeaker ResNet34 + PLDA + VBx), returning BOTH chronological
/// speaker turns AND each cluster's genuine 256-dim L2-normalized WeSpeaker neural centroid!
pub fn run_inprocess_neural_diarization(
    samples: &[f32],
    sample_rate: u32,
    allow_download: bool,
) -> Result<NeuralDiarizationOutput> {
    if samples.is_empty() || sample_rate == 0 {
        bail!("Cannot diarize empty audio buffer");
    }

    let (mode, dir) = match detect_cached_neural_mode() {
        Some(found) => found,
        None if allow_download => ensure_neural_voiceprint_models_downloaded()?,
        None => bail!("Neural diarization models are not cached locally"),
    };

    let samples_16k = resample_to_16k(samples, sample_rate);
    let runtime = build_runtime_config();
    let conservative_pipeline = build_conservative_pipeline_config();

    #[allow(unused_mut)]
    let mut active_mode = mode;
    let mut pipeline = match PipelineBuilder::from_dir(&dir, mode).and_then(|b| {
        b.runtime(runtime.clone())
            .pipeline(conservative_pipeline.clone())
            .build()
    }) {
        Ok(p) => p,
        Err(err) => {
            #[cfg(target_os = "macos")]
            if mode != ExecutionMode::Cpu && are_models_cached_for_mode(ExecutionMode::Cpu) {
                active_mode = ExecutionMode::Cpu;
                PipelineBuilder::from_dir(&dir, ExecutionMode::Cpu)
                    .and_then(|b| b.runtime(runtime).pipeline(conservative_pipeline).build())
                    .map_err(|e| anyhow::anyhow!("speakrs CPU fallback build failed: {e}"))?
            } else {
                bail!("speakrs pipeline build failed ({mode}): {err}");
            }
            #[cfg(not(target_os = "macos"))]
            bail!("speakrs pipeline build failed ({mode}): {err}");
        }
    };

    let result = pipeline
        .run(&samples_16k)
        .map_err(|e| anyhow::anyhow!("speakrs in-process diarization failed: {e}"))?;

    let raw_segments = if !result.exclusive_segments.is_empty() {
        &result.exclusive_segments
    } else {
        &result.segments
    };

    let mut turns: Vec<DiarizationTurn> = raw_segments
        .iter()
        .filter(|s| s.start.is_finite() && s.end.is_finite() && (s.end - s.start) > 0.02)
        .map(|s| DiarizationTurn {
            start_ms: (s.start.max(0.0) * 1000.0).round() as u64,
            end_ms: (s.end.max(0.0) * 1000.0).round() as u64,
            speaker_id: s.speaker.clone(),
        })
        .collect();
    turns.sort_by_key(|t| (t.start_ms, t.end_ms));

    let mut centroids: HashMap<String, Vec<f32>> = HashMap::new();
    for sc in result.speaker_centroids() {
        if sc.embedding.len() == EMBEDDING_DIM && sc.embedding.iter().all(|v| v.is_finite()) {
            let mut vec = sc.embedding;
            let norm_sq: f32 = vec.iter().map(|x| x * x).sum();
            if norm_sq > 0.05 {
                l2_normalize(&mut vec);
                centroids.insert(sc.label, vec);
            }
        }
    }

    let backend = match active_mode {
        #[cfg(target_os = "macos")]
        ExecutionMode::CoreMl | ExecutionMode::CoreMlFast => {
            "Apple CoreML (WeSpeaker ResNet34)".to_string()
        }
        _ => "Native CPU (WeSpeaker ResNet34)".to_string(),
    };

    Ok(NeuralDiarizationOutput {
        turns,
        centroids,
        backend,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_to_16k_preserves_length_and_downsamples_48k_cleanly() {
        let src_16k = vec![0.25f32; 16_000];
        assert_eq!(resample_to_16k(&src_16k, 16_000).len(), 16_000);

        let src_48k: Vec<f32> = (0..48_000)
            .map(|i| (2.0 * std::f32::consts::PI * 220.0 * (i as f32) / 48_000.0).sin())
            .collect();
        let down = resample_to_16k(&src_48k, 48_000);
        assert_eq!(down.len(), 16_000);
        assert!(down.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn speech_mask_589_strictly_zeroes_padded_tail_for_short_clips() {
        // 3.0s speech clip (48,000 samples @ 16 kHz) out of 10.0s model window (160,000 samples)
        let sr = 16_000usize;
        let clip: Vec<f32> = (0..(sr * 3))
            .map(|i| 0.25 * (2.0 * std::f32::consts::PI * 180.0 * (i as f32) / sr as f32).sin())
            .collect();
        let (mask, weight) = build_speech_mask_589(&clip);
        assert_eq!(mask.len(), MASK_FRAMES);
        assert!(
            weight > 100.0 && weight <= 185.0,
            "unexpected active weight {weight}"
        );
        // Every frame beyond 3.0s (frame >= 180) must be strictly zero so zero-padding is ignored
        assert!(
            mask[185..].iter().all(|&w| w == 0.0),
            "padded tail frames must have 0.0 mask weight"
        );
    }

    #[test]
    fn model_status_reports_valid_metadata_offline() {
        let status = neural_voiceprint_model_status();
        assert!(status.model_name.contains("WeSpeaker ResNet34"));
        assert!(!status.backend.is_empty());
        assert!(!status.cache_dir.is_empty());
    }
}
