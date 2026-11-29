use anyhow::{bail, Result};
use backtext_core::{AiProviderSettings, BacktextEvent, EventBus, WhisperModelInfo};
use backtext_storage::secrets::{SecretVault, KEY_DEEPGRAM, KEY_GROQ, KEY_OPENAI};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::Mutex as AsyncMutex;

const WHISPER_SERVER_PORT: u16 = 39422;

struct WhisperServerProc {
    model_path: PathBuf,
    language: String,
    child: Child,
}

static WHISPER_SERVER_STATE: OnceLock<AsyncMutex<Option<WhisperServerProc>>> = OnceLock::new();

fn whisper_server_lock() -> &'static AsyncMutex<Option<WhisperServerProc>> {
    WHISPER_SERVER_STATE.get_or_init(|| AsyncMutex::new(None))
}

/// Resolves the effective Whisper / STT ISO-639-1 language code (`"de"`, `"en"`, or `"auto"`).
pub fn resolve_stt_language(settings: &AiProviderSettings, profile_lang_code: &str) -> String {
    match settings.stt_language.trim().to_lowercase().as_str() {
        "de" => "de".to_string(),
        "en" => "en".to_string(),
        "auto" => "auto".to_string(),
        _ => {
            if profile_lang_code.eq_ignore_ascii_case("en") {
                "en".to_string()
            } else {
                "de".to_string()
            }
        }
    }
}

/// Detects common Whisper silence/subtitle hallucinations so background noise or trailing pauses
/// never pollute the meeting transcript.
pub fn is_whisper_hallucination(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    if (trimmed.starts_with('[') && trimmed.ends_with(']'))
        || (trimmed.starts_with('(') && trimmed.ends_with(')'))
        || (trimmed.starts_with('*') && trimmed.ends_with('*'))
        || trimmed.contains('♪')
        || trimmed.contains('♫')
    {
        return true;
    }

    let cleaned: String = trimmed
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
        .collect();
    let norm = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if norm.is_empty() || norm.chars().count() < 2 {
        return true;
    }

    const PHANTOM_PHRASES: &[&str] = &[
        "vielen dank für ihre aufmerksamkeit",
        "vielen dank fürs zuschauen",
        "vielen dank fürs zuhören",
        "danke fürs zuschauen",
        "danke fürs zuhören",
        "danke für ihre aufmerksamkeit",
        "bis zum nächsten mal",
        "untertitel der amara org community",
        "untertitel von",
        "untertitel",
        "thank you for watching",
        "thanks for watching",
        "thanks for listening",
        "please subscribe",
        "subscribe",
        "subtitles by",
        "you",
        "mbc",
    ];
    if PHANTOM_PHRASES.contains(&norm.as_str())
        || norm.starts_with("untertitel ")
        || norm.starts_with("subtitles ")
        || norm.contains("amara org")
        || norm.contains("copyright")
    {
        return true;
    }

    // Drop runaway single-word repetition loops (e.g. "ja ja ja ja ja")
    let words: Vec<&str> = norm.split_whitespace().collect();
    if words.len() >= 4 && words.iter().all(|w| *w == words[0]) {
        return true;
    }

    false
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscribedUtterance {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub speaker_hint: Option<String>,
    pub confidence: f32,
}

/// Cleans stray spaces before punctuation (`"fahren ,"` -> `"fahren,"`) and leading orphaned
/// punctuation (`", kannst du"` -> `"kannst du"`) produced by chunk/BPE boundaries.
pub fn normalize_transcript_punctuation(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for (bad, good) in [
        (" ,", ","),
        (" .", "."),
        (" !", "!"),
        (" ?", "?"),
        (" ;", ";"),
        (" :", ":"),
        (" …", "…"),
    ] {
        while s.contains(bad) {
            s = s.replace(bad, good);
        }
    }
    // Collapse double spaces
    while s.contains("  ") {
        s = s.replace("  ", " ");
    }
    s.trim().to_string()
}

/// Strips orphaned leading clause punctuation when starting a brand-new standalone utterance.
fn strip_leading_orphan_punctuation(s: &str) -> String {
    let trimmed = s.trim_start_matches(|c: char| matches!(c, ',' | ';' | ':' | '.' | ' '));
    if trimmed.is_empty() {
        s.trim().to_string()
    } else {
        trimmed.to_string()
    }
}

/// Appends a Whisper segment while stitching BPE sub-word splits (`"anf"` + `"angen"` -> `"anfangen"`)
/// and punctuation continuations (`"fahren"` + `" , aber"` -> `"fahren, aber"`) using the raw
/// pre-trimmed leading whitespace signal from Whisper's tokenizer.
pub fn push_or_stitch_whisper_segment(
    out: &mut Vec<TranscribedUtterance>,
    raw_text: &str,
    start_ms: u64,
    end_ms: u64,
    confidence: f32,
) {
    let starts_with_space = raw_text
        .chars()
        .next()
        .map(|c| c.is_whitespace())
        .unwrap_or(false);
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return;
    }

    let first_ch = trimmed.chars().next();
    let starts_with_punct = matches!(
        first_ch,
        Some(',' | '.' | '!' | '?' | ';' | ':' | '…' | ')' | ']')
    );
    let starts_lowercase = first_ch.map(|c| c.is_lowercase()).unwrap_or(false);

    if let Some(prev) = out.last_mut() {
        let gap_ms = start_ms.saturating_sub(prev.end_ms);
        let prev_ends_alpha = prev
            .text
            .chars()
            .last()
            .map(|c| c.is_alphabetic())
            .unwrap_or(false);

        if gap_ms <= 350 && starts_with_punct {
            prev.text.push_str(trimmed);
            prev.text = normalize_transcript_punctuation(&prev.text);
            prev.end_ms = prev.end_ms.max(end_ms);
            return;
        }
        if gap_ms <= 350 && !starts_with_space && prev_ends_alpha && starts_lowercase {
            // Whisper BPE mid-word split (e.g. "anf" + "angen", "gef" + "ühlt", "schlim" + "mer")
            prev.text.push_str(trimmed);
            prev.text = normalize_transcript_punctuation(&prev.text);
            prev.end_ms = prev.end_ms.max(end_ms);
            return;
        }
    }

    if is_whisper_hallucination(trimmed) {
        return;
    }
    let cleaned = normalize_transcript_punctuation(&strip_leading_orphan_punctuation(trimmed));
    if cleaned.is_empty() || is_whisper_hallucination(&cleaned) {
        return;
    }
    out.push(TranscribedUtterance {
        start_ms,
        end_ms: end_ms.max(start_ms + 500),
        text: cleaned,
        speaker_hint: None,
        confidence,
    });
}

