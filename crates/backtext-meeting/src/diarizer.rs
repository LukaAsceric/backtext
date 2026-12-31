//! Recording-wide multi-speaker diarization engine:
//! 1. Primary (macOS Apple Silicon): Bundled `speakrs` (pyannote community-1 + WeSpeaker ResNet34
//!    + PLDA + VBx) running natively on Apple CoreML (7.1% DER, 529x realtime, zero Python), with
//!      automatic CPU fallback.
//! 2. Offline / Zero-Dependency Fallback: Pure-Rust Session-Mean-Normalized (CMVN) + 1st Principal
//!    Component + Fisher Bimodality Verification over per-utterance 256-dim acoustic voiceprints,
//!    which cancels shared podcast/call room EQ so even two same-gender speakers separate cleanly
//!    while genuine single-speaker monologues never fracture into phantom speakers.

use crate::audio_dsp::extract_voiceprint_for_window;
use anyhow::{bail, Result};
use backtext_core::{cosine_similarity, l2_normalize, EMBEDDING_DIM};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiarizationTurn {
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiarizationWindow {
    pub audio_start_ms: u64,
    pub audio_end_ms: u64,
}

/// Directory where `speakrs` caches its downloaded CoreML / CPU neural diarization models.
pub fn speakrs_models_cache_dir() -> PathBuf {
    if let Ok(p) = std::env::var("BACKTEXT_SPEAKRS_CACHE_DIR") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home)
        .join(".backtext-data")
        .join("models")
        .join("speakrs")
}