fn is_sentence_abbreviation(prefix: &str) -> bool {
    let last_token = prefix
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_start_matches(|c: char| matches!(c, '(' | '"' | '\'' | '„' | '«'))
        .to_lowercase();
    if last_token.is_empty() {
        return false;
    }
    const ABBREVS: &[&str] = &[
        "z.b.", "d.h.", "u.a.", "bzw.", "ca.", "dr.", "prof.", "mr.", "mrs.", "ms.", "nr.",
        "mio.", "mrd.", "etc.", "vs.", "bspw.", "inkl.", "exkl.", "ggf.", "evtl.", "usw.",
        "v.a.", "u.a.m.", "st.", "jan.", "feb.", "apr.", "aug.", "sep.", "okt.", "nov.", "dez.",
    ];
    if ABBREVS.contains(&last_token.as_str()) {
        return true;
    }
    // Single-letter initials like "J." or ordinal numbers like "1." / "20."
    let without_dot = last_token.trim_end_matches('.');
    without_dot.chars().count() == 1
        || (!without_dot.is_empty() && without_dot.chars().all(|c| c.is_ascii_digit()))
}

/// Splits a multi-sentence transcript string into natural sentence turns while preserving
/// abbreviations (`z.B.`, `Dr.`, `1.`) and decimal numbers (`3.5`).
fn split_text_into_sentences(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let mut raw_parts: Vec<String> = Vec::new();
    let mut start_byte = 0usize;

    let mut i = 0usize;
    while i < chars.len() {
        let (_, ch) = chars[i];
        if matches!(ch, '.' | '!' | '?' | '…') {
            // Consume consecutive end punctuation like "?!" or "..."
            let mut end_i = i;
            while end_i + 1 < chars.len() && matches!(chars[end_i + 1].1, '.' | '!' | '?' | '…') {
                end_i += 1;
            }
            let after_punct_byte = if end_i + 1 < chars.len() {
                chars[end_i + 1].0
            } else {
                trimmed.len()
            };
            // Check if followed by whitespace (not decimal 3.5 or domain foo.com)
            let followed_by_space = end_i + 1 < chars.len() && chars[end_i + 1].1.is_whitespace();
            if followed_by_space {
                let candidate = trimmed[start_byte..after_punct_byte].trim();
                let is_abbrev = ch == '.' && is_sentence_abbreviation(candidate);
                if !is_abbrev && !candidate.is_empty() {
                    raw_parts.push(candidate.to_string());
                    // Advance past whitespace
                    let mut next_i = end_i + 1;
                    while next_i < chars.len() && chars[next_i].1.is_whitespace() {
                        next_i += 1;
                    }
                    start_byte = if next_i < chars.len() {
                        chars[next_i].0
                    } else {
                        trimmed.len()
                    };
                    i = next_i;
                    continue;
                }
            }
            i = end_i + 1;
            continue;
        }
        i += 1;
    }

    if start_byte < trimmed.len() {
        let tail = trimmed[start_byte..].trim();
        if !tail.is_empty() {
            raw_parts.push(tail.to_string());
        }
    }

    if raw_parts.len() <= 1 {
        return raw_parts;
    }

    // Merge tiny trailing non-question/non-exclamation fragments (< 10 chars) if preceded by '.'
    let mut merged: Vec<String> = Vec::with_capacity(raw_parts.len());
    for part in raw_parts {
        if let Some(prev) = merged.last_mut() {
            let prev_is_q_or_bang = prev.ends_with('?') || prev.ends_with('!');
            if !prev_is_q_or_bang && part.chars().count() < 10 {
                prev.push(' ');
                prev.push_str(&part);
                continue;
            }
        }
        merged.push(part);
    }
    merged
}

/// Splits multi-sentence Whisper utterances (`>= 2.6s`) into per-sentence utterances with
/// proportional timestamps so speaker turns inside a single Whisper segment never average two
/// distinct voices into a single voiceprint. Consecutive same-speaker utterances are seamlessly
/// re-coalesced downstream after speaker attribution / neural diarization.
pub fn split_utterances_into_sentences(utts: Vec<TranscribedUtterance>) -> Vec<TranscribedUtterance> {
    let mut result = Vec::with_capacity(utts.len());
    for utt in utts {
        let dur_ms = utt.end_ms.saturating_sub(utt.start_ms);
        if utt.speaker_hint.is_some() || dur_ms < 2_600 {
            result.push(utt);
            continue;
        }
        let sentences = split_text_into_sentences(&utt.text);
        if sentences.len() <= 1 {
            result.push(utt);
            continue;
        }
        let total_weight: usize = sentences
            .iter()
            .map(|s| s.chars().filter(|c| !c.is_whitespace()).count().max(4))
            .sum();
        let mut cursor_ms = utt.start_ms;
        for (idx, sent) in sentences.iter().enumerate() {
            if is_whisper_hallucination(sent) {
                continue;
            }
            let w = sent.chars().filter(|c| !c.is_whitespace()).count().max(4);
            let sub_end = if idx + 1 == sentences.len() {
                utt.end_ms
            } else {
                let slice_ms = (dur_ms as u128 * w as u128 / total_weight.max(1) as u128) as u64;
                (cursor_ms + slice_ms.max(450)).min(utt.end_ms)
            };
            result.push(TranscribedUtterance {
                start_ms: cursor_ms,
                end_ms: sub_end.max(cursor_ms + 300),
                text: sent.clone(),
                speaker_hint: None,
                confidence: utt.confidence,
            });
            cursor_ms = sub_end;
        }
    }
    result
}

/// Splits a Whisper `verbose_json` segment using its `words` array (when present) at sentence
/// punctuation (`.`, `?`, `!`) or inter-word silence pauses `>= 480ms`.
fn split_whisper_segment_with_words(
    seg: &serde_json::Value,
    out: &mut Vec<TranscribedUtterance>,
) -> bool {
    let Some(words) = seg["words"].as_array() else {
        return false;
    };
    if words.len() < 2 {
        return false;
    }

    let mut cur_text = String::new();
    let mut cur_start: Option<u64> = None;
    let mut cur_end: u64 = 0;
    let mut emitted_any = false;

    let flush = |out: &mut Vec<TranscribedUtterance>,
                 cur_text: &mut String,
                 cur_start: &mut Option<u64>,
                 cur_end: u64,
                 emitted: &mut bool| {
        if let Some(st) = cur_start.take() {
            if !cur_text.trim().is_empty() {
                push_or_stitch_whisper_segment(out, cur_text, st, cur_end.max(st + 350), 0.94);
                *emitted = true;
            }
        }
        cur_text.clear();
    };

    for w in words {
        let tok = w["word"]
            .as_str()
            .or_else(|| w["text"].as_str())
            .unwrap_or("");
        if tok.trim().is_empty() {
            continue;
        }
        let w_start = (w["start"]
            .as_f64()
            .or_else(|| w["t_dtw"].as_f64())
            .unwrap_or(0.0)
            * 1000.0) as u64;
        let w_end = (w["end"].as_f64().unwrap_or(w_start as f64 / 1000.0 + 0.25) * 1000.0) as u64;

        // Flush on clear inter-word pause >= 480ms (likely speaker handover or breath pause)
        if cur_start.is_some()
            && w_start.saturating_sub(cur_end) >= 480
            && cur_text.split_whitespace().count() >= 2
        {
            flush(out, &mut cur_text, &mut cur_start, cur_end, &mut emitted_any);
        }

        if cur_start.is_none() {
            cur_start = Some(w_start);
        }
        if !cur_text.is_empty() && !tok.starts_with(char::is_whitespace) {
            let first = tok.chars().next();
            if !matches!(first, Some(',' | '.' | '!' | '?' | ';' | ':' | '…')) {
                cur_text.push(' ');
            }
        }
        cur_text.push_str(tok);
        cur_end = cur_end.max(w_end);

        let trimmed = cur_text.trim();
        let ends_sentence = trimmed.ends_with(['.', '!', '?', '…']);
        if ends_sentence
            && !(trimmed.ends_with('.') && is_sentence_abbreviation(trimmed))
            && trimmed.split_whitespace().count() >= 2
        {
            flush(out, &mut cur_text, &mut cur_start, cur_end, &mut emitted_any);
        }
    }
    flush(out, &mut cur_text, &mut cur_start, cur_end, &mut emitted_any);
    emitted_any
}