/// Locates the bundled or installed `speakrs` native diarization CLI binary.
pub fn detect_speakrs_binary_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("BACKTEXT_SPEAKRS_BIN") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("speakrs"));
            candidates.push(dir.join("../Resources/speakrs"));
        }
    }
    candidates.push(PathBuf::from(
        "/Applications/backtext.app/Contents/MacOS/speakrs",
    ));
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(PathBuf::from(&home).join(".local/bin/speakrs"));
        candidates.push(PathBuf::from(&home).join(".cargo/bin/speakrs"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/speakrs"));
    candidates.push(PathBuf::from("/usr/local/bin/speakrs"));

    for p in candidates {
        if p.is_file() {
            return Some(p);
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("speakrs");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Parses NIST RTTM output lines emitted by `speakrs diarize --exclusive`:
/// `SPEAKER <file_id> 1 <start_sec> <dur_sec> <NA> <NA> <speaker_id> <NA> <NA>`
pub fn parse_rttm_turns(rttm: &str) -> Vec<DiarizationTurn> {
    let mut turns = Vec::new();
    for line in rttm.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 8 || cols[0] != "SPEAKER" {
            continue;
        }
        let Ok(start_sec) = cols[3].parse::<f64>() else {
            continue;
        };
        let Ok(dur_sec) = cols[4].parse::<f64>() else {
            continue;
        };
        if !start_sec.is_finite() || !dur_sec.is_finite() || dur_sec <= 0.02 {
            continue;
        }
        let start_ms = (start_sec.max(0.0) * 1000.0).round() as u64;
        let end_ms = ((start_sec.max(0.0) + dur_sec) * 1000.0).round() as u64;
        let speaker_id = cols[7].to_string();
        turns.push(DiarizationTurn {
            start_ms,
            end_ms,
            speaker_id,
        });
    }
    turns.sort_by_key(|t| (t.start_ms, t.end_ms));
    turns
}

fn invoke_speakrs_mode(
    bin: &Path,
    cache_dir: &Path,
    wav_path: &Path,
    mode: &str,
) -> Result<Vec<DiarizationTurn>> {
    let output = Command::new(bin)
        .args([
            "diarize",
            "--mode",
            mode,
            "--exclusive",
            "--cache-dir",
            &cache_dir.display().to_string(),
            &wav_path.display().to_string(),
        ])
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("speakrs ({mode}) failed: {}", stderr.trim());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_rttm_turns(&stdout))
}

/// Runs neural speaker diarization on a full recording WAV via bundled `speakrs`.
/// On macOS tries Apple Silicon `coreml` first and automatically falls back to `cpu`.
pub fn run_speakrs_diarization(wav_path: &Path) -> Result<Vec<DiarizationTurn>> {
    let Some(bin) = detect_speakrs_binary_path() else {
        bail!("speakrs binary not found");
    };
    if !wav_path.is_file() {
        bail!("WAV file does not exist: {}", wav_path.display());
    }
    let cache_dir = speakrs_models_cache_dir();
    let _ = std::fs::create_dir_all(&cache_dir);

    #[cfg(target_os = "macos")]
    {
        match invoke_speakrs_mode(&bin, &cache_dir, wav_path, "coreml") {
            Ok(turns) if !turns.is_empty() => return Ok(turns),
            _ => {}
        }
    }

    invoke_speakrs_mode(&bin, &cache_dir, wav_path, "cpu")
}

/// Aligns fine-grained utterance windows `[audio_start_ms, audio_end_ms]` to RTTM/neural speaker turns.
/// Returns 0-based speaker indices ordered by first appearance (`0` = first speaker, `1` = second, …).
pub fn assign_windows_to_turns(
    windows: &[DiarizationWindow],
    turns: &[DiarizationTurn],
) -> Vec<usize> {
    assign_windows_to_turns_with_ids(windows, turns).0
}

/// Aligns fine-grained utterance windows to speaker turns and returns BOTH:
/// 1. 0-based chronological speaker indices (`0`, `1`, …), and
/// 2. The ordered raw `speakrs` speaker IDs (`idx -> "SPEAKER_XX"`) so neural `SpeakerCentroid`
///    vectors from `DiarizationResult::speaker_centroids()` attach 1:1 to each final speaker cluster.
pub fn assign_windows_to_turns_with_ids(
    windows: &[DiarizationWindow],
    turns: &[DiarizationTurn],
) -> (Vec<usize>, Vec<String>) {
    if windows.is_empty() {
        return (Vec::new(), Vec::new());
    }
    if turns.is_empty() {
        return (vec![0; windows.len()], vec!["SPEAKER_00".to_string()]);
    }

    let mut raw_ids: Vec<Option<String>> = Vec::with_capacity(windows.len());
    let mut best_overlaps: Vec<u64> = Vec::with_capacity(windows.len());

    for win in windows {
        let mut overlap_by_spk: HashMap<&str, u64> = HashMap::new();
        for t in turns {
            let start = win.audio_start_ms.max(t.start_ms);
            let end = win.audio_end_ms.min(t.end_ms);
            if end > start {
                *overlap_by_spk.entry(t.speaker_id.as_str()).or_insert(0) += end - start;
            }
        }
        if let Some((&spk, &ov)) = overlap_by_spk.iter().max_by_key(|(_, &ms)| ms) {
            raw_ids.push(Some(spk.to_string()));
            best_overlaps.push(ov);
        } else {
            // Fall back to nearest turn within 2.5s (handles minor Whisper timestamp offset)
            let mid = (win.audio_start_ms + win.audio_end_ms) / 2;
            let nearest = turns
                .iter()
                .map(|t| {
                    let dist = if mid < t.start_ms {
                        t.start_ms - mid
                    } else {
                        mid.saturating_sub(t.end_ms)
                    };
                    (dist, t.speaker_id.as_str())
                })
                .min_by_key(|(d, _)| *d);
            match nearest {
                Some((dist, spk)) if dist <= 2_500 => {
                    raw_ids.push(Some(spk.to_string()));
                    best_overlaps.push(0);
                }
                _ => {
                    let prev = raw_ids.last().cloned().flatten();
                    raw_ids.push(prev);
                    best_overlaps.push(0);
                }
            }
        }
    }

    // Smooth isolated tiny (< 900ms) single-window flickers with weak turn overlap (< 380ms)
    // when tightly sandwiched by the exact same surrounding speaker.
    if raw_ids.len() >= 3 {
        for i in 1..raw_ids.len() - 1 {
            let win_dur = windows[i]
                .audio_end_ms
                .saturating_sub(windows[i].audio_start_ms);
            if win_dur < 900
                && best_overlaps[i] < 380
                && raw_ids[i - 1].is_some()
                && raw_ids[i - 1] == raw_ids[i + 1]
                && raw_ids[i] != raw_ids[i - 1]
            {
                let gap_before = windows[i]
                    .audio_start_ms
                    .saturating_sub(windows[i - 1].audio_end_ms);
                let gap_after = windows[i + 1]
                    .audio_start_ms
                    .saturating_sub(windows[i].audio_end_ms);
                if gap_before <= 800 && gap_after <= 800 {
                    raw_ids[i] = raw_ids[i - 1].clone();
                }
            }
        }
    }

    // Renumber speakers cleanly by chronological first appearance (0, 1, 2, …)
    let mut id_to_idx: HashMap<String, usize> = HashMap::new();
    let mut ordered_raw_ids: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(windows.len());
    for maybe_id in raw_ids {
        let key = maybe_id.unwrap_or_else(|| "SPEAKER_00".to_string());
        let idx = if let Some(&existing) = id_to_idx.get(&key) {
            existing
        } else {
            let next_id = ordered_raw_ids.len();
            id_to_idx.insert(key.clone(), next_id);
            ordered_raw_ids.push(key);
            next_id
        };
        out.push(idx);
    }
    (out, ordered_raw_ids)
}

/// Computes the 1st principal component direction of centered embeddings via power iteration.
fn principal_direction(centered: &[Vec<f32>]) -> Vec<f32> {
    let dim = centered.first().map(|v| v.len()).unwrap_or(EMBEDDING_DIM);
    if centered.is_empty() || dim == 0 {
        return vec![0.0; dim];
    }

    // Deterministic initialization from the centered vector with largest norm
    let mut dir = centered
        .iter()
        .max_by(|a, b| {
            let na: f32 = a.iter().map(|x| x * x).sum();
            let nb: f32 = b.iter().map(|x| x * x).sum();
            na.partial_cmp(&nb).unwrap_or(std::cmp::Ordering::Equal)
        })
        .cloned()
        .unwrap_or_else(|| vec![0.0; dim]);
    l2_normalize(&mut dir);

    for _ in 0..14 {
        let mut next = vec![0.0f32; dim];
        for v in centered {
            let proj: f32 = v.iter().zip(dir.iter()).map(|(a, b)| a * b).sum();
            for (n, &val) in next.iter_mut().zip(v.iter()) {
                *n += proj * val;
            }
        }
        let norm_sq: f32 = next.iter().map(|x| x * x).sum();
        if !norm_sq.is_finite() || norm_sq < 1e-12 {
            break;
        }
        l2_normalize(&mut next);
        dir = next;
    }
    dir
}

/// Attempts to split a subset of utterance indices into 2 genuinely distinct speaker clusters
/// using Session-Mean Subtraction (CMVN) + 1st Principal Component + Spherical 2-Means +
/// Fisher Bimodality & Raw-Cosine Separation Verification.
fn try_bipartition_indices(
    indices: &[usize],
    embeddings: &[Vec<f32>],
    durations_ms: &[u64],
    min_fisher: f32,
    min_gain: f32,
) -> Option<(Vec<usize>, Vec<usize>)> {
    if indices.len() < 4 {
        // Still allow splitting 2 or 3 long utterances (e.g. a quick 15s podcast intro test!)
        if indices.len() < 2 {
            return None;
        }
        let all_long = indices.iter().all(|&i| durations_ms[i] >= 2_400);
        if !all_long {
            return None;
        }
    }

    let dim = embeddings[indices[0]].len();
    // 1. Compute session mean vector μ (cancels shared podcast mastering / Zoom EQ / room reverb)
    let mut mean = vec![0.0f32; dim];
    let mut weight_sum = 0.0f32;
    for &idx in indices {
        let w = (durations_ms[idx] as f32 / 1000.0).clamp(1.0, 12.0);
        weight_sum += w;
        for (m, &v) in mean.iter_mut().zip(embeddings[idx].iter()) {
            *m += v * w;
        }
    }
    if weight_sum <= 1e-6 {
        return None;
    }
    for m in &mut mean {
        *m /= weight_sum;
    }

    // 2. Center every utterance vector around the recording mean
    let centered: Vec<Vec<f32>> = indices
        .iter()
        .map(|&idx| {
            embeddings[idx]
                .iter()
                .zip(mean.iter())
                .map(|(v, m)| v - m)
                .collect()
        })
        .collect();

    // 3. Find 1st principal speaker-contrast direction `d` and project each utterance
    let dir = principal_direction(&centered);
    let projections: Vec<f32> = centered
        .iter()
        .map(|c| c.iter().zip(dir.iter()).map(|(a, b)| a * b).sum())
        .collect();

    let (min_pos, _) = projections
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))?;
    let (max_pos, _) = projections
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))?;
    if min_pos == max_pos {
        return None;
    }

    // 4. Spherical 2-means in CMVN-centered space initialized at the two principal extremes
    let mut c_a = centered[min_pos].clone();
    let mut c_b = centered[max_pos].clone();
    l2_normalize(&mut c_a);
    l2_normalize(&mut c_b);

    let mut assign = vec![0usize; indices.len()];
    for _ in 0..10 {
        let mut changed = false;
        for (local_i, cvec) in centered.iter().enumerate() {
            let sa = cosine_similarity(cvec, &c_a);
            let sb = cosine_similarity(cvec, &c_b);
            let next_lbl = if sb > sa { 1 } else { 0 };
            if assign[local_i] != next_lbl {
                assign[local_i] = next_lbl;
                changed = true;
            }
        }
        let mut sum_a = vec![0.0f32; dim];
        let mut sum_b = vec![0.0f32; dim];
        let mut cnt_a = 0usize;
        let mut cnt_b = 0usize;
        for (local_i, cvec) in centered.iter().enumerate() {
            if assign[local_i] == 0 {
                cnt_a += 1;
                for (s, &v) in sum_a.iter_mut().zip(cvec.iter()) {
                    *s += v;
                }
            } else {
                cnt_b += 1;
                for (s, &v) in sum_b.iter_mut().zip(cvec.iter()) {
                    *s += v;
                }
            }
        }
        if cnt_a == 0 || cnt_b == 0 {
            return None;
        }
        l2_normalize(&mut sum_a);
        l2_normalize(&mut sum_b);
        c_a = sum_a;
        c_b = sum_b;
        if !changed {
            break;
        }
    }

    let mut group_a = Vec::new();
    let mut group_b = Vec::new();
    let mut proj_a = Vec::new();
    let mut proj_b = Vec::new();
    let mut dur_a = 0u64;
    let mut dur_b = 0u64;

    for (local_i, &orig_idx) in indices.iter().enumerate() {
        if assign[local_i] == 0 {
            group_a.push(orig_idx);
            proj_a.push(projections[local_i]);
            dur_a += durations_ms[orig_idx];
        } else {
            group_b.push(orig_idx);
            proj_b.push(projections[local_i]);
            dur_b += durations_ms[orig_idx];
        }
    }

    // Balance guard: prevent splitting off a single 1-second cough or backchannel into a phantom speaker
    let total_dur = (dur_a + dur_b).max(1);
    let min_share = (dur_a.min(dur_b) as f32) / (total_dur as f32);
    if indices.len() >= 6 && (group_a.len() < 2 || group_b.len() < 2 || min_share < 0.14) {
        return None;
    }
    if min_share < 0.12 {
        return None;
    }

    // 5. Compute raw (uncentered) cluster centroids and silhouette-like cosine separation gain
    let mut raw_a = vec![0.0f32; dim];
    let mut raw_b = vec![0.0f32; dim];
    for &idx in &group_a {
        for (s, &v) in raw_a.iter_mut().zip(embeddings[idx].iter()) {
            *s += v;
        }
    }
    for &idx in &group_b {
        for (s, &v) in raw_b.iter_mut().zip(embeddings[idx].iter()) {
            *s += v;
        }
    }
    l2_normalize(&mut raw_a);
    l2_normalize(&mut raw_b);

    let between_sim = cosine_similarity(&raw_a, &raw_b);
    let mut within_sum = 0.0f32;
    for &idx in &group_a {
        within_sum += cosine_similarity(&embeddings[idx], &raw_a);
    }
    for &idx in &group_b {
        within_sum += cosine_similarity(&embeddings[idx], &raw_b);
    }
    let within_sim = within_sum / (indices.len() as f32);
    let cosine_gain = within_sim - between_sim;

    // 6. Fisher discriminant ratio along 1st principal speaker axis
    let mean_pa = proj_a.iter().sum::<f32>() / (proj_a.len() as f32);
    let mean_pb = proj_b.iter().sum::<f32>() / (proj_b.len() as f32);
    let var_pa = if proj_a.len() > 1 {
        proj_a.iter().map(|&x| (x - mean_pa).powi(2)).sum::<f32>() / (proj_a.len() as f32)
    } else {
        0.002
    };
    let var_pb = if proj_b.len() > 1 {
        proj_b.iter().map(|&x| (x - mean_pb).powi(2)).sum::<f32>() / (proj_b.len() as f32)
    } else {
        0.002
    };
    let fisher = (mean_pa - mean_pb).powi(2) / (var_pa + var_pb + 1e-4);

    // Require BOTH clear acoustic gain AND bimodal separation (prevents 1-speaker false splits!)
    if (fisher >= min_fisher && cosine_gain >= min_gain)
        || (between_sim < 0.56 && cosine_gain >= (min_gain * 0.90) && fisher >= 2.8)
    {
        Some((group_a, group_b))
    } else {
        None
    }
}