pub fn models_directory() -> PathBuf {
    if let Ok(p) = std::env::var("BACKTEXT_MODELS_DIR") {
        return PathBuf::from(p);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".backtext-data").join("models")
}

pub fn detect_whisper_server_path() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join("whisper-server");
            if bundled.exists() {
                return Some(bundled);
            }
        }
    }
    let candidates = [
        "/Applications/backtext.app/Contents/MacOS/whisper-server",
        "/opt/homebrew/bin/whisper-server",
        "/usr/local/bin/whisper-server",
        "/usr/bin/whisper-server",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("whisper-server");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn detect_whisper_cli_path() -> Option<PathBuf> {
    // 1. Prefer bundled Apple Silicon Metal whisper-cli shipped inside backtext.app/Contents/MacOS/
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join("whisper-cli");
            if bundled.exists() {
                return Some(bundled);
            }
        }
    }

    let candidates = [
        "/Applications/backtext.app/Contents/MacOS/whisper-cli",
        "/opt/homebrew/bin/whisper-cli",
        "/usr/local/bin/whisper-cli",
        "/opt/homebrew/bin/whisper-cpp",
        "/usr/bin/whisper-cli",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in ["whisper-cli", "whisper-cpp"] {
                let candidate = dir.join(name);
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Gracefully shuts down the persistent local `whisper-server` (e.g. when a meeting finishes)
/// so zero GPU/RAM is consumed while idle.
pub async fn stop_whisper_server() {
    let mut guard = whisper_server_lock().lock().await;
    if let Some(mut proc) = guard.take() {
        let _ = proc.child.kill().await;
    }
}

/// Ensures `whisper-server` is running warm in Apple Metal for `model_path` and `language`.
/// Keeps the 574MB GGML model resident across chunks instead of cold-loading 30x/minute.
async fn ensure_whisper_server_running(
    http: &reqwest::Client,
    server_bin: &Path,
    model_path: &Path,
    language: &str,
) -> Result<String> {
    let mut guard = whisper_server_lock().lock().await;
    let base_url = format!("http://127.0.0.1:{WHISPER_SERVER_PORT}");
    let inference_url = format!("{base_url}/inference");

    if let Some(ref mut proc) = *guard {
        let alive = matches!(proc.child.try_wait(), Ok(None));
        if alive && proc.model_path == model_path && proc.language == language {
            return Ok(inference_url);
        }
        let _ = proc.child.kill().await;
        *guard = None;
    }

    let child = Command::new(server_bin)
        .args([
            "-m",
            &model_path.display().to_string(),
            "--host",
            "127.0.0.1",
            "--port",
            &WHISPER_SERVER_PORT.to_string(),
            "-t",
            "4",
            "-l",
            language,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;

    *guard = Some(WhisperServerProc {
        model_path: model_path.to_path_buf(),
        language: language.to_string(),
        child,
    });

    // Wait up to 9s for Metal model load to complete
    for _ in 0..36 {
        if let Ok(resp) = http
            .get(&base_url)
            .timeout(std::time::Duration::from_millis(450))
            .send()
            .await
        {
            if resp.status().as_u16() < 500 {
                return Ok(inference_url);
            }
        }
        if let Some(ref mut proc) = *guard {
            if !matches!(proc.child.try_wait(), Ok(None)) {
                *guard = None;
                bail!("whisper-server exited unexpectedly during model load");
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }

    if let Some(mut proc) = guard.take() {
        let _ = proc.child.kill().await;
    }
    bail!("Timed out waiting for whisper-server to load model")
}

/// Returns `(ready, human_status)` describing which live STT engine will transcribe recorded audio.
pub fn stt_readiness_status(settings: &AiProviderSettings, vault: &SecretVault) -> (bool, String) {
    match settings.stt_provider.as_str() {
        "deepgram" if vault.has_secret(KEY_DEEPGRAM) => {
            return (true, "Deepgram Nova-3 (Live + Diarisierung)".into());
        }
        "openai_audio" if vault.has_secret(KEY_OPENAI) => {
            return (true, "OpenAI Whisper".into());
        }
        "groq_whisper" if vault.has_secret(KEY_GROQ) => {
            return (true, "Groq Whisper Large-v3-Turbo".into());
        }
        _ => {}
    }

    let server_ok = detect_whisper_server_path().is_some();
    let cli_ok = server_ok || detect_whisper_cli_path().is_some();
    let model_path = models_directory().join(format!("{}.bin", settings.whisper_model_id));
    let model_ok = model_path.exists()
        && std::fs::metadata(&model_path)
            .map(|m| m.len() > 1_000_000)
            .unwrap_or(false);

    if cli_ok && model_ok {
        return (
            true,
            format!(
                "Lokal: {} (Apple Metal{})",
                settings.whisper_model_id,
                if server_ok { " · Warm-Server" } else { "" }
            ),
        );
    }

    if vault.has_secret(KEY_DEEPGRAM) {
        return (true, "Deepgram Nova-3 (Fallback)".into());
    }
    if vault.has_secret(KEY_OPENAI) {
        return (true, "OpenAI Whisper (Fallback)".into());
    }
    if vault.has_secret(KEY_GROQ) {
        return (true, "Groq Whisper (Fallback)".into());
    }

    if cli_ok && !model_ok {
        return (
            false,
            "Audio wird mitgeschnitten · Lade in Einstellungen → Lokale Modelle ein Whisper-Modell (oder hinterlege Deepgram/OpenAI/Groq).".into(),
        );
    }

    (
        false,
        "Audio wird lokal gespeichert · Für Live-Transkription bitte Whisper-Modell in Einstellungen laden oder Deepgram/OpenAI/Groq-Key hinterlegen.".into(),
    )
}

pub fn list_whisper_models() -> Vec<WhisperModelInfo> {
    let dir = models_directory();
    let specs = [
        (
            "ggml-base",
            "Whisper Base (Schnell · DE/EN)",
            142,
            "99 Sprachen (inkl. DE/EN)",
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
        ),
        (
            "ggml-medium-q5_0",
            "Whisper Medium Q5_0 (Ausgewogen · Metal)",
            539,
            "Hohe DE/EN Genauigkeit",
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium-q5_0.bin",
        ),
        (
            "ggml-large-v3-turbo-q5_0",
            "Whisper Large-v3-Turbo Q5_0 (Empfohlen für M1–M5 Pro)",
            574,
            "Best-in-Class DE/EN & Fachbegriffe",
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
        ),
    ];

    specs
        .into_iter()
        .map(|(id, name, size_mb, lang, url)| {
            let file_path = dir.join(format!("{id}.bin"));
            let installed = file_path.exists()
                && std::fs::metadata(&file_path)
                    .map(|m| m.len() > 1_000_000)
                    .unwrap_or(false);
            WhisperModelInfo {
                id: id.to_string(),
                name: name.to_string(),
                size_mb,
                language_support: lang.to_string(),
                download_url: url.to_string(),
                installed,
                local_path: if installed {
                    Some(file_path.display().to_string())
                } else {
                    None
                },
                downloading: false,
                progress_pct: if installed { 100 } else { 0 },
            }
        })
        .collect()
}

pub async fn download_whisper_model(
    http: &reqwest::Client,
    model_id: &str,
    events: &EventBus,
) -> Result<WhisperModelInfo> {
    let models = list_whisper_models();
    let target = models
        .into_iter()
        .find(|m| m.id == model_id)
        .ok_or_else(|| anyhow::anyhow!("Unknown Whisper model '{model_id}'"))?;

    let dir = models_directory();
    tokio::fs::create_dir_all(&dir).await?;
    let dest = dir.join(format!("{model_id}.bin"));
    let tmp = dir.join(format!("{model_id}.bin.part"));

    let resp = http
        .get(&target.download_url)
        .timeout(std::time::Duration::from_secs(600))
        .send()
        .await?
        .error_for_status()?;

    let total = resp.content_length().unwrap_or((target.size_mb as u64) * 1024 * 1024);
    let mut stream = resp.bytes_stream();
    let mut file = tokio::fs::File::create(&tmp).await?;
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 0;

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res?;
        file.write_all(&chunk).await?;
        downloaded += chunk.len() as u64;
        let pct = ((downloaded.saturating_mul(100)) / total.max(1)).min(99) as u8;
        if pct >= last_pct + 2 {
            last_pct = pct;
            events.publish(BacktextEvent::ModelDownloadProgress {
                model_id: model_id.to_string(),
                progress_pct: pct,
                installed: false,
                error: None,
            });
        }
    }
    file.flush().await?;
    drop(file);
    tokio::fs::rename(&tmp, &dest).await?;

    events.publish(BacktextEvent::ModelDownloadProgress {
        model_id: model_id.to_string(),
        progress_pct: 100,
        installed: true,
        error: None,
    });

    Ok(WhisperModelInfo {
        installed: true,
        local_path: Some(dest.display().to_string()),
        downloading: false,
        progress_pct: 100,
        ..target
    })
}

/// Transcribes a 16kHz PCM WAV file using the user's configured STT provider:
/// - `deepgram`: Deepgram Nova-3 with built-in multi-language & speaker diarization
/// - `openai_audio`: OpenAI Whisper with Custom Vocabulary + rolling context prompt
/// - `groq_whisper`: Groq `whisper-large-v3-turbo`
/// - `local_whisper`: Local Apple Metal `whisper-server` / `whisper-cli` + downloaded GGML model
pub async fn transcribe_wav_file(
    http: &reqwest::Client,
    wav_path: &Path,
    vocabulary_prompt: &str,
    profile_lang_code: &str,
    settings: &AiProviderSettings,
    vault: &SecretVault,
) -> Result<Vec<TranscribedUtterance>> {
    if !wav_path.exists() {
        return Ok(Vec::new());
    }
    let language = resolve_stt_language(settings, profile_lang_code);

    match settings.stt_provider.as_str() {
        "deepgram" => {
            if let Some(key) = vault.get_secret(KEY_DEEPGRAM) {
                return transcribe_deepgram(http, wav_path, &language, &key).await;
            }
        }
        "openai_audio" => {
            if let Some(key) = vault.get_secret(KEY_OPENAI) {
                return transcribe_openai_compatible(
                    http,
                    "https://api.openai.com/v1/audio/transcriptions",
                    "whisper-1",
                    wav_path,
                    vocabulary_prompt,
                    &language,
                    &key,
                )
                .await;
            }
        }
        "groq_whisper" => {
            if let Some(key) = vault.get_secret(KEY_GROQ) {
                return transcribe_openai_compatible(
                    http,
                    "https://api.groq.com/openai/v1/audio/transcriptions",
                    "whisper-large-v3-turbo",
                    wav_path,
                    vocabulary_prompt,
                    &language,
                    &key,
                )
                .await;
            }
        }
        _ => {}
    }

    // Local Apple Metal Whisper: prefer persistent warm whisper-server (zero 574MB GPU reloads!)
    let model_path = models_directory().join(format!("{}.bin", settings.whisper_model_id));
    if model_path.exists() {
        if let Some(server_bin) = detect_whisper_server_path() {
            if let Ok(endpoint) =
                ensure_whisper_server_running(http, &server_bin, &model_path, &language).await
            {
                if let Ok(utts) = transcribe_via_whisper_server(
                    http,
                    &endpoint,
                    wav_path,
                    vocabulary_prompt,
                    &language,
                )
                .await
                {
                    return Ok(utts);
                }
            }
        }
        if let Some(cli) = detect_whisper_cli_path() {
            return transcribe_local_whisper_cli(
                &cli,
                &model_path,
                wav_path,
                vocabulary_prompt,
                &language,
            )
            .await;
        }
    }

    // Opportunistic fallback if user stored Deepgram / OpenAI / Groq keys
    if let Some(key) = vault.get_secret(KEY_DEEPGRAM) {
        return transcribe_deepgram(http, wav_path, &language, &key).await;
    }
    if let Some(key) = vault.get_secret(KEY_OPENAI) {
        return transcribe_openai_compatible(
            http,
            "https://api.openai.com/v1/audio/transcriptions",
            "whisper-1",
            wav_path,
            vocabulary_prompt,
            &language,
            &key,
        )
        .await;
    }

    Ok(Vec::new())
}

async fn transcribe_via_whisper_server(
    http: &reqwest::Client,
    endpoint: &str,
    wav_path: &Path,
    vocabulary_prompt: &str,
    language: &str,
) -> Result<Vec<TranscribedUtterance>> {
    let bytes = tokio::fs::read(wav_path).await?;
    let file_part = reqwest::multipart::Part::bytes(bytes)
        .file_name("chunk.wav")
        .mime_str("audio/wav")?;

    let mut form = reqwest::multipart::Form::new()
        .part("file", file_part)
        .text("temperature", "0.0")
        .text("temperature_inc", "0.2")
        .text("split_on_word", "true")
        .text("response_format", "verbose_json")
        .text("prompt", vocabulary_prompt.to_string());
    if language != "auto" {
        form = form.text("language", language.to_string());
    }

    let resp = http
        .post(endpoint)
        .multipart(form)
        .timeout(std::time::Duration::from_secs(28))
        .send()
        .await?
        .error_for_status()?;

    let v: serde_json::Value = resp.json().await?;
    let mut out = Vec::new();
    if let Some(segs) = v["segments"].as_array() {
        for seg in segs {
            if seg["no_speech_prob"].as_f64().unwrap_or(0.0) > 0.72 {
                continue;
            }
            if split_whisper_segment_with_words(seg, &mut out) {
                continue;
            }
            let raw_text = seg["text"].as_str().unwrap_or("");
            let start_ms = (seg["start"].as_f64().unwrap_or(0.0) * 1000.0) as u64;
            let end_ms = (seg["end"].as_f64().unwrap_or(0.0) * 1000.0) as u64;
            push_or_stitch_whisper_segment(&mut out, raw_text, start_ms, end_ms, 0.94);
        }
    } else if let Some(text) = v["text"].as_str() {
        push_or_stitch_whisper_segment(&mut out, text, 0, 4000, 0.93);
    }
    Ok(split_utterances_into_sentences(out))
}

async fn transcribe_local_whisper_cli(
    cli_path: &Path,
    model_path: &Path,
    wav_path: &Path,
    vocabulary_prompt: &str,
    language: &str,
) -> Result<Vec<TranscribedUtterance>> {
    let out_prefix = wav_path.with_extension("whisper");
    let status = Command::new(cli_path)
        .args([
            "-m",
            &model_path.display().to_string(),
            "-f",
            &wav_path.display().to_string(),
            "-t",
            "4",
            "-l",
            language,
            "--prompt",
            vocabulary_prompt,
            "-oj",
            "-of",
            &out_prefix.display().to_string(),
        ])
        .output()
        .await?;

    if !status.status.success() {
        bail!(
            "whisper-cli failed: {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    let json_path = PathBuf::from(format!("{}.json", out_prefix.display()));
    let raw = tokio::fs::read_to_string(&json_path).await?;
    let _ = tokio::fs::remove_file(&json_path).await;
    let parsed: serde_json::Value = serde_json::from_str(&raw)?;
    let mut out = Vec::new();
    if let Some(arr) = parsed["transcription"].as_array() {
        for item in arr {
            let raw_text = item["text"].as_str().unwrap_or("");
            let start_ms = item["offsets"]["from"].as_u64().unwrap_or(0);
            let end_ms = item["offsets"]["to"].as_u64().unwrap_or(start_ms + 3000);
            push_or_stitch_whisper_segment(&mut out, raw_text, start_ms, end_ms, 0.94);
        }
    }
    Ok(split_utterances_into_sentences(out))
}

async fn transcribe_deepgram(
    http: &reqwest::Client,
    wav_path: &Path,
    language: &str,
    api_key: &str,
) -> Result<Vec<TranscribedUtterance>> {
    let bytes = tokio::fs::read(wav_path).await?;
    let lang_param = if language == "auto" {
        "detect_language=true".to_string()
    } else {
        format!("language={language}")
    };
    let url = format!(
        "https://api.deepgram.com/v1/listen?model=nova-3&smart_format=true&punctuate=true&diarize=true&utterances=true&{lang_param}"
    );
    let resp = http
        .post(&url)
        .header("Authorization", format!("Token {api_key}"))
        .header("Content-Type", "audio/wav")
        .body(bytes)
        .send()
        .await?
        .error_for_status()?;

    let v: serde_json::Value = resp.json().await?;
    let mut out = Vec::new();
    if let Some(utts) = v["results"]["utterances"].as_array() {
        for u in utts {
            let text = normalize_transcript_punctuation(
                &strip_leading_orphan_punctuation(u["transcript"].as_str().unwrap_or("")),
            );
            if is_whisper_hallucination(&text) {
                continue;
            }
            let start_ms = (u["start"].as_f64().unwrap_or(0.0) * 1000.0) as u64;
            let end_ms = (u["end"].as_f64().unwrap_or(0.0) * 1000.0) as u64;
            let spk = u["speaker"].as_u64().map(|n| format!("DG_SPK_{n}"));
            let conf = u["confidence"].as_f64().unwrap_or(0.92) as f32;
            out.push(TranscribedUtterance {
                start_ms,
                end_ms,
                text,
                speaker_hint: spk,
                confidence: conf,
            });
        }
    }
    Ok(out)
}

async fn transcribe_openai_compatible(
    http: &reqwest::Client,
    endpoint: &str,
    model: &str,
    wav_path: &Path,
    vocabulary_prompt: &str,
    language: &str,
    api_key: &str,
) -> Result<Vec<TranscribedUtterance>> {
    let bytes = tokio::fs::read(wav_path).await?;
    let file_part = reqwest::multipart::Part::bytes(bytes)
        .file_name("chunk.wav")
        .mime_str("audio/wav")?;

    let mut form = reqwest::multipart::Form::new()
        .part("file", file_part)
        .text("model", model.to_string())
        .text("temperature", "0.0")
        .text("response_format", "verbose_json")
        .text("prompt", vocabulary_prompt.to_string());
    if language != "auto" {
        form = form.text("language", language.to_string());
    }

    let resp = http
        .post(endpoint)
        .bearer_auth(api_key)
        .multipart(form)
        .send()
        .await?
        .error_for_status()?;

    let v: serde_json::Value = resp.json().await?;
    let mut out = Vec::new();
    if let Some(segs) = v["segments"].as_array() {
        for seg in segs {
            if seg["no_speech_prob"].as_f64().unwrap_or(0.0) > 0.72 {
                continue;
            }
            let raw_text = seg["text"].as_str().unwrap_or("");
            let start_ms = (seg["start"].as_f64().unwrap_or(0.0) * 1000.0) as u64;
            let end_ms = (seg["end"].as_f64().unwrap_or(0.0) * 1000.0) as u64;
            push_or_stitch_whisper_segment(&mut out, raw_text, start_ms, end_ms, 0.94);
        }
    } else if let Some(text) = v["text"].as_str() {
        push_or_stitch_whisper_segment(&mut out, text, 0, 5000, 0.92);
    }
    Ok(split_utterances_into_sentences(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whisper_hallucination_filter_drops_subtitles_and_keeps_real_speech() {
        assert!(is_whisper_hallucination("[BLANK_AUDIO]"));
        assert!(is_whisper_hallucination("(Musik)"));
        assert!(is_whisper_hallucination("Vielen Dank fürs Zuschauen!"));
        assert!(is_whisper_hallucination("Untertitel der Amara.org-Community"));
        assert!(is_whisper_hallucination("ja ja ja ja ja"));
        assert!(is_whisper_hallucination("..."));

        assert!(!is_whisper_hallucination("Vielen Dank für das Update, lass uns starten."));
        assert!(!is_whisper_hallucination("Tschüss, bis morgen!"));
        assert!(!is_whisper_hallucination("Wir liefern Version 0.8 am Freitag aus."));
    }

    #[test]
    fn stt_language_resolution_honors_explicit_and_profile_defaults() {
        let mut cfg = AiProviderSettings::default();
        assert_eq!(resolve_stt_language(&cfg, "de"), "de");
        assert_eq!(resolve_stt_language(&cfg, "en"), "en");

        cfg.stt_language = "auto".into();
        assert_eq!(resolve_stt_language(&cfg, "de"), "auto");

        cfg.stt_language = "en".into();
        assert_eq!(resolve_stt_language(&cfg, "de"), "en");
    }

    #[test]
    fn whisper_bpe_stitching_fixes_split_german_words_and_stray_punctuation() {
        let mut out = Vec::new();
        push_or_stitch_whisper_segment(&mut out, " Bevor wir hier anf", 0, 1200, 0.94);
        push_or_stitch_whisper_segment(&mut out, "angen zu filmen", 1200, 2400, 0.94);
        push_or_stitch_whisper_segment(&mut out, ", wird geschminkt .", 2400, 3200, 0.94);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "Bevor wir hier anfangen zu filmen, wird geschminkt.");

        let mut out2 = Vec::new();
        push_or_stitch_whisper_segment(&mut out2, ", kannst du auch glaube ich laden .", 0, 2000, 0.94);
        assert_eq!(out2.len(), 1);
        assert_eq!(out2[0].text, "kannst du auch glaube ich laden.");
    }

    #[test]
    fn sentence_splitter_separates_two_speaker_podcast_turns_and_preserves_abbreviations() {
        let chunk = vec![TranscribedUtterance {
            start_ms: 0,
            end_ms: 11_000,
            text: "Hallo, wie geht es dir, Holger? Einen wunderschönen guten Tag, lieber Thomas. Wir sprechen heute z.B. über 3.5 Prozent Zinsen.".into(),
            speaker_hint: None,
            confidence: 0.94,
        }];
        let split = split_utterances_into_sentences(chunk);
        assert_eq!(split.len(), 3, "Expected 3 clean sentences: {split:?}");
        assert_eq!(split[0].text, "Hallo, wie geht es dir, Holger?");
        assert_eq!(split[1].text, "Einen wunderschönen guten Tag, lieber Thomas.");
        assert_eq!(
            split[2].text,
            "Wir sprechen heute z.B. über 3.5 Prozent Zinsen."
        );
        assert_eq!(split[0].start_ms, 0);
        assert!(split[0].end_ms <= split[1].start_ms);
        assert!(split[1].end_ms <= split[2].start_ms);
        assert_eq!(split[2].end_ms, 11_000);
    }
}