/// Pure-Rust recording-wide fallback diarization using Session-Mean-Normalized (CMVN) voiceprints.
/// Returns 0-based speaker indices ordered by first chronological appearance.
pub fn recluster_windows_session_normalized(
    samples: &[f32],
    sample_rate: u32,
    windows: &[DiarizationWindow],
    max_speakers: usize,
) -> Vec<usize> {
    if windows.is_empty() {
        return Vec::new();
    }
    if windows.len() == 1 || max_speakers <= 1 || samples.is_empty() {
        return vec![0; windows.len()];
    }

    let mut embeddings: Vec<Option<Vec<f32>>> = Vec::with_capacity(windows.len());
    let mut durations_ms: Vec<u64> = Vec::with_capacity(windows.len());
    for w in windows {
        let dur = w.audio_end_ms.saturating_sub(w.audio_start_ms);
        durations_ms.push(dur);
        let vp = if dur >= 850 {
            extract_voiceprint_for_window(samples, sample_rate, w.audio_start_ms, w.audio_end_ms)
        } else {
            None
        };
        embeddings.push(vp);
    }

    recluster_embeddings_session_normalized(&embeddings, &durations_ms, max_speakers)
}

/// Core session-mean-normalized clustering operating directly on optional 256-dim embeddings
/// (exposed for deterministic unit testing and recording-wide audio clustering).
pub fn recluster_embeddings_session_normalized(
    embeddings: &[Option<Vec<f32>>],
    durations_ms: &[u64],
    max_speakers: usize,
) -> Vec<usize> {
    let n = embeddings.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 || max_speakers <= 1 {
        return vec![0; n];
    }

    let mut dense_vecs: Vec<Vec<f32>> = Vec::new();
    let mut dense_durs: Vec<u64> = Vec::new();
    let mut dense_to_orig: Vec<usize> = Vec::new();

    for (i, emb_opt) in embeddings.iter().enumerate() {
        if let Some(v) = emb_opt {
            if !v.iter().all(|x| x.is_finite()) {
                continue;
            }
            let norm_sq: f32 = v.iter().map(|x| x * x).sum();
            if norm_sq.is_finite() && norm_sq > 0.05 {
                let mut vn = v.clone();
                l2_normalize(&mut vn);
                dense_vecs.push(vn);
                dense_durs.push(durations_ms.get(i).copied().unwrap_or(1_500));
                dense_to_orig.push(i);
            }
        }
    }

    if dense_vecs.len() < 2 {
        return vec![0; n];
    }

    // Start with all reliable utterances in cluster 0 and recursively split verified distinct voices
    let mut clusters: Vec<Vec<usize>> = vec![(0..dense_vecs.len()).collect()];
    while clusters.len() < max_speakers {
        let mut split_candidate: Option<(usize, Vec<usize>, Vec<usize>)> = None;
        let (req_fisher, req_gain) = if clusters.len() == 1 {
            // Primary 1 -> 2 speaker split (conservative enough to resist single-speaker variance)
            (4.0_f32, 0.068_f32)
        } else {
            // Secondary 2 -> 3+ speaker splits require stronger evidence to avoid over-splitting
            (5.8_f32, 0.11_f32)
        };

        for (c_idx, members) in clusters.iter().enumerate() {
            if members.len() < 2 {
                continue;
            }
            if let Some((a, b)) =
                try_bipartition_indices(members, &dense_vecs, &dense_durs, req_fisher, req_gain)
            {
                split_candidate = Some((c_idx, a, b));
                break;
            }
        }

        if let Some((c_idx, a, b)) = split_candidate {
            clusters.remove(c_idx);
            clusters.push(a);
            clusters.push(b);
        } else {
            break;
        }
    }

    if clusters.len() <= 1 {
        return vec![0; n];
    }

    // Build session mean & centered centroids to assign ALL windows (including short <850ms turns)
    let dim = dense_vecs[0].len();
    let mut session_mean = vec![0.0f32; dim];
    for v in &dense_vecs {
        for (m, &val) in session_mean.iter_mut().zip(v.iter()) {
            *m += val;
        }
    }
    for m in &mut session_mean {
        *m /= dense_vecs.len() as f32;
    }

    let mut cluster_centroids: Vec<Vec<f32>> = Vec::with_capacity(clusters.len());
    for members in &clusters {
        let mut c = vec![0.0f32; dim];
        for &di in members {
            for ((acc, &v), &m) in c
                .iter_mut()
                .zip(dense_vecs[di].iter())
                .zip(session_mean.iter())
            {
                *acc += v - m;
            }
        }
        l2_normalize(&mut c);
        cluster_centroids.push(c);
    }

    let mut raw_labels: Vec<Option<usize>> = vec![None; n];
    for (c_idx, members) in clusters.iter().enumerate() {
        for &di in members {
            raw_labels[dense_to_orig[di]] = Some(c_idx);
        }
    }

    // Assign any unclustered/short windows via centered centroid similarity or nearest neighbor
    for i in 0..n {
        if raw_labels[i].is_some() {
            continue;
        }
        if let Some(ref v) = embeddings[i] {
            let mut vn = v.clone();
            l2_normalize(&mut vn);
            let centered: Vec<f32> = vn
                .iter()
                .zip(session_mean.iter())
                .map(|(a, b)| a - b)
                .collect();
            let best = cluster_centroids
                .iter()
                .enumerate()
                .max_by(|(_, ca), (_, cb)| {
                    cosine_similarity(&centered, ca)
                        .partial_cmp(&cosine_similarity(&centered, cb))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(idx, _)| idx)
                .unwrap_or(0);
            raw_labels[i] = Some(best);
        } else {
            let neighbor = if i > 0 {
                raw_labels[i - 1]
            } else {
                raw_labels.iter().flatten().copied().next()
            };
            raw_labels[i] = Some(neighbor.unwrap_or(0));
        }
    }

    // Renumber clusters cleanly in chronological order of first appearance (0, 1, 2, …)
    let mut remap: HashMap<usize, usize> = HashMap::new();
    raw_labels
        .into_iter()
        .map(|lbl| {
            let old = lbl.unwrap_or(0);
            let next_id = remap.len();
            *remap.entry(old).or_insert(next_id)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_dsp::extract_acoustic_voiceprint_256;

    #[allow(clippy::too_many_arguments)]
    fn synth_podcast_voice(
        sr: u32,
        secs: f32,
        f0: f32,
        f1: f32,
        f2: f32,
        f3: f32,
        shared_eq_boost: f32,
        phase_seed: f32,
    ) -> Vec<f32> {
        let total = (sr as f32 * secs) as usize;
        let mut out = vec![0.0f32; total];
        for (i, sample) in out.iter_mut().enumerate() {
            let t = i as f32 / sr as f32;
            let pitch =
                f0 * (1.0 + 0.05 * (2.0 * std::f32::consts::PI * 1.4 * t + phase_seed).sin());
            let mut v = 0.0f32;
            for h in 1..=26 {
                let freq = pitch * h as f32;
                if freq > (sr as f32 * 0.45) {
                    break;
                }
                let g1 = (-((freq - f1) / 140.0).powi(2)).exp();
                let g2 = 0.72 * (-((freq - f2) / 220.0).powi(2)).exp();
                let g3 = 0.45 * (-((freq - f3) / 310.0).powi(2)).exp();
                // Shared podcast studio mastering presence shelf around 300 Hz & 2.4 kHz
                let shared_eq = shared_eq_boost
                    * (0.65 * (-((freq - 300.0) / 180.0).powi(2)).exp()
                        + 0.40 * (-((freq - 2400.0) / 500.0).powi(2)).exp());
                let amp = (0.12 + g1 + g2 + g3 + shared_eq) / (h as f32).powf(0.45);
                v += amp * (2.0 * std::f32::consts::PI * freq * t + phase_seed * h as f32).sin();
            }
            let syll = 0.45
                + 0.55
                    * (2.0 * std::f32::consts::PI * 3.1 * t + phase_seed)
                        .sin()
                        .abs();
            *sample = (v * 0.09 * syll).clamp(-0.95, 0.95);
        }
        out
    }

    #[test]
    fn rttm_parser_and_window_alignment_separate_two_speaker_podcast_chronologically() {
        let rttm = r#"
SPEAKER system_full 1 0.200 5.400 <NA> <NA> SPEAKER_01 <NA> <NA>
SPEAKER system_full 1 5.700 6.100 <NA> <NA> SPEAKER_00 <NA> <NA>
SPEAKER system_full 1 12.000 4.800 <NA> <NA> SPEAKER_01 <NA> <NA>
SPEAKER system_full 1 17.000 5.000 <NA> <NA> SPEAKER_00 <NA> <NA>
"#;
        let turns = parse_rttm_turns(rttm);
        assert_eq!(turns.len(), 4);
        assert_eq!(turns[0].speaker_id, "SPEAKER_01");
        assert_eq!(turns[0].start_ms, 200);
        assert_eq!(turns[0].end_ms, 5600);

        let windows = vec![
            DiarizationWindow {
                audio_start_ms: 250,
                audio_end_ms: 5300,
            },
            DiarizationWindow {
                audio_start_ms: 5800,
                audio_end_ms: 11500,
            },
            DiarizationWindow {
                audio_start_ms: 12100,
                audio_end_ms: 16500,
            },
            DiarizationWindow {
                audio_start_ms: 17100,
                audio_end_ms: 21800,
            },
        ];
        let assigned = assign_windows_to_turns(&windows, &turns);
        // First chronological speaker (SPEAKER_01) maps to 0, second (SPEAKER_00) maps to 1
        assert_eq!(assigned, vec![0, 1, 0, 1]);
    }

    #[test]
    fn session_normalized_reclustering_separates_two_male_podcast_hosts_sharing_eq() {
        let sr = 16_000u32;
        // Two male hosts (Thomas ~118 Hz & Holger ~142 Hz) through the EXACT SAME podcast EQ chain
        let mut full_pcm = Vec::new();
        let mut windows = Vec::new();
        let mut expected = Vec::new();
        let mut cursor_ms = 0u64;

        let turns_spec = [
            (0usize, 118.0, 520.0, 1320.0, 2450.0, 0.2),
            (1usize, 144.0, 640.0, 1780.0, 2820.0, 1.1),
            (0usize, 121.0, 535.0, 1360.0, 2480.0, 2.3),
            (1usize, 141.0, 625.0, 1740.0, 2790.0, 3.4),
            (0usize, 116.0, 510.0, 1300.0, 2420.0, 4.5),
            (1usize, 146.0, 650.0, 1810.0, 2860.0, 5.7),
        ];

        for &(spk, f0, f1, f2, f3, seed) in &turns_spec {
            let seg = synth_podcast_voice(sr, 3.0, f0, f1, f2, f3, 1.4, seed);
            let dur_ms = (seg.len() as u64 * 1000) / sr as u64;
            full_pcm.extend_from_slice(&seg);
            windows.push(DiarizationWindow {
                audio_start_ms: cursor_ms,
                audio_end_ms: cursor_ms + dur_ms,
            });
            expected.push(spk);
            cursor_ms += dur_ms;
            // 300ms natural turn pause
            full_pcm.extend(std::iter::repeat_n(0.0f32, (sr as usize * 3) / 10));
            cursor_ms += 300;
        }

        let assigned = recluster_windows_session_normalized(&full_pcm, sr, &windows, 6);
        assert_eq!(
            assigned, expected,
            "CMVN fallback must cleanly separate 2 same-gender male hosts sharing podcast EQ"
        );
    }

    #[test]
    fn session_normalized_reclustering_does_not_split_single_speaker_monologue() {
        let sr = 16_000u32;
        let mut full_pcm = Vec::new();
        let mut windows = Vec::new();
        let mut cursor_ms = 0u64;

        // One single speaker with normal natural pitch & vowel variation across 6 turns
        for (i, &(f0, f1, f2)) in [
            (126.0, 560.0, 1500.0),
            (129.0, 585.0, 1540.0),
            (124.0, 545.0, 1475.0),
            (128.0, 575.0, 1525.0),
            (125.0, 555.0, 1495.0),
            (130.0, 580.0, 1530.0),
        ]
        .iter()
        .enumerate()
        {
            let seg = synth_podcast_voice(sr, 3.0, f0, f1, f2, 2550.0, 1.0, i as f32 * 0.7);
            let dur_ms = (seg.len() as u64 * 1000) / sr as u64;
            full_pcm.extend_from_slice(&seg);
            windows.push(DiarizationWindow {
                audio_start_ms: cursor_ms,
                audio_end_ms: cursor_ms + dur_ms,
            });
            cursor_ms += dur_ms;
            full_pcm.extend(std::iter::repeat_n(0.0f32, (sr as usize * 2) / 10));
            cursor_ms += 200;
        }

        // Verify embeddings themselves are valid
        let vp0 = extract_acoustic_voiceprint_256(&full_pcm[..sr as usize * 3], sr);
        assert!(vp0.iter().map(|x| x * x).sum::<f32>() > 0.5);

        let assigned = recluster_windows_session_normalized(&full_pcm, sr, &windows, 6);
        assert!(
            assigned.iter().all(|&s| s == 0),
            "Single-speaker monologue must stay 1 speaker, got: {assigned:?}"
        );
    }
}
